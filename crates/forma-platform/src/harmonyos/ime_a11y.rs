//! HarmonyOS `OH_InputMethod` 与 `OH_ArkUI_AccessibilityProvider` 纯安全映射层(`SPEC-V3-03-R2`)。
//!
//! 全部 `extern "C"` 与 `unsafe` 收口于 [`super::ffi`];本模块在所有宿主平台上可编译与单测。

use forma_kernel::{AxRelation, AxStates, FormaError, LiveRegion, RiskTier, Role};
use forma_runtime::ImeEvent;

/// Maximum accepted byte length for a BCP-47 locale tag passed across HarmonyOS C-ABI boundaries.
pub const MAX_LOCALE_TAG_LEN: usize = 64;

/// Strictly validates and canonicalizes an ASCII BCP-47 locale tag (`SPEC-V6-03-R2`).
///
/// Rejects empty strings, lengths above [`MAX_LOCALE_TAG_LEN`], NUL bytes, ASCII whitespace,
/// underscores, non-ASCII characters, and malformed or `C`/`POSIX` tags.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `raw` fails validation.
pub fn validate_bcp47_locale(raw: &str) -> Result<String, FormaError> {
    if raw.is_empty() || raw.len() > MAX_LOCALE_TAG_LEN {
        return Err(invalid_ime_a11y(format!(
            "BCP-47 locale length {} out of range 1..={MAX_LOCALE_TAG_LEN}",
            raw.len()
        )));
    }
    if !raw.is_ascii()
        || raw
            .bytes()
            .any(|b| b == 0 || b.is_ascii_whitespace() || (!b.is_ascii_alphanumeric() && b != b'-'))
    {
        return Err(invalid_ime_a11y(
            "BCP-47 locale contains NUL, whitespace, or non-ASCII/invalid characters",
        ));
    }
    if !crate::common::locale::is_valid_bcp47(raw) {
        return Err(invalid_ime_a11y(format!(
            "invalid BCP-47 locale tag: {raw}"
        )));
    }
    crate::common::locale::normalize_bcp47_tag(raw)
        .ok_or_else(|| invalid_ime_a11y(format!("unsupported locale tag: {raw}")))
}

/// IME 光标矩形(逻辑 dp,用于候选窗定位)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ImeCursorRect {
    /// 左边缘 X。
    pub x: f32,
    /// 顶边缘 Y。
    pub y: f32,
    /// 光标宽。
    pub width: f32,
    /// 光标高。
    pub height: f32,
}

impl ImeCursorRect {
    /// 构造并校验非负有限光标矩形。
    ///
    /// # Errors
    /// 分量非有限或宽高为负时返回 [`FormaError::InvalidOperation`]。
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Result<Self, FormaError> {
        let rect = Self {
            x,
            y,
            width,
            height,
        };
        rect.validate()?;
        Ok(rect)
    }

    /// 校验矩形分量合法性。
    ///
    /// # Errors
    /// 非有限浮点或负宽高时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return Err(invalid_ime_a11y("ImeCursorRect 含非有限浮点值"));
        }
        if self.width < 0.0 || self.height < 0.0 {
            return Err(invalid_ime_a11y("ImeCursorRect 宽高不可为负"));
        }
        Ok(())
    }
}

/// 来自 `OH_InputMethod` 回调的原始输入法事件。
#[derive(Clone, Debug, PartialEq)]
pub enum OhosImeEvent {
    /// 开始组合输入。
    Begin,
    /// 更新预编辑文本与光标字符偏移。
    Preedit {
        /// 预编辑 UTF-8 文本。
        text: String,
        /// 光标在预编辑字符串中的 UTF-8 字符索引。
        cursor_offset: u32,
    },
    /// 提交最终文本。
    Commit {
        /// 最终提交文本。
        text: String,
    },
    /// 删除光标前后字符。
    DeleteSurrounding {
        /// 光标前删除字符数。
        before_len: u32,
        /// 光标后删除字符数。
        after_len: u32,
    },
    /// 取消当前组合。
    Cancel,
    /// 宿主请求同步光标矩形。
    CursorRect(ImeCursorRect),
}

/// 映射后的平台无关输入法动作(对齐 `forma_runtime::ImeEvent` 与扩展编辑操作)。
#[derive(Clone, Debug, PartialEq)]
pub enum OhosImeAction {
    /// 直接复用的运行时输入法事件。
    Ime(ImeEvent),
    /// 删除光标前后文本。
    DeleteSurrounding {
        /// 光标前删除字符数。
        before_len: u32,
        /// 光标后删除字符数。
        after_len: u32,
    },
    /// 同步输入法候选窗光标矩形。
    UpdateCursorRect(ImeCursorRect),
}

/// Validated ABI v3 IME commit/composing payload (UTF-8 byte offsets, `SPEC-V5-02-R1`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OhosImeCommitV3 {
    /// Valid UTF-8 text (empty allowed for clearing composing state).
    pub text: String,
    /// Caret UTF-8 byte offset within `text` (`-1` normalizes to `text.len()`).
    pub cursor_byte: usize,
    /// Optional composing byte interval `[start, end)` (`(-1, -1)` normalizes to `None`).
    pub composing: Option<(usize, usize)>,
}

