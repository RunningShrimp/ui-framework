//! NativeActivity E2E 宿主(M7.8 E4):`android_native_app_glue` 契约之上的
//! 最小可运行宿主。链入 NDK 自带 glue(build.rs),导出 `android_main`,把
//! glue 分发的 `APP_CMD` 生命周期与 `onInputEvent` 回调翻译为
//! [`NativeEvent`],驱动 [`ShellRuntime`] 的完整帧循环(P0…P7 + 上屏)。
//!
//! 事件路径设计:宿主走 glue 的 `onInputEvent` 回调(glue 自己 attach 输入
//! 队列到 `LOOPER_ID_INPUT`),不再调用 [`surface` 的 `attach_input_queue`]
//! —— 双 attach 会让同一队列被 glue 的 `process_input`(getEvent+finish)与
//! 自绘 `pump_os` 争抢。输入事件经静态队列转交主循环,与 glue 单线程模型一致。
//!
//! 验证级别:运行级(M7.8)。`e2e_*` 行经 `__android_log_write` 写入 logcat
//! (tag `FORMA_E2E`),由 `scripts/check-android-run.sh` 抓取作为证据;
//! 像素证据用 `adb screencap`(应用进程无 /data/local/tmp 写权限,不落应用内 PNG)。

use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::time::{Duration, Instant};

use forma_engine::FrameEngine;
use forma_kernel::{FormaError, ReactiveGraph};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_rust_dsl::mount;
use forma_rust_dsl::view::{Button, Element, Text, View};
use forma_shell::{ShellRuntime, WindowId, WindowSpec};
use forma_shell_native::NativeEvent;

use crate::ffi;
use crate::keymap::map_android_key;
use crate::surface::{AndroidSurface, POLL_INTERVAL};

/// E2E 宿主使用的逻辑窗口 id(surface.open 返回 1,回调先于 open 到达也用同一 id)。
const E2E_WINDOW_ID: u64 = 1;
/// `APP_CMD_INIT_WINDOW`(glue 枚举序)。
const APP_CMD_INIT_WINDOW: c_int = 1;
/// `APP_CMD_TERM_WINDOW`。
const APP_CMD_TERM_WINDOW: c_int = 2;
/// `APP_CMD_DESTROY`。
const APP_CMD_DESTROY: c_int = 15;
/// E2E 自动退出时长(与 win32/macos 范式一致)。
const E2E_DURATION: Duration = Duration::from_secs(30);
/// 逻辑渲染尺寸(与 win32/macos 范式一致;`setBuffersGeometry` 把窗口缓冲缩到该尺寸)。
const RENDER_WIDTH: u32 = 480;
const RENDER_HEIGHT: u32 = 320;

/// `ARect`(glue 的 contentRect 字段类型;只声明不使用)。
#[repr(C)]
struct ARect {
    /// 左。
    left: c_int,
    /// 上。
    top: c_int,
    /// 右。
    right: c_int,
    /// 下。
    bottom: c_int,
}

/// `android_app` 公共前缀(NDK glue 27.2 :109-160;宿主只读前缀字段)。
#[repr(C)]
struct AndroidApp {
    /// 宿主私有数据(未用)。
    user_data: *mut c_void,
    /// 生命周期命令回调。
    on_app_cmd: Option<unsafe extern "C" fn(*mut AndroidApp, c_int)>,
    /// 输入事件回调(返回 1 = 已处理)。
    on_input_event: Option<unsafe extern "C" fn(*mut AndroidApp, *const ffi::AInputEvent) -> c_int>,
    /// `ANativeActivity*`(供 finish 用)。
    activity: *mut c_void,
    /// `AConfiguration*`(未用)。
    config: *mut c_void,
    /// 保存态(未用)。
    saved_state: *mut c_void,
    /// 保存态长度。
    saved_state_size: usize,
    /// glue 线程 looper。
    looper: *mut ffi::ALooper,
    /// 输入队列(glue 自己 attach)。
    input_queue: *mut ffi::AInputQueue,
    /// 当前 `ANativeWindow*`。
    window: *mut ffi::ANativeWindow,
    /// 内容矩形。
    content_rect: ARect,
    /// 活动状态。
    activity_state: c_int,
    /// 非零 = glue 要求销毁退出。
    destroy_requested: c_int,
}

