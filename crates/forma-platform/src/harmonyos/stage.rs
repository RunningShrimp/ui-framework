//! 鸿蒙 NEXT(Mobile & PC 2in1)阶段生命周期、避让区、输入法、接续与语义桥(零 `unsafe`,全平台可测)。
//!
//! 覆盖:
//! - [`HarmonySurfaceHolder`]: `OH_ArkUI_SurfaceHolder` 生命周期状态机;
//! - [`HarmonyAvoidArea`] / [`TitlebarAvoidRect`]: 系统栏/挖孔/软键盘/导航条及 PC 2in1 标题栏避让;
//! - [`HarmonyImeBridge`]: `OH_InputMethod` → [`ImeEvent`] 与光标矩形同步;
//! - [`HarmonyContinuityPacket`]: `onContinue` 版本化二进制接续包(`FHMC` 魔数 + FNV-1a 校验);
//! - [`HarmonyAccessibilityBridge`]: 消费 [`decode_tree_update_v3`] 驱动 `OH_ArkUI_AccessibilityProvider`。

use std::collections::BTreeMap;

use forma_kernel::{AxStates, FormaError, Rect, Role};
use forma_layout::Size;
use forma_runtime::{DecodedNodeV2, ImeEvent, decode_tree_update_v3};

use crate::harmonyos::framebuffer::HarmonyFormFactor;

/// `FHMC` 接续包魔数。
const CONTINUITY_MAGIC: &[u8; 4] = b"FHMC";
/// 接续包协议版本。
const CONTINUITY_VERSION: u8 = 1;

/// `OH_ArkUI_SurfaceHolder` 表面生命周期状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HarmonySurfaceHolderState {
    /// 尚未创建底层表面。
    #[default]
    Detached,
    /// 已创建但尚未显示。
    Created {
        /// 物理宽(px)。
        width: u32,
        /// 物理高(px)。
        height: u32,
    },
    /// 可见且可提交帧。
    Shown {
        /// 物理宽(px)。
        width: u32,
        /// 物理高(px)。
        height: u32,
    },
    /// 已隐藏(后台/遮挡),暂停提交帧。
    Hidden {
        /// 物理宽(px)。
        width: u32,
        /// 物理高(px)。
        height: u32,
    },
    /// 已销毁(终态,不再接受状态转换)。
    Destroyed,
}

/// 鸿蒙 XComponent / SurfaceHolder 生命周期状态机。
#[derive(Clone, Copy, Debug, Default)]
pub struct HarmonySurfaceHolder {
    state: HarmonySurfaceHolderState,
}