/// Validates cursor and composing byte offsets against `text` UTF-8 char boundaries.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `cursor < -1`, `cursor > text.len()`,
/// non-char-boundary offset, mixed `-1` sentinel on composing range, `start > end`,
/// or `end > text.len()`.
pub fn validate_ime_commit_v3(
    text: &str,
    cursor: i32,
    composing_start: i32,
    composing_end: i32,
) -> Result<OhosImeCommitV3, FormaError> {
    let len = text.len();
    let cursor_byte = if cursor == -1 {
        len
    } else if cursor < -1 {
        return Err(invalid_ime_a11y(format!(
            "IME commit v3 cursor={cursor} must be >= -1"
        )));
    } else {
        let offset = usize::try_from(cursor)
            .map_err(|_| invalid_ime_a11y(format!("IME commit v3 cursor={cursor} overflow")))?;
        if offset > len || !text.is_char_boundary(offset) {
            return Err(invalid_ime_a11y(format!(
                "IME commit v3 cursor={offset} is out of range or not a UTF-8 char boundary (len={len})"
            )));
        }
        offset
    };

    let composing = match (composing_start, composing_end) {
        (-1, -1) => None,
        (-1, _) | (_, -1) => {
            return Err(invalid_ime_a11y(
                "IME commit v3 composing sentinels must both be -1",
            ));
        }
        (s, e) if s < -1 || e < -1 => {
            return Err(invalid_ime_a11y(format!(
                "IME commit v3 composing range ({s}, {e}) must be >= -1"
            )));
        }
        (s, e) => {
            let start = usize::try_from(s).map_err(|_| {
                invalid_ime_a11y(format!("IME commit v3 composing_start={s} overflow"))
            })?;
            let end = usize::try_from(e).map_err(|_| {
                invalid_ime_a11y(format!("IME commit v3 composing_end={e} overflow"))
            })?;
            if start > end
                || end > len
                || !text.is_char_boundary(start)
                || !text.is_char_boundary(end)
            {
                return Err(invalid_ime_a11y(format!(
                    "IME commit v3 composing range ({start}, {end}) is invalid for len={len}"
                )));
            }
            Some((start, end))
        }
    };

    Ok(OhosImeCommitV3 {
        text: text.to_owned(),
        cursor_byte,
        composing,
    })
}

/// 将 `OH_InputMethod` 事件映射为平台无关动作。
///
/// # Errors
/// 预编辑光标越界、删除长度全零或光标矩形非法时返回 [`FormaError::InvalidOperation`]。
pub fn map_ohos_ime_event(event: OhosImeEvent) -> Result<OhosImeAction, FormaError> {
    match event {
        OhosImeEvent::Begin => Ok(OhosImeAction::Ime(ImeEvent::Begin)),
        OhosImeEvent::Preedit {
            text,
            cursor_offset,
        } => {
            let char_count = text.chars().count();
            if usize::try_from(cursor_offset).unwrap_or(usize::MAX) > char_count {
                return Err(invalid_ime_a11y(format!(
                    "IME preedit cursor_offset={cursor_offset} 超过字符数 {char_count}"
                )));
            }
            Ok(OhosImeAction::Ime(ImeEvent::Preedit(text)))
        }
        OhosImeEvent::Commit { text } => Ok(OhosImeAction::Ime(ImeEvent::Commit(text))),
        OhosImeEvent::DeleteSurrounding {
            before_len,
            after_len,
        } => {
            if before_len == 0 && after_len == 0 {
                return Err(invalid_ime_a11y(
                    "IME DeleteSurrounding before_len 与 after_len 不可同时为 0",
                ));
            }
            Ok(OhosImeAction::DeleteSurrounding {
                before_len,
                after_len,
            })
        }
        OhosImeEvent::Cancel => Ok(OhosImeAction::Ime(ImeEvent::Cancel)),
        OhosImeEvent::CursorRect(rect) => {
            rect.validate()?;
            Ok(OhosImeAction::UpdateCursorRect(rect))
        }
    }
}

/// `OH_InputMethod` 状态桥:跟踪组合态、预编辑串与光标矩形。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OhosImeBridge {
    composing: bool,
    preedit: String,
    cursor_rect: Option<ImeCursorRect>,
}

impl OhosImeBridge {
    /// 创建空闲输入法桥。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否处于组合输入中。
    #[must_use]
    pub const fn is_composing(&self) -> bool {
        self.composing
    }

    /// 当前预编辑文本快照。
    #[must_use]
    pub fn preedit(&self) -> String {
        self.preedit.clone()
    }

    /// 当前光标矩形快照。
    #[must_use]
    pub const fn cursor_rect(&self) -> Option<ImeCursorRect> {
        self.cursor_rect
    }