/// `android_poll_source`(glue 命令源;process 由 glue 的 process_cmd 提供)。
#[repr(C)]
struct AndroidPollSource {
    /// 源 ident(LOOPER_ID_MAIN)。
    id: c_int,
    /// 所属 android_app。
    app: *mut AndroidApp,
    /// 分发函数(glue 提供)。
    process: Option<unsafe extern "C" fn(*mut AndroidApp, *mut AndroidPollSource)>,
}

unsafe extern "C" {
    /// 写 logcat(liblog)。
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    /// 请求活动结束(libandroid)。
    fn ANativeActivity_finish(activity: *mut c_void);
    /// glue 侧 NativeActivity 入口(build.rs 以 -D 从 ANativeActivity_onCreate 重命名)。
    fn forma_glue_activity_on_create(
        activity: *mut c_void,
        saved_state: *mut c_void,
        saved_state_size: usize,
    ) -> c_int;
}

/// 当前窗口句柄(INIT_WINDOW 置位 / TERM_WINDOW 清空)。
static HOST_WINDOW: AtomicPtr<ffi::ANativeWindow> = AtomicPtr::new(ptr::null_mut());
/// `ANativeActivity*`(供自动退出 finish)。
static HOST_ACTIVITY: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
/// DESTROY 收到后的退出旗标。
static HOST_FINISH: AtomicBool = AtomicBool::new(false);
/// 回调线程 → 主循环的原生事件队列(同线程,Mutex 只为跨静态共享)。
static HOST_EVENTS: Mutex<Vec<NativeEvent>> = Mutex::new(Vec::new());

/// 主循环持有的运行时状态(窗口就绪后构建一次)。
struct HostState {
    /// 壳运行时(含 AndroidSurface)。
    runtime: ShellRuntime<AndroidSurface>,
    /// 打开的窗口 id。
    id: WindowId,
    /// 响应式图。
    graph: ReactiveGraph,
    /// 帧预算起点。
    started: Instant,
}

/// glue 入口:导出符号由 NativeActivity 经 `android.app.lib_name` 查找。
///
/// # Safety
/// `app` 必须由 glue 的 `android_app_entry` 传入(其 looper TLS 已就绪)。
#[unsafe(no_mangle)]
unsafe extern "C" fn android_main(app: *mut AndroidApp) {
    let state = unsafe { run_host(app) };
    if let Err(error) = state {
        e2e_log(&format!("e2e_fatal {error:?}"));
    }
}

/// NativeActivity 动态入口(`android.app.lib_name` 解析目标)。
///
/// rustc 对 cdylib 施加 version script(只导出 Rust `#[no_mangle]` 符号),
/// C 侧定义的 ANativeActivity_onCreate 会被降为 local(E4 实测
/// UnsatisfiedLinkError 根因);故由本 Rust 包装导出并转发给重命名后的
/// glue 入口(见 build.rs 的 -D)。
///
/// # Safety
/// 仅由 Android 运行时调用;`activity` 必须是合法 `ANativeActivity*`。
#[unsafe(no_mangle)]
unsafe extern "C" fn ANativeActivity_onCreate(
    activity: *mut c_void,
    saved_state: *mut c_void,
    saved_state_size: usize,
) -> c_int {
    // SAFETY: 参数原样转发给 glue;契约见 android_native_app_glue.h。
    unsafe { forma_glue_activity_on_create(activity, saved_state, saved_state_size) }
}