impl HarmonySurfaceHolder {
    /// 创建处于 `Detached` 状态的状态机。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: HarmonySurfaceHolderState::Detached,
        }
    }

    /// 返回当前状态。
    #[must_use]
    pub const fn state(&self) -> HarmonySurfaceHolderState {
        self.state
    }

    /// 当前是否允许提交渲染帧。
    #[must_use]
    pub const fn can_present(&self) -> bool {
        matches!(self.state, HarmonySurfaceHolderState::Shown { .. })
    }

    /// 收到 `OnSurfaceCreated` 回调。
    ///
    /// # Errors
    /// 已销毁或尺寸为 0 时返回 [`FormaError::InvalidOperation`]。
    pub fn on_created(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        self.ensure_not_destroyed()?;
        validate_surface_size(width, height)?;
        self.state = HarmonySurfaceHolderState::Created { width, height };
        Ok(())
    }

    /// 收到 `OnSurfaceShow` 回调。
    ///
    /// # Errors
    /// 尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_shown(&mut self) -> Result<(), FormaError> {
        self.state = match self.state {
            HarmonySurfaceHolderState::Created { width, height }
            | HarmonySurfaceHolderState::Shown { width, height }
            | HarmonySurfaceHolderState::Hidden { width, height } => {
                HarmonySurfaceHolderState::Shown { width, height }
            }
            HarmonySurfaceHolderState::Detached => {
                return Err(invalid_stage("SurfaceHolder 尚未创建,无法进入 Shown"));
            }
            HarmonySurfaceHolderState::Destroyed => {
                return Err(invalid_stage("SurfaceHolder 已销毁,无法进入 Shown"));
            }
        };
        Ok(())
    }

    /// 收到 `OnSurfaceChanged` 回调。
    ///
    /// # Errors
    /// 尚未创建、已销毁或尺寸为 0 时返回 [`FormaError::InvalidOperation`]。
    pub fn on_resized(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        validate_surface_size(width, height)?;
        self.state = match self.state {
            HarmonySurfaceHolderState::Created { .. } => {
                HarmonySurfaceHolderState::Created { width, height }
            }
            HarmonySurfaceHolderState::Shown { .. } => {
                HarmonySurfaceHolderState::Shown { width, height }
            }
            HarmonySurfaceHolderState::Hidden { .. } => {
                HarmonySurfaceHolderState::Hidden { width, height }
            }
            HarmonySurfaceHolderState::Detached => {
                return Err(invalid_stage("SurfaceHolder 尚未创建,无法调整尺寸"));
            }
            HarmonySurfaceHolderState::Destroyed => {
                return Err(invalid_stage("SurfaceHolder 已销毁,无法调整尺寸"));
            }
        };
        Ok(())
    }

    /// 收到 `OnSurfaceHide` 回调。
    ///
    /// # Errors
    /// 尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_hidden(&mut self) -> Result<(), FormaError> {
        self.state = match self.state {
            HarmonySurfaceHolderState::Created { width, height }
            | HarmonySurfaceHolderState::Shown { width, height }
            | HarmonySurfaceHolderState::Hidden { width, height } => {
                HarmonySurfaceHolderState::Hidden { width, height }
            }
            HarmonySurfaceHolderState::Detached => {
                return Err(invalid_stage("SurfaceHolder 尚未创建,无法进入 Hidden"));
            }
            HarmonySurfaceHolderState::Destroyed => {
                return Err(invalid_stage("SurfaceHolder 已销毁,无法进入 Hidden"));
            }
        };
        Ok(())
    }

    /// 收到 `OnSurfaceDestroyed` 回调,进入终态。
    pub fn on_destroyed(&mut self) {
        self.state = HarmonySurfaceHolderState::Destroyed;
    }

    fn ensure_not_destroyed(&self) -> Result<(), FormaError> {
        if matches!(self.state, HarmonySurfaceHolderState::Destroyed) {
            return Err(invalid_stage("SurfaceHolder 已销毁,拒绝重新创建"));
        }
        Ok(())
    }
}

/// 鸿蒙独立安全区内边距(dp,零 `forma-design` 跨层依赖)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HarmonySafeInsets {
    /// 顶部避让(状态栏/挖孔/PC 标题栏)。
    pub top: f32,
    /// 右侧避让。
    pub right: f32,
    /// 底部避让(导航指示条/软键盘)。
    pub bottom: f32,
    /// 左侧避让。
    pub left: f32,
}

impl HarmonySafeInsets {
    /// 全零安全区内边距。
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }
    }

    /// 逐边取最大值合并两个安全区。
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        let clamp = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        Self {
            top: clamp(self.top).max(clamp(other.top)),
            right: clamp(self.right).max(clamp(other.right)),
            bottom: clamp(self.bottom).max(clamp(other.bottom)),
            left: clamp(self.left).max(clamp(other.left)),
        }
    }
}

/// PC `2in1` 窗口标题栏三键避让矩形。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TitlebarAvoidRect {
    /// 标题栏高度(dp)。
    pub height: f32,
    /// 窗口控制按钮组(最小化/最大化/关闭)占据宽度(dp)。
    pub buttons_width: f32,
    /// 按钮组是否靠右对齐(`true` 为常规鸿蒙 PC 布局)。
    pub align_right: bool,
}

