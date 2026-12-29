#include <ace/xcomponent/native_interface_xcomponent.h>
#include <dlfcn.h>
#include <errno.h>
#include <hilog/log.h>
#include <napi/native_api.h>
#include <native_buffer/buffer_common.h>
#include <native_buffer/native_buffer.h>
#include <native_window/buffer_handle.h>
#include <native_window/external_window.h>
#include <poll.h>
#include <sys/mman.h>
#include <unistd.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>
#include <mutex>
#include <string>
#include <vector>

namespace {

constexpr unsigned int kLogDomain = 0xF026;
constexpr const char* kLogTag = "FORMA_OHOS";
constexpr uint64_t kMaxSurfaceDim = 8192;
constexpr size_t kMaxAvoidAreaJsonLen = 4096;
constexpr size_t kMaxContinuityBytes = 128 * 1024;
constexpr size_t kFhmcHeaderLen = 12;
constexpr size_t kFhmcChecksumLen = 8;
constexpr int kFenceTimeoutMs = 1000;

#define FORMA_LOGW(...) ((void)OH_LOG_Print(LOG_APP, LOG_WARN, kLogDomain, kLogTag, __VA_ARGS__))
#define FORMA_LOGE(...) ((void)OH_LOG_Print(LOG_APP, LOG_ERROR, kLogDomain, kLogTag, __VA_ARGS__))

struct HostState {
    OHNativeWindow* window = nullptr;
    uint64_t width = 0;
    uint64_t height = 0;
    bool dark_mode = false;
    bool ready_logged = false;
    bool rust_so_loaded = false;
    uint64_t frames_presented = 0;
    uint64_t touch_events = 0;
    std::string last_avoid_area = "{}";
    std::string route = "/";
    std::vector<uint8_t> state_json = {'{', '}'};
};

// Lock order: always acquire g_draw_mutex before g_mutex (never reverse).
// Holding g_draw_mutex across PresentInitialFrame blocks OnSurfaceDestroyedCB
// until in-flight draws finish (avoiding non-thread-safe OHNativeWindow refcount
// calls) while keeping g_mutex free during poll(fence_fd).
std::mutex g_draw_mutex;
std::mutex g_mutex;
HostState g_state;

uint64_t Fnv1a64(const uint8_t* data, size_t len) {
    uint64_t hash = 0xcbf29ce484222325ULL;
    for (size_t i = 0; i < len; ++i) {
        hash ^= static_cast<uint64_t>(data[i]);
        hash *= 0x0100000001b3ULL;
    }
    return hash;
}

std::vector<uint8_t> EncodeFhmcPacket(const std::string& route, const std::vector<uint8_t>& state_json) {
    if (route.size() > std::numeric_limits<uint16_t>::max()) {
        return {};
    }
    if (state_json.size() > kMaxContinuityBytes) {
        return {};
    }
    const size_t total = kFhmcHeaderLen + route.size() + state_json.size() + kFhmcChecksumLen;
    if (total > kMaxContinuityBytes) {
        return {};
    }
    std::vector<uint8_t> out(total, 0);
    out[0] = 'F';
    out[1] = 'H';
    out[2] = 'M';
    out[3] = 'C';
    // version = 1 (little-endian u16)
    out[4] = 1;
    out[5] = 0;
    const uint16_t route_len = static_cast<uint16_t>(route.size());
    out[6] = static_cast<uint8_t>(route_len & 0xFFU);
    out[7] = static_cast<uint8_t>((route_len >> 8) & 0xFFU);
    const uint32_t state_len = static_cast<uint32_t>(state_json.size());
    out[8] = static_cast<uint8_t>(state_len & 0xFFU);
    out[9] = static_cast<uint8_t>((state_len >> 8) & 0xFFU);
    out[10] = static_cast<uint8_t>((state_len >> 16) & 0xFFU);
    out[11] = static_cast<uint8_t>((state_len >> 24) & 0xFFU);

    size_t offset = kFhmcHeaderLen;
    if (!route.empty()) {
        std::memcpy(out.data() + offset, route.data(), route.size());
        offset += route.size();
    }
    if (!state_json.empty()) {
        std::memcpy(out.data() + offset, state_json.data(), state_json.size());
        offset += state_json.size();
    }
    const uint64_t sum = Fnv1a64(out.data(), offset);
    for (size_t i = 0; i < kFhmcChecksumLen; ++i) {
        out[offset + i] = static_cast<uint8_t>((sum >> (i * 8)) & 0xFFU);
    }
    return out;
}

bool ValidateAndParseFhmc(const uint8_t* data, size_t len, std::string* out_route, std::vector<uint8_t>* out_state) {
    if (data == nullptr || out_route == nullptr || out_state == nullptr) {
        return false;
    }
    if (len < kFhmcHeaderLen + kFhmcChecksumLen || len > kMaxContinuityBytes) {
        return false;
    }
    if (std::memcmp(data, "FHMC", 4) != 0) {
        return false;
    }
    const uint16_t version = static_cast<uint16_t>(data[4]) | (static_cast<uint16_t>(data[5]) << 8);
    if (version != 1) {
        return false;
    }
    const size_t route_len =
        static_cast<size_t>(data[6]) | (static_cast<size_t>(data[7]) << 8);
    const size_t state_len =
        static_cast<size_t>(data[8]) |
        (static_cast<size_t>(data[9]) << 8) |
        (static_cast<size_t>(data[10]) << 16) |
        (static_cast<size_t>(data[11]) << 24);
    const size_t body_end = len - kFhmcChecksumLen;
    if (route_len > body_end - kFhmcHeaderLen) {
        return false;
    }
    if (state_len != body_end - kFhmcHeaderLen - route_len) {
        return false;
    }
    uint64_t stored_sum = 0;
    for (size_t i = 0; i < kFhmcChecksumLen; ++i) {
        stored_sum |= static_cast<uint64_t>(data[body_end + i]) << (i * 8);
    }
    if (Fnv1a64(data, body_end) != stored_sum) {
        return false;
    }
    const std::string route(reinterpret_cast<const char*>(data + kFhmcHeaderLen), route_len);
    if (route.empty() || route[0] != '/' || route.find("..") != std::string::npos) {
        return false;
    }
    *out_route = route;
    out_state->assign(data + kFhmcHeaderLen + route_len, data + body_end);
    return true;
}

bool WaitAndCloseFence(int fence_fd) {
    if (fence_fd < 0) {
        return true;
    }
    struct pollfd pfd = {};
    pfd.fd = fence_fd;
    pfd.events = POLLIN;
    int rc = 0;
    do {
        rc = poll(&pfd, 1, kFenceTimeoutMs);
    } while (rc < 0 && errno == EINTR);
    const bool ok = (rc > 0) && ((pfd.revents & POLLIN) != 0);
    close(fence_fd);
    return ok;
}

void FillPixel(uint8_t* px, uint8_t r, uint8_t g, uint8_t b, uint8_t a) {
    px[0] = r;
    px[1] = g;
    px[2] = b;
    px[3] = a;
}

void RenderFormaInitialFrame(uint8_t* dst, size_t width, size_t height, size_t stride, bool dark_mode) {
    const uint8_t bg_r = dark_mode ? 15 : 241;
    const uint8_t bg_g = dark_mode ? 23 : 245;
    const uint8_t bg_b = dark_mode ? 42 : 249;

    const uint8_t bar_r = dark_mode ? 30 : 37;
    const uint8_t bar_g = dark_mode ? 58 : 99;
    const uint8_t bar_b = dark_mode ? 138 : 235;

    const uint8_t card_r = dark_mode ? 30 : 255;
    const uint8_t card_g = dark_mode ? 41 : 255;
    const uint8_t card_b = dark_mode ? 59 : 255;

    const uint8_t accent_r = dark_mode ? 56 : 14;
    const uint8_t accent_g = dark_mode ? 189 : 165;
    const uint8_t accent_b = dark_mode ? 248 : 233;

    const size_t header_h = std::min<size_t>(height / 8, 96);
    const size_t card_x0 = width / 8;
    const size_t card_x1 = width - card_x0;
    const size_t card_y0 = std::min<size_t>(height / 4, height);
    const size_t card_y1 = std::min<size_t>((height * 3) / 4, height);
    const size_t stripe_y0 = card_y0 + (card_y1 - card_y0) / 5;
    const size_t stripe_y1 = std::min<size_t>(stripe_y0 + 18, card_y1);

    for (size_t y = 0; y < height; ++y) {
        uint8_t* row = dst + y * stride;
        const bool in_header = y < header_h;
        const bool in_card_y = (y >= card_y0 && y < card_y1);
        const bool in_stripe_y = (y >= stripe_y0 && y < stripe_y1);
        for (size_t x = 0; x < width; ++x) {
            uint8_t* px = row + x * 4;
            if (in_header) {
                FillPixel(px, bar_r, bar_g, bar_b, 255);
            } else if (in_card_y && x >= card_x0 && x < card_x1) {
                const bool border =
                    (x < card_x0 + 2 || x + 2 >= card_x1 || y < card_y0 + 2 || y + 2 >= card_y1);
                if (border) {
                    FillPixel(px, accent_r, accent_g, accent_b, 255);
                } else if (in_stripe_y && x >= card_x0 + 24 && x + 24 < card_x1) {
                    FillPixel(px, accent_r, accent_g, accent_b, 255);
                } else {
                    FillPixel(px, card_r, card_g, card_b, 255);
                }
            } else {
                FillPixel(px, bg_r, bg_g, bg_b, 255);
            }
        }
    }
}

bool PresentInitialFrame(OHNativeWindow* window, uint64_t width, uint64_t height, bool dark_mode) {
    if (window == nullptr || width == 0 || height == 0 || width > kMaxSurfaceDim || height > kMaxSurfaceDim) {
        FORMA_LOGE("PresentInitialFrame invalid args w=%{public}llu h=%{public}llu",
                   static_cast<unsigned long long>(width),
                   static_cast<unsigned long long>(height));
        return false;
    }

    const int32_t w32 = static_cast<int32_t>(width);
    const int32_t h32 = static_cast<int32_t>(height);
    const int32_t geom_rc = OH_NativeWindow_NativeWindowHandleOpt(window, SET_BUFFER_GEOMETRY, w32, h32);
    if (geom_rc != 0) {
        FORMA_LOGW("SET_BUFFER_GEOMETRY returned %{public}d", geom_rc);
    }
    const int32_t fmt_rc =
        OH_NativeWindow_NativeWindowHandleOpt(window, SET_FORMAT, static_cast<int32_t>(NATIVEBUFFER_PIXEL_FMT_RGBA_8888));
    if (fmt_rc != 0) {
        FORMA_LOGW("SET_FORMAT returned %{public}d", fmt_rc);
    }
    const uint64_t usage = NATIVEBUFFER_USAGE_CPU_READ | NATIVEBUFFER_USAGE_CPU_WRITE | NATIVEBUFFER_USAGE_MEM_DMA;
    const int32_t usage_rc = OH_NativeWindow_NativeWindowHandleOpt(window, SET_USAGE, usage);
    if (usage_rc != 0) {
        FORMA_LOGW("SET_USAGE returned %{public}d", usage_rc);
    }

    OHNativeWindowBuffer* buffer = nullptr;
    int fence_fd = -1;
    const int32_t req_rc = OH_NativeWindow_NativeWindowRequestBuffer(window, &buffer, &fence_fd);
    if (req_rc != 0 || buffer == nullptr) {
        if (fence_fd >= 0) {
            close(fence_fd);
        }
        FORMA_LOGE("RequestBuffer failed rc=%{public}d", req_rc);
        return false;
    }

    if (!WaitAndCloseFence(fence_fd)) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        FORMA_LOGE("fence wait failed or timed out");
        return false;
    }