/// 宿主主流程:装回调 → 等窗口 → 引擎帧循环 → 30 秒自动 finish。
///
/// # Safety
/// 同 [`android_main`]。
unsafe fn run_host(app: *mut AndroidApp) -> Result<(), FormaError> {
    // SAFETY: app 由 glue 传入且非空;回调装配必须在引擎帧循环前完成。
    unsafe {
        (*app).on_app_cmd = Some(handle_cmd);
        (*app).on_input_event = Some(handle_input);
    }
    e2e_log("e2e_boot pending-window");
    let mut state: Option<HostState> = None;
    loop {
        pump_looper();
        if HOST_FINISH.load(Ordering::Acquire) || unsafe { (*app).destroy_requested } != 0 {
            break;
        }
        let window = HOST_WINDOW.load(Ordering::Acquire);
        if window.is_null() {
            std::thread::sleep(POLL_INTERVAL);
            continue;
        }
        if state.is_none() {
            match boot(window) {
                Ok(booted) => {
                    e2e_log("e2e_boot ready");
                    state = Some(booted);
                }
                Err(error) => {
                    e2e_log(&format!("e2e_boot_failed {error:?}"));
                    request_finish();
                    break;
                }
            }
        }
        let Some(host) = state.as_mut() else {
            std::thread::sleep(POLL_INTERVAL);
            continue;
        };
        let pump = host.runtime.pump(&host.graph)?;
        if pump.exited {
            break;
        }
        let drained = drain_events();
        let inputs: Vec<forma_engine::EngineInput> = drained
            .iter()
            .filter_map(forma_shell_native::input_event)
            .collect();
        if !inputs.is_empty() {
            e2e_log(&format!("e2e_input n={} {:?}", inputs.len(), inputs));
        }
        host.runtime
            .tick_with_inputs(host.id, &host.graph, &inputs)?;
        host.runtime.present_in_shell(host.id)?;
        if host.started.elapsed() > E2E_DURATION {
            e2e_log("e2e_timeout");
            request_finish();
            break;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    e2e_log("e2e_exit");
    Ok(())
}

/// 构建引擎并打开窗口(glue 首个 INIT_WINDOW 之后调用一次)。
fn boot(window: *mut ffi::ANativeWindow) -> Result<HostState, FormaError> {
    let display_width = unsafe { ffi::ANativeWindow_getWidth(window) }.max(1) as u32;
    let display_height = unsafe { ffi::ANativeWindow_getHeight(window) }.max(1) as u32;
    e2e_log(&format!("e2e_display {display_width}x{display_height}"));
    let mut surface = AndroidSurface::new();
    surface.attach_window(window.cast());
    let mut runtime = ShellRuntime::new(surface);
    let id = runtime.open(&WindowSpec::new(
        "FormaUI Android E2E",
        RENDER_WIDTH,
        RENDER_HEIGHT,
    ))?;
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: RENDER_WIDTH as f32,
        height: RENDER_HEIGHT as f32,
    });
    engine.backend = Box::new(CpuBackend::new(RENDER_WIDTH as u16, RENDER_HEIGHT as u16));
    let view = build_view();
    let mounted = mount(&mut engine, None, &view)?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
    }
    runtime.attach(id, engine, mounted.root)?;
    Ok(HostState {
        runtime,
        id,
        graph,
        started: Instant::now(),
    })
}

/// E2E 视图(与 win32/macos 范式同一布局,便于跨端像素对比)。
fn build_view() -> View {
    Element::column(12.0)
        .padding(20.0)
        .fill([250, 250, 250, 255])
        .push(Text::title("FormaUI Android 窗口").color([24, 24, 27, 255]))
        .push(
            Text::new("NativeActivity glue -> P0..P7 -> ANativeWindow").color([107, 114, 128, 255]),
        )
        .push(Button::new("点我").fill([59, 130, 246, 255]))
        .into()
}

/// 分发 glue 的 looper 命令源(非阻塞)。
fn pump_looper() {
    loop {
        let mut fd: c_int = 0;
        let mut events: c_int = 0;
        let mut data: *mut c_void = ptr::null_mut();
        // SAFETY: out 参数均为本栈局部;timeout 0 = 非阻塞轮询。
        let ident = unsafe { ffi::ALooper_pollAll(0, &mut fd, &mut events, &mut data) };
        if ident < 0 {
            break;
        }
        // glue 的两个源共用 AndroidPollSource 形状:MAIN=命令分发(process_cmd),
        // INPUT=输入分发(process_input → onInputEvent)。宿主自管 pollAll 循环,
        // 两个 ident 都必须手动调 process,否则输入事件被 poll 走却无人处理。
        if (ident == ffi::LOOPER_ID_MAIN || ident == ffi::LOOPER_ID_INPUT) && !data.is_null() {
            let source = data.cast::<AndroidPollSource>();
            // SAFETY: source 由 glue 在 addFd 时分配,生命周期覆盖 android_main。
            unsafe {
                if let Some(process) = (*source).process {
                    process((*source).app, source);
                }
            }
        }
    }
}