/// 鸿蒙窗口避让区快照(`OH_ArkUI` / `Window.AvoidArea` 同源映射)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HarmonyAvoidArea {
    /// 系统状态栏。
    pub system_bar: HarmonySafeInsets,
    /// 屏幕挖孔/刘海。
    pub cutout: HarmonySafeInsets,
    /// 软键盘遮挡区域。
    pub keyboard: HarmonySafeInsets,
    /// 底部导航指示条。
    pub navigation_indicator: HarmonySafeInsets,
    /// PC `2in1` 窗口标题栏三键避让矩形(仅 `Pc2In1` 形态生效)。
    pub titlebar: Option<TitlebarAvoidRect>,
}

impl HarmonyAvoidArea {
    /// 按设备形态合并全部避让区为单一 [`HarmonySafeInsets`]。
    #[must_use]
    pub fn resolved_insets(&self, form_factor: HarmonyFormFactor) -> HarmonySafeInsets {
        let mut merged = self
            .system_bar
            .union(self.cutout)
            .union(self.keyboard)
            .union(self.navigation_indicator);
        if form_factor == HarmonyFormFactor::Pc2In1
            && let Some(titlebar) = self.titlebar
        {
            merged = merged.union(HarmonySafeInsets {
                top: titlebar.height,
                ..HarmonySafeInsets::zero()
            });
        }
        merged
    }

    /// 根据视口尺寸和设备形态计算扣除避让区后的安全内容矩形。
    #[must_use]
    pub fn content_rect(&self, viewport: Size<f32>, form_factor: HarmonyFormFactor) -> Rect {
        let insets = self.resolved_insets(form_factor);
        let width = (viewport.width - insets.left - insets.right).max(0.0);
        let height = (viewport.height - insets.top - insets.bottom).max(0.0);
        Rect {
            x: insets.left,
            y: insets.top,
            width,
            height,
        }
    }
}

/// `OH_InputMethod` 到 [`ImeEvent`] 与光标矩形的纯安全桥接。
#[derive(Clone, Debug, Default)]
pub struct HarmonyImeBridge {
    active: bool,
    preedit: String,
    caret_rect: Option<Rect>,
    pending: Vec<ImeEvent>,
}

impl HarmonyImeBridge {
    /// 构造空闲输入法桥。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 输入法绑定成功(`Begin`)。
    pub fn on_attach(&mut self) {
        self.active = true;
        self.preedit.clear();
        self.pending.push(ImeEvent::Begin);
    }

    /// 输入法解绑(`Cancel` 若尚有未提交预编辑)。
    pub fn on_detach(&mut self) {
        if self.active && !self.preedit.is_empty() {
            self.pending.push(ImeEvent::Cancel);
        }
        self.active = false;
        self.preedit.clear();
    }

    /// 更新预编辑文本与光标范围(字节或字符索引由宿主透传)。
    pub fn on_preedit_changed(
        &mut self,
        text: impl Into<String>,
        _cursor_start: usize,
        _cursor_end: usize,
    ) {
        if !self.active {
            self.on_attach();
        }
        let text = text.into();
        self.preedit.clone_from(&text);
        self.pending.push(ImeEvent::Preedit(text));
    }

    /// 提交最终文本并清空预编辑缓冲。
    pub fn on_commit_text(&mut self, text: impl Into<String>) {
        if !self.active {
            self.on_attach();
        }
        let text = text.into();
        self.preedit.clear();
        self.pending.push(ImeEvent::Commit(text));
    }

    /// 同步宿主光标矩形(供候选词浮窗定位)。
    pub fn update_caret_rect(&mut self, rect: Rect) {
        self.caret_rect = Some(rect);
    }

    /// 当前光标矩形。
    #[must_use]
    pub const fn caret_rect(&self) -> Option<Rect> {
        self.caret_rect
    }

