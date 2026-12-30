//! 嵌入式 Linux `/dev/fb0` + `evdev` 纯安全直驱后端(零 `unsafe`,零 X11/Wayland/GTK4)。
//!
//! 全部 POSIX `open`/`ioctl`/`mmap`/`read`/`close` 收口于 [`crate::linux::ffi`]
//! (仅 `target_os = "linux"` 且启用 `fbdev` feature 时编译);本模块提供全平台可测的:
//! - [`FbPixelLayout`] 与 [`FbdevGeometry`]:像素格式识别与行跨度校验;
//! - [`FbdevSurface`]:`/dev/fb*` 或内存后备的 [`Surface`] + [`PresentTarget`],
//!   支持整帧/局部脏矩形行拷贝与 [`FbdevSurface::present_rgba_strip`] 条带直写;
//! - [`TouchAxisCalibration`] 与 [`EvdevDecoder`]:`evdev` 触摸/旋钮/按键 → [`PlatformEvent`]。

use forma_kernel::{FormaError, Key, PixelBuffer, Rect};
use forma_runtime::{
    Modifiers, PlatformCapabilities, PlatformEvent, PointerKind, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec, capability_denied,
};

const EXT: &str = "shell.linux.fbdev";

/// `evdev` 同步事件类型(`EV_SYN`)。
pub const EV_SYN: u16 = 0x00;
/// `evdev` 同步帧结束报告(`SYN_REPORT`)。
pub const SYN_REPORT: u16 = 0x00;
/// `evdev` 按键事件类型(`EV_KEY`)。
pub const EV_KEY: u16 = 0x01;
/// `evdev` 相对轴事件类型(`EV_REL`)。
pub const EV_REL: u16 = 0x02;
/// `evdev` 绝对轴事件类型(`EV_ABS`)。
pub const EV_ABS: u16 = 0x03;

/// 单点触摸 X 轴(`ABS_X`)。
pub const ABS_X: u16 = 0x00;
/// 单点触摸 Y 轴(`ABS_Y`)。
pub const ABS_Y: u16 = 0x01;
/// 多点触摸 X 轴(`ABS_MT_POSITION_X`)。
pub const ABS_MT_POSITION_X: u16 = 0x35;
/// 多点触摸 Y 轴(`ABS_MT_POSITION_Y`)。
pub const ABS_MT_POSITION_Y: u16 = 0x36;
/// 触摸按下/抬起按键码(`BTN_TOUCH`,经 `EV_KEY` 上报)。
pub const BTN_TOUCH: u16 = 0x14a;

/// 旋转编码器轴(`REL_DIAL`)。
pub const REL_DIAL: u16 = 0x07;
/// 垂直滚轮轴(`REL_WHEEL`)。
pub const REL_WHEEL: u16 = 0x08;

/// Linux `KEY_ESC`。
pub const KEY_ESC: u16 = 1;
/// Linux `KEY_BACKSPACE`。
pub const KEY_BACKSPACE: u16 = 14;
/// Linux `KEY_TAB`。
pub const KEY_TAB: u16 = 15;
/// Linux `KEY_ENTER`。
pub const KEY_ENTER: u16 = 28;
/// Linux `KEY_SPACE`。
pub const KEY_SPACE: u16 = 57;
/// Linux `KEY_UP`。
pub const KEY_UP: u16 = 103;
/// Linux `KEY_LEFT`。
pub const KEY_LEFT: u16 = 105;
/// Linux `KEY_RIGHT`。
pub const KEY_RIGHT: u16 = 106;
/// Linux `KEY_DOWN`。
pub const KEY_DOWN: u16 = 108;
/// Linux `KEY_DELETE`。
pub const KEY_DELETE: u16 = 111;

/// Linux framebuffer 像素布局。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FbPixelLayout {
    /// 16bpp RGB565(`r=11, g=5, b=0`,小端存储)。
    Rgb565,
    /// 32bpp XRGB8888(`r=16, g=8, b=0`,字节序 `[B, G, R, 0xFF]`)。
    Xrgb8888,
    /// 32bpp ARGB8888(小端字节序 `[A, R, G, B]`,bitfield `r=8, g=16, b=24`,保留源 alpha 通道)。
    Argb8888,
}

impl FbPixelLayout {
    /// 根据 `fb_var_screeninfo` 的 `bits_per_pixel` 与 RGB 位偏移推导像素布局。
    ///
    /// # Errors
    /// 未支持的位深或通道偏移返回 [`FormaError::InvalidOperation`]。
    pub fn from_bitfields(
        bpp: u32,
        r_off: u32,
        g_off: u32,
        b_off: u32,
    ) -> Result<Self, FormaError> {
        match (bpp, r_off, g_off, b_off) {
            (16, 11, 5, 0) => Ok(Self::Rgb565),
            (32, 16, 8, 0) => Ok(Self::Xrgb8888),
            (32, 8, 16, 24) => Ok(Self::Argb8888),
            _ => Err(FormaError::InvalidOperation {
                reason: format!(
                    "不支持的 fbdev 像素格式: bpp={bpp}, r={r_off}, g={g_off}, b={b_off}"
                ),
            }),
        }
    }

    /// 每像素占用字节数。
    #[must_use]
    pub const fn bytes_per_pixel(&self) -> usize {
        match self {
            Self::Rgb565 => 2,
            Self::Xrgb8888 | Self::Argb8888 => 4,
        }
    }
}

/// Framebuffer 几何与像素布局描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FbdevGeometry {
    /// 可见宽度(像素)。
    pub width: u32,
    /// 可见高度(像素)。
    pub height: u32,
    /// 单行字节跨度(stride,允许大于 `width * bpp`)。
    pub stride_bytes: usize,
    /// 像素布局。
    pub layout: FbPixelLayout,
}

enum FbdevBacking {
    Memory(Vec<u8>),
    #[cfg(all(target_os = "linux", feature = "fbdev"))]
    Device(Box<crate::linux::ffi::FbdevDevice>),
}

impl std::fmt::Debug for FbdevBacking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Memory(buf) => f.debug_tuple("Memory").field(&buf.len()).finish(),
            #[cfg(all(target_os = "linux", feature = "fbdev"))]
            Self::Device(_) => f.write_str("Device"),
        }
    }
}

impl FbdevBacking {
    fn as_mut_slice(&mut self) -> &mut [u8] {
        match self {
            Self::Memory(buf) => buf.as_mut_slice(),
            #[cfg(all(target_os = "linux", feature = "fbdev"))]
            Self::Device(dev) => dev.as_mut_slice(),
        }
    }
}

/// 嵌入式 Linux Framebuffer 表面(支持真实 `/dev/fb*` 与无头内存后备)。
#[derive(Debug)]
pub struct FbdevSurface {
    geometry: FbdevGeometry,
    backing: FbdevBacking,
    window_id: WindowId,
    open: bool,
    events: Vec<ShellEvent>,
}