    BufferHandle* handle = OH_NativeWindow_GetBufferHandleFromNative(buffer);
    if (handle == nullptr || handle->stride <= 0 || handle->size <= 0) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        FORMA_LOGE("BufferHandle invalid");
        return false;
    }

    const size_t w = static_cast<size_t>(width);
    const size_t h = static_cast<size_t>(height);
    if (w > std::numeric_limits<size_t>::max() / 4) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        return false;
    }
    const size_t row_bytes = w * 4;
    const size_t stride = static_cast<size_t>(handle->stride);
    const size_t map_len = static_cast<size_t>(handle->size);
    if (stride < row_bytes || map_len < row_bytes || (h - 1) > (map_len - row_bytes) / stride) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        FORMA_LOGE("BufferHandle bounds mismatch w=%{public}zu h=%{public}zu stride=%{public}zu size=%{public}zu",
                   w, h, stride, map_len);
        return false;
    }

    uint8_t* dst = nullptr;
    bool did_mmap = false;
    if (handle->virAddr != nullptr) {
        dst = static_cast<uint8_t*>(handle->virAddr);
    } else {
        if (handle->fd < 0) {
            (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
            FORMA_LOGE("BufferHandle missing virAddr and valid fd");
            return false;
        }
        void* mapped = mmap(nullptr, map_len, PROT_READ | PROT_WRITE, MAP_SHARED, handle->fd, 0);
        if (mapped == nullptr || mapped == MAP_FAILED) {
            (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
            FORMA_LOGE("mmap failed errno=%{public}d", errno);
            return false;
        }
        dst = static_cast<uint8_t*>(mapped);
        did_mmap = true;
    }

    RenderFormaInitialFrame(dst, w, h, stride, dark_mode);
    if (did_mmap) {
        munmap(dst, map_len);
    }

    Region region = {};
    region.rects = nullptr;
    region.rectNumber = 0;
    const int32_t flush_rc = OH_NativeWindow_NativeWindowFlushBuffer(window, buffer, -1, region);
    if (flush_rc != 0) {
        FORMA_LOGE("FlushBuffer failed rc=%{public}d", flush_rc);
        return false;
    }

    FORMA_LOGW("FORMA_OHOS_FRAME_PRESENTED w=%{public}llu h=%{public}llu stride=%{public}d dark=%{public}d",
               static_cast<unsigned long long>(width),
               static_cast<unsigned long long>(height),
               handle->stride,
               dark_mode ? 1 : 0);
    return true;
}

void OnSurfaceCreatedCB(OH_NativeXComponent* component, void* window) {
    if (component == nullptr || window == nullptr) {
        FORMA_LOGE("OnSurfaceCreatedCB received null pointer");
        return;
    }
    uint64_t width = 0;
    uint64_t height = 0;
    const int32_t size_rc = OH_NativeXComponent_GetXComponentSize(component, window, &width, &height);
    if (size_rc != OH_NATIVEXCOMPONENT_RESULT_SUCCESS || width == 0 || height == 0 ||
        width > kMaxSurfaceDim || height > kMaxSurfaceDim) {
        FORMA_LOGE("GetXComponentSize failed rc=%{public}d w=%{public}llu h=%{public}llu",
                   size_rc,
                   static_cast<unsigned long long>(width),
                   static_cast<unsigned long long>(height));
        return;
    }

    auto* native_window = static_cast<OHNativeWindow*>(window);
    std::lock_guard<std::mutex> draw_lock(g_draw_mutex);
    OHNativeWindow* target = nullptr;
    bool dark_mode = false;
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.window = native_window;
        g_state.width = width;
        g_state.height = height;
        target = g_state.window;
        dark_mode = g_state.dark_mode;
    }
    FORMA_LOGW("FORMA_OHOS_SURFACE_CREATED w=%{public}llu h=%{public}llu",
               static_cast<unsigned long long>(width),
               static_cast<unsigned long long>(height));
    if (target != nullptr && PresentInitialFrame(target, width, height, dark_mode)) {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.frames_presented += 1;
    }
}

