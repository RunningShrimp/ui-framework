#include <ace/xcomponent/native_interface_xcomponent.h>
#include <arkui/ui_input_event.h>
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

#include <limits.h>
#include <math.h>
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

namespace {

constexpr unsigned int kLogDomain = 0xF026;
constexpr const char* kLogTag = "FORMA_OHOS";
constexpr uint64_t kMaxSurfaceDim = 8192;
constexpr size_t kMaxAvoidAreaJsonLen = 4096;
constexpr size_t kMaxFoldCreasesJsonLen = 2048;
constexpr size_t kMaxTextInputLen = 4096;
constexpr size_t kMaxLocaleTagLen = 64;
constexpr size_t kMaxPendingA11yActions = 16;
constexpr size_t kMaxHostWindows = 16;
constexpr size_t kMaxContinuityBytes = 128 * 1024;
constexpr size_t kMaxAxSnapshotBytes = 1024 * 1024;
constexpr int kFenceTimeoutMs = 1000;
constexpr int32_t kErrAbiMismatch = -10;
constexpr int32_t kErrNodeContentNullHandle = -1;
constexpr int32_t kErrNodeContentInvalidArg = -2;
constexpr int32_t kErrNodeContentUnavailable = -4;
// Disjoint from Rust C-ABI error codes (-1..-10) so callers can distinguish JS glue failures.
constexpr int32_t kErrJsInvalidArg = -101;
constexpr int32_t kErrJsUnavailable = -102;
constexpr int32_t kA11yResultFailed = -1;
constexpr uint32_t kA11yActionClick = 0x00000010u;
constexpr uint32_t kA11yActionLongClick = 0x00000020u;
constexpr uint32_t kA11yActionGainFocus = 0x00000040u;
constexpr uint32_t kA11yActionClearFocus = 0x00000080u;
constexpr uint32_t kA11yActionScrollForward = 0x00000100u;
constexpr uint32_t kA11yActionScrollBackward = 0x00000200u;
constexpr uint32_t kA11yActionSetText = 0x00004000u;

#define FORMA_LOGW(...) ((void)OH_LOG_Print(LOG_APP, LOG_WARN, kLogDomain, kLogTag, __VA_ARGS__))
#define FORMA_LOGE(...) ((void)OH_LOG_Print(LOG_APP, LOG_ERROR, kLogDomain, kLogTag, __VA_ARGS__))

struct FormaOhosAppearance {
    uint32_t form_factor;
    uint32_t dark;
    uint32_t contrast_mode;
    uint32_t reduced_motion;
};
static_assert(sizeof(FormaOhosAppearance) == 16, "FormaOhosAppearance size mismatch");
static_assert(alignof(FormaOhosAppearance) == 4, "FormaOhosAppearance align mismatch");

using FormaOhosNodeContentMountFn = int32_t (*)(uint64_t content_handle,
                                                uint64_t window_id,
                                                uint64_t view_id,
                                                float x,
                                                float y,
                                                float width,
                                                float height,
                                                float clip_radius,
                                                int32_t z_order,
                                                uint8_t hidden);
using FormaOhosNodeContentSyncFn = FormaOhosNodeContentMountFn;
using FormaOhosNodeContentUnmountFn = int32_t (*)(uint64_t content_handle,
                                                  uint64_t window_id,
                                                  uint64_t view_id);

struct FormaOhosNodeContentHooks {
    FormaOhosNodeContentMountFn mount;
    FormaOhosNodeContentSyncFn sync;
    FormaOhosNodeContentUnmountFn unmount;
};
static_assert(sizeof(FormaOhosNodeContentHooks) == 3 * sizeof(void*),
              "FormaOhosNodeContentHooks size mismatch");

struct FormaOhosTouchPoint {
    uint32_t pointer_id;
    float x;
    float y;
    float pressure;
    uint8_t kind;
    uint8_t reserved[3];
};
static_assert(sizeof(FormaOhosTouchPoint) == 20, "FormaOhosTouchPoint size mismatch");
static_assert(alignof(FormaOhosTouchPoint) == 4, "FormaOhosTouchPoint align mismatch");

struct FormaOhosImeCursorRect {
    float x;
    float y;
    float width;
    float height;
};
static_assert(sizeof(FormaOhosImeCursorRect) == 16, "FormaOhosImeCursorRect size mismatch");
static_assert(alignof(FormaOhosImeCursorRect) == 4, "FormaOhosImeCursorRect align mismatch");

// Dynamically resolved OpenHarmony IMEKit (`libohinputmethod.so`) and ArkUI AccessibilityProvider
// (`libace_ndk.z.so`, API 13+) symbols; avoids hard DT_NEEDED entries so API 12 loads cleanly.
struct OhosImeNativeApi {
    void* handle = nullptr;
    int32_t (*controller_attach)(void* text_editor_proxy, void* attach_options, void** input_method_proxy) = nullptr;
    int32_t (*controller_detach)(void* input_method_proxy) = nullptr;
    void* (*cursor_info_create)(double left, double top, double width, double height) = nullptr;
    void (*cursor_info_destroy)(void* cursor_info) = nullptr;
    int32_t (*proxy_notify_cursor_update)(void* input_method_proxy, void* cursor_info) = nullptr;
};

struct OhosA11yProviderCallbacks {
    int32_t (*find_node_infos_by_id)(int64_t element_id, uint32_t mode, int32_t request_id, void* element_list);
    int32_t (*find_node_infos_by_text)(int64_t element_id, const char* text, int32_t request_id, void* element_list);
    int32_t (*find_focused_node)(int64_t element_id, uint32_t focus_type, int32_t request_id, void* element_info);
    int32_t (*find_next_focus_node)(int64_t element_id, uint32_t direction, int32_t request_id, void* element_info);
    int32_t (*execute_action)(int64_t element_id, uint32_t action, void* action_arguments, int32_t request_id);
    int32_t (*clear_focused_node)(void);
    int32_t (*get_node_cursor_position)(int64_t element_id, int32_t request_id, int32_t* index);
};

struct OhosA11yNativeApi {
    void* handle = nullptr;
    int32_t (*get_native_provider)(OH_NativeXComponent* component, void** provider) = nullptr;
    int32_t (*register_callback)(void* provider, OhosA11yProviderCallbacks* callbacks) = nullptr;
    int32_t (*find_action_arg_by_key)(void* action_arguments, const char* key, char** value) = nullptr;
};

struct OhosNodeContentNativeApi {
    void* handle = nullptr;
    int32_t (*add_node)(void* content, void* child) = nullptr;
    int32_t (*remove_node)(void* content, void* child) = nullptr;
};

struct PendingA11yAction {
    uint64_t element_id = 0;
    uint32_t action = 0;
    char* text = nullptr;
    size_t text_len = 0;
};

struct RustOhosApi {
    uint32_t (*abi_version)(void) = nullptr;
    int32_t (*abi_handshake)(uint32_t expected_version) = nullptr;
    int32_t (*create)(uint32_t width, uint32_t height, uint64_t surface_ptr) = nullptr;
    int32_t (*close)(uint32_t session_id) = nullptr;
    int32_t (*resize)(uint32_t session_id, uint32_t width, uint32_t height) = nullptr;
    int32_t (*pointer)(uint32_t session_id, uint8_t kind, float x, float y, uint8_t button) = nullptr;
    int32_t (*pointer_batch)(uint32_t session_id, const FormaOhosTouchPoint* points_ptr, size_t count) = nullptr;
    int32_t (*on_axis)(uint32_t session_id, float delta_x, float delta_y) = nullptr;
    int32_t (*on_hover)(uint32_t session_id, uint8_t is_hover, float x, float y) = nullptr;
    int32_t (*clipboard_set_image_rgba)(uint32_t session_id, uint32_t width, uint32_t height, const uint8_t* rgba_ptr, size_t rgba_len) = nullptr;
    int64_t (*clipboard_get_image_rgba)(uint32_t session_id, uint8_t* out_buf, size_t out_cap, uint32_t* out_w, uint32_t* out_h) = nullptr;
    int32_t (*udmf_validate_payload)(const uint8_t* text_ptr, size_t text_len, const uint8_t* uri_ptr, size_t uri_len, float x, float y) = nullptr;
    int64_t (*tick)(uint32_t session_id) = nullptr;
    int32_t (*set_dark_mode)(uint32_t session_id, uint8_t dark) = nullptr;
    int32_t (*set_appearance)(uint32_t session_id, const FormaOhosAppearance* appearance) = nullptr;
    int32_t (*on_avoid_area)(uint32_t session_id, const uint8_t* json_ptr, size_t json_len) = nullptr;
    int32_t (*on_fold_posture)(uint32_t session_id, uint8_t is_foldable, uint8_t state, float x, float y, float width, float height) = nullptr;
    int32_t (*on_fold_creases)(uint32_t session_id, uint8_t is_foldable, uint8_t state, const uint8_t* json_ptr, size_t json_len) = nullptr;
    int32_t (*set_scale_factor)(uint32_t session_id, float scale_factor) = nullptr;
    int32_t (*on_back_press)(uint32_t session_id) = nullptr;
    int32_t (*on_key)(uint32_t session_id, int32_t keycode, uint32_t modifiers, uint8_t pressed) = nullptr;
    int32_t (*on_composition)(uint32_t session_id, uint8_t phase, const uint8_t* text_ptr, size_t text_len) = nullptr;
    int32_t (*on_text_input)(uint32_t session_id, const uint8_t* text_ptr, size_t text_len) = nullptr;
    int32_t (*ime_commit_v3)(uint32_t session_id, const uint8_t* utf8_ptr, size_t utf8_len, int32_t cursor, int32_t composing_start, int32_t composing_end) = nullptr;
    int32_t (*validate_locale)(const uint8_t* utf8_ptr, size_t utf8_len) = nullptr;
    int32_t (*set_locale)(uint32_t session_id, const uint8_t* locale_ptr, size_t locale_len) = nullptr;
    int32_t (*get_ime_cursor_rect)(uint32_t session_id, FormaOhosImeCursorRect* out_rect) = nullptr;
    int32_t (*ax_perform_action)(uint32_t session_id, uint64_t element_id, uint32_t action_code, const uint8_t* text_ptr, size_t text_len) = nullptr;
    int32_t (*mount_demo)(uint32_t session_id, uint8_t dark) = nullptr;
    int64_t (*render_rgba)(uint32_t session_id, uint8_t* out_buf, size_t out_cap, uint32_t* out_w, uint32_t* out_h) = nullptr;
    int64_t (*export_fhmc)(uint32_t session_id, uint8_t* out_buf, size_t out_cap) = nullptr;
    int32_t (*restore_fhmc)(uint32_t session_id, const uint8_t* data_ptr, size_t data_len) = nullptr;
    int64_t (*ax_count)(uint32_t session_id) = nullptr;
    int32_t (*get_ax_snapshot_v3)(uint32_t session_id, uint8_t* out_ptr, size_t out_len) = nullptr;
    int32_t (*node_content_register)(const FormaOhosNodeContentHooks* hooks) = nullptr;
    int32_t (*node_content_mount)(uint64_t content_handle, uint64_t window_id, uint64_t view_id, float x, float y, float width, float height, float clip_radius, int32_t z_order, uint8_t hidden) = nullptr;
    int32_t (*node_content_sync)(uint64_t content_handle, uint64_t window_id, uint64_t view_id, float x, float y, float width, float height, float clip_radius, int32_t z_order, uint8_t hidden) = nullptr;
    int32_t (*node_content_unmount)(uint64_t content_handle, uint64_t window_id, uint64_t view_id) = nullptr;
};

class MutexGuard {
public:
    explicit MutexGuard(pthread_mutex_t& mutex) : mutex_(mutex) {
        (void)pthread_mutex_lock(&mutex_);
    }
    ~MutexGuard() {
        (void)pthread_mutex_unlock(&mutex_);
    }
    MutexGuard(const MutexGuard&) = delete;
    MutexGuard& operator=(const MutexGuard&) = delete;

private:
    pthread_mutex_t& mutex_;
};

template <typename T>
class OwnedArray {
public:
    OwnedArray() = default;
    ~OwnedArray() {
        free(ptr_);
    }
    OwnedArray(const OwnedArray&) = delete;
    OwnedArray& operator=(const OwnedArray&) = delete;

    bool alloc(size_t count) {
        free(ptr_);
        ptr_ = nullptr;
        size_ = 0;
        if (count == 0) {
            return true;
        }
        if (count > SIZE_MAX / sizeof(T)) {
            return false;
        }
        void* raw = malloc(count * sizeof(T));
        if (raw == nullptr) {
            return false;
        }
        ptr_ = static_cast<T*>(raw);
        size_ = count;
        return true;
    }