    /// 消费一条 `OH_InputMethod` 事件并更新内部状态。
    ///
    /// # Errors
    /// 透传 [`map_ohos_ime_event`] 校验错误。
    pub fn apply_event(&mut self, event: OhosImeEvent) -> Result<OhosImeAction, FormaError> {
        let action = map_ohos_ime_event(event)?;
        match &action {
            OhosImeAction::Ime(ImeEvent::Begin) => {
                self.composing = true;
                self.preedit.clear();
            }
            OhosImeAction::Ime(ImeEvent::Preedit(text)) => {
                self.composing = true;
                self.preedit.clone_from(text);
            }
            OhosImeAction::Ime(ImeEvent::Commit(_)) | OhosImeAction::Ime(ImeEvent::Cancel) => {
                self.composing = false;
                self.preedit.clear();
            }
            OhosImeAction::UpdateCursorRect(rect) => {
                self.cursor_rect = Some(*rect);
            }
            OhosImeAction::DeleteSurrounding { .. } => {}
        }
        Ok(action)
    }
}

/// OHOS `ArkUI_Accessibility_ActionType` 稳定操作码(对齐 NDK `native_interface_accessibility.h`)。
pub mod a11y_action_code {
    /// 点击激活(`ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_CLICK`)。
    pub const CLICK: u32 = 0x0000_0010;
    /// 长按激活(`ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_LONG_CLICK`)。
    pub const LONG_CLICK: u32 = 0x0000_0020;
    /// 获取无障碍焦点(`ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_GAIN_ACCESSIBILITY_FOCUS`)。
    pub const GAIN_FOCUS: u32 = 0x0000_0040;
    /// 清除无障碍焦点(`ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_CLEAR_ACCESSIBILITY_FOCUS`)。
    pub const CLEAR_FOCUS: u32 = 0x0000_0080;
    /// 向前滚动(`ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SCROLL_FORWARD`)。
    pub const SCROLL_FORWARD: u32 = 0x0000_0100;
    /// 向后滚动(`ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SCROLL_BACKWARD`)。
    pub const SCROLL_BACKWARD: u32 = 0x0000_0200;
    /// 设置文本内容(`ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SET_TEXT`)。
    pub const SET_TEXT: u32 = 0x0000_4000;
}

/// 将无障碍节点 ID 安全转换为 `OH_ArkUI_AccessibilityElementInfoSetElementId` 所需的非负 `i32`。
///
/// # Errors
/// 超过 `i32::MAX` 时返回 [`FormaError::InvalidOperation`],拒绝静默截断造成节点 ID 碰撞。
pub fn element_id_to_i32(element_id: u64) -> Result<i32, FormaError> {
    i32::try_from(element_id).map_err(|_| {
        invalid_ime_a11y(format!(
            "OHOS 无障碍 element_id={element_id:#x} 超出 int32_t 上限({:#x}),拒绝静默截断",
            i32::MAX
        ))
    })
}

/// 从 AccessKit v3 打包 ID(`index << 32 | generation`)提取非负 `i32` 节点索引。
///
/// 同一存活树内各节点竞技场 `index` 唯一;`OhosA11yElement.element_id` 仍保留完整 64 位以维持
/// 增量合并与代际校验,写入 ArkUI `int32_t` 接口时在此处执行溢出拒绝。
///
/// # Errors
/// `index > i32::MAX` 时返回 [`FormaError::InvalidOperation`]。
pub fn packed_element_id_to_i32(packed_id: u64) -> Result<i32, FormaError> {
    element_id_to_i32(packed_id >> 32)
}

/// 将逻辑 dp 矩形 `[x, y, width, height]` 按 `scale_factor` 换算为物理 px
/// `[left_top_x, left_top_y, right_bottom_x, right_bottom_y]`。
///
/// # Errors
/// `scale_factor` 非有限/非正、矩形分量非有限、宽高为负或换算结果超出 `i32` 范围时返回
/// [`FormaError::InvalidOperation`]。
pub fn scale_a11y_rect_to_px(rect: [f32; 4], scale_factor: f32) -> Result<[i32; 4], FormaError> {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return Err(invalid_ime_a11y(format!(
            "OHOS 无障碍 scale_factor 非法({scale_factor}),必须为正有限数"
        )));
    }
    let [x, y, w, h] = rect;
    if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
        return Err(invalid_ime_a11y("OHOS 无障碍矩形含非有限浮点分量"));
    }
    if w < 0.0 || h < 0.0 {
        return Err(invalid_ime_a11y("OHOS 无障碍矩形宽高不可为负"));
    }
    let scale = f64::from(scale_factor);
    let to_i32_px = |logical: f64, label: &str| -> Result<i32, FormaError> {
        let px = (logical * scale).round();
        if !px.is_finite() || px < f64::from(i32::MIN) || px > f64::from(i32::MAX) {
            return Err(invalid_ime_a11y(format!(
                "OHOS 无障碍矩形 {label}={px} 超出 int32_t 范围"
            )));
        }
        Ok(px as i32)
    };
    let lx = f64::from(x);
    let ly = f64::from(y);
    Ok([
        to_i32_px(lx, "left_top_x")?,
        to_i32_px(ly, "left_top_y")?,
        to_i32_px(lx + f64::from(w), "right_bottom_x")?,
        to_i32_px(ly + f64::from(h), "right_bottom_y")?,
    ])
}