void OnSurfaceChangedCB(OH_NativeXComponent* component, void* window) {
    if (component == nullptr || window == nullptr) {
        return;
    }
    uint64_t width = 0;
    uint64_t height = 0;
    const int32_t size_rc = OH_NativeXComponent_GetXComponentSize(component, window, &width, &height);
    if (size_rc != OH_NATIVEXCOMPONENT_RESULT_SUCCESS || width == 0 || height == 0 ||
        width > kMaxSurfaceDim || height > kMaxSurfaceDim) {
        return;
    }
    auto* native_window = static_cast<OHNativeWindow*>(window);
    std::lock_guard<std::mutex> draw_lock(g_draw_mutex);
    OHNativeWindow* target = nullptr;
    bool dark_mode = false;
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.window = native_window;
        g_state.width = width;
        g_state.height = height;
        target = g_state.window;
        dark_mode = g_state.dark_mode;
    }
    if (target != nullptr && PresentInitialFrame(target, width, height, dark_mode)) {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.frames_presented += 1;
    }
}

void OnSurfaceDestroyedCB(OH_NativeXComponent* component, void* window) {
    (void)component;
    std::lock_guard<std::mutex> draw_lock(g_draw_mutex);
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        if (g_state.window == window || window == nullptr) {
            g_state.window = nullptr;
            g_state.width = 0;
            g_state.height = 0;
        }
    }
    FORMA_LOGW("FORMA_OHOS_SURFACE_DESTROYED");
}