    T* data() { return ptr_; }
    const T* data() const { return ptr_; }
    size_t size() const { return size_; }

private:
    T* ptr_ = nullptr;
    size_t size_ = 0;
};

struct HostState {
    OHNativeWindow* window = nullptr;
    uint32_t session_id = 0;
    uint64_t width = 0;
    uint64_t height = 0;
    uint32_t render_w = 0;
    uint32_t render_h = 0;
    bool dark_mode = false;
    bool is_pc_form_factor = false;
    uint32_t contrast_mode = 0;
    bool reduced_motion = false;
    FormaOhosAppearance applied_appearance = {};
    bool has_applied_appearance = false;
    bool rust_so_loaded = false;
    uint32_t modifier_state = 0;
    uint64_t frames_presented = 0;
    uint64_t touch_events = 0;
    uint64_t key_events = 0;
    uint64_t mouse_events = 0;
    uint64_t axis_events = 0;
    float last_mouse_x = 0.0f;
    float last_mouse_y = 0.0f;
    int64_t last_ax_count = 0;
    bool surface_attached = false;
    uint8_t* saved_fhmc = nullptr;
    size_t saved_fhmc_len = 0;
    uint64_t saved_fhmc_seq = 0;
    char pending_avoid_area[kMaxAvoidAreaJsonLen + 1] = {};
    size_t pending_avoid_len = 0;
    uint64_t pending_avoid_seq = 0;
    uint64_t pending_fold_order_seq = 0;
    bool has_pending_fold_posture = false;
    uint8_t pending_fold_is_foldable = 0;
    uint8_t pending_fold_state = 0;
    float pending_fold_x = 0.0f;
    float pending_fold_y = 0.0f;
    float pending_fold_w = 0.0f;
    float pending_fold_h = 0.0f;
    uint64_t pending_fold_seq = 0;
    bool has_pending_fold_creases = false;
    uint8_t pending_creases_is_foldable = 0;
    uint8_t pending_creases_state = 0;
    char pending_fold_creases[kMaxFoldCreasesJsonLen + 1] = {};
    size_t pending_fold_creases_len = 0;
    uint64_t pending_fold_creases_seq = 0;
    bool has_pending_scale_factor = false;
    float pending_scale_factor = 1.0f;
    float display_scale = 1.0f;
    uint64_t pending_scale_seq = 0;
    bool has_pending_locale = false;
    char pending_locale[kMaxLocaleTagLen + 1] = {};
    size_t pending_locale_len = 0;
    uint64_t pending_locale_seq = 0;
    void* ime_proxy = nullptr;
    bool ime_bound = false;
    int32_t ime_attach_rc = kErrJsUnavailable;
    void* a11y_provider = nullptr;
    bool a11y_callbacks_registered = false;
    bool a11y_bound = false;
    int32_t a11y_provider_rc = kErrJsUnavailable;
    PendingA11yAction pending_a11y_actions[kMaxPendingA11yActions] = {};
    size_t pending_a11y_count = 0;
};

struct HostWindowSlot {
    bool in_use = false;
    uint64_t window_id = 0;
    OH_NativeXComponent* component = nullptr;
    HostState state = {};
};

struct HostWindowTable {
    HostWindowSlot slots[kMaxHostWindows] = {};
    uint64_t primary_window_id = 0;
    uint64_t next_window_id = 1;
    bool rust_so_loaded = false;
};

pthread_once_t g_rust_init_once = PTHREAD_ONCE_INIT;
pthread_once_t g_ime_a11y_init_once = PTHREAD_ONCE_INIT;
pthread_once_t g_node_content_init_once = PTHREAD_ONCE_INIT;
RustOhosApi g_rust_api;
OhosImeNativeApi g_ime_api;
OhosA11yNativeApi g_a11y_api;
OhosNodeContentNativeApi g_node_content_api;
// Strict leaf lock: never acquire g_mutex or g_draw_mutex while holding g_tsfn_mutex,
// and never acquire g_tsfn_mutex while holding g_mutex or g_draw_mutex.
pthread_mutex_t g_tsfn_mutex = PTHREAD_MUTEX_INITIALIZER;
napi_threadsafe_function g_a11y_tsfn = nullptr;
napi_env g_a11y_tsfn_env = nullptr;
uintptr_t g_a11y_tsfn_gen = 0;
uintptr_t g_a11y_tsfn_next_gen = 0;
bool g_rust_api_ready = false;

// Lock order: always acquire g_draw_mutex before g_mutex (never reverse).
// Holding g_draw_mutex across Rust session/draw calls blocks OnSurfaceDestroyedCB
// until in-flight draws finish (avoiding non-thread-safe OHNativeWindow calls and
// use-after-close of session_id) while keeping g_mutex free during rendering/poll.
pthread_mutex_t g_draw_mutex = PTHREAD_MUTEX_INITIALIZER;
pthread_mutex_t g_mutex = PTHREAD_MUTEX_INITIALIZER;
HostWindowTable g_windows;

void ClearPendingA11yActionsLocked(HostState& state) {
    // Caller must hold g_mutex.
    for (size_t i = 0; i < state.pending_a11y_count; ++i) {
        free(state.pending_a11y_actions[i].text);
        state.pending_a11y_actions[i] = {};
    }
    state.pending_a11y_count = 0;
}

HostWindowSlot* FindSlotByWindowIdLocked(uint64_t window_id) {
    // Caller must hold g_mutex.
    if (window_id == 0) {
        return nullptr;
    }
    for (size_t i = 0; i < kMaxHostWindows; ++i) {
        if (g_windows.slots[i].in_use && g_windows.slots[i].window_id == window_id) {
            return &g_windows.slots[i];
        }
    }
    return nullptr;
}

HostWindowSlot* FindSlotByComponentLocked(OH_NativeXComponent* component) {
    // Caller must hold g_mutex.
    if (component == nullptr) {
        return nullptr;
    }
    for (size_t i = 0; i < kMaxHostWindows; ++i) {
        if (g_windows.slots[i].in_use && g_windows.slots[i].component == component) {
            return &g_windows.slots[i];
        }
    }
    return nullptr;
}

HostWindowSlot* FindSlotByWindowPtrLocked(void* window) {
    // Caller must hold g_mutex.
    if (window == nullptr) {
        return nullptr;
    }
    for (size_t i = 0; i < kMaxHostWindows; ++i) {
        if (g_windows.slots[i].in_use && g_windows.slots[i].state.window == window) {
            return &g_windows.slots[i];
        }
    }
    return nullptr;
}

HostWindowSlot* FindSlotForEventLocked(OH_NativeXComponent* component, void* window) {
    // Caller must hold g_mutex.
    if (component != nullptr) {
        return FindSlotByComponentLocked(component);
    }
    return FindSlotByWindowPtrLocked(window);
}

HostWindowSlot* FindSlotForDestroyLocked(OH_NativeXComponent* component, void* window) {
    // Caller must hold g_mutex.
    if (component != nullptr) {
        return FindSlotByComponentLocked(component);
    }
    return FindSlotByWindowPtrLocked(window);
}

size_t CountActiveWindowsLocked() {
    // Caller must hold g_mutex.
    size_t count = 0;
    for (size_t i = 0; i < kMaxHostWindows; ++i) {
        if (g_windows.slots[i].in_use) {
            count += 1;
        }
    }
    return count;
}

HostWindowSlot* AllocSlotLocked(OH_NativeXComponent* component) {
    // Caller must hold g_mutex.
    for (size_t i = 0; i < kMaxHostWindows; ++i) {
        HostWindowSlot& slot = g_windows.slots[i];
        if (!slot.in_use) {
            const uint64_t wid = g_windows.next_window_id;
            if (wid == 0 || wid == UINT64_MAX) {
                FORMA_LOGE("HostWindowTable window_id exhausted");
                return nullptr;
            }
            g_windows.next_window_id = wid + 1;
            slot = {};
            slot.in_use = true;
            slot.window_id = wid;
            slot.component = component;
            slot.state.rust_so_loaded = g_windows.rust_so_loaded;
            if (g_windows.primary_window_id == 0) {
                g_windows.primary_window_id = wid;
            }
            return &slot;
        }
    }
    FORMA_LOGE("HostWindowTable full max=%{public}zu", kMaxHostWindows);
    return nullptr;
}

HostWindowSlot* GetOrAllocPrimarySlotLocked() {
    // Caller must hold g_mutex.
    HostWindowSlot* primary = FindSlotByWindowIdLocked(g_windows.primary_window_id);
    if (primary != nullptr) {
        return primary;
    }
    for (size_t i = 0; i < kMaxHostWindows; ++i) {
        if (g_windows.slots[i].in_use) {
            g_windows.primary_window_id = g_windows.slots[i].window_id;
            return &g_windows.slots[i];
        }
    }
    return AllocSlotLocked(nullptr);
}

HostWindowSlot* FindOrAllocSlotByComponentLocked(OH_NativeXComponent* component, void* window) {
    // Caller must hold g_mutex.
    if (component != nullptr) {
        HostWindowSlot* by_comp = FindSlotByComponentLocked(component);
        if (by_comp != nullptr) {
            return by_comp;
        }
    }
    if (window != nullptr) {
        HostWindowSlot* by_win = FindSlotByWindowPtrLocked(window);
        if (by_win != nullptr && (by_win->component == nullptr || by_win->component == component)) {
            if (component != nullptr && by_win->component == nullptr) {
                by_win->component = component;
            }
            return by_win;
        }
    }
    if (component != nullptr) {
        HostWindowSlot* primary = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        if (primary != nullptr &&
            primary->component == nullptr &&
            primary->state.window == nullptr &&
            primary->state.session_id == 0) {
            primary->component = component;
            return primary;
        }
    }
    return AllocSlotLocked(component);
}

template <typename Fn>
bool LoadSym(void* handle, const char* name, Fn* out) {
    dlerror();
    void* sym = dlsym(handle, name);
    if (sym == nullptr) {
        const char* err = dlerror();
        FORMA_LOGE("dlsym(%{public}s) failed: %{public}s", name, err ? err : "null");
        return false;
    }
    static_assert(sizeof(Fn) == sizeof(void*), "function pointer size mismatch");
    memcpy(out, &sym, sizeof(Fn));
    return true;
}

template <typename Fn>
void OptionalSym(void* handle, const char* name, Fn* out) {
    dlerror();
    void* sym = dlsym(handle, name);
    if (sym != nullptr) {
        static_assert(sizeof(Fn) == sizeof(void*), "function pointer size mismatch");
        memcpy(out, &sym, sizeof(Fn));
    }
}

static void InitNodeContentApiOnce() {
    dlerror();
    void* ace_handle = dlopen("libace_ndk.z.so", RTLD_LAZY);
    if (ace_handle != nullptr) {
        g_node_content_api.handle = ace_handle;
        OptionalSym(ace_handle, "OH_ArkUI_NodeContent_AddNode", &g_node_content_api.add_node);
        OptionalSym(ace_handle, "OH_ArkUI_NodeContent_RemoveNode", &g_node_content_api.remove_node);
    }
}

void EnsureNodeContentApiLoaded() {
    (void)pthread_once(&g_node_content_init_once, InitNodeContentApiOnce);
}

int32_t MountNodeContentHook(uint64_t content_handle,
                             uint64_t window_id,
                             uint64_t view_id,
                             float x,
                             float y,
                             float width,
                             float height,
                             float clip_radius,
                             int32_t z_order,
                             uint8_t hidden) {
    (void)z_order;
    if (content_handle == 0) {
        return kErrNodeContentNullHandle;
    }
    if (view_id == 0 ||
        !isfinite(x) || !isfinite(y) || !isfinite(width) || !isfinite(height) ||
        !isfinite(clip_radius) || width < 0.0f || height < 0.0f || clip_radius < 0.0f ||
        hidden > 1) {
        return kErrNodeContentInvalidArg;
    }
    EnsureNodeContentApiLoaded();
    FORMA_LOGW("FORMA_OHOS_NODE_CONTENT_MOUNT_PENDING win=%{public}llu view=%{public}llu add_sym=%{public}d",
               static_cast<unsigned long long>(window_id),
               static_cast<unsigned long long>(view_id),
               g_node_content_api.add_node != nullptr ? 1 : 0);
    // Live ArkUI_NodeHandle registry is PENDING-HARDWARE-OHOS; never fake success.
    return kErrNodeContentUnavailable;
}

int32_t SyncNodeContentHook(uint64_t content_handle,
                            uint64_t window_id,
                            uint64_t view_id,
                            float x,
                            float y,
                            float width,
                            float height,
                            float clip_radius,
                            int32_t z_order,
                            uint8_t hidden) {
    (void)z_order;
    if (content_handle == 0) {
        return kErrNodeContentNullHandle;
    }
    if (view_id == 0 ||
        !isfinite(x) || !isfinite(y) || !isfinite(width) || !isfinite(height) ||
        !isfinite(clip_radius) || width < 0.0f || height < 0.0f || clip_radius < 0.0f ||
        hidden > 1) {
        return kErrNodeContentInvalidArg;
    }
    EnsureNodeContentApiLoaded();
    FORMA_LOGW("FORMA_OHOS_NODE_CONTENT_SYNC_PENDING win=%{public}llu view=%{public}llu add_sym=%{public}d",
               static_cast<unsigned long long>(window_id),
               static_cast<unsigned long long>(view_id),
               g_node_content_api.add_node != nullptr ? 1 : 0);
    return kErrNodeContentUnavailable;
}

int32_t UnmountNodeContentHook(uint64_t content_handle,
                               uint64_t window_id,
                               uint64_t view_id) {
    if (content_handle == 0) {
        return kErrNodeContentNullHandle;
    }
    if (view_id == 0) {
        return kErrNodeContentInvalidArg;
    }
    EnsureNodeContentApiLoaded();
    FORMA_LOGW("FORMA_OHOS_NODE_CONTENT_UNMOUNT_PENDING win=%{public}llu view=%{public}llu remove_sym=%{public}d",
               static_cast<unsigned long long>(window_id),
               static_cast<unsigned long long>(view_id),
               g_node_content_api.remove_node != nullptr ? 1 : 0);
    return kErrNodeContentUnavailable;
}

const FormaOhosNodeContentHooks kNodeContentHooks = {
    MountNodeContentHook,
    SyncNodeContentHook,
    UnmountNodeContentHook,
};

static void InitRustApiOnce() {
    constexpr uint32_t kExpectedRustAbiVersion = 3;
    dlerror();
    void* handle = dlopen("libforma_ohos_napi.so", RTLD_LAZY);
    if (handle == nullptr) {
        const char* err = dlerror();
        FORMA_LOGE("dlopen(libforma_ohos_napi.so) failed: %{public}s", err ? err : "unknown");
        FORMA_LOGW("FORMA_OHOS_HOST_READY rust_so=0");
        return;
    }
    RustOhosApi api = {};
    // Probe version before loading v3-only symbols so v2 .so binaries fail with a clear mismatch log.
    if (!LoadSym(handle, "forma_ohos_abi_version", &api.abi_version)) {
        (void)dlclose(handle);
        FORMA_LOGW("FORMA_OHOS_HOST_READY rust_so=0");
        return;
    }
    const uint32_t abi_ver = api.abi_version();
    if (abi_ver != kExpectedRustAbiVersion) {
        FORMA_LOGE("forma_ohos_abi_version mismatch rc=%{public}d got=%{public}u expected=%{public}u",
                   kErrAbiMismatch,
                   abi_ver,
                   kExpectedRustAbiVersion);
        (void)dlclose(handle);
        FORMA_LOGW("FORMA_OHOS_HOST_READY rust_so=0");
        return;
    }
    const bool syms_ok =
        LoadSym(handle, "forma_ohos_abi_handshake", &api.abi_handshake) &&
        LoadSym(handle, "forma_ohos_session_create", &api.create) &&
        LoadSym(handle, "forma_ohos_session_close", &api.close) &&
        LoadSym(handle, "forma_ohos_session_resize", &api.resize) &&
        LoadSym(handle, "forma_ohos_session_pointer", &api.pointer) &&
        LoadSym(handle, "forma_ohos_session_tick", &api.tick) &&
        LoadSym(handle, "forma_ohos_session_set_dark_mode", &api.set_dark_mode) &&
        LoadSym(handle, "forma_ohos_session_set_appearance", &api.set_appearance) &&
        LoadSym(handle, "forma_ohos_session_on_avoid_area", &api.on_avoid_area) &&
        LoadSym(handle, "forma_ohos_session_on_fold_posture", &api.on_fold_posture) &&
        LoadSym(handle, "forma_ohos_session_on_key", &api.on_key) &&
        LoadSym(handle, "forma_ohos_session_on_composition", &api.on_composition) &&
        LoadSym(handle, "forma_ohos_session_on_text_input", &api.on_text_input) &&
        LoadSym(handle, "forma_ohos_session_ime_commit_v3", &api.ime_commit_v3) &&
        LoadSym(handle, "forma_ohos_session_mount_demo", &api.mount_demo) &&
        LoadSym(handle, "forma_ohos_session_render_rgba", &api.render_rgba) &&
        LoadSym(handle, "forma_ohos_session_export_fhmc", &api.export_fhmc) &&
        LoadSym(handle, "forma_ohos_session_restore_fhmc", &api.restore_fhmc) &&
        LoadSym(handle, "forma_ohos_session_ax_count", &api.ax_count) &&
        LoadSym(handle, "forma_ohos_session_get_ax_snapshot_v3", &api.get_ax_snapshot_v3) &&
        LoadSym(handle, "forma_ohos_node_content_register", &api.node_content_register) &&
        LoadSym(handle, "forma_ohos_node_content_mount", &api.node_content_mount) &&
        LoadSym(handle, "forma_ohos_node_content_sync", &api.node_content_sync) &&
        LoadSym(handle, "forma_ohos_node_content_unmount", &api.node_content_unmount);
    bool ok = false;
    if (syms_ok) {
        OptionalSym(handle, "forma_ohos_session_on_fold_creases", &api.on_fold_creases);
        OptionalSym(handle, "forma_ohos_session_set_scale_factor", &api.set_scale_factor);
        OptionalSym(handle, "forma_ohos_session_on_back_press", &api.on_back_press);
        OptionalSym(handle, "forma_ohos_session_pointer_batch", &api.pointer_batch);
        OptionalSym(handle, "forma_ohos_session_on_axis", &api.on_axis);
        OptionalSym(handle, "forma_ohos_session_on_hover", &api.on_hover);
        OptionalSym(handle, "forma_ohos_session_clipboard_set_image_rgba", &api.clipboard_set_image_rgba);
        OptionalSym(handle, "forma_ohos_session_clipboard_get_image_rgba", &api.clipboard_get_image_rgba);
        OptionalSym(handle, "forma_ohos_udmf_validate_payload", &api.udmf_validate_payload);
        OptionalSym(handle, "forma_ohos_validate_locale", &api.validate_locale);
        OptionalSym(handle, "forma_ohos_session_set_locale", &api.set_locale);
        OptionalSym(handle, "forma_ohos_session_get_ime_cursor_rect", &api.get_ime_cursor_rect);
        OptionalSym(handle, "forma_ohos_session_ax_perform_action", &api.ax_perform_action);
        const int32_t hs = api.abi_handshake(kExpectedRustAbiVersion);
        if (hs == 0) {
            // Register ArkUI_NodeContent hooks outside g_mutex before exposing g_rust_api_ready.
            const int32_t nc_rc = api.node_content_register(&kNodeContentHooks);
            if (nc_rc != 0) {
                FORMA_LOGW("forma_ohos_node_content_register failed rc=%{public}d", nc_rc);
            }
            ok = true;
            MutexGuard lock(g_mutex);
            g_rust_api = api;
            g_rust_api_ready = true;
            g_windows.rust_so_loaded = true;
            for (size_t i = 0; i < kMaxHostWindows; ++i) {
                if (g_windows.slots[i].in_use) {
                    g_windows.slots[i].state.rust_so_loaded = true;
                }
            }
        } else {
            FORMA_LOGE("forma_ohos_abi_handshake failed rc=%{public}d expected=%{public}u",
                       hs,
                       kExpectedRustAbiVersion);
        }
    }
    if (!ok) {
        (void)dlclose(handle);
    }
    FORMA_LOGW("FORMA_OHOS_HOST_READY rust_so=%{public}d", ok ? 1 : 0);
}

static void InitImeA11yApisOnce() {
    dlerror();
    void* ime_handle = dlopen("libohinputmethod.so", RTLD_LAZY);
    if (ime_handle != nullptr) {
        g_ime_api.handle = ime_handle;
        OptionalSym(ime_handle, "OH_InputMethodController_Attach", &g_ime_api.controller_attach);
        OptionalSym(ime_handle, "OH_InputMethodController_Detach", &g_ime_api.controller_detach);
        OptionalSym(ime_handle, "OH_CursorInfo_Create", &g_ime_api.cursor_info_create);
        OptionalSym(ime_handle, "OH_CursorInfo_Destroy", &g_ime_api.cursor_info_destroy);
        OptionalSym(ime_handle, "OH_InputMethodProxy_NotifyCursorUpdate", &g_ime_api.proxy_notify_cursor_update);
    } else {
        FORMA_LOGW("libohinputmethod.so unavailable; IMEKit ArkTS bridge remains fallback");
    }

    dlerror();
    void* ace_handle = dlopen("libace_ndk.z.so", RTLD_LAZY);
    if (ace_handle != nullptr) {
        g_a11y_api.handle = ace_handle;
        OptionalSym(ace_handle, "OH_NativeXComponent_GetNativeAccessibilityProvider", &g_a11y_api.get_native_provider);
        OptionalSym(ace_handle, "OH_ArkUI_AccessibilityProviderRegisterCallback", &g_a11y_api.register_callback);
        OptionalSym(ace_handle, "OH_ArkUI_FindAccessibilityActionArgumentByKey", &g_a11y_api.find_action_arg_by_key);
    }
}

void EnsureImeA11yApisLoaded() {
    (void)pthread_once(&g_ime_a11y_init_once, InitImeA11yApisOnce);
}

bool IsSupportedA11yAction(uint32_t action) {
    switch (action) {
        case kA11yActionClick:
        case kA11yActionLongClick:
        case kA11yActionGainFocus:
        case kA11yActionClearFocus:
        case kA11yActionScrollForward:
        case kA11yActionScrollBackward:
        case kA11yActionSetText:
            return true;
        default:
            return false;
    }
}

bool IsValidAsciiBcp47Fallback(const char* raw, size_t len) {
    if (raw == nullptr || len == 0 || len > kMaxLocaleTagLen) {
        return false;
    }
    if ((len == 1 && (raw[0] == 'C' || raw[0] == 'c')) ||
        (len == 5 &&
         (raw[0] == 'P' || raw[0] == 'p') &&
         (raw[1] == 'O' || raw[1] == 'o') &&
         (raw[2] == 'S' || raw[2] == 's') &&
         (raw[3] == 'I' || raw[3] == 'i') &&
         (raw[4] == 'X' || raw[4] == 'x'))) {
        return false;
    }
    size_t idx = 0;
    size_t subtag_idx = 0;
    while (idx < len) {
        size_t sub_start = idx;
        while (idx < len && raw[idx] != '-') {
            const unsigned char c = static_cast<unsigned char>(raw[idx]);
            const bool is_alpha = (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z');
            const bool is_digit = (c >= '0' && c <= '9');
            if (subtag_idx == 0 ? !is_alpha : (!is_alpha && !is_digit)) {
                return false;
            }
            idx += 1;
        }
        const size_t sub_len = idx - sub_start;
        if (subtag_idx == 0) {
            if (sub_len < 2 || sub_len > 3) {
                return false;
            }
        } else if (sub_len < 1 || sub_len > 8) {
            return false;
        }
        if (idx < len) {
            if (idx + 1 == len) {
                return false;
            }
            idx += 1; // skip '-'
        }
        subtag_idx += 1;
    }
    return subtag_idx > 0;
}

// Retained for native InputMethod_TextEditorProxy attachment (PENDING-HARDWARE-OHOS);
// JsGetImeCursorRect stays pure read so @kit.IMEKit drives cursor anchoring until then.
[[maybe_unused]] int32_t NotifyImeCursorRectNative(uint64_t window_id, const FormaOhosImeCursorRect& rect) {
    EnsureImeA11yApisLoaded();
    void* proxy = nullptr;
    float scale = 1.0f;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot == nullptr) {
            return kErrJsUnavailable;
        }
        proxy = slot->state.ime_proxy;
        scale = slot->state.display_scale;
    }
    if (!isfinite(scale) || scale <= 0.0f) {
        scale = 1.0f;
    }
    if (proxy == nullptr ||
        g_ime_api.cursor_info_create == nullptr ||
        g_ime_api.cursor_info_destroy == nullptr ||
        g_ime_api.proxy_notify_cursor_update == nullptr) {
        return kErrJsUnavailable;
    }
    void* info = g_ime_api.cursor_info_create(
        static_cast<double>(rect.x * scale),
        static_cast<double>(rect.y * scale),
        static_cast<double>(rect.width * scale),
        static_cast<double>(rect.height * scale));
    if (info == nullptr) {
        return kErrJsUnavailable;
    }
    const int32_t rc = g_ime_api.proxy_notify_cursor_update(proxy, info);
    g_ime_api.cursor_info_destroy(info);
    return rc;
}