impl FbdevSurface {
    /// 打开真实 Linux framebuffer 设备(如 `"/dev/fb0"`)。
    ///
    /// # Errors
    /// 设备打开/查询/`mmap` 失败或像素格式不受支持时返回 [`FormaError::InvalidOperation`]。
    #[cfg(all(target_os = "linux", feature = "fbdev"))]
    pub fn open(path: &str) -> Result<Self, FormaError> {
        let dev = crate::linux::ffi::FbdevDevice::open(path)?;
        let var = dev.var_info();
        let fix = dev.fix_info();
        let layout = FbPixelLayout::from_bitfields(
            var.bits_per_pixel,
            var.red.offset,
            var.green.offset,
            var.blue.offset,
        )?;
        let geometry = validate_geometry(var.xres, var.yres, fix.line_length as usize, layout)?;
        let needed = geometry
            .stride_bytes
            .checked_mul(geometry.height as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "fbdev 显存大小溢出".to_owned(),
            })?;
        if (fix.smem_len as usize) < needed {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "fbdev 显存长度不足: smem_len={} < 需要 {needed}",
                    fix.smem_len
                ),
            });
        }
        Ok(Self {
            geometry,
            backing: FbdevBacking::Device(Box::new(dev)),
            window_id: WindowId(1),
            open: true,
            events: vec![ShellEvent::Opened { id: WindowId(1) }],
        })
    }

    /// 构造无头内存后备 framebuffer(用于全平台单元测试与离线验证)。
    ///
    /// # Errors
    /// 尺寸为 0、stride 小于行像素字节数或缓冲区大小溢出时返回 [`FormaError::InvalidOperation`]。
    pub fn from_memory(
        width: u32,
        height: u32,
        stride_bytes: usize,
        layout: FbPixelLayout,
    ) -> Result<Self, FormaError> {
        let geometry = validate_geometry(width, height, stride_bytes, layout)?;
        let total = geometry
            .stride_bytes
            .checked_mul(geometry.height as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "内存 fbdev 大小溢出".to_owned(),
            })?;
        Ok(Self {
            geometry,
            backing: FbdevBacking::Memory(vec![0u8; total]),
            window_id: WindowId(1),
            open: true,
            events: vec![ShellEvent::Opened { id: WindowId(1) }],
        })
    }

    /// 返回当前 framebuffer 几何信息与像素格式。
    #[must_use]
    pub fn geometry(&self) -> FbdevGeometry {
        self.geometry
    }

    /// 若为内存后备表面,返回其原始字节切片;真实 `/dev/fb*` 返回 `None`。
    #[must_use]
    pub fn memory(&self) -> Option<&[u8]> {
        match &self.backing {
            FbdevBacking::Memory(buf) => Some(buf.as_slice()),
            #[cfg(all(target_os = "linux", feature = "fbdev"))]
            FbdevBacking::Device(_) => None,
        }
    }

    /// 将整帧或指定脏矩形区域从 RGBA8 [`PixelBuffer`] 按目标格式与 stride 拷贝到 framebuffer。
    ///
    /// # Errors
    /// 帧尺寸与表面不匹配或源缓冲区字节不足时返回 [`FormaError::InvalidOperation`]。
    pub fn present_region(
        &mut self,
        frame: &PixelBuffer,
        region: Option<Rect>,
    ) -> Result<(), FormaError> {
        if frame.width != self.geometry.width || frame.height != self.geometry.height {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "fbdev 尺寸 {}x{} 与帧 {}x{} 不一致",
                    self.geometry.width, self.geometry.height, frame.width, frame.height
                ),
            });
        }
        let src_stride =
            (frame.width as usize)
                .checked_mul(4)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "fbdev 源帧 stride 溢出".to_owned(),
                })?;
        let expected = src_stride
            .checked_mul(frame.height as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "fbdev 源帧大小溢出".to_owned(),
            })?;
        if frame.rgba.len() < expected {
            return Err(FormaError::InvalidOperation {
                reason: "fbdev 源帧缓冲字节不足".to_owned(),
            });
        }
        let Some((x0, y0, x1, y1)) = crate::common::blit::clamp_damage_rect(
            region,
            self.geometry.width,
            self.geometry.height,
        ) else {
            return Ok(());
        };
        let geom = self.geometry;
        let dst = self.backing.as_mut_slice();
        blit_rows(
            dst,
            geom.stride_bytes,
            x0,
            y0,
            geom.layout,
            &frame.rgba,
            src_stride,
            x0,
            y0,
            x1 - x0,
            y1 - y0,
        )
    }

    /// 直接把一块 RGBA8 条带(`StripRenderer` 输出)写入 framebuffer,无需整帧中间缓冲。
    ///
    /// # Errors
    /// 条带越界、stride 计算溢出或 `rgba` 字节长度不足时返回 [`FormaError::InvalidOperation`]。
    pub fn present_rgba_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        rgba: &[u8],
    ) -> Result<(), FormaError> {
        let Some(src_stride) = validate_strip_rgba(
            x,
            y,
            width,
            height,
            self.geometry.width,
            self.geometry.height,
            rgba,
            "fbdev",
        )?
        else {
            return Ok(());
        };
        let geom = self.geometry;
        let dst = self.backing.as_mut_slice();
        blit_rows(
            dst,
            geom.stride_bytes,
            usize::from(x),
            usize::from(y),
            geom.layout,
            rgba,
            src_stride,
            0,
            0,
            usize::from(width),
            usize::from(height),
        )
    }

    fn size_for(&self, id: WindowId) -> Option<Size<f32>> {
        (id == self.window_id).then_some(Size {
            width: self.geometry.width as f32,
            height: self.geometry.height as f32,
        })
    }
}

impl crate::shell::OsShell for FbdevSurface {}

impl Surface for FbdevSurface {
    fn open(&mut self, _spec: &WindowSpec) -> Result<WindowId, FormaError> {
        self.open = true;
        self.events.push(ShellEvent::Opened { id: self.window_id });
        Ok(self.window_id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.events)
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if id == self.window_id {
            self.open = false;
        }
        Ok(())
    }

    fn set_title(&mut self, _id: WindowId, _title: &str) -> Result<(), FormaError> {
        Err(capability_denied(EXT, "fbdev 直驱模式无窗口标题栏"))
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        if id != self.window_id || !self.open {
            return Err(FormaError::InvalidOperation {
                reason: format!("fbdev 窗口 {id:?} 未打开"),
            });
        }
        self.events.push(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.size_for(id)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        (id == self.window_id).then_some(1.0)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.open && id == self.window_id
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::PRESENT_PIXELS
    }
}

impl PresentTarget for FbdevSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.size_for(window)
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { .. } => {
                return Err(FormaError::CapabilityDenied {
                    extension: EXT.to_owned(),
                    reason: "FbdevSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        if window != self.window_id || !self.open {
            return Err(FormaError::InvalidOperation {
                reason: format!("fbdev 窗口 {window:?} 未打开或已关闭"),
            });
        }
        if damage.is_empty() {
            self.present_region(&pixels, None)?;
            return Ok(PresentOutcome::PresentedFull);
        }
        for rect in &damage {
            self.present_region(&pixels, Some(*rect))?;
        }
        Ok(PresentOutcome::PresentedPartial {
            rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
        })
    }
}

/// 触摸屏绝对坐标到逻辑视口的线性校准参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchAxisCalibration {
    /// X 轴最小原始值。
    pub min_x: i32,
    /// X 轴最大原始值。
    pub max_x: i32,
    /// Y 轴最小原始值。
    pub min_y: i32,
    /// Y 轴最大原始值。
    pub max_y: i32,
    /// 目标视口宽(逻辑 px)。
    pub screen_w: f32,
    /// 目标视口高(逻辑 px)。
    pub screen_h: f32,
}

impl TouchAxisCalibration {
    /// 将原始 X 轴读数线性映射到 `[0, screen_w]`。
    #[must_use]
    pub fn map_x(&self, raw: i32) -> f32 {
        map_axis(raw, self.min_x, self.max_x, self.screen_w)
    }

    /// 将原始 Y 轴读数线性映射到 `[0, screen_h]`。
    #[must_use]
    pub fn map_y(&self, raw: i32) -> f32 {
        map_axis(raw, self.min_y, self.max_y, self.screen_h)
    }
}

/// 将 Linux `evdev` 按键码映射到内核 [`Key`];未知键返回 `None`(严禁回退 `Escape`)。
#[must_use]
pub fn map_evdev_key(code: u16) -> Option<Key> {
    match code {
        KEY_UP => Some(Key::ArrowUp),
        KEY_DOWN => Some(Key::ArrowDown),
        KEY_LEFT => Some(Key::ArrowLeft),
        KEY_RIGHT => Some(Key::ArrowRight),
        KEY_ENTER => Some(Key::Enter),
        KEY_ESC => Some(Key::Escape),
        KEY_TAB => Some(Key::Tab),
        KEY_BACKSPACE => Some(Key::Backspace),
        KEY_DELETE => Some(Key::Delete),
        KEY_SPACE => Some(Key::Space),
        _ => None,
    }
}

/// 纯 Rust `evdev` 事件解码器(触摸校准、旋钮滚动、方向键/功能键)。
#[derive(Clone, Debug)]
pub struct EvdevDecoder {
    calibration: TouchAxisCalibration,
    x: f32,
    y: f32,
    pos_dirty: bool,
    touching: bool,
    touch_pending: Option<bool>,
}

impl EvdevDecoder {
    /// 以给定触摸校准参数构造解码器。
    #[must_use]
    pub fn new(calibration: TouchAxisCalibration) -> Self {
        Self {
            calibration,
            x: 0.0,
            y: 0.0,
            pos_dirty: false,
            touching: false,
            touch_pending: None,
        }
    }

    /// 更新触摸轴校准参数，同时保留进行中的触摸按下/坐标脏状态。
    pub fn set_calibration(&mut self, calibration: TouchAxisCalibration) {
        self.calibration = calibration;
    }

    /// 喂入一条原始 `evdev` 三元组 `(ev_type, code, value)`,产出对应的 [`PlatformEvent`]。
    ///
    /// - `EV_ABS` (`ABS_MT_POSITION_X/Y` / `ABS_X/Y`) 与 `EV_KEY` (`BTN_TOUCH`) 暂存并在
    ///   `EV_SYN`/`SYN_REPORT` 边界合并发出 `PointerDown` / `PointerMove` / `PointerUp`;
    /// - `EV_REL` (`REL_WHEEL` / `REL_DIAL`) 直接产出 `PlatformEvent::Wheel`;
    /// - 其余 `EV_KEY` 按 [`map_evdev_key`] 翻译(未知键返回 `None`)。
    pub fn feed(&mut self, ev_type: u16, code: u16, value: i32) -> Option<PlatformEvent> {
        match ev_type {
            EV_ABS => {
                match code {
                    ABS_MT_POSITION_X | ABS_X => {
                        self.x = self.calibration.map_x(value);
                        self.pos_dirty = true;
                    }
                    ABS_MT_POSITION_Y | ABS_Y => {
                        self.y = self.calibration.map_y(value);
                        self.pos_dirty = true;
                    }
                    _ => {}
                }
                None
            }
            EV_REL => match code {
                REL_WHEEL | REL_DIAL if value != 0 => Some(PlatformEvent::Wheel {
                    dx: 0.0,
                    dy: value as f32,
                }),
                _ => None,
            },
            EV_KEY => {
                if code == BTN_TOUCH {
                    self.touch_pending = Some(value != 0);
                    return None;
                }
                let key = map_evdev_key(code)?;
                Some(PlatformEvent::Key {
                    key: Some(key),
                    text: None,
                    modifiers: Modifiers::NONE,
                    pressed: value != 0,
                })
            }
            EV_SYN if code == SYN_REPORT => {
                if let Some(down) = self.touch_pending.take()
                    && down != self.touching
                {
                    self.touching = down;
                    self.pos_dirty = false;
                    return Some(PlatformEvent::Pointer {
                        id: 0,
                        kind: if down {
                            PointerKind::Down
                        } else {
                            PointerKind::Up
                        },
                        button: 0,
                        x: self.x,
                        y: self.y,
                        scale: 1.0,
                    });
                }
                if self.pos_dirty {
                    self.pos_dirty = false;
                    return Some(PlatformEvent::Pointer {
                        id: 0,
                        kind: PointerKind::Move,
                        button: 0,
                        x: self.x,
                        y: self.y,
                        scale: 1.0,
                    });
                }
                None
            }
            _ => None,
        }
    }
}

