//! 视觉与主题服务(`VisualThemeService`, SPEC-02-R2.1):
//! 令牌解析、颜色/角色/表面材质与自适应环境,所有变更精确标记绘制/布局脏位。

use forma_kernel::{
    AdaptiveEnvironment, BoxShadowSpec, ColorRole, EnvironmentSignal, FocusRingSpec, FormaError,
    NodeArena, NodeId, NodeTable, ResolvedMaterial, ResolvedTokenSet, SCRIM_ALPHA, Stroke,
    SurfaceRole,
};

use crate::paint::CustomPaint;

/// 节点级令牌解析事实(AX-M20)。
#[derive(Clone, Copy, Debug)]
pub struct NodeTokenInfo {
    /// 绑定的颜色角色;`None` = 字面色。
    pub color_role: Option<ColorRole>,
    /// 当前生效色(RGBA,预乘 8bit)。
    pub color_rgba: [u8; 4],
}

/// 视觉与主题状态聚合。
pub(crate) struct VisualThemeService {
    /// 自适应环境快照(platform-dlp §4.1;AX-M17 详设 §2.2)。
    pub(crate) adaptive_env: AdaptiveEnvironment,
    /// 背景字面色表(节点 → RGBA8)。
    pub(crate) colors: NodeTable<[u8; 4]>,
    /// 语义角色绑定表。
    pub(crate) color_roles: NodeTable<ColorRole>,
    /// 前景/文本字面色表(节点 → RGBA8)。
    pub(crate) ink_colors: NodeTable<[u8; 4]>,
    /// 前景/文本语义颜色角色绑定表。
    pub(crate) ink_color_roles: NodeTable<ColorRole>,
    /// 显式表面声明表。
    pub(crate) surface_roles: NodeTable<SurfaceRole>,
    /// 组合根按当前环境解析出的表面材质。
    pub(crate) surface_materials: NodeTable<ResolvedMaterial>,
    /// 当前解析令牌集(`None` = 未注入)。
    pub(crate) resolved: Option<ResolvedTokenSet>,
    /// 聚焦环颜色(设备 RGBA8)。
    pub(crate) focus_ring_color: [u8; 4],
    /// 焦点环渲染规格(SPEC-03-R3.5;默认 Ring/width=2/offset=0 保持像素对拍)。
    pub(crate) focus_ring_spec: FocusRingSpec,
    /// 节点圆角表(顺时针:左上/右上/右下/左下)。
    pub(crate) corner_radii: NodeTable<[f32; 4]>,
    /// 节点描边表。
    pub(crate) borders: NodeTable<Stroke>,
    /// 节点描边语义颜色角色绑定表(优先于字面描边色)。
    pub(crate) border_roles: NodeTable<ColorRole>,
    /// 节点盒阴影表。
    pub(crate) shadows: NodeTable<BoxShadowSpec>,
    /// 节点自定义控件绘制指令(源自 `ControlStyleDelegate`;节点局部坐标)。
    pub(crate) custom_paint: NodeTable<CustomPaint>,
    /// 光标颜色(预乘 RGBA)。
    pub(crate) caret_color: [u8; 4],
    /// 选区高亮色(预乘 RGBA)。
    pub(crate) selection_color: [u8; 4],
}

impl Default for VisualThemeService {
    fn default() -> Self {
        Self::new()
    }
}

impl VisualThemeService {
    pub(crate) fn new() -> Self {
        Self {
            adaptive_env: AdaptiveEnvironment::default(),
            colors: NodeTable::new(),
            color_roles: NodeTable::new(),
            ink_colors: NodeTable::new(),
            ink_color_roles: NodeTable::new(),
            surface_roles: NodeTable::new(),
            surface_materials: NodeTable::new(),
            resolved: None,
            focus_ring_color: [24, 24, 27, 255],
            focus_ring_spec: FocusRingSpec::default(),
            corner_radii: NodeTable::new(),
            borders: NodeTable::new(),
            border_roles: NodeTable::new(),
            shadows: NodeTable::new(),
            custom_paint: NodeTable::new(),
            caret_color: [24, 24, 27, 255],
            selection_color: [28, 61, 116, 120],
        }
    }

    /// 原子卸载单节点的视觉状态。
    pub(crate) fn remove_node(&mut self, node: NodeId) {
        self.colors.remove(node);
        self.color_roles.remove(node);
        self.ink_colors.remove(node);
        self.ink_color_roles.remove(node);
        self.surface_roles.remove(node);
        self.surface_materials.remove(node);
        self.corner_radii.remove(node);
        self.borders.remove(node);
        self.border_roles.remove(node);
        self.shadows.remove(node);
        self.custom_paint.remove(node);
    }