int32_t A11yFindNodeInfosByIdCB(int64_t element_id, uint32_t mode, int32_t request_id, void* element_list) {
    (void)element_id;
    (void)mode;
    (void)request_id;
    (void)element_list;
    // Node-list builder setters require API 13+ SDK device verification (PENDING-HARDWARE-OHOS).
    return kA11yResultFailed;
}

int32_t A11yFindNodeInfosByTextCB(int64_t element_id, const char* text, int32_t request_id, void* element_list) {
    (void)element_id;
    (void)text;
    (void)request_id;
    (void)element_list;
    return kA11yResultFailed;
}

int32_t A11yFindFocusedNodeCB(int64_t element_id, uint32_t focus_type, int32_t request_id, void* element_info) {
    (void)element_id;
    (void)focus_type;
    (void)request_id;
    (void)element_info;
    return kA11yResultFailed;
}

int32_t A11yFindNextFocusNodeCB(int64_t element_id, uint32_t direction, int32_t request_id, void* element_info) {
    (void)element_id;
    (void)direction;
    (void)request_id;
    (void)element_info;
    return kA11yResultFailed;
}

int32_t A11yExecuteActionCB(int64_t element_id, uint32_t action, void* action_arguments, int32_t request_id) {
    (void)request_id;
    if (element_id < 0 || !IsSupportedA11yAction(action)) {
        return kA11yResultFailed;
    }
    char* copied_text = nullptr;
    size_t copied_len = 0;
    if (action == kA11yActionSetText) {
        if (action_arguments == nullptr || g_a11y_api.find_action_arg_by_key == nullptr) {
            return kA11yResultFailed;
        }
        char* raw_text = nullptr;
        if (g_a11y_api.find_action_arg_by_key(action_arguments, "setText", &raw_text) != 0 ||
            raw_text == nullptr) {
            return kA11yResultFailed;
        }
        const size_t len = strnlen(raw_text, kMaxTextInputLen + 1);
        if (len > kMaxTextInputLen) {
            return kA11yResultFailed;
        }
        copied_text = static_cast<char*>(malloc(len + 1));
        if (copied_text == nullptr) {
            return kA11yResultFailed;
        }
        if (len > 0) {
            memcpy(copied_text, raw_text, len);
        }
        copied_text[len] = '\0';
        copied_len = len;
    }

    // IPC thread only enqueues under g_mutex; never acquires g_draw_mutex or touches thread_local HOST.
    // OpenHarmony API 13+ callback ABI carries no provider/window user-data, so target the
    // active primary slot (or first registered live slot) until per-provider dispatch exists.
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* target_slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        if (target_slot == nullptr ||
            !target_slot->state.a11y_callbacks_registered ||
            target_slot->state.session_id == 0) {
            target_slot = nullptr;
            for (size_t i = 0; i < kMaxHostWindows; ++i) {
                HostWindowSlot& candidate = g_windows.slots[i];
                if (candidate.in_use &&
                    candidate.state.a11y_callbacks_registered &&
                    candidate.state.session_id != 0) {
                    target_slot = &candidate;
                    break;
                }
            }
        }
        if (!g_rust_api_ready ||
            g_rust_api.ax_perform_action == nullptr ||
            target_slot == nullptr ||
            target_slot->state.session_id == 0 ||
            target_slot->state.pending_a11y_count >= kMaxPendingA11yActions) {
            free(copied_text);
            return kA11yResultFailed;
        }
        PendingA11yAction item = {};
        item.element_id = static_cast<uint64_t>(element_id);
        item.action = action;
        item.text = copied_text;
        item.text_len = copied_len;
        target_slot->state.pending_a11y_actions[target_slot->state.pending_a11y_count] = item;
        target_slot->state.pending_a11y_count += 1;
    }
    // Hold leaf g_tsfn_mutex across nonblocking post so env cleanup cannot abort tsfn mid-call.
    {
        MutexGuard tsfn_lock(g_tsfn_mutex);
        if (g_a11y_tsfn != nullptr) {
            (void)napi_call_threadsafe_function(g_a11y_tsfn, nullptr, napi_tsfn_nonblocking);
        }
    }
    return 0;
}

int32_t A11yClearFocusedNodeCB(void) {
    return kA11yResultFailed;
}

int32_t A11yGetNodeCursorPositionCB(int64_t element_id, int32_t request_id, int32_t* index) {
    (void)element_id;
    (void)request_id;
    (void)index;
    return kA11yResultFailed;
}

OhosA11yProviderCallbacks g_a11y_callbacks = {
    A11yFindNodeInfosByIdCB,
    A11yFindNodeInfosByTextCB,
    A11yFindFocusedNodeCB,
    A11yFindNextFocusNodeCB,
    A11yExecuteActionCB,
    A11yClearFocusedNodeCB,
    A11yGetNodeCursorPositionCB,
};

void BindAccessibilityProviderForXComponent(OH_NativeXComponent* native_xc) {
    EnsureImeA11yApisLoaded();
    if (native_xc == nullptr) {
        FORMA_LOGW("AccessibilityProvider received null XComponent");
        return;
    }
    uint64_t window_id = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindOrAllocSlotByComponentLocked(native_xc, nullptr);
        if (slot == nullptr) {
            return;
        }
        window_id = slot->window_id;
    }
    if (g_a11y_api.get_native_provider == nullptr ||
        g_a11y_api.register_callback == nullptr) {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr) {
            slot->state.a11y_callbacks_registered = false;
            slot->state.a11y_bound = false;
            slot->state.a11y_provider = nullptr;
            slot->state.a11y_provider_rc = kErrJsUnavailable;
        }
        FORMA_LOGW("AccessibilityProvider symbols unavailable; rc=%{public}d", kErrJsUnavailable);
        return;
    }
    void* provider = nullptr;
    const int32_t get_rc = g_a11y_api.get_native_provider(native_xc, &provider);
    if (get_rc != 0 || provider == nullptr) {
        const int32_t err_rc = (get_rc != 0) ? get_rc : kErrJsUnavailable;
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr) {
            slot->state.a11y_callbacks_registered = false;
            slot->state.a11y_bound = false;
            slot->state.a11y_provider = nullptr;
            slot->state.a11y_provider_rc = err_rc;
        }
        FORMA_LOGW("GetNativeAccessibilityProvider failed rc=%{public}d", err_rc);
        return;
    }
    const int32_t reg_rc = g_a11y_api.register_callback(provider, &g_a11y_callbacks);
    MutexGuard lock(g_mutex);
    HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
    if (slot == nullptr) {
        return;
    }
    slot->state.a11y_provider = provider;
    slot->state.a11y_callbacks_registered = (reg_rc == 0);
    // Keep a11y_bound false honestly until the 6 virtual node-discovery callbacks are verified
    // on API 13+ SDK hardware (PENDING-HARDWARE-OHOS).
    slot->state.a11y_bound = false;
    slot->state.a11y_provider_rc = reg_rc;
    FORMA_LOGW("FORMA_OHOS_A11Y_PROVIDER win=%{public}llu callbacks_registered=%{public}d bound=0 rc=%{public}d",
               static_cast<unsigned long long>(window_id),
               slot->state.a11y_callbacks_registered ? 1 : 0,
               reg_rc);
}

void ProbeImeNativeControllerStatus() {
    EnsureImeA11yApisLoaded();
    MutexGuard lock(g_mutex);
    HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
    if (slot == nullptr) {
        return;
    }
    if (g_ime_api.controller_attach == nullptr || g_ime_api.cursor_info_create == nullptr) {
        slot->state.ime_bound = false;
        slot->state.ime_attach_rc = kErrJsUnavailable;
    } else if (slot->state.ime_proxy == nullptr) {
        // Native attach requires a live InputMethod_TextEditorProxy bound to an active text editor.
        slot->state.ime_bound = false;
        slot->state.ime_attach_rc = kErrJsUnavailable;
    }
}

bool AppearanceEqual(const FormaOhosAppearance& a, const FormaOhosAppearance& b) {
    return a.form_factor == b.form_factor &&
           a.dark == b.dark &&
           a.contrast_mode == b.contrast_mode &&
           a.reduced_motion == b.reduced_motion;
}

FormaOhosAppearance CurrentAppearanceLocked(const HostState& state) {
    // Caller must hold g_mutex.
    FormaOhosAppearance app = {};
    app.form_factor = state.is_pc_form_factor ? 1u : 0u;
    app.dark = state.dark_mode ? 1u : 0u;
    app.contrast_mode = state.contrast_mode;
    app.reduced_motion = state.reduced_motion ? 1u : 0u;
    return app;
}

const RustOhosApi* EnsureRustApiLoaded() {
    (void)pthread_once(&g_rust_init_once, InitRustApiOnce);
    MutexGuard lock(g_mutex);
    return g_rust_api_ready ? &g_rust_api : nullptr;
}

bool PresentRustFrame(OHNativeWindow* window,
                      uint64_t width,
                      uint64_t height,
                      uint32_t session_id,
                      uint32_t render_w,
                      uint32_t render_h,
                      bool dark_mode,
                      int64_t* out_ax_count);

void DrainPendingA11yActionsOnUiThread() {
    const RustOhosApi* api = EnsureRustApiLoaded();
    if (api == nullptr || api->ax_perform_action == nullptr) {
        return;
    }
    PendingA11yAction batch[kMaxPendingA11yActions] = {};
    for (size_t slot_idx = 0; slot_idx < kMaxHostWindows; ++slot_idx) {
        size_t count = 0;
        {
            MutexGuard draw_lock(g_draw_mutex);
            uint64_t window_id = 0;
            uint32_t sid = 0;
            OHNativeWindow* target = nullptr;
            uint64_t width = 0;
            uint64_t height = 0;
            uint32_t rw = 0;
            uint32_t rh = 0;
            bool dark_mode = false;
            {
                MutexGuard lock(g_mutex);
                HostWindowSlot& slot = g_windows.slots[slot_idx];
                if (!slot.in_use || slot.state.pending_a11y_count == 0) {
                    continue;
                }
                count = slot.state.pending_a11y_count;
                for (size_t i = 0; i < count; ++i) {
                    batch[i] = slot.state.pending_a11y_actions[i];
                    slot.state.pending_a11y_actions[i] = {};
                }
                slot.state.pending_a11y_count = 0;
                window_id = slot.window_id;
                sid = slot.state.session_id;
                target = slot.state.window;
                width = slot.state.width;
                height = slot.state.height;
                rw = slot.state.render_w;
                rh = slot.state.render_h;
                dark_mode = slot.state.dark_mode;
            }
            bool any_handled = false;
            if (sid != 0) {
                for (size_t i = 0; i < count; ++i) {
                    const uint8_t* ptr =
                        batch[i].text != nullptr ? reinterpret_cast<const uint8_t*>(batch[i].text) : nullptr;
                    const int32_t rc = api->ax_perform_action(
                        sid, batch[i].element_id, batch[i].action, ptr, batch[i].text_len);
                    if (rc == 1) {
                        any_handled = true;
                    }
                }
                if (any_handled) {
                    (void)api->tick(sid);
                    int64_t ax_count = 0;
                    if (target != nullptr && width > 0 && height > 0 &&
                        PresentRustFrame(target, width, height, sid, rw, rh, dark_mode, &ax_count)) {
                        MutexGuard lock(g_mutex);
                        HostWindowSlot* live = FindSlotByWindowIdLocked(window_id);
                        if (live != nullptr && live->state.session_id == sid) {
                            live->state.frames_presented += 1;
                            live->state.last_ax_count = ax_count;
                        }
                    }
                }
            }
        }
        for (size_t i = 0; i < count; ++i) {
            free(batch[i].text);
            batch[i] = {};
        }
    }
}