void DispatchTouchEventCB(OH_NativeXComponent* component, void* window) {
    if (component == nullptr || window == nullptr) {
        return;
    }
    OH_NativeXComponent_TouchEvent touch = {};
    if (OH_NativeXComponent_GetTouchEvent(component, window, &touch) != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
        return;
    }
    if (!std::isfinite(touch.x) || !std::isfinite(touch.y)) {
        return;
    }
    std::lock_guard<std::mutex> lock(g_mutex);
    g_state.touch_events += 1;
    if (touch.type == OH_NATIVEXCOMPONENT_DOWN ||
        touch.type == OH_NATIVEXCOMPONENT_UP ||
        touch.type == OH_NATIVEXCOMPONENT_CANCEL) {
        FORMA_LOGW("FORMA_OHOS_TOUCH type=%{public}d x=%{public}.1f y=%{public}.1f",
                   static_cast<int>(touch.type),
                   touch.x,
                   touch.y);
    }
}

OH_NativeXComponent_Callback g_xc_callback = {
    .OnSurfaceCreated = OnSurfaceCreatedCB,
    .OnSurfaceChanged = OnSurfaceChangedCB,
    .OnSurfaceDestroyed = OnSurfaceDestroyedCB,
    .DispatchTouchEvent = DispatchTouchEventCB,
};