    /// 当前是否处于活跃组合会话。
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// 取走全部待投递的 [`ImeEvent`]。
    pub fn drain_events(&mut self) -> Vec<ImeEvent> {
        std::mem::take(&mut self.pending)
    }
}

/// 鸿蒙跨设备接续(`onContinue`)状态包。
#[derive(Clone, Debug, PartialEq)]
pub struct HarmonyContinuityPacket {
    /// 应用自定义业务 schema 版本号。
    pub schema_version: u16,
    /// 当前页面路由标识。
    pub route: String,
    /// 当前聚焦节点 ID(若有)。
    pub focused_node_id: Option<u64>,
    /// 命名滚动容器偏移列表。
    pub scroll_offsets: Vec<(String, f32)>,
    /// 应用自定义 JSON 状态载荷。
    pub state_json: String,
}

impl HarmonyContinuityPacket {
    /// 编码为带魔数、版本字节与 FNV-1a 校验和的确定性字节流。
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.route.len() + self.state_json.len());
        out.extend_from_slice(CONTINUITY_MAGIC);
        out.push(CONTINUITY_VERSION);
        out.extend_from_slice(&self.schema_version.to_le_bytes());
        write_str(&mut out, &self.route);
        match self.focused_node_id {
            Some(id) => {
                out.push(1);
                out.extend_from_slice(&id.to_le_bytes());
            }
            None => out.push(0),
        }
        out.extend_from_slice(&(self.scroll_offsets.len() as u32).to_le_bytes());
        for (name, offset) in &self.scroll_offsets {
            write_str(&mut out, name);
            out.extend_from_slice(&offset.to_le_bytes());
        }
        write_str(&mut out, &self.state_json);
        let checksum = fnv1a_32(&out);
        out.extend_from_slice(&checksum.to_le_bytes());
        out
    }

    /// 校验魔数、版本、边界、UTF-8 与 FNV-1a 校验和后解码。
    ///
    /// # Errors
    /// 任一校验失败返回 [`FormaError::InvalidOperation`]。
    pub fn decode(bytes: &[u8]) -> Result<Self, FormaError> {
        if bytes.len() < 4 + 1 + 2 + 4 {
            return Err(invalid_stage("FHMC 接续包长度不足"));
        }
        let payload_len = bytes.len() - 4;
        let payload = &bytes[..payload_len];
        let expected_sum = u32::from_le_bytes(
            bytes[payload_len..]
                .try_into()
                .map_err(|_| invalid_stage("FHMC 校验和字段无效"))?,
        );
        if fnv1a_32(payload) != expected_sum {
            return Err(invalid_stage("FHMC 接续包校验和不匹配"));
        }
        if &payload[..4] != CONTINUITY_MAGIC {
            return Err(invalid_stage("FHMC 接续包魔数无效"));
        }
        if payload[4] != CONTINUITY_VERSION {
            return Err(invalid_stage("FHMC 接续包版本不受支持"));
        }
        let mut cur = ByteCursor::new(&payload[5..]);
        let schema_version = cur.read_u16()?;
        let route = cur.read_str()?;
        let focused_node_id = match cur.read_u8()? {
            0 => None,
            1 => Some(cur.read_u64()?),
            _ => return Err(invalid_stage("FHMC focus 标志字节非法")),
        };
        let scroll_count = cur.read_u32()? as usize;
        if scroll_count > 1024 {
            return Err(invalid_stage("FHMC 滚动容器数量超出上限"));
        }
        let mut scroll_offsets = Vec::with_capacity(scroll_count);
        for _ in 0..scroll_count {
            let name = cur.read_str()?;
            let offset = cur.read_f32()?;
            if !offset.is_finite() {
                return Err(invalid_stage("FHMC 滚动偏移非有限数"));
            }
            scroll_offsets.push((name, offset));
        }
        let state_json = cur.read_str()?;
        if !cur.is_eof() {
            return Err(invalid_stage("FHMC 接续包存在多余尾部字节"));
        }
        Ok(Self {
            schema_version,
            route,
            focused_node_id,
            scroll_offsets,
            state_json,
        })
    }
}