/// 映射自 OHOS 无障碍反向操作的语义动作(对齐 `SPEC-V3-03-R2`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OhosSemanticAction {
    /// 点击/激活。
    Press,
    /// 长按。
    LongPress,
    /// 获取焦点。
    Focus,
    /// 清除焦点。
    ClearFocus,
    /// 向前滚动。
    ScrollForward,
    /// 向后滚动。
    ScrollBackward,
    /// 设置文本。
    SetText(String),
}

/// 供引擎消费的无障碍反向输入载荷。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OhosA11yInput {
    /// 目标节点 ID(`index << 32 | generation`,与 AccessKit v3 线格式一致)。
    pub node_id: u64,
    /// 语义动作。
    pub action: OhosSemanticAction,
}

/// 将 `OH_ArkUI_AccessibilityProvider` 反向动作码映射为 [`OhosA11yInput`]。
///
/// # Errors
/// 未知动作码或 `SET_TEXT` 缺失文本参数时返回 [`FormaError::InvalidOperation`]。
pub fn map_ohos_a11y_action(
    element_id: u64,
    action_code: u32,
    text_arg: Option<String>,
) -> Result<OhosA11yInput, FormaError> {
    let action = match action_code {
        a11y_action_code::CLICK => OhosSemanticAction::Press,
        a11y_action_code::LONG_CLICK => OhosSemanticAction::LongPress,
        a11y_action_code::GAIN_FOCUS => OhosSemanticAction::Focus,
        a11y_action_code::CLEAR_FOCUS => OhosSemanticAction::ClearFocus,
        a11y_action_code::SCROLL_FORWARD => OhosSemanticAction::ScrollForward,
        a11y_action_code::SCROLL_BACKWARD => OhosSemanticAction::ScrollBackward,
        a11y_action_code::SET_TEXT => {
            let Some(text) = text_arg else {
                return Err(invalid_ime_a11y("OHOS SET_TEXT 无障碍动作缺少文本参数"));
            };
            OhosSemanticAction::SetText(text)
        }
        other => {
            return Err(invalid_ime_a11y(format!(
                "未知的 OHOS 无障碍动作码: {other:#x}"
            )));
        }
    };
    Ok(OhosA11yInput {
        node_id: element_id,
        action,
    })
}

/// 投射给 `ArkUI_AccessibilityElementInfo` 的无障碍节点快照。
///
/// NOTE: `harmonyos/ffi.rs` currently writes the 6 existing `libace_ndk.z.so` API 26 setters;
/// C-ABI v3 exports `live_region`, `relations`, `agent_actions`, and state bits `0..=13` via
/// `forma_ohos_session_get_ax_snapshot_v3` while API 26 native setters stay scoped to `libace_ndk.z.so`.
#[derive(Clone, Debug, PartialEq)]
pub struct OhosA11yElement {
    /// 与 AccessKit v4 一致的打包节点 ID(`index << 32 | generation`)。
    pub element_id: u64,
    /// `forma_kernel::Role as u8` 原始角色值。
    pub role: u8,
    /// ArkUI 组件类型字符串(例如 `"Button"` / `"TextInput"`)。
    pub component_type: String,
    /// 节点无障碍文本名称。
    pub text: String,
    /// 原始 `AxStates` 位集(bits `0..=13`)。
    pub states: u16,
    /// 是否聚焦。
    pub focused: bool,
    /// 是否启用。
    pub enabled: bool,
    /// 是否选中/勾选。
    pub checked: bool,
    /// 是否展开。
    pub expanded: bool,
    /// 是否处于选择态。
    pub selected: bool,
    /// 是否必填。
    pub required: bool,
    /// 是否只读。
    pub readonly: bool,
    /// 是否支持多选。
    pub multiselectable: bool,
    /// 是否校验非法。
    pub invalid: bool,
    /// 是否忙碌。
    pub busy: bool,
    /// 是否按下。
    pub pressed: bool,
    /// 是否不确定态。
    pub indeterminate: bool,
    /// 是否有弹出层。
    pub has_popup: bool,
    /// 是否模态。
    pub modal: bool,
    /// 逻辑矩形 `[x, y, width, height]`。
    pub rect: Option<[f32; 4]>,
    /// 实时播报策略(`SPEC-V4-06-R4`)。
    pub live_region: LiveRegion,
    /// 出向语义关系(`(AxRelation, target_packed_id)`)。
    pub relations: Vec<(AxRelation, u64)>,
    /// 节点 Agent 工具动作元数据(`(name, description, risk)`)。
    pub agent_actions: Vec<(String, String, RiskTier)>,
}

/// 解码 AccessKit v4 增量线格式字节并投射为 [`OhosA11yElement`] 列表。
///
/// # Errors
/// 载荷版本不符、截断、非法 UTF-8、越界判别值或尾部有残留字节时返回 [`FormaError::InvalidOperation`]。
pub fn project_accesskit_to_ohos_elements(
    bytes: &[u8],
) -> Result<Vec<OhosA11yElement>, FormaError> {
    let Some(decoded) = crate::common::accesskit_decode::decode_tree_update(bytes) else {
        return Err(invalid_ime_a11y("AccessKit v4 语义更新载荷非法"));
    };
    Ok(decoded.changed.iter().map(element_from_wire).collect())
}