/// glue 生命周期回调:窗口就绪/销毁/退出。
///
/// # Safety
/// 由 glue 的 process_cmd 在 glue 线程调用;`app` 指向 glue 的 android_app。
unsafe extern "C" fn handle_cmd(app: *mut AndroidApp, cmd: c_int) {
    // SAFETY: app 由 glue 传入且非空;读前缀字段在 glue 线程内无竞争。
    unsafe {
        match cmd {
            APP_CMD_INIT_WINDOW => {
                HOST_WINDOW.store((*app).window, Ordering::Release);
                HOST_ACTIVITY.store((*app).activity, Ordering::Release);
            }
            APP_CMD_TERM_WINDOW => {
                HOST_WINDOW.store(ptr::null_mut(), Ordering::Release);
            }
            APP_CMD_DESTROY => {
                HOST_FINISH.store(true, Ordering::Release);
            }
            _ => {}
        }
    }
}

/// glue 输入回调:翻译为 [`NativeEvent`] 入静态队列。
///
/// # Safety
/// 由 glue 的 process_input 在 glue 线程调用;`event` 为本次输入事件。
unsafe extern "C" fn handle_input(_app: *mut AndroidApp, event: *const ffi::AInputEvent) -> c_int {
    if event.is_null() {
        return 0;
    }
    // SAFETY: event 非空;各 getter 只读事件结构。
    unsafe {
        let event_type = ffi::AInputEvent_getType(event);
        let native = if event_type == ffi::AINPUT_EVENT_TYPE_KEY {
            if ffi::AKeyEvent_getAction(event) == ffi::AKEY_EVENT_ACTION_DOWN {
                Some(NativeEvent::KeyPressed {
                    id: WindowId(E2E_WINDOW_ID),
                    key: map_android_key(ffi::AKeyEvent_getKeyCode(event)),
                    shift: ffi::AKeyEvent_getMetaState(event) & 1 != 0,
                })
            } else {
                None
            }
        } else if event_type == ffi::AINPUT_EVENT_TYPE_MOTION {
            let action = ffi::AMotionEvent_getAction(event) & ffi::AMOTION_EVENT_ACTION_MASK;
            let x = ffi::AMotionEvent_getAxisValue(event, ffi::AMOTION_EVENT_AXIS_X, 0);
            let y = ffi::AMotionEvent_getAxisValue(event, ffi::AMOTION_EVENT_AXIS_Y, 0);
            match action {
                ffi::AMOTION_EVENT_ACTION_DOWN => Some(NativeEvent::PointerPressed {
                    id: WindowId(E2E_WINDOW_ID),
                    x,
                    y,
                }),
                ffi::AMOTION_EVENT_ACTION_MOVE => Some(NativeEvent::PointerMoved {
                    id: WindowId(E2E_WINDOW_ID),
                    x,
                    y,
                }),
                ffi::AMOTION_EVENT_ACTION_UP => Some(NativeEvent::PointerReleased {
                    id: WindowId(E2E_WINDOW_ID),
                    x,
                    y,
                }),
                _ => None,
            }
        } else {
            None
        };
        if let Some(native) = native {
            if let Ok(mut queue) = HOST_EVENTS.lock() {
                queue.push(native);
            }
            return 1;
        }
    }
    0
}

/// 排空回调队列(主循环每帧一次)。
fn drain_events() -> Vec<NativeEvent> {
    HOST_EVENTS
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default()
}

/// 请求活动结束(异常路径 / 30 秒预算到点)。
fn request_finish() {
    let activity = HOST_ACTIVITY.load(Ordering::Acquire);
    if !activity.is_null() {
        // SAFETY: activity 来自 glue 的 android_app,进程仍存活。
        unsafe { ANativeActivity_finish(activity) };
    }
}

/// 写一行 E2E 日志到 logcat(tag `FORMA_E2E`,priority INFO=4)。
fn e2e_log(line: &str) {
    let Ok(text) = CString::new(line) else {
        return;
    };
    // SAFETY: 两个参数均为合法 C 字符串,liblog 只读。
    unsafe {
        __android_log_write(4, c"FORMA_E2E".as_ptr(), text.as_ptr());
    }
}