void OnA11yDrainCallJs(napi_env env, napi_value js_cb, void* context, void* data) {
    (void)js_cb;
    (void)context;
    (void)data;
    if (env == nullptr) {
        return;
    }
    DrainPendingA11yActionsOnUiThread();
}

void ReplayPendingFoldPosture(
    const RustOhosApi* api,
    uint32_t sid,
    bool has_pending_fold,
    uint8_t is_foldable,
    uint8_t state,
    float x,
    float y,
    float w,
    float h) {
    if (!has_pending_fold) {
        return;
    }
    const int32_t fold_rc = api->on_fold_posture(sid, is_foldable, state, x, y, w, h);
    if (fold_rc != 0) {
        FORMA_LOGW("replaying pending FoldPosture returned %{public}d", fold_rc);
    }
}

void ReplayPendingFoldCreases(
    const RustOhosApi* api,
    uint32_t sid,
    bool has_pending_creases,
    uint8_t is_foldable,
    uint8_t state,
    const char* creases_data,
    size_t creases_len) {
    if (!has_pending_creases || api->on_fold_creases == nullptr) {
        return;
    }
    const uint8_t* ptr = creases_len > 0 ? reinterpret_cast<const uint8_t*>(creases_data) : nullptr;
    const int32_t creases_rc = api->on_fold_creases(sid, is_foldable, state, ptr, creases_len);
    if (creases_rc != 0) {
        FORMA_LOGW("replaying pending FoldCreases returned %{public}d", creases_rc);
    }
}

void ComputeRenderSize(uint64_t surface_w, uint64_t surface_h, uint32_t* out_w, uint32_t* out_h) {
    const uint64_t rw = (surface_w == 0) ? 1 : ((surface_w > kMaxSurfaceDim) ? kMaxSurfaceDim : surface_w);
    const uint64_t rh = (surface_h == 0) ? 1 : ((surface_h > kMaxSurfaceDim) ? kMaxSurfaceDim : surface_h);
    *out_w = static_cast<uint32_t>(rw);
    *out_h = static_cast<uint32_t>(rh);
}

void SaveFhmcSnapshotLocked(const RustOhosApi* api, uint64_t window_id, uint32_t sid) {
    // Caller must hold g_draw_mutex (and NOT g_mutex).
    if (api == nullptr || window_id == 0 || sid == 0) {
        return;
    }
    OwnedArray<uint8_t> packet;
    if (!packet.alloc(kMaxContinuityBytes)) {
        FORMA_LOGW("SaveFhmcSnapshotLocked packet buffer OOM");
        return;
    }
    const int64_t n = api->export_fhmc(sid, packet.data(), packet.size());
    if (n <= 0 || static_cast<size_t>(n) > packet.size()) {
        FORMA_LOGW("forma_ohos_session_export_fhmc skipped rc=%{public}lld",
                   static_cast<long long>(n));
        return;
    }
    const size_t len = static_cast<size_t>(n);
    auto* raw = static_cast<uint8_t*>(malloc(len));
    if (raw == nullptr) {
        FORMA_LOGW("SaveFhmcSnapshotLocked snapshot copy OOM len=%{public}zu", len);
        return;
    }
    memcpy(raw, packet.data(), len);
    uint8_t* old_buf = nullptr;
    uint64_t seq = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot == nullptr) {
            free(raw);
            return;
        }
        old_buf = slot->state.saved_fhmc;
        slot->state.saved_fhmc = raw;
        slot->state.saved_fhmc_len = len;
        slot->state.saved_fhmc_seq += 1;
        seq = slot->state.saved_fhmc_seq;
    }
    free(old_buf);
    FORMA_LOGW("FORMA_OHOS_SNAPSHOT_SAVED win=%{public}llu len=%{public}zu seq=%{public}llu",
               static_cast<unsigned long long>(window_id),
               len,
               static_cast<unsigned long long>(seq));
}

bool ComputeRgbaBytes(uint32_t width, uint32_t height, size_t* out_bytes) {
    if (width == 0 || height == 0 || out_bytes == nullptr) {
        return false;
    }
    const size_t w = static_cast<size_t>(width);
    const size_t h = static_cast<size_t>(height);
    if (w > SIZE_MAX / 4) {
        return false;
    }
    const size_t row_bytes = w * 4;
    if (h > SIZE_MAX / row_bytes) {
        return false;
    }
    *out_bytes = row_bytes * h;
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

bool BlitRgbaScaled(const uint8_t* src,
                    size_t src_w,
                    size_t src_h,
                    uint8_t* dst,
                    size_t dst_w,
                    size_t dst_h,
                    size_t dst_stride) {
    if (src_w == dst_w && src_h == dst_h) {
        const size_t row_bytes = dst_w * 4;
        for (size_t y = 0; y < dst_h; ++y) {
            memcpy(dst + y * dst_stride, src + y * row_bytes, row_bytes);
        }
        return true;
    }
    const size_t src_row_bytes = src_w * 4;
    OwnedArray<size_t> x_map;
    if (!x_map.alloc(dst_w)) {
        return false;
    }
    size_t* x_map_ptr = x_map.data();
    for (size_t x = 0; x < dst_w; ++x) {
        x_map_ptr[x] = ((x * src_w) / dst_w) * 4;
    }
    for (size_t y = 0; y < dst_h; ++y) {
        const size_t sy = (y * src_h) / dst_h;
        const uint8_t* src_row = src + sy * src_row_bytes;
        uint8_t* dst_row = dst + y * dst_stride;
        for (size_t x = 0; x < dst_w; ++x) {
            memcpy(dst_row + x * 4, src_row + x_map_ptr[x], 4);
        }
    }
    return true;
}

bool PresentRustFrame(OHNativeWindow* window,
                      uint64_t width,
                      uint64_t height,
                      uint32_t session_id,
                      uint32_t render_w,
                      uint32_t render_h,
                      bool dark_mode,
                      int64_t* out_ax_count) {
    const RustOhosApi* api = EnsureRustApiLoaded();
    if (api == nullptr || window == nullptr || session_id == 0 ||
        width == 0 || height == 0 || width > kMaxSurfaceDim || height > kMaxSurfaceDim) {
        FORMA_LOGE("PresentRustFrame invalid args sid=%{public}u w=%{public}llu h=%{public}llu",
                   session_id,
                   static_cast<unsigned long long>(width),
                   static_cast<unsigned long long>(height));
        return false;
    }

    size_t rgba_cap = 0;
    if (!ComputeRgbaBytes(render_w, render_h, &rgba_cap)) {
        FORMA_LOGE("PresentRustFrame render size overflow %ux%u", render_w, render_h);
        return false;
    }
    OwnedArray<uint8_t> rgba;
    if (!rgba.alloc(rgba_cap)) {
        FORMA_LOGE("PresentRustFrame OOM cap=%{public}zu", rgba_cap);
        return false;
    }
    uint32_t src_w = 0;
    uint32_t src_h = 0;
    const int64_t rendered = api->render_rgba(session_id, rgba.data(), rgba.size(), &src_w, &src_h);
    size_t expected_bytes = 0;
    if (rendered <= 0 || src_w == 0 || src_h == 0 ||
        src_w > kMaxSurfaceDim || src_h > kMaxSurfaceDim ||
        !ComputeRgbaBytes(src_w, src_h, &expected_bytes) ||
        static_cast<size_t>(rendered) != expected_bytes ||
        expected_bytes > rgba.size()) {
        FORMA_LOGE("render_rgba failed rc=%{public}lld src=%{public}ux%{public}u",
                   static_cast<long long>(rendered),
                   src_w,
                   src_h);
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
    if (handle == nullptr || handle->stride <= 0 || handle->size <= 0 ||
        handle->width <= 0 || handle->height <= 0) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        FORMA_LOGE("BufferHandle invalid");
        return false;
    }

    const bool fmt_ok =
        (handle->format == static_cast<int32_t>(NATIVEBUFFER_PIXEL_FMT_RGBA_8888)) ||
        (handle->format == static_cast<int32_t>(NATIVEBUFFER_PIXEL_FMT_RGBX_8888));
    const size_t w = static_cast<size_t>(width);
    const size_t h = static_cast<size_t>(height);
    if (!fmt_ok ||
        static_cast<uint64_t>(handle->width) < width ||
        static_cast<uint64_t>(handle->height) < height ||
        w > SIZE_MAX / 4) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        FORMA_LOGE("BufferHandle mismatch fmt=%{public}d bw=%{public}d bh=%{public}d req=%{public}llu x %{public}llu",
                   handle->format,
                   handle->width,
                   handle->height,
                   static_cast<unsigned long long>(width),
                   static_cast<unsigned long long>(height));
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

    const bool blit_ok = BlitRgbaScaled(
        rgba.data(), static_cast<size_t>(src_w), static_cast<size_t>(src_h), dst, w, h, stride);
    if (did_mmap) {
        munmap(dst, map_len);
    }
    if (!blit_ok) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        FORMA_LOGE("BlitRgbaScaled OOM dst=%{public}zux%{public}zu", w, h);
        return false;
    }

    Region region = {};
    region.rects = nullptr;
    region.rectNumber = 0;
    const int32_t flush_rc = OH_NativeWindow_NativeWindowFlushBuffer(window, buffer, -1, region);
    if (flush_rc != 0) {
        (void)OH_NativeWindow_NativeWindowAbortBuffer(window, buffer);
        FORMA_LOGE("FlushBuffer failed rc=%{public}d", flush_rc);
        return false;
    }

    const int64_t ax_count = api->ax_count(session_id);
    if (out_ax_count != nullptr) {
        *out_ax_count = ax_count;
    }
    FORMA_LOGW("FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend w=%{public}llu h=%{public}llu stride=%{public}d dark=%{public}d ax=%{public}lld",
               static_cast<unsigned long long>(width),
               static_cast<unsigned long long>(height),
               handle->stride,
               dark_mode ? 1 : 0,
               static_cast<long long>(ax_count));
    return true;
}

bool ApplyAppearanceLocked(const RustOhosApi* api, const FormaOhosAppearance& desired) {
    // Caller must hold g_draw_mutex (and NOT g_mutex).
    uint64_t window_id = 0;
    OHNativeWindow* target = nullptr;
    uint32_t sid = 0;
    uint64_t width = 0;
    uint64_t height = 0;
    uint32_t rw = 0;
    uint32_t rh = 0;
    bool needs_present = false;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return false;
        }
        window_id = slot->window_id;
        target = slot->state.window;
        sid = slot->state.session_id;
        width = slot->state.width;
        height = slot->state.height;
        rw = slot->state.render_w;
        rh = slot->state.render_h;
        if (api == nullptr || sid == 0) {
            // Queue desired appearance for session creation without marking it applied.
            slot->state.is_pc_form_factor = (desired.form_factor != 0);
            slot->state.dark_mode = (desired.dark != 0);
            slot->state.contrast_mode = desired.contrast_mode;
            slot->state.reduced_motion = (desired.reduced_motion != 0);
            return true;
        }
        const bool changed =
            !slot->state.has_applied_appearance ||
            !AppearanceEqual(slot->state.applied_appearance, desired);
        needs_present = changed || (slot->state.frames_presented == 0);
    }
    if (!needs_present) {
        return true;
    }
    if (api->set_appearance(sid, &desired) != 0) {
        return false;
    }
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot == nullptr || slot->state.session_id != sid) {
            return false;
        }
        slot->state.is_pc_form_factor = (desired.form_factor != 0);
        slot->state.dark_mode = (desired.dark != 0);
        slot->state.contrast_mode = desired.contrast_mode;
        slot->state.reduced_motion = (desired.reduced_motion != 0);
        slot->state.applied_appearance = desired;
        slot->state.has_applied_appearance = true;
    }
    int64_t ax_count = 0;
    if (target != nullptr && width > 0 && height > 0 &&
        PresentRustFrame(target, width, height, sid, rw, rh, desired.dark != 0, &ax_count)) {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr && slot->state.session_id == sid) {
            slot->state.frames_presented += 1;
            slot->state.last_ax_count = ax_count;
        }
    }
    return true;
}