napi_value MakeBool(napi_env env, bool value) {
    napi_value out = nullptr;
    if (napi_get_boolean(env, value, &out) != napi_ok) {
        return nullptr;
    }
    return out;
}

napi_value JsOnAvoidArea(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeBool(env, false);
    }
    size_t len = 0;
    if (napi_get_value_string_utf8(env, args[0], nullptr, 0, &len) != napi_ok || len > kMaxAvoidAreaJsonLen) {
        return MakeBool(env, false);
    }
    std::string buf(len + 1, '\0');
    size_t written = 0;
    if (napi_get_value_string_utf8(env, args[0], buf.data(), buf.size(), &written) != napi_ok) {
        return MakeBool(env, false);
    }
    buf.resize(written);
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.last_avoid_area = buf;
    }
    return MakeBool(env, true);
}

napi_value JsOnWindowResize(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 2) {
        return MakeBool(env, false);
    }
    double w_raw = 0.0;
    double h_raw = 0.0;
    if (napi_get_value_double(env, args[0], &w_raw) != napi_ok ||
        napi_get_value_double(env, args[1], &h_raw) != napi_ok) {
        return MakeBool(env, false);
    }
    if (!std::isfinite(w_raw) || !std::isfinite(h_raw) ||
        w_raw <= 0.0 || h_raw <= 0.0 ||
        w_raw > static_cast<double>(kMaxSurfaceDim) ||
        h_raw > static_cast<double>(kMaxSurfaceDim)) {
        return MakeBool(env, false);
    }
    const uint64_t width = static_cast<uint64_t>(w_raw);
    const uint64_t height = static_cast<uint64_t>(h_raw);
    std::lock_guard<std::mutex> draw_lock(g_draw_mutex);
    OHNativeWindow* target = nullptr;
    bool dark_mode = false;
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.width = width;
        g_state.height = height;
        target = g_state.window;
        dark_mode = g_state.dark_mode;
    }
    if (target != nullptr && PresentInitialFrame(target, width, height, dark_mode)) {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.frames_presented += 1;
    }
    return MakeBool(env, true);
}