/// 维护鸿蒙无障碍元素镜像表并支持 AccessKit v4 增量合并。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OhosAccessibilityBridge {
    elements: Vec<OhosA11yElement>,
    focus: Option<u64>,
}

impl OhosAccessibilityBridge {
    /// 创建空无障碍桥。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 合并一段 AccessKit v4 增量线格式载荷并返回当前活跃元素数。
    ///
    /// # Errors
    /// 载荷非法时整体拒绝并返回 [`FormaError::InvalidOperation`],不污染既有表。
    pub fn apply_accesskit_update(&mut self, bytes: &[u8]) -> Result<usize, FormaError> {
        let Some(decoded) = crate::common::accesskit_decode::decode_tree_update(bytes) else {
            return Err(invalid_ime_a11y("AccessKit v4 语义更新载荷非法"));
        };
        crate::common::accesskit_decode::merge_ax_update(
            &mut self.elements,
            &mut self.focus,
            &decoded,
            element_from_wire,
            |el| el.element_id,
        );
        Ok(self.elements.len())
    }

    /// 返回当前全部元素快照。
    #[must_use]
    pub fn elements(&self) -> Vec<OhosA11yElement> {
        self.elements.clone()
    }

    /// 返回当前无障碍焦点元素 ID。
    #[must_use]
    pub const fn focus(&self) -> Option<u64> {
        self.focus
    }

    /// Validate `element_id` against the live mirror table and map an OHOS action code.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `element_id` is not present, `action_code` is
    /// unknown, or `SET_TEXT` omits text.
    pub fn dispatch_provider_action(
        &self,
        element_id: u64,
        action_code: u32,
        text_arg: Option<String>,
    ) -> Result<(OhosA11yInput, Option<forma_runtime::AxAction>), FormaError> {
        if !self.elements.iter().any(|el| el.element_id == element_id) {
            return Err(invalid_ime_a11y(format!(
                "OHOS AccessibilityProvider unknown element_id={element_id:#x}"
            )));
        }
        let input = map_ohos_a11y_action(element_id, action_code, text_arg)?;
        let runtime_action = ohos_semantic_to_ax_action(input.action.clone());
        Ok((input, runtime_action))
    }
}

fn element_from_wire(node: &crate::common::accesskit_decode::DecodedNode) -> OhosA11yElement {
    let states = node.states;
    OhosA11yElement {
        element_id: node.id,
        role: node.role,
        component_type: arkui_component_type(node.role).to_owned(),
        text: node.name.clone(),
        states,
        focused: (states & AxStates::FOCUSED.bits()) != 0,
        enabled: (states & AxStates::DISABLED.bits()) == 0,
        checked: (states & AxStates::CHECKED.bits()) != 0,
        expanded: (states & AxStates::EXPANDED.bits()) != 0,
        selected: (states & AxStates::SELECTED.bits()) != 0,
        required: (states & AxStates::REQUIRED.bits()) != 0,
        readonly: (states & AxStates::READONLY.bits()) != 0,
        multiselectable: (states & AxStates::MULTISELECTABLE.bits()) != 0,
        invalid: (states & AxStates::INVALID.bits()) != 0,
        busy: (states & AxStates::BUSY.bits()) != 0,
        pressed: (states & AxStates::PRESSED.bits()) != 0,
        indeterminate: (states & AxStates::INDETERMINATE.bits()) != 0,
        has_popup: (states & AxStates::HAS_POPUP.bits()) != 0,
        modal: (states & AxStates::MODAL.bits()) != 0,
        rect: node.rect,
        live_region: node.live_region,
        relations: node.relations_tuples(),
        agent_actions: node.agent_action_tuples(),
    }
}

/// Maps an [`OhosSemanticAction`] to the runtime [`forma_runtime::AxAction`] contract.
#[must_use]
pub fn ohos_semantic_to_ax_action(action: OhosSemanticAction) -> Option<forma_runtime::AxAction> {
    match action {
        OhosSemanticAction::Press => Some(forma_runtime::AxAction::Press),
        OhosSemanticAction::Focus => Some(forma_runtime::AxAction::Focus),
        OhosSemanticAction::ScrollForward => {
            Some(forma_runtime::AxAction::ScrollBy { dx: 0.0, dy: 120.0 })
        }
        OhosSemanticAction::ScrollBackward => Some(forma_runtime::AxAction::ScrollBy {
            dx: 0.0,
            dy: -120.0,
        }),
        OhosSemanticAction::SetText(text) => Some(forma_runtime::AxAction::SetValue(text)),
        OhosSemanticAction::LongPress | OhosSemanticAction::ClearFocus => None,
    }
}