uint32_t EnsureSessionCreatedLocked(const RustOhosApi* api,
                                    uint64_t window_id,
                                    OHNativeWindow* window,
                                    uint64_t width,
                                    uint64_t height,
                                    bool dark_mode,
                                    uint32_t* out_rw,
                                    uint32_t* out_rh) {
    // Caller must hold g_draw_mutex (and NOT g_mutex).
    uint32_t old_sid = 0;
    bool was_attached = false;
    OwnedArray<char> pending_avoid;
    const bool pending_buf_ok = pending_avoid.alloc(kMaxAvoidAreaJsonLen + 1);
    size_t pending_avoid_len = 0;
    uint64_t copied_avoid_seq = 0;
    bool has_pending_fold = false;
    uint8_t pending_fold_is_foldable = 0;
    uint8_t pending_fold_state = 0;
    float pending_fold_x = 0.0f;
    float pending_fold_y = 0.0f;
    float pending_fold_w = 0.0f;
    float pending_fold_h = 0.0f;
    uint64_t copied_fold_seq = 0;
    OwnedArray<char> pending_creases;
    const bool pending_creases_buf_ok = pending_creases.alloc(kMaxFoldCreasesJsonLen + 1);
    bool has_pending_creases = false;
    uint8_t pending_creases_is_foldable = 0;
    uint8_t pending_creases_state = 0;
    size_t pending_creases_len = 0;
    uint64_t copied_creases_seq = 0;
    bool has_pending_scale = false;
    float pending_scale = 1.0f;
    uint64_t copied_scale_seq = 0;
    bool has_pending_locale = false;
    char pending_locale[kMaxLocaleTagLen + 1] = {};
    size_t pending_locale_len = 0;
    uint64_t copied_locale_seq = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot == nullptr) {
            return 0;
        }
        old_sid = slot->state.session_id;
        was_attached = slot->state.surface_attached;
        slot->state.surface_attached = false;
        slot->state.session_id = 0;
        if (old_sid != 0) {
            slot->state.window = nullptr;
            slot->state.width = 0;
            slot->state.height = 0;
            slot->state.render_w = 0;
            slot->state.render_h = 0;
            slot->state.last_ax_count = 0;
            ClearPendingA11yActionsLocked(slot->state);
        }
        if (slot->state.pending_avoid_len > 0 && pending_buf_ok) {
            const size_t copy_len = slot->state.pending_avoid_len <= kMaxAvoidAreaJsonLen
                ? slot->state.pending_avoid_len
                : kMaxAvoidAreaJsonLen;
            memcpy(pending_avoid.data(), slot->state.pending_avoid_area, copy_len);
            pending_avoid.data()[copy_len] = '\0';
            pending_avoid_len = copy_len;
            copied_avoid_seq = slot->state.pending_avoid_seq;
        }
        if (slot->state.has_pending_fold_posture) {
            has_pending_fold = true;
            pending_fold_is_foldable = slot->state.pending_fold_is_foldable;
            pending_fold_state = slot->state.pending_fold_state;
            pending_fold_x = slot->state.pending_fold_x;
            pending_fold_y = slot->state.pending_fold_y;
            pending_fold_w = slot->state.pending_fold_w;
            pending_fold_h = slot->state.pending_fold_h;
            copied_fold_seq = slot->state.pending_fold_seq;
        }
        if (slot->state.has_pending_fold_creases && pending_creases_buf_ok) {
            has_pending_creases = true;
            pending_creases_is_foldable = slot->state.pending_creases_is_foldable;
            pending_creases_state = slot->state.pending_creases_state;
            const size_t copy_len = slot->state.pending_fold_creases_len <= kMaxFoldCreasesJsonLen
                ? slot->state.pending_fold_creases_len
                : kMaxFoldCreasesJsonLen;
            if (copy_len > 0) {
                memcpy(pending_creases.data(), slot->state.pending_fold_creases, copy_len);
            }
            pending_creases.data()[copy_len] = '\0';
            pending_creases_len = copy_len;
            copied_creases_seq = slot->state.pending_fold_creases_seq;
        }
        if (slot->state.has_pending_scale_factor) {
            has_pending_scale = true;
            pending_scale = slot->state.pending_scale_factor;
            copied_scale_seq = slot->state.pending_scale_seq;
        }
        if (slot->state.has_pending_locale && slot->state.pending_locale_len > 0) {
            has_pending_locale = true;
            const size_t copy_len = slot->state.pending_locale_len <= kMaxLocaleTagLen
                ? slot->state.pending_locale_len
                : kMaxLocaleTagLen;
            memcpy(pending_locale, slot->state.pending_locale, copy_len);
            pending_locale[copy_len] = '\0';
            pending_locale_len = copy_len;
            copied_locale_seq = slot->state.pending_locale_seq;
        }
    }
    if (!pending_buf_ok) {
        FORMA_LOGW("EnsureSessionCreatedLocked pending AvoidArea buffer OOM");
    }
    if (old_sid != 0) {
        if (was_attached) {
            SaveFhmcSnapshotLocked(api, window_id, old_sid);
        }
        (void)api->close(old_sid);
    }

    const uint8_t* fhmc_ptr = nullptr;
    size_t fhmc_len = 0;
    uint64_t copied_fhmc_seq = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr && slot->state.saved_fhmc != nullptr && slot->state.saved_fhmc_len > 0) {
            fhmc_ptr = slot->state.saved_fhmc;
            fhmc_len = slot->state.saved_fhmc_len;
            copied_fhmc_seq = slot->state.saved_fhmc_seq;
        }
    }
    OwnedArray<uint8_t> pending_fhmc;
    size_t pending_fhmc_len = 0;
    if (fhmc_len > 0) {
        if (!pending_fhmc.alloc(fhmc_len)) {
            // Preserve slot->state.saved_fhmc untouched so a later recreate can retry restore.
            FORMA_LOGW("EnsureSessionCreatedLocked pending FHMC buffer OOM");
        } else {
            // Safe outside g_mutex: caller holds g_draw_mutex, which exclusively serializes
            // every writer/freer of saved_fhmc (SaveFhmcSnapshotLocked, OnSurfaceDestroyedCB, and this function).
            memcpy(pending_fhmc.data(), fhmc_ptr, fhmc_len);
            pending_fhmc_len = fhmc_len;
        }
    }

    uint32_t rw = 0;
    uint32_t rh = 0;
    ComputeRenderSize(width, height, &rw, &rh);
    const uint64_t surface_ptr = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(window));
    const int32_t created = api->create(rw, rh, surface_ptr);
    if (created <= 0) {
        FORMA_LOGE("forma_ohos_session_create failed rc=%{public}d", created);
        return 0;
    }
    const uint32_t sid = static_cast<uint32_t>(created);
    const int32_t mount_rc = api->mount_demo(sid, dark_mode ? 1 : 0);
    if (mount_rc != 0) {
        FORMA_LOGE("forma_ohos_session_mount_demo failed rc=%{public}d", mount_rc);
        (void)api->close(sid);
        return 0;
    }
    FormaOhosAppearance desired_app = {};
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot == nullptr) {
            (void)api->close(sid);
            return 0;
        }
        desired_app = CurrentAppearanceLocked(slot->state);
        desired_app.dark = dark_mode ? 1u : 0u;
    }
    const int32_t app_rc = api->set_appearance(sid, &desired_app);
    const bool applied_ok = (app_rc == 0);
    if (!applied_ok) {
        FORMA_LOGW("replaying appearance returned %{public}d", app_rc);
    }
    if (pending_fhmc_len > 0) {
        const int32_t restore_rc = api->restore_fhmc(sid, pending_fhmc.data(), pending_fhmc_len);
        if (restore_rc == 0) {
            uint8_t* old_buf = nullptr;
            {
                MutexGuard lock(g_mutex);
                HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
                if (slot != nullptr && slot->state.saved_fhmc_seq == copied_fhmc_seq) {
                    old_buf = slot->state.saved_fhmc;
                    slot->state.saved_fhmc = nullptr;
                    slot->state.saved_fhmc_len = 0;
                }
            }
            free(old_buf);
        } else {
            FORMA_LOGE("forma_ohos_session_restore_fhmc failed rc=%{public}d", restore_rc);
        }
    }
    if (pending_avoid_len > 0) {
        const int32_t avoid_rc =
            api->on_avoid_area(sid, reinterpret_cast<const uint8_t*>(pending_avoid.data()), pending_avoid_len);
        if (avoid_rc != 0) {
            FORMA_LOGW("replaying pending AvoidArea returned %{public}d", avoid_rc);
        }
    }
    if (has_pending_fold && has_pending_creases && copied_creases_seq < copied_fold_seq) {
        ReplayPendingFoldCreases(
            api, sid, has_pending_creases, pending_creases_is_foldable, pending_creases_state,
            pending_creases.data(), pending_creases_len);
        ReplayPendingFoldPosture(
            api, sid, has_pending_fold, pending_fold_is_foldable, pending_fold_state,
            pending_fold_x, pending_fold_y, pending_fold_w, pending_fold_h);
    } else {
        ReplayPendingFoldPosture(
            api, sid, has_pending_fold, pending_fold_is_foldable, pending_fold_state,
            pending_fold_x, pending_fold_y, pending_fold_w, pending_fold_h);
        ReplayPendingFoldCreases(
            api, sid, has_pending_creases, pending_creases_is_foldable, pending_creases_state,
            pending_creases.data(), pending_creases_len);
    }
    if (has_pending_scale && api->set_scale_factor != nullptr) {
        const int32_t scale_rc = api->set_scale_factor(sid, pending_scale);
        if (scale_rc != 0) {
            FORMA_LOGW("replaying pending scale_factor returned %{public}d", scale_rc);
        }
    }
    if (has_pending_locale && api->set_locale != nullptr && pending_locale_len > 0) {
        const int32_t loc_rc = api->set_locale(
            sid, reinterpret_cast<const uint8_t*>(pending_locale), pending_locale_len);
        if (loc_rc != 0) {
            FORMA_LOGW("replaying pending locale returned %{public}d", loc_rc);
        }
    }

    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot == nullptr) {
            (void)api->close(sid);
            return 0;
        }
        slot->state.window = window;
        slot->state.width = width;
        slot->state.height = height;
        slot->state.session_id = sid;
        slot->state.surface_attached = true;
        slot->state.render_w = rw;
        slot->state.render_h = rh;
        if (applied_ok) {
            slot->state.applied_appearance = desired_app;
            slot->state.has_applied_appearance = true;
        } else {
            slot->state.has_applied_appearance = false;
        }
        if (pending_buf_ok && pending_avoid_len > 0 && slot->state.pending_avoid_seq == copied_avoid_seq) {
            slot->state.pending_avoid_area[0] = '\0';
            slot->state.pending_avoid_len = 0;
        }
        if (has_pending_fold && slot->state.pending_fold_seq == copied_fold_seq) {
            slot->state.has_pending_fold_posture = false;
        }
        if (has_pending_creases && slot->state.pending_fold_creases_seq == copied_creases_seq) {
            slot->state.has_pending_fold_creases = false;
            slot->state.pending_fold_creases[0] = '\0';
            slot->state.pending_fold_creases_len = 0;
        }
        if (has_pending_scale && slot->state.pending_scale_seq == copied_scale_seq) {
            slot->state.has_pending_scale_factor = false;
        }
        if (has_pending_locale && slot->state.pending_locale_seq == copied_locale_seq) {
            slot->state.has_pending_locale = false;
            slot->state.pending_locale[0] = '\0';
            slot->state.pending_locale_len = 0;
        }
    }
    *out_rw = rw;
    *out_rh = rh;
    return sid;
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

    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    auto* native_window = static_cast<OHNativeWindow*>(window);
    MutexGuard draw_lock(g_draw_mutex);
    uint64_t window_id = 0;
    bool dark_mode = false;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindOrAllocSlotByComponentLocked(component, window);
        if (slot == nullptr) {
            return;
        }
        window_id = slot->window_id;
        dark_mode = slot->state.dark_mode;
        if (api == nullptr) {
            slot->state.window = native_window;
            slot->state.width = width;
            slot->state.height = height;
            slot->state.surface_attached = true;
        }
    }
    FORMA_LOGW("FORMA_OHOS_SURFACE_CREATED win=%{public}llu w=%{public}llu h=%{public}llu",
               static_cast<unsigned long long>(window_id),
               static_cast<unsigned long long>(width),
               static_cast<unsigned long long>(height));
    if (api == nullptr) {
        return;
    }

    uint32_t rw = 0;
    uint32_t rh = 0;
    const uint32_t sid =
        EnsureSessionCreatedLocked(api, window_id, native_window, width, height, dark_mode, &rw, &rh);
    int64_t ax_count = 0;
    if (sid != 0 && PresentRustFrame(native_window, width, height, sid, rw, rh, dark_mode, &ax_count)) {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr && slot->state.session_id == sid) {
            slot->state.frames_presented += 1;
            slot->state.last_ax_count = ax_count;
        }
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

    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    auto* native_window = static_cast<OHNativeWindow*>(window);
    MutexGuard draw_lock(g_draw_mutex);
    uint64_t window_id = 0;
    uint32_t sid = 0;
    bool dark_mode = false;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindOrAllocSlotByComponentLocked(component, window);
        if (slot == nullptr) {
            return;
        }
        window_id = slot->window_id;
        sid = slot->state.session_id;
        dark_mode = slot->state.dark_mode;
        if (api == nullptr && sid == 0) {
            slot->state.window = native_window;
            slot->state.width = width;
            slot->state.height = height;
        }
    }
    if (api == nullptr) {
        return;
    }

    uint32_t rw = 0;
    uint32_t rh = 0;
    if (sid == 0) {
        sid = EnsureSessionCreatedLocked(api, window_id, native_window, width, height, dark_mode, &rw, &rh);
        if (sid == 0) {
            return;
        }
    } else {
        ComputeRenderSize(width, height, &rw, &rh);
        const int32_t rc = api->resize(sid, rw, rh);
        if (rc != 0) {
            FORMA_LOGE("forma_ohos_session_resize failed rc=%{public}d", rc);
            return;
        }
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot == nullptr || slot->state.session_id != sid) {
            return;
        }
        slot->state.window = native_window;
        slot->state.width = width;
        slot->state.height = height;
        slot->state.render_w = rw;
        slot->state.render_h = rh;
    }

    int64_t ax_count = 0;
    if (sid != 0 && PresentRustFrame(native_window, width, height, sid, rw, rh, dark_mode, &ax_count)) {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr && slot->state.session_id == sid) {
            slot->state.frames_presented += 1;
            slot->state.last_ax_count = ax_count;
        }
    }
}

void OnSurfaceDestroyedCB(OH_NativeXComponent* component, void* window) {
    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint64_t window_id = 0;
    uint32_t sid = 0;
    uint8_t* old_fhmc = nullptr;
    bool is_secondary = false;
    bool already_detached = false;
    bool matched = false;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotForDestroyLocked(component, window);
        if (slot == nullptr) {
            return;
        }
        if (!slot->state.surface_attached) {
            already_detached = true;
        } else if (slot->state.window == window || window == nullptr) {
            matched = true;
            window_id = slot->window_id;
            sid = slot->state.session_id;
            old_fhmc = slot->state.saved_fhmc;
            slot->state.saved_fhmc = nullptr;
            slot->state.saved_fhmc_len = 0;
            ClearPendingA11yActionsLocked(slot->state);
            is_secondary = (window_id != g_windows.primary_window_id);
            if (is_secondary) {
                // Release secondary PC window slot completely; sibling windows remain untouched.
                slot->in_use = false;
                slot->window_id = 0;
                slot->component = nullptr;
                slot->state = {};
            } else {
                slot->state.surface_attached = false;
                slot->state.session_id = 0;
                slot->state.window = nullptr;
                slot->state.width = 0;
                slot->state.height = 0;
                slot->state.render_w = 0;
                slot->state.render_h = 0;
                slot->state.last_ax_count = 0;
            }
        }
    }
    if (already_detached) {
        FORMA_LOGW("FORMA_OHOS_SURFACE_DESTROYED_IGNORED detached=1");
        return;
    }
    if (!matched) {
        return;
    }
    free(old_fhmc);
    if (api != nullptr && sid != 0) {
        if (!is_secondary) {
            SaveFhmcSnapshotLocked(api, window_id, sid);
        }
        (void)api->close(sid);
    }
    FORMA_LOGW("FORMA_OHOS_SURFACE_DESTROYED win=%{public}llu secondary=%{public}d",
               static_cast<unsigned long long>(window_id),
               is_secondary ? 1 : 0);
}

bool MapTouchType(OH_NativeXComponent_TouchEventType type, uint8_t* out_kind, bool* out_should_tick) {
    switch (type) {
        case OH_NATIVEXCOMPONENT_DOWN:
            *out_kind = 0;
            *out_should_tick = true;
            return true;
        case OH_NATIVEXCOMPONENT_MOVE:
            *out_kind = 1;
            *out_should_tick = false;
            return true;
        case OH_NATIVEXCOMPONENT_UP:
            *out_kind = 2;
            *out_should_tick = true;
            return true;
        case OH_NATIVEXCOMPONENT_CANCEL:
            *out_kind = 3;
            *out_should_tick = true;
            return true;
        default:
            return false;
    }
}

float ClampUnitForce(float raw, float fallback) {
    float p = isfinite(raw) ? raw : (isfinite(fallback) ? fallback : 0.0f);
    if (p < 0.0f) {
        return 0.0f;
    }
    if (p > 1.0f) {
        return 1.0f;
    }
    return p;
}