napi_value JsSetDarkMode(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeBool(env, false);
    }
    bool dark = false;
    if (napi_get_value_bool(env, args[0], &dark) != napi_ok) {
        return MakeBool(env, false);
    }
    std::lock_guard<std::mutex> draw_lock(g_draw_mutex);
    OHNativeWindow* target = nullptr;
    uint64_t width = 0;
    uint64_t height = 0;
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.dark_mode = dark;
        target = g_state.window;
        width = g_state.width;
        height = g_state.height;
    }
    if (target != nullptr && width > 0 && height > 0 && PresentInitialFrame(target, width, height, dark)) {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.frames_presented += 1;
    }
    return MakeBool(env, true);
}

napi_value JsExportContinuity(napi_env env, napi_callback_info info) {
    (void)info;
    std::string route;
    std::vector<uint8_t> state_json;
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        route = g_state.route;
        state_json = g_state.state_json;
    }
    const std::vector<uint8_t> packet = EncodeFhmcPacket(route, state_json);
    if (packet.empty()) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    void* out_data = nullptr;
    napi_value ab = nullptr;
    if (napi_create_arraybuffer(env, packet.size(), &out_data, &ab) != napi_ok || out_data == nullptr) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    std::memcpy(out_data, packet.data(), packet.size());
    return ab;
}

napi_value JsRestoreContinuity(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeBool(env, false);
    }
    bool is_ab = false;
    if (napi_is_arraybuffer(env, args[0], &is_ab) != napi_ok || !is_ab) {
        return MakeBool(env, false);
    }
    void* raw = nullptr;
    size_t byte_len = 0;
    if (napi_get_arraybuffer_info(env, args[0], &raw, &byte_len) != napi_ok) {
        return MakeBool(env, false);
    }
    std::string route;
    std::vector<uint8_t> state_json;
    if (!ValidateAndParseFhmc(static_cast<const uint8_t*>(raw), byte_len, &route, &state_json)) {
        return MakeBool(env, false);
    }
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        g_state.route = std::move(route);
        g_state.state_json = std::move(state_json);
    }
    return MakeBool(env, true);
}

