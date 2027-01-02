//! `FUIC` v2 / `FUEV` v2 命令与事件线协议编解码器及执行器(`SPEC-V2-02` §4.3)。
//!
//! 所有解码路径严格校验 10 字节头(`magic[4] + version: u8 + flags: u8 + count: u32 LE`)、
//! 枚举字节范围、`AxStates` 保留位、`WhenState` 嵌套深度、有限非负尺寸与尾随字节,
//! 并在 [`UiCommandExecutor::apply_batch`] 中于任何引擎变更前完成整批预检与 P3 守卫校验。

use core::cell::RefCell;
use std::rc::Rc;

use forma_design::{BoxShadowSpec, SpringSpec};
use forma_kernel::{
    Affine2D, AxStates, ColorScheme, CommandId, ContrastMode, Density, EventPhase, EventType,
    FormaError, GlyphRunData, ImageBuffer, ImageFit, InsertPos, Key, KeyChord, KeyModifiers,
    ListenerId, MAX_OCCLUDING_RECTS, NativeViewId, NativeViewSlot, NodeId, NodeTable, Paint, Path,
    PathCommand, PositionedGlyph, Rect, Role, RoundedClip, SceneItem, Stroke,
    validate_native_view_slot,
};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, FlexWrap, FromFr, FromLength, FromPercent,
    GridAutoFlow, GridTemplateComponent, JustifyContent, LengthPercentage, LengthPercentageAuto,
    Overflow, Point, Rect as LayoutRect, Size, Style, TaffyAuto, TaffyMaxContent, TaffyMinContent,
};

use crate::engine::{FrameEngine, OverlayEntry, OverlayKind};
use crate::input::{Edge, Gesture, GestureAxis, GestureBinding, GestureOutcome, GesturePhase};
use crate::ir_schema::{
    CommandNodeId, FUEV_FLAGS_DEFAULT, FUEV_MAGIC, FUEV_VERSION, FUIC_FLAGS_DEFAULT,
    FUIC_HEADER_LEN, FUIC_MAGIC, FUIC_VERSION, GridAutoFlowMode, GridSpec, GridTrack, LayoutAlign,
    LayoutDirection, LayoutJustify, MAX_GRID_TRACKS, MAX_WHEN_STATE_DEPTH, NodeKind,
    TEXT_ROLE_DISCRIMINANTS, decode_action_intent, decode_ax_states, decode_color_role,
    decode_grid_auto_flow, decode_key, decode_layout_align, decode_layout_direction,
    decode_layout_justify, decode_node_kind, decode_overlay_kind, decode_risk_tier, decode_role,
    decode_surface_role, encode_action_intent, encode_ax_states, encode_color_role,
    encode_grid_auto_flow, encode_key, encode_layout_align, encode_layout_direction,
    encode_layout_justify, encode_node_kind, encode_overlay_kind, encode_risk_tier, encode_role,
    encode_surface_role,
};
use crate::modifier::{
    BorderSpec, CallbackEvent, CallbackId, ClipShape, ColorSpec, CursorKind, CustomPaintSpec,
    EnvOverride, FoldedNode, GestureKind, Insets, LiveRegion, ModifierOp, ModifierTransition,
    PaintLayerKind, RadiusSpec, ScrollAxis, SizeSpec, VisualStateSelector, fold_modifier_ops,
    require_non_neg_finite, require_pos_finite,
};
use crate::paint::{CustomPaint, CustomPaintFn};

// ── 线协议命令/事件标签(对齐 `ir_schema.rs`) ────────────────────────────────
const CMD_CREATE_NODE: u8 = 0x01;
const CMD_SET_MODIFIERS: u8 = 0x02;
const CMD_SET_TEXT: u8 = 0x03;
const CMD_INSERT_CHILD: u8 = 0x04;
const CMD_REMOVE_SUBTREE: u8 = 0x05;
const CMD_OVERLAY_OP: u8 = 0x06;
const CMD_DRAG_OP: u8 = 0x07;
const CMD_SET_ENV: u8 = 0x08;
const CMD_BIND_COMMAND: u8 = 0x09;
const CMD_COMMIT: u8 = 0x0A;

const EVT_COMMAND: u8 = 0x01;
const EVT_CALLBACK: u8 = 0x02;
const EVT_DRAG: u8 = 0x03;
const EVT_OVERLAY_CLOSED: u8 = 0x04;
const EVT_KEY_SHORTCUT: u8 = 0x05;

// ── `ModifierOp` 线标签(对齐 `ir_schema::MODIFIER_OP_TAGS`) ──────────────────
const OP_WIDTH: u8 = 0x01;
const OP_HEIGHT: u8 = 0x02;
const OP_MIN_SIZE: u8 = 0x03;
const OP_MAX_SIZE: u8 = 0x04;
const OP_ASPECT_RATIO: u8 = 0x05;
const OP_PADDING: u8 = 0x06;
const OP_MARGIN: u8 = 0x07;
const OP_GAP: u8 = 0x08;
const OP_DIRECTION: u8 = 0x09;
const OP_FLEX: u8 = 0x0A;
const OP_ALIGN: u8 = 0x0B;
const OP_SCROLL: u8 = 0x0C;
const OP_Z_INDEX: u8 = 0x0D;
const OP_CONTENT_CLAMP: u8 = 0x0E;
const OP_GRID: u8 = 0x0F;
const OP_BACKGROUND: u8 = 0x10;
const OP_FOREGROUND: u8 = 0x11;
const OP_SURFACE: u8 = 0x12;
const OP_BORDER: u8 = 0x13;
const OP_CORNER_RADIUS: u8 = 0x14;
const OP_SHADOW: u8 = 0x15;
const OP_OPACITY: u8 = 0x16;
const OP_CLIP: u8 = 0x17;
const OP_WHEN_STATE: u8 = 0x20;
const OP_COMMAND: u8 = 0x30;
const OP_BIND_CALLBACK: u8 = 0x31;
const OP_DRAG: u8 = 0x32;
const OP_GESTURE: u8 = 0x33;
const OP_SHORTCUT: u8 = 0x34;
const OP_ACTION_INTENT: u8 = 0x35;
const OP_AGENT_ACTION: u8 = 0x36;
const OP_CURSOR: u8 = 0x37;
const OP_HIT_SLOP: u8 = 0x38;
const OP_TRANSITION: u8 = 0x40;
const OP_AX_ROLE: u8 = 0x50;
const OP_AX_NAME: u8 = 0x51;
const OP_AX_STATES: u8 = 0x52;
const OP_AX_LIVE: u8 = 0x53;
const OP_FOCUS_ORDER: u8 = 0x54;
const OP_FOCUSABLE: u8 = 0x55;
const OP_FOCUS_TRAP: u8 = 0x56;
const OP_ENV_OVERRIDE: u8 = 0x60;
const OP_CUSTOM_PAINT: u8 = 0x70;

const DRAG_NS_STEP: u64 = 16_000_000;
const MIN_CMD_BYTES: usize = 5;
const MIN_EVT_BYTES: usize = 5;
const MIN_MODIFIER_OP_BYTES: usize = 2;
const MAX_INITIAL_DECODE_CAP: usize = 64;

fn capped_vec<T>(count: usize) -> Vec<T> {
    Vec::with_capacity(count.min(MAX_INITIAL_DECODE_CAP))
}

/// 修饰流应用模式(`FUIC` v2 `SetModifiers`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ModifierMode {
    /// 替换节点既有由 `SetModifiers` 托管的属性。
    Replace = 0,
    /// 在节点既有属性之上追加合并。
    Append = 1,
}

/// 顶层浮层操作指令(`SPEC-V2-02` §4.3)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum OverlayCommand {
    /// 打开或置顶浮层门户(`Modal` 自动压入焦点陷阱)。
    Open {
        /// 浮层类别。
        kind: OverlayKind,
        /// 可选锚点节点。
        anchor: Option<CommandNodeId>,
        /// 点击外部是否关闭浮层。
        dismiss_on_outside: bool,
        /// 是否绘制模态遮罩层。
        modal_scrim: bool,
    },
    /// 关闭指定浮层并回传 `UiEvent::OverlayClosed`。
    Close,
}

/// 拖拽会话控制指令(`SPEC-V2-02` §4.3)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum DragCommand {
    /// 开始拖拽并记录起始坐标。
    Begin {
        /// 起始指针 X 坐标(dp)。
        pointer_x: f32,
        /// 起始指针 Y 坐标(dp)。
        pointer_y: f32,
    },
    /// 更新拖拽累计偏移 `(dx, dy)`。
    Update {
        /// 相对起始点的 X 累计偏移(dp)。
        dx: f32,
        /// 相对起始点的 Y 累计偏移(dp)。
        dy: f32,
    },
    /// 正常结束拖拽会话。
    End,
    /// 取消拖拽会话。
    Cancel,
}

/// `FUIC` v2 单条前端命令(`SPEC-V2-02` §4.3)。
#[derive(Clone, Debug, PartialEq)]
pub enum UiCommand {
    /// 创建节点。
    CreateNode {
        /// 客户端节点 ID。
        id: CommandNodeId,
        /// 节点种类。
        kind: NodeKind,
        /// 可选稳定协调键。
        key: Option<String>,
    },
    /// 设置或追加节点修饰流。
    SetModifiers {
        /// 目标节点 ID。
        id: CommandNodeId,
        /// 替换或追加模式。
        mode: ModifierMode,
        /// 有序修饰操作序列。
        ops: Vec<ModifierOp>,
    },
    /// 设置文本叶子载荷(`role_discriminant` 对齐 `TEXT_ROLE_DISCRIMINANTS`)。
    SetText {
        /// 目标节点 ID。
        id: CommandNodeId,
        /// 文本内容。
        text: String,
        /// 文本角色 `u16` 鉴别值(`0..=6`)。
        role_discriminant: u16,
        /// 是否多行输入。
        multiline: bool,
    },
    /// 插入子节点。
    InsertChild {
        /// 父节点 ID。
        parent: CommandNodeId,
        /// 子节点 ID。
        child: CommandNodeId,
        /// 可选插入索引(`None` 表示追加到末尾)。
        index: Option<u32>,
    },
    /// 原子卸载整棵子树。
    RemoveSubtree {
        /// 子树根节点 ID。
        id: CommandNodeId,
    },
    /// 操作浮层门户栈。
    OverlayOp {
        /// 浮层节点 ID。
        id: CommandNodeId,
        /// 浮层操作。
        op: OverlayCommand,
    },
    /// 驱动节点拖拽会话。
    DragOp {
        /// 拖拽节点 ID。
        id: CommandNodeId,
        /// 拖拽操作。
        op: DragCommand,
    },
    /// 覆盖节点子树环境。
    SetEnv {
        /// 目标节点 ID。
        id: CommandNodeId,
        /// 环境覆盖列表。
        overrides: Vec<EnvOverride>,
    },
    /// 绑定类型化命令处理器与触发事件。
    BindCommand {
        /// 目标节点 ID。
        id: CommandNodeId,
        /// 类型化命令 ID。
        command: CommandId,
        /// 触发事件类别。
        event: CallbackEvent,
    },
    /// 提交帧批次并指定根节点。
    Commit {
        /// 根节点 ID。
        root: CommandNodeId,
    },
}

/// `FUEV` v2 宿主回传事件帧(`SPEC-V2-02` §4.3)。
#[derive(Clone, Debug, PartialEq)]
pub enum UiEvent {
    /// 命令被触发。
    Command(CommandId),
    /// 宿主局部回调被触发。
    Callback(CallbackId),
    /// 拖拽生命周期事件(`phase`: 0=Begin, 1=Update, 2=End, 3=Cancel)。
    Drag {
        /// 拖拽节点 ID。
        node: CommandNodeId,
        /// 拖拽阶段字节。
        phase: u8,
        /// 累计 X 偏移(dp)。
        dx: f32,
        /// 累计 Y 偏移(dp)。
        dy: f32,
    },
    /// 浮层已关闭。
    OverlayClosed(CommandNodeId),
    /// 键盘快捷键命中的命令。
    KeyShortcut(CommandId),
}

fn invalid_ir(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

fn require_finite(value: f32, field: &str) -> Result<f32, FormaError> {
    if !value.is_finite() {
        return Err(invalid_ir(format!("{field} must be finite, got {value}")));
    }
    Ok(value)
}

fn require_finite_f64(value: f64, field: &str) -> Result<f64, FormaError> {
    if !value.is_finite() {
        return Err(invalid_ir(format!("{field} must be finite, got {value}")));
    }
    Ok(value)
}

// ── 确定性小端二进制读写器 ───────────────────────────────────────────────────
struct WireWriter {
    buf: Vec<u8>,
}

impl WireWriter {
    fn with_header(
        magic: &[u8; 4],
        version: u8,
        flags: u8,
        count: usize,
    ) -> Result<Self, FormaError> {
        let count_u32 = u32::try_from(count)
            .map_err(|_| invalid_ir(format!("frame item count {count} exceeds u32::MAX")))?;
        let mut buf = Vec::with_capacity(FUIC_HEADER_LEN + count.saturating_mul(8));
        buf.extend_from_slice(magic);
        buf.push(version);
        buf.push(flags);
        buf.extend_from_slice(&count_u32.to_le_bytes());
        Ok(Self { buf })
    }

    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    fn i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn finite_f32(&mut self, v: f32, field: &str) -> Result<(), FormaError> {
        self.f32(require_finite(v, field)?);
        Ok(())
    }

    fn non_neg_f32(&mut self, v: f32, field: &str) -> Result<(), FormaError> {
        self.f32(require_non_neg_finite(v, field)?);
        Ok(())
    }

    fn pos_f32(&mut self, v: f32, field: &str) -> Result<(), FormaError> {
        self.f32(require_pos_finite(v, field)?);
        Ok(())
    }

    fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn finite_f64(&mut self, v: f64, field: &str) -> Result<(), FormaError> {
        self.f64(require_finite_f64(v, field)?);
        Ok(())
    }

    fn bytes4(&mut self, v: [u8; 4]) {
        self.buf.extend_from_slice(&v);
    }

    fn str(&mut self, s: &str) -> Result<(), FormaError> {
        let len = u32::try_from(s.len())
            .map_err(|_| invalid_ir(format!("string length {} exceeds u32::MAX", s.len())))?;
        self.u32(len);
        self.buf.extend_from_slice(s.as_bytes());
        Ok(())
    }

    fn opt<T>(
        &mut self,
        opt: Option<T>,
        f: impl FnOnce(&mut Self, T) -> Result<(), FormaError>,
    ) -> Result<(), FormaError> {
        match opt {
            None => {
                self.u8(0);
                Ok(())
            }
            Some(v) => {
                self.u8(1);
                f(self, v)
            }
        }
    }

    fn opt_u32(&mut self, opt: Option<u32>) {
        match opt {
            None => self.u8(0),
            Some(v) => {
                self.u8(1);
                self.u32(v);
            }
        }
    }

    fn opt_u64(&mut self, opt: Option<u64>) {
        match opt {
            None => self.u8(0),
            Some(v) => {
                self.u8(1);
                self.u64(v);
            }
        }
    }

    fn len_u32(&mut self, len: usize, label: &str) -> Result<(), FormaError> {
        let n = u32::try_from(len)
            .map_err(|_| invalid_ir(format!("{label} count {len} exceeds u32::MAX")))?;
        self.u32(n);
        Ok(())
    }
}

struct WireReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], FormaError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| invalid_ir("wire cursor overflow"))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| invalid_ir("unexpected end of FUIC/FUEV v2 frame"))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], FormaError> {
        let slice = self.read_bytes(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(slice);
        Ok(out)
    }

    fn read_header(
        &mut self,
        expected_magic: &[u8; 4],
        expected_version: u8,
        expected_flags: u8,
        min_elem_bytes: usize,
        label: &str,
    ) -> Result<usize, FormaError> {
        let magic = self.read_bytes(4)?;
        if magic != expected_magic {
            return Err(invalid_ir(format!("invalid {label} magic")));
        }
        let version = self.u8()?;
        if version != expected_version {
            return Err(invalid_ir(format!(
                "unsupported {label} version {version}, expected {expected_version}"
            )));
        }
        let flags = self.u8()?;
        if flags != expected_flags {
            return Err(invalid_ir(format!(
                "unsupported {label} flags 0x{flags:02X}"
            )));
        }
        self.read_count(min_elem_bytes, &format!("{label} item"))
    }

    fn finish(&self, label: &str) -> Result<(), FormaError> {
        if self.pos != self.bytes.len() {
            return Err(invalid_ir(format!(
                "trailing bytes in {label}: {}",
                self.bytes.len().saturating_sub(self.pos)
            )));
        }
        Ok(())
    }

    fn u8(&mut self) -> Result<u8, FormaError> {
        Ok(self.read_array::<1>()?[0])
    }

    fn bool(&mut self) -> Result<bool, FormaError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(invalid_ir(format!("invalid bool wire byte {b}"))),
        }
    }

    fn i16(&mut self) -> Result<i16, FormaError> {
        Ok(i16::from_le_bytes(self.read_array()?))
    }

    fn u16(&mut self) -> Result<u16, FormaError> {
        Ok(u16::from_le_bytes(self.read_array()?))
    }

    fn u32(&mut self) -> Result<u32, FormaError> {
        Ok(u32::from_le_bytes(self.read_array()?))
    }

    fn u64(&mut self) -> Result<u64, FormaError> {
        Ok(u64::from_le_bytes(self.read_array()?))
    }

    fn f32(&mut self) -> Result<f32, FormaError> {
        Ok(f32::from_le_bytes(self.read_array()?))
    }

    fn finite_f32(&mut self, field: &str) -> Result<f32, FormaError> {
        require_finite(self.f32()?, field)
    }

    fn non_neg_f32(&mut self, field: &str) -> Result<f32, FormaError> {
        require_non_neg_finite(self.f32()?, field)
    }

    fn pos_f32(&mut self, field: &str) -> Result<f32, FormaError> {
        require_pos_finite(self.f32()?, field)
    }

    fn f64(&mut self) -> Result<f64, FormaError> {
        Ok(f64::from_le_bytes(self.read_array()?))
    }

    fn finite_f64(&mut self, field: &str) -> Result<f64, FormaError> {
        require_finite_f64(self.f64()?, field)
    }

    fn bytes4(&mut self) -> Result<[u8; 4], FormaError> {
        self.read_array()
    }

    fn str(&mut self) -> Result<String, FormaError> {
        let len = self.u32()? as usize;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| invalid_ir("invalid UTF-8 string in FUIC/FUEV v2 frame"))
    }

    fn opt<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, FormaError>,
    ) -> Result<Option<T>, FormaError> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(f(self)?)),
            b => Err(invalid_ir(format!("invalid Option tag byte {b}"))),
        }
    }

    fn read_count(&mut self, min_elem_bytes: usize, label: &str) -> Result<usize, FormaError> {
        let count = self.u32()? as usize;
        let max_possible = self.remaining() / min_elem_bytes.max(1);
        if count > max_possible {
            return Err(invalid_ir(format!(
                "{label} count {count} exceeds remaining payload capacity {max_possible}"
            )));
        }
        Ok(count)
    }
}

macro_rules! local_wire_enum {
    (
        $ty:ident, $encode:ident, $decode:ident {
            $($variant:ident = $val:literal),+ $(,)?
        }
    ) => {
        fn $encode(value: $ty) -> u8 {
            match value {
                $($ty::$variant => $val,)+
            }
        }

        fn $decode(b: u8) -> Result<$ty, FormaError> {
            match b {
                $($val => Ok($ty::$variant),)+
                _ => Err(invalid_ir(concat!("invalid ", stringify!($ty), " byte ").to_owned() + &b.to_string())),
            }
        }
    };
}

// ── 辅助值类型编解码 ─────────────────────────────────────────────────────────
fn encode_insets(w: &mut WireWriter, insets: Insets) -> Result<(), FormaError> {
    w.non_neg_f32(insets.top, "insets.top")?;
    w.non_neg_f32(insets.right, "insets.right")?;
    w.non_neg_f32(insets.bottom, "insets.bottom")?;
    w.non_neg_f32(insets.left, "insets.left")
}

fn decode_insets(r: &mut WireReader<'_>) -> Result<Insets, FormaError> {
    Ok(Insets {
        top: r.non_neg_f32("insets.top")?,
        right: r.non_neg_f32("insets.right")?,
        bottom: r.non_neg_f32("insets.bottom")?,
        left: r.non_neg_f32("insets.left")?,
    })
}

fn encode_size_spec(w: &mut WireWriter, spec: SizeSpec) -> Result<(), FormaError> {
    match spec {
        SizeSpec::Fixed(v) => {
            w.u8(0);
            w.non_neg_f32(v, "size.fixed")?;
        }
        SizeSpec::Percent(v) => {
            w.u8(1);
            w.non_neg_f32(v, "size.percent")?;
        }
        SizeSpec::Auto => w.u8(2),
    }
    Ok(())
}

fn decode_size_spec(r: &mut WireReader<'_>) -> Result<SizeSpec, FormaError> {
    match r.u8()? {
        0 => Ok(SizeSpec::Fixed(r.non_neg_f32("size.fixed")?)),
        1 => Ok(SizeSpec::Percent(r.non_neg_f32("size.percent")?)),
        2 => Ok(SizeSpec::Auto),
        b => Err(invalid_ir(format!("invalid SizeSpec tag {b}"))),
    }
}

fn encode_color(w: &mut WireWriter, color: ColorSpec) {
    match color {
        ColorSpec::Literal(rgba) => {
            w.u8(0);
            w.bytes4(rgba);
        }
        ColorSpec::Role { role, fallback } => {
            w.u8(1);
            w.u8(encode_color_role(role));
            match fallback {
                None => w.u8(0),
                Some(rgba) => {
                    w.u8(1);
                    w.bytes4(rgba);
                }
            }
        }
    }
}

fn decode_color(r: &mut WireReader<'_>) -> Result<ColorSpec, FormaError> {
    match r.u8()? {
        0 => Ok(ColorSpec::Literal(r.bytes4()?)),
        1 => {
            let role = decode_color_role(r.u8()?)?;
            let fallback = r.opt(WireReader::bytes4)?;
            Ok(ColorSpec::Role { role, fallback })
        }
        b => Err(invalid_ir(format!("invalid ColorSpec tag {b}"))),
    }
}

local_wire_enum!(ScrollAxis, encode_scroll_axis, decode_scroll_axis {
    None = 0,
    Vertical = 1,
    Horizontal = 2,
    Both = 3,
});

local_wire_enum!(ClipShape, encode_clip_shape, decode_clip_shape {
    None = 0,
    Rect = 1,
    RoundedRect = 2,
    Circle = 3,
});

local_wire_enum!(VisualStateSelector, encode_visual_state, decode_visual_state {
    Hovered = 0,
    Pressed = 1,
    Focused = 2,
    Disabled = 3,
    Error = 4,
    Selected = 5,
    Checked = 6,
});

local_wire_enum!(CallbackEvent, encode_callback_event, decode_callback_event {
    Click = 0,
    DoubleClick = 1,
    LongPress = 2,
    Input = 3,
    Submit = 4,
    Focus = 5,
    Blur = 6,
    HoverEnter = 7,
    HoverLeave = 8,
    Drag = 9,
});

local_wire_enum!(GestureAxis, encode_gesture_axis, decode_gesture_axis {
    Free = 0,
    Horizontal = 1,
    Vertical = 2,
});

local_wire_enum!(Edge, encode_edge, decode_edge {
    Leading = 0,
    Trailing = 1,
    Top = 2,
    Bottom = 3,
});

local_wire_enum!(CursorKind, encode_cursor_kind, decode_cursor_kind {
    Default = 0,
    Pointer = 1,
    Text = 2,
    Move = 3,
    Grab = 4,
    Grabbing = 5,
    NotAllowed = 6,
    ResizeHorizontal = 7,
    ResizeVertical = 8,
});

local_wire_enum!(LiveRegion, encode_live_region, decode_live_region {
    Off = 0,
    Polite = 1,
    Assertive = 2,
});

fn encode_env_override(w: &mut WireWriter, ov: &EnvOverride) -> Result<(), FormaError> {
    match ov {
        EnvOverride::ColorScheme(scheme) => {
            w.u8(0);
            w.u8(match scheme {
                ColorScheme::Light => 0,
                ColorScheme::Dark => 1,
            });
        }
        EnvOverride::ContrastMode(mode) => {
            w.u8(1);
            w.u8(match mode {
                ContrastMode::Standard => 0,
                ContrastMode::High => 1,
                ContrastMode::ForcedColors => 2,
            });
        }
        EnvOverride::Density(density) => {
            w.u8(2);
            w.u8(match density {
                Density::Compact => 0,
                Density::Comfortable => 1,
                Density::Spacious => 2,
            });
        }
        EnvOverride::StylePackageId(id) => {
            w.u8(3);
            w.str(id)?;
        }
        EnvOverride::TextScale(scale) => {
            w.u8(4);
            w.pos_f32(*scale, "env.text_scale")?;
        }
        EnvOverride::Locale(locale) => {
            w.u8(5);
            w.str(locale)?;
        }
        EnvOverride::Custom { key, value } => {
            w.u8(6);
            w.str(key)?;
            w.str(value)?;
        }
    }
    Ok(())
}

fn decode_env_override(r: &mut WireReader<'_>) -> Result<EnvOverride, FormaError> {
    match r.u8()? {
        0 => Ok(EnvOverride::ColorScheme(match r.u8()? {
            0 => ColorScheme::Light,
            1 => ColorScheme::Dark,
            b => return Err(invalid_ir(format!("invalid ColorScheme byte {b}"))),
        })),
        1 => Ok(EnvOverride::ContrastMode(match r.u8()? {
            0 => ContrastMode::Standard,
            1 => ContrastMode::High,
            2 => ContrastMode::ForcedColors,
            b => return Err(invalid_ir(format!("invalid ContrastMode byte {b}"))),
        })),
        2 => Ok(EnvOverride::Density(match r.u8()? {
            0 => Density::Compact,
            1 => Density::Comfortable,
            2 => Density::Spacious,
            b => return Err(invalid_ir(format!("invalid Density byte {b}"))),
        })),
        3 => Ok(EnvOverride::StylePackageId(r.str()?)),
        4 => Ok(EnvOverride::TextScale(r.pos_f32("env.text_scale")?)),
        5 => Ok(EnvOverride::Locale(r.str()?)),
        6 => Ok(EnvOverride::Custom {
            key: r.str()?,
            value: r.str()?,
        }),
        b => Err(invalid_ir(format!("invalid EnvOverride tag {b}"))),
    }
}

fn encode_rect(w: &mut WireWriter, rect: Rect) -> Result<(), FormaError> {
    w.finite_f32(rect.x, "rect.x")?;
    w.finite_f32(rect.y, "rect.y")?;
    w.non_neg_f32(rect.width, "rect.width")?;
    w.non_neg_f32(rect.height, "rect.height")
}

fn decode_rect(r: &mut WireReader<'_>) -> Result<Rect, FormaError> {
    Ok(Rect {
        x: r.finite_f32("rect.x")?,
        y: r.finite_f32("rect.y")?,
        width: r.non_neg_f32("rect.width")?,
        height: r.non_neg_f32("rect.height")?,
    })
}

fn encode_radii(w: &mut WireWriter, radii: [f32; 4]) -> Result<(), FormaError> {
    for rad in radii {
        w.non_neg_f32(rad, "radii")?;
    }
    Ok(())
}

fn decode_radii(r: &mut WireReader<'_>) -> Result<[f32; 4], FormaError> {
    Ok([
        r.non_neg_f32("radii[0]")?,
        r.non_neg_f32("radii[1]")?,
        r.non_neg_f32("radii[2]")?,
        r.non_neg_f32("radii[3]")?,
    ])
}