    /// 设置节点圆角,返回是否变化。
    pub(crate) fn set_corner_radii(&mut self, node: NodeId, radii: Option<[f32; 4]>) -> bool {
        let prev = match radii {
            Some(r) => self.corner_radii.insert(node, r),
            None => self.corner_radii.remove(node),
        };
        prev != radii
    }

    /// 设置节点描边,返回是否变化。
    pub(crate) fn set_border(&mut self, node: NodeId, border: Option<Stroke>) -> bool {
        let prev = match border {
            Some(b) => self.borders.insert(node, b),
            None => self.borders.remove(node),
        };
        prev != border
    }

    /// 绑定节点描边语义颜色角色,返回是否发生实际变化。
    pub(crate) fn bind_border_role(&mut self, node: NodeId, role: Option<ColorRole>) -> bool {
        let prev = match role {
            Some(r) => self.border_roles.insert(node, r),
            None => self.border_roles.remove(node),
        };
        prev != role
    }

    /// 节点当前生效的描边:若绑定了语义角色且持有令牌集,则使用令牌色覆盖字面色。
    #[must_use]
    pub(crate) fn node_border(&self, node: NodeId) -> Option<Stroke> {
        let mut stroke = self.borders.get(node).copied()?;
        if let (Some(tokens), Some(role)) = (self.resolved, self.border_roles.get(node)) {
            stroke.color = tokens.get(*role);
        }
        Some(stroke)
    }

    /// 设置节点盒阴影,返回是否变化。
    pub(crate) fn set_shadow(&mut self, node: NodeId, shadow: Option<BoxShadowSpec>) -> bool {
        let prev = match shadow {
            Some(s) => self.shadows.insert(node, s),
            None => self.shadows.remove(node),
        };
        prev != shadow
    }

    /// 设置节点自定义绘制载荷(静态或动态回调),返回是否变化。
    pub(crate) fn set_custom_paint_v2(&mut self, node: NodeId, paint: Option<CustomPaint>) -> bool {
        match paint {
            Some(p) => {
                let changed = self.custom_paint.get(node) != Some(&p);
                self.custom_paint.insert(node, p);
                changed
            }
            None => self.custom_paint.remove(node).is_some(),
        }
    }

    /// 注入解析后的令牌集;同步引擎级三色。
    pub(crate) fn set_resolved_tokens(&mut self, tokens: ResolvedTokenSet) {
        self.focus_ring_color = tokens.get(ColorRole::FocusRing);
        self.caret_color = tokens.get(ColorRole::Text);
        self.selection_color = with_alpha_bytes(tokens.get(ColorRole::Accent), 120);
        self.resolved = Some(tokens);
    }

    /// 设置字面背景色,返回是否发生实际变化。
    pub(crate) fn set_color(&mut self, node: NodeId, rgba: Option<[u8; 4]>) -> bool {
        let prev = match rgba {
            Some(c) => self.colors.insert(node, c),
            None => self.colors.remove(node),
        };
        prev != rgba
    }

    /// 绑定节点颜色角色,返回是否发生实际变化。
    pub(crate) fn bind_color_role(&mut self, node: NodeId, role: Option<ColorRole>) -> bool {
        let prev = match role {
            Some(r) => self.color_roles.insert(node, r),
            None => self.color_roles.remove(node),
        };
        prev != role
    }

    /// 设置前景/文本字面色,返回是否发生实际变化。
    pub(crate) fn set_ink_color(&mut self, node: NodeId, rgba: Option<[u8; 4]>) -> bool {
        let prev = match rgba {
            Some(c) => self.ink_colors.insert(node, c),
            None => self.ink_colors.remove(node),
        };
        prev != rgba
    }

    /// 清除节点前景/文本字面色,返回是否发生实际变化。
    pub(crate) fn clear_ink_color(&mut self, node: NodeId) -> bool {
        self.set_ink_color(node, None)
    }

    /// 绑定节点前景/文本颜色角色,返回是否发生实际变化。
    pub(crate) fn bind_ink_color_role(&mut self, node: NodeId, role: Option<ColorRole>) -> bool {
        let prev = match role {
            Some(r) => self.ink_color_roles.insert(node, r),
            None => self.ink_color_roles.remove(node),
        };
        prev != role
    }

    /// 绑定节点表面角色,返回是否发生实际变化。
    pub(crate) fn bind_surface_role(&mut self, node: NodeId, role: Option<SurfaceRole>) -> bool {
        let prev = match role {
            Some(r) => self.surface_roles.insert(node, r),
            None => self.surface_roles.remove(node),
        };
        prev != role
    }

    /// 绑定节点表面材质,返回是否发生实际变化。
    pub(crate) fn bind_surface_material(
        &mut self,
        node: NodeId,
        material: Option<ResolvedMaterial>,
    ) -> bool {
        let prev = match material {
            Some(m) => self.surface_materials.insert(node, m),
            None => self.surface_materials.remove(node),
        };
        prev != material
    }