const fn arkui_component_type(role_byte: u8) -> &'static str {
    if role_byte == Role::Button as u8 {
        "Button"
    } else if role_byte == Role::TextInput as u8 {
        "TextInput"
    } else if role_byte == Role::Switch as u8 {
        "Toggle"
    } else if role_byte == Role::Checkbox as u8 {
        "Checkbox"
    } else if role_byte == Role::Radio as u8 {
        "Radio"
    } else if role_byte == Role::Link as u8 {
        "Hyperlink"
    } else if role_byte == Role::Slider as u8 {
        "Slider"
    } else if role_byte == Role::Tab as u8 || role_byte == Role::TabList as u8 {
        "Tabs"
    } else if role_byte == Role::Dialog as u8 {
        "Dialog"
    } else if role_byte == Role::Image as u8 {
        "Image"
    } else if role_byte == Role::Text as u8 || role_byte == Role::Heading as u8 {
        "Text"
    } else if role_byte == Role::List as u8 {
        "List"
    } else if role_byte == Role::ListItem as u8 {
        "ListItem"
    } else if role_byte == Role::ProgressBar as u8 {
        "Progress"
    } else if role_byte == Role::Menu as u8 || role_byte == Role::MenuItem as u8 {
        "Menu"
    } else {
        "Column"
    }
}