fn encode_scene_item(w: &mut WireWriter, item: &SceneItem) -> Result<(), FormaError> {
    match item {
        SceneItem::Rect { rect, rgba, clip } => {
            w.u8(0);
            encode_rect(w, *rect)?;
            w.bytes4(*rgba);
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::Path { path, rgba, clip } => {
            w.u8(1);
            w.len_u32(path.commands.len(), "path.commands")?;
            for cmd in &path.commands {
                match *cmd {
                    PathCommand::MoveTo(x, y) => {
                        w.u8(0);
                        w.finite_f32(x, "path.x")?;
                        w.finite_f32(y, "path.y")?;
                    }
                    PathCommand::LineTo(x, y) => {
                        w.u8(1);
                        w.finite_f32(x, "path.x")?;
                        w.finite_f32(y, "path.y")?;
                    }
                    PathCommand::QuadTo(cx, cy, x, y) => {
                        w.u8(2);
                        w.finite_f32(cx, "path.cx")?;
                        w.finite_f32(cy, "path.cy")?;
                        w.finite_f32(x, "path.x")?;
                        w.finite_f32(y, "path.y")?;
                    }
                    PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                        w.u8(3);
                        w.finite_f32(c1x, "path.c1x")?;
                        w.finite_f32(c1y, "path.c1y")?;
                        w.finite_f32(c2x, "path.c2x")?;
                        w.finite_f32(c2y, "path.c2y")?;
                        w.finite_f32(x, "path.x")?;
                        w.finite_f32(y, "path.y")?;
                    }
                    PathCommand::Close => w.u8(4),
                }
            }
            w.bytes4(*rgba);
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::RoundedRect {
            rect,
            radii,
            fill,
            border,
            clip,
        } => {
            w.u8(2);
            encode_rect(w, *rect)?;
            encode_radii(w, *radii)?;
            match fill {
                Paint::Solid(rgba) => {
                    w.u8(0);
                    w.bytes4(*rgba);
                }
                Paint::LinearGradient { start, end, stops } => {
                    w.u8(1);
                    w.finite_f32(start.0, "grad.start.x")?;
                    w.finite_f32(start.1, "grad.start.y")?;
                    w.finite_f32(end.0, "grad.end.x")?;
                    w.finite_f32(end.1, "grad.end.y")?;
                    w.len_u32(stops.len(), "grad.stops")?;
                    for (off, rgba) in stops {
                        w.finite_f32(*off, "grad.stop")?;
                        w.bytes4(*rgba);
                    }
                }
                Paint::RadialGradient {
                    center,
                    radius,
                    stops,
                } => {
                    w.u8(2);
                    w.finite_f32(center.0, "grad.center.x")?;
                    w.finite_f32(center.1, "grad.center.y")?;
                    w.non_neg_f32(*radius, "grad.radius")?;
                    w.len_u32(stops.len(), "grad.stops")?;
                    for (off, rgba) in stops {
                        w.finite_f32(*off, "grad.stop")?;
                        w.bytes4(*rgba);
                    }
                }
            }
            w.opt(*border, |w, b| {
                w.non_neg_f32(b.width, "stroke.width")?;
                w.bytes4(b.color);
                Ok(())
            })?;
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::BoxShadow {
            rect,
            radii,
            color,
            blur,
            spread,
            offset,
            clip,
        } => {
            w.u8(3);
            encode_rect(w, *rect)?;
            encode_radii(w, *radii)?;
            w.bytes4(*color);
            w.non_neg_f32(*blur, "shadow.blur")?;
            w.finite_f32(*spread, "shadow.spread")?;
            w.finite_f32(offset.0, "shadow.offset.x")?;
            w.finite_f32(offset.1, "shadow.offset.y")?;
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::BackdropBlur {
            rect,
            radii,
            sigma,
            tint,
            clip,
        } => {
            w.u8(4);
            encode_rect(w, *rect)?;
            encode_radii(w, *radii)?;
            w.non_neg_f32(*sigma, "blur.sigma")?;
            w.bytes4(*tint);
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::Image {
            rect,
            image,
            fit,
            radii,
            clip,
        } => {
            w.u8(5);
            encode_rect(w, *rect)?;
            w.u32(image.width);
            w.u32(image.height);
            w.len_u32(image.rgba.len(), "image.rgba")?;
            w.buf.extend_from_slice(&image.rgba);
            w.u64(image.content_id);
            w.u8(match fit {
                ImageFit::Fill => 0,
                ImageFit::Contain => 1,
                ImageFit::Cover => 2,
            });
            encode_radii(w, *radii)?;
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::PushLayer {
            clip,
            opacity,
            transform,
        } => {
            w.u8(6);
            w.opt(*clip, |w, c| {
                encode_rect(w, c.rect)?;
                encode_radii(w, c.radii)
            })?;
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err(invalid_ir(format!("layer opacity out of range: {opacity}")));
            }
            w.f32(*opacity);
            for coeff in transform.0 {
                w.finite_f64(coeff, "transform")?;
            }
        }
        SceneItem::GlyphRun { run, bounds, clip } => {
            w.u8(8);
            w.u64(run.font_id);
            w.u32(run.font_index);
            w.non_neg_f32(run.font_size, "glyph_run.font_size")?;
            w.bytes4(run.rgba);
            w.u8(u8::from(run.is_color));
            w.len_u32(run.variations.len(), "glyph_run.variations")?;
            for &(axis, val) in &run.variations {
                w.u32(axis);
                w.finite_f32(val, "glyph_run.variation")?;
            }
            w.len_u32(run.glyphs.len(), "glyph_run.glyphs")?;
            for g in &run.glyphs {
                w.u32(g.glyph_id);
                w.finite_f32(g.x, "glyph_run.x")?;
                w.finite_f32(g.y, "glyph_run.y")?;
            }
            encode_rect(w, *bounds)?;
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::WideRect {
            rect,
            radii,
            color,
            clip,
        } => {
            w.u8(10);
            encode_rect(w, *rect)?;
            encode_radii(w, *radii)?;
            w.u8(match color.space {
                forma_kernel::ColorSpace::Srgb => 0,
                forma_kernel::ColorSpace::SrgbLinear => 1,
                forma_kernel::ColorSpace::DisplayP3 => 2,
                forma_kernel::ColorSpace::ExtendedLinear => 3,
            });
            w.finite_f32(color.r, "wide_color.r")?;
            w.finite_f32(color.g, "wide_color.g")?;
            w.finite_f32(color.b, "wide_color.b")?;
            w.finite_f32(color.alpha, "wide_color.alpha")?;
            w.opt(*clip, encode_rect)?;
        }
        SceneItem::NativeViewSlot(slot) => {
            validate_native_view_slot(slot).map_err(|e| invalid_ir(format!("native_view: {e}")))?;
            w.u8(9);
            w.u32(slot.view_id.index);
            w.u32(slot.view_id.generation);
            encode_rect(w, slot.rect)?;
            w.non_neg_f32(slot.clip_radius, "native_view.clip_radius")?;
            w.opt(slot.clip_rect, encode_rect)?;
            w.u32(slot.z_order as u32);
            w.len_u32(slot.occluding_rects.len(), "native_view.occluding_rects")?;
            for occ in &slot.occluding_rects {
                encode_rect(w, *occ)?;
            }
        }
        SceneItem::PopLayer => w.u8(7),
    }
    Ok(())
}

fn decode_scene_item(r: &mut WireReader<'_>) -> Result<SceneItem, FormaError> {
    match r.u8()? {
        0 => Ok(SceneItem::Rect {
            rect: decode_rect(r)?,
            rgba: r.bytes4()?,
            clip: r.opt(decode_rect)?,
        }),
        1 => {
            let count = r.read_count(1, "path.commands")?;
            let mut path = Path::new();
            for _ in 0..count {
                match r.u8()? {
                    0 => path.push(PathCommand::MoveTo(
                        r.finite_f32("path.x")?,
                        r.finite_f32("path.y")?,
                    )),
                    1 => path.push(PathCommand::LineTo(
                        r.finite_f32("path.x")?,
                        r.finite_f32("path.y")?,
                    )),
                    2 => path.push(PathCommand::QuadTo(
                        r.finite_f32("path.cx")?,
                        r.finite_f32("path.cy")?,
                        r.finite_f32("path.x")?,
                        r.finite_f32("path.y")?,
                    )),
                    3 => path.push(PathCommand::CubicTo(
                        r.finite_f32("path.c1x")?,
                        r.finite_f32("path.c1y")?,
                        r.finite_f32("path.c2x")?,
                        r.finite_f32("path.c2y")?,
                        r.finite_f32("path.x")?,
                        r.finite_f32("path.y")?,
                    )),
                    4 => path.push(PathCommand::Close),
                    b => return Err(invalid_ir(format!("invalid PathCommand tag {b}"))),
                }
            }
            Ok(SceneItem::Path {
                path,
                rgba: r.bytes4()?,
                clip: r.opt(decode_rect)?,
            })
        }
        2 => {
            let rect = decode_rect(r)?;
            let radii = decode_radii(r)?;
            let fill = match r.u8()? {
                0 => Paint::Solid(r.bytes4()?),
                1 => {
                    let start = (r.finite_f32("grad.start.x")?, r.finite_f32("grad.start.y")?);
                    let end = (r.finite_f32("grad.end.x")?, r.finite_f32("grad.end.y")?);
                    let count = r.read_count(8, "grad.stops")?;
                    let mut stops = capped_vec(count);
                    for _ in 0..count {
                        stops.push((r.finite_f32("grad.stop")?, r.bytes4()?));
                    }
                    Paint::LinearGradient { start, end, stops }
                }
                2 => {
                    let center = (
                        r.finite_f32("grad.center.x")?,
                        r.finite_f32("grad.center.y")?,
                    );
                    let radius = r.non_neg_f32("grad.radius")?;
                    let count = r.read_count(8, "grad.stops")?;
                    let mut stops = capped_vec(count);
                    for _ in 0..count {
                        stops.push((r.finite_f32("grad.stop")?, r.bytes4()?));
                    }
                    Paint::RadialGradient {
                        center,
                        radius,
                        stops,
                    }
                }
                b => return Err(invalid_ir(format!("invalid Paint tag {b}"))),
            };
            let border = r.opt(|r| {
                Ok(Stroke {
                    width: r.non_neg_f32("stroke.width")?,
                    color: r.bytes4()?,
                })
            })?;
            let clip = r.opt(decode_rect)?;
            Ok(SceneItem::RoundedRect {
                rect,
                radii,
                fill,
                border,
                clip,
            })
        }
        3 => Ok(SceneItem::BoxShadow {
            rect: decode_rect(r)?,
            radii: decode_radii(r)?,
            color: r.bytes4()?,
            blur: r.non_neg_f32("shadow.blur")?,
            spread: r.finite_f32("shadow.spread")?,
            offset: (
                r.finite_f32("shadow.offset.x")?,
                r.finite_f32("shadow.offset.y")?,
            ),
            clip: r.opt(decode_rect)?,
        }),
        4 => Ok(SceneItem::BackdropBlur {
            rect: decode_rect(r)?,
            radii: decode_radii(r)?,
            sigma: r.non_neg_f32("blur.sigma")?,
            tint: r.bytes4()?,
            clip: r.opt(decode_rect)?,
        }),
        5 => {
            let rect = decode_rect(r)?;
            let width = r.u32()?;
            let height = r.u32()?;
            let len = r.read_count(1, "image.rgba")?;
            let expected_len = usize::try_from(width)
                .ok()
                .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
                .and_then(|px| px.checked_mul(4));
            if expected_len != Some(len) {
                return Err(invalid_ir(format!(
                    "ImageBuffer size mismatch: {width}x{height} requires {expected_len:?} bytes, got {len}"
                )));
            }
            let rgba = r.read_bytes(len)?.to_vec();
            let content_id = r.u64()?;
            let fit = match r.u8()? {
                0 => ImageFit::Fill,
                1 => ImageFit::Contain,
                2 => ImageFit::Cover,
                b => return Err(invalid_ir(format!("invalid ImageFit byte {b}"))),
            };
            let radii = decode_radii(r)?;
            let clip = r.opt(decode_rect)?;
            Ok(SceneItem::Image {
                rect,
                image: ImageBuffer::with_id(width, height, rgba, content_id),
                fit,
                radii,
                clip,
            })
        }
        6 => {
            let clip = r.opt(|r| {
                Ok(RoundedClip {
                    rect: decode_rect(r)?,
                    radii: decode_radii(r)?,
                })
            })?;
            let opacity = r.f32()?;
            if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                return Err(invalid_ir(format!("layer opacity out of range: {opacity}")));
            }
            let transform = Affine2D([
                r.finite_f64("transform[0]")?,
                r.finite_f64("transform[1]")?,
                r.finite_f64("transform[2]")?,
                r.finite_f64("transform[3]")?,
                r.finite_f64("transform[4]")?,
                r.finite_f64("transform[5]")?,
            ]);
            Ok(SceneItem::PushLayer {
                clip,
                opacity,
                transform,
            })
        }
        7 => Ok(SceneItem::PopLayer),
        8 => {
            let font_id = r.u64()?;
            let font_index = r.u32()?;
            let font_size = r.non_neg_f32("glyph_run.font_size")?;
            let rgba = r.bytes4()?;
            let is_color = match r.u8()? {
                0 => false,
                1 => true,
                b => return Err(invalid_ir(format!("invalid bool byte {b}"))),
            };
            let var_count = r.read_count(8, "glyph_run.variations")?;
            let mut variations = capped_vec(var_count);
            for _ in 0..var_count {
                variations.push((r.u32()?, r.finite_f32("glyph_run.variation")?));
            }
            let glyph_count = r.read_count(12, "glyph_run.glyphs")?;
            let mut glyphs = capped_vec(glyph_count);
            for _ in 0..glyph_count {
                glyphs.push(PositionedGlyph {
                    glyph_id: r.u32()?,
                    x: r.finite_f32("glyph_run.x")?,
                    y: r.finite_f32("glyph_run.y")?,
                });
            }
            let bounds = decode_rect(r)?;
            let clip = r.opt(decode_rect)?;
            Ok(SceneItem::GlyphRun {
                run: GlyphRunData {
                    font_id,
                    font_index,
                    font_size,
                    rgba,
                    is_color,
                    variations,
                    glyphs,
                },
                bounds,
                clip,
            })
        }
        9 => {
            let index = r.u32()?;
            let generation = r.u32()?;
            let rect = decode_rect(r)?;
            let clip_radius = r.non_neg_f32("native_view.clip_radius")?;
            let clip_rect = r.opt(decode_rect)?;
            let z_order = r.u32()? as i32;
            let occ_count = r.read_count(16, "native_view.occluding_rects")?;
            if occ_count > MAX_OCCLUDING_RECTS {
                return Err(invalid_ir(format!(
                    "native_view.occluding_rects exceeds MAX_OCCLUDING_RECTS ({occ_count} > {MAX_OCCLUDING_RECTS})"
                )));
            }
            let mut occluding_rects = capped_vec(occ_count);
            for _ in 0..occ_count {
                occluding_rects.push(decode_rect(r)?);
            }
            let slot = NativeViewSlot {
                view_id: NativeViewId { index, generation },
                rect,
                clip_radius,
                clip_rect,
                z_order,
                occluding_rects,
            };
            validate_native_view_slot(&slot)
                .map_err(|e| invalid_ir(format!("native_view: {e}")))?;
            Ok(SceneItem::NativeViewSlot(slot))
        }
        10 => {
            let rect = decode_rect(r)?;
            let radii = decode_radii(r)?;
            let space = match r.u8()? {
                0 => forma_kernel::ColorSpace::Srgb,
                1 => forma_kernel::ColorSpace::SrgbLinear,
                2 => forma_kernel::ColorSpace::DisplayP3,
                3 => forma_kernel::ColorSpace::ExtendedLinear,
                b => return Err(invalid_ir(format!("invalid ColorSpace tag {b}"))),
            };
            let color = forma_kernel::WideColor {
                space,
                r: r.finite_f32("wide_color.r")?,
                g: r.finite_f32("wide_color.g")?,
                b: r.finite_f32("wide_color.b")?,
                alpha: r.finite_f32("wide_color.alpha")?,
            };
            let clip = r.opt(decode_rect)?;
            Ok(SceneItem::WideRect {
                rect,
                radii,
                color,
                clip,
            })
        }
        b => Err(invalid_ir(format!("invalid SceneItem tag {b}"))),
    }
}

fn encode_modifier_op(w: &mut WireWriter, op: &ModifierOp, depth: usize) -> Result<(), FormaError> {
    match op {
        ModifierOp::Width(s) => {
            w.u8(OP_WIDTH);
            encode_size_spec(w, *s)?;
        }
        ModifierOp::Height(s) => {
            w.u8(OP_HEIGHT);
            encode_size_spec(w, *s)?;
        }
        ModifierOp::MinSize { width, height } => {
            w.u8(OP_MIN_SIZE);
            encode_size_spec(w, *width)?;
            encode_size_spec(w, *height)?;
        }
        ModifierOp::MaxSize { width, height } => {
            w.u8(OP_MAX_SIZE);
            encode_size_spec(w, *width)?;
            encode_size_spec(w, *height)?;
        }
        ModifierOp::AspectRatio(ratio) => {
            w.u8(OP_ASPECT_RATIO);
            w.pos_f32(*ratio, "aspect_ratio")?;
        }
        ModifierOp::Padding(insets) => {
            w.u8(OP_PADDING);
            encode_insets(w, *insets)?;
        }
        ModifierOp::Margin(insets) => {
            w.u8(OP_MARGIN);
            encode_insets(w, *insets)?;
        }
        ModifierOp::Gap(gap) => {
            w.u8(OP_GAP);
            w.non_neg_f32(*gap, "gap")?;
        }
        ModifierOp::Direction(dir) => {
            w.u8(OP_DIRECTION);
            w.u8(encode_layout_direction(*dir));
        }
        ModifierOp::Flex {
            grow,
            shrink,
            basis,
            wrap,
        } => {
            w.u8(OP_FLEX);
            w.opt(*grow, |w, v| w.non_neg_f32(v, "flex_grow"))?;
            w.opt(*shrink, |w, v| w.non_neg_f32(v, "flex_shrink"))?;
            w.opt(*basis, encode_size_spec)?;
            w.opt(*wrap, |w, v| {
                w.bool(v);
                Ok(())
            })?;
        }
        ModifierOp::Align {
            items,
            justify,
            align_self,
        } => {
            w.u8(OP_ALIGN);
            w.opt(*items, |w, v| {
                w.u8(encode_layout_align(v));
                Ok(())
            })?;
            w.opt(*justify, |w, v| {
                w.u8(encode_layout_justify(v));
                Ok(())
            })?;
            w.opt(*align_self, |w, v| {
                w.u8(encode_layout_align(v));
                Ok(())
            })?;
        }
        ModifierOp::Scroll { axis, offset } => {
            w.u8(OP_SCROLL);
            w.u8(encode_scroll_axis(*axis));
            w.opt(*offset, |w, v| w.finite_f32(v, "scroll.offset"))?;
        }
        ModifierOp::ZIndex(z) => {
            w.u8(OP_Z_INDEX);
            w.i16(*z);
        }
        ModifierOp::ContentClamp { max_ch } => {
            w.u8(OP_CONTENT_CLAMP);
            w.u16(*max_ch);
        }
        ModifierOp::Grid(spec) => {
            w.u8(OP_GRID);
            encode_grid_spec(w, spec)?;
        }
        ModifierOp::Background(color) => {
            w.u8(OP_BACKGROUND);
            encode_color(w, *color);
        }
        ModifierOp::Foreground(color) => {
            w.u8(OP_FOREGROUND);
            encode_color(w, *color);
        }
        ModifierOp::Surface(role) => {
            w.u8(OP_SURFACE);
            w.u8(encode_surface_role(*role));
        }
        ModifierOp::Border(spec) => {
            w.u8(OP_BORDER);
            w.non_neg_f32(spec.width, "border.width")?;
            encode_color(w, spec.color);
        }
        ModifierOp::CornerRadius(radius) => {
            w.u8(OP_CORNER_RADIUS);
            match *radius {
                RadiusSpec::Explicit(radii) => {
                    w.u8(0);
                    encode_radii(w, radii)?;
                }
                RadiusSpec::Concentric { min_radius } => {
                    w.u8(1);
                    w.non_neg_f32(min_radius, "concentric.min_radius")?;
                }
            }
        }
        ModifierOp::Shadow(spec) => {
            w.u8(OP_SHADOW);
            w.bytes4(spec.color);
            w.non_neg_f32(spec.blur, "shadow.blur")?;
            w.non_neg_f32(spec.spread, "shadow.spread")?;
            w.finite_f32(spec.offset.0, "shadow.offset.x")?;
            w.finite_f32(spec.offset.1, "shadow.offset.y")?;
        }
        ModifierOp::Opacity(opacity) => {
            w.u8(OP_OPACITY);
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err(invalid_ir(format!("opacity out of range: {opacity}")));
            }
            w.f32(*opacity);
        }
        ModifierOp::Clip(shape) => {
            w.u8(OP_CLIP);
            w.u8(encode_clip_shape(*shape));
        }
        ModifierOp::WhenState { state, ops } => {
            let next_depth = depth + 1;
            if next_depth > MAX_WHEN_STATE_DEPTH {
                return Err(invalid_ir(format!(
                    "WhenState nesting depth {next_depth} exceeds MAX_WHEN_STATE_DEPTH ({MAX_WHEN_STATE_DEPTH})"
                )));
            }
            w.u8(OP_WHEN_STATE);
            w.u8(encode_visual_state(*state));
            w.len_u32(ops.len(), "when_state.ops")?;
            for inner in ops {
                encode_modifier_op(w, inner, next_depth)?;
            }
        }
        ModifierOp::Command(id) => {
            w.u8(OP_COMMAND);
            w.u64(id.0);
        }
        ModifierOp::BindCallback { event, id } => {
            w.u8(OP_BIND_CALLBACK);
            w.u8(encode_callback_event(*event));
            w.u32(id.0);
        }
        ModifierOp::Drag {
            axis,
            threshold_dp,
            command,
            callback,
        } => {
            w.u8(OP_DRAG);
            w.u8(encode_gesture_axis(*axis));
            w.non_neg_f32(*threshold_dp, "drag.threshold_dp")?;
            w.opt_u64(command.map(|c| c.0));
            w.opt_u32(callback.map(|cb| cb.0));
        }
        ModifierOp::Gesture { kind, callback } => {
            w.u8(OP_GESTURE);
            match *kind {
                GestureKind::Tap => w.u8(0),
                GestureKind::DoubleTap => w.u8(1),
                GestureKind::LongPress => w.u8(2),
                GestureKind::Drag { axis, threshold_dp } => {
                    w.u8(3);
                    w.u8(encode_gesture_axis(axis));
                    w.non_neg_f32(threshold_dp, "gesture.drag.threshold_dp")?;
                }
                GestureKind::EdgeSwipe { edge, zone_dp } => {
                    w.u8(4);
                    w.u8(encode_edge(edge));
                    w.non_neg_f32(zone_dp, "gesture.edge_swipe.zone_dp")?;
                }
                GestureKind::Pinch => w.u8(5),
                GestureKind::Pan => w.u8(6),
            }
            w.u32(callback.0);
        }
        ModifierOp::Shortcut { chord, command } => {
            w.u8(OP_SHORTCUT);
            w.bool(chord.primary);
            w.bool(chord.shift);
            w.bool(chord.alt);
            w.u8(encode_key(chord.key));
            w.u64(command.0);
        }
        ModifierOp::ActionIntent(intent) => {
            w.u8(OP_ACTION_INTENT);
            w.u8(encode_action_intent(*intent));
        }
        ModifierOp::AgentAction {
            name,
            description,
            risk,
        } => {
            w.u8(OP_AGENT_ACTION);
            w.str(name)?;
            w.str(description)?;
            w.u8(encode_risk_tier(*risk));
        }
        ModifierOp::Cursor(kind) => {
            w.u8(OP_CURSOR);
            w.u8(encode_cursor_kind(*kind));
        }
        ModifierOp::HitSlop(insets) => {
            w.u8(OP_HIT_SLOP);
            encode_insets(w, *insets)?;
        }
        ModifierOp::Transition(spec) => {
            w.u8(OP_TRANSITION);
            match *spec {
                ModifierTransition::Spring {
                    property_mask,
                    spec,
                } => {
                    w.u8(0);
                    w.u16(property_mask);
                    w.u16(spec.damping_milli);
                    w.u16(spec.stiffness);
                }
                ModifierTransition::LinearMs {
                    property_mask,
                    duration_ms,
                } => {
                    w.u8(1);
                    w.u16(property_mask);
                    w.u16(duration_ms);
                }
            }
        }
        ModifierOp::AxRole(role) => {
            w.u8(OP_AX_ROLE);
            w.u8(encode_role(*role));
        }
        ModifierOp::AxName(name) => {
            w.u8(OP_AX_NAME);
            w.str(name)?;
        }
        ModifierOp::AxStates { set, clear } => {
            w.u8(OP_AX_STATES);
            w.u16(encode_ax_states(*set));
            w.u16(encode_ax_states(*clear));
        }
        ModifierOp::AxLive(region) => {
            w.u8(OP_AX_LIVE);
            w.u8(encode_live_region(*region));
        }
        ModifierOp::FocusOrder(order) => {
            w.u8(OP_FOCUS_ORDER);
            w.i16(*order);
        }
        ModifierOp::Focusable(focusable) => {
            w.u8(OP_FOCUSABLE);
            w.bool(*focusable);
        }
        ModifierOp::FocusTrap(trap) => {
            w.u8(OP_FOCUS_TRAP);
            w.bool(*trap);
        }
        ModifierOp::EnvOverride(ov) => {
            w.u8(OP_ENV_OVERRIDE);
            encode_env_override(w, ov)?;
        }
        ModifierOp::CustomPaint(spec) => {
            w.u8(OP_CUSTOM_PAINT);
            match spec {
                CustomPaintSpec::Static(items) => {
                    w.u8(0);
                    w.len_u32(items.len(), "custom_paint.items")?;
                    for item in items {
                        encode_scene_item(w, item)?;
                    }
                }
                CustomPaintSpec::DynamicRef(cb) => {
                    w.u8(1);
                    w.u32(cb.0);
                }
            }
        }
    }
    Ok(())
}

fn encode_grid_tracks(
    w: &mut WireWriter,
    tracks: &[GridTrack],
    label: &str,
) -> Result<(), FormaError> {
    if tracks.len() > MAX_GRID_TRACKS {
        return Err(invalid_ir(format!(
            "{label} len {} exceeds MAX_GRID_TRACKS ({MAX_GRID_TRACKS})",
            tracks.len()
        )));
    }
    let count = u16::try_from(tracks.len())
        .map_err(|_| invalid_ir(format!("{label} len exceeds u16::MAX")))?;
    w.u16(count);
    for track in tracks {
        match *track {
            GridTrack::Px(v) => {
                w.u8(0);
                w.non_neg_f32(v, "grid.track.px")?;
            }
            GridTrack::Percent(v) => {
                w.u8(1);
                w.non_neg_f32(v, "grid.track.percent")?;
            }
            GridTrack::Fr(v) => {
                w.u8(2);
                w.non_neg_f32(v, "grid.track.fr")?;
            }
            GridTrack::Auto => w.u8(3),
            GridTrack::MinContent => w.u8(4),
            GridTrack::MaxContent => w.u8(5),
        }
    }
    Ok(())
}

fn encode_grid_spec(w: &mut WireWriter, spec: &GridSpec) -> Result<(), FormaError> {
    w.u8(encode_grid_auto_flow(spec.auto_flow));
    encode_grid_tracks(w, &spec.columns, "grid.columns")?;
    encode_grid_tracks(w, &spec.rows, "grid.rows")
}

fn decode_grid_tracks(r: &mut WireReader<'_>, label: &str) -> Result<Vec<GridTrack>, FormaError> {
    let len = usize::from(r.u16()?);
    if len > MAX_GRID_TRACKS {
        return Err(invalid_ir(format!(
            "{label} len {len} exceeds MAX_GRID_TRACKS ({MAX_GRID_TRACKS})"
        )));
    }
    let mut out = Vec::with_capacity(len.min(MAX_INITIAL_DECODE_CAP));
    for _ in 0..len {
        let track = match r.u8()? {
            0 => GridTrack::Px(r.non_neg_f32("grid.track.px")?),
            1 => GridTrack::Percent(r.non_neg_f32("grid.track.percent")?),
            2 => GridTrack::Fr(r.non_neg_f32("grid.track.fr")?),
            3 => GridTrack::Auto,
            4 => GridTrack::MinContent,
            5 => GridTrack::MaxContent,
            tag => return Err(invalid_ir(format!("invalid GridTrack tag {tag}"))),
        };
        out.push(track);
    }
    Ok(out)
}

fn decode_grid_spec(r: &mut WireReader<'_>) -> Result<GridSpec, FormaError> {
    let auto_flow = decode_grid_auto_flow(r.u8()?)?;
    let columns = decode_grid_tracks(r, "grid.columns")?;
    let rows = decode_grid_tracks(r, "grid.rows")?;
    Ok(GridSpec {
        columns,
        rows,
        auto_flow,
    })
}

fn grid_track_to_taffy(track: &GridTrack) -> GridTemplateComponent<String> {
    match *track {
        GridTrack::Px(v) => GridTemplateComponent::from_length(v),
        GridTrack::Percent(v) => GridTemplateComponent::from_percent(v),
        GridTrack::Fr(v) => GridTemplateComponent::from_fr(v),
        GridTrack::Auto => GridTemplateComponent::AUTO,
        GridTrack::MinContent => GridTemplateComponent::MIN_CONTENT,
        GridTrack::MaxContent => GridTemplateComponent::MAX_CONTENT,
    }
}

fn decode_modifier_op(r: &mut WireReader<'_>, depth: usize) -> Result<ModifierOp, FormaError> {
    match r.u8()? {
        OP_WIDTH => Ok(ModifierOp::Width(decode_size_spec(r)?)),
        OP_HEIGHT => Ok(ModifierOp::Height(decode_size_spec(r)?)),
        OP_MIN_SIZE => Ok(ModifierOp::MinSize {
            width: decode_size_spec(r)?,
            height: decode_size_spec(r)?,
        }),
        OP_MAX_SIZE => Ok(ModifierOp::MaxSize {
            width: decode_size_spec(r)?,
            height: decode_size_spec(r)?,
        }),
        OP_ASPECT_RATIO => Ok(ModifierOp::AspectRatio(r.pos_f32("aspect_ratio")?)),
        OP_PADDING => Ok(ModifierOp::Padding(decode_insets(r)?)),
        OP_MARGIN => Ok(ModifierOp::Margin(decode_insets(r)?)),
        OP_GAP => Ok(ModifierOp::Gap(r.non_neg_f32("gap")?)),
        OP_DIRECTION => Ok(ModifierOp::Direction(decode_layout_direction(r.u8()?)?)),
        OP_FLEX => Ok(ModifierOp::Flex {
            grow: r.opt(|r| r.non_neg_f32("flex_grow"))?,
            shrink: r.opt(|r| r.non_neg_f32("flex_shrink"))?,
            basis: r.opt(decode_size_spec)?,
            wrap: r.opt(WireReader::bool)?,
        }),
        OP_ALIGN => Ok(ModifierOp::Align {
            items: r.opt(|r| decode_layout_align(r.u8()?))?,
            justify: r.opt(|r| decode_layout_justify(r.u8()?))?,
            align_self: r.opt(|r| decode_layout_align(r.u8()?))?,
        }),
        OP_SCROLL => Ok(ModifierOp::Scroll {
            axis: decode_scroll_axis(r.u8()?)?,
            offset: r.opt(|r| r.finite_f32("scroll.offset"))?,
        }),
        OP_Z_INDEX => Ok(ModifierOp::ZIndex(r.i16()?)),
        OP_CONTENT_CLAMP => Ok(ModifierOp::ContentClamp { max_ch: r.u16()? }),
        OP_GRID => Ok(ModifierOp::Grid(decode_grid_spec(r)?)),
        OP_BACKGROUND => Ok(ModifierOp::Background(decode_color(r)?)),
        OP_FOREGROUND => Ok(ModifierOp::Foreground(decode_color(r)?)),
        OP_SURFACE => Ok(ModifierOp::Surface(decode_surface_role(r.u8()?)?)),
        OP_BORDER => Ok(ModifierOp::Border(BorderSpec {
            width: r.non_neg_f32("border.width")?,
            color: decode_color(r)?,
        })),
        OP_CORNER_RADIUS => {
            let kind = match r.u8()? {
                0 => RadiusSpec::Explicit(decode_radii(r)?),
                1 => RadiusSpec::Concentric {
                    min_radius: r.non_neg_f32("concentric.min_radius")?,
                },
                b => return Err(invalid_ir(format!("invalid RadiusSpec tag {b}"))),
            };
            Ok(ModifierOp::CornerRadius(kind))
        }
        OP_SHADOW => Ok(ModifierOp::Shadow(BoxShadowSpec {
            color: r.bytes4()?,
            blur: r.non_neg_f32("shadow.blur")?,
            spread: r.non_neg_f32("shadow.spread")?,
            offset: (
                r.finite_f32("shadow.offset.x")?,
                r.finite_f32("shadow.offset.y")?,
            ),
        })),
        OP_OPACITY => {
            let opacity = r.f32()?;
            if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                return Err(invalid_ir(format!("opacity out of range: {opacity}")));
            }
            Ok(ModifierOp::Opacity(opacity))
        }
        OP_CLIP => Ok(ModifierOp::Clip(decode_clip_shape(r.u8()?)?)),
        OP_WHEN_STATE => {
            let next_depth = depth + 1;
            if next_depth > MAX_WHEN_STATE_DEPTH {
                return Err(invalid_ir(format!(
                    "WhenState nesting depth {next_depth} exceeds MAX_WHEN_STATE_DEPTH ({MAX_WHEN_STATE_DEPTH})"
                )));
            }
            let state = decode_visual_state(r.u8()?)?;
            let count = r.read_count(MIN_MODIFIER_OP_BYTES, "when_state.ops")?;
            let mut ops = capped_vec(count);
            for _ in 0..count {
                ops.push(decode_modifier_op(r, next_depth)?);
            }
            Ok(ModifierOp::WhenState { state, ops })
        }
        OP_COMMAND => Ok(ModifierOp::Command(CommandId(r.u64()?))),
        OP_BIND_CALLBACK => Ok(ModifierOp::BindCallback {
            event: decode_callback_event(r.u8()?)?,
            id: CallbackId(r.u32()?),
        }),
        OP_DRAG => Ok(ModifierOp::Drag {
            axis: decode_gesture_axis(r.u8()?)?,
            threshold_dp: r.non_neg_f32("drag.threshold_dp")?,
            command: r.opt(|r| Ok(CommandId(r.u64()?)))?,
            callback: r.opt(|r| Ok(CallbackId(r.u32()?)))?,
        }),
        OP_GESTURE => {
            let kind = match r.u8()? {
                0 => GestureKind::Tap,
                1 => GestureKind::DoubleTap,
                2 => GestureKind::LongPress,
                3 => GestureKind::Drag {
                    axis: decode_gesture_axis(r.u8()?)?,
                    threshold_dp: r.non_neg_f32("gesture.drag.threshold_dp")?,
                },
                4 => GestureKind::EdgeSwipe {
                    edge: decode_edge(r.u8()?)?,
                    zone_dp: r.non_neg_f32("gesture.edge_swipe.zone_dp")?,
                },
                5 => GestureKind::Pinch,
                6 => GestureKind::Pan,
                b => return Err(invalid_ir(format!("invalid GestureKind tag {b}"))),
            };
            Ok(ModifierOp::Gesture {
                kind,
                callback: CallbackId(r.u32()?),
            })
        }
        OP_SHORTCUT => Ok(ModifierOp::Shortcut {
            chord: KeyChord {
                primary: r.bool()?,
                shift: r.bool()?,
                alt: r.bool()?,
                key: decode_key(r.u8()?)?,
            },
            command: CommandId(r.u64()?),
        }),
        OP_ACTION_INTENT => Ok(ModifierOp::ActionIntent(decode_action_intent(r.u8()?)?)),
        OP_AGENT_ACTION => Ok(ModifierOp::AgentAction {
            name: r.str()?,
            description: r.str()?,
            risk: decode_risk_tier(r.u8()?)?,
        }),
        OP_CURSOR => Ok(ModifierOp::Cursor(decode_cursor_kind(r.u8()?)?)),
        OP_HIT_SLOP => Ok(ModifierOp::HitSlop(decode_insets(r)?)),
        OP_TRANSITION => {
            let spec = match r.u8()? {
                0 => ModifierTransition::Spring {
                    property_mask: r.u16()?,
                    spec: SpringSpec::from_milli(r.u16()?, r.u16()?),
                },
                1 => ModifierTransition::LinearMs {
                    property_mask: r.u16()?,
                    duration_ms: r.u16()?,
                },
                b => return Err(invalid_ir(format!("invalid ModifierTransition tag {b}"))),
            };
            Ok(ModifierOp::Transition(spec))
        }
        OP_AX_ROLE => Ok(ModifierOp::AxRole(decode_role(r.u8()?)?)),
        OP_AX_NAME => Ok(ModifierOp::AxName(r.str()?)),
        OP_AX_STATES => Ok(ModifierOp::AxStates {
            set: decode_ax_states(r.u16()?)?,
            clear: decode_ax_states(r.u16()?)?,
        }),
        OP_AX_LIVE => Ok(ModifierOp::AxLive(decode_live_region(r.u8()?)?)),
        OP_FOCUS_ORDER => Ok(ModifierOp::FocusOrder(r.i16()?)),
        OP_FOCUSABLE => Ok(ModifierOp::Focusable(r.bool()?)),
        OP_FOCUS_TRAP => Ok(ModifierOp::FocusTrap(r.bool()?)),
        OP_ENV_OVERRIDE => Ok(ModifierOp::EnvOverride(decode_env_override(r)?)),
        OP_CUSTOM_PAINT => {
            let spec = match r.u8()? {
                0 => {
                    let count = r.read_count(1, "custom_paint.items")?;
                    let mut items = capped_vec(count);
                    for _ in 0..count {
                        items.push(decode_scene_item(r)?);
                    }
                    CustomPaintSpec::Static(items)
                }
                1 => CustomPaintSpec::DynamicRef(CallbackId(r.u32()?)),
                b => return Err(invalid_ir(format!("invalid CustomPaintSpec tag {b}"))),
            };
            Ok(ModifierOp::CustomPaint(spec))
        }
        tag => Err(invalid_ir(format!("unknown ModifierOp tag 0x{tag:02X}"))),
    }
}

/// 将 [`UiCommand`] 批次编码为确定性小端 `FUIC` v2 字节帧。
pub fn encode_batch(cmds: &[UiCommand]) -> Result<Vec<u8>, FormaError> {
    let mut w = WireWriter::with_header(FUIC_MAGIC, FUIC_VERSION, FUIC_FLAGS_DEFAULT, cmds.len())?;
    for cmd in cmds {
        match cmd {
            UiCommand::CreateNode { id, kind, key } => {
                w.u8(CMD_CREATE_NODE);
                w.u32(id.0);
                w.u8(encode_node_kind(*kind));
                w.opt(key.as_deref(), WireWriter::str)?;
            }
            UiCommand::SetModifiers { id, mode, ops } => {
                w.u8(CMD_SET_MODIFIERS);
                w.u32(id.0);
                w.u8(match mode {
                    ModifierMode::Replace => 0,
                    ModifierMode::Append => 1,
                });
                w.len_u32(ops.len(), "modifiers.ops")?;
                for op in ops {
                    encode_modifier_op(&mut w, op, 0)?;
                }
            }
            UiCommand::SetText {
                id,
                text,
                role_discriminant,
                multiline,
            } => {
                if usize::from(*role_discriminant) >= TEXT_ROLE_DISCRIMINANTS.len() {
                    return Err(invalid_ir(format!(
                        "invalid TextRole discriminant {role_discriminant}"
                    )));
                }
                w.u8(CMD_SET_TEXT);
                w.u32(id.0);
                w.str(text)?;
                w.u16(*role_discriminant);
                w.bool(*multiline);
            }
            UiCommand::InsertChild {
                parent,
                child,
                index,
            } => {
                w.u8(CMD_INSERT_CHILD);
                w.u32(parent.0);
                w.u32(child.0);
                w.opt_u32(*index);
            }
            UiCommand::RemoveSubtree { id } => {
                w.u8(CMD_REMOVE_SUBTREE);
                w.u32(id.0);
            }
            UiCommand::OverlayOp { id, op } => {
                w.u8(CMD_OVERLAY_OP);
                w.u32(id.0);
                match *op {
                    OverlayCommand::Open {
                        kind,
                        anchor,
                        dismiss_on_outside,
                        modal_scrim,
                    } => {
                        w.u8(0);
                        w.u8(encode_overlay_kind(kind));
                        w.opt_u32(anchor.map(|a| a.0));
                        w.bool(dismiss_on_outside);
                        w.bool(modal_scrim);
                    }
                    OverlayCommand::Close => w.u8(1),
                }
            }
            UiCommand::DragOp { id, op } => {
                w.u8(CMD_DRAG_OP);
                w.u32(id.0);
                match *op {
                    DragCommand::Begin {
                        pointer_x,
                        pointer_y,
                    } => {
                        w.u8(0);
                        w.finite_f32(pointer_x, "drag.pointer_x")?;
                        w.finite_f32(pointer_y, "drag.pointer_y")?;
                    }
                    DragCommand::Update { dx, dy } => {
                        w.u8(1);
                        w.finite_f32(dx, "drag.dx")?;
                        w.finite_f32(dy, "drag.dy")?;
                    }
                    DragCommand::End => w.u8(2),
                    DragCommand::Cancel => w.u8(3),
                }
            }
            UiCommand::SetEnv { id, overrides } => {
                w.u8(CMD_SET_ENV);
                w.u32(id.0);
                w.len_u32(overrides.len(), "env.overrides")?;
                for ov in overrides {
                    encode_env_override(&mut w, ov)?;
                }
            }
            UiCommand::BindCommand { id, command, event } => {
                w.u8(CMD_BIND_COMMAND);
                w.u32(id.0);
                w.u64(command.0);
                w.u8(encode_callback_event(*event));
            }
            UiCommand::Commit { root } => {
                w.u8(CMD_COMMIT);
                w.u32(root.0);
            }
        }
    }
    Ok(w.buf)
}

/// 从确定性小端 `FUIC` v2 字节帧解码命令批次(严格拒绝 v1 与任何畸形/尾随字节)。
pub fn decode_batch(bytes: &[u8]) -> Result<Vec<UiCommand>, FormaError> {
    let mut r = WireReader::new(bytes);
    let count = r.read_header(
        FUIC_MAGIC,
        FUIC_VERSION,
        FUIC_FLAGS_DEFAULT,
        MIN_CMD_BYTES,
        "FUIC v2",
    )?;
    let mut cmds = capped_vec(count);
    for _ in 0..count {
        let cmd = match r.u8()? {
            CMD_CREATE_NODE => UiCommand::CreateNode {
                id: CommandNodeId(r.u32()?),
                kind: decode_node_kind(r.u8()?)?,
                key: r.opt(WireReader::str)?,
            },
            CMD_SET_MODIFIERS => {
                let id = CommandNodeId(r.u32()?);
                let mode = match r.u8()? {
                    0 => ModifierMode::Replace,
                    1 => ModifierMode::Append,
                    b => return Err(invalid_ir(format!("invalid ModifierMode byte {b}"))),
                };
                let op_count = r.read_count(MIN_MODIFIER_OP_BYTES, "modifiers.ops")?;
                let mut ops = capped_vec(op_count);
                for _ in 0..op_count {
                    ops.push(decode_modifier_op(&mut r, 0)?);
                }
                UiCommand::SetModifiers { id, mode, ops }
            }
            CMD_SET_TEXT => {
                let id = CommandNodeId(r.u32()?);
                let text = r.str()?;
                let role_discriminant = r.u16()?;
                if usize::from(role_discriminant) >= TEXT_ROLE_DISCRIMINANTS.len() {
                    return Err(invalid_ir(format!(
                        "invalid TextRole discriminant {role_discriminant}"
                    )));
                }
                let multiline = r.bool()?;
                UiCommand::SetText {
                    id,
                    text,
                    role_discriminant,
                    multiline,
                }
            }
            CMD_INSERT_CHILD => UiCommand::InsertChild {
                parent: CommandNodeId(r.u32()?),
                child: CommandNodeId(r.u32()?),
                index: r.opt(WireReader::u32)?,
            },
            CMD_REMOVE_SUBTREE => UiCommand::RemoveSubtree {
                id: CommandNodeId(r.u32()?),
            },
            CMD_OVERLAY_OP => {
                let id = CommandNodeId(r.u32()?);
                let op = match r.u8()? {
                    0 => OverlayCommand::Open {
                        kind: decode_overlay_kind(r.u8()?)?,
                        anchor: r.opt(|r| Ok(CommandNodeId(r.u32()?)))?,
                        dismiss_on_outside: r.bool()?,
                        modal_scrim: r.bool()?,
                    },
                    1 => OverlayCommand::Close,
                    b => return Err(invalid_ir(format!("invalid OverlayCommand tag {b}"))),
                };
                UiCommand::OverlayOp { id, op }
            }
            CMD_DRAG_OP => {
                let id = CommandNodeId(r.u32()?);
                let op = match r.u8()? {
                    0 => DragCommand::Begin {
                        pointer_x: r.finite_f32("drag.pointer_x")?,
                        pointer_y: r.finite_f32("drag.pointer_y")?,
                    },
                    1 => DragCommand::Update {
                        dx: r.finite_f32("drag.dx")?,
                        dy: r.finite_f32("drag.dy")?,
                    },
                    2 => DragCommand::End,
                    3 => DragCommand::Cancel,
                    b => return Err(invalid_ir(format!("invalid DragCommand tag {b}"))),
                };
                UiCommand::DragOp { id, op }
            }
            CMD_SET_ENV => {
                let id = CommandNodeId(r.u32()?);
                let ov_count = r.read_count(2, "env.overrides")?;
                let mut overrides = capped_vec(ov_count);
                for _ in 0..ov_count {
                    overrides.push(decode_env_override(&mut r)?);
                }
                UiCommand::SetEnv { id, overrides }
            }
            CMD_BIND_COMMAND => UiCommand::BindCommand {
                id: CommandNodeId(r.u32()?),
                command: CommandId(r.u64()?),
                event: decode_callback_event(r.u8()?)?,
            },
            CMD_COMMIT => UiCommand::Commit {
                root: CommandNodeId(r.u32()?),
            },
            tag => return Err(invalid_ir(format!("unknown UiCommand tag 0x{tag:02X}"))),
        };
        cmds.push(cmd);
    }
    r.finish("FUIC v2")?;
    Ok(cmds)
}

/// 将 [`UiEvent`] 批次编码为确定性小端 `FUEV` v2 字节帧。
pub fn encode_events(events: &[UiEvent]) -> Result<Vec<u8>, FormaError> {
    let mut w =
        WireWriter::with_header(FUEV_MAGIC, FUEV_VERSION, FUEV_FLAGS_DEFAULT, events.len())?;
    for event in events {
        match event {
            UiEvent::Command(id) => {
                w.u8(EVT_COMMAND);
                w.u64(id.0);
            }
            UiEvent::Callback(id) => {
                w.u8(EVT_CALLBACK);
                w.u32(id.0);
            }
            UiEvent::Drag {
                node,
                phase,
                dx,
                dy,
            } => {
                if *phase > 3 {
                    return Err(invalid_ir(format!("invalid Drag event phase {phase}")));
                }
                w.u8(EVT_DRAG);
                w.u32(node.0);
                w.u8(*phase);
                w.finite_f32(*dx, "drag.event.dx")?;
                w.finite_f32(*dy, "drag.event.dy")?;
            }
            UiEvent::OverlayClosed(id) => {
                w.u8(EVT_OVERLAY_CLOSED);
                w.u32(id.0);
            }
            UiEvent::KeyShortcut(id) => {
                w.u8(EVT_KEY_SHORTCUT);
                w.u64(id.0);
            }
        }
    }
    Ok(w.buf)
}

/// 从确定性小端 `FUEV` v2 字节帧解码宿主事件批次。
pub fn decode_events(bytes: &[u8]) -> Result<Vec<UiEvent>, FormaError> {
    let mut r = WireReader::new(bytes);
    let count = r.read_header(
        FUEV_MAGIC,
        FUEV_VERSION,
        FUEV_FLAGS_DEFAULT,
        MIN_EVT_BYTES,
        "FUEV v2",
    )?;
    let mut events = capped_vec(count);
    for _ in 0..count {
        let ev = match r.u8()? {
            EVT_COMMAND => UiEvent::Command(CommandId(r.u64()?)),
            EVT_CALLBACK => UiEvent::Callback(CallbackId(r.u32()?)),
            EVT_DRAG => {
                let node = CommandNodeId(r.u32()?);
                let phase = r.u8()?;
                if phase > 3 {
                    return Err(invalid_ir(format!("invalid Drag event phase {phase}")));
                }
                let dx = r.finite_f32("drag.event.dx")?;
                let dy = r.finite_f32("drag.event.dy")?;
                UiEvent::Drag {
                    node,
                    phase,
                    dx,
                    dy,
                }
            }
            EVT_OVERLAY_CLOSED => UiEvent::OverlayClosed(CommandNodeId(r.u32()?)),
            EVT_KEY_SHORTCUT => UiEvent::KeyShortcut(CommandId(r.u64()?)),
            tag => return Err(invalid_ir(format!("unknown UiEvent tag 0x{tag:02X}"))),
        };
        events.push(ev);
    }
    r.finish("FUEV v2")?;
    Ok(events)
}

// ── 辅助映射函数 ─────────────────────────────────────────────────────────────
fn text_role_metrics(role_discriminant: u16) -> Result<(f32, u16), FormaError> {
    match role_discriminant {
        0 => Ok((32.0, 700)), // Display
        1 => Ok((24.0, 600)), // Headline
        2 => Ok((20.0, 600)), // Title
        3 => Ok((14.0, 400)), // Body
        4 => Ok((13.0, 500)), // Label
        5 => Ok((12.0, 400)), // Caption
        6 => Ok((13.0, 400)), // Mono
        _ => Err(invalid_ir(format!(
            "invalid TextRole discriminant {role_discriminant}"
        ))),
    }
}

fn size_spec_to_dimension(spec: SizeSpec) -> Dimension {
    match spec {
        SizeSpec::Fixed(v) => Dimension::length(v),
        SizeSpec::Percent(v) => Dimension::percent(v),
        SizeSpec::Auto => Dimension::auto(),
    }
}

fn callback_event_to_engine_event(event: CallbackEvent) -> Option<EventType> {
    match event {
        CallbackEvent::Click => Some(EventType::Click),
        CallbackEvent::Input => Some(EventType::Input),
        // Events without a 1:1 `forma_kernel::EventType` variant must not be silently aliased
        // to `Click`/`Input`/`PointerMove` (which fires bogus callbacks on unrelated input).
        CallbackEvent::DoubleClick
        | CallbackEvent::LongPress
        | CallbackEvent::Submit
        | CallbackEvent::HoverEnter
        | CallbackEvent::HoverLeave
        | CallbackEvent::Drag
        | CallbackEvent::Focus
        | CallbackEvent::Blur => None,
    }
}

fn map_layout_align(a: LayoutAlign) -> AlignItems {
    match a {
        LayoutAlign::Stretch => AlignItems::Stretch,
        LayoutAlign::Start => AlignItems::Start,
        LayoutAlign::Center => AlignItems::Center,
        LayoutAlign::End => AlignItems::End,
    }
}

#[inline]
const fn pack_node_ord(id: NodeId) -> u64 {
    ((id.index as u64) << 32) | (id.generation as u64)
}

#[inline(never)]
fn find_u32_key(keys: &[u32], key: u32) -> Result<usize, usize> {
    keys.binary_search(&key)
}

#[inline(never)]
fn find_u64_key(keys: &[u64], key: u64) -> Result<usize, usize> {
    keys.binary_search(&key)
}

#[derive(Clone, Debug, Default)]
struct U32Set(Vec<u32>);

impl U32Set {
    fn from_sorted_slice(keys: &[u32]) -> Self {
        Self(keys.to_vec())
    }

    fn contains(&self, key: u32) -> bool {
        find_u32_key(&self.0, key).is_ok()
    }

    fn insert(&mut self, key: u32) -> bool {
        match find_u32_key(&self.0, key) {
            Ok(_) => false,
            Err(idx) => {
                self.0.insert(idx, key);
                true
            }
        }
    }

    fn remove(&mut self, key: u32) -> bool {
        match find_u32_key(&self.0, key) {
            Ok(idx) => {
                self.0.remove(idx);
                true
            }
            Err(_) => false,
        }
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

#[derive(Clone, Debug)]
struct U32Map<V> {
    keys: Vec<u32>,
    vals: Vec<V>,
}

impl<V> Default for U32Map<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> U32Map<V> {
    fn new() -> Self {
        Self {
            keys: Vec::new(),
            vals: Vec::new(),
        }
    }

    fn len(&self) -> usize {
        self.keys.len()
    }

    fn keys(&self) -> &[u32] {
        &self.keys
    }

    fn contains_key(&self, key: u32) -> bool {
        find_u32_key(&self.keys, key).is_ok()
    }

    fn get(&self, key: u32) -> Option<&V> {
        let idx = find_u32_key(&self.keys, key).ok()?;
        self.vals.get(idx)
    }

    fn get_mut(&mut self, key: u32) -> Option<&mut V> {
        let idx = find_u32_key(&self.keys, key).ok()?;
        self.vals.get_mut(idx)
    }

    fn insert(&mut self, key: u32, val: V) -> Option<V> {
        match find_u32_key(&self.keys, key) {
            Ok(idx) => Some(core::mem::replace(&mut self.vals[idx], val)),
            Err(idx) => {
                self.keys.insert(idx, key);
                self.vals.insert(idx, val);
                None
            }
        }
    }

    fn remove(&mut self, key: u32) -> Option<V> {
        let idx = find_u32_key(&self.keys, key).ok()?;
        self.keys.remove(idx);
        Some(self.vals.remove(idx))
    }

    fn get_or_insert_default(&mut self, key: u32) -> &mut V
    where
        V: Default,
    {
        let idx = match find_u32_key(&self.keys, key) {
            Ok(idx) => idx,
            Err(idx) => {
                self.keys.insert(idx, key);
                self.vals.insert(idx, V::default());
                idx
            }
        };
        &mut self.vals[idx]
    }
}

#[derive(Clone, Debug)]
struct U64Map<V> {
    keys: Vec<u64>,
    vals: Vec<V>,
}

impl<V> U64Map<V> {
    fn new() -> Self {
        Self {
            keys: Vec::new(),
            vals: Vec::new(),
        }
    }

    fn contains_key(&self, key: u64) -> bool {
        find_u64_key(&self.keys, key).is_ok()
    }

    fn insert(&mut self, key: u64, val: V) {
        match find_u64_key(&self.keys, key) {
            Ok(idx) => {
                self.vals[idx] = val;
            }
            Err(idx) => {
                self.keys.insert(idx, key);
                self.vals.insert(idx, val);
            }
        }
    }
}

fn check_dynamic_paint_callbacks(
    ops: &[ModifierOp],
    callbacks: &U32Map<CustomPaintFn>,
) -> Result<(), FormaError> {
    for op in ops {
        match op {
            ModifierOp::CustomPaint(CustomPaintSpec::DynamicRef(cb_id)) => {
                if !callbacks.contains_key(cb_id.0) {
                    return Err(invalid_ir(format!(
                        "unbound CustomPaintSpec::DynamicRef({})",
                        cb_id.0
                    )));
                }
            }
            ModifierOp::WhenState { ops: inner, .. } => {
                check_dynamic_paint_callbacks(inner, callbacks)?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
enum GestureDispatchEntry {
    Drag {
        command: Option<CommandId>,
        callback: Option<CallbackId>,
    },
    Gesture {
        kind: GestureKind,
        callback: CallbackId,
    },
}

fn snapshot_node_table<T: Clone>(table: &NodeTable<T>) -> Vec<(NodeId, T)> {
    let mut out = Vec::new();
    table.for_each(|node, val| {
        out.push((node, val.clone()));
    });
    out
}

fn restore_node_table<T>(entries: Vec<(NodeId, T)>) -> NodeTable<T> {
    let mut table = NodeTable::new();
    for (node, val) in entries {
        table.insert(node, val);
    }
    table
}

fn gesture_phase_byte(phase: GesturePhase) -> u8 {
    match phase {
        GesturePhase::Began => 0,
        GesturePhase::Changed => 1,
        GesturePhase::Ended => 2,
        GesturePhase::Cancelled => 3,
    }
}

enum DeferredCommitOp {
    RemoveSubtree(NodeId),
    RemoveListener(ListenerId),
    CancelPointer(u32),
    DragFeed {
        pointer_id: u32,
        event_type: EventType,
        node: NodeId,
        at: Point<f32>,
        now_ns: u64,
    },
}

#[derive(Default)]
struct RollbackLog {
    deferred_ops: Vec<DeferredCommitOp>,
    added_listeners: Vec<ListenerId>,
}

/// Result summary returned by [`UiCommandExecutor::apply_bytes_rollback_safe`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FuicReloadReport {
    /// Committed root command node ID.
    pub root: CommandNodeId,
    /// Number of commands decoded and committed in this `.fuic` batch.
    pub commands_applied: usize,
    /// Active node count tracked by the executor after commit.
    pub node_count: usize,
}

/// `FUIC` v2 命令执行器(仅对活跃 `NodeId` 使用 `NodeTable`,绝不引入 `BTreeMap<NodeId, _>`)。
pub struct UiCommandExecutor {
    id_to_node: U32Map<NodeId>,
    node_to_id: NodeTable<CommandNodeId>,
    node_kinds: U32Map<NodeKind>,
    listeners: NodeTable<Vec<ListenerId>>,
    gesture_dispatch: NodeTable<Vec<GestureDispatchEntry>>,
    hit_slop: NodeTable<Insets>,
    unapplied_modifiers: NodeTable<Vec<&'static str>>,
    env_scopes: NodeTable<Vec<EnvOverride>>,
    command_bindings: NodeTable<Vec<(CommandId, CallbackEvent)>>,
    custom_paint_callbacks: U32Map<CustomPaintFn>,
    active_drags: U32Map<(f32, f32, f32, f32)>,
    pending_events: Rc<RefCell<Vec<UiEvent>>>,
    last_root: Option<CommandNodeId>,
    next_drag_ns: u64,
    max_nodes: Option<usize>,
}

impl Default for UiCommandExecutor {
    fn default() -> Self {
        Self::new()
    }
}

/// 预检完成并折叠好的单条命令(借用原始命令批次,避免二次折叠与重复克隆)。
enum ValidatedCommand<'a> {
    CreateNode {
        id: CommandNodeId,
        kind: NodeKind,
    },
    SetModifiers {
        id: CommandNodeId,
        mode: ModifierMode,
        folded: Box<FoldedNode>,
        opacity_explicit: bool,
        existed_before: bool,
    },
    SetText {
        id: CommandNodeId,
        text: &'a str,
        font_size: f32,
        weight: u16,
        multiline: bool,
    },
    InsertChild {
        parent: CommandNodeId,
        child: CommandNodeId,
        pos: InsertPos,
    },
    RemoveSubtree {
        id: CommandNodeId,
    },
    OverlayOp {
        id: CommandNodeId,
        op: OverlayCommand,
    },
    DragOp {
        id: CommandNodeId,
        op: DragCommand,
    },
    SetEnv {
        id: CommandNodeId,
        overrides: &'a [EnvOverride],
    },
    BindCommand {
        id: CommandNodeId,
        command: CommandId,
        event: CallbackEvent,
    },
    Commit {
        root: CommandNodeId,
    },
}

impl UiCommandExecutor {
    /// 创建空的 `FUIC` v2 命令执行器。
    #[must_use]
    pub fn new() -> Self {
        Self {
            id_to_node: U32Map::new(),
            node_to_id: NodeTable::new(),
            node_kinds: U32Map::new(),
            listeners: NodeTable::new(),
            gesture_dispatch: NodeTable::new(),
            hit_slop: NodeTable::new(),
            unapplied_modifiers: NodeTable::new(),
            env_scopes: NodeTable::new(),
            command_bindings: NodeTable::new(),
            custom_paint_callbacks: U32Map::new(),
            active_drags: U32Map::new(),
            pending_events: Rc::new(RefCell::new(Vec::new())),
            last_root: None,
            next_drag_ns: DRAG_NS_STEP,
            max_nodes: None,
        }
    }

    /// 创建带节点数上限守卫的 `FUIC` v2 命令执行器。
    #[must_use]
    pub fn with_max_nodes(max_nodes: usize) -> Self {
        let mut exec = Self::new();
        exec.max_nodes = Some(max_nodes);
        exec
    }

    /// 当前执行器持有的活跃节点数量。
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.id_to_node.len()
    }

    /// 当前执行器挂接的监听器句柄总数。
    #[must_use]
    pub fn listener_count(&self) -> usize {
        let mut total = 0usize;
        self.listeners.for_each(|_, ids| total += ids.len());
        total
    }

    /// 注册宿主动态自定义绘制回调(`CustomPaintSpec::DynamicRef` 引用键)。
    pub fn register_custom_paint_callback(&mut self, id: CallbackId, cb: CustomPaintFn) {
        self.custom_paint_callbacks.insert(id.0, cb);
    }

    /// 查询客户端 [`CommandNodeId`] 对应的活跃内核 [`NodeId`]。
    #[must_use]
    pub fn node_id(&self, cmd_id: CommandNodeId) -> Option<NodeId> {
        self.id_to_node.get(cmd_id.0).copied()
    }

    /// 反向查询活跃内核 [`NodeId`] 对应的客户端 [`CommandNodeId`]。
    #[must_use]
    pub fn command_id_of(&self, node: NodeId) -> Option<CommandNodeId> {
        self.node_to_id.get(node).copied()
    }

    /// 查询最近一次成功提交的根节点 [`CommandNodeId`]。
    #[must_use]
    pub fn root_command_id(&self) -> Option<CommandNodeId> {
        self.last_root
    }

    /// 将 `FrameEngine` 产出的手势结果路由为待发的 [`UiEvent`]。
    pub fn dispatch_gesture_outcomes(&mut self, outcomes: &[GestureOutcome]) {
        for outcome in outcomes {
            let node = match outcome {
                GestureOutcome::Tap { node, .. }
                | GestureOutcome::DoubleTap { node, .. }
                | GestureOutcome::LongPress { node, .. }
                | GestureOutcome::Drag { node, .. }
                | GestureOutcome::Pinch { node, .. }
                | GestureOutcome::Pan { node, .. }
                | GestureOutcome::EdgeSwipe { node, .. } => *node,
            };
            let Some(entries) = self.gesture_dispatch.get(node) else {
                continue;
            };
            let cmd_id = self.node_to_id.get(node).copied();
            let mut emitted_drag = false;
            let mut events = self.pending_events.borrow_mut();
            for entry in entries {
                match (entry, outcome) {
                    (
                        GestureDispatchEntry::Drag { command, callback },
                        GestureOutcome::Drag { phase, delta, .. },
                    ) => {
                        if let Some(cmd) = command {
                            events.push(UiEvent::Command(*cmd));
                        }
                        if let Some(cb) = callback {
                            events.push(UiEvent::Callback(*cb));
                        }
                        if !emitted_drag && let Some(node_id) = cmd_id {
                            events.push(UiEvent::Drag {
                                node: node_id,
                                phase: gesture_phase_byte(*phase),
                                dx: delta.x,
                                dy: delta.y,
                            });
                            emitted_drag = true;
                        }
                    }
                    (
                        GestureDispatchEntry::Gesture {
                            kind: GestureKind::Tap,
                            callback,
                        },
                        GestureOutcome::Tap { .. },
                    )
                    | (
                        GestureDispatchEntry::Gesture {
                            kind: GestureKind::DoubleTap,
                            callback,
                        },
                        GestureOutcome::DoubleTap { .. },
                    )
                    | (
                        GestureDispatchEntry::Gesture {
                            kind: GestureKind::LongPress,
                            callback,
                        },
                        GestureOutcome::LongPress { .. },
                    )
                    | (
                        GestureDispatchEntry::Gesture {
                            kind: GestureKind::Pinch,
                            callback,
                        },
                        GestureOutcome::Pinch { .. },
                    )
                    | (
                        GestureDispatchEntry::Gesture {
                            kind: GestureKind::Pan,
                            callback,
                        },
                        GestureOutcome::Pan { .. },
                    ) => {
                        events.push(UiEvent::Callback(*callback));
                    }
                    (
                        GestureDispatchEntry::Gesture {
                            kind: GestureKind::Drag { .. },
                            callback,
                        },
                        GestureOutcome::Drag { phase, delta, .. },
                    ) => {
                        events.push(UiEvent::Callback(*callback));
                        if !emitted_drag && let Some(node_id) = cmd_id {
                            events.push(UiEvent::Drag {
                                node: node_id,
                                phase: gesture_phase_byte(*phase),
                                dx: delta.x,
                                dy: delta.y,
                            });
                            emitted_drag = true;
                        }
                    }
                    (
                        GestureDispatchEntry::Gesture {
                            kind: GestureKind::EdgeSwipe { edge: expected, .. },
                            callback,
                        },
                        GestureOutcome::EdgeSwipe { edge, .. },
                    ) if expected == edge => {
                        events.push(UiEvent::Callback(*callback));
                    }
                    _ => {}
                }
            }
        }
    }

    /// 查询节点的环境覆盖快照。
    #[must_use]
    pub fn env_overrides(&self, cmd_id: CommandNodeId) -> Option<Vec<EnvOverride>> {
        let node = self.node_id(cmd_id)?;
        self.env_scopes.get(node).cloned()
    }

    /// 返回节点最近一次应用时因 `FrameEngine` 尚无对应后端存储而未生效的修饰字段名列表。
    #[must_use]
    pub fn unapplied_modifiers(&self, node: NodeId) -> &[&'static str] {
        self.unapplied_modifiers
            .get(node)
            .map_or(&[], Vec::as_slice)
    }

    /// 计算强制满足 `EI-01` 最小点击目标下限的有效命中矩形:
    /// `max(rect_dim + slop, min_hit_floor_px)`(中心对齐补齐)。
    #[must_use]
    pub fn effective_hit_rect(&self, engine: &FrameEngine, cmd_id: CommandNodeId) -> Option<Rect> {
        let node = self.node_id(cmd_id)?;
        let rect = engine.world_rect(node)?;
        let slop = self
            .hit_slop
            .get(node)
            .copied()
            .unwrap_or_else(Insets::zero);
        let floor = engine.adaptive_environment().primary_pointer.min_hit_px();
        let expanded_w = rect.width + slop.left + slop.right;
        let expanded_h = rect.height + slop.top + slop.bottom;
        let target_w = expanded_w.max(floor);
        let target_h = expanded_h.max(floor);
        let extra_x = (target_w - expanded_w) / 2.0;
        let extra_y = (target_h - expanded_h) / 2.0;
        Some(Rect {
            x: rect.x - slop.left - extra_x,
            y: rect.y - slop.top - extra_y,
            width: target_w,
            height: target_h,
        })
    }

    /// 取走自上次调用以来记录的全部 [`UiEvent`]。
    pub fn drain_events(&mut self) -> Vec<UiEvent> {
        std::mem::take(&mut *self.pending_events.borrow_mut())
    }

    /// 取走全部待发事件并编码为 `FUEV` v2 字节帧。
    pub fn drain_events_bytes(&mut self) -> Result<Vec<u8>, FormaError> {
        let events = self.drain_events();
        encode_events(&events)
    }

    /// 解码 `FUIC` v2 字节帧并原子预检执行。
    pub fn apply_bytes(
        &mut self,
        engine: &mut FrameEngine,
        bytes: &[u8],
    ) -> Result<CommandNodeId, FormaError> {
        let cmds = decode_batch(bytes)?;
        self.apply_batch(engine, &cmds)
    }

    /// Atomically decode and apply a `.fuic` v2 batch while rolling back executor and engine
    /// mutations on any decode, validation, or post-validation mid-commit failure (`SPEC-V5-06-R4`).
    ///
    /// # Errors
    /// Returns [`FormaError`] after restoring the pre-reload state on failure.
    pub fn apply_bytes_rollback_safe(
        &mut self,
        engine: &mut FrameEngine,
        bytes: &[u8],
    ) -> Result<FuicReloadReport, FormaError> {
        self.apply_bytes_rollback_safe_inner(engine, bytes, None)
    }

    fn apply_bytes_rollback_safe_inner(
        &mut self,
        engine: &mut FrameEngine,
        bytes: &[u8],
        fail_after_cmd: Option<usize>,
    ) -> Result<FuicReloadReport, FormaError> {
        let cmds = decode_batch(bytes)?;
        let validated = self.validate_and_fold_batch(engine, &cmds)?;
        let engine_checkpoint = engine.capture_rollback_checkpoint();
        let prev_id_to_node = self.id_to_node.clone();
        let prev_node_to_id = snapshot_node_table(&self.node_to_id);
        let prev_node_kinds = self.node_kinds.clone();
        let prev_active_drags = self.active_drags.clone();
        let prev_last_root = self.last_root;
        let prev_next_drag_ns = self.next_drag_ns;
        let prev_pending_events = self.pending_events.borrow().clone();
        let prev_hit_slop = snapshot_node_table(&self.hit_slop);
        let prev_unapplied = snapshot_node_table(&self.unapplied_modifiers);
        let prev_env_scopes = snapshot_node_table(&self.env_scopes);
        let prev_command_bindings = snapshot_node_table(&self.command_bindings);
        let prev_gesture_dispatch = snapshot_node_table(&self.gesture_dispatch);
        let prev_listeners = snapshot_node_table(&self.listeners);

        let mut created_nodes: Vec<NodeId> = Vec::new();
        let mut node_snapshots: U64Map<(NodeId, crate::engine::NodeUndoSnapshot)> = U64Map::new();
        let mut original_children: NodeTable<Vec<NodeId>> = NodeTable::new();
        let mut rollback_log = RollbackLog::default();
        let record_parent_children =
            |engine: &FrameEngine,
             parent: NodeId,
             created: &[NodeId],
             table: &mut NodeTable<Vec<NodeId>>| {
                if !created.contains(&parent)
                    && table.get(parent).is_none()
                    && let Ok(children) = engine.tree().children(parent)
                {
                    table.insert(parent, children);
                }
            };
        let capture =
            |engine: &FrameEngine,
             id: CommandNodeId,
             id_map: &U32Map<NodeId>,
             created: &[NodeId],
             snaps: &mut U64Map<(NodeId, crate::engine::NodeUndoSnapshot)>| {
                if let Some(&node) = id_map.get(id.0)
                    && !created.contains(&node)
                    && !snaps.contains_key(pack_node_ord(node))
                    && let Some(snap) = engine.snapshot_node_for_rollback(node)
                {
                    snaps.insert(pack_node_ord(node), (node, snap));
                }
            };

        let fallback_root = self.last_root;
        let mut committed_root: Option<CommandNodeId> = None;
        let commands_applied = validated.len();

        let commit_res: Result<CommandNodeId, FormaError> = (|| {
            for (idx, cmd) in validated.into_iter().enumerate() {
                if fail_after_cmd == Some(idx) {
                    return Err(invalid_ir("injected post-validation failure"));
                }
                match cmd {
                    ValidatedCommand::CreateNode { id, kind } => {
                        let node = engine.try_create_node()?;
                        created_nodes.push(node);
                        self.id_to_node.insert(id.0, node);
                        self.node_to_id.insert(node, id);
                        self.node_kinds.insert(id.0, kind);
                    }
                    ValidatedCommand::SetModifiers {
                        id,
                        mode,
                        folded,
                        opacity_explicit,
                        existed_before,
                    } => {
                        capture(
                            engine,
                            id,
                            &self.id_to_node,
                            &created_nodes,
                            &mut node_snapshots,
                        );
                        let node = self.require_node(id)?;
                        self.apply_folded_modifiers(
                            engine,
                            node,
                            mode,
                            *folded,
                            opacity_explicit,
                            existed_before,
                            Some(&mut rollback_log),
                        )?;
                    }
                    ValidatedCommand::SetText {
                        id,
                        text,
                        font_size,
                        weight,
                        multiline,
                    } => {
                        capture(
                            engine,
                            id,
                            &self.id_to_node,
                            &created_nodes,
                            &mut node_snapshots,
                        );
                        let node = self.require_node(id)?;
                        engine.set_leaf_text(node, text, font_size, weight, None);
                        engine.set_leaf_multiline(node, multiline);
                    }
                    ValidatedCommand::InsertChild { parent, child, pos } => {
                        let parent_node = self.require_node(parent)?;
                        let child_node = self.require_node(child)?;
                        if let Ok(Some(old_parent)) = engine.tree().parent(child_node) {
                            record_parent_children(
                                engine,
                                old_parent,
                                &created_nodes,
                                &mut original_children,
                            );
                        }
                        record_parent_children(
                            engine,
                            parent_node,
                            &created_nodes,
                            &mut original_children,
                        );
                        capture(
                            engine,
                            child,
                            &self.id_to_node,
                            &created_nodes,
                            &mut node_snapshots,
                        );
                        engine.insert_child(parent_node, child_node, pos)?;
                    }
                    ValidatedCommand::RemoveSubtree { id } => {
                        let node = self.require_node(id)?;
                        if let Ok(Some(old_parent)) = engine.tree().parent(node) {
                            record_parent_children(
                                engine,
                                old_parent,
                                &created_nodes,
                                &mut original_children,
                            );
                        }
                        // Detach now and unmount only on commit so rollback restores live subtrees intact.
                        engine.detach_node(node)?;
                        self.remove_subtree_state(engine, node, Some(&mut rollback_log))?;
                        rollback_log
                            .deferred_ops
                            .push(DeferredCommitOp::RemoveSubtree(node));
                    }
                    ValidatedCommand::OverlayOp { id, op } => {
                        let node = self.require_node(id)?;
                        match op {
                            OverlayCommand::Open {
                                kind,
                                anchor,
                                dismiss_on_outside,
                                modal_scrim,
                            } => {
                                let anchor_node = match anchor {
                                    Some(a) => Some(self.require_node(a)?),
                                    None => None,
                                };
                                engine.push_overlay(OverlayEntry {
                                    node,
                                    kind,
                                    anchor: anchor_node,
                                    dismiss_on_outside,
                                    modal_scrim,
                                })?;
                            }
                            OverlayCommand::Close => {
                                if self.close_overlay_node(engine, node)? {
                                    self.pending_events
                                        .borrow_mut()
                                        .push(UiEvent::OverlayClosed(id));
                                }
                            }
                        }
                    }
                    ValidatedCommand::DragOp { id, op } => {
                        let node = self.require_node(id)?;
                        let now_ns = self.next_drag_ns;
                        self.next_drag_ns = self.next_drag_ns.saturating_add(DRAG_NS_STEP);
                        match op {
                            DragCommand::Begin {
                                pointer_x,
                                pointer_y,
                            } => {
                                self.active_drags
                                    .insert(id.0, (pointer_x, pointer_y, 0.0, 0.0));
                                rollback_log.deferred_ops.push(DeferredCommitOp::DragFeed {
                                    pointer_id: id.0,
                                    event_type: EventType::PointerDown,
                                    node,
                                    at: Point {
                                        x: pointer_x,
                                        y: pointer_y,
                                    },
                                    now_ns,
                                });
                                self.pending_events.borrow_mut().push(UiEvent::Drag {
                                    node: id,
                                    phase: 0,
                                    dx: 0.0,
                                    dy: 0.0,
                                });
                            }
                            DragCommand::Update { dx, dy } => {
                                let entry = self.active_drags.get_mut(id.0).ok_or_else(|| {
                                    invalid_ir("DragOp::Update without active Begin")
                                })?;
                                entry.2 = dx;
                                entry.3 = dy;
                                let (start_x, start_y) = (entry.0, entry.1);
                                rollback_log.deferred_ops.push(DeferredCommitOp::DragFeed {
                                    pointer_id: id.0,
                                    event_type: EventType::PointerMove,
                                    node,
                                    at: Point {
                                        x: start_x + dx,
                                        y: start_y + dy,
                                    },
                                    now_ns,
                                });
                                self.pending_events.borrow_mut().push(UiEvent::Drag {
                                    node: id,
                                    phase: 1,
                                    dx,
                                    dy,
                                });
                            }
                            DragCommand::End => {
                                let (start_x, start_y, last_dx, last_dy) =
                                    self.active_drags.remove(id.0).ok_or_else(|| {
                                        invalid_ir("DragOp::End without active Begin")
                                    })?;
                                rollback_log.deferred_ops.push(DeferredCommitOp::DragFeed {
                                    pointer_id: id.0,
                                    event_type: EventType::PointerUp,
                                    node,
                                    at: Point {
                                        x: start_x + last_dx,
                                        y: start_y + last_dy,
                                    },
                                    now_ns,
                                });
                                self.pending_events.borrow_mut().push(UiEvent::Drag {
                                    node: id,
                                    phase: 2,
                                    dx: last_dx,
                                    dy: last_dy,
                                });
                            }
                            DragCommand::Cancel => {
                                self.active_drags.remove(id.0);
                                rollback_log
                                    .deferred_ops
                                    .push(DeferredCommitOp::CancelPointer(id.0));
                                self.pending_events.borrow_mut().push(UiEvent::Drag {
                                    node: id,
                                    phase: 3,
                                    dx: 0.0,
                                    dy: 0.0,
                                });
                            }
                        }
                    }
                    ValidatedCommand::SetEnv { id, overrides } => {
                        let node = self.require_node(id)?;
                        self.env_scopes.insert(node, overrides.to_vec());
                    }
                    ValidatedCommand::BindCommand { id, command, event } => {
                        let node = self.require_node(id)?;
                        engine.bind_command_handler(node, command)?;
                        self.attach_command_listener(
                            engine,
                            node,
                            command,
                            event,
                            Some(&mut rollback_log),
                        )?;
                    }
                    ValidatedCommand::Commit { root } => {
                        engine.normalize_selections()?;
                        self.last_root = Some(root);
                        committed_root = Some(root);
                    }
                }
            }
            committed_root
                .or(self.last_root)
                .or(fallback_root)
                .ok_or_else(|| invalid_ir("FUIC v2 batch missing Commit command"))
        })();

        match commit_res {
            Ok(root) => {
                // Execute all deferred commit side effects in exact chronological command order.
                for op in rollback_log.deferred_ops {
                    match op {
                        DeferredCommitOp::RemoveSubtree(node) => {
                            let _ = engine.unmount_subtree(node);
                        }
                        DeferredCommitOp::RemoveListener(lid) => {
                            engine.remove_listener(lid);
                        }
                        DeferredCommitOp::CancelPointer(pointer_id) => {
                            engine.cancel_pointer_event(pointer_id);
                        }
                        DeferredCommitOp::DragFeed {
                            pointer_id,
                            event_type,
                            node,
                            at,
                            now_ns,
                        } => {
                            let _ = engine.feed_targeted_pointer_event(
                                pointer_id,
                                event_type,
                                Some(node),
                                at,
                                now_ns,
                            );
                        }
                    }
                }
                engine.commit_rollback_checkpoint(engine_checkpoint);
                Ok(FuicReloadReport {
                    root,
                    commands_applied,
                    node_count: self.id_to_node.len(),
                })
            }
            Err(err) => {
                // Detach reparented pre-existing children before unmounting created nodes so
                // live pre-reload subtrees are never recursively destroyed.
                engine.detach_non_created_children_before_unmount(&created_nodes);
                for node in created_nodes.into_iter().rev() {
                    let _ = engine.unmount_subtree(node);
                }
                // Restore per-node fields (and detach previously unparented nodes).
                for (node, snap) in node_snapshots.vals {
                    engine.restore_node_from_rollback(node, snap);
                }
                // Restore exact pre-batch child ordering for every mutated pre-existing parent.
                let mut orig_parents: Vec<(NodeId, Vec<NodeId>)> = Vec::new();
                original_children.for_each(|parent, kids| {
                    orig_parents.push((parent, kids.clone()));
                });
                for (parent, orig_kids) in orig_parents {
                    for (idx, child) in orig_kids.into_iter().enumerate() {
                        engine.reinsert_node(child, Some((parent, idx)));
                    }
                }
                engine.restore_rollback_checkpoint(engine_checkpoint);
                for lid in rollback_log.added_listeners {
                    engine.remove_listener(lid);
                }
                self.id_to_node = prev_id_to_node;
                self.node_to_id = restore_node_table(prev_node_to_id);
                self.node_kinds = prev_node_kinds;
                self.active_drags = prev_active_drags;
                self.last_root = prev_last_root;
                self.next_drag_ns = prev_next_drag_ns;
                *self.pending_events.borrow_mut() = prev_pending_events;
                self.hit_slop = restore_node_table(prev_hit_slop);
                self.unapplied_modifiers = restore_node_table(prev_unapplied);
                self.env_scopes = restore_node_table(prev_env_scopes);
                self.command_bindings = restore_node_table(prev_command_bindings);
                self.gesture_dispatch = restore_node_table(prev_gesture_dispatch);
                self.listeners = restore_node_table(prev_listeners);
                Err(err)
            }
        }
    }

    /// 在任何引擎变更前单趟预检并折算全部命令为 `Vec<ValidatedCommand>`,全部通过后执行。
    pub fn apply_batch(
        &mut self,
        engine: &mut FrameEngine,
        cmds: &[UiCommand],
    ) -> Result<CommandNodeId, FormaError> {
        let validated = self.validate_and_fold_batch(engine, cmds)?;

        let fallback_root = self.last_root;
        let mut committed_root: Option<CommandNodeId> = None;
        for cmd in validated {
            match cmd {
                ValidatedCommand::CreateNode { id, kind } => {
                    let node = engine.try_create_node()?;
                    self.id_to_node.insert(id.0, node);
                    self.node_to_id.insert(node, id);
                    self.node_kinds.insert(id.0, kind);
                }
                ValidatedCommand::SetModifiers {
                    id,
                    mode,
                    folded,
                    opacity_explicit,
                    existed_before,
                } => {
                    let node = self.require_node(id)?;
                    self.apply_folded_modifiers(
                        engine,
                        node,
                        mode,
                        *folded,
                        opacity_explicit,
                        existed_before,
                        None,
                    )?;
                }
                ValidatedCommand::SetText {
                    id,
                    text,
                    font_size,
                    weight,
                    multiline,
                } => {
                    let node = self.require_node(id)?;
                    engine.set_leaf_text(node, text, font_size, weight, None);
                    engine.set_leaf_multiline(node, multiline);
                }
                ValidatedCommand::InsertChild { parent, child, pos } => {
                    let parent_node = self.require_node(parent)?;
                    let child_node = self.require_node(child)?;
                    engine.insert_child(parent_node, child_node, pos)?;
                }
                ValidatedCommand::RemoveSubtree { id } => {
                    let node = self.require_node(id)?;
                    self.remove_subtree_state(engine, node, None)?;
                    engine.unmount_subtree(node)?;
                }
                ValidatedCommand::OverlayOp { id, op } => {
                    let node = self.require_node(id)?;
                    match op {
                        OverlayCommand::Open {
                            kind,
                            anchor,
                            dismiss_on_outside,
                            modal_scrim,
                        } => {
                            let anchor_node = match anchor {
                                Some(a) => Some(self.require_node(a)?),
                                None => None,
                            };
                            engine.push_overlay(OverlayEntry {
                                node,
                                kind,
                                anchor: anchor_node,
                                dismiss_on_outside,
                                modal_scrim,
                            })?;
                        }
                        OverlayCommand::Close => {
                            if self.close_overlay_node(engine, node)? {
                                self.pending_events
                                    .borrow_mut()
                                    .push(UiEvent::OverlayClosed(id));
                            }
                        }
                    }
                }
                ValidatedCommand::DragOp { id, op } => {
                    let node = self.require_node(id)?;
                    let now_ns = self.next_drag_ns;
                    self.next_drag_ns = self.next_drag_ns.saturating_add(DRAG_NS_STEP);
                    match op {
                        DragCommand::Begin {
                            pointer_x,
                            pointer_y,
                        } => {
                            self.active_drags
                                .insert(id.0, (pointer_x, pointer_y, 0.0, 0.0));
                            let _ = engine.feed_targeted_pointer_event(
                                id.0,
                                EventType::PointerDown,
                                Some(node),
                                Point {
                                    x: pointer_x,
                                    y: pointer_y,
                                },
                                now_ns,
                            );
                            self.pending_events.borrow_mut().push(UiEvent::Drag {
                                node: id,
                                phase: 0,
                                dx: 0.0,
                                dy: 0.0,
                            });
                        }
                        DragCommand::Update { dx, dy } => {
                            let entry = self
                                .active_drags
                                .get_mut(id.0)
                                .ok_or_else(|| invalid_ir("DragOp::Update without active Begin"))?;
                            entry.2 = dx;
                            entry.3 = dy;
                            let (start_x, start_y) = (entry.0, entry.1);
                            let _ = engine.feed_targeted_pointer_event(
                                id.0,
                                EventType::PointerMove,
                                Some(node),
                                Point {
                                    x: start_x + dx,
                                    y: start_y + dy,
                                },
                                now_ns,
                            );
                            self.pending_events.borrow_mut().push(UiEvent::Drag {
                                node: id,
                                phase: 1,
                                dx,
                                dy,
                            });
                        }
                        DragCommand::End => {
                            let (start_x, start_y, last_dx, last_dy) = self
                                .active_drags
                                .remove(id.0)
                                .ok_or_else(|| invalid_ir("DragOp::End without active Begin"))?;
                            let _ = engine.feed_targeted_pointer_event(
                                id.0,
                                EventType::PointerUp,
                                Some(node),
                                Point {
                                    x: start_x + last_dx,
                                    y: start_y + last_dy,
                                },
                                now_ns,
                            );
                            self.pending_events.borrow_mut().push(UiEvent::Drag {
                                node: id,
                                phase: 2,
                                dx: last_dx,
                                dy: last_dy,
                            });
                        }
                        DragCommand::Cancel => {
                            self.active_drags.remove(id.0);
                            engine.cancel_pointer_event(id.0);
                            self.pending_events.borrow_mut().push(UiEvent::Drag {
                                node: id,
                                phase: 3,
                                dx: 0.0,
                                dy: 0.0,
                            });
                        }
                    }
                }
                ValidatedCommand::SetEnv { id, overrides } => {
                    let node = self.require_node(id)?;
                    self.env_scopes.insert(node, overrides.to_vec());
                }
                ValidatedCommand::BindCommand { id, command, event } => {
                    let node = self.require_node(id)?;
                    engine.bind_command_handler(node, command)?;
                    self.attach_command_listener(engine, node, command, event, None)?;
                }
                ValidatedCommand::Commit { root } => {
                    engine.normalize_selections()?;
                    self.last_root = Some(root);
                    committed_root = Some(root);
                }
            }
        }

        committed_root
            .or(self.last_root)
            .or(fallback_root)
            .ok_or_else(|| invalid_ir("FUIC v2 batch missing Commit command"))
    }

    fn validate_and_fold_batch<'a>(
        &self,
        engine: &FrameEngine,
        cmds: &'a [UiCommand],
    ) -> Result<Vec<ValidatedCommand<'a>>, FormaError> {
        let has_guarded = cmds.iter().any(|cmd| {
            matches!(
                cmd,
                UiCommand::CreateNode { .. }
                    | UiCommand::SetModifiers { .. }
                    | UiCommand::SetText { .. }
                    | UiCommand::InsertChild { .. }
                    | UiCommand::RemoveSubtree { .. }
                    | UiCommand::OverlayOp { .. }
            )
        });
        if has_guarded {
            engine.check_tree_mutation()?;
        }

        let has_commit = cmds
            .iter()
            .any(|cmd| matches!(cmd, UiCommand::Commit { .. }));
        if !has_commit && self.last_root.is_none() {
            return Err(invalid_ir("FUIC v2 batch missing Commit command"));
        }

        let mut known = U32Set::from_sorted_slice(self.id_to_node.keys());
        let mut created_in_batch = U32Set::default();
        let mut active_drags = U32Set::from_sorted_slice(self.active_drags.keys());
        let mut ax_names: U32Map<String> = U32Map::new();
        let mut pending_roles: U32Map<Role> = U32Map::new();
        let mut pending_kinds: U32Map<NodeKind> = U32Map::new();
        let mut pending_children: U32Map<Vec<CommandNodeId>> = U32Map::new();
        let env = engine.adaptive_environment();
        let min_hit = env.primary_pointer.min_hit_px();
        let mut validated = Vec::with_capacity(cmds.len());

        for cmd in cmds {
            let entry = match cmd {
                UiCommand::CreateNode { id, kind, .. } => {
                    if known.contains(id.0) {
                        return Err(invalid_ir(format!("duplicate CommandNodeId {}", id.0)));
                    }
                    if let Some(limit) = self.max_nodes
                        && known.len() >= limit
                    {
                        return Err(invalid_ir(format!(
                            "max_nodes limit {limit} exceeded for CommandNodeId {}",
                            id.0
                        )));
                    }
                    known.insert(id.0);
                    created_in_batch.insert(id.0);
                    pending_kinds.insert(id.0, *kind);
                    // CreateNode.key is preserved in the wire IR; executor tracks identity by CommandNodeId.
                    ValidatedCommand::CreateNode {
                        id: *id,
                        kind: *kind,
                    }
                }
                UiCommand::SetModifiers { id, mode, ops } => {
                    if !known.contains(id.0) {
                        return Err(invalid_ir(format!("unknown CommandNodeId {}", id.0)));
                    }
                    check_dynamic_paint_callbacks(ops, &self.custom_paint_callbacks)?;
                    let check_node = self.id_to_node.get(id.0).copied().unwrap_or(NodeId {
                        index: id.0,
                        generation: 0,
                    });
                    let folded =
                        fold_modifier_ops(check_node, ops, [0.0; 4], min_hit, env.reduced_motion)?;
                    let effective_role = folded.ax_role.or_else(|| {
                        pending_roles.get(id.0).copied().or_else(|| {
                            self.id_to_node
                                .get(id.0)
                                .and_then(|&n| engine.ax().role(n).ok())
                        })
                    });
                    let effective_name = folded.ax_name.clone().or_else(|| {
                        if *mode == ModifierMode::Append {
                            ax_names.get(id.0).cloned().or_else(|| {
                                self.id_to_node
                                    .get(id.0)
                                    .and_then(|&n| engine.ax().name(n).ok())
                            })
                        } else {
                            None
                        }
                    });
                    if effective_role.is_none() && folded.ax_name.is_some() {
                        return Err(invalid_ir("AxName requires a registered Role"));
                    }
                    if effective_role.is_none()
                        && (folded.ax_states_set != AxStates::default()
                            || folded.ax_states_clear != AxStates::default())
                    {
                        return Err(invalid_ir("AxStates requires a registered Role"));
                    }
                    // Check EI-08 whenever this op sets/replaces role or name, skipping pure style Replace ops that leave AX untouched.
                    if (folded.ax_role.is_some() || folded.ax_name.is_some())
                        && effective_role.is_some_and(Role::is_interactive)
                        && effective_name
                            .as_deref()
                            .is_none_or(|n| n.trim().is_empty())
                    {
                        return Err(FormaError::MissingAccessibleName { node: check_node });
                    }
                    if let Some(name) = effective_name {
                        ax_names.insert(id.0, name);
                    } else if *mode == ModifierMode::Replace {
                        ax_names.remove(id.0);
                    }
                    if let Some(role) = folded.ax_role {
                        pending_roles.insert(id.0, role);
                    }
                    let effective_kind = pending_kinds
                        .get(id.0)
                        .copied()
                        .or_else(|| self.node_kinds.get(id.0).copied());
                    // `DataTable` 在 `Role::Grid` 上合法使用 `MULTISELECTABLE`。
                    if folded.ax_states_set.intersects(AxStates::MULTISELECTABLE)
                        && (!matches!(effective_role, Some(Role::List | Role::Grid))
                            || effective_kind.is_some_and(|k| k != NodeKind::View))
                    {
                        return Err(invalid_ir("`multiselectable` requires role \"list\""));
                    }
                    let opacity_explicit =
                        ops.iter().any(|op| matches!(op, ModifierOp::Opacity(_)));
                    ValidatedCommand::SetModifiers {
                        id: *id,
                        mode: *mode,
                        folded: Box::new(folded),
                        opacity_explicit,
                        existed_before: !created_in_batch.contains(id.0),
                    }
                }
                UiCommand::SetText {
                    id,
                    text,
                    role_discriminant,
                    multiline,
                } => {
                    if !known.contains(id.0) {
                        return Err(invalid_ir(format!("unknown CommandNodeId {}", id.0)));
                    }
                    let (font_size, weight) = text_role_metrics(*role_discriminant)?;
                    ValidatedCommand::SetText {
                        id: *id,
                        text: text.as_str(),
                        font_size,
                        weight,
                        multiline: *multiline,
                    }
                }
                UiCommand::InsertChild {
                    parent,
                    child,
                    index,
                } => {
                    if !known.contains(parent.0) {
                        return Err(invalid_ir(format!(
                            "unknown parent CommandNodeId {}",
                            parent.0
                        )));
                    }
                    if !known.contains(child.0) {
                        return Err(invalid_ir(format!(
                            "unknown child CommandNodeId {}",
                            child.0
                        )));
                    }
                    if parent == child {
                        return Err(invalid_ir("cannot insert node as its own child"));
                    }
                    if self.would_create_cycle(
                        engine,
                        *parent,
                        *child,
                        &pending_children,
                        &created_in_batch,
                        &known,
                    ) {
                        return Err(invalid_ir("InsertChild would create a cycle"));
                    }
                    pending_children
                        .get_or_insert_default(parent.0)
                        .push(*child);
                    ValidatedCommand::InsertChild {
                        parent: *parent,
                        child: *child,
                        pos: index.map_or(InsertPos::Append, InsertPos::At),
                    }
                }
                UiCommand::RemoveSubtree { id } => {
                    if !known.remove(id.0) {
                        return Err(invalid_ir(format!("unknown CommandNodeId {}", id.0)));
                    }
                    let mut cmd_stack = vec![*id];
                    let mut visited_cmd = U32Set::default();
                    while let Some(cur_cmd) = cmd_stack.pop() {
                        if !visited_cmd.insert(cur_cmd.0) {
                            continue;
                        }
                        known.remove(cur_cmd.0);
                        active_drags.remove(cur_cmd.0);
                        ax_names.remove(cur_cmd.0);
                        pending_roles.remove(cur_cmd.0);
                        pending_kinds.remove(cur_cmd.0);
                        if let Some(children) = pending_children.remove(cur_cmd.0) {
                            cmd_stack.extend(children);
                        }
                        if let Some(&node) = self.id_to_node.get(cur_cmd.0)
                            && let Ok(children) = engine.tree().children(node)
                        {
                            for child in children {
                                if let Some(&child_cmd_id) = self.node_to_id.get(child) {
                                    cmd_stack.push(child_cmd_id);
                                }
                            }
                        }
                    }
                    ValidatedCommand::RemoveSubtree { id: *id }
                }
                UiCommand::OverlayOp { id, op } => {
                    if !known.contains(id.0) {
                        return Err(invalid_ir(format!("unknown CommandNodeId {}", id.0)));
                    }
                    if let OverlayCommand::Open {
                        anchor: Some(anchor),
                        ..
                    } = op
                        && !known.contains(anchor.0)
                    {
                        return Err(invalid_ir(format!(
                            "unknown overlay anchor CommandNodeId {}",
                            anchor.0
                        )));
                    }
                    ValidatedCommand::OverlayOp { id: *id, op: *op }
                }
                UiCommand::DragOp { id, op } => {
                    if !known.contains(id.0) {
                        return Err(invalid_ir(format!("unknown CommandNodeId {}", id.0)));
                    }
                    match *op {
                        DragCommand::Begin {
                            pointer_x,
                            pointer_y,
                        } => {
                            require_finite(pointer_x, "drag.pointer_x")?;
                            require_finite(pointer_y, "drag.pointer_y")?;
                            active_drags.insert(id.0);
                        }
                        DragCommand::Update { dx, dy } => {
                            require_finite(dx, "drag.dx")?;
                            require_finite(dy, "drag.dy")?;
                            if !active_drags.contains(id.0) {
                                return Err(invalid_ir("DragOp::Update without active Begin"));
                            }
                        }
                        DragCommand::End => {
                            if !active_drags.remove(id.0) {
                                return Err(invalid_ir("DragOp::End without active Begin"));
                            }
                        }
                        DragCommand::Cancel => {
                            active_drags.remove(id.0);
                        }
                    }
                    ValidatedCommand::DragOp { id: *id, op: *op }
                }
                UiCommand::SetEnv { id, overrides } => {
                    if !known.contains(id.0) {
                        return Err(invalid_ir(format!("unknown CommandNodeId {}", id.0)));
                    }
                    for ov in overrides {
                        if let EnvOverride::TextScale(scale) = ov {
                            require_pos_finite(*scale, "env.text_scale")?;
                        }
                    }
                    ValidatedCommand::SetEnv {
                        id: *id,
                        overrides: overrides.as_slice(),
                    }
                }
                UiCommand::BindCommand { id, command, event } => {
                    if !known.contains(id.0) {
                        return Err(invalid_ir(format!("unknown CommandNodeId {}", id.0)));
                    }
                    ValidatedCommand::BindCommand {
                        id: *id,
                        command: *command,
                        event: *event,
                    }
                }
                UiCommand::Commit { root } => {
                    if !known.contains(root.0) {
                        return Err(invalid_ir(format!(
                            "unknown Commit root CommandNodeId {}",
                            root.0
                        )));
                    }
                    ValidatedCommand::Commit { root: *root }
                }
            };
            validated.push(entry);
        }
        Ok(validated)
    }

    fn would_create_cycle(
        &self,
        engine: &FrameEngine,
        parent: CommandNodeId,
        child: CommandNodeId,
        pending_children: &U32Map<Vec<CommandNodeId>>,
        created_in_batch: &U32Set,
        known: &U32Set,
    ) -> bool {
        let mut stack = vec![child];
        let mut visited = U32Set::default();
        while let Some(cur) = stack.pop() {
            if cur == parent {
                return true;
            }
            if !visited.insert(cur.0) {
                continue;
            }
            if let Some(children) = pending_children.get(cur.0) {
                for &next in children {
                    if known.contains(next.0) {
                        stack.push(next);
                    }
                }
            }
            // Skip old engine edges when a node ID was removed and recreated within the same batch.
            if !created_in_batch.contains(cur.0)
                && let Some(&node) = self.id_to_node.get(cur.0)
                && let Ok(children) = engine.tree().children(node)
            {
                for next_node in children {
                    if let Some(&next_cmd) = self.node_to_id.get(next_node)
                        && known.contains(next_cmd.0)
                        && !created_in_batch.contains(next_cmd.0)
                    {
                        stack.push(next_cmd);
                    }
                }
            }
        }
        false
    }

    fn require_node(&self, id: CommandNodeId) -> Result<NodeId, FormaError> {
        self.id_to_node
            .get(id.0)
            .copied()
            .ok_or_else(|| invalid_ir(format!("unknown CommandNodeId {}", id.0)))
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_folded_modifiers(
        &mut self,
        engine: &mut FrameEngine,
        node: NodeId,
        mode: ModifierMode,
        folded: FoldedNode,
        opacity_explicit: bool,
        existed_before: bool,
        mut rollback: Option<&mut RollbackLog>,
    ) -> Result<(), FormaError> {
        let mut style = if mode == ModifierMode::Replace {
            self.clear_executor_listeners(engine, node, rollback.as_deref_mut());
            engine.clear_gestures(node);
            engine.clear_color(node);
            engine.bind_color_role(node, None);
            engine.clear_ink_color(node);
            engine.bind_ink_color_role(node, None);
            engine.bind_surface_role(node, None);
            engine.bind_surface_material(node, None);
            engine.bind_border_role(node, None);
            engine.set_corner_radii(node, None);
            engine.set_border(node, None);
            engine.set_shadow(node, None);
            engine.set_custom_paint(node, None);
            engine.set_opacity(node, 1.0);
            engine.set_z_index(node, None);
            engine.set_content_clamp_ch(node, None);
            engine.set_cursor(node, None);
            engine.set_focusable(node, None);
            engine.set_focus_order(node, None);
            engine.set_ax_live(node, None);
            engine.set_transitions(node, Vec::new());
            engine.set_when_state(node, Vec::new());
            engine.set_agent_actions(node, Vec::new());
            engine.set_action_intent(node, None)?;
            self.hit_slop.remove(node);
            self.unapplied_modifiers.remove(node);
            Style::default()
        } else {
            engine.style(node).unwrap_or_default()
        };

        if let Some(w) = folded.width {
            style.size.width = size_spec_to_dimension(w);
        }
        if let Some(h) = folded.height {
            style.size.height = size_spec_to_dimension(h);
        }
        if let Some(mw) = folded.min_width {
            style.min_size.width = size_spec_to_dimension(mw);
        }
        if let Some(mh) = folded.min_height {
            style.min_size.height = size_spec_to_dimension(mh);
        }
        if let Some(mw) = folded.max_width {
            style.max_size.width = size_spec_to_dimension(mw);
        }
        if let Some(mh) = folded.max_height {
            style.max_size.height = size_spec_to_dimension(mh);
        }
        if let Some(ratio) = folded.aspect_ratio {
            style.aspect_ratio = Some(ratio);
        }
        if folded.padding != Insets::zero() || mode == ModifierMode::Replace {
            style.padding = LayoutRect {
                top: LengthPercentage::length(folded.padding.top),
                right: LengthPercentage::length(folded.padding.right),
                bottom: LengthPercentage::length(folded.padding.bottom),
                left: LengthPercentage::length(folded.padding.left),
            };
        }
        if folded.margin != Insets::zero() || mode == ModifierMode::Replace {
            style.margin = LayoutRect {
                top: LengthPercentageAuto::length(folded.margin.top),
                right: LengthPercentageAuto::length(folded.margin.right),
                bottom: LengthPercentageAuto::length(folded.margin.bottom),
                left: LengthPercentageAuto::length(folded.margin.left),
            };
        }
        if let Some(gap) = folded.gap {
            let g = LengthPercentage::length(gap);
            style.gap = Size {
                width: g,
                height: g,
            };
        }
        if let Some(dir) = folded.direction {
            style.flex_direction = match dir {
                LayoutDirection::Row => FlexDirection::Row,
                LayoutDirection::Column => FlexDirection::Column,
            };
        }
        if let Some(ref grid) = folded.grid {
            style.display = Display::Grid;
            style.grid_template_columns = grid.columns.iter().map(grid_track_to_taffy).collect();
            style.grid_template_rows = grid.rows.iter().map(grid_track_to_taffy).collect();
            style.grid_auto_flow = match grid.auto_flow {
                GridAutoFlowMode::Row => GridAutoFlow::Row,
                GridAutoFlowMode::Column => GridAutoFlow::Column,
                GridAutoFlowMode::RowDense => GridAutoFlow::RowDense,
                GridAutoFlowMode::ColumnDense => GridAutoFlow::ColumnDense,
            };
        }
        if let Some(grow) = folded.flex_grow {
            style.flex_grow = grow;
        }
        if let Some(shrink) = folded.flex_shrink {
            style.flex_shrink = shrink;
        }
        if let Some(basis) = folded.flex_basis {
            style.flex_basis = size_spec_to_dimension(basis);
        }
        if let Some(wrap) = folded.flex_wrap {
            style.flex_wrap = if wrap {
                FlexWrap::Wrap
            } else {
                FlexWrap::NoWrap
            };
        }
        if let Some(items) = folded.align_items {
            style.align_items = Some(map_layout_align(items));
        }
        if let Some(justify) = folded.justify_content {
            style.justify_content = match justify {
                LayoutJustify::Start => None,
                LayoutJustify::Center => Some(JustifyContent::Center),
                LayoutJustify::End => Some(JustifyContent::End),
                LayoutJustify::SpaceBetween => Some(JustifyContent::SpaceBetween),
                LayoutJustify::SpaceAround => Some(JustifyContent::SpaceAround),
            };
        }
        if let Some(align_self) = folded.align_self {
            style.align_self = Some(map_layout_align(align_self));
        }
        if let Some(axis) = folded.scroll_axis {
            style.overflow = match axis {
                ScrollAxis::None => Point::default(),
                ScrollAxis::Vertical => Point {
                    x: Overflow::Visible,
                    y: Overflow::Scroll,
                },
                ScrollAxis::Horizontal => Point {
                    x: Overflow::Scroll,
                    y: Overflow::Visible,
                },
                ScrollAxis::Both => Point {
                    x: Overflow::Scroll,
                    y: Overflow::Scroll,
                },
            };
        }
        engine.set_style(node, style)?;

        if let Some(offset) = folded.scroll_offset {
            engine.set_scroll_offset(node, offset)?;
        }

        if folded.resolved_radii != [0.0; 4] {
            engine.set_corner_radii(node, Some(folded.resolved_radii));
        }

        for layer in &folded.paint_layers {
            match &layer.kind {
                PaintLayerKind::Background(ColorSpec::Literal(rgba)) => {
                    engine.set_color(node, *rgba);
                    engine.bind_color_role(node, None);
                }
                PaintLayerKind::Background(ColorSpec::Role { role, fallback }) => {
                    if let Some(fb) = fallback {
                        engine.set_color(node, *fb);
                    }
                    engine.bind_color_role(node, Some(*role));
                }
                PaintLayerKind::Surface(role) => {
                    engine.bind_surface_role(node, Some(*role));
                }
                PaintLayerKind::Border(spec) => {
                    let color = match spec.color {
                        ColorSpec::Literal(rgba) => {
                            engine.bind_border_role(node, None);
                            rgba
                        }
                        ColorSpec::Role { role, fallback } => {
                            engine.bind_border_role(node, Some(role));
                            engine
                                .resolved_tokens()
                                .map(|t| t.get(role))
                                .or(fallback)
                                .unwrap_or([0, 0, 0, 255])
                        }
                    };
                    engine.set_border(
                        node,
                        Some(Stroke {
                            width: spec.width,
                            color,
                        }),
                    );
                }
                PaintLayerKind::Shadow(spec) => {
                    engine.set_shadow(node, Some(*spec));
                }
                PaintLayerKind::Clip(shape) => {
                    let clip = *shape != ClipShape::None;
                    if clip {
                        engine.set_style_mut(node, |s| {
                            // Only upgrade Visible to Hidden so an earlier Scroll axis stays scrollable.
                            if s.overflow.x == Overflow::Visible {
                                s.overflow.x = Overflow::Hidden;
                            }
                            if s.overflow.y == Overflow::Visible {
                                s.overflow.y = Overflow::Hidden;
                            }
                        })?;
                    }
                }
                PaintLayerKind::CustomPaint(CustomPaintSpec::Static(items)) => {
                    engine.set_custom_paint(node, Some(CustomPaint::Static(items.clone())));
                }
                PaintLayerKind::CustomPaint(CustomPaintSpec::DynamicRef(cb_id)) => {
                    let cb = self
                        .custom_paint_callbacks
                        .get(cb_id.0)
                        .cloned()
                        .ok_or_else(|| {
                            invalid_ir(format!("unbound CustomPaintSpec::DynamicRef({})", cb_id.0))
                        })?;
                    engine.set_custom_paint(node, Some(CustomPaint::Dynamic(cb)));
                }
            }
        }

        if let Some(fg) = folded.foreground {
            match fg {
                ColorSpec::Literal(rgba) => {
                    engine.set_ink_color(node, rgba);
                    engine.bind_ink_color_role(node, None);
                }
                ColorSpec::Role { role, fallback } => {
                    if let Some(fb) = fallback {
                        engine.set_ink_color(node, fb);
                    }
                    engine.bind_ink_color_role(node, Some(role));
                }
            }
        }

        if let Some(intent) = folded.action_intent {
            engine.set_action_intent(node, Some(intent))?;
        }

        if folded.effective_hit_slop != Insets::zero() || mode == ModifierMode::Append {
            let prev = self
                .hit_slop
                .get(node)
                .copied()
                .unwrap_or_else(Insets::zero);
            let next = if mode == ModifierMode::Replace {
                folded.effective_hit_slop
            } else {
                Insets {
                    top: prev.top.max(folded.effective_hit_slop.top),
                    right: prev.right.max(folded.effective_hit_slop.right),
                    bottom: prev.bottom.max(folded.effective_hit_slop.bottom),
                    left: prev.left.max(folded.effective_hit_slop.left),
                }
            };
            if next != Insets::zero() {
                self.hit_slop.insert(node, next);
            }
        }

        if let Some(role) = folded.ax_role {
            let name = folded.ax_name.clone().unwrap_or_else(|| {
                if mode == ModifierMode::Append {
                    engine.ax().name(node).unwrap_or_default()
                } else {
                    String::new()
                }
            });
            engine.register_ax(node, role, name)?;
        } else if let Some(name) = folded.ax_name {
            engine.set_ax_name(node, name)?;
        }

        if folded.ax_states_set != AxStates::default()
            || folded.ax_states_clear != AxStates::default()
        {
            let current = engine.ax().states(node).unwrap_or_default();
            let updated = current
                .union(folded.ax_states_set)
                .minus(folded.ax_states_clear);
            engine.set_ax_states(node, updated)?;
            if existed_before
                && engine.ax().is_registered(node)
                && matches!(engine.selection_container(node), Ok(Some(_)))
            {
                // `fold_modifiers` 已保证 overlapping bit 上 clear 优先于 set。
                if folded.ax_states_set.intersects(AxStates::SELECTED) {
                    engine.set_selection(node, true)?;
                } else if folded.ax_states_clear.intersects(AxStates::SELECTED) {
                    engine.set_selection(node, false)?;
                }
            }
        }

        if folded.focus_trap {
            engine.push_focus_trap(node)?;
        }

        for command in folded.commands {
            engine.bind_command_handler(node, command)?;
            self.attach_command_listener(
                engine,
                node,
                command,
                CallbackEvent::Click,
                rollback.as_deref_mut(),
            )?;
        }

        for (event, cb_id) in folded.callbacks {
            self.attach_callback_listener(engine, node, cb_id, event, rollback.as_deref_mut())?;
        }

        for (axis, threshold_dp, command, callback) in folded.drags {
            engine.register_gesture(
                node,
                GestureBinding {
                    gesture: Gesture::Drag {
                        axis,
                        threshold_dp: Some(threshold_dp),
                    },
                    fallback: None,
                },
            );
            let entry = GestureDispatchEntry::Drag { command, callback };
            if let Some(list) = self.gesture_dispatch.get_mut(node) {
                list.push(entry);
            } else {
                self.gesture_dispatch.insert(node, vec![entry]);
            }
        }

        for (kind, cb_id) in folded.gestures {
            let gesture = match kind {
                GestureKind::Tap => Gesture::Tap,
                GestureKind::DoubleTap => Gesture::DoubleTap {
                    window_ns: crate::input::DOUBLE_TAP_WINDOW_NS,
                },
                GestureKind::LongPress => Gesture::LongPress {
                    duration_ns: crate::input::LONG_PRESS_DURATION_NS,
                },
                GestureKind::Drag { axis, threshold_dp } => Gesture::Drag {
                    axis,
                    threshold_dp: Some(threshold_dp),
                },
                GestureKind::EdgeSwipe { edge, zone_dp } => Gesture::EdgeSwipe { edge, zone_dp },
                GestureKind::Pinch => Gesture::Pinch,
                GestureKind::Pan => Gesture::Pan,
            };
            engine.register_gesture(
                node,
                GestureBinding {
                    gesture,
                    fallback: None,
                },
            );
            let entry = GestureDispatchEntry::Gesture {
                kind,
                callback: cb_id,
            };
            if let Some(list) = self.gesture_dispatch.get_mut(node) {
                list.push(entry);
            } else {
                self.gesture_dispatch.insert(node, vec![entry]);
            }
        }

        if !folded.env_overrides.is_empty() {
            self.env_scopes.insert(node, folded.env_overrides);
        }

        // `FrameEngine` registers shortcuts globally (no per-node unregister API yet).
        for (chord, command) in folded.shortcuts {
            engine.register_shortcut(
                key_chord_name(chord.key),
                key_chord_modifiers(chord),
                command,
            );
        }

        if mode == ModifierMode::Replace || opacity_explicit {
            engine.set_opacity(node, folded.opacity);
        }
        if let Some(z_index) = folded.z_index {
            engine.set_z_index(node, Some(z_index));
        }
        if let Some(max_ch) = folded.content_clamp_ch {
            engine.set_content_clamp_ch(node, Some(max_ch));
        }
        if let Some(cursor) = folded.cursor {
            engine.set_cursor(node, Some(cursor));
        }
        if let Some(focusable) = folded.focusable {
            engine.set_focusable(node, Some(focusable));
        }
        if let Some(order) = folded.focus_order {
            engine.set_focus_order(node, Some(order));
        }
        if let Some(live) = folded.ax_live {
            engine.set_ax_live(node, Some(live));
        }
        if !folded.transitions.is_empty() {
            let mut next = if mode == ModifierMode::Append {
                engine.transitions(node)
            } else {
                Vec::new()
            };
            next.extend(folded.transitions);
            engine.set_transitions(node, next);
        }
        let mut when_state_unbacked = false;
        if !folded.when_state.is_empty() {
            let mut next = if mode == ModifierMode::Append {
                engine.when_state(node)
            } else {
                Vec::new()
            };
            next.extend(folded.when_state);
            when_state_unbacked = FrameEngine::when_state_has_unbacked(&next);
            engine.set_when_state(node, next);
        }
        if !folded.agent_actions.is_empty() {
            let mut next = if mode == ModifierMode::Append {
                engine.agent_actions(node)
            } else {
                Vec::new()
            };
            next.extend(folded.agent_actions);
            engine.set_agent_actions(node, next);
        }

        let mut unapplied: Vec<&'static str> = if mode == ModifierMode::Append {
            self.unapplied_modifiers
                .get(node)
                .cloned()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut record = |name: &'static str| {
            if !unapplied.contains(&name) {
                unapplied.push(name);
            }
        };
        if when_state_unbacked {
            record("when_state");
        }
        // `min_hit_floor_px` is already enforced dynamically by `FrameEngine` hit-testing and `effective_hit_rect`.
        if folded.min_hit_floor_px > engine.adaptive_environment().primary_pointer.min_hit_px() {
            record("min_hit_floor_px");
        }
        if !unapplied.is_empty() {
            self.unapplied_modifiers.insert(node, unapplied);
        } else {
            self.unapplied_modifiers.remove(node);
        }

        Ok(())
    }

    fn clear_executor_listeners(
        &mut self,
        engine: &mut FrameEngine,
        node: NodeId,
        rollback: Option<&mut RollbackLog>,
    ) {
        if let Some(ids) = self.listeners.remove(node) {
            if let Some(log) = rollback {
                log.deferred_ops
                    .extend(ids.into_iter().map(DeferredCommitOp::RemoveListener));
            } else {
                for listener in ids {
                    engine.remove_listener(listener);
                }
            }
        }
        self.command_bindings.remove(node);
        self.gesture_dispatch.remove(node);
    }

    fn attach_command_listener(
        &mut self,
        engine: &mut FrameEngine,
        node: NodeId,
        command: CommandId,
        event: CallbackEvent,
        rollback: Option<&mut RollbackLog>,
    ) -> Result<(), FormaError> {
        if let Some(ev_type) = callback_event_to_engine_event(event) {
            let events = Rc::clone(&self.pending_events);
            let listener = engine.add_listener(node, ev_type, EventPhase::Bubble, move |_| {
                events.borrow_mut().push(UiEvent::Command(command));
            })?;
            if let Some(log) = rollback {
                log.added_listeners.push(listener);
            }
            if let Some(list) = self.listeners.get_mut(node) {
                list.push(listener);
            } else {
                self.listeners.insert(node, vec![listener]);
            }
        }
        if let Some(list) = self.command_bindings.get_mut(node) {
            list.push((command, event));
        } else {
            self.command_bindings.insert(node, vec![(command, event)]);
        }
        Ok(())
    }

    fn attach_callback_listener(
        &mut self,
        engine: &mut FrameEngine,
        node: NodeId,
        cb_id: CallbackId,
        event: CallbackEvent,
        rollback: Option<&mut RollbackLog>,
    ) -> Result<(), FormaError> {
        if let Some(ev_type) = callback_event_to_engine_event(event) {
            let events = Rc::clone(&self.pending_events);
            let listener = engine.add_listener(node, ev_type, EventPhase::Bubble, move |_| {
                events.borrow_mut().push(UiEvent::Callback(cb_id));
            })?;
            if let Some(log) = rollback {
                log.added_listeners.push(listener);
            }
            if let Some(list) = self.listeners.get_mut(node) {
                list.push(listener);
            } else {
                self.listeners.insert(node, vec![listener]);
            }
        }
        Ok(())
    }

    fn close_overlay_node(
        &mut self,
        engine: &mut FrameEngine,
        target: NodeId,
    ) -> Result<bool, FormaError> {
        let mut above = Vec::new();
        let mut closed = false;
        while let Some(entry) = engine.pop_overlay() {
            if entry.node == target {
                closed = true;
                break;
            }
            above.push(entry);
        }
        for entry in above.into_iter().rev() {
            engine.push_overlay(entry)?;
        }
        Ok(closed)
    }

    fn remove_subtree_state(
        &mut self,
        engine: &mut FrameEngine,
        root: NodeId,
        mut rollback: Option<&mut RollbackLog>,
    ) -> Result<(), FormaError> {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if let Ok(children) = engine.tree().children(node) {
                for child in children {
                    stack.push(child);
                }
            }
            if let Some(cmd_id) = self.node_to_id.remove(node) {
                self.id_to_node.remove(cmd_id.0);
                self.node_kinds.remove(cmd_id.0);
                if self.last_root == Some(cmd_id) {
                    self.last_root = None;
                }
                if self.active_drags.remove(cmd_id.0).is_some() {
                    if let Some(log) = rollback.as_deref_mut() {
                        log.deferred_ops
                            .push(DeferredCommitOp::CancelPointer(cmd_id.0));
                    } else {
                        engine.cancel_pointer_event(cmd_id.0);
                    }
                }
            }
            self.listeners.remove(node);
            self.gesture_dispatch.remove(node);
            self.hit_slop.remove(node);
            self.unapplied_modifiers.remove(node);
            self.env_scopes.remove(node);
            self.command_bindings.remove(node);
        }
        Ok(())
    }
}

fn key_chord_name(key: Key) -> &'static str {
    match key {
        Key::Tab => "tab",
        Key::Enter => "enter",
        Key::Space => "space",
        Key::Escape => "escape",
        Key::ArrowUp => "arrowup",
        Key::ArrowDown => "arrowdown",
        Key::ArrowLeft => "arrowleft",
        Key::ArrowRight => "arrowright",
        Key::Home => "home",
        Key::End => "end",
        Key::Backspace => "backspace",
        Key::Delete => "delete",
    }
}

fn key_chord_modifiers(chord: KeyChord) -> KeyModifiers {
    let mut bits = KeyModifiers::NONE;
    if chord.primary {
        bits |= if cfg!(target_os = "macos") {
            KeyModifiers::META
        } else {
            KeyModifiers::CTRL
        };
    }
    if chord.shift {
        bits |= KeyModifiers::SHIFT;
    }
    if chord.alt {
        bits |= KeyModifiers::ALT;
    }
    KeyModifiers::from_bits(bits)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use forma_kernel::{ActionIntent, ColorRole, Key, ReactiveGraph, RiskTier, Role, SurfaceRole};

    use super::*;
    use crate::modifier::TRANSITION_OPACITY;

    fn test_engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        })
    }

    #[test]
    fn fuic_v2_roundtrip_all_kernel_enums_and_bits() {
        let mut ops = Vec::new();
        for b in 0u8..=26 {
            ops.push(ModifierOp::AxRole(decode_role(b).unwrap()));
        }
        for b in 0u8..=12 {
            ops.push(ModifierOp::Background(ColorSpec::Role {
                role: decode_color_role(b).unwrap(),
                fallback: Some([b, 10, 20, 255]),
            }));
        }
        for b in 0u8..=4 {
            ops.push(ModifierOp::Surface(decode_surface_role(b).unwrap()));
        }
        ops.push(ModifierOp::AxStates {
            set: decode_ax_states(0x3FFF).unwrap(),
            clear: AxStates::INVALID.union(AxStates::MODAL),
        });
        for b in 0u8..=11 {
            ops.push(ModifierOp::Shortcut {
                chord: KeyChord {
                    primary: b % 2 == 0,
                    shift: b % 3 == 0,
                    alt: b % 5 == 0,
                    key: decode_key(b).unwrap(),
                },
                command: CommandId(100 + u64::from(b)),
            });
        }
        ops.push(ModifierOp::Border(BorderSpec::role(1.5, ColorRole::Border)));
        ops.push(ModifierOp::CornerRadius(RadiusSpec::Explicit([
            4.0, 6.0, 8.0, 10.0,
        ])));
        ops.push(ModifierOp::CornerRadius(RadiusSpec::Concentric {
            min_radius: 2.0,
        }));
        ops.push(ModifierOp::Shadow(BoxShadowSpec {
            color: [0, 0, 0, 64],
            blur: 12.0,
            spread: 2.0,
            offset: (1.0, -3.0),
        }));
        ops.push(ModifierOp::Opacity(0.75));
        ops.push(ModifierOp::Clip(ClipShape::RoundedRect));
        ops.push(ModifierOp::WhenState {
            state: VisualStateSelector::Hovered,
            ops: vec![ModifierOp::WhenState {
                state: VisualStateSelector::Focused,
                ops: vec![ModifierOp::Opacity(0.5)],
            }],
        });

        let cmds = vec![
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: Some("root".into()),
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(1),
                mode: ModifierMode::Replace,
                ops,
            },
            UiCommand::SetText {
                id: CommandNodeId(1),
                text: "Hello v2".into(),
                role_discriminant: 6,
                multiline: true,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: Some(0),
            },
            UiCommand::OverlayOp {
                id: CommandNodeId(2),
                op: OverlayCommand::Open {
                    kind: OverlayKind::Modal,
                    anchor: Some(CommandNodeId(1)),
                    dismiss_on_outside: true,
                    modal_scrim: true,
                },
            },
            UiCommand::OverlayOp {
                id: CommandNodeId(2),
                op: OverlayCommand::Close,
            },
            UiCommand::DragOp {
                id: CommandNodeId(2),
                op: DragCommand::Begin {
                    pointer_x: 10.0,
                    pointer_y: 20.0,
                },
            },
            UiCommand::DragOp {
                id: CommandNodeId(2),
                op: DragCommand::Update { dx: 12.0, dy: 4.0 },
            },
            UiCommand::DragOp {
                id: CommandNodeId(2),
                op: DragCommand::End,
            },
            UiCommand::DragOp {
                id: CommandNodeId(2),
                op: DragCommand::Cancel,
            },
            UiCommand::SetEnv {
                id: CommandNodeId(1),
                overrides: vec![
                    EnvOverride::ColorScheme(ColorScheme::Dark),
                    EnvOverride::ContrastMode(ContrastMode::High),
                    EnvOverride::Density(Density::Compact),
                    EnvOverride::StylePackageId("fluent".into()),
                    EnvOverride::TextScale(1.25),
                    EnvOverride::Locale("zh-CN".into()),
                    EnvOverride::Custom {
                        key: "k".into(),
                        value: "v".into(),
                    },
                ],
            },
            UiCommand::BindCommand {
                id: CommandNodeId(1),
                command: CommandId::from_name("app.save"),
                event: CallbackEvent::Click,
            },
            UiCommand::RemoveSubtree {
                id: CommandNodeId(2),
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];

        let encoded = encode_batch(&cmds).unwrap();
        assert_eq!(&encoded[0..4], b"FUIC");
        assert_eq!(encoded[4], 2);
        assert_eq!(encoded[5], 0);
        assert_eq!(
            u32::from_le_bytes([encoded[6], encoded[7], encoded[8], encoded[9]]) as usize,
            cmds.len()
        );
        let decoded = decode_batch(&encoded).unwrap();
        assert_eq!(decoded, cmds);

        // Verify FUEV v2 round-trip for all 5 UiEvent variants.
        let events = vec![
            UiEvent::Command(CommandId::from_name("cmd.a")),
            UiEvent::Callback(CallbackId(7)),
            UiEvent::Drag {
                node: CommandNodeId(2),
                phase: 1,
                dx: 12.0,
                dy: -4.5,
            },
            UiEvent::OverlayClosed(CommandNodeId(2)),
            UiEvent::KeyShortcut(CommandId::from_name("cmd.key")),
        ];
        let ev_bytes = encode_events(&events).unwrap();
        assert_eq!(&ev_bytes[0..4], b"FUEV");
        assert_eq!(ev_bytes[4], 2);
        assert_eq!(ev_bytes[5], 0);
        assert_eq!(decode_events(&ev_bytes).unwrap(), events);
    }

    #[test]
    fn fuic_v2_roundtrip_all_42_modifier_op_variants_and_scene_items() {
        let mut path = Path::new();
        path.move_to(0.0, 0.0);
        path.line_to(10.0, 0.0);
        path.quad_to(12.0, 5.0, 10.0, 10.0);
        path.cubic_to(8.0, 12.0, 2.0, 12.0, 0.0, 10.0);
        path.close();
        let rect = Rect {
            x: 1.0,
            y: 2.0,
            width: 20.0,
            height: 15.0,
        };
        let scene_items = vec![
            SceneItem::Rect {
                rect,
                rgba: [1, 2, 3, 255],
                clip: Some(rect),
            },
            SceneItem::Path {
                path,
                rgba: [4, 5, 6, 255],
                clip: None,
            },
            SceneItem::RoundedRect {
                rect,
                radii: [2.0; 4],
                fill: Paint::LinearGradient {
                    start: (0.0, 0.0),
                    end: (20.0, 15.0),
                    stops: vec![(0.0, [255, 0, 0, 255]), (1.0, [0, 0, 255, 255])],
                },
                border: Some(Stroke {
                    width: 1.0,
                    color: [255, 255, 255, 255],
                }),
                clip: None,
            },
            SceneItem::RoundedRect {
                rect,
                radii: [3.0; 4],
                fill: Paint::RadialGradient {
                    center: (10.0, 7.0),
                    radius: 8.0,
                    stops: vec![(0.0, [255, 255, 0, 255]), (1.0, [0, 0, 0, 0])],
                },
                border: None,
                clip: None,
            },
            SceneItem::BoxShadow {
                rect,
                radii: [4.0; 4],
                color: [0, 0, 0, 100],
                blur: 6.0,
                spread: -1.0,
                offset: (0.0, 2.0),
                clip: None,
            },
            SceneItem::BackdropBlur {
                rect,
                radii: [4.0; 4],
                sigma: 8.0,
                tint: [255, 255, 255, 40],
                clip: None,
            },
            SceneItem::Image {
                rect,
                image: ImageBuffer::with_id(1, 1, vec![255, 128, 64, 255], 42),
                fit: ImageFit::Cover,
                radii: [1.0; 4],
                clip: None,
            },
            SceneItem::PushLayer {
                clip: Some(RoundedClip {
                    rect,
                    radii: [2.0; 4],
                }),
                opacity: 0.9,
                transform: Affine2D::IDENTITY,
            },
            SceneItem::GlyphRun {
                run: GlyphRunData {
                    font_id: 1,
                    font_index: 0,
                    font_size: 14.0,
                    rgba: [10, 20, 30, 255],
                    is_color: false,
                    variations: vec![(0, 0.25)],
                    glyphs: vec![PositionedGlyph {
                        glyph_id: 42,
                        x: 4.0,
                        y: 16.0,
                    }],
                },
                bounds: rect,
                clip: None,
            },
            SceneItem::PopLayer,
        ];

        let all_ops = vec![
            ModifierOp::Width(SizeSpec::Fixed(100.0)),
            ModifierOp::Height(SizeSpec::Percent(0.5)),
            ModifierOp::MinSize {
                width: SizeSpec::Fixed(20.0),
                height: SizeSpec::Auto,
            },
            ModifierOp::MaxSize {
                width: SizeSpec::Fixed(400.0),
                height: SizeSpec::Fixed(300.0),
            },
            ModifierOp::AspectRatio(1.5),
            ModifierOp::Padding(Insets::all(8.0)),
            ModifierOp::Margin(Insets::symmetric(4.0, 2.0)),
            ModifierOp::Gap(6.0),
            ModifierOp::Direction(LayoutDirection::Column),
            ModifierOp::Flex {
                grow: Some(1.0),
                shrink: Some(0.0),
                basis: Some(SizeSpec::Auto),
                wrap: Some(true),
            },
            ModifierOp::Align {
                items: Some(LayoutAlign::Center),
                justify: Some(LayoutJustify::SpaceBetween),
                align_self: Some(LayoutAlign::End),
            },
            ModifierOp::Scroll {
                axis: ScrollAxis::Vertical,
                offset: Some(12.5),
            },
            ModifierOp::ZIndex(-3),
            ModifierOp::ContentClamp { max_ch: 68 },
            ModifierOp::Background(ColorSpec::Literal([10, 20, 30, 255])),
            ModifierOp::Foreground(ColorSpec::Role {
                role: ColorRole::Text,
                fallback: None,
            }),
            ModifierOp::Surface(SurfaceRole::Elevated),
            ModifierOp::Border(BorderSpec::literal(1.0, [255, 255, 255, 255])),
            ModifierOp::CornerRadius(RadiusSpec::Explicit([2.0, 4.0, 6.0, 8.0])),
            ModifierOp::Shadow(BoxShadowSpec {
                color: [0, 0, 0, 80],
                blur: 8.0,
                spread: 1.0,
                offset: (0.0, 4.0),
            }),
            ModifierOp::Opacity(0.85),
            ModifierOp::Clip(ClipShape::Circle),
            ModifierOp::WhenState {
                state: VisualStateSelector::Pressed,
                ops: vec![ModifierOp::Opacity(0.6)],
            },
            ModifierOp::Command(CommandId(42)),
            ModifierOp::BindCallback {
                event: CallbackEvent::DoubleClick,
                id: CallbackId(9),
            },
            ModifierOp::Drag {
                axis: GestureAxis::Horizontal,
                threshold_dp: 8.0,
                command: Some(CommandId(7)),
                callback: Some(CallbackId(3)),
            },
            ModifierOp::Gesture {
                kind: GestureKind::EdgeSwipe {
                    edge: Edge::Leading,
                    zone_dp: 24.0,
                },
                callback: CallbackId(11),
            },
            ModifierOp::Shortcut {
                chord: KeyChord {
                    primary: true,
                    shift: false,
                    alt: false,
                    key: Key::Enter,
                },
                command: CommandId(55),
            },
            ModifierOp::ActionIntent(ActionIntent::Primary),
            ModifierOp::AgentAction {
                name: "submit".into(),
                description: "Submit form".into(),
                risk: RiskTier::ReversibleMutation,
            },
            ModifierOp::Cursor(CursorKind::Pointer),
            ModifierOp::HitSlop(Insets::all(6.0)),
            ModifierOp::Transition(ModifierTransition::Spring {
                property_mask: TRANSITION_OPACITY,
                spec: SpringSpec::from_milli(840, 300),
            }),
            ModifierOp::AxRole(Role::Button),
            ModifierOp::AxName("Save".into()),
            ModifierOp::AxStates {
                set: AxStates::FOCUSED,
                clear: AxStates::DISABLED,
            },
            ModifierOp::AxLive(LiveRegion::Polite),
            ModifierOp::FocusOrder(2),
            ModifierOp::Focusable(true),
            ModifierOp::FocusTrap(false),
            ModifierOp::EnvOverride(EnvOverride::Density(Density::Spacious)),
            ModifierOp::CustomPaint(CustomPaintSpec::Static(scene_items)),
        ];
        assert_eq!(all_ops.len(), 42);
        let cmds = vec![UiCommand::SetModifiers {
            id: CommandNodeId(1),
            mode: ModifierMode::Append,
            ops: all_ops,
        }];
        let bytes = encode_batch(&cmds).unwrap();
        assert_eq!(decode_batch(&bytes).unwrap(), cmds);
    }

    #[test]
    fn fuic_v2_rejects_malformed_and_v1_frames() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let baseline = engine.table_counts();

        // v1 header
        let v1 = [b'F', b'U', b'I', b'C', 1, 0, 0, 0, 0, 0];
        assert!(matches!(
            exec.apply_bytes(&mut engine, &v1),
            Err(FormaError::InvalidOperation { .. })
        ));
        // trailing byte
        let trailing = [b'F', b'U', b'I', b'C', 2, 0, 0, 0, 0, 0, 0xFF];
        assert!(decode_batch(&trailing).is_err());

        // reserved AxStates bit (1 << 14)
        let mut bad_ax_bits = vec![b'F', b'U', b'I', b'C', 2, 0, 1, 0, 0, 0];
        bad_ax_bits.extend_from_slice(&[
            CMD_SET_MODIFIERS,
            1,
            0,
            0,
            0,
            0,
            1,
            0,
            0,
            0,
            OP_AX_STATES,
        ]);
        bad_ax_bits.extend_from_slice(&(1u16 << 14).to_le_bytes());
        bad_ax_bits.extend_from_slice(&0u16.to_le_bytes());
        assert!(decode_batch(&bad_ax_bits).is_err());

        // Role byte 27
        let mut bad_role = vec![b'F', b'U', b'I', b'C', 2, 0, 1, 0, 0, 0];
        bad_role.extend_from_slice(&[CMD_SET_MODIFIERS, 1, 0, 0, 0, 0, 1, 0, 0, 0, OP_AX_ROLE, 27]);
        assert!(decode_batch(&bad_role).is_err());

        // Key byte 12
        let mut bad_key = vec![b'F', b'U', b'I', b'C', 2, 0, 1, 0, 0, 0];
        bad_key.extend_from_slice(&[
            CMD_SET_MODIFIERS,
            1,
            0,
            0,
            0,
            0,
            1,
            0,
            0,
            0,
            OP_SHORTCUT,
            0,
            0,
            0,
            12,
        ]);
        bad_key.extend_from_slice(&1u64.to_le_bytes());
        assert!(decode_batch(&bad_key).is_err());

        // NaN and negative width
        for bad_w in [f32::NAN, -1.0] {
            let mut buf = vec![b'F', b'U', b'I', b'C', 2, 0, 1, 0, 0, 0];
            buf.extend_from_slice(&[CMD_SET_MODIFIERS, 1, 0, 0, 0, 0, 1, 0, 0, 0, OP_WIDTH, 0]);
            buf.extend_from_slice(&bad_w.to_le_bytes());
            assert!(decode_batch(&buf).is_err());
        }

        // WhenState depth 3
        let deep = vec![UiCommand::SetModifiers {
            id: CommandNodeId(1),
            mode: ModifierMode::Replace,
            ops: vec![ModifierOp::WhenState {
                state: VisualStateSelector::Hovered,
                ops: vec![ModifierOp::WhenState {
                    state: VisualStateSelector::Focused,
                    ops: vec![ModifierOp::WhenState {
                        state: VisualStateSelector::Pressed,
                        ops: vec![ModifierOp::Opacity(0.5)],
                    }],
                }],
            }],
        }];
        assert!(encode_batch(&deep).is_err());

        // Interactive Role::Button with empty AxName leaves engine untouched.
        let invalid_ax = vec![
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::Button,
                key: None,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(1),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("".into()),
                ],
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];
        assert!(matches!(
            exec.apply_batch(&mut engine, &invalid_ax),
            Err(FormaError::MissingAccessibleName { .. })
        ));
        assert_eq!(engine.table_counts(), baseline);
    }

    #[test]
    fn overlay_portal_and_drag_session_wired() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        let modal = CommandNodeId(2);
        let draggable = CommandNodeId(3);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: modal,
                    kind: NodeKind::Overlay,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: draggable,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: draggable,
                    index: None,
                },
                UiCommand::OverlayOp {
                    id: modal,
                    op: OverlayCommand::Open {
                        kind: OverlayKind::Modal,
                        anchor: None,
                        dismiss_on_outside: true,
                        modal_scrim: true,
                    },
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        let modal_node = exec.node_id(modal).unwrap();
        assert_eq!(engine.overlay_count(), 1);
        assert_eq!(engine.active_focus_trap(), Some(modal_node));

        exec.apply_batch(
            &mut engine,
            &[UiCommand::OverlayOp {
                id: modal,
                op: OverlayCommand::Close,
            }],
        )
        .unwrap();
        assert_eq!(engine.overlay_count(), 0);
        assert_eq!(engine.active_focus_trap(), None);
        assert!(exec.drain_events().contains(&UiEvent::OverlayClosed(modal)));

        // DragOp Begin -> Update(12.0, 4.0) -> End
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::DragOp {
                    id: draggable,
                    op: DragCommand::Begin {
                        pointer_x: 50.0,
                        pointer_y: 60.0,
                    },
                },
                UiCommand::DragOp {
                    id: draggable,
                    op: DragCommand::Update { dx: 12.0, dy: 4.0 },
                },
            ],
        )
        .unwrap();
        let drag_node = exec.node_id(draggable).unwrap();
        assert_eq!(
            engine.active_drag_delta(),
            Some((drag_node, Point { x: 12.0, y: 4.0 }))
        );

        exec.apply_batch(
            &mut engine,
            &[UiCommand::DragOp {
                id: draggable,
                op: DragCommand::End,
            }],
        )
        .unwrap();
        assert_eq!(engine.active_drag_delta(), None);
    }

    #[test]
    fn executor_v2_rejects_structural_mutation_during_p3_guard() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let baseline = engine.table_counts();

        engine.begin_frame_guard().unwrap();
        engine
            .advance_phase_guard(forma_kernel::FramePhase::ReactiveFlush)
            .unwrap();
        engine
            .advance_phase_guard(forma_kernel::FramePhase::TreeAdaptiveResolve)
            .unwrap();
        engine
            .advance_phase_guard(forma_kernel::FramePhase::LayoutTextCoPass)
            .unwrap();

        let err = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: CommandNodeId(1),
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::Commit {
                        root: CommandNodeId(1),
                    },
                ],
            )
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::GuardViolation(forma_kernel::FramePhase::LayoutTextCoPass)
        ));
        assert_eq!(engine.table_counts(), baseline);
        assert_eq!(exec.node_id(CommandNodeId(1)), None);
        engine.end_frame_guard();
    }

    #[test]
    fn executor_v2_env_bind_command_drag_cancel_and_unmount_cleanly() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let baseline = engine.table_counts();
        let root = CommandNodeId(1);
        let child = CommandNodeId(2);
        let save_cmd = CommandId::from_name("doc.save");
        let cb_id = CallbackId(5);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: Some("root".into()),
                },
                UiCommand::CreateNode {
                    id: child,
                    kind: NodeKind::Button,
                    key: None,
                },
                UiCommand::SetEnv {
                    id: root,
                    overrides: vec![EnvOverride::ColorScheme(ColorScheme::Dark)],
                },
                UiCommand::SetModifiers {
                    id: child,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("Save".into()),
                        ModifierOp::BindCallback {
                            event: CallbackEvent::Click,
                            id: cb_id,
                        },
                    ],
                },
                UiCommand::BindCommand {
                    id: child,
                    command: save_cmd,
                    event: CallbackEvent::Click,
                },
                UiCommand::SetText {
                    id: child,
                    text: "Save".into(),
                    role_discriminant: 4,
                    multiline: false,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child,
                    index: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        assert_eq!(
            exec.env_overrides(root),
            Some(vec![EnvOverride::ColorScheme(ColorScheme::Dark)])
        );

        let child_node = exec.node_id(child).unwrap();
        engine
            .dispatch_event(
                EventType::Click,
                forma_kernel::InputSource::Human,
                child_node,
            )
            .unwrap();
        let ev_bytes = exec.drain_events_bytes().unwrap();
        let decoded_evs = decode_events(&ev_bytes).unwrap();
        assert!(decoded_evs.contains(&UiEvent::Callback(cb_id)));
        assert!(decoded_evs.contains(&UiEvent::Command(save_cmd)));

        // DragOp Begin -> Update -> Cancel clears active drag.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::DragOp {
                    id: child,
                    op: DragCommand::Begin {
                        pointer_x: 10.0,
                        pointer_y: 10.0,
                    },
                },
                UiCommand::DragOp {
                    id: child,
                    op: DragCommand::Update { dx: 10.0, dy: 0.0 },
                },
            ],
        )
        .unwrap();
        assert!(engine.active_drag_delta().is_some());
        exec.apply_batch(
            &mut engine,
            &[UiCommand::DragOp {
                id: child,
                op: DragCommand::Cancel,
            }],
        )
        .unwrap();
        assert_eq!(engine.active_drag_delta(), None);

        // Atomic unmount returns all engine tables to baseline.
        exec.apply_batch(&mut engine, &[UiCommand::RemoveSubtree { id: root }])
            .unwrap();
        assert_eq!(engine.table_counts(), baseline);
        assert_eq!(exec.node_id(root), None);
        assert_eq!(exec.node_id(child), None);
    }

    #[test]
    fn executor_v2_custom_paint_callback_and_ei01_floor() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let cb_id = CallbackId(77);
        let root = CommandNodeId(1);
        let btn = CommandNodeId(2);

        // Unbound DynamicRef MUST fail before mutating engine.
        let baseline = engine.table_counts();
        assert!(matches!(
            exec.apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: root,
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::SetModifiers {
                        id: root,
                        mode: ModifierMode::Replace,
                        ops: vec![ModifierOp::CustomPaint(CustomPaintSpec::DynamicRef(cb_id))],
                    },
                    UiCommand::Commit { root },
                ],
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(engine.table_counts(), baseline);

        // Register dynamic callback and apply with small button + HitSlop.
        let paint_cb: CustomPaintFn = Arc::new(|rect, _theme, tokens| {
            vec![SceneItem::Rect {
                rect,
                rgba: tokens.get(ColorRole::Accent),
                clip: None,
            }]
        });
        exec.register_custom_paint_callback(cb_id, paint_cb);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: btn,
                    kind: NodeKind::Button,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(200.0)),
                        ModifierOp::Height(SizeSpec::Fixed(200.0)),
                        ModifierOp::CustomPaint(CustomPaintSpec::DynamicRef(cb_id)),
                    ],
                },
                UiCommand::SetModifiers {
                    id: btn,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(16.0)),
                        ModifierOp::Height(SizeSpec::Fixed(16.0)),
                        ModifierOp::HitSlop(Insets::all(2.0)),
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("Icon".into()),
                    ],
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: btn,
                    index: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        let graph = ReactiveGraph::new();
        let root_node = exec.node_id(root).unwrap();
        engine.tick(&graph, root_node).unwrap();

        let min_hit = engine.adaptive_environment().primary_pointer.min_hit_px();
        let hit_rect = exec.effective_hit_rect(&engine, btn).unwrap();
        assert!(hit_rect.width >= min_hit);
        assert!(hit_rect.height >= min_hit);
    }

    #[test]
    fn fuic_and_fuev_reject_oversized_counts_and_bad_image_dimensions() {
        // Oversized FUIC count rejected without OOM/panic.
        let mut bogus_fuic = vec![b'F', b'U', b'I', b'C', 2, 0];
        bogus_fuic.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            decode_batch(&bogus_fuic),
            Err(FormaError::InvalidOperation { .. })
        ));

        // 4 bytes cannot hold 1 UiCommand (min 5 bytes).
        let mut short_fuic = vec![b'F', b'U', b'I', b'C', 2, 0];
        short_fuic.extend_from_slice(&1u32.to_le_bytes());
        short_fuic.extend_from_slice(&[CMD_COMMIT, 1, 0, 0]);
        assert!(decode_batch(&short_fuic).is_err());

        // Oversized FUEV count & sub-5-byte event rejected.
        let mut bogus_fuev = vec![b'F', b'U', b'E', b'V', 2, 0];
        bogus_fuev.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_events(&bogus_fuev).is_err());

        let mut short_fuev = vec![b'F', b'U', b'E', b'V', 2, 0];
        short_fuev.extend_from_slice(&1u32.to_le_bytes());
        short_fuev.extend_from_slice(&[EVT_CALLBACK, 1, 0, 0]);
        assert!(decode_events(&short_fuev).is_err());

        // ModifierOp count exceeding remaining / 2 rejected.
        let mut bad_ops = vec![b'F', b'U', b'I', b'C', 2, 0, 1, 0, 0, 0];
        bad_ops.extend_from_slice(&[CMD_SET_MODIFIERS, 1, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0]);
        assert!(decode_batch(&bad_ops).is_err());

        // SceneItem::Image with u32::MAX x u32::MAX and empty rgba rejected.
        let mut bad_img = vec![b'F', b'U', b'I', b'C', 2, 0, 1, 0, 0, 0];
        bad_img.extend_from_slice(&[
            CMD_SET_MODIFIERS,
            1,
            0,
            0,
            0,
            0,
            1,
            0,
            0,
            0,
            OP_CUSTOM_PAINT,
            0,
            1,
            0,
            0,
            0,
            5, // SceneItem::Image
        ]);
        for v in [0.0f32, 0.0, 10.0, 10.0] {
            bad_img.extend_from_slice(&v.to_le_bytes());
        }
        bad_img.extend_from_slice(&u32::MAX.to_le_bytes());
        bad_img.extend_from_slice(&u32::MAX.to_le_bytes());
        bad_img.extend_from_slice(&0u32.to_le_bytes()); // empty rgba
        bad_img.push(0); // ImageFit::Fill
        for v in [0.0f32; 4] {
            bad_img.extend_from_slice(&v.to_le_bytes());
        }
        bad_img.push(0); // no clip
        assert!(matches!(
            decode_batch(&bad_img),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn executor_v2_preflight_ax_name_subtree_remove_drag_end_and_last_root() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let baseline = engine.table_counts();

        // 1. Interactive AxRole with omitted AxName fails in pre-flight leaving table_counts unchanged.
        let omitted_name = vec![
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::Button,
                key: None,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(1),
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::AxRole(Role::Button)],
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];
        assert!(matches!(
            exec.apply_batch(&mut engine, &omitted_name),
            Err(FormaError::MissingAccessibleName { .. })
        ));
        assert_eq!(engine.table_counts(), baseline);

        // Setup parent -> child tree.
        let root = CommandNodeId(1);
        let child = CommandNodeId(2);
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: child,
                    kind: NodeKind::Button,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: child,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("OK".into()),
                    ],
                },
                UiCommand::InsertChild {
                    parent: root,
                    child,
                    index: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        // Append with interactive AxRole preserves existing AxName.
        exec.apply_batch(
            &mut engine,
            &[UiCommand::SetModifiers {
                id: child,
                mode: ModifierMode::Append,
                ops: vec![ModifierOp::AxRole(Role::Button)],
            }],
        )
        .unwrap();

        // 2. DragCommand::End without active Begin rejected; with Begin+Update emits final cumulative (dx, dy).
        assert!(matches!(
            exec.apply_batch(
                &mut engine,
                &[UiCommand::DragOp {
                    id: child,
                    op: DragCommand::End,
                }],
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        let _ = exec.drain_events();
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::DragOp {
                    id: child,
                    op: DragCommand::Begin {
                        pointer_x: 10.0,
                        pointer_y: 20.0,
                    },
                },
                UiCommand::DragOp {
                    id: child,
                    op: DragCommand::Update { dx: 15.0, dy: -6.0 },
                },
                UiCommand::DragOp {
                    id: child,
                    op: DragCommand::End,
                },
            ],
        )
        .unwrap();
        let drag_events = exec.drain_events();
        assert_eq!(
            drag_events.last(),
            Some(&UiEvent::Drag {
                node: child,
                phase: 2,
                dx: 15.0,
                dy: -6.0,
            })
        );

        // 3. [RemoveSubtree(root), SetModifiers(child, ...)] fails in pre-flight without unmounting root.
        let before_failed_remove = engine.table_counts();
        assert!(matches!(
            exec.apply_batch(
                &mut engine,
                &[
                    UiCommand::RemoveSubtree { id: root },
                    UiCommand::SetModifiers {
                        id: child,
                        mode: ModifierMode::Append,
                        ops: vec![ModifierOp::Opacity(0.5)],
                    },
                ],
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(engine.table_counts(), before_failed_remove);
        assert!(exec.node_id(root).is_some());
        assert!(exec.node_id(child).is_some());

        // 4. RemoveSubtree(last_root) clears last_root cleanly and subsequent Commit-less batch fails.
        exec.apply_batch(&mut engine, &[UiCommand::RemoveSubtree { id: root }])
            .unwrap();
        assert_eq!(exec.last_root, None);
        assert_eq!(engine.table_counts(), baseline);
        assert!(matches!(
            exec.apply_batch(
                &mut engine,
                &[UiCommand::CreateNode {
                    id: CommandNodeId(9),
                    kind: NodeKind::View,
                    key: None,
                }],
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(exec.node_id(CommandNodeId(9)), None);
    }

    #[test]
    fn executor_v2_exposes_command_id_of_and_root_command_id() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(7);
        assert_eq!(exec.root_command_id(), None);
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        let node = exec.node_id(root).unwrap();
        assert_eq!(exec.root_command_id(), Some(root));
        assert_eq!(exec.command_id_of(node), Some(root));
    }

    #[test]
    fn executor_v2_binds_and_clears_border_role_on_theme_change_and_replace() {
        let mut engine = test_engine();
        let graph = ReactiveGraph::new();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        let mut colors_a = [[10, 10, 10, 255]; forma_kernel::COLOR_ROLE_COUNT];
        colors_a[ColorRole::Border.index()] = [10, 20, 30, 255];
        let tokens_a = forma_kernel::ResolvedTokenSet::from_colors(colors_a);
        let mut colors_b = [[10, 10, 10, 255]; forma_kernel::COLOR_ROLE_COUNT];
        colors_b[ColorRole::Border.index()] = [200, 150, 100, 255];
        let tokens_b = forma_kernel::ResolvedTokenSet::from_colors(colors_b);
        let mut colors_c = [[10, 10, 10, 255]; forma_kernel::COLOR_ROLE_COUNT];
        colors_c[ColorRole::Border.index()] = [1, 2, 3, 255];
        let tokens_c = forma_kernel::ResolvedTokenSet::from_colors(colors_c);

        engine.set_resolved_tokens(tokens_a);
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Append,
                    ops: vec![ModifierOp::Border(BorderSpec::role(1.0, ColorRole::Border))],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        let node = exec.node_id(root).unwrap();
        engine.tick(&graph, node).unwrap();
        assert_eq!(engine.border(node).unwrap().color, [10, 20, 30, 255]);

        engine.set_resolved_tokens(tokens_b);
        engine.tick(&graph, node).unwrap();
        assert_eq!(engine.border(node).unwrap().color, [200, 150, 100, 255]);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        assert!(engine.border(node).is_none());

        engine.set_resolved_tokens(tokens_c);
        engine.tick(&graph, node).unwrap();
        assert!(engine.border(node).is_none());
    }

    #[test]
    fn executor_v2_dispatches_drag_and_gesture_events() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(3);
        let cmd = CommandId(41);
        let cb = CallbackId(52);
        let cb2 = CallbackId(63);
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::Button,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Append,
                    ops: vec![
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("Card".into()),
                        ModifierOp::Drag {
                            axis: GestureAxis::Horizontal,
                            threshold_dp: 8.0,
                            command: Some(cmd),
                            callback: Some(cb),
                        },
                        ModifierOp::Gesture {
                            kind: GestureKind::DoubleTap,
                            callback: cb2,
                        },
                    ],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        let node = exec.node_id(root).unwrap();
        exec.dispatch_gesture_outcomes(&[
            crate::input::GestureOutcome::Drag {
                node,
                phase: crate::input::GesturePhase::Changed,
                delta: Point { x: 12.0, y: 0.0 },
            },
            crate::input::GestureOutcome::DoubleTap {
                node,
                at: Point { x: 4.0, y: 4.0 },
            },
        ]);
        let events = exec.drain_events();
        assert!(events.contains(&UiEvent::Command(cmd)));
        assert!(events.contains(&UiEvent::Callback(cb)));
        assert!(events.contains(&UiEvent::Drag {
            node: root,
            phase: 1,
            dx: 12.0,
            dy: 0.0,
        }));
        assert!(events.contains(&UiEvent::Callback(cb2)));

        // Replace must clear both gesture_dispatch and GestureArena bindings.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        assert!(!engine.gestures_missing_a11y_fallback().contains(&node));
        exec.dispatch_gesture_outcomes(&[
            crate::input::GestureOutcome::Drag {
                node,
                phase: crate::input::GesturePhase::Changed,
                delta: Point { x: 5.0, y: 0.0 },
            },
            crate::input::GestureOutcome::DoubleTap {
                node,
                at: Point { x: 4.0, y: 4.0 },
            },
        ]);
        assert!(exec.drain_events().is_empty());
    }

    #[test]
    fn executor_v2_enforces_max_nodes_and_reclaims_on_remove_subtree() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::with_max_nodes(2);
        let root = CommandNodeId(1);
        let child = CommandNodeId(2);
        let third = CommandNodeId(3);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: child,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child,
                    index: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        assert_eq!(exec.node_count(), 2);

        // Duplicate ID must report duplicate error *before* max_nodes limit check.
        let dup_err = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: child,
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::Commit { root },
                ],
            )
            .unwrap_err();
        assert!(
            matches!(dup_err, FormaError::InvalidOperation { ref reason } if reason.contains("duplicate CommandNodeId")),
            "expected duplicate error, got {dup_err:?}"
        );
        assert_eq!(exec.node_count(), 2);

        // Fresh 3rd node exceeds max_nodes and leaves node_count untouched.
        let limit_err = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: third,
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::Commit { root },
                ],
            )
            .unwrap_err();
        assert!(matches!(limit_err, FormaError::InvalidOperation { .. }));
        assert_eq!(exec.node_count(), 2);
        assert_eq!(exec.node_id(third), None);

        // Removing 1 subtree reclaims capacity for a new node.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::RemoveSubtree { id: child },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        assert_eq!(exec.node_count(), 1);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: third,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: third,
                    index: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        assert_eq!(exec.node_count(), 2);
    }

    #[test]
    fn executor_v2_keeps_background_and_foreground_independent_and_clears_on_replace() {
        let mut engine = test_engine();
        let mut colors = [[0, 0, 0, 0]; forma_kernel::COLOR_ROLE_COUNT];
        colors[ColorRole::Surface.index()] = [12, 34, 56, 255];
        engine.set_resolved_tokens(forma_kernel::ResolvedTokenSet::from_colors(colors));

        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::Text,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Append,
                    ops: vec![
                        ModifierOp::Background(ColorSpec::Role {
                            role: ColorRole::Surface,
                            fallback: None,
                        }),
                        ModifierOp::Background(ColorSpec::Literal([240, 240, 245, 255])),
                        ModifierOp::Foreground(ColorSpec::Literal([10, 20, 30, 255])),
                        ModifierOp::BindCallback {
                            event: CallbackEvent::Click,
                            id: CallbackId(7),
                        },
                    ],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        let node = exec.node_id(root).unwrap();
        assert_eq!(engine.node_color(node), Some([240, 240, 245, 255]));
        assert_eq!(engine.color_role(node), None);
        assert_eq!(engine.node_ink_color(node), Some([10, 20, 30, 255]));
        assert_eq!(engine.ink_color(node), [10, 20, 30, 255]);
        assert!(exec.listener_count() > 0);

        engine.bind_surface_material(
            node,
            Some(forma_kernel::ResolvedMaterial {
                color: [100, 110, 120, 255],
                border: None,
            }),
        );
        assert!(engine.surface_material(node).is_some());

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        assert!(engine.surface_material(node).is_none());
        assert_eq!(engine.node_color(node), None);
        assert_eq!(engine.node_ink_color(node), None);
        assert_eq!(exec.listener_count(), 0);
    }

    #[test]
    fn executor_v2_title_role_matches_design_typography_20px() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::Text,
                    key: None,
                },
                UiCommand::SetText {
                    id: root,
                    text: "Heading".into(),
                    role_discriminant: 2,
                    multiline: false,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        let node = exec.node_id(root).unwrap();
        let leaf = engine.leaf_text(node).unwrap();
        assert_eq!(leaf.font_size, 20.0);
        assert_eq!(leaf.weight, 600);
    }

    #[test]
    fn executor_v2_rejects_multiselectable_on_non_list_atomically() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        let btn = CommandNodeId(2);
        let err = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: root,
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::SetModifiers {
                        id: root,
                        mode: ModifierMode::Replace,
                        ops: vec![
                            ModifierOp::AxRole(Role::ListItem),
                            ModifierOp::AxName("item".into()),
                            ModifierOp::AxStates {
                                set: AxStates::MULTISELECTABLE,
                                clear: AxStates::default(),
                            },
                        ],
                    },
                    UiCommand::Commit { root },
                ],
            )
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("`multiselectable` requires role \"list\""),
            "{err}"
        );
        assert_eq!(exec.node_count(), 0);

        // Non-View CreateNode kind is also rejected even with AxRole(Role::List).
        let err_kind = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: btn,
                        kind: NodeKind::Button,
                        key: None,
                    },
                    UiCommand::SetModifiers {
                        id: btn,
                        mode: ModifierMode::Replace,
                        ops: vec![
                            ModifierOp::AxRole(Role::List),
                            ModifierOp::AxName("btn".into()),
                            ModifierOp::AxStates {
                                set: AxStates::MULTISELECTABLE,
                                clear: AxStates::default(),
                            },
                        ],
                    },
                    UiCommand::Commit { root: btn },
                ],
            )
            .unwrap_err();
        assert!(
            err_kind
                .to_string()
                .contains("`multiselectable` requires role \"list\""),
            "{err_kind}"
        );
        assert_eq!(exec.node_count(), 0);

        // Live Role::List View accepts MULTISELECTABLE, then rejects downgrade to Generic with MULTISELECTABLE.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::AxRole(Role::List),
                        ModifierOp::AxName("list".into()),
                    ],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Append,
                    ops: vec![ModifierOp::AxStates {
                        set: AxStates::MULTISELECTABLE,
                        clear: AxStates::default(),
                    }],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        assert!(
            engine
                .is_multiselectable(exec.node_id(root).unwrap())
                .unwrap()
        );

        let err_live = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::SetModifiers {
                        id: root,
                        mode: ModifierMode::Replace,
                        ops: vec![
                            ModifierOp::AxRole(Role::Generic),
                            ModifierOp::AxName("generic".into()),
                            ModifierOp::AxStates {
                                set: AxStates::MULTISELECTABLE,
                                clear: AxStates::default(),
                            },
                        ],
                    },
                    UiCommand::Commit { root },
                ],
            )
            .unwrap_err();
        assert!(
            err_live
                .to_string()
                .contains("`multiselectable` requires role \"list\""),
            "{err_live}"
        );
        assert_eq!(
            engine.ax().role(exec.node_id(root).unwrap()).unwrap(),
            Role::List
        );
    }

    #[test]
    fn executor_v2_normalizes_and_switches_single_select_list_items() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let list = CommandNodeId(1);
        let a = CommandNodeId(2);
        let b = CommandNodeId(3);

        // Initial commit with two selected items in a single-select list keeps only the first.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: list,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: list,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::AxRole(Role::List),
                        ModifierOp::AxName("items".into()),
                    ],
                },
                UiCommand::CreateNode {
                    id: a,
                    kind: NodeKind::View,
                    key: Some("a".into()),
                },
                UiCommand::SetModifiers {
                    id: a,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::AxRole(Role::ListItem),
                        ModifierOp::AxName("A".into()),
                        ModifierOp::AxStates {
                            set: AxStates::SELECTED,
                            clear: AxStates::default(),
                        },
                    ],
                },
                UiCommand::CreateNode {
                    id: b,
                    kind: NodeKind::View,
                    key: Some("b".into()),
                },
                UiCommand::SetModifiers {
                    id: b,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::AxRole(Role::ListItem),
                        ModifierOp::AxName("B".into()),
                        ModifierOp::AxStates {
                            set: AxStates::SELECTED,
                            clear: AxStates::default(),
                        },
                    ],
                },
                UiCommand::InsertChild {
                    parent: list,
                    child: a,
                    index: None,
                },
                UiCommand::InsertChild {
                    parent: list,
                    child: b,
                    index: None,
                },
                UiCommand::Commit { root: list },
            ],
        )
        .unwrap();
        let list_node = exec.node_id(list).unwrap();
        let a_node = exec.node_id(a).unwrap();
        let b_node = exec.node_id(b).unwrap();
        assert_eq!(engine.selection(list_node).unwrap(), vec![a_node]);

        // Selecting existing item B in single-select mode clears A.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::SetModifiers {
                    id: b,
                    mode: ModifierMode::Append,
                    ops: vec![ModifierOp::AxStates {
                        set: AxStates::SELECTED,
                        clear: AxStates::default(),
                    }],
                },
                UiCommand::Commit { root: list },
            ],
        )
        .unwrap();
        assert_eq!(engine.selection(list_node).unwrap(), vec![b_node]);

        // Overlapping set+clear SELECTED respects clear-wins precedence.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::SetModifiers {
                    id: b,
                    mode: ModifierMode::Append,
                    ops: vec![ModifierOp::AxStates {
                        set: AxStates::SELECTED,
                        clear: AxStates::SELECTED,
                    }],
                },
                UiCommand::Commit { root: list },
            ],
        )
        .unwrap();
        assert!(engine.selection(list_node).unwrap().is_empty());
    }

    #[test]
    fn executor_v2_append_empty_ax_name_on_existing_interactive_node_is_atomic() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        let btn = CommandNodeId(2);
        let sibling = CommandNodeId(3);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: btn,
                    kind: NodeKind::Button,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: btn,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("Submit".into()),
                    ],
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: btn,
                    index: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        let baseline = engine.table_counts();
        let btn_node = exec.node_id(btn).unwrap();
        let err = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: sibling,
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::SetModifiers {
                        id: btn,
                        mode: ModifierMode::Append,
                        ops: vec![ModifierOp::AxName("".into())],
                    },
                    UiCommand::Commit { root },
                ],
            )
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::MissingAccessibleName { node } if node == btn_node
        ));
        assert_eq!(engine.table_counts(), baseline);
        assert_eq!(exec.node_id(sibling), None);
        assert_eq!(engine.ax().name(btn_node).unwrap(), "Submit");

        // Pre-flight also rejects cycles against both live tree and earlier batch edges.
        let cycle_err = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: sibling,
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::InsertChild {
                        parent: btn,
                        child: root,
                        index: None,
                    },
                    UiCommand::Commit { root },
                ],
            )
            .unwrap_err();
        assert!(matches!(cycle_err, FormaError::InvalidOperation { .. }));
        assert_eq!(engine.table_counts(), baseline);
        assert_eq!(exec.node_id(sibling), None);
    }

    #[test]
    fn clip_after_scroll_preserves_scroll_axis_and_hides_visible_axis() {
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Scroll {
                            axis: ScrollAxis::Vertical,
                            offset: None,
                        },
                        ModifierOp::Clip(ClipShape::Rect),
                    ],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        let style = engine.style(exec.node_id(root).unwrap()).unwrap();
        assert_eq!(style.overflow.x, Overflow::Hidden);
        assert_eq!(style.overflow.y, Overflow::Scroll);
    }

    #[test]
    fn callback_event_mapping_does_not_alias_distinct_events() {
        assert_eq!(
            callback_event_to_engine_event(CallbackEvent::Click),
            Some(EventType::Click)
        );
        assert_eq!(
            callback_event_to_engine_event(CallbackEvent::Input),
            Some(EventType::Input)
        );
        for unmapped in [
            CallbackEvent::DoubleClick,
            CallbackEvent::LongPress,
            CallbackEvent::Submit,
            CallbackEvent::HoverEnter,
            CallbackEvent::HoverLeave,
            CallbackEvent::Drag,
            CallbackEvent::Focus,
            CallbackEvent::Blur,
        ] {
            assert_eq!(
                callback_event_to_engine_event(unmapped),
                None,
                "{unmapped:?} must not alias an unrelated EventType"
            );
        }
    }

    #[test]
    fn create_node_batch_rejects_guarded_phase() {
        use forma_kernel::FramePhase;

        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        engine.begin_frame_guard().unwrap();
        engine
            .advance_phase_guard(FramePhase::ReactiveFlush)
            .unwrap();
        engine
            .advance_phase_guard(FramePhase::TreeAdaptiveResolve)
            .unwrap();
        engine
            .advance_phase_guard(FramePhase::LayoutTextCoPass)
            .unwrap();

        let root = CommandNodeId(1);
        let err = exec
            .apply_batch(
                &mut engine,
                &[
                    UiCommand::CreateNode {
                        id: root,
                        kind: NodeKind::View,
                        key: None,
                    },
                    UiCommand::Commit { root },
                ],
            )
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::GuardViolation(FramePhase::LayoutTextCoPass)
        );
        assert_eq!(exec.node_count(), 0);
        engine.end_frame_guard();
    }

    #[test]
    fn shortcut_modifier_wires_into_frame_engine() {
        use forma_kernel::InputSource;

        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        let cmd = CommandId::from_name("file.confirm");
        let chord = KeyChord {
            primary: true,
            shift: true,
            alt: true,
            key: Key::Enter,
        };
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![ModifierOp::Shortcut {
                        chord,
                        command: cmd,
                    }],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        let root_node = exec.node_id(root).unwrap();
        assert!(!exec.unapplied_modifiers(root_node).contains(&"shortcuts"));
        let expected_mods = key_chord_modifiers(chord);
        assert_eq!(
            engine.dispatch_key_modifiers("Enter", expected_mods, true, InputSource::Human),
            Some(cmd)
        );
        assert_eq!(engine.drain_triggered_shortcuts(), vec![cmd]);
    }

    #[test]
    fn all_ten_modifier_fields_are_backed_and_cleared_on_replace_and_unmount() {
        let mut engine = test_engine();
        let baseline = engine.table_counts();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);
        let ops = vec![
            ModifierOp::ContentClamp { max_ch: 64 },
            ModifierOp::Opacity(0.5),
            ModifierOp::ZIndex(3),
            ModifierOp::WhenState {
                state: VisualStateSelector::Focused,
                ops: vec![ModifierOp::Opacity(0.8)],
            },
            ModifierOp::AgentAction {
                name: "export".into(),
                description: "Export report".into(),
                risk: RiskTier::ReadOnly,
            },
            ModifierOp::Cursor(CursorKind::Pointer),
            ModifierOp::AxLive(LiveRegion::Polite),
            ModifierOp::FocusOrder(1),
            ModifierOp::Focusable(true),
            ModifierOp::Transition(ModifierTransition::LinearMs {
                property_mask: TRANSITION_OPACITY,
                duration_ms: 150,
            }),
        ];

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        let root_node = exec.node_id(root).unwrap();
        assert_eq!(exec.unapplied_modifiers(root_node), &[] as &[&str]);
        assert_eq!(engine.content_clamp_ch(root_node), Some(64));
        assert!((engine.opacity(root_node) - 0.5).abs() < f32::EPSILON);
        assert_eq!(engine.z_index(root_node), Some(3));
        assert_eq!(engine.cursor(root_node), Some(CursorKind::Pointer));
        assert_eq!(engine.ax_live(root_node), Some(LiveRegion::Polite));
        assert_eq!(engine.focus_order(root_node), Some(1));
        assert_eq!(engine.focusable(root_node), Some(true));
        assert_eq!(engine.transitions(root_node).len(), 1);
        assert_eq!(engine.when_state(root_node).len(), 1);
        assert_eq!(engine.agent_actions(root_node).len(), 1);

        // Append merges vec fields without duplicating unapplied entries.
        exec.apply_batch(
            &mut engine,
            &[UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Append,
                ops: vec![
                    ModifierOp::Opacity(0.25),
                    ModifierOp::Cursor(CursorKind::Grab),
                ],
            }],
        )
        .unwrap();
        assert_eq!(exec.unapplied_modifiers(root_node), &[] as &[&str]);
        assert!((engine.opacity(root_node) - 0.25).abs() < f32::EPSILON);
        assert_eq!(engine.cursor(root_node), Some(CursorKind::Grab));

        // Replace with layout-only modifier resets all 10 backed fields.
        exec.apply_batch(
            &mut engine,
            &[UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::Width(SizeSpec::Fixed(100.0))],
            }],
        )
        .unwrap();
        assert_eq!(engine.content_clamp_ch(root_node), None);
        assert!((engine.opacity(root_node) - 1.0).abs() < f32::EPSILON);
        assert_eq!(engine.z_index(root_node), None);
        assert_eq!(engine.cursor(root_node), None);
        assert_eq!(engine.ax_live(root_node), None);
        assert_eq!(engine.focus_order(root_node), None);
        assert_eq!(engine.focusable(root_node), None);
        assert!(engine.transitions(root_node).is_empty());
        assert!(engine.when_state(root_node).is_empty());
        assert!(engine.agent_actions(root_node).is_empty());

        // RemoveSubtree clears every table and generational reuse does not inherit stale state.
        exec.apply_batch(
            &mut engine,
            &[UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Append,
                ops: vec![
                    ModifierOp::ContentClamp { max_ch: 40 },
                    ModifierOp::Opacity(0.4),
                    ModifierOp::ZIndex(5),
                    ModifierOp::Cursor(CursorKind::Grab),
                    ModifierOp::Focusable(false),
                    ModifierOp::FocusOrder(-2),
                    ModifierOp::AxLive(LiveRegion::Assertive),
                    ModifierOp::Transition(ModifierTransition::LinearMs {
                        property_mask: TRANSITION_OPACITY,
                        duration_ms: 80,
                    }),
                    ModifierOp::WhenState {
                        state: VisualStateSelector::Focused,
                        ops: vec![ModifierOp::Opacity(0.9)],
                    },
                    ModifierOp::AgentAction {
                        name: "delete".into(),
                        description: "Delete item".into(),
                        risk: RiskTier::Destructive,
                    },
                ],
            }],
        )
        .unwrap();
        let old_slot = root_node.index;
        exec.apply_batch(&mut engine, &[UiCommand::RemoveSubtree { id: root }])
            .unwrap();
        assert_eq!(engine.table_counts(), baseline);

        let reused = engine.create_node();
        assert_eq!(reused.index, old_slot);
        assert_ne!(reused.generation, root_node.generation);
        assert_eq!(engine.content_clamp_ch(reused), None);
        assert!((engine.opacity(reused) - 1.0).abs() < f32::EPSILON);
        assert_eq!(engine.z_index(reused), None);
        assert_eq!(engine.cursor(reused), None);
        assert_eq!(engine.focusable(reused), None);
        assert_eq!(engine.focus_order(reused), None);
        assert_eq!(engine.ax_live(reused), None);
        assert!(engine.transitions(reused).is_empty());
        assert!(engine.when_state(reused).is_empty());
        assert!(engine.agent_actions(reused).is_empty());
    }

    #[test]
    fn frame_engine_consumes_opacity_z_index_clamp_cursor_focus_transitions_and_when_state() {
        let mut engine = test_engine();
        engine.set_locale("en-US");
        let graph = ReactiveGraph::new();
        let mut exec = UiCommandExecutor::new();

        let root = CommandNodeId(1);
        let back = CommandNodeId(2);
        let front = CommandNodeId(3);
        let text_child = CommandNodeId(4);
        let extra_focus = CommandNodeId(5);
        let skip_btn = CommandNodeId(6);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: back,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: front,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: text_child,
                    kind: NodeKind::Text,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: extra_focus,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: skip_btn,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(400.0)),
                        ModifierOp::Height(SizeSpec::Fixed(300.0)),
                        ModifierOp::Cursor(CursorKind::Grab),
                        ModifierOp::Transition(ModifierTransition::LinearMs {
                            property_mask: TRANSITION_OPACITY,
                            duration_ms: 120,
                        }),
                    ],
                },
                UiCommand::SetModifiers {
                    id: back,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(100.0)),
                        ModifierOp::Height(SizeSpec::Fixed(100.0)),
                        ModifierOp::ZIndex(10),
                        ModifierOp::Opacity(0.5),
                        ModifierOp::Background(ColorSpec::Literal([200, 0, 0, 255])),
                        ModifierOp::WhenState {
                            state: VisualStateSelector::Focused,
                            ops: vec![ModifierOp::Background(ColorSpec::Literal([0, 200, 0, 255]))],
                        },
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("back".into()),
                        ModifierOp::FocusOrder(2),
                    ],
                },
                UiCommand::SetModifiers {
                    id: front,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(100.0)),
                        ModifierOp::Height(SizeSpec::Fixed(100.0)),
                        ModifierOp::ZIndex(1),
                        ModifierOp::Background(ColorSpec::Literal([0, 0, 200, 255])),
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("front".into()),
                        ModifierOp::FocusOrder(3),
                    ],
                },
                UiCommand::SetModifiers {
                    id: text_child,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(300.0)),
                        ModifierOp::Height(SizeSpec::Fixed(20.0)),
                        ModifierOp::ContentClamp { max_ch: 10 },
                        ModifierOp::AxLive(LiveRegion::Polite),
                    ],
                },
                UiCommand::SetModifiers {
                    id: extra_focus,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(20.0)),
                        ModifierOp::Height(SizeSpec::Fixed(20.0)),
                        ModifierOp::AxRole(Role::Text),
                        ModifierOp::AxName("focusable-text".into()),
                        ModifierOp::Focusable(true),
                        ModifierOp::FocusOrder(1),
                    ],
                },
                UiCommand::SetModifiers {
                    id: skip_btn,
                    mode: ModifierMode::Replace,
                    ops: vec![
                        ModifierOp::Width(SizeSpec::Fixed(20.0)),
                        ModifierOp::Height(SizeSpec::Fixed(20.0)),
                        ModifierOp::AxRole(Role::Button),
                        ModifierOp::AxName("skip".into()),
                        ModifierOp::Focusable(false),
                    ],
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: back,
                    index: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: front,
                    index: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: text_child,
                    index: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: extra_focus,
                    index: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: skip_btn,
                    index: None,
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        let root_n = exec.node_id(root).unwrap();
        let back_n = exec.node_id(back).unwrap();
        let front_n = exec.node_id(front).unwrap();
        let text_n = exec.node_id(text_child).unwrap();
        let extra_n = exec.node_id(extra_focus).unwrap();
        let skip_n = exec.node_id(skip_btn).unwrap();
        // Overlap back and front at (0, 0) via absolute positioning (ModifierOp::Margin forbids negatives).
        engine
            .set_style_mut(front_n, |s| s.position = forma_layout::Position::Absolute)
            .unwrap();
        engine
            .set_style_mut(back_n, |s| s.position = forma_layout::Position::Absolute)
            .unwrap();

        engine.tick(&graph, root_n).unwrap();

        // z_index: back (10) paints after front (1) and wins hit testing on overlap.
        assert!(engine.paint_order(back_n).unwrap() > engine.paint_order(front_n).unwrap());
        assert_eq!(
            engine
                .hit_test_scrolled(root_n, Point { x: 10.0, y: 10.0 })
                .unwrap(),
            Some(back_n)
        );

        // opacity: back fill alpha is multiplied by 0.5.
        let scene = engine.record_scene(root_n).unwrap();
        assert!(
            scene.items.iter().any(|item| matches!(
                item,
                SceneItem::Rect { rgba, .. } if rgba[0] == 200 && rgba[1] == 0 && rgba[3] == 128
            )),
            "expected half-alpha rect for back node, got {:?}",
            scene.items
        );

        // when_state: focusing `back` switches fill color to green (still multiplied by 0.5 opacity).
        engine.set_focus(Some(back_n)).unwrap();
        let focused_scene = engine.record_scene(root_n).unwrap();
        assert!(
            focused_scene.items.iter().any(|item| matches!(
                item,
                SceneItem::Rect { rgba, .. } if rgba[0] == 0 && rgba[1] == 200 && rgba[3] == 128
            )),
            "expected focused when_state green fill, got {:?}",
            focused_scene.items
        );

        // content_clamp_ch: 10ch * 16px * 0.6 = 96px caps width from 300px.
        let clamped_rect = engine.world_rect(text_n).unwrap();
        assert!(
            clamped_rect.width <= 96.5,
            "expected clamped width <= 96.5, got {}",
            clamped_rect.width
        );

        // cursor inheritance via effective_cursor.
        assert_eq!(engine.effective_cursor(text_n), CursorKind::Grab);

        // focusable + focus_order: extra (1) -> back (2) -> front (3), skipping skip_btn (false).
        engine.set_focus(None).unwrap();
        engine.focus_step(root_n, true).unwrap();
        assert_eq!(engine.focus(), Some(extra_n));
        engine.focus_step(root_n, true).unwrap();
        assert_eq!(engine.focus(), Some(back_n));
        engine.focus_step(root_n, true).unwrap();
        assert_eq!(engine.focus(), Some(front_n));
        engine.focus_step(root_n, true).unwrap();
        assert_eq!(engine.focus(), Some(extra_n));
        assert_ne!(engine.focus(), Some(skip_n));

        // ax_live query.
        assert_eq!(engine.ax_live_entries(), vec![(text_n, LiveRegion::Polite)]);

        // transitions: root declared TRANSITION_OPACITY only (no spatial offset).
        engine.begin_enter_transition(root_n);
        assert!(engine.motion_active());
        engine.step_motion(0.016);
        let root_rect = engine.world_rect(root_n).unwrap();
        assert_eq!(root_rect.y, 0.0);
    }

    #[test]
    fn append_opacity_one_resets_prior_translucent_opacity() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);

        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Append,
                    ops: vec![ModifierOp::Opacity(0.4)],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        let root_node = exec.node_id(root).unwrap();
        assert!((engine.opacity(root_node) - 0.4).abs() < f32::EPSILON);

        exec.apply_batch(
            &mut engine,
            &[UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Append,
                ops: vec![ModifierOp::Opacity(1.0)],
            }],
        )
        .unwrap();
        assert!(
            (engine.opacity(root_node) - 1.0).abs() < f32::EPSILON,
            "expected Append([Opacity(1.0)]) to reset opacity, got {}",
            engine.opacity(root_node)
        );

        // Append without Opacity must preserve existing opacity.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Append,
                    ops: vec![ModifierOp::Opacity(0.3)],
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Append,
                    ops: vec![ModifierOp::ZIndex(2)],
                },
            ],
        )
        .unwrap();
        assert!((engine.opacity(root_node) - 0.3).abs() < f32::EPSILON);
    }

    #[test]
    fn when_state_surfaces_unbacked_selectors_and_ops_truthfully() {
        let mut engine = test_engine();
        let mut exec = UiCommandExecutor::new();
        let root = CommandNodeId(1);

        // Backed selector + backed visual op reports empty unapplied_modifiers.
        exec.apply_batch(
            &mut engine,
            &[
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![ModifierOp::WhenState {
                        state: VisualStateSelector::Focused,
                        ops: vec![
                            ModifierOp::Opacity(0.8),
                            ModifierOp::Background(ColorSpec::Literal([10, 20, 30, 255])),
                            ModifierOp::CornerRadius(RadiusSpec::Explicit([4.0; 4])),
                        ],
                    }],
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();
        let root_node = exec.node_id(root).unwrap();
        assert_eq!(exec.unapplied_modifiers(root_node), &[] as &[&str]);

        // Unbacked selector (Hovered / Pressed / Error) honestly surfaces "when_state".
        for selector in [
            VisualStateSelector::Hovered,
            VisualStateSelector::Pressed,
            VisualStateSelector::Error,
        ] {
            exec.apply_batch(
                &mut engine,
                &[UiCommand::SetModifiers {
                    id: root,
                    mode: ModifierMode::Replace,
                    ops: vec![ModifierOp::WhenState {
                        state: selector,
                        ops: vec![ModifierOp::Opacity(0.6)],
                    }],
                }],
            )
            .unwrap();
            assert!(
                exec.unapplied_modifiers(root_node).contains(&"when_state"),
                "expected {selector:?} to surface unapplied \"when_state\""
            );
        }

        // Backed selector with an unbacked inner op also honestly surfaces "when_state".
        exec.apply_batch(
            &mut engine,
            &[UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::WhenState {
                    state: VisualStateSelector::Focused,
                    ops: vec![ModifierOp::ZIndex(5)],
                }],
            }],
        )
        .unwrap();
        assert!(exec.unapplied_modifiers(root_node).contains(&"when_state"));

        // Replacing with a backed rule clears "when_state".
        exec.apply_batch(
            &mut engine,
            &[UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::WhenState {
                    state: VisualStateSelector::Disabled,
                    ops: vec![ModifierOp::Opacity(0.5)],
                }],
            }],
        )
        .unwrap();
        assert_eq!(exec.unapplied_modifiers(root_node), &[] as &[&str]);
    }

    #[test]
    fn ir_roundtrip_native_view_slot_and_rejects_invalid_fields() {
        use forma_kernel::{MAX_OCCLUDING_RECTS, NativeViewId, NativeViewSlot};

        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 4,
                generation: 7,
            },
            rect: Rect {
                x: 12.5,
                y: 24.0,
                width: 160.0,
                height: 90.0,
            },
            clip_radius: 10.0,
            clip_rect: Some(Rect {
                x: 10.0,
                y: 20.0,
                width: 150.0,
                height: 70.0,
            }),
            z_order: -3,
            occluding_rects: vec![Rect {
                x: 30.0,
                y: 30.0,
                width: 40.0,
                height: 20.0,
            }],
        };
        let item = SceneItem::NativeViewSlot(slot.clone());
        let mut w = WireWriter { buf: Vec::new() };
        encode_scene_item(&mut w, &item).unwrap();
        let mut r = WireReader::new(&w.buf);
        let decoded = decode_scene_item(&mut r).unwrap();
        assert_eq!(decoded, item);
        assert_eq!(r.remaining(), 0);

        // Reject invalid fields: NaN rect, negative clip_radius, generation == 0, excess occluders.
        let mut bad_nan = slot.clone();
        bad_nan.rect.x = f32::NAN;
        assert!(
            encode_scene_item(
                &mut WireWriter { buf: Vec::new() },
                &SceneItem::NativeViewSlot(bad_nan),
            )
            .is_err()
        );

        let mut bad_r = slot.clone();
        bad_r.clip_radius = -1.0;
        assert!(
            encode_scene_item(
                &mut WireWriter { buf: Vec::new() },
                &SceneItem::NativeViewSlot(bad_r),
            )
            .is_err()
        );

        let mut bad_gen = slot.clone();
        bad_gen.view_id.generation = 0;
        assert!(
            encode_scene_item(
                &mut WireWriter { buf: Vec::new() },
                &SceneItem::NativeViewSlot(bad_gen),
            )
            .is_err()
        );

        let mut bad_occ = slot;
        bad_occ.occluding_rects = vec![
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            };
            MAX_OCCLUDING_RECTS + 1
        ];
        assert!(
            encode_scene_item(
                &mut WireWriter { buf: Vec::new() },
                &SceneItem::NativeViewSlot(bad_occ),
            )
            .is_err()
        );
    }

    #[test]
    fn wide_rect_ir_roundtrip_and_validation() {
        use forma_kernel::{ColorSpace, WideColor};

        for space in [
            ColorSpace::Srgb,
            ColorSpace::SrgbLinear,
            ColorSpace::DisplayP3,
            ColorSpace::ExtendedLinear,
        ] {
            let item = SceneItem::WideRect {
                rect: Rect {
                    x: 4.0,
                    y: 8.0,
                    width: 32.0,
                    height: 16.0,
                },
                radii: [2.0, 3.0, 4.0, 5.0],
                color: WideColor {
                    space,
                    r: 2.25,
                    g: -0.1,
                    b: 0.5,
                    alpha: 0.75,
                },
                clip: Some(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                }),
            };
            let mut w = WireWriter { buf: Vec::new() };
            encode_scene_item(&mut w, &item).expect("encode wide rect");
            assert_eq!(w.buf[0], 10);
            let mut r = WireReader {
                bytes: &w.buf,
                pos: 0,
            };
            assert_eq!(decode_scene_item(&mut r).expect("decode wide rect"), item);

            // Corrupt color_space byte -> reject cleanly.
            let mut bad_bytes = w.buf.clone();
            bad_bytes[1 + 16 + 16] = 99;
            let mut r_bad = WireReader {
                bytes: &bad_bytes,
                pos: 0,
            };
            assert!(decode_scene_item(&mut r_bad).is_err());
        }

        // Non-finite component rejected on both encode and decode.
        let nan_item = SceneItem::WideRect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            radii: [0.0; 4],
            color: WideColor {
                space: ColorSpace::ExtendedLinear,
                r: f32::NAN,
                g: 0.0,
                b: 0.0,
                alpha: 1.0,
            },
            clip: None,
        };
        assert!(encode_scene_item(&mut WireWriter { buf: Vec::new() }, &nan_item).is_err());
    }

    #[test]
    fn grid_modifier_op_roundtrips_and_rejects_invalid_tracks() {
        use crate::ir_schema::{GridAutoFlowMode, GridSpec, GridTrack, MAX_GRID_TRACKS};

        for flow in [
            GridAutoFlowMode::Row,
            GridAutoFlowMode::Column,
            GridAutoFlowMode::RowDense,
            GridAutoFlowMode::ColumnDense,
        ] {
            let spec = GridSpec {
                columns: vec![
                    GridTrack::Px(100.0),
                    GridTrack::Percent(0.25),
                    GridTrack::Fr(1.0),
                    GridTrack::Auto,
                    GridTrack::MinContent,
                    GridTrack::MaxContent,
                ],
                rows: vec![GridTrack::Px(40.0), GridTrack::Fr(2.0)],
                auto_flow: flow,
            };
            let batch = vec![UiCommand::SetModifiers {
                id: CommandNodeId(1),
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::Grid(spec.clone())],
            }];
            let bytes = encode_batch(&batch).unwrap();
            let decoded = decode_batch(&bytes).unwrap();
            assert_eq!(decoded, batch);
        }

        // Encode rejects > MAX_GRID_TRACKS.
        let too_many = GridSpec {
            columns: vec![GridTrack::Fr(1.0); MAX_GRID_TRACKS + 1],
            rows: vec![],
            auto_flow: GridAutoFlowMode::Row,
        };
        assert!(
            encode_batch(&[UiCommand::SetModifiers {
                id: CommandNodeId(1),
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::Grid(too_many)],
            }])
            .is_err()
        );

        // Encode rejects negative and NaN tracks.
        for bad_track in [
            GridTrack::Px(-1.0),
            GridTrack::Percent(f32::NAN),
            GridTrack::Fr(f32::INFINITY),
        ] {
            assert!(
                encode_batch(&[UiCommand::SetModifiers {
                    id: CommandNodeId(1),
                    mode: ModifierMode::Replace,
                    ops: vec![ModifierOp::Grid(GridSpec {
                        columns: vec![bad_track],
                        rows: vec![],
                        auto_flow: GridAutoFlowMode::Row,
                    })],
                }])
                .is_err()
            );
        }

        // Decode rejects > MAX_GRID_TRACKS and invalid track tag.
        let mut raw_too_many = Vec::from(*FUIC_MAGIC);
        raw_too_many.push(FUIC_VERSION);
        raw_too_many.push(FUIC_FLAGS_DEFAULT);
        raw_too_many.extend_from_slice(&1u32.to_le_bytes()); // 1 cmd
        raw_too_many.push(CMD_SET_MODIFIERS);
        raw_too_many.extend_from_slice(&1u32.to_le_bytes()); // node id
        raw_too_many.push(0); // Replace
        raw_too_many.extend_from_slice(&1u32.to_le_bytes()); // 1 op
        raw_too_many.push(OP_GRID);
        raw_too_many.push(0); // Row
        raw_too_many.extend_from_slice(&((MAX_GRID_TRACKS + 1) as u16).to_le_bytes());
        raw_too_many.extend(std::iter::repeat_n(3u8, MAX_GRID_TRACKS + 1)); // Auto
        raw_too_many.extend_from_slice(&0u16.to_le_bytes());
        assert!(decode_batch(&raw_too_many).is_err());

        let mut raw_bad_tag = Vec::from(*FUIC_MAGIC);
        raw_bad_tag.push(FUIC_VERSION);
        raw_bad_tag.push(FUIC_FLAGS_DEFAULT);
        raw_bad_tag.extend_from_slice(&1u32.to_le_bytes());
        raw_bad_tag.push(CMD_SET_MODIFIERS);
        raw_bad_tag.extend_from_slice(&1u32.to_le_bytes());
        raw_bad_tag.push(0);
        raw_bad_tag.extend_from_slice(&1u32.to_le_bytes());
        raw_bad_tag.push(OP_GRID);
        raw_bad_tag.push(0);
        raw_bad_tag.extend_from_slice(&1u16.to_le_bytes());
        raw_bad_tag.push(9); // invalid track tag
        raw_bad_tag.extend_from_slice(&0u16.to_le_bytes());
        assert!(decode_batch(&raw_bad_tag).is_err());
    }

    #[test]
    fn apply_bytes_rollback_safe_preserves_tree_on_malformed_or_mid_commit_error() {
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let mut exec = UiCommandExecutor::new();

        let initial = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKind::Text,
                key: None,
            },
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: "v1-stable".to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let report = exec
            .apply_bytes_rollback_safe(&mut engine, &initial)
            .unwrap();
        assert_eq!(report.root, CommandNodeId(1));
        assert_eq!(report.commands_applied, 5);
        assert_eq!(report.node_count, 2);

        let text_node = exec.node_id(CommandNodeId(2)).unwrap();
        let assert_stable = |exec: &UiCommandExecutor, engine: &FrameEngine| {
            assert_eq!(exec.root_command_id(), Some(CommandNodeId(1)));
            assert_eq!(exec.node_count(), 2);
            assert_eq!(exec.node_id(CommandNodeId(2)), Some(text_node));
            assert_eq!(engine.leaf_text(text_node).unwrap().content, "v1-stable");
            assert!(exec.node_id(CommandNodeId(99)).is_none());
        };

        // 1. Truncated mid-edit header.
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &initial[..5])
                .is_err()
        );
        assert_stable(&exec, &engine);

        // 2. Bad magic / v1 version.
        let mut bad_ver = initial.clone();
        bad_ver[4] = 1;
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &bad_ver)
                .is_err()
        );
        assert_stable(&exec, &engine);

        // 3. Trailing garbage byte.
        let mut trailing = initial.clone();
        trailing.push(0xAA);
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &trailing)
                .is_err()
        );
        assert_stable(&exec, &engine);

        // 4. Oversized command count (u32::MAX).
        let mut huge_cnt = Vec::from(*FUIC_MAGIC);
        huge_cnt.push(FUIC_VERSION);
        huge_cnt.push(FUIC_FLAGS_DEFAULT);
        huge_cnt.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &huge_cnt)
                .is_err()
        );
        assert_stable(&exec, &engine);

        // 5. DragOp::Update without Begin.
        let bad_drag = encode_batch(&[
            UiCommand::DragOp {
                id: CommandNodeId(1),
                op: DragCommand::Update { dx: 10.0, dy: 5.0 },
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &bad_drag)
                .is_err()
        );
        assert_stable(&exec, &engine);

        // 6. Pre-validation rejects SetModifiers(AxName) without a registered Role cleanly.
        let bad_ax_name = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: "corrupted".to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(99),
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::AxName("orphan-no-role".to_owned())],
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &bad_ax_name)
                .is_err()
        );
        assert_stable(&exec, &engine);

        // 6b. Injected post-validation failure mid-commit on a valid batch after CreateNode(99)
        //     + SetText(2, "corrupted") mutated both executor and engine; rollback must restore both.
        let valid_mid_edit = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: "corrupted".to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe_inner(&mut engine, &valid_mid_edit, Some(2))
                .is_err()
        );
        assert_stable(&exec, &engine);

        // 6c. Regression: reparenting live pre-existing child 2 under newly created node 99 then
        //     failing must detach node 2 before unmounting 99 so node 2 survives under root.
        let reparent_invalid = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(99),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(99),
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::AxName("orphan".to_owned())],
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &reparent_invalid)
                .is_err()
        );
        assert_stable(&exec, &engine);

        let reparent_valid = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(99),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe_inner(&mut engine, &reparent_valid, Some(2))
                .is_err()
        );
        assert_stable(&exec, &engine);
        let root_node = exec.node_id(CommandNodeId(1)).unwrap();
        assert_eq!(engine.tree().parent(text_node).unwrap(), Some(root_node));
        assert_eq!(engine.tree().children(root_node).unwrap(), vec![text_node]);

        // 6d. Regression: RemoveSubtree(2) followed by CreateNode(99) and a failure must keep
        //     node 2 mounted under root with its original text and executor mappings intact.
        let remove_invalid = encode_batch(&[
            UiCommand::RemoveSubtree {
                id: CommandNodeId(2),
            },
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(99),
                mode: ModifierMode::Replace,
                ops: vec![ModifierOp::AxName("orphan".to_owned())],
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe(&mut engine, &remove_invalid)
                .is_err()
        );
        assert_stable(&exec, &engine);

        let remove_valid = encode_batch(&[
            UiCommand::RemoveSubtree {
                id: CommandNodeId(2),
            },
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe_inner(&mut engine, &remove_valid, Some(2))
                .is_err()
        );
        assert_stable(&exec, &engine);
        assert_eq!(engine.tree().parent(text_node).unwrap(), Some(root_node));
        assert_eq!(engine.tree().children(root_node).unwrap(), vec![text_node]);

        // 6e. Regression: ModifierMode::Replace listener & AX rollback preserves old CommandId(10)
        //     and old AX name while dropping newly added CommandId(99).
        let old_cmd = CommandId(10);
        let new_cmd = CommandId(99);
        let setup_btn = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(3),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(3),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("old-btn".to_owned()),
                    ModifierOp::Command(old_cmd),
                ],
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(3),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        exec.apply_bytes_rollback_safe(&mut engine, &setup_btn)
            .unwrap();
        let btn_node = exec.node_id(CommandNodeId(3)).unwrap();
        let replace_btn = encode_batch(&[
            UiCommand::SetModifiers {
                id: CommandNodeId(3),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("new-btn".to_owned()),
                    ModifierOp::Command(new_cmd),
                ],
            },
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe_inner(&mut engine, &replace_btn, Some(1))
                .is_err()
        );
        assert!(exec.node_id(CommandNodeId(99)).is_none());
        assert_eq!(engine.ax().name(btn_node).unwrap(), "old-btn");
        let _ = exec.drain_events();
        engine
            .dispatch_event(EventType::Click, forma_kernel::InputSource::Human, btn_node)
            .unwrap();
        let events = exec.drain_events();
        assert!(
            events.contains(&UiEvent::Command(old_cmd)),
            "old command listener must still fire after rollback, got {events:?}"
        );
        assert!(
            !events.contains(&UiEvent::Command(new_cmd)),
            "new command listener must not fire after rollback, got {events:?}"
        );

        // 7. Subsequent valid update commits cleanly.
        let v2 = encode_batch(&[
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: "v2-updated".to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let report_v2 = exec.apply_bytes_rollback_safe(&mut engine, &v2).unwrap();
        assert_eq!(report_v2.commands_applied, 2);
        assert_eq!(engine.leaf_text(text_node).unwrap().content, "v2-updated");
    }

    #[test]
    fn apply_bytes_rollback_safe_preserves_sibling_order_and_chronological_drag_remove() {
        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let mut exec = UiCommandExecutor::new();
        let init = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKind::Text,
                key: None,
            },
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: "first".to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(3),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(3),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("second".to_owned()),
                ],
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(3),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        exec.apply_bytes_rollback_safe(&mut engine, &init).unwrap();
        let root_node = exec.node_id(CommandNodeId(1)).unwrap();
        let node_2 = exec.node_id(CommandNodeId(2)).unwrap();
        let node_3 = exec.node_id(CommandNodeId(3)).unwrap();
        assert_eq!(
            engine.tree().children(root_node).unwrap(),
            vec![node_2, node_3]
        );

        // 1. [RemoveSubtree(2), SetModifiers(3, ...), <fail>] must restore exact [node_2, node_3].
        let remove_then_modify = encode_batch(&[
            UiCommand::RemoveSubtree {
                id: CommandNodeId(2),
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(3),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("mutated-second".to_owned()),
                ],
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe_inner(&mut engine, &remove_then_modify, Some(2))
                .is_err()
        );
        assert_eq!(
            engine.tree().children(root_node).unwrap(),
            vec![node_2, node_3]
        );
        assert_eq!(engine.ax().name(node_3).unwrap(), "second");
        assert_eq!(engine.leaf_text(node_2).unwrap().content, "first");

        // 2. [CreateNode(99), InsertChild(99, 2), SetModifiers(3, ...), <fail>] must restore [node_2, node_3].
        let reparent_then_modify = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(99),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(3),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("mutated-second".to_owned()),
                ],
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe_inner(&mut engine, &reparent_then_modify, Some(3))
                .is_err()
        );
        assert!(exec.node_id(CommandNodeId(99)).is_none());
        assert_eq!(
            engine.tree().children(root_node).unwrap(),
            vec![node_2, node_3]
        );
        assert_eq!(engine.ax().name(node_3).unwrap(), "second");
        assert_eq!(engine.leaf_text(node_2).unwrap().content, "first");

        // 3. [DragOp::Begin(2), RemoveSubtree(2), Commit(1)] executes chronologically so pointer 2
        //    is canceled and node 2 is unmounted without leaving a stale active pointer.
        let drag_then_remove = encode_batch(&[
            UiCommand::DragOp {
                id: CommandNodeId(2),
                op: DragCommand::Begin {
                    pointer_x: 10.0,
                    pointer_y: 20.0,
                },
            },
            UiCommand::RemoveSubtree {
                id: CommandNodeId(2),
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        exec.apply_bytes_rollback_safe(&mut engine, &drag_then_remove)
            .unwrap();
        assert!(exec.node_id(CommandNodeId(2)).is_none());
        assert!(engine.tree().flags(node_2).is_err());
        assert!(
            !engine.cancel_pointer(2),
            "pointer 2 must not remain active after DragOp::Begin followed by RemoveSubtree"
        );
        assert_eq!(engine.tree().children(root_node).unwrap(), vec![node_3]);
    }

    #[test]
    fn apply_bytes_rollback_safe_restores_editor_and_state_store() {
        use forma_kernel::NodeStateKey;
        static PERSIST_KEY: NodeStateKey<u64> = NodeStateKey::new("rollback.persist");
        static TEMP_KEY: NodeStateKey<u64> = NodeStateKey::new("rollback.temp");

        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let mut exec = UiCommandExecutor::new();
        let init = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKind::Text,
                key: None,
            },
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: "hello world".to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        exec.apply_bytes_rollback_safe(&mut engine, &init).unwrap();
        let text_node = exec.node_id(CommandNodeId(2)).unwrap();

        // Populate editor caret, active IME composition (preedit), selection, caret_affinity,
        // preferred_caret_x, and a typed state_store entry before injecting mid-commit failure.
        engine.set_text_caret(text_node, 6);
        assert!(engine.begin_composition(text_node));
        assert!(engine.update_composition(text_node, "漢字"));
        engine.set_text_selection(text_node, 2, 10);
        engine.set_editor_test_fields(text_node, forma_text::CaretAffinity::Upstream, Some(42.5));
        *engine
            .state_store_mut()
            .get_or_insert_with(text_node, &PERSIST_KEY, || 0)
            .unwrap() = 42;

        let expected_content = engine.leaf_text(text_node).unwrap().content.clone();
        let expected_caret = engine.caret(text_node);
        let expected_selection = engine.text_selection(text_node);
        let expected_state_entries = engine.table_counts().state_store_entries;

        let shorten_then_fail = encode_batch(&[
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: "x".to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(99),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert!(
            exec.apply_bytes_rollback_safe_inner(&mut engine, &shorten_then_fail, Some(1))
                .is_err()
        );
        assert!(exec.node_id(CommandNodeId(99)).is_none());
        assert_eq!(
            engine.leaf_text(text_node).unwrap().content,
            expected_content
        );
        assert_eq!(engine.caret(text_node), expected_caret);
        assert_eq!(engine.text_selection(text_node), expected_selection);
        assert_eq!(
            engine.caret_affinity_for_test(text_node),
            Some(forma_text::CaretAffinity::Upstream)
        );
        assert_eq!(engine.preferred_caret_x_for_test(text_node), Some(42.5));
        assert!(engine.has_composition_for_test(text_node));
        assert_eq!(engine.state_store().get(text_node, &PERSIST_KEY), Some(&42));
        assert_eq!(
            engine.table_counts().state_store_entries,
            expected_state_entries
        );

        // Verify direct checkpoint rollback restores removed/inserted state_store entries and
        // leaves zero dangling NodeId entries.
        let cp = engine.capture_rollback_checkpoint();
        engine.state_store_mut().remove_all_for_node(text_node);
        let temp_node = engine.create_node();
        *engine
            .state_store_mut()
            .get_or_insert_with(temp_node, &TEMP_KEY, || 0)
            .unwrap() = 99;
        engine.unmount_subtree(temp_node).unwrap();
        engine.restore_rollback_checkpoint(cp);
        assert_eq!(engine.state_store().get(text_node, &PERSIST_KEY), Some(&42));
        assert_eq!(engine.state_store().get(temp_node, &TEMP_KEY), None);
        assert_eq!(
            engine.table_counts().state_store_entries,
            expected_state_entries
        );
        assert!(engine.cancel_composition(text_node));
        assert_eq!(engine.leaf_text(text_node).unwrap().content, "hello world");
        assert_eq!(engine.caret(text_node), Some(6));
    }
}