/// 面向 `OH_ArkUI_AccessibilityProvider` 的镜像无障碍节点。
#[derive(Clone, Debug, PartialEq)]
pub struct HarmonyAccessibilityNode {
    /// 节点 ID(`index << 32 | generation`)。
    pub node_id: u64,
    /// 语义角色。
    pub role: Role,
    /// 可读名称。
    pub name: String,
    /// 是否处于聚焦状态。
    pub focused: bool,
    /// 是否禁用。
    pub disabled: bool,
    /// 逻辑像素边界矩形(v3 线格式)。
    pub rect: Option<Rect>,
}

impl From<&DecodedNodeV2> for HarmonyAccessibilityNode {
    fn from(node: &DecodedNodeV2) -> Self {
        Self {
            node_id: node.id,
            role: role_from_u8(node.role),
            name: node.name.clone(),
            focused: (node.states & AxStates::FOCUSED.bits()) != 0,
            disabled: (node.states & AxStates::DISABLED.bits()) != 0,
            rect: node.rect.map(|[x, y, width, height]| Rect {
                x,
                y,
                width,
                height,
            }),
        }
    }
}

/// 鸿蒙无障碍增量桥接器:消费 [`decode_tree_update_v3`] 维护稳定节点表。
#[derive(Clone, Debug, Default)]
pub struct HarmonyAccessibilityBridge {
    nodes: BTreeMap<u64, HarmonyAccessibilityNode>,
    focus: Option<u64>,
}

impl HarmonyAccessibilityBridge {
    /// 创建空桥接器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 应用一次 v3 无障碍增量更新载荷,返回本批变更与移除条目总数。
    ///
    /// # Errors
    /// v3 载荷损坏或版本不符时返回 [`FormaError::InvalidOperation`],且保持旧状态不变。
    pub fn apply_update_v3(&mut self, bytes: &[u8]) -> Result<usize, FormaError> {
        let decoded = decode_tree_update_v3(bytes)
            .ok_or_else(|| invalid_stage("AccessKit v3 载荷解码失败"))?;
        for removed in &decoded.removed {
            self.nodes.remove(removed);
            if self.focus == Some(*removed) {
                self.focus = None;
            }
        }
        for node in &decoded.changed {
            self.nodes
                .insert(node.id, HarmonyAccessibilityNode::from(node));
        }
        if let Some(focus) = decoded.focus {
            self.focus = Some(focus);
        }
        Ok(decoded.changed.len() + decoded.removed.len())
    }

    /// 返回当前焦点节点 ID。
    #[must_use]
    pub const fn focus(&self) -> Option<u64> {
        self.focus
    }

    /// 按节点 ID 查询镜像节点。
    #[must_use]
    pub fn node(&self, id: u64) -> Option<&HarmonyAccessibilityNode> {
        self.nodes.get(&id)
    }

    /// 当前维护的节点数量。
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// 节点表是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// 导出当前全部镜像节点快照(按节点 ID 升序)。
    #[must_use]
    pub fn snapshot(&self) -> Vec<HarmonyAccessibilityNode> {
        self.nodes.values().cloned().collect()
    }
}

fn validate_surface_size(width: u32, height: u32) -> Result<(), FormaError> {
    if width == 0 || height == 0 {
        return Err(invalid_stage("SurfaceHolder 尺寸必须大于 0"));
    }
    Ok(())
}

fn invalid_stage(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_owned(),
    }
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