fn validate_geometry(
    width: u32,
    height: u32,
    stride_bytes: usize,
    layout: FbPixelLayout,
) -> Result<FbdevGeometry, FormaError> {
    if width == 0 || height == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("fbdev 尺寸必须为正: {width}x{height}"),
        });
    }
    let min_stride = (width as usize)
        .checked_mul(layout.bytes_per_pixel())
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "fbdev 最小行跨度溢出".to_owned(),
        })?;
    if stride_bytes < min_stride {
        return Err(FormaError::InvalidOperation {
            reason: format!("fbdev stride {stride_bytes} 小于最小行字节数 {min_stride}"),
        });
    }
    Ok(FbdevGeometry {
        width,
        height,
        stride_bytes,
        layout,
    })
}

#[allow(clippy::too_many_arguments)]
fn validate_strip_rgba(
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    viewport_w: u32,
    viewport_h: u32,
    rgba: &[u8],
    target: &str,
) -> Result<Option<usize>, FormaError> {
    if width == 0 || height == 0 {
        return Ok(None);
    }
    let dst_x = usize::from(x);
    let dst_y = usize::from(y);
    let w = usize::from(width);
    let h = usize::from(height);
    let end_x = dst_x
        .checked_add(w)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("{target} 条带 X 坐标溢出"),
        })?;
    let end_y = dst_y
        .checked_add(h)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("{target} 条带 Y 坐标溢出"),
        })?;
    let vp_w = usize::try_from(viewport_w).map_err(|_| FormaError::InvalidOperation {
        reason: format!("{target} 视口宽度溢出"),
    })?;
    let vp_h = usize::try_from(viewport_h).map_err(|_| FormaError::InvalidOperation {
        reason: format!("{target} 视口高度溢出"),
    })?;
    if end_x > vp_w || end_y > vp_h {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "{target} 条带 ({x},{y} {width}x{height}) 超出视口 {viewport_w}x{viewport_h}"
            ),
        });
    }
    let src_stride = w
        .checked_mul(4)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("{target} 条带 stride 溢出"),
        })?;
    let expected = src_stride
        .checked_mul(h)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("{target} 条带大小溢出"),
        })?;
    if rgba.len() < expected {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "{target} 条带 RGBA 缓冲长度不足: expected>={expected}, actual={}",
                rgba.len()
            ),
        });
    }
    Ok(Some(src_stride))
}

#[allow(clippy::too_many_arguments)]
fn blit_rows(
    dst: &mut [u8],
    dst_stride: usize,
    dst_x: usize,
    dst_y: usize,
    layout: FbPixelLayout,
    src_rgba: &[u8],
    src_stride: usize,
    src_x: usize,
    src_y: usize,
    width: usize,
    height: usize,
) -> Result<(), FormaError> {
    let bpp = layout.bytes_per_pixel();
    for row in 0..height {
        let src_row_start = (src_y + row)
            .checked_mul(src_stride)
            .and_then(|base| base.checked_add(src_x.checked_mul(4)?))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "fbdev 源行偏移溢出".to_owned(),
            })?;
        let src_row_end = src_row_start
            .checked_add(
                width
                    .checked_mul(4)
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: "fbdev 源行长度溢出".to_owned(),
                    })?,
            )
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "fbdev 源行末尾溢出".to_owned(),
            })?;
        let dst_row_start = (dst_y + row)
            .checked_mul(dst_stride)
            .and_then(|base| base.checked_add(dst_x.checked_mul(bpp)?))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "fbdev 目标行偏移溢出".to_owned(),
            })?;
        let dst_row_end =
            dst_row_start
                .checked_add(width.checked_mul(bpp).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: "fbdev 目标行长度溢出".to_owned(),
                    }
                })?)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "fbdev 目标行末尾溢出".to_owned(),
                })?;
        let src_slice = src_rgba.get(src_row_start..src_row_end).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: "fbdev 源切片越界".to_owned(),
            }
        })?;
        let dst_slice = dst.get_mut(dst_row_start..dst_row_end).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: "fbdev 目标切片越界".to_owned(),
            }
        })?;
        for (px, out) in src_slice
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_slice.chunks_exact_mut(bpp))
        {
            write_pixel(layout, *px, out);
        }
    }
    Ok(())
}

fn write_pixel(layout: FbPixelLayout, src: [u8; 4], dst: &mut [u8]) {
    let [r, g, b, a] = src;
    match layout {
        FbPixelLayout::Rgb565 => {
            if let Some(out) = dst.get_mut(..2) {
                let rgb565 =
                    ((u16::from(r) >> 3) << 11) | ((u16::from(g) >> 2) << 5) | (u16::from(b) >> 3);
                out.copy_from_slice(&rgb565.to_le_bytes());
            }
        }
        FbPixelLayout::Xrgb8888 => {
            if let Some(out) = dst.get_mut(..4) {
                out.copy_from_slice(&[b, g, r, 0xFF]);
            }
        }
        FbPixelLayout::Argb8888 => {
            if let Some(out) = dst.get_mut(..4) {
                out.copy_from_slice(&[a, r, g, b]);
            }
        }
    }
}

fn map_axis(raw: i32, min: i32, max: i32, extent: f32) -> f32 {
    if max <= min || !extent.is_finite() || extent <= 0.0 {
        return 0.0;
    }
    let norm = ((raw as f64 - min as f64) / (max as f64 - min as f64)).clamp(0.0, 1.0);
    (norm * f64::from(extent)) as f32
}

/// Active display presentation path selected by [`EmbeddedDisplayBackend`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrmFlipMode {
    /// Atomic KMS page flip (`DRM_IOCTL_MODE_ATOMIC`).
    Atomic,
    /// Legacy CRTC page flip (`DRM_IOCTL_MODE_PAGE_FLIP`).
    LegacyPageFlip,
    /// Software framebuffer fallback (`/dev/fb*` or memory-backed [`FbdevSurface`]).
    FbdevFallback,
}

/// Preferred DRM/KMS display mode and object IDs discovered via `GETRESOURCES`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrmMode {
    /// Active horizontal resolution (px).
    pub width: u32,
    /// Active vertical resolution (px).
    pub height: u32,
    /// Refresh rate (Hz).
    pub refresh_hz: u32,
    /// Connected DRM connector ID.
    pub connector_id: u32,
    /// Bound DRM CRTC ID.
    pub crtc_id: u32,
    /// Primary DRM plane ID (`0` if unavailable; forces legacy page flip).
    pub plane_id: u32,
    /// Plane `FB_ID` property ID (`0` if unavailable; forces legacy page flip).
    pub fb_prop_id: u32,
}

/// Atomic page-flip commit descriptor (`SPEC-V3-04` §3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrmAtomicCommit {
    /// Target CRTC ID.
    pub crtc_id: u32,
    /// Target primary plane ID.
    pub plane_id: u32,
    /// Target connector ID.
    pub connector_id: u32,
    /// Framebuffer ID registered via `ADDFB2`.
    pub fb_id: u32,
    /// Plane `FB_ID` property ID.
    pub fb_prop_id: u32,
    /// Optional atomic commit flags (`0` uses `PAGE_FLIP_EVENT | ATOMIC_NONBLOCK`).
    pub flags: u32,
    /// Opaque user cookie echoed in `DRM_EVENT_FLIP_COMPLETE`.
    pub user_data: u64,
}

/// Error classification returned by [`DrmDriverOps`] to drive automatic fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrmDriverError {
    /// Card node missing or disconnected (`ENOENT` / `ENODEV`).
    Unavailable,
    /// Kernel driver rejected atomic modesetting (`EOPNOTSUPP` / `ENOSYS` / `EINVAL`).
    AtomicUnsupported,
    /// Transient retryable condition (`EBUSY` / `EAGAIN` / `EINTR`).
    Retry,
    /// Fatal I/O or driver error with POSIX errno.
    Io(i32),
}

/// Safe abstraction over DRM/KMS operations enabling deterministic fallback tests without hardware.
pub trait DrmDriverOps {
    /// Queries the preferred connected mode and KMS object IDs.
    fn query_preferred_mode(&mut self) -> Result<DrmMode, DrmDriverError>;
    /// Returns whether the driver advertises atomic modesetting support.
    fn supports_atomic(&self) -> bool;
    /// Allocates a double-buffered dumb framebuffer pair, returning `(fb_ids, pitch_bytes)`.
    fn create_dumb_pair(
        &mut self,
        width: u32,
        height: u32,
        bpp: u32,
    ) -> Result<([u32; 2], usize), DrmDriverError>;
    /// Submits an atomic page flip (`DRM_IOCTL_MODE_ATOMIC`).
    fn submit_atomic_flip(&mut self, commit: &DrmAtomicCommit) -> Result<(), DrmDriverError>;
    /// Activates the CRTC with the initial framebuffer (`DRM_IOCTL_MODE_SETCRTC`) before flipping.
    ///
    /// Default no-op preserves compatibility with drivers/tests whose CRTC is already active.
    fn set_crtc(
        &mut self,
        _crtc_id: u32,
        _connector_id: u32,
        _fb_id: u32,
    ) -> Result<(), DrmDriverError> {
        Ok(())
    }
    /// Submits a legacy CRTC page flip (`DRM_IOCTL_MODE_PAGE_FLIP`).
    fn submit_legacy_page_flip(
        &mut self,
        crtc_id: u32,
        fb_id: u32,
        user_data: u64,
    ) -> Result<(), DrmDriverError>;
    /// Waits up to `timeout_ms` for a VBlank flip-complete sequence number.
    fn wait_vblank(&mut self, timeout_ms: u32) -> Result<u64, DrmDriverError>;
    /// Converts and writes an RGBA8 frame into backbuffer slot `0` or `1`.
    fn write_backbuffer_rgba(
        &mut self,
        slot: usize,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), DrmDriverError>;
    /// Converts and writes an RGBA8 strip into backbuffer slot `0` or `1`.
    ///
    /// Default returns [`DrmDriverError::Io`] (`ENOSYS`) so drivers that have not opted into
    /// strip streaming fail honestly instead of silently dropping pixels.
    #[allow(clippy::too_many_arguments)]
    fn write_backbuffer_rgba_strip(
        &mut self,
        _slot: usize,
        _x: u16,
        _y: u16,
        _width: u16,
        _height: u16,
        _rgba: &[u8],
    ) -> Result<(), DrmDriverError> {
        Err(DrmDriverError::Io(38))
    }
}