    /// 切换自适应环境,返回 `(text_scale 是否改变, paint 是否改变, reduced_motion 是否开启)`。
    pub(crate) fn set_adaptive_environment(
        &mut self,
        env: AdaptiveEnvironment,
    ) -> Result<(bool, bool, bool), FormaError> {
        env.validate()?;
        let layout_changed = self.adaptive_env.text_scale.to_bits() != env.text_scale.to_bits();
        let paint_changed = layout_changed
            || self.adaptive_env.glass_opacity.to_bits() != env.glass_opacity.to_bits()
            || self.adaptive_env.reduced_motion != env.reduced_motion
            || self.adaptive_env.primary_pointer != env.primary_pointer;
        let reduced = env.reduced_motion;
        self.adaptive_env = env;
        Ok((layout_changed, paint_changed, reduced))
    }

    /// 应用单条环境信号,返回 `(text_scale 是否改变, paint 是否改变, reduced_motion 是否开启)`。
    pub(crate) fn apply_environment_signal(
        &mut self,
        signal: EnvironmentSignal,
    ) -> Result<(bool, bool, bool), FormaError> {
        let mut env = self.adaptive_env.clone();
        signal.apply_to(&mut env)?;
        self.set_adaptive_environment(env)
    }

    /// 表面材质的填充透明度(规范 §6.2 跨平台降级总表 + §6.1 EI-02)。
    #[must_use]
    pub(crate) fn surface_fill_alpha(&self, node: NodeId) -> f32 {
        match self.surface_roles.get(node) {
            Some(SurfaceRole::Scrim) => SCRIM_ALPHA,
            Some(SurfaceRole::Chrome | SurfaceRole::Transient) => {
                let glass = self.adaptive_env.glass_opacity;
                if glass <= 0.0 { 1.0 } else { glass }
            }
            _ => 1.0,
        }
    }

    /// 节点当前生效的颜色:已绑角色且持有令牌集 → 令牌色;否则字面色。
    #[must_use]
    pub(crate) fn node_color(&self, node: NodeId) -> Option<[u8; 4]> {
        if let (Some(tokens), Some(role)) = (self.resolved, self.color_roles.get(node)) {
            return Some(tokens.get(*role));
        }
        self.colors.get(node).copied()
    }

    /// 节点当前生效的前景/文本色:已绑角色且持有令牌集 → 令牌色;否则前景字面色。
    #[must_use]
    pub(crate) fn node_ink_color(&self, node: NodeId) -> Option<[u8; 4]> {
        if let (Some(tokens), Some(role)) = (self.resolved, self.ink_color_roles.get(node)) {
            return Some(tokens.get(*role));
        }
        self.ink_colors.get(node).copied()
    }

    /// 节点级令牌解析事实。
    #[must_use]
    pub(crate) fn node_token_info(&self, node: NodeId) -> Option<NodeTokenInfo> {
        let color_rgba = self.node_color(node)?;
        Some(NodeTokenInfo {
            color_role: self.color_roles.get(node).copied(),
            color_rgba,
        })
    }

    /// 焦点环背景取色(EI-04):节点自身有色取自身,否则取最近有色祖先。
    #[must_use]
    pub(crate) fn focus_backdrop(&self, tree: &NodeArena, node: NodeId) -> Option<[u8; 4]> {
        if let Some(own) = self.node_color(node) {
            return Some(own);
        }
        let mut current = tree.parent(node).ok().flatten();
        while let Some(parent) = current {
            if let Some(color) = self.node_color(parent) {
                return Some(color);
            }
            current = tree.parent(parent).ok().flatten();
        }
        None
    }

    /// 节点实际使用的焦点环颜色(EI-04)。
    #[must_use]
    pub(crate) fn focus_ring_color_for(&self, tree: &NodeArena, node: NodeId) -> [u8; 4] {
        match self.resolved {
            Some(tokens) => tokens.focus_ring_color_for(self.focus_backdrop(tree, node)),
            None => self.focus_ring_color,
        }
    }

    /// 墨色:前景/文本色 → 节点色 → 令牌集正文色 → 黑。
    pub(crate) fn ink_color(&self, node: NodeId) -> [u8; 4] {
        self.node_ink_color(node)
            .or_else(|| self.node_color(node))
            .or_else(|| self.resolved.map(|tokens| tokens.get(ColorRole::Text)))
            .unwrap_or([0, 0, 0, 255])
    }
}

/// 替换 RGBA alpha 字节并预乘 RGB(选区色用)。
pub(crate) fn with_alpha_bytes(rgba: [u8; 4], alpha: u8) -> [u8; 4] {
    let scale = f32::from(alpha) / 255.0;
    [
        (f32::from(rgba[0]) * scale).round() as u8,
        (f32::from(rgba[1]) * scale).round() as u8,
        (f32::from(rgba[2]) * scale).round() as u8,
        alpha,
    ]
}