void DispatchTouchEventCB(OH_NativeXComponent* component, void* window) {
    if (component == nullptr || window == nullptr) {
        return;
    }
    OH_NativeXComponent_TouchEvent touch = {};
    if (OH_NativeXComponent_GetTouchEvent(component, window, &touch) != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
        return;
    }
    uint8_t top_kind = 0;
    bool should_tick = false;
    if (!MapTouchType(touch.type, &top_kind, &should_tick)) {
        return;
    }

    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    uint64_t surf_w = 0;
    uint64_t surf_h = 0;
    uint32_t rw = 0;
    uint32_t rh = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotForEventLocked(component, window);
        if (slot == nullptr) {
            return;
        }
        slot->state.touch_events += 1;
        sid = slot->state.session_id;
        surf_w = slot->state.width;
        surf_h = slot->state.height;
        rw = slot->state.render_w;
        rh = slot->state.render_h;
    }

    const float scale_x = (surf_w > 0 && rw > 0) ? (static_cast<float>(rw) / static_cast<float>(surf_w)) : 1.0f;
    const float scale_y = (surf_h > 0 && rh > 0) ? (static_cast<float>(rh) / static_cast<float>(surf_h)) : 1.0f;
    if (api != nullptr && sid != 0) {
        if (api->pointer_batch != nullptr) {
            FormaOhosTouchPoint batch[OH_MAX_TOUCH_POINTS_NUMBER] = {};
            size_t batch_len = 0;
            uint32_t raw_count = touch.numPoints;
            if (raw_count > OH_MAX_TOUCH_POINTS_NUMBER) {
                raw_count = OH_MAX_TOUCH_POINTS_NUMBER;
            }
            for (uint32_t i = 0; i < raw_count; ++i) {
                const OH_NativeXComponent_TouchPoint& tp = touch.touchPoints[i];
                if (!isfinite(tp.x) || !isfinite(tp.y)) {
                    continue;
                }
                // Only fall back to top-level touch.type for the triggering point or single-point
                // batches; held fingers with unmapped tp.type stay MOVE (1) pending device verification
                // (PENDING-HARDWARE-OHOS).
                uint8_t pt_kind = (tp.id == touch.id || raw_count == 1) ? top_kind : 1;
                bool pt_tick = false;
                if (MapTouchType(tp.type, &pt_kind, &pt_tick)) {
                    should_tick = should_tick || pt_tick;
                }
                batch[batch_len].pointer_id = static_cast<uint32_t>(tp.id);
                batch[batch_len].x = tp.x * scale_x;
                batch[batch_len].y = tp.y * scale_y;
                batch[batch_len].pressure = ClampUnitForce(tp.force, touch.force);
                batch[batch_len].kind = pt_kind;
                batch[batch_len].reserved[0] = 0;
                batch[batch_len].reserved[1] = 0;
                batch[batch_len].reserved[2] = 0;
                batch_len += 1;
            }
            if (batch_len == 0 && isfinite(touch.x) && isfinite(touch.y)) {
                batch[0].pointer_id = static_cast<uint32_t>(touch.id);
                batch[0].x = touch.x * scale_x;
                batch[0].y = touch.y * scale_y;
                batch[0].pressure = ClampUnitForce(touch.force, 0.0f);
                batch[0].kind = top_kind;
                batch_len = 1;
            }
            if (batch_len > 0) {
                (void)api->pointer_batch(sid, batch, batch_len);
                if (should_tick) {
                    (void)api->tick(sid);
                }
            }
        } else if (isfinite(touch.x) && isfinite(touch.y)) {
            (void)api->pointer(sid, top_kind, touch.x * scale_x, touch.y * scale_y, 0);
            if (should_tick) {
                (void)api->tick(sid);
            }
        }
    }
    if (should_tick) {
        FORMA_LOGW("FORMA_OHOS_TOUCH type=%{public}d points=%{public}u x=%{public}.1f y=%{public}.1f",
                   static_cast<int>(touch.type),
                   touch.numPoints,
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

// Matches forma_kernel::KeyModifiers bits directly (avoids API 20+ GetKeyEventModifierKeyStates
// and avoids the CTRL/SHIFT bit swap in ARKUI_MODIFIER_KEY_*).
void UpdateModifierState(uint32_t* mods, int32_t code, bool pressed) {
    uint32_t bit = 0;
    switch (code) {
        case KEY_SHIFT_LEFT:
        case KEY_SHIFT_RIGHT:
            bit = 1u << 0; // KeyModifiers::SHIFT
            break;
        case KEY_CTRL_LEFT:
        case KEY_CTRL_RIGHT:
            bit = 1u << 1; // KeyModifiers::CTRL
            break;
        case KEY_ALT_LEFT:
        case KEY_ALT_RIGHT:
            bit = 1u << 2; // KeyModifiers::ALT
            break;
        case KEY_META_LEFT:
        case KEY_META_RIGHT:
            bit = 1u << 3; // KeyModifiers::META
            break;
        default:
            return;
    }
    if (pressed) {
        *mods |= bit;
    } else {
        *mods &= ~bit;
    }
}

uint8_t MapMouseButton(OH_NativeXComponent_MouseEventButton button) {
    switch (button) {
        case OH_NATIVEXCOMPONENT_LEFT_BUTTON:
            return 0;
        case OH_NATIVEXCOMPONENT_RIGHT_BUTTON:
            return 1;
        case OH_NATIVEXCOMPONENT_MIDDLE_BUTTON:
            return 2;
        case OH_NATIVEXCOMPONENT_BACK_BUTTON:
            return 3;
        case OH_NATIVEXCOMPONENT_FORWARD_BUTTON:
            return 4;
        default:
            return 0;
    }
}

void OnKeyEventCB(OH_NativeXComponent* component, void* window) {
    (void)window;
    if (component == nullptr) {
        return;
    }
    OH_NativeXComponent_KeyEvent* key_event = nullptr;
    if (OH_NativeXComponent_GetKeyEvent(component, &key_event) != OH_NATIVEXCOMPONENT_RESULT_SUCCESS ||
        key_event == nullptr) {
        return;
    }
    OH_NativeXComponent_KeyAction action = OH_NATIVEXCOMPONENT_KEY_ACTION_UNKNOWN;
    OH_NativeXComponent_KeyCode code = KEY_UNKNOWN;
    if (OH_NativeXComponent_GetKeyEventAction(key_event, &action) != OH_NATIVEXCOMPONENT_RESULT_SUCCESS ||
        OH_NativeXComponent_GetKeyEventCode(key_event, &code) != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
        return;
    }
    uint8_t pressed = 0;
    if (action == OH_NATIVEXCOMPONENT_KEY_ACTION_DOWN) {
        pressed = 1;
    } else if (action == OH_NATIVEXCOMPONENT_KEY_ACTION_UP) {
        pressed = 0;
    } else {
        return;
    }

    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    uint32_t mods = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotForEventLocked(component, window);
        if (slot == nullptr) {
            return;
        }
        UpdateModifierState(&slot->state.modifier_state, static_cast<int32_t>(code), pressed != 0);
        mods = slot->state.modifier_state;
        slot->state.key_events += 1;
        sid = slot->state.session_id;
    }
    if (api != nullptr && sid != 0) {
        (void)api->on_key(sid, static_cast<int32_t>(code), mods, pressed);
        (void)api->tick(sid);
    }
    FORMA_LOGW("FORMA_OHOS_KEY code=%{public}d mods=%{public}u pressed=%{public}u",
               static_cast<int>(code),
               mods,
               static_cast<unsigned int>(pressed));
}

void DispatchMouseEventCB(OH_NativeXComponent* component, void* window) {
    if (component == nullptr || window == nullptr) {
        return;
    }
    OH_NativeXComponent_MouseEvent mouse = {};
    if (OH_NativeXComponent_GetMouseEvent(component, window, &mouse) != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
        return;
    }
    if (!isfinite(mouse.x) || !isfinite(mouse.y)) {
        return;
    }
    uint8_t kind = 0;
    bool should_tick = false;
    switch (mouse.action) {
        case OH_NATIVEXCOMPONENT_MOUSE_PRESS:
            kind = 0;
            should_tick = true;
            break;
        case OH_NATIVEXCOMPONENT_MOUSE_MOVE:
            kind = 1;
            break;
        case OH_NATIVEXCOMPONENT_MOUSE_RELEASE:
            kind = 2;
            should_tick = true;
            break;
        case OH_NATIVEXCOMPONENT_MOUSE_CANCEL:
            kind = 3;
            should_tick = true;
            break;
        case OH_NATIVEXCOMPONENT_MOUSE_NONE:
        default:
            return;
    }
    const uint8_t button = MapMouseButton(mouse.button);

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint64_t window_id = 0;
    uint32_t sid = 0;
    uint64_t surf_w = 0;
    uint64_t surf_h = 0;
    uint32_t rw = 0;
    uint32_t rh = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotForEventLocked(component, window);
        if (slot == nullptr) {
            return;
        }
        window_id = slot->window_id;
        slot->state.mouse_events += 1;
        sid = slot->state.session_id;
        surf_w = slot->state.width;
        surf_h = slot->state.height;
        rw = slot->state.render_w;
        rh = slot->state.render_h;
    }
    float sx = mouse.x;
    float sy = mouse.y;
    if (surf_w > 0 && surf_h > 0 && rw > 0 && rh > 0) {
        sx = mouse.x * (static_cast<float>(rw) / static_cast<float>(surf_w));
        sy = mouse.y * (static_cast<float>(rh) / static_cast<float>(surf_h));
    }
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr) {
            slot->state.last_mouse_x = sx;
            slot->state.last_mouse_y = sy;
        }
    }
    if (api != nullptr && sid != 0) {
        (void)api->pointer(sid, kind, sx, sy, button);
        if (should_tick) {
            (void)api->tick(sid);
        }
    }
}

void DispatchHoverEventCB(OH_NativeXComponent* component, bool is_hover) {
    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    float hx = 0.0f;
    float hy = 0.0f;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotForEventLocked(component, nullptr);
        if (slot == nullptr) {
            return;
        }
        sid = slot->state.session_id;
        hx = slot->state.last_mouse_x;
        hy = slot->state.last_mouse_y;
    }
    if (api != nullptr && api->on_hover != nullptr && sid != 0) {
        (void)api->on_hover(sid, is_hover ? 1 : 0, hx, hy);
    }
    FORMA_LOGW("FORMA_OHOS_HOVER hover=%{public}d x=%{public}.1f y=%{public}.1f",
               is_hover ? 1 : 0,
               hx,
               hy);
}

OH_NativeXComponent_MouseEvent_Callback g_mouse_callback = {
    .DispatchMouseEvent = DispatchMouseEventCB,
    .DispatchHoverEvent = DispatchHoverEventCB,
};

void DispatchAxisEventCB(OH_NativeXComponent* component,
                         ArkUI_UIInputEvent* event,
                         ArkUI_UIInputEvent_Type type) {
    if (component == nullptr || event == nullptr || type != ARKUI_UIINPUTEVENT_TYPE_AXIS) {
        return;
    }
    const double vy = OH_ArkUI_AxisEvent_GetVerticalAxisValue(event);
    const double vx = OH_ArkUI_AxisEvent_GetHorizontalAxisValue(event);
    if (!isfinite(vy) || !isfinite(vx)) {
        return;
    }
    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotForEventLocked(component, nullptr);
        if (slot == nullptr) {
            return;
        }
        slot->state.axis_events += 1;
        sid = slot->state.session_id;
    }
    if (api != nullptr && api->on_axis != nullptr && sid != 0) {
        const int32_t rc = api->on_axis(sid, static_cast<float>(vx), static_cast<float>(vy));
        if (rc == 0) {
            (void)api->tick(sid);
        }
    }
    FORMA_LOGW("FORMA_OHOS_AXIS vx=%{public}.2f vy=%{public}.2f", vx, vy);
}

void ClearPendingException(napi_env env) {
    bool pending = false;
    if (napi_is_exception_pending(env, &pending) == napi_ok && pending) {
        napi_value exc = nullptr;
        (void)napi_get_and_clear_last_exception(env, &exc);
    }
}

void OnA11yTsfnFinalize(napi_env env, void* finalize_data, void* finalize_hint) {
    (void)finalize_hint;
    const uintptr_t gen = reinterpret_cast<uintptr_t>(finalize_data);
    MutexGuard lock(g_tsfn_mutex);
    if (g_a11y_tsfn_env == env && g_a11y_tsfn_gen == gen) {
        g_a11y_tsfn = nullptr;
        g_a11y_tsfn_env = nullptr;
        g_a11y_tsfn_gen = 0;
    }
}

void CleanupA11yTsfnOnEnvExit(void* arg) {
    napi_env exiting_env = static_cast<napi_env>(arg);
    napi_threadsafe_function tsfn = nullptr;
    {
        MutexGuard lock(g_tsfn_mutex);
        if (g_a11y_tsfn != nullptr && g_a11y_tsfn_env == exiting_env) {
            tsfn = g_a11y_tsfn;
            g_a11y_tsfn = nullptr;
            g_a11y_tsfn_env = nullptr;
            g_a11y_tsfn_gen = 0;
        }
    }
    if (tsfn != nullptr) {
        (void)napi_release_threadsafe_function(tsfn, napi_tsfn_abort);
    }
}

void EnsureA11yTsfnInitialized(napi_env env) {
    uintptr_t gen = 0;
    {
        MutexGuard lock(g_tsfn_mutex);
        if (g_a11y_tsfn != nullptr) {
            return;
        }
        g_a11y_tsfn_next_gen += 1;
        if (g_a11y_tsfn_next_gen == 0) {
            g_a11y_tsfn_next_gen = 1;
        }
        gen = g_a11y_tsfn_next_gen;
    }
    napi_value resource_name = nullptr;
    if (napi_create_string_utf8(env, "forma_a11y_drain", NAPI_AUTO_LENGTH, &resource_name) != napi_ok) {
        ClearPendingException(env);
        return;
    }
    napi_threadsafe_function tsfn = nullptr;
    if (napi_create_threadsafe_function(
            env, nullptr, nullptr, resource_name, 0, 1, reinterpret_cast<void*>(gen),
            OnA11yTsfnFinalize, nullptr, OnA11yDrainCallJs, &tsfn) != napi_ok ||
        tsfn == nullptr) {
        ClearPendingException(env);
        return;
    }
    (void)napi_unref_threadsafe_function(env, tsfn);
    bool installed = false;
    {
        MutexGuard lock(g_tsfn_mutex);
        if (g_a11y_tsfn == nullptr) {
            g_a11y_tsfn = tsfn;
            g_a11y_tsfn_env = env;
            g_a11y_tsfn_gen = gen;
            installed = true;
        }
    }
    if (!installed) {
        (void)napi_release_threadsafe_function(tsfn, napi_tsfn_abort);
        return;
    }
    if (napi_add_env_cleanup_hook(env, CleanupA11yTsfnOnEnvExit, static_cast<void*>(env)) != napi_ok) {
        ClearPendingException(env);
        napi_threadsafe_function rollback = nullptr;
        {
            MutexGuard lock(g_tsfn_mutex);
            if (g_a11y_tsfn == tsfn && g_a11y_tsfn_gen == gen) {
                rollback = g_a11y_tsfn;
                g_a11y_tsfn = nullptr;
                g_a11y_tsfn_env = nullptr;
                g_a11y_tsfn_gen = 0;
            }
        }
        if (rollback != nullptr) {
            (void)napi_release_threadsafe_function(rollback, napi_tsfn_abort);
        }
        FORMA_LOGW("napi_add_env_cleanup_hook failed for a11y tsfn");
    }
}

napi_value MakeBool(napi_env env, bool value) {
    napi_value out = nullptr;
    if (napi_get_boolean(env, value, &out) != napi_ok) {
        return nullptr;
    }
    return out;
}

napi_value MakeInt32(napi_env env, int32_t value) {
    napi_value out = nullptr;
    if (napi_create_int32(env, value, &out) != napi_ok) {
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
    if (napi_get_value_string_utf8(env, args[0], nullptr, 0, &len) != napi_ok ||
        len == 0 || len > kMaxAvoidAreaJsonLen) {
        return MakeBool(env, false);
    }
    OwnedArray<char> buf;
    if (!buf.alloc(len + 1)) {
        return MakeBool(env, false);
    }
    size_t written = 0;
    if (napi_get_value_string_utf8(env, args[0], buf.data(), buf.size(), &written) != napi_ok ||
        written == 0 || written > kMaxAvoidAreaJsonLen) {
        return MakeBool(env, false);
    }
    buf.data()[written] = '\0';

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        sid = slot->state.session_id;
        if (sid == 0) {
            memcpy(slot->state.pending_avoid_area, buf.data(), written);
            slot->state.pending_avoid_area[written] = '\0';
            slot->state.pending_avoid_len = written;
            slot->state.pending_avoid_seq += 1;
            return MakeBool(env, true);
        }
    }
    if (api == nullptr) {
        return MakeBool(env, false);
    }
    const int32_t rc = api->on_avoid_area(sid, reinterpret_cast<const uint8_t*>(buf.data()), written);
    return MakeBool(env, rc == 0);
}

napi_value JsOnFoldPosture(napi_env env, napi_callback_info info) {
    size_t argc = 6;
    napi_value args[6] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 6) {
        return MakeBool(env, false);
    }
    bool is_foldable = false;
    double raw_state = 0.0;
    double rx = 0.0;
    double ry = 0.0;
    double rw = 0.0;
    double rh = 0.0;
    if (napi_get_value_bool(env, args[0], &is_foldable) != napi_ok ||
        napi_get_value_double(env, args[1], &raw_state) != napi_ok ||
        napi_get_value_double(env, args[2], &rx) != napi_ok ||
        napi_get_value_double(env, args[3], &ry) != napi_ok ||
        napi_get_value_double(env, args[4], &rw) != napi_ok ||
        napi_get_value_double(env, args[5], &rh) != napi_ok) {
        return MakeBool(env, false);
    }
    if (!(raw_state == 0.0 || raw_state == 1.0 || raw_state == 2.0 || raw_state == 3.0)) {
        return MakeBool(env, false);
    }
    constexpr double kMaxFloat = 3.402823466e+38;
    const auto in_float_range = [](double v) {
        return (v == v) && (v >= -kMaxFloat) && (v <= kMaxFloat);
    };
    if (!in_float_range(rx) || !in_float_range(ry) || !in_float_range(rw) || !in_float_range(rh) ||
        rw < 0.0 || rh < 0.0) {
        return MakeBool(env, false);
    }
    const uint8_t foldable = is_foldable ? 1 : 0;
    const uint8_t state = static_cast<uint8_t>(raw_state);
    const float x = static_cast<float>(rx);
    const float y = static_cast<float>(ry);
    const float w = static_cast<float>(rw);
    const float h = static_cast<float>(rh);

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        sid = slot->state.session_id;
        if (sid == 0) {
            slot->state.has_pending_fold_posture = true;
            slot->state.pending_fold_is_foldable = foldable;
            slot->state.pending_fold_state = state;
            slot->state.pending_fold_x = x;
            slot->state.pending_fold_y = y;
            slot->state.pending_fold_w = w;
            slot->state.pending_fold_h = h;
            slot->state.pending_fold_order_seq += 1;
            slot->state.pending_fold_seq = slot->state.pending_fold_order_seq;
            return MakeBool(env, true);
        }
    }
    if (api == nullptr) {
        return MakeBool(env, false);
    }
    const int32_t rc = api->on_fold_posture(sid, foldable, state, x, y, w, h);
    return MakeBool(env, rc == 0);
}