/// Probed DRM/KMS runtime capability snapshot (`SPEC-V3-04-R1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrmKmsCapability {
    /// Whether a usable DRM/KMS card node with a connected mode was found.
    pub available: bool,
    /// Whether `DRM_CLIENT_CAP_ATOMIC` was accepted by the kernel driver.
    pub atomic_supported: bool,
    /// Preferred mode when `available` is `true`.
    pub preferred_mode: Option<DrmMode>,
    /// Card node path that responded (or primary probed path when unavailable).
    pub card_path: &'static str,
}

impl DrmKmsCapability {
    /// Probes `/dev/dri/card0` (then `/dev/dri/card1`) on Linux with `fbdev` enabled.
    ///
    /// Returns `available: false` honestly on non-Linux hosts or when no card responds.
    #[must_use]
    pub fn probe() -> Self {
        #[cfg(all(target_os = "linux", feature = "fbdev"))]
        {
            for path in ["/dev/dri/card0", "/dev/dri/card1"] {
                if let Ok(handle) = crate::linux::ffi::DrmCardHandle::open_primary_card_raw(path)
                    && let Ok(mode) = handle.query_preferred_mode_raw()
                {
                    return Self {
                        available: true,
                        atomic_supported: handle.supports_atomic()
                            && mode.plane_id != 0
                            && mode.fb_prop_id != 0,
                        preferred_mode: Some(mode),
                        card_path: path,
                    };
                }
            }
        }
        Self {
            available: false,
            atomic_supported: false,
            preferred_mode: None,
            card_path: "/dev/dri/card0",
        }
    }

    /// Computes capability snapshot from an injected driver implementation (for host tests).
    #[must_use]
    pub fn from_driver(card_path: &'static str, driver: &mut dyn DrmDriverOps) -> Self {
        match driver.query_preferred_mode() {
            Ok(mode) => Self {
                available: true,
                atomic_supported: driver.supports_atomic()
                    && mode.plane_id != 0
                    && mode.fb_prop_id != 0,
                preferred_mode: Some(mode),
                card_path,
            },
            Err(_) => Self {
                available: false,
                atomic_supported: false,
                preferred_mode: None,
                card_path,
            },
        }
    }
}

/// Safe double-buffered DRM/KMS presentation pipeline with atomic-to-legacy fallback.
pub struct DrmKmsPipeline {
    driver: Box<dyn DrmDriverOps>,
    mode: DrmMode,
    fb_ids: [u32; 2],
    pitch_bytes: usize,
    front_slot: usize,
    pending_flip_slot: Option<usize>,
    backbuffer_dirty: bool,
    flip_mode: DrmFlipMode,
    frame_seq: u64,
}

impl std::fmt::Debug for DrmKmsPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrmKmsPipeline")
            .field("mode", &self.mode)
            .field("fb_ids", &self.fb_ids)
            .field("pitch_bytes", &self.pitch_bytes)
            .field("front_slot", &self.front_slot)
            .field("flip_mode", &self.flip_mode)
            .field("frame_seq", &self.frame_seq)
            .finish()
    }
}

impl DrmKmsPipeline {
    /// Initializes a double-buffered pipeline from any [`DrmDriverOps`] backend.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] when mode query or dumb-buffer allocation fails.
    pub fn new(mut driver: Box<dyn DrmDriverOps>) -> Result<Self, FormaError> {
        let mode = driver
            .query_preferred_mode()
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("DRM 查询首选模式失败: {err:?}"),
            })?;
        let (fb_ids, pitch_bytes) = driver
            .create_dumb_pair(mode.width, mode.height, 32)
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("DRM 分配双缓冲 dumb buffer 失败: {err:?}"),
            })?;
        // Ensure CRTC is actively scanning out front buffer before atomic/legacy page flips.
        driver
            .set_crtc(mode.crtc_id, mode.connector_id, fb_ids[0])
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("DRM SETCRTC 激活显示管线失败: {err:?}"),
            })?;
        let flip_mode = if driver.supports_atomic() && mode.plane_id != 0 && mode.fb_prop_id != 0 {
            DrmFlipMode::Atomic
        } else {
            DrmFlipMode::LegacyPageFlip
        };
        Ok(Self {
            driver,
            mode,
            fb_ids,
            pitch_bytes,
            front_slot: 0,
            pending_flip_slot: None,
            backbuffer_dirty: false,
            flip_mode,
            frame_seq: 0,
        })
    }

    /// Active display mode.
    #[must_use]
    pub const fn mode(&self) -> DrmMode {
        self.mode
    }

    /// Active flip mode (`Atomic` or latched `LegacyPageFlip`).
    #[must_use]
    pub const fn flip_mode(&self) -> DrmFlipMode {
        self.flip_mode
    }

    /// Submits a page flip commit, latching down from `ATOMIC` to legacy `PAGE_FLIP` on `AtomicUnsupported`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the flip ioctl fails fatally.
    pub fn submit_flip(&mut self, commit: &DrmAtomicCommit) -> Result<DrmFlipMode, FormaError> {
        if self.flip_mode == DrmFlipMode::Atomic {
            match self.driver.submit_atomic_flip(commit) {
                Ok(()) => return Ok(DrmFlipMode::Atomic),
                Err(DrmDriverError::AtomicUnsupported) => {
                    self.flip_mode = DrmFlipMode::LegacyPageFlip;
                }
                Err(err) => {
                    return Err(FormaError::InvalidOperation {
                        reason: format!("DRM ATOMIC 翻页失败: {err:?}"),
                    });
                }
            }
        }
        self.driver
            .submit_legacy_page_flip(commit.crtc_id, commit.fb_id, commit.user_data)
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("DRM legacy PAGE_FLIP 失败: {err:?}"),
            })?;
        Ok(DrmFlipMode::LegacyPageFlip)
    }

    fn drain_pending_flip(&mut self) -> Result<Option<u64>, FormaError> {
        let Some(pending_slot) = self.pending_flip_slot else {
            return Ok(None);
        };
        // Do not overwrite either buffer while an earlier page flip is still awaiting VBlank.
        let vblank_seq =
            self.driver
                .wait_vblank(100)
                .map_err(|err| FormaError::InvalidOperation {
                    reason: format!("等待挂起 DRM VBlank 失败: {err:?}"),
                })?;
        self.front_slot = pending_slot;
        self.pending_flip_slot = None;
        Ok(Some(vblank_seq))
    }

    fn flip_backbuffer(&mut self, back_slot: usize) -> Result<u64, FormaError> {
        self.frame_seq = self.frame_seq.wrapping_add(1);
        let commit = DrmAtomicCommit {
            crtc_id: self.mode.crtc_id,
            plane_id: self.mode.plane_id,
            connector_id: self.mode.connector_id,
            fb_id: self.fb_ids[back_slot],
            fb_prop_id: self.mode.fb_prop_id,
            flags: 0,
            user_data: self.frame_seq,
        };
        let _ = self.submit_flip(&commit)?;
        self.pending_flip_slot = Some(back_slot);
        self.backbuffer_dirty = false;
        let vblank_seq =
            self.driver
                .wait_vblank(100)
                .map_err(|err| FormaError::InvalidOperation {
                    reason: format!("等待 DRM VBlank 失败: {err:?}"),
                })?;
        self.front_slot = back_slot;
        self.pending_flip_slot = None;
        Ok(vblank_seq)
    }

    /// Writes an RGBA8 frame into the backbuffer, flips (atomic -> legacy fallback), and waits for VBlank.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on dimension mismatch, buffer overflow, or driver error.
    pub fn present_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<u64, FormaError> {
        if width != self.mode.width || height != self.mode.height {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "DRM 帧尺寸 {width}x{height} 与模式 {}x{} 不一致",
                    self.mode.width, self.mode.height
                ),
            });
        }
        let _ = self.drain_pending_flip()?;
        let back_slot = 1 - self.front_slot;
        self.driver
            .write_backbuffer_rgba(back_slot, width, height, rgba)
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("写入 DRM 后备缓冲失败: {err:?}"),
            })?;
        self.flip_backbuffer(back_slot)
    }

    /// Writes an RGBA8 strip directly into the DRM backbuffer without a full-frame heap buffer.
    ///
    /// Call [`Self::flush_frame`] after all strips of the frame have been written to flip pages.
    ///
    /// # Double-Buffer Contract
    /// Callers using DRM strip streaming **must** overwrite the full viewport before calling
    /// [`Self::flush_frame`], because `flush_frame()` flips directly without copying or clearing
    /// stale pixels from frame `N - 2`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on out-of-bounds strip, overflow, short buffer, or driver error.
    pub fn present_rgba_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        rgba: &[u8],
    ) -> Result<(), FormaError> {
        if validate_strip_rgba(
            x,
            y,
            width,
            height,
            self.mode.width,
            self.mode.height,
            rgba,
            "DRM",
        )?
        .is_none()
        {
            return Ok(());
        }
        let _ = self.drain_pending_flip()?;
        let back_slot = 1 - self.front_slot;
        self.driver
            .write_backbuffer_rgba_strip(back_slot, x, y, width, height, rgba)
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("写入 DRM 条带后备缓冲失败: {err:?}"),
            })?;
        self.backbuffer_dirty = true;
        Ok(())
    }

    /// Submits a page flip for strips written via [`Self::present_rgba_strip`] and waits for VBlank.
    ///
    /// Drains any previously pending flip first. Returns `Ok(0)` if no strips were written.
    ///
    /// # Double-Buffer Contract
    /// Callers using DRM strip streaming **must** overwrite the full viewport before calling
    /// `flush_frame()`, because it flips directly without copying or clearing stale pixels from
    /// frame `N - 2`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if page flip submission or VBlank wait fails.
    pub fn flush_frame(&mut self) -> Result<u64, FormaError> {
        if let Some(seq) = self.drain_pending_flip()?
            && !self.backbuffer_dirty
        {
            return Ok(seq);
        }
        if !self.backbuffer_dirty {
            return Ok(0);
        }
        let back_slot = 1 - self.front_slot;
        self.flip_backbuffer(back_slot)
    }
}