struct ByteCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ByteCursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    const fn is_eof(&self) -> bool {
        self.pos == self.bytes.len()
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], FormaError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| invalid_stage("FHMC 游标溢出"))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| invalid_stage("FHMC 载荷意外截断"))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, FormaError> {
        Ok(self.take(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, FormaError> {
        let raw: [u8; 2] = self
            .take(2)?
            .try_into()
            .map_err(|_| invalid_stage("FHMC u16 读取失败"))?;
        Ok(u16::from_le_bytes(raw))
    }

    fn read_u32(&mut self) -> Result<u32, FormaError> {
        let raw: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| invalid_stage("FHMC u32 读取失败"))?;
        Ok(u32::from_le_bytes(raw))
    }

    fn read_u64(&mut self) -> Result<u64, FormaError> {
        let raw: [u8; 8] = self
            .take(8)?
            .try_into()
            .map_err(|_| invalid_stage("FHMC u64 读取失败"))?;
        Ok(u64::from_le_bytes(raw))
    }

    fn read_f32(&mut self) -> Result<f32, FormaError> {
        let raw: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| invalid_stage("FHMC f32 读取失败"))?;
        Ok(f32::from_le_bytes(raw))
    }

    fn read_str(&mut self) -> Result<String, FormaError> {
        let len = self.read_u32()? as usize;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| invalid_stage("FHMC 字符串非合法 UTF-8"))
    }
}