fn invalid_ime_a11y(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{AccessibilityTree, NodeId, Rect, Role};
    use forma_runtime::encode_tree_update;

    use super::*;

    #[test]
    fn ohos_ime_and_a11y_abi_stubs_map_roundtrip() {
        let mut ime = OhosImeBridge::new();
        assert_eq!(
            ime.apply_event(OhosImeEvent::Begin).unwrap(),
            OhosImeAction::Ime(ImeEvent::Begin)
        );
        assert!(ime.is_composing());
        assert_eq!(
            ime.apply_event(OhosImeEvent::Preedit {
                text: "你好".to_owned(),
                cursor_offset: 2,
            })
            .unwrap(),
            OhosImeAction::Ime(ImeEvent::Preedit("你好".to_owned()))
        );
        assert_eq!(ime.preedit(), "你好");
        assert!(
            ime.apply_event(OhosImeEvent::Preedit {
                text: "你好".to_owned(),
                cursor_offset: 3,
            })
            .is_err()
        );
        let cursor = ImeCursorRect::new(12.0, 48.0, 2.0, 20.0).unwrap();
        assert_eq!(
            ime.apply_event(OhosImeEvent::CursorRect(cursor)).unwrap(),
            OhosImeAction::UpdateCursorRect(cursor)
        );
        assert_eq!(ime.cursor_rect(), Some(cursor));
        assert_eq!(
            ime.apply_event(OhosImeEvent::Commit {
                text: "你好世界".to_owned()
            })
            .unwrap(),
            OhosImeAction::Ime(ImeEvent::Commit("你好世界".to_owned()))
        );
        assert!(!ime.is_composing());
        assert_eq!(ime.preedit(), "");
        assert_eq!(
            ime.apply_event(OhosImeEvent::DeleteSurrounding {
                before_len: 1,
                after_len: 0,
            })
            .unwrap(),
            OhosImeAction::DeleteSurrounding {
                before_len: 1,
                after_len: 0,
            }
        );
        assert!(
            ime.apply_event(OhosImeEvent::DeleteSurrounding {
                before_len: 0,
                after_len: 0,
            })
            .is_err()
        );

        let mut tree = AccessibilityTree::default();
        let node = NodeId {
            index: 7,
            generation: 2,
        };
        tree.register(node, Role::Button, "确认").unwrap();
        let helper = NodeId {
            index: 8,
            generation: 2,
        };
        tree.register(helper, Role::Text, "提示").unwrap();
        tree.update_states(
            node,
            AxStates::INVALID
                .union(AxStates::BUSY)
                .union(AxStates::MODAL),
        )
        .unwrap();
        tree.set_live_region(node, Some(LiveRegion::Assertive));
        tree.set_relation(node, AxRelation::LabelledBy, Some(helper))
            .unwrap();
        tree.set_agent_actions(
            node,
            vec![forma_kernel::AxAgentAction {
                name: String::from("confirm"),
                description: String::from("确认提交"),
                risk: RiskTier::ReversibleMutation,
            }],
        );
        tree.update_rect(
            node,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 120.0,
                height: 44.0,
            },
        )
        .unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = encode_tree_update(&update, &tree);

        let mut ax_bridge = OhosAccessibilityBridge::new();
        assert_eq!(ax_bridge.apply_accesskit_update(&bytes).unwrap(), 2);
        let elements = ax_bridge.elements();
        assert_eq!(elements.len(), 2);
        let packed_btn = (u64::from(node.index) << 32) | u64::from(node.generation);
        let packed_helper = (u64::from(helper.index) << 32) | u64::from(helper.generation);
        let btn = elements
            .iter()
            .find(|e| e.element_id == packed_btn)
            .unwrap();
        assert_eq!(btn.component_type, "Button");
        assert_eq!(btn.text, "确认");
        assert_eq!(btn.rect, Some([10.0, 20.0, 120.0, 44.0]));
        assert!(btn.enabled);
        assert!(btn.invalid);
        assert!(btn.busy);
        assert!(btn.modal);
        assert_eq!(btn.live_region, LiveRegion::Assertive);
        assert_eq!(btn.relations, vec![(AxRelation::LabelledBy, packed_helper)]);
        assert_eq!(btn.agent_actions.len(), 1);

        let projected = project_accesskit_to_ohos_elements(&bytes).unwrap();
        assert_eq!(projected, elements);

        let mapped = map_ohos_a11y_action(btn.element_id, a11y_action_code::CLICK, None).unwrap();
        assert_eq!(
            mapped,
            OhosA11yInput {
                node_id: btn.element_id,
                action: OhosSemanticAction::Press,
            }
        );
        assert_eq!(
            ohos_semantic_to_ax_action(mapped.action),
            Some(forma_runtime::AxAction::Press)
        );
        let set_text = map_ohos_a11y_action(
            btn.element_id,
            a11y_action_code::SET_TEXT,
            Some(String::from("hi")),
        )
        .unwrap();
        assert_eq!(
            ohos_semantic_to_ax_action(set_text.action),
            Some(forma_runtime::AxAction::SetValue(String::from("hi")))
        );
        assert!(map_ohos_a11y_action(btn.element_id, a11y_action_code::SET_TEXT, None).is_err());
        assert!(map_ohos_a11y_action(btn.element_id, 0xFFFF, None).is_err());
        assert!(ax_bridge.apply_accesskit_update(&[0xFF]).is_err());
        assert!(
            crate::resolve_a11y_reverse_action(
                (99u64 << 32) | 1,
                &[packed_btn, packed_helper],
                forma_runtime::AxAction::Press
            )
            .is_none()
        );
    }

    #[test]
    fn a11y_action_codes_match_ndk_api26_and_reject_old_bit_positions() {
        assert_eq!(a11y_action_code::CLICK, 0x10);
        assert_eq!(a11y_action_code::LONG_CLICK, 0x20);
        assert_eq!(a11y_action_code::GAIN_FOCUS, 0x40);
        assert_eq!(a11y_action_code::CLEAR_FOCUS, 0x80);
        assert_eq!(a11y_action_code::SCROLL_FORWARD, 0x100);
        assert_eq!(a11y_action_code::SCROLL_BACKWARD, 0x200);
        assert_eq!(a11y_action_code::SET_TEXT, 0x4000);

        let id = (7u64 << 32) | 2;
        assert_eq!(
            map_ohos_a11y_action(id, 0x10, None).unwrap().action,
            OhosSemanticAction::Press
        );
        assert_eq!(
            map_ohos_a11y_action(id, 0x20, None).unwrap().action,
            OhosSemanticAction::LongPress
        );
        assert_eq!(
            map_ohos_a11y_action(id, 0x40, None).unwrap().action,
            OhosSemanticAction::Focus
        );
        assert_eq!(
            map_ohos_a11y_action(id, 0x80, None).unwrap().action,
            OhosSemanticAction::ClearFocus
        );
        assert_eq!(
            map_ohos_a11y_action(id, 0x100, None).unwrap().action,
            OhosSemanticAction::ScrollForward
        );
        assert_eq!(
            map_ohos_a11y_action(id, 0x200, None).unwrap().action,
            OhosSemanticAction::ScrollBackward
        );
        assert_eq!(
            map_ohos_a11y_action(id, 0x4000, Some("hi".to_owned()))
                .unwrap()
                .action,
            OhosSemanticAction::SetText("hi".to_owned())
        );
        for legacy in [1u32, 2, 4, 8] {
            assert!(map_ohos_a11y_action(id, legacy, None).is_err());
        }
    }

    #[test]
    fn element_id_and_scaled_rect_helpers_reject_overflow_and_invalid_scale() {
        assert_eq!(element_id_to_i32(0).unwrap(), 0);
        assert_eq!(element_id_to_i32(i32::MAX as u64).unwrap(), i32::MAX);
        assert!(element_id_to_i32(i32::MAX as u64 + 1).is_err());
        assert!(element_id_to_i32((7u64 << 32) | 2).is_err());

        assert_eq!(packed_element_id_to_i32((7u64 << 32) | 2).unwrap(), 7);
        assert_eq!(
            packed_element_id_to_i32(((i32::MAX as u64) << 32) | 9).unwrap(),
            i32::MAX
        );
        assert!(packed_element_id_to_i32(((i32::MAX as u64 + 1) << 32) | 1).is_err());

        assert_eq!(
            scale_a11y_rect_to_px([10.0, 20.0, 100.0, 40.0], 3.0).unwrap(),
            [30, 60, 330, 180]
        );
        for bad_scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(scale_a11y_rect_to_px([0.0, 0.0, 10.0, 10.0], bad_scale).is_err());
        }
        assert!(scale_a11y_rect_to_px([0.0, 0.0, -1.0, 10.0], 2.0).is_err());
        assert!(scale_a11y_rect_to_px([f32::NAN, 0.0, 10.0, 10.0], 2.0).is_err());
        assert!(scale_a11y_rect_to_px([1e12, 0.0, 10.0, 10.0], 2.0).is_err());
    }

    #[test]
    fn ime_commit_v3_validates_byte_boundaries_and_sentinels() {
        let ok_default = validate_ime_commit_v3("你好", -1, -1, -1).unwrap();
        assert_eq!(
            ok_default,
            OhosImeCommitV3 {
                text: "你好".to_owned(),
                cursor_byte: 6,
                composing: None,
            }
        );

        let ok_empty_clear = validate_ime_commit_v3("", 0, 0, 0).unwrap();
        assert_eq!(
            ok_empty_clear,
            OhosImeCommitV3 {
                text: String::new(),
                cursor_byte: 0,
                composing: Some((0, 0)),
            }
        );

        for valid_byte in [0, 3, 6] {
            let parsed = validate_ime_commit_v3("你好", valid_byte, 0, valid_byte).unwrap();
            assert_eq!(parsed.cursor_byte, valid_byte as usize);
            assert_eq!(parsed.composing, Some((0, valid_byte as usize)));
        }

        // Reject mid-character CJK byte offsets.
        for mid in [1, 2, 4, 5] {
            assert!(validate_ime_commit_v3("你好", mid, -1, -1).is_err());
            assert!(validate_ime_commit_v3("你好", 0, mid, 6).is_err());
            assert!(validate_ime_commit_v3("你好", 0, 0, mid).is_err());
        }

        // Reject mixed -1 sentinels, reversed ranges, and out-of-bounds offsets.
        assert!(validate_ime_commit_v3("你好", 0, -1, 0).is_err());
        assert!(validate_ime_commit_v3("你好", 0, 0, -1).is_err());
        assert!(validate_ime_commit_v3("你好", 0, 6, 3).is_err());
        assert!(validate_ime_commit_v3("你好", -2, -1, -1).is_err());
        assert!(validate_ime_commit_v3("你好", 7, -1, -1).is_err());
        assert!(validate_ime_commit_v3("你好", 0, -2, 0).is_err());
        assert!(validate_ime_commit_v3("你好", 0, 0, -2).is_err());
        assert!(validate_ime_commit_v3("你好", 0, 0, 7).is_err());
    }

    #[test]
    fn ohos_locale_ime_and_a11y_provider_dispatch_roundtrip() {
        // BCP-47 locale validation & normalization.
        assert_eq!(validate_bcp47_locale("en-US").unwrap(), "en-US");
        assert_eq!(validate_bcp47_locale("zh-hans-cn").unwrap(), "zh-Hans-CN");
        assert_eq!(validate_bcp47_locale("ar-SA").unwrap(), "ar-SA");
        assert_eq!(validate_bcp47_locale("en-001").unwrap(), "en-001");
        let over_limit = "a".repeat(MAX_LOCALE_TAG_LEN + 1);
        for bad in [
            "",
            " ",
            " en-US",
            "en-US ",
            "en US",
            "en-US\0",
            "zh_CN",
            "中文",
            "a",
            "en-",
            "en--US",
            "C",
            "POSIX",
            over_limit.as_str(),
        ] {
            assert!(
                validate_bcp47_locale(bad).is_err(),
                "expected invalid locale for {bad:?}"
            );
        }

        // IME composing -> cursor rect update -> commit round-trip.
        let mut ime = OhosImeBridge::new();
        ime.apply_event(OhosImeEvent::Begin).unwrap();
        assert!(ime.is_composing());
        ime.apply_event(OhosImeEvent::Preedit {
            text: "ni".to_owned(),
            cursor_offset: 2,
        })
        .unwrap();
        let rect = ImeCursorRect::new(24.0, 64.0, 2.0, 18.0).unwrap();
        assert_eq!(
            ime.apply_event(OhosImeEvent::CursorRect(rect)).unwrap(),
            OhosImeAction::UpdateCursorRect(rect)
        );
        assert_eq!(ime.cursor_rect(), Some(rect));
        ime.apply_event(OhosImeEvent::Commit {
            text: "你".to_owned(),
        })
        .unwrap();
        assert!(!ime.is_composing());
        assert_eq!(ime.preedit(), "");

        // AccessibilityProvider live-element validation & action dispatch.
        let mut tree = AccessibilityTree::default();
        let btn = NodeId {
            index: 11,
            generation: 3,
        };
        tree.register(btn, Role::Button, "提交").unwrap();
        let bytes = encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        let mut provider = OhosAccessibilityBridge::new();
        assert_eq!(provider.apply_accesskit_update(&bytes).unwrap(), 1);
        let packed_btn = (u64::from(btn.index) << 32) | u64::from(btn.generation);

        let (click_in, click_ax) = provider
            .dispatch_provider_action(packed_btn, a11y_action_code::CLICK, None)
            .unwrap();
        assert_eq!(click_in.node_id, packed_btn);
        assert_eq!(click_in.action, OhosSemanticAction::Press);
        assert_eq!(click_ax, Some(forma_runtime::AxAction::Press));

        let (_, set_text_ax) = provider
            .dispatch_provider_action(
                packed_btn,
                a11y_action_code::SET_TEXT,
                Some("ok".to_owned()),
            )
            .unwrap();
        assert_eq!(
            set_text_ax,
            Some(forma_runtime::AxAction::SetValue("ok".to_owned()))
        );

        assert!(
            provider
                .dispatch_provider_action((99u64 << 32) | 1, a11y_action_code::CLICK, None)
                .is_err()
        );
        assert!(
            provider
                .dispatch_provider_action(packed_btn, a11y_action_code::SET_TEXT, None)
                .is_err()
        );
        assert!(
            provider
                .dispatch_provider_action(packed_btn, 0xFFFF, None)
                .is_err()
        );
    }
}