#[cfg(all(target_os = "linux", feature = "fbdev"))]
struct LinuxDrmDriver {
    handle: crate::linux::ffi::DrmCardHandle,
    buffers: Option<[crate::linux::ffi::DumbBuffer; 2]>,
}

#[cfg(all(target_os = "linux", feature = "fbdev"))]
impl DrmDriverOps for LinuxDrmDriver {
    fn query_preferred_mode(&mut self) -> Result<DrmMode, DrmDriverError> {
        self.handle.query_preferred_mode_raw()
    }

    fn supports_atomic(&self) -> bool {
        self.handle.supports_atomic()
    }

    fn create_dumb_pair(
        &mut self,
        width: u32,
        height: u32,
        bpp: u32,
    ) -> Result<([u32; 2], usize), DrmDriverError> {
        let pair = self.handle.create_dumb_pair_raw(width, height, bpp)?;
        let ids = [pair[0].fb_id(), pair[1].fb_id()];
        let pitch = pair[0].pitch();
        self.buffers = Some(pair);
        Ok((ids, pitch))
    }

    fn submit_atomic_flip(&mut self, commit: &DrmAtomicCommit) -> Result<(), DrmDriverError> {
        self.handle.submit_atomic_flip_raw(commit)
    }

    fn set_crtc(
        &mut self,
        crtc_id: u32,
        connector_id: u32,
        fb_id: u32,
    ) -> Result<(), DrmDriverError> {
        self.handle.set_crtc_raw(crtc_id, connector_id, fb_id)
    }

    fn submit_legacy_page_flip(
        &mut self,
        crtc_id: u32,
        fb_id: u32,
        user_data: u64,
    ) -> Result<(), DrmDriverError> {
        self.handle
            .submit_legacy_page_flip_raw(crtc_id, fb_id, user_data)
    }

    fn wait_vblank(&mut self, timeout_ms: u32) -> Result<u64, DrmDriverError> {
        self.handle.wait_vblank_raw(timeout_ms)
    }

    fn write_backbuffer_rgba(
        &mut self,
        slot: usize,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), DrmDriverError> {
        let Some(buffers) = self.buffers.as_mut() else {
            return Err(DrmDriverError::Unavailable);
        };
        let Some(buf) = buffers.get_mut(slot) else {
            return Err(DrmDriverError::Io(22));
        };
        let pitch = buf.pitch();
        let src_stride = (width as usize)
            .checked_mul(4)
            .ok_or(DrmDriverError::Io(22))?;
        blit_rows(
            buf.as_mut_slice(),
            pitch,
            0,
            0,
            FbPixelLayout::Xrgb8888,
            rgba,
            src_stride,
            0,
            0,
            width as usize,
            height as usize,
        )
        .map_err(|_| DrmDriverError::Io(22))
    }

    fn write_backbuffer_rgba_strip(
        &mut self,
        slot: usize,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        rgba: &[u8],
    ) -> Result<(), DrmDriverError> {
        let Some(buffers) = self.buffers.as_mut() else {
            return Err(DrmDriverError::Unavailable);
        };
        let Some(buf) = buffers.get_mut(slot) else {
            return Err(DrmDriverError::Io(22));
        };
        let pitch = buf.pitch();
        let src_stride = usize::from(width)
            .checked_mul(4)
            .ok_or(DrmDriverError::Io(22))?;
        blit_rows(
            buf.as_mut_slice(),
            pitch,
            usize::from(x),
            usize::from(y),
            FbPixelLayout::Xrgb8888,
            rgba,
            src_stride,
            0,
            0,
            usize::from(width),
            usize::from(height),
        )
        .map_err(|_| DrmDriverError::Io(22))
    }
}

/// Embedded Linux display backend selecting DRM/KMS (`ATOMIC` -> legacy `PAGE_FLIP`) or `FbdevSurface`.
#[derive(Debug)]
pub enum EmbeddedDisplayBackend {
    /// Hardware DRM/KMS double-buffered pipeline.
    DrmKms(DrmKmsPipeline),
    /// Software framebuffer fallback (`/dev/fb*` or memory-backed).
    Fbdev(FbdevSurface),
}

impl EmbeddedDisplayBackend {
    /// Opens the best available Linux embedded display backend:
    /// `/dev/dri/card0` -> `/dev/dri/card1` -> `/dev/fb0`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] on non-Linux hosts or without the `fbdev` feature,
    /// or [`FormaError::InvalidOperation`] if neither DRM/KMS nor fbdev can be opened.
    pub fn open_best_effort() -> Result<Self, FormaError> {
        #[cfg(all(target_os = "linux", feature = "fbdev"))]
        {
            for card_path in ["/dev/dri/card0", "/dev/dri/card1"] {
                if let Ok(handle) =
                    crate::linux::ffi::DrmCardHandle::open_primary_card_raw(card_path)
                    && let Ok(pipeline) = DrmKmsPipeline::new(Box::new(LinuxDrmDriver {
                        handle,
                        buffers: None,
                    }))
                {
                    return Ok(Self::DrmKms(pipeline));
                }
            }
            FbdevSurface::open("/dev/fb0").map(Self::Fbdev)
        }
        #[cfg(not(all(target_os = "linux", feature = "fbdev")))]
        {
            Err(capability_denied(
                EXT,
                "EmbeddedDisplayBackend::open_best_effort requires target_os=linux and feature=fbdev",
            ))
        }
    }

    /// Opens a display backend using injected DRM and fbdev probes (deterministic fallback testing).
    ///
    /// # Errors
    /// Returns the fbdev probe error when both DRM/KMS and fbdev fallback fail.
    pub fn open_with_probes(
        open_drm: impl FnOnce(&str) -> Result<Box<dyn DrmDriverOps>, DrmDriverError>,
        open_fbdev: impl FnOnce(&str) -> Result<FbdevSurface, FormaError>,
    ) -> Result<Self, FormaError> {
        if let Ok(driver) = open_drm("/dev/dri/card0")
            && let Ok(pipeline) = DrmKmsPipeline::new(driver)
        {
            return Ok(Self::DrmKms(pipeline));
        }
        open_fbdev("/dev/fb0").map(Self::Fbdev)
    }

    /// Returns the currently active flip/presentation mode.
    #[must_use]
    pub fn active_mode(&self) -> DrmFlipMode {
        match self {
            Self::DrmKms(pipeline) => pipeline.flip_mode(),
            Self::Fbdev(_) => DrmFlipMode::FbdevFallback,
        }
    }