napi_value JsOnFoldCreases(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value args[3] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 3) {
        return MakeBool(env, false);
    }
    bool is_foldable = false;
    double raw_state = 0.0;
    if (napi_get_value_bool(env, args[0], &is_foldable) != napi_ok ||
        napi_get_value_double(env, args[1], &raw_state) != napi_ok) {
        return MakeBool(env, false);
    }
    if (!(raw_state == 0.0 || raw_state == 1.0 || raw_state == 2.0 || raw_state == 3.0)) {
        return MakeBool(env, false);
    }
    size_t len = 0;
    if (napi_get_value_string_utf8(env, args[2], nullptr, 0, &len) != napi_ok ||
        len == 0 || len > kMaxFoldCreasesJsonLen) {
        return MakeBool(env, false);
    }
    OwnedArray<char> buf;
    if (!buf.alloc(len + 1)) {
        return MakeBool(env, false);
    }
    size_t written = 0;
    if (napi_get_value_string_utf8(env, args[2], buf.data(), buf.size(), &written) != napi_ok ||
        written == 0 || written > kMaxFoldCreasesJsonLen) {
        return MakeBool(env, false);
    }
    buf.data()[written] = '\0';

    const uint8_t foldable = is_foldable ? 1 : 0;
    const uint8_t state = static_cast<uint8_t>(raw_state);
    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        sid = slot->state.session_id;
        if (sid == 0) {
            slot->state.has_pending_fold_creases = true;
            slot->state.pending_creases_is_foldable = foldable;
            slot->state.pending_creases_state = state;
            memcpy(slot->state.pending_fold_creases, buf.data(), written);
            slot->state.pending_fold_creases[written] = '\0';
            slot->state.pending_fold_creases_len = written;
            slot->state.pending_fold_order_seq += 1;
            slot->state.pending_fold_creases_seq = slot->state.pending_fold_order_seq;
            return MakeBool(env, true);
        }
    }
    if (api == nullptr || api->on_fold_creases == nullptr) {
        return MakeBool(env, false);
    }
    const int32_t rc = api->on_fold_creases(
        sid, foldable, state, reinterpret_cast<const uint8_t*>(buf.data()), written);
    return MakeBool(env, rc == 0);
}

napi_value JsOnDisplayScale(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeBool(env, false);
    }
    double raw_scale = 0.0;
    if (napi_get_value_double(env, args[0], &raw_scale) != napi_ok ||
        !isfinite(raw_scale) || raw_scale <= 0.0 || raw_scale > 32.0) {
        return MakeBool(env, false);
    }
    const float scale = static_cast<float>(raw_scale);
    if (!isfinite(scale) || !(scale > 0.0f)) {
        return MakeBool(env, false);
    }
    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint64_t window_id = 0;
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        window_id = slot->window_id;
        sid = slot->state.session_id;
        if (sid == 0) {
            slot->state.display_scale = scale;
            slot->state.has_pending_scale_factor = true;
            slot->state.pending_scale_factor = scale;
            slot->state.pending_scale_seq += 1;
            return MakeBool(env, true);
        }
    }
    if (api == nullptr || api->set_scale_factor == nullptr) {
        return MakeBool(env, false);
    }
    const int32_t rc = api->set_scale_factor(sid, scale);
    if (rc == 0) {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr && slot->state.session_id == sid) {
            slot->state.display_scale = scale;
        }
    }
    return MakeBool(env, rc == 0);
}

napi_value JsSetLocale(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeBool(env, false);
    }
    napi_valuetype value_type = napi_undefined;
    if (napi_typeof(env, args[0], &value_type) != napi_ok || value_type != napi_string) {
        return MakeBool(env, false);
    }
    size_t len = 0;
    if (napi_get_value_string_utf8(env, args[0], nullptr, 0, &len) != napi_ok ||
        len == 0 || len > kMaxLocaleTagLen) {
        return MakeBool(env, false);
    }
    char buf[kMaxLocaleTagLen + 1] = {};
    size_t written = 0;
    if (napi_get_value_string_utf8(env, args[0], buf, sizeof(buf), &written) != napi_ok ||
        written == 0 || written > kMaxLocaleTagLen) {
        return MakeBool(env, false);
    }
    buf[written] = '\0';

    const RustOhosApi* api = EnsureRustApiLoaded();
    const bool valid_locale =
        (api != nullptr && api->validate_locale != nullptr)
            ? (api->validate_locale(reinterpret_cast<const uint8_t*>(buf), written) == 0)
            : IsValidAsciiBcp47Fallback(buf, written);
    if (!valid_locale) {
        return MakeBool(env, false);
    }

    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        sid = slot->state.session_id;
        if (sid == 0) {
            memcpy(slot->state.pending_locale, buf, written);
            slot->state.pending_locale[written] = '\0';
            slot->state.pending_locale_len = written;
            slot->state.has_pending_locale = true;
            slot->state.pending_locale_seq += 1;
            return MakeBool(env, true);
        }
    }
    if (api == nullptr || api->set_locale == nullptr) {
        return MakeBool(env, false);
    }
    const int32_t rc = api->set_locale(sid, reinterpret_cast<const uint8_t*>(buf), written);
    return MakeBool(env, rc == 0);
}

napi_value JsGetImeCursorRect(napi_env env, napi_callback_info info) {
    (void)info;
    const RustOhosApi* api = EnsureRustApiLoaded();
    FormaOhosImeCursorRect rect = {};
    int32_t rc = kErrJsUnavailable;
    {
        MutexGuard draw_lock(g_draw_mutex);
        uint32_t sid = 0;
        {
            MutexGuard lock(g_mutex);
            HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
            sid = slot != nullptr ? slot->state.session_id : 0;
        }
        if (api != nullptr && api->get_ime_cursor_rect != nullptr && sid != 0) {
            rc = api->get_ime_cursor_rect(sid, &rect);
        }
    }
    if (rc != 1) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    napi_value obj = nullptr;
    if (napi_create_object(env, &obj) != napi_ok) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    napi_value vx = nullptr;
    napi_value vy = nullptr;
    napi_value vw = nullptr;
    napi_value vh = nullptr;
    if (napi_create_double(env, static_cast<double>(rect.x), &vx) != napi_ok ||
        napi_create_double(env, static_cast<double>(rect.y), &vy) != napi_ok ||
        napi_create_double(env, static_cast<double>(rect.width), &vw) != napi_ok ||
        napi_create_double(env, static_cast<double>(rect.height), &vh) != napi_ok ||
        napi_set_named_property(env, obj, "x", vx) != napi_ok ||
        napi_set_named_property(env, obj, "y", vy) != napi_ok ||
        napi_set_named_property(env, obj, "width", vw) != napi_ok ||
        napi_set_named_property(env, obj, "height", vh) != napi_ok) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    return obj;
}

bool ParseStrictU64Decimal(const char* text, size_t len, uint64_t* out) {
    if (text == nullptr || len == 0 || out == nullptr) {
        return false;
    }
    for (size_t i = 0; i < len; ++i) {
        if (text[i] < '0' || text[i] > '9') {
            return false;
        }
    }
    errno = 0;
    char* end = nullptr;
    const unsigned long long val = strtoull(text, &end, 10);
    if (errno != 0 || end != text + len) {
        return false;
    }
    *out = static_cast<uint64_t>(val);
    return true;
}

napi_value JsPerformAxAction(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value args[3] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 2) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    napi_valuetype id_type = napi_undefined;
    if (napi_typeof(env, args[0], &id_type) != napi_ok || id_type != napi_string) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    char id_buf[32] = {};
    size_t len = 0;
    if (napi_get_value_string_utf8(env, args[0], nullptr, 0, &len) != napi_ok ||
        len == 0 || len >= sizeof(id_buf)) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    size_t id_len = 0;
    if (napi_get_value_string_utf8(env, args[0], id_buf, sizeof(id_buf), &id_len) != napi_ok ||
        id_len != len || id_len == 0 || id_len >= sizeof(id_buf)) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    uint64_t element_id = 0;
    if (!ParseStrictU64Decimal(id_buf, id_len, &element_id)) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    double raw_action = -1.0;
    if (napi_get_value_double(env, args[1], &raw_action) != napi_ok ||
        !isfinite(raw_action) || raw_action < 0.0 ||
        raw_action > static_cast<double>(UINT32_MAX) ||
        static_cast<double>(static_cast<uint32_t>(raw_action)) != raw_action) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    const uint32_t action_code = static_cast<uint32_t>(raw_action);

    OwnedArray<char> text_buf;
    const uint8_t* text_ptr = nullptr;
    size_t text_len = 0;
    if (argc >= 3) {
        napi_valuetype text_type = napi_undefined;
        if (napi_typeof(env, args[2], &text_type) != napi_ok) {
            return MakeInt32(env, kErrJsInvalidArg);
        }
        if (text_type == napi_string) {
            size_t len = 0;
            if (napi_get_value_string_utf8(env, args[2], nullptr, 0, &len) != napi_ok ||
                len > kMaxTextInputLen) {
                return MakeInt32(env, kErrJsInvalidArg);
            }
            if (!text_buf.alloc(len + 1)) {
                return MakeInt32(env, kErrJsUnavailable);
            }
            size_t written = 0;
            if (napi_get_value_string_utf8(env, args[2], text_buf.data(), text_buf.size(), &written) != napi_ok ||
                written > kMaxTextInputLen) {
                return MakeInt32(env, kErrJsInvalidArg);
            }
            text_buf.data()[written] = '\0';
            text_ptr = reinterpret_cast<const uint8_t*>(text_buf.data());
            text_len = written;
        } else if (text_type != napi_undefined && text_type != napi_null) {
            return MakeInt32(env, kErrJsInvalidArg);
        }
    }

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || api->ax_perform_action == nullptr || sid == 0) {
        return MakeInt32(env, kErrJsUnavailable);
    }
    return MakeInt32(env, api->ax_perform_action(sid, element_id, action_code, text_ptr, text_len));
}

napi_value JsGetImeA11yBridgeStatus(napi_env env, napi_callback_info info) {
    (void)info;
    ProbeImeNativeControllerStatus();
    bool ime_bound = false;
    int32_t ime_rc = kErrJsUnavailable;
    bool a11y_bound = false;
    bool a11y_cb_registered = false;
    int32_t a11y_rc = kErrJsUnavailable;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        if (slot != nullptr) {
            ime_bound = slot->state.ime_bound;
            ime_rc = slot->state.ime_attach_rc;
            a11y_bound = slot->state.a11y_bound;
            a11y_cb_registered = slot->state.a11y_callbacks_registered;
            a11y_rc = slot->state.a11y_provider_rc;
        }
    }
    napi_value obj = nullptr;
    if (napi_create_object(env, &obj) != napi_ok) {
        return nullptr;
    }
    (void)napi_set_named_property(env, obj, "imeBound", MakeBool(env, ime_bound));
    (void)napi_set_named_property(env, obj, "imeAttachRc", MakeInt32(env, ime_rc));
    (void)napi_set_named_property(env, obj, "a11yBound", MakeBool(env, a11y_bound));
    (void)napi_set_named_property(env, obj, "a11yCallbacksRegistered", MakeBool(env, a11y_cb_registered));
    (void)napi_set_named_property(env, obj, "a11yProviderRc", MakeInt32(env, a11y_rc));
    return obj;
}

napi_value JsOnBackPress(napi_env env, napi_callback_info info) {
    (void)info;
    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || api->on_back_press == nullptr || sid == 0) {
        return MakeBool(env, false);
    }
    const int32_t rc = api->on_back_press(sid);
    return MakeBool(env, rc == 1);
}

napi_value JsOnKey(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value args[3] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 3) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    napi_valuetype t0 = napi_undefined;
    napi_valuetype t1 = napi_undefined;
    napi_valuetype t2 = napi_undefined;
    if (napi_typeof(env, args[0], &t0) != napi_ok || t0 != napi_number ||
        napi_typeof(env, args[1], &t1) != napi_ok || t1 != napi_number ||
        napi_typeof(env, args[2], &t2) != napi_ok || t2 != napi_boolean) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    double key_raw = 0.0;
    double mod_raw = 0.0;
    bool pressed = false;
    if (napi_get_value_double(env, args[0], &key_raw) != napi_ok ||
        napi_get_value_double(env, args[1], &mod_raw) != napi_ok ||
        napi_get_value_bool(env, args[2], &pressed) != napi_ok) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    if (!isfinite(key_raw) || key_raw < static_cast<double>(INT32_MIN) ||
        key_raw > static_cast<double>(INT32_MAX) ||
        static_cast<double>(static_cast<int32_t>(key_raw)) != key_raw ||
        !isfinite(mod_raw) || mod_raw < 0.0 ||
        mod_raw > static_cast<double>(UINT8_MAX) ||
        static_cast<double>(static_cast<uint32_t>(mod_raw)) != mod_raw) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    const int32_t keycode = static_cast<int32_t>(key_raw);
    const uint32_t modifiers = static_cast<uint32_t>(mod_raw);

    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || sid == 0) {
        return MakeInt32(env, kErrJsUnavailable);
    }
    const int32_t rc = api->on_key(sid, keycode, modifiers, pressed ? 1 : 0);
    if (rc == 0) {
        // Settle focus transitions immediately so subsequent IME/text calls target the new focus.
        const int64_t tick_rc = api->tick(sid);
        if (tick_rc < 0) {
            return MakeInt32(
                env, tick_rc < INT32_MIN ? kErrJsUnavailable : static_cast<int32_t>(tick_rc));
        }
    }
    return MakeInt32(env, rc);
}

napi_value JsOnComposition(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    napi_valuetype phase_type = napi_undefined;
    if (napi_typeof(env, args[0], &phase_type) != napi_ok || phase_type != napi_number) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    double phase_raw = -1.0;
    if (napi_get_value_double(env, args[0], &phase_raw) != napi_ok ||
        !isfinite(phase_raw) || phase_raw < 0.0 || phase_raw > 3.0 ||
        static_cast<double>(static_cast<uint8_t>(phase_raw)) != phase_raw) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    const uint8_t phase = static_cast<uint8_t>(phase_raw);

    OwnedArray<char> buf;
    const uint8_t* text_ptr = nullptr;
    size_t text_len = 0;
    if (argc >= 2) {
        napi_valuetype text_type = napi_undefined;
        if (napi_typeof(env, args[1], &text_type) != napi_ok) {
            return MakeInt32(env, kErrJsInvalidArg);
        }
        if (text_type == napi_string) {
            size_t len = 0;
            if (napi_get_value_string_utf8(env, args[1], nullptr, 0, &len) != napi_ok ||
                len > kMaxTextInputLen) {
                return MakeInt32(env, kErrJsInvalidArg);
            }
            if (len > 0) {
                if (!buf.alloc(len + 1)) {
                    return MakeInt32(env, kErrJsUnavailable);
                }
                size_t written = 0;
                if (napi_get_value_string_utf8(env, args[1], buf.data(), buf.size(), &written) != napi_ok ||
                    written == 0 || written > kMaxTextInputLen) {
                    return MakeInt32(env, kErrJsInvalidArg);
                }
                buf.data()[written] = '\0';
                text_ptr = reinterpret_cast<const uint8_t*>(buf.data());
                text_len = written;
            }
        } else if (text_type != napi_undefined && text_type != napi_null) {
            return MakeInt32(env, kErrJsInvalidArg);
        }
    }
    if (phase == 2 && text_len == 0) {
        return MakeInt32(env, kErrJsInvalidArg);
    }

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || sid == 0) {
        return MakeInt32(env, kErrJsUnavailable);
    }
    const int32_t rc = api->on_composition(sid, phase, text_ptr, text_len);
    return MakeInt32(env, rc);
}