napi_value JsGetStatus(napi_env env, napi_callback_info info) {
    (void)info;
    char buf[256] = {};
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        std::snprintf(buf,
                      sizeof(buf),
                      "{\"w\":%llu,\"h\":%llu,\"dark\":%s,\"frames\":%llu,\"touches\":%llu,\"rustSo\":%s}",
                      static_cast<unsigned long long>(g_state.width),
                      static_cast<unsigned long long>(g_state.height),
                      g_state.dark_mode ? "true" : "false",
                      static_cast<unsigned long long>(g_state.frames_presented),
                      static_cast<unsigned long long>(g_state.touch_events),
                      g_state.rust_so_loaded ? "true" : "false");
    }
    napi_value out = nullptr;
    if (napi_create_string_utf8(env, buf, NAPI_AUTO_LENGTH, &out) != napi_ok) {
        return nullptr;
    }
    return out;
}

napi_value Init(napi_env env, napi_value exports) {
    napi_property_descriptor desc[] = {
        {"onAvoidArea", nullptr, JsOnAvoidArea, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onWindowResize", nullptr, JsOnWindowResize, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"setDarkMode", nullptr, JsSetDarkMode, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"exportContinuity", nullptr, JsExportContinuity, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"restoreContinuity", nullptr, JsRestoreContinuity, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"getStatus", nullptr, JsGetStatus, nullptr, nullptr, nullptr, napi_default, nullptr},
    };
    const napi_status def_rc =
        napi_define_properties(env, exports, sizeof(desc) / sizeof(desc[0]), desc);
    if (def_rc != napi_ok) {
        FORMA_LOGE("napi_define_properties failed rc=%{public}d", static_cast<int>(def_rc));
        (void)napi_throw_error(env, nullptr, "forma_ohos_host napi_define_properties failed");
        return nullptr;
    }

    // Bind native XComponent callbacks when loaded via XComponent({ libraryname: 'forma_ohos_host' }).
    napi_value export_instance = nullptr;
    if (napi_get_named_property(env, exports, OH_NATIVE_XCOMPONENT_OBJ, &export_instance) == napi_ok &&
        export_instance != nullptr) {
        OH_NativeXComponent* native_xc = nullptr;
        const napi_status unwrap_rc =
            napi_unwrap(env, export_instance, reinterpret_cast<void**>(&native_xc));
        if (unwrap_rc == napi_ok && native_xc != nullptr) {
            const int32_t reg_rc = OH_NativeXComponent_RegisterCallback(native_xc, &g_xc_callback);
            if (reg_rc != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
                FORMA_LOGE("OH_NativeXComponent_RegisterCallback failed rc=%{public}d", reg_rc);
            }
        } else {
            bool pending = false;
            if (napi_is_exception_pending(env, &pending) == napi_ok && pending) {
                napi_value exc = nullptr;
                (void)napi_get_and_clear_last_exception(env, &exc);
            }
        }
    }

    bool should_log_ready = false;
    bool rust_loaded = false;
    {
        std::lock_guard<std::mutex> lock(g_mutex);
        if (!g_state.ready_logged) {
            g_state.ready_logged = true;
            should_log_ready = true;
        }
    }
    if (should_log_ready) {
        dlerror();
        void* rust_handle = dlopen("libforma_ohos_napi.so", RTLD_LAZY);
        rust_loaded = (rust_handle != nullptr);
        {
            std::lock_guard<std::mutex> lock(g_mutex);
            g_state.rust_so_loaded = rust_loaded;
        }
        FORMA_LOGW("FORMA_OHOS_HOST_READY rust_so=%{public}d", rust_loaded ? 1 : 0);
    }

    return exports;
}

napi_module g_module = {
    .nm_version = 1,
    .nm_flags = 0,
    .nm_filename = nullptr,
    .nm_register_func = Init,
    .nm_modname = "forma_ohos_host",
    .nm_priv = nullptr,
    .reserved = {nullptr},
};

} // namespace

extern "C" __attribute__((constructor)) void RegisterFormaOhosHostModule(void) {
    napi_module_register(&g_module);
}