/// 将 `forma_kernel::Role as u8` 判别值还原为 [`Role`]。
const fn role_from_u8(raw: u8) -> Role {
    match raw {
        0 => Role::Button,
        1 => Role::TextInput,
        2 => Role::Switch,
        3 => Role::Checkbox,
        4 => Role::Radio,
        5 => Role::Link,
        6 => Role::Slider,
        7 => Role::Tab,
        8 => Role::TabPanel,
        9 => Role::Dialog,
        10 => Role::Image,
        11 => Role::Text,
        12 => Role::Heading,
        13 => Role::List,
        14 => Role::ListItem,
        15 => Role::Navigation,
        16 => Role::Generic,
        17 => Role::ProgressBar,
        18 => Role::Alert,
        19 => Role::Menu,
        20 => Role::MenuItem,
        21 => Role::Tree,
        22 => Role::Grid,
        23 => Role::ComboBox,
        24 => Role::Tooltip,
        25 => Role::TabList,
        26 => Role::Status,
        _ => Role::Generic,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{AccessibilityTree, NodeId};

    use super::*;

    #[test]
    fn surface_holder_lifecycle_enforces_valid_transitions() {
        let mut holder = HarmonySurfaceHolder::new();
        assert_eq!(holder.state(), HarmonySurfaceHolderState::Detached);
        assert!(!holder.can_present());
        assert!(holder.on_shown().is_err());
        assert!(holder.on_created(0, 100).is_err());

        holder.on_created(1080, 2400).unwrap();
        assert!(!holder.can_present());
        holder.on_shown().unwrap();
        assert!(holder.can_present());
        holder.on_resized(1200, 2600).unwrap();
        assert_eq!(
            holder.state(),
            HarmonySurfaceHolderState::Shown {
                width: 1200,
                height: 2600
            }
        );
        holder.on_hidden().unwrap();
        assert!(!holder.can_present());
        holder.on_destroyed();
        assert!(holder.on_created(100, 100).is_err());
        assert!(holder.on_shown().is_err());
    }

    #[test]
    fn avoid_area_merges_titlebar_only_for_pc_2in1() {
        let avoid = HarmonyAvoidArea {
            system_bar: HarmonySafeInsets {
                top: 24.0,
                ..HarmonySafeInsets::zero()
            },
            cutout: HarmonySafeInsets {
                top: 32.0,
                ..HarmonySafeInsets::zero()
            },
            keyboard: HarmonySafeInsets {
                bottom: 240.0,
                ..HarmonySafeInsets::zero()
            },
            navigation_indicator: HarmonySafeInsets {
                bottom: 28.0,
                ..HarmonySafeInsets::zero()
            },
            titlebar: Some(TitlebarAvoidRect {
                height: 44.0,
                buttons_width: 132.0,
                align_right: true,
            }),
        };
        let mobile = avoid.resolved_insets(HarmonyFormFactor::Mobile);
        assert_eq!(mobile.top, 32.0);
        assert_eq!(mobile.bottom, 240.0);

        let pc = avoid.resolved_insets(HarmonyFormFactor::Pc2In1);
        assert_eq!(pc.top, 44.0);
        assert_eq!(pc.bottom, 240.0);

        let rect = avoid.content_rect(
            Size {
                width: 1280.0,
                height: 800.0,
            },
            HarmonyFormFactor::Pc2In1,
        );
        assert_eq!(rect.y, 44.0);
        assert_eq!(rect.height, 800.0 - 44.0 - 240.0);
    }

    #[test]
    fn ime_bridge_emits_begin_preedit_commit_and_tracks_caret() {
        let mut ime = HarmonyImeBridge::new();
        ime.on_attach();
        ime.on_preedit_changed("ni", 2, 2);
        ime.update_caret_rect(Rect {
            x: 10.0,
            y: 20.0,
            width: 2.0,
            height: 18.0,
        });
        ime.on_commit_text("你");
        assert!(ime.is_active());
        assert_eq!(ime.caret_rect().unwrap().x, 10.0);
        assert_eq!(
            ime.drain_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("ni".to_owned()),
                ImeEvent::Commit("你".to_owned()),
            ]
        );
        ime.on_detach();
        assert!(!ime.is_active());
    }

    #[test]
    fn continuity_packet_round_trips_and_rejects_corruption() {
        let packet = HarmonyContinuityPacket {
            schema_version: 3,
            route: "/editor/doc-1".to_owned(),
            focused_node_id: Some(42),
            scroll_offsets: vec![("main".to_owned(), 128.5)],
            state_json: "{\"draft\":\"hello\"}".to_owned(),
        };
        let encoded = packet.encode();
        let decoded = HarmonyContinuityPacket::decode(&encoded).unwrap();
        assert_eq!(decoded, packet);

        let mut corrupted = encoded.clone();
        corrupted[8] ^= 0xFF;
        assert!(HarmonyContinuityPacket::decode(&corrupted).is_err());
        assert!(HarmonyContinuityPacket::decode(&encoded[..encoded.len() - 1]).is_err());
    }

    #[test]
    fn accessibility_bridge_applies_encoded_v3_update_and_handles_removal() {
        let mut tree = AccessibilityTree::default();
        let id = NodeId {
            index: 7,
            generation: 2,
        };
        tree.register(id, Role::Button, "确认").unwrap();
        tree.update_states(id, AxStates::FOCUSED).unwrap();
        tree.update_rect(
            id,
            Rect {
                x: 12.0,
                y: 24.0,
                width: 96.0,
                height: 40.0,
            },
        )
        .unwrap();
        tree.set_focus(Some(id)).unwrap();
        let update = tree.take_tree_update().unwrap();
        let v3_bytes = update.encode_v3(&tree);

        let mut bridge = HarmonyAccessibilityBridge::new();
        let count = bridge.apply_update_v3(&v3_bytes).unwrap();
        assert_eq!(count, 1);
        assert_eq!(bridge.len(), 1);
        let packed = (u64::from(id.index) << 32) | u64::from(id.generation);
        assert_eq!(bridge.focus(), Some(packed));
        let node = bridge.node(packed).unwrap();
        assert_eq!(node.role, Role::Button);
        assert_eq!(node.name, "确认");
        assert!(node.focused);
        assert_eq!(node.rect.unwrap().width, 96.0);

        tree.unregister(id).unwrap();
        let remove_bytes = tree.take_tree_update().unwrap().encode_v3(&tree);
        bridge.apply_update_v3(&remove_bytes).unwrap();
        assert!(bridge.is_empty());
        assert_eq!(bridge.focus(), None);
        assert!(bridge.apply_update_v3(&[99, 0]).is_err());
    }
}