napi_value JsOnTextInput(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    napi_valuetype value_type = napi_undefined;
    if (napi_typeof(env, args[0], &value_type) != napi_ok || value_type != napi_string) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    size_t len = 0;
    if (napi_get_value_string_utf8(env, args[0], nullptr, 0, &len) != napi_ok ||
        len == 0 || len > kMaxTextInputLen) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    OwnedArray<char> buf;
    if (!buf.alloc(len + 1)) {
        return MakeInt32(env, kErrJsUnavailable);
    }
    size_t written = 0;
    if (napi_get_value_string_utf8(env, args[0], buf.data(), buf.size(), &written) != napi_ok ||
        written == 0 || written > kMaxTextInputLen) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    buf.data()[written] = '\0';

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || sid == 0) {
        return MakeInt32(env, kErrJsUnavailable);
    }
    // Preserve the exact C-ABI contract: 1 = handled, 0 = ignored, < 0 = error.
    const int32_t rc =
        api->on_text_input(sid, reinterpret_cast<const uint8_t*>(buf.data()), written);
    return MakeInt32(env, rc);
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
    if (!isfinite(w_raw) || !isfinite(h_raw) ||
        w_raw < 1.0 || h_raw < 1.0 ||
        w_raw > static_cast<double>(kMaxSurfaceDim) ||
        h_raw > static_cast<double>(kMaxSurfaceDim)) {
        return MakeBool(env, false);
    }

    const uint64_t width = static_cast<uint64_t>(w_raw);
    const uint64_t height = static_cast<uint64_t>(h_raw);
    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint64_t window_id = 0;
    OHNativeWindow* target = nullptr;
    uint32_t sid = 0;
    bool dark_mode = false;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        window_id = slot->window_id;
        target = slot->state.window;
        sid = slot->state.session_id;
        dark_mode = slot->state.dark_mode;
    }
    if (api != nullptr && sid != 0) {
        uint32_t rw = 0;
        uint32_t rh = 0;
        ComputeRenderSize(width, height, &rw, &rh);
        if (api->resize(sid, rw, rh) != 0) {
            return MakeBool(env, false);
        }
        {
            MutexGuard lock(g_mutex);
            HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
            if (slot == nullptr || slot->state.session_id != sid) {
                return MakeBool(env, false);
            }
            slot->state.width = width;
            slot->state.height = height;
            slot->state.render_w = rw;
            slot->state.render_h = rh;
        }
        int64_t ax_count = 0;
        if (target != nullptr && PresentRustFrame(target, width, height, sid, rw, rh, dark_mode, &ax_count)) {
            MutexGuard lock(g_mutex);
            HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
            if (slot != nullptr && slot->state.session_id == sid) {
                slot->state.frames_presented += 1;
                slot->state.last_ax_count = ax_count;
            }
        }
    } else if (sid == 0) {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(window_id);
        if (slot != nullptr && slot->state.session_id == 0) {
            slot->state.width = width;
            slot->state.height = height;
        }
    } else {
        return MakeBool(env, false);
    }
    return MakeBool(env, true);
}

bool ParseExactInt32(napi_env env, napi_value value, int32_t* out) {
    napi_valuetype type = napi_undefined;
    if (napi_typeof(env, value, &type) != napi_ok || type != napi_number) {
        return false;
    }
    double raw = 0.0;
    if (napi_get_value_double(env, value, &raw) != napi_ok ||
        !isfinite(raw) || raw < static_cast<double>(INT32_MIN) ||
        raw > static_cast<double>(INT32_MAX) ||
        static_cast<double>(static_cast<int32_t>(raw)) != raw) {
        return false;
    }
    *out = static_cast<int32_t>(raw);
    return true;
}

napi_value JsOnImeCommitV3(napi_env env, napi_callback_info info) {
    size_t argc = 4;
    napi_value args[4] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 4) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    napi_valuetype text_type = napi_undefined;
    if (napi_typeof(env, args[0], &text_type) != napi_ok || text_type != napi_string) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    int32_t cursor = 0;
    int32_t composing_start = 0;
    int32_t composing_end = 0;
    if (!ParseExactInt32(env, args[1], &cursor) ||
        !ParseExactInt32(env, args[2], &composing_start) ||
        !ParseExactInt32(env, args[3], &composing_end)) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    size_t len = 0;
    if (napi_get_value_string_utf8(env, args[0], nullptr, 0, &len) != napi_ok ||
        len > kMaxTextInputLen) {
        return MakeInt32(env, kErrJsInvalidArg);
    }
    OwnedArray<char> buf;
    const uint8_t* utf8_ptr = nullptr;
    size_t utf8_len = 0;
    if (len > 0) {
        if (!buf.alloc(len + 1)) {
            return MakeInt32(env, kErrJsUnavailable);
        }
        size_t written = 0;
        if (napi_get_value_string_utf8(env, args[0], buf.data(), buf.size(), &written) != napi_ok ||
            written == 0 || written > kMaxTextInputLen) {
            return MakeInt32(env, kErrJsInvalidArg);
        }
        buf.data()[written] = '\0';
        utf8_ptr = reinterpret_cast<const uint8_t*>(buf.data());
        utf8_len = written;
    }

    const RustOhosApi* api = EnsureRustApiLoaded();
    DrainPendingA11yActionsOnUiThread();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || sid == 0) {
        return MakeInt32(env, kErrJsUnavailable);
    }
    const int32_t rc =
        api->ime_commit_v3(sid, utf8_ptr, utf8_len, cursor, composing_start, composing_end);
    return MakeInt32(env, rc);
}

napi_value JsGetAxSnapshotV3(napi_env env, napi_callback_info info) {
    (void)info;
    const RustOhosApi* api = EnsureRustApiLoaded();
    OwnedArray<char> buf;
    int32_t written = 0;
    bool has_data = false;
    {
        MutexGuard draw_lock(g_draw_mutex);
        uint32_t sid = 0;
        {
            MutexGuard lock(g_mutex);
            HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
            sid = slot != nullptr ? slot->state.session_id : 0;
        }
        if (api != nullptr && sid != 0) {
            const int32_t req = api->get_ax_snapshot_v3(sid, nullptr, 0);
            if (req >= 0 && static_cast<size_t>(req) <= kMaxAxSnapshotBytes) {
                if (req == 0) {
                    has_data = true;
                    written = 0;
                } else if (buf.alloc(static_cast<size_t>(req))) {
                    written = api->get_ax_snapshot_v3(
                        sid, reinterpret_cast<uint8_t*>(buf.data()), buf.size());
                    if (written >= 0 && static_cast<size_t>(written) <= buf.size()) {
                        has_data = true;
                    }
                }
            }
        }
    }
    if (!has_data) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    napi_value out = nullptr;
    const char* str_ptr = (written == 0) ? "" : buf.data();
    if (napi_create_string_utf8(env, str_ptr, static_cast<size_t>(written), &out) != napi_ok) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    return out;
}

napi_value JsSetAppearance(napi_env env, napi_callback_info info) {
    size_t argc = 4;
    napi_value args[4] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 4) {
        return MakeBool(env, false);
    }
    napi_valuetype t0 = napi_undefined;
    napi_valuetype t1 = napi_undefined;
    napi_valuetype t3 = napi_undefined;
    if (napi_typeof(env, args[0], &t0) != napi_ok || t0 != napi_boolean ||
        napi_typeof(env, args[1], &t1) != napi_ok || t1 != napi_boolean ||
        napi_typeof(env, args[3], &t3) != napi_ok || t3 != napi_boolean) {
        return MakeBool(env, false);
    }
    bool is_pc = false;
    bool dark = false;
    int32_t contrast_mode = 0;
    bool reduced_motion = false;
    if (napi_get_value_bool(env, args[0], &is_pc) != napi_ok ||
        napi_get_value_bool(env, args[1], &dark) != napi_ok ||
        !ParseExactInt32(env, args[2], &contrast_mode) ||
        napi_get_value_bool(env, args[3], &reduced_motion) != napi_ok) {
        return MakeBool(env, false);
    }
    if (contrast_mode < 0 || contrast_mode > 2) {
        return MakeBool(env, false);
    }
    FormaOhosAppearance desired = {};
    desired.form_factor = is_pc ? 1u : 0u;
    desired.dark = dark ? 1u : 0u;
    desired.contrast_mode = static_cast<uint32_t>(contrast_mode);
    desired.reduced_motion = reduced_motion ? 1u : 0u;

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    return MakeBool(env, ApplyAppearanceLocked(api, desired));
}

napi_value JsSetDarkMode(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeBool(env, false);
    }
    napi_valuetype value_type = napi_undefined;
    if (napi_typeof(env, args[0], &value_type) != napi_ok || value_type != napi_boolean) {
        return MakeBool(env, false);
    }
    bool dark = false;
    if (napi_get_value_bool(env, args[0], &dark) != napi_ok) {
        return MakeBool(env, false);
    }

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    FormaOhosAppearance desired = {};
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        desired = CurrentAppearanceLocked(slot->state);
    }
    desired.dark = dark ? 1u : 0u;
    return MakeBool(env, ApplyAppearanceLocked(api, desired));
}

napi_value JsExportContinuity(napi_env env, napi_callback_info info) {
    (void)info;
    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || sid == 0) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }

    OwnedArray<uint8_t> packet;
    if (!packet.alloc(kMaxContinuityBytes)) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    const int64_t n = api->export_fhmc(sid, packet.data(), packet.size());
    if (n <= 0 || static_cast<size_t>(n) > packet.size()) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    const size_t out_len = static_cast<size_t>(n);
    void* out_data = nullptr;
    napi_value ab = nullptr;
    if (napi_create_arraybuffer(env, out_len, &out_data, &ab) != napi_ok || out_data == nullptr) {
        napi_value undef = nullptr;
        (void)napi_get_undefined(env, &undef);
        return undef;
    }
    memcpy(out_data, packet.data(), out_len);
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
    if (napi_get_arraybuffer_info(env, args[0], &raw, &byte_len) != napi_ok ||
        raw == nullptr || byte_len == 0 || byte_len > kMaxContinuityBytes) {
        return MakeBool(env, false);
    }

    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    uint32_t sid = 0;
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        sid = slot != nullptr ? slot->state.session_id : 0;
    }
    if (api == nullptr || sid == 0) {
        return MakeBool(env, false);
    }
    const int32_t rc = api->restore_fhmc(sid, static_cast<const uint8_t*>(raw), byte_len);
    return MakeBool(env, rc == 0);
}

napi_value JsSetFormFactor(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeBool(env, false);
    }
    napi_valuetype value_type = napi_undefined;
    if (napi_typeof(env, args[0], &value_type) != napi_ok || value_type != napi_boolean) {
        return MakeBool(env, false);
    }
    bool is_pc = false;
    if (napi_get_value_bool(env, args[0], &is_pc) != napi_ok) {
        return MakeBool(env, false);
    }
    const RustOhosApi* api = EnsureRustApiLoaded();
    MutexGuard draw_lock(g_draw_mutex);
    FormaOhosAppearance desired = {};
    {
        MutexGuard lock(g_mutex);
        HostWindowSlot* slot = GetOrAllocPrimarySlotLocked();
        if (slot == nullptr) {
            return MakeBool(env, false);
        }
        desired = CurrentAppearanceLocked(slot->state);
    }
    desired.form_factor = is_pc ? 1u : 0u;
    const bool ok = ApplyAppearanceLocked(api, desired);
    if (ok) {
        FORMA_LOGW("FORMA_OHOS_FORM_FACTOR pc=%{public}d", is_pc ? 1 : 0);
    }
    return MakeBool(env, ok);
}

napi_value JsGetStatus(napi_env env, napi_callback_info info) {
    (void)info;
    char buf[448] = {};
    {
        MutexGuard lock(g_mutex);
        const HostWindowSlot* slot = FindSlotByWindowIdLocked(g_windows.primary_window_id);
        const size_t active_windows = CountActiveWindowsLocked();
        const HostState empty = {};
        const HostState& state = slot != nullptr ? slot->state : empty;
        const uint64_t wid = slot != nullptr ? slot->window_id : 0;
        snprintf(buf,
                 sizeof(buf),
                 "{\"windowId\":%llu,\"windows\":%zu,\"w\":%llu,\"h\":%llu,\"dark\":%s,\"formFactor\":\"%s\",\"frames\":%llu,\"touches\":%llu,\"keys\":%llu,\"mice\":%llu,\"axes\":%llu,\"ax\":%lld,\"rustSo\":%s}",
                 static_cast<unsigned long long>(wid),
                 active_windows,
                 static_cast<unsigned long long>(state.width),
                 static_cast<unsigned long long>(state.height),
                 state.dark_mode ? "true" : "false",
                 state.is_pc_form_factor ? "pc" : "mobile",
                 static_cast<unsigned long long>(state.frames_presented),
                 static_cast<unsigned long long>(state.touch_events),
                 static_cast<unsigned long long>(state.key_events),
                 static_cast<unsigned long long>(state.mouse_events),
                 static_cast<unsigned long long>(state.axis_events),
                 static_cast<long long>(state.last_ax_count),
                 g_windows.rust_so_loaded ? "true" : "false");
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
        {"onFoldPosture", nullptr, JsOnFoldPosture, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onFoldCreases", nullptr, JsOnFoldCreases, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onDisplayScale", nullptr, JsOnDisplayScale, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onBackPress", nullptr, JsOnBackPress, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onKey", nullptr, JsOnKey, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onComposition", nullptr, JsOnComposition, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onTextInput", nullptr, JsOnTextInput, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onImeCommitV3", nullptr, JsOnImeCommitV3, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"onWindowResize", nullptr, JsOnWindowResize, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"setAppearance", nullptr, JsSetAppearance, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"setDarkMode", nullptr, JsSetDarkMode, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"setFormFactor", nullptr, JsSetFormFactor, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"setLocale", nullptr, JsSetLocale, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"getImeCursorRect", nullptr, JsGetImeCursorRect, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"exportContinuity", nullptr, JsExportContinuity, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"restoreContinuity", nullptr, JsRestoreContinuity, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"getAxSnapshotV3", nullptr, JsGetAxSnapshotV3, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"performAxAction", nullptr, JsPerformAxAction, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"getImeA11yBridgeStatus", nullptr, JsGetImeA11yBridgeStatus, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"getStatus", nullptr, JsGetStatus, nullptr, nullptr, nullptr, napi_default, nullptr},
    };
    const napi_status def_rc =
        napi_define_properties(env, exports, sizeof(desc) / sizeof(desc[0]), desc);
    if (def_rc != napi_ok) {
        FORMA_LOGE("napi_define_properties failed rc=%{public}d", static_cast<int>(def_rc));
        (void)napi_throw_error(env, nullptr, "forma_ohos_host napi_define_properties failed");
        return nullptr;
    }

    // Initialize wake TSFN before binding AccessibilityProvider callbacks so no early action misses wake.
    EnsureA11yTsfnInitialized(env);

    // Bind native XComponent callbacks when loaded via XComponent({ libraryname: 'forma_ohos_host' }).
    napi_value export_instance = nullptr;
    if (napi_get_named_property(env, exports, OH_NATIVE_XCOMPONENT_OBJ, &export_instance) != napi_ok) {
        ClearPendingException(env);
    } else if (export_instance != nullptr) {
        OH_NativeXComponent* native_xc = nullptr;
        const napi_status unwrap_rc =
            napi_unwrap(env, export_instance, reinterpret_cast<void**>(&native_xc));
        if (unwrap_rc == napi_ok && native_xc != nullptr) {
            {
                MutexGuard lock(g_mutex);
                (void)FindOrAllocSlotByComponentLocked(native_xc, nullptr);
            }
            const int32_t reg_rc = OH_NativeXComponent_RegisterCallback(native_xc, &g_xc_callback);
            if (reg_rc != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
                FORMA_LOGE("OH_NativeXComponent_RegisterCallback failed rc=%{public}d", reg_rc);
            }
            const int32_t key_rc = OH_NativeXComponent_RegisterKeyEventCallback(native_xc, OnKeyEventCB);
            if (key_rc != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
                FORMA_LOGE("OH_NativeXComponent_RegisterKeyEventCallback failed rc=%{public}d", key_rc);
            }
            const int32_t mouse_rc =
                OH_NativeXComponent_RegisterMouseEventCallback(native_xc, &g_mouse_callback);
            if (mouse_rc != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
                FORMA_LOGE("OH_NativeXComponent_RegisterMouseEventCallback failed rc=%{public}d", mouse_rc);
            }
            const int32_t axis_rc = OH_NativeXComponent_RegisterUIInputEventCallback(
                native_xc, DispatchAxisEventCB, ARKUI_UIINPUTEVENT_TYPE_AXIS);
            if (axis_rc != OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
                FORMA_LOGE("OH_NativeXComponent_RegisterUIInputEventCallback(AXIS) failed rc=%{public}d", axis_rc);
            }
            BindAccessibilityProviderForXComponent(native_xc);
            ProbeImeNativeControllerStatus();
        } else {
            ClearPendingException(env);
        }
    }

    // Resolve libforma_ohos_napi.so C-ABI symbols unlocked before any surface callback runs.
    (void)EnsureRustApiLoaded();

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