    /// Returns the active display surface dimensions `(width, height)` in pixels.
    #[must_use]
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::DrmKms(pipeline) => (pipeline.mode().width, pipeline.mode().height),
            Self::Fbdev(fb) => (fb.geometry().width, fb.geometry().height),
        }
    }

    /// Presents an RGBA8 frame matching the active display geometry.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on geometry mismatch or presentation failure.
    pub fn present_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<u64, FormaError> {
        match self {
            Self::DrmKms(pipeline) => pipeline.present_rgba(width, height, rgba),
            Self::Fbdev(fb) => {
                let frame = PixelBuffer {
                    width,
                    height,
                    rgba: rgba.to_vec(),
                };
                fb.present_region(&frame, None)?;
                Ok(0)
            }
        }
    }

    /// Streams an RGBA8 strip directly into the active display backbuffer without a full-frame heap buffer.
    ///
    /// For DRM/KMS, call [`Self::flush_frame`] after all strips of a frame have been written.
    ///
    /// # Double-Buffer Contract
    /// Callers using DRM strip streaming **must** overwrite the full viewport before calling
    /// [`Self::flush_frame`], because `flush_frame()` flips directly without copying or clearing
    /// stale pixels from frame `N - 2`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on out-of-bounds strip, overflow, short buffer, or driver error.
    pub fn present_rgba_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        rgba: &[u8],
    ) -> Result<(), FormaError> {
        match self {
            Self::DrmKms(pipeline) => pipeline.present_rgba_strip(x, y, width, height, rgba),
            Self::Fbdev(fb) => fb.present_rgba_strip(x, y, width, height, rgba),
        }
    }

    /// Completes a strip-streamed frame, flipping DRM/KMS page buffers and waiting for VBlank.
    ///
    /// Returns `Ok(0)` for direct `Fbdev` surfaces because strips are written straight into the surface.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if DRM/KMS flip submission or VBlank wait fails.
    pub fn flush_frame(&mut self) -> Result<u64, FormaError> {
        match self {
            Self::DrmKms(pipeline) => pipeline.flush_frame(),
            Self::Fbdev(_) => Ok(0),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn solid_frame(w: u32, h: u32, px: [u8; 4]) -> PixelBuffer {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            rgba.extend_from_slice(&px);
        }
        PixelBuffer {
            width: w,
            height: h,
            rgba,
        }
    }

    #[test]
    fn pixel_layout_from_bitfields_matches_supported_and_rejects_unknown() {
        assert_eq!(
            FbPixelLayout::from_bitfields(16, 11, 5, 0).unwrap(),
            FbPixelLayout::Rgb565
        );
        assert_eq!(FbPixelLayout::Rgb565.bytes_per_pixel(), 2);

        assert_eq!(
            FbPixelLayout::from_bitfields(32, 16, 8, 0).unwrap(),
            FbPixelLayout::Xrgb8888
        );
        assert_eq!(FbPixelLayout::Xrgb8888.bytes_per_pixel(), 4);

        assert_eq!(
            FbPixelLayout::from_bitfields(32, 8, 16, 24).unwrap(),
            FbPixelLayout::Argb8888
        );
        assert_eq!(FbPixelLayout::Argb8888.bytes_per_pixel(), 4);

        assert!(matches!(
            FbPixelLayout::from_bitfields(24, 16, 8, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            FbPixelLayout::from_bitfields(32, 0, 8, 16),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn memory_surface_full_and_partial_blit_respects_stride_and_dirty_rect() {
        // 宽度 4px XRGB8888 = 16B，故意设 stride=24B 以验证行尾 padding 不被踩踏。
        let mut fb = FbdevSurface::from_memory(4, 3, 24, FbPixelLayout::Xrgb8888).unwrap();
        let base = solid_frame(4, 3, [10, 20, 30, 128]);
        fb.present_frame(
            WindowId(1),
            PresentFrame::CpuPixels {
                pixels: std::sync::Arc::new(base),
                damage: Vec::new(),
            },
        )
        .unwrap();

        let mem = fb.memory().unwrap();
        assert_eq!(&mem[0..4], &[30, 20, 10, 0xFF]);
        assert_eq!(&mem[16..24], &[0u8; 8]);

        // 只更新 (1,1) 2x1 脏矩形为纯红。
        let red = solid_frame(4, 3, [255, 0, 0, 255]);
        let dirty = Rect {
            x: 1.0,
            y: 1.0,
            width: 2.0,
            height: 1.0,
        };
        fb.present_region(&red, Some(dirty)).unwrap();

        let mem = fb.memory().unwrap();
        // 行 0 保持原底色。
        assert_eq!(&mem[0..4], &[30, 20, 10, 0xFF]);
        // 行 1: x=0 未变，x=1,2 变红(BGRX)，x=3 未变，padding 保持 0。
        let row1 = 24;
        assert_eq!(&mem[row1..row1 + 4], &[30, 20, 10, 0xFF]);
        assert_eq!(&mem[row1 + 4..row1 + 8], &[0, 0, 255, 0xFF]);
        assert_eq!(&mem[row1 + 8..row1 + 12], &[0, 0, 255, 0xFF]);
        assert_eq!(&mem[row1 + 12..row1 + 16], &[30, 20, 10, 0xFF]);
        assert_eq!(&mem[row1 + 16..row1 + 24], &[0u8; 8]);
        // 行 2 保持原底色。
        assert_eq!(&mem[48..52], &[30, 20, 10, 0xFF]);

        // 诚实能力与无标题栏。
        assert_eq!(fb.capabilities(), PlatformCapabilities::PRESENT_PIXELS);
        assert!(matches!(
            fb.set_title(WindowId(1), "title"),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn present_rgba_strip_writes_rgb565_and_xrgb8888_directly() {
        // RGB565: stride=12B (width=4px -> 8B + 4B pad)
        let mut fb16 = FbdevSurface::from_memory(4, 2, 12, FbPixelLayout::Rgb565).unwrap();
        // 纯红 + 纯蓝条带写到 (1, 1) 2x1
        let strip_rgba = [255u8, 0, 0, 255, 0, 0, 255, 255];
        fb16.present_rgba_strip(1, 1, 2, 1, &strip_rgba).unwrap();
        let mem16 = fb16.memory().unwrap();
        assert_eq!(&mem16[0..12], &[0u8; 12]);
        let r_expected = (0x1Fu16 << 11).to_le_bytes();
        let b_expected = 0x1Fu16.to_le_bytes();
        assert_eq!(&mem16[12..14], &[0, 0]);
        assert_eq!(&mem16[14..16], &r_expected);
        assert_eq!(&mem16[16..18], &b_expected);
        assert_eq!(&mem16[18..24], &[0u8; 6]);

        // XRGB8888 条带直写 + 越界拒绝
        let mut fb32 = FbdevSurface::from_memory(4, 2, 16, FbPixelLayout::Xrgb8888).unwrap();
        fb32.present_region(&solid_frame(4, 2, [0, 0, 0, 0]), None)
            .unwrap();
        fb32.present_rgba_strip(2, 0, 2, 1, &strip_rgba).unwrap();
        let mem32 = fb32.memory().unwrap();
        assert_eq!(&mem32[8..12], &[0, 0, 255, 0xFF]);
        assert_eq!(&mem32[12..16], &[255, 0, 0, 0xFF]);
        assert!(matches!(
            fb32.present_rgba_strip(3, 0, 2, 1, &strip_rgba),
            Err(FormaError::InvalidOperation { .. })
        ));

        // ARGB8888 (bitfields r=8, g=16, b=24 -> 小端字节序 [A, R, G, B]) 条带直写
        let layout_argb = FbPixelLayout::from_bitfields(32, 8, 16, 24).unwrap();
        let mut fb_argb = FbdevSurface::from_memory(2, 1, 8, layout_argb).unwrap();
        let argb_src = [0x11u8, 0x22, 0x33, 0x44, 0xAA, 0xBB, 0xCC, 0x80];
        fb_argb.present_rgba_strip(0, 0, 2, 1, &argb_src).unwrap();
        let mem_argb = fb_argb.memory().unwrap();
        assert_eq!(&mem_argb[0..4], &[0x44, 0x11, 0x22, 0x33]);
        assert_eq!(&mem_argb[4..8], &[0x80, 0xAA, 0xBB, 0xCC]);
    }

    #[test]
    fn evdev_decoder_handles_mt_touch_single_touch_dial_and_keys() {
        let mut dec = EvdevDecoder::new(TouchAxisCalibration {
            min_x: 0,
            max_x: 1000,
            min_y: 0,
            max_y: 500,
            screen_w: 800.0,
            screen_h: 480.0,
        });

        // 多点触摸按下 -> 移动 -> 抬起
        assert_eq!(dec.feed(EV_ABS, ABS_MT_POSITION_X, 500), None);
        assert_eq!(dec.feed(EV_ABS, ABS_MT_POSITION_Y, 250), None);
        assert_eq!(dec.feed(EV_KEY, BTN_TOUCH, 1), None);
        assert_eq!(
            dec.feed(EV_SYN, SYN_REPORT, 0),
            Some(PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Down,
                button: 0,
                x: 400.0,
                y: 240.0,
                scale: 1.0,
            })
        );

        // 单点触摸轴更新移动
        assert_eq!(dec.feed(EV_ABS, ABS_X, 1000), None);
        assert_eq!(dec.feed(EV_ABS, ABS_Y, 0), None);
        assert_eq!(
            dec.feed(EV_SYN, SYN_REPORT, 0),
            Some(PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Move,
                button: 0,
                x: 800.0,
                y: 0.0,
                scale: 1.0,
            })
        );

        assert_eq!(dec.feed(EV_KEY, BTN_TOUCH, 0), None);
        assert_eq!(
            dec.feed(EV_SYN, SYN_REPORT, 0),
            Some(PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Up,
                button: 0,
                x: 800.0,
                y: 0.0,
                scale: 1.0,
            })
        );

        // 旋钮与滚轮
        assert_eq!(
            dec.feed(EV_REL, REL_DIAL, 3),
            Some(PlatformEvent::Wheel { dx: 0.0, dy: 3.0 })
        );
        assert_eq!(
            dec.feed(EV_REL, REL_WHEEL, -1),
            Some(PlatformEvent::Wheel { dx: 0.0, dy: -1.0 })
        );

        // 方向键与功能键 + 未知键返回 None
        assert_eq!(
            dec.feed(EV_KEY, KEY_UP, 1),
            Some(PlatformEvent::Key {
                key: Some(Key::ArrowUp),
                text: None,
                modifiers: Modifiers::NONE,
                pressed: true,
            })
        );
        assert_eq!(
            dec.feed(EV_KEY, KEY_ENTER, 0),
            Some(PlatformEvent::Key {
                key: Some(Key::Enter),
                text: None,
                modifiers: Modifiers::NONE,
                pressed: false,
            })
        );
        assert_eq!(map_evdev_key(KEY_DOWN), Some(Key::ArrowDown));
        assert_eq!(map_evdev_key(KEY_LEFT), Some(Key::ArrowLeft));
        assert_eq!(map_evdev_key(KEY_RIGHT), Some(Key::ArrowRight));
        assert_eq!(map_evdev_key(KEY_ESC), Some(Key::Escape));
        assert_eq!(map_evdev_key(KEY_TAB), Some(Key::Tab));
        assert_eq!(map_evdev_key(KEY_BACKSPACE), Some(Key::Backspace));
        assert_eq!(map_evdev_key(KEY_DELETE), Some(Key::Delete));
        assert_eq!(map_evdev_key(KEY_SPACE), Some(Key::Space));
        assert_eq!(dec.feed(EV_KEY, 999, 1), None);
    }

    #[test]
    fn drm_kms_degrades_atomic_to_page_flip_and_missing_card_to_fbdev() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct StubDrm {
            atomic_calls: Arc<AtomicUsize>,
            legacy_calls: Arc<AtomicUsize>,
            set_crtc_calls: Arc<AtomicUsize>,
            vblank_seq: u64,
        }
        impl DrmDriverOps for StubDrm {
            fn query_preferred_mode(&mut self) -> Result<DrmMode, DrmDriverError> {
                Ok(DrmMode {
                    width: 4,
                    height: 2,
                    refresh_hz: 60,
                    connector_id: 10,
                    crtc_id: 20,
                    plane_id: 30,
                    fb_prop_id: 40,
                })
            }
            fn supports_atomic(&self) -> bool {
                true
            }
            fn create_dumb_pair(
                &mut self,
                _width: u32,
                _height: u32,
                _bpp: u32,
            ) -> Result<([u32; 2], usize), DrmDriverError> {
                Ok(([101, 102], 16))
            }
            fn submit_atomic_flip(
                &mut self,
                _commit: &DrmAtomicCommit,
            ) -> Result<(), DrmDriverError> {
                self.atomic_calls.fetch_add(1, Ordering::Relaxed);
                Err(DrmDriverError::AtomicUnsupported)
            }
            fn set_crtc(
                &mut self,
                crtc_id: u32,
                connector_id: u32,
                fb_id: u32,
            ) -> Result<(), DrmDriverError> {
                assert_eq!(crtc_id, 20);
                assert_eq!(connector_id, 10);
                assert_eq!(fb_id, 101);
                self.set_crtc_calls.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            fn submit_legacy_page_flip(
                &mut self,
                crtc_id: u32,
                fb_id: u32,
                _user_data: u64,
            ) -> Result<(), DrmDriverError> {
                assert_eq!(crtc_id, 20);
                assert!(fb_id == 101 || fb_id == 102);
                self.legacy_calls.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            fn wait_vblank(&mut self, _timeout_ms: u32) -> Result<u64, DrmDriverError> {
                self.vblank_seq += 1;
                Ok(self.vblank_seq)
            }
            fn write_backbuffer_rgba(
                &mut self,
                _slot: usize,
                _width: u32,
                _height: u32,
                _rgba: &[u8],
            ) -> Result<(), DrmDriverError> {
                Ok(())
            }
        }

        // Case 1: ATOMIC rejected -> degrades cleanly to legacy PAGE_FLIP and stays latched.
        let atomic_calls = Arc::new(AtomicUsize::new(0));
        let legacy_calls = Arc::new(AtomicUsize::new(0));
        let set_crtc_calls = Arc::new(AtomicUsize::new(0));
        let mut backend = EmbeddedDisplayBackend::open_with_probes(
            |_| {
                Ok(Box::new(StubDrm {
                    atomic_calls: Arc::clone(&atomic_calls),
                    legacy_calls: Arc::clone(&legacy_calls),
                    set_crtc_calls: Arc::clone(&set_crtc_calls),
                    vblank_seq: 0,
                }))
            },
            |_| {
                Err(FormaError::InvalidOperation {
                    reason: "unused".into(),
                })
            },
        )
        .unwrap();
        assert_eq!(backend.active_mode(), DrmFlipMode::Atomic);
        let rgba = vec![255u8; 4 * 2 * 4];
        let seq1 = backend.present_rgba(4, 2, &rgba).unwrap();
        assert_eq!(seq1, 1);
        assert_eq!(backend.active_mode(), DrmFlipMode::LegacyPageFlip);
        let seq2 = backend.present_rgba(4, 2, &rgba).unwrap();
        assert_eq!(seq2, 2);
        assert_eq!(backend.active_mode(), DrmFlipMode::LegacyPageFlip);
        assert_eq!(atomic_calls.load(Ordering::Relaxed), 1);
        assert_eq!(legacy_calls.load(Ordering::Relaxed), 2);
        assert_eq!(set_crtc_calls.load(Ordering::Relaxed), 1);

        // Case 2: Missing /dev/dri/card0 -> degrades cleanly to FbdevSurface.
        let mut fb_backend = EmbeddedDisplayBackend::open_with_probes(
            |_| Err(DrmDriverError::Unavailable),
            |_| FbdevSurface::from_memory(4, 2, 16, FbPixelLayout::Xrgb8888),
        )
        .unwrap();
        assert_eq!(fb_backend.active_mode(), DrmFlipMode::FbdevFallback);
        let _ = fb_backend.present_rgba(4, 2, &rgba).unwrap();

        // Case 3: Both DRM and fbdev unavailable -> honest error, no panic.
        assert!(matches!(
            EmbeddedDisplayBackend::open_with_probes(
                |_| Err(DrmDriverError::Unavailable),
                |_| Err(FormaError::InvalidOperation {
                    reason: "no fb0".into(),
                }),
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn drm_kms_preserves_pending_flip_slot_across_vblank_timeout() {
        use std::sync::Arc;
        use std::sync::Mutex;

        struct FlakyVblankDrm {
            wait_outcomes: Vec<Result<u64, DrmDriverError>>,
            writes: Arc<Mutex<Vec<usize>>>,
            flips: Arc<Mutex<Vec<u32>>>,
        }
        impl DrmDriverOps for FlakyVblankDrm {
            fn query_preferred_mode(&mut self) -> Result<DrmMode, DrmDriverError> {
                Ok(DrmMode {
                    width: 2,
                    height: 1,
                    refresh_hz: 60,
                    connector_id: 1,
                    crtc_id: 2,
                    plane_id: 0,
                    fb_prop_id: 0,
                })
            }
            fn supports_atomic(&self) -> bool {
                false
            }
            fn create_dumb_pair(
                &mut self,
                _w: u32,
                _h: u32,
                _bpp: u32,
            ) -> Result<([u32; 2], usize), DrmDriverError> {
                Ok(([10, 20], 8))
            }
            fn set_crtc(&mut self, _crtc: u32, _conn: u32, _fb: u32) -> Result<(), DrmDriverError> {
                Ok(())
            }
            fn submit_atomic_flip(
                &mut self,
                _commit: &DrmAtomicCommit,
            ) -> Result<(), DrmDriverError> {
                Err(DrmDriverError::AtomicUnsupported)
            }
            fn submit_legacy_page_flip(
                &mut self,
                _crtc: u32,
                fb_id: u32,
                _user_data: u64,
            ) -> Result<(), DrmDriverError> {
                self.flips.lock().unwrap().push(fb_id);
                Ok(())
            }
            fn wait_vblank(&mut self, _timeout_ms: u32) -> Result<u64, DrmDriverError> {
                self.wait_outcomes.remove(0)
            }
            fn write_backbuffer_rgba(
                &mut self,
                slot: usize,
                _w: u32,
                _h: u32,
                _rgba: &[u8],
            ) -> Result<(), DrmDriverError> {
                self.writes.lock().unwrap().push(slot);
                Ok(())
            }
        }

        let writes = Arc::new(Mutex::new(Vec::new()));
        let flips = Arc::new(Mutex::new(Vec::new()));
        let mut pipe = DrmKmsPipeline::new(Box::new(FlakyVblankDrm {
            wait_outcomes: vec![
                Err(DrmDriverError::Retry), // frame 1 flip queued to slot 1, wait times out
                Err(DrmDriverError::Retry), // frame 2 blocked draining pending flip
                Ok(1),                      // frame 3 drains slot 1 -> front=1, writes slot 0
                Ok(2),                      // frame 3 flip to slot 0 completes
            ],
            writes: Arc::clone(&writes),
            flips: Arc::clone(&flips),
        }))
        .unwrap();
        let rgba = vec![0u8; 2 * 4];
        assert!(pipe.present_rgba(2, 1, &rgba).is_err());
        assert_eq!(*writes.lock().unwrap(), vec![1]);
        assert_eq!(*flips.lock().unwrap(), vec![20]);
        // Retry while VBlank still pending must not overwrite slot 1.
        assert!(pipe.present_rgba(2, 1, &rgba).is_err());
        assert_eq!(*writes.lock().unwrap(), vec![1]);
        // Once VBlank resolves, slot 1 becomes front and next write targets slot 0.
        assert_eq!(pipe.present_rgba(2, 1, &rgba).unwrap(), 2);
        assert_eq!(*writes.lock().unwrap(), vec![1, 0]);
        assert_eq!(*flips.lock().unwrap(), vec![20, 10]);
    }

    #[test]
    fn embedded_display_backend_reports_dimensions_for_drm_and_fbdev() {
        struct ModeOnlyDrm {
            width: u32,
            height: u32,
        }
        impl DrmDriverOps for ModeOnlyDrm {
            fn query_preferred_mode(&mut self) -> Result<DrmMode, DrmDriverError> {
                Ok(DrmMode {
                    width: self.width,
                    height: self.height,
                    refresh_hz: 60,
                    connector_id: 1,
                    crtc_id: 2,
                    plane_id: 3,
                    fb_prop_id: 4,
                })
            }
            fn supports_atomic(&self) -> bool {
                true
            }
            fn create_dumb_pair(
                &mut self,
                width: u32,
                _height: u32,
                _bpp: u32,
            ) -> Result<([u32; 2], usize), DrmDriverError> {
                Ok(([11, 12], (width * 4) as usize))
            }
            fn submit_atomic_flip(
                &mut self,
                _commit: &DrmAtomicCommit,
            ) -> Result<(), DrmDriverError> {
                Ok(())
            }
            fn set_crtc(
                &mut self,
                _crtc_id: u32,
                _connector_id: u32,
                _fb_id: u32,
            ) -> Result<(), DrmDriverError> {
                Ok(())
            }
            fn submit_legacy_page_flip(
                &mut self,
                _crtc_id: u32,
                _fb_id: u32,
                _user_data: u64,
            ) -> Result<(), DrmDriverError> {
                Ok(())
            }
            fn wait_vblank(&mut self, _timeout_ms: u32) -> Result<u64, DrmDriverError> {
                Ok(1)
            }
            fn write_backbuffer_rgba(
                &mut self,
                _slot: usize,
                _width: u32,
                _height: u32,
                _rgba: &[u8],
            ) -> Result<(), DrmDriverError> {
                Ok(())
            }
        }

        let drm_backend = EmbeddedDisplayBackend::open_with_probes(
            |_| {
                Ok(Box::new(ModeOnlyDrm {
                    width: 1024,
                    height: 768,
                }))
            },
            |_| {
                Err(FormaError::InvalidOperation {
                    reason: "unused".into(),
                })
            },
        )
        .unwrap();
        assert_eq!(drm_backend.dimensions(), (1024, 768));

        let fb_backend = EmbeddedDisplayBackend::open_with_probes(
            |_| Err(DrmDriverError::Unavailable),
            |_| FbdevSurface::from_memory(320, 240, 320 * 4, FbPixelLayout::Xrgb8888),
        )
        .unwrap();
        assert_eq!(fb_backend.dimensions(), (320, 240));
    }

    #[test]
    fn present_rgba_strip_rejects_bounds_overflow_and_short_buffer_and_places_partial_strip() {
        // 4x3 XRGB8888 with padded stride = 24B (16B active + 8B pad).
        let mut fb = FbdevSurface::from_memory(4, 3, 24, FbPixelLayout::Xrgb8888).unwrap();
        // Zero-area strip is a harmless no-op.
        fb.present_rgba_strip(0, 0, 0, 2, &[]).unwrap();
        fb.present_rgba_strip(0, 0, 2, 0, &[]).unwrap();

        // Out-of-bounds, u16 coordinate overflow, and truncated RGBA buffer must all fail.
        let strip_2x2 = [
            10, 20, 30, 255, 40, 50, 60, 255, // row 0
            70, 80, 90, 255, 100, 110, 120, 255, // row 1
        ];
        assert!(matches!(
            fb.present_rgba_strip(3, 0, 2, 1, &strip_2x2[..8]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            fb.present_rgba_strip(0, 2, 1, 2, &strip_2x2[..8]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            fb.present_rgba_strip(u16::MAX, 0, 2, 1, &strip_2x2[..8]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            fb.present_rgba_strip(0, u16::MAX, 1, 2, &strip_2x2[..8]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            fb.present_rgba_strip(0, 0, 2, 2, &strip_2x2[..15]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            fb.present_rgba_strip(0, 0, 2, 2, &strip_2x2[..12]),
            Err(FormaError::InvalidOperation { .. })
        ));

        // Partial 2x2 strip placed at (1, 1) must leave neighbors and stride padding zeroed.
        fb.present_rgba_strip(1, 1, 2, 2, &strip_2x2).unwrap();
        let mem = fb.memory().unwrap();
        assert_eq!(&mem[0..24], &[0u8; 24]);
        // Row 1: x=0 zero, x=1 (30,20,10,FF), x=2 (60,50,40,FF), x=3 zero, pad zero.
        assert_eq!(&mem[24..28], &[0, 0, 0, 0]);
        assert_eq!(&mem[28..32], &[30, 20, 10, 0xFF]);
        assert_eq!(&mem[32..36], &[60, 50, 40, 0xFF]);
        assert_eq!(&mem[36..48], &[0u8; 12]);
        // Row 2: x=0 zero, x=1 (90,80,70,FF), x=2 (120,110,100,FF), x=3 zero, pad zero.
        assert_eq!(&mem[48..52], &[0, 0, 0, 0]);
        assert_eq!(&mem[52..56], &[90, 80, 70, 0xFF]);
        assert_eq!(&mem[56..60], &[120, 110, 100, 0xFF]);
        assert_eq!(&mem[60..72], &[0u8; 12]);
    }

    #[test]
    fn drm_backend_streams_multiple_strips_into_single_backbuffer_before_flush() {
        use std::sync::{Arc, Mutex};

        type StripWriteLog = Arc<Mutex<Vec<(usize, u16, u16, u16, u16)>>>;

        struct StripStubDrm {
            writes: StripWriteLog,
            flips: Arc<Mutex<Vec<u32>>>,
            vblank_seq: u64,
            enable_strip: bool,
        }
        impl DrmDriverOps for StripStubDrm {
            fn query_preferred_mode(&mut self) -> Result<DrmMode, DrmDriverError> {
                Ok(DrmMode {
                    width: 4,
                    height: 4,
                    refresh_hz: 60,
                    connector_id: 1,
                    crtc_id: 2,
                    plane_id: 0,
                    fb_prop_id: 0,
                })
            }
            fn supports_atomic(&self) -> bool {
                false
            }
            fn create_dumb_pair(
                &mut self,
                width: u32,
                _height: u32,
                _bpp: u32,
            ) -> Result<([u32; 2], usize), DrmDriverError> {
                Ok(([10, 20], (width * 4) as usize))
            }
            fn submit_atomic_flip(
                &mut self,
                _commit: &DrmAtomicCommit,
            ) -> Result<(), DrmDriverError> {
                Err(DrmDriverError::AtomicUnsupported)
            }
            fn submit_legacy_page_flip(
                &mut self,
                _crtc_id: u32,
                fb_id: u32,
                _user_data: u64,
            ) -> Result<(), DrmDriverError> {
                self.flips.lock().unwrap().push(fb_id);
                Ok(())
            }
            fn wait_vblank(&mut self, _timeout_ms: u32) -> Result<u64, DrmDriverError> {
                self.vblank_seq += 1;
                Ok(self.vblank_seq)
            }
            fn write_backbuffer_rgba(
                &mut self,
                _slot: usize,
                _w: u32,
                _h: u32,
                _rgba: &[u8],
            ) -> Result<(), DrmDriverError> {
                Ok(())
            }
            fn write_backbuffer_rgba_strip(
                &mut self,
                slot: usize,
                x: u16,
                y: u16,
                width: u16,
                height: u16,
                _rgba: &[u8],
            ) -> Result<(), DrmDriverError> {
                if !self.enable_strip {
                    return Err(DrmDriverError::Io(38));
                }
                self.writes
                    .lock()
                    .unwrap()
                    .push((slot, x, y, width, height));
                Ok(())
            }
        }

        let writes = Arc::new(Mutex::new(Vec::new()));
        let flips = Arc::new(Mutex::new(Vec::new()));
        let mut backend = EmbeddedDisplayBackend::open_with_probes(
            |_| {
                Ok(Box::new(StripStubDrm {
                    writes: Arc::clone(&writes),
                    flips: Arc::clone(&flips),
                    vblank_seq: 0,
                    enable_strip: true,
                }))
            },
            |_| {
                Err(FormaError::InvalidOperation {
                    reason: "unused".into(),
                })
            },
        )
        .unwrap();

        // Flush with no written strips is a no-op.
        assert_eq!(backend.flush_frame().unwrap(), 0);
        assert!(flips.lock().unwrap().is_empty());

        let strip = vec![255u8; 4 * 2 * 4];
        // Invalid strip rejected before touching driver.
        assert!(matches!(
            backend.present_rgba_strip(0, 3, 4, 2, &strip),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            backend.present_rgba_strip(0, 0, 4, 2, &strip[..strip.len() - 1]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(writes.lock().unwrap().is_empty());

        // Two strips of frame 1 target slot 1 with zero flips until flush_frame().
        backend.present_rgba_strip(0, 0, 4, 2, &strip).unwrap();
        backend.present_rgba_strip(0, 2, 4, 2, &strip).unwrap();
        assert!(flips.lock().unwrap().is_empty());
        assert_eq!(backend.flush_frame().unwrap(), 1);
        assert_eq!(*flips.lock().unwrap(), vec![20]);

        // Frame 2 writes to slot 0 after slot 1 becomes front.
        backend.present_rgba_strip(0, 0, 4, 2, &strip).unwrap();
        assert_eq!(backend.flush_frame().unwrap(), 2);
        assert_eq!(*flips.lock().unwrap(), vec![20, 10]);
        assert_eq!(
            *writes.lock().unwrap(),
            vec![(1, 0, 0, 4, 2), (1, 0, 2, 4, 2), (0, 0, 0, 4, 2)]
        );

        // Driver without strip support fails honestly instead of dropping pixels.
        let mut unsupported = EmbeddedDisplayBackend::open_with_probes(
            |_| {
                Ok(Box::new(StripStubDrm {
                    writes: Arc::new(Mutex::new(Vec::new())),
                    flips: Arc::new(Mutex::new(Vec::new())),
                    vblank_seq: 0,
                    enable_strip: false,
                }))
            },
            |_| {
                Err(FormaError::InvalidOperation {
                    reason: "unused".into(),
                })
            },
        )
        .unwrap();
        assert!(matches!(
            unsupported.present_rgba_strip(0, 0, 4, 2, &strip),
            Err(FormaError::InvalidOperation { .. })
        ));
    }
}
