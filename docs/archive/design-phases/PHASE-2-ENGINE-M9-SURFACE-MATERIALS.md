# E-M9 详设 · 逐表面材质接入绘制(SurfaceRole → 像素)

状态:实现中(Round 123 起) · 规范锚点:platform-design-languages §6.2(五类 SurfaceRole 材质解析与降级总表)、§6.1 EI-02(Adaptive Glass Legibility Guard)、core-engine §7(DLP 契约 `resolve_material(role, env)`)。

## 1. 问题

E-M8 之后引擎按语义色角色取墨色与底色、高对比浮层描边由 `ColorRole::Elevated` 特判,但规范的**表面材质语义**仍停在数据面:

- `forma-kernel::extension` 已定义 `SurfaceRole`(5 类)与 `ResolvedMaterial{color,border}`,DLP 契约已有 `resolve_material(role, env)`;设计层 `resolution::resolve_material` 按档位出色与描边——**引擎零消费**。
- 两个前端都没有 Surface 原语入口:业务层无法声明 `Surface(role)`,自然无法按角色吃材质。
- `glass_opacity` 轴被 `set_adaptive_env` 记录后不出任何像素差异(ax server 描述原话"recorded and resolved only (no pixel change yet)")。
- 材质阶梯 `Full → Balanced → Solid → HighContrast` 只由 `contrast_mode` 驱动,规范轴 4 的"降透明/省电→纯色"路径缺位(内核环境只有 `glass_opacity`/`reduced_motion` 可承载,无 power_saver/window_focused 轴)。

## 2. 契约设计

### 2.1 材质档位吃进 glass_opacity(设计层)

`material_tier(env)` 扩为:

1. `ContrastMode::High | ForcedColors` → `HighContrast`(不变);
2. `glass_opacity == 0.0`(规范语义:ultraclear = 用户关透明,等价 reduced transparency)→ `Solid`(表面强制不透明);
3. 其余 → `Full`。

内核 `AdaptiveEnvironment::validate` 已夹 `glass_opacity ∈ [0,1]`,零值即 ultraclear;不新增内核轴(规范 power_saver/window_focused 属 OS 信号,待壳层接 OS 事件流时另立项)。

### 2.2 引擎:表面材质绑定与绘制

沿 E-M8 的「组合根解析、引擎只消费」模式:

- `FrameEngine::bind_surface_role(node, Option<SurfaceRole>)`:记录声明角色(语义面,P7 快照/审计可读)。
- `FrameEngine::bind_surface_material(node, Option<ResolvedMaterial>)`:记录组合根按当前环境解析出的材质(内核类型,引擎不依赖设计层)。
- 绘制(P5 场景录制):
  - 节点有 `surface_material` 时,底色取 `material.color` 替代 `node_color`(显式 Surface 声明优先于令牌角色推断);
  - **玻璃透明度**:engine 侧 `glass_fill_alpha(role, env.glass_opacity)`——
    - `Chrome | Transient`:alpha = `glass_opacity`(滑到 0 即纯透;tier 已落 Solid 的场景由组合根给不透明材质,alpha 不再衰减,双层保险);
    - `Scrim`:alpha = `SCRIM_ALPHA`(0.32,规范 §6.2 "scrim 32% 不透明黑";不随玻璃滑块走,遮罩必须保持视觉隔离);
    - `Canvas | Elevated`:alpha = 1(实色语义)。
    - 常量 `SCRIM_ALPHA` 入内核 extension.rs(护栏常量,§6.2);
  - **描边**:`material.border.is_some()` 时沿四边画 `surface_border_width` 实线(同 E-M8 路径);`ColorRole::Elevated` 的旧特判保留(它服务「字面色≈令牌色推断」的旧用法,新增是显式声明的正规通道),行为不变。
  - 环境变化 → 组合根重解析材质并重绑 → 只重画不重排(材质不进布局指纹,与 E-M8 同判:颜色不影响几何)。

### 2.3 组合根(设计层)

`resolution.rs` 增 `resolve_surface_materials(pack, roles: &[SurfaceRole], env) -> BTreeMap` 不引入——引擎绑定按节点散表,组合根逐节点调既有 `resolve_material(pack, role, env 经 material_tier)`。

### 2.4 前端入口

- Forma-TS:`Props.surface: "canvas"|"elevated"|"chrome"|"transient"|"scrim"`(仅 `view`);宿主持有 DLP 包,挂载时按当前环境解析材质并 `bind_surface_role` + `bind_surface_material`;宿主的 `set_resolved_tokens` 等价入口随之重绑材质(换环境/换包都走同一路径)。
- Forma-Rust DSL:`Element::surface(SurfaceRole)`;宿主同上。

### 2.5 环境切换重绑(ax 面)

- `set_adaptive_env` 在写入新环境后按新档位重绑已有 `surface_roles` 表:逐节点把内核角色映射回设计层角色,用当前 DLP 包 `resolve_material(pack, role, material_tier(&env))` 重解析并 `bind_surface_material`(角色不变,只重解析材质)。宿主创建时绑定一次,组合根负责环境切换后的重绑——与 TS/DSL 入口同一份设计层结果。

## 3. 不做(留痕)

- EI-02 运行时 Mipmap 亮度方差采样与动态雾度增益(需 GPU/离屏纹理,待渲染后端;CPU 管线只做静态 alpha 与降级阶梯);
- Chrome 高对比「分割线」(分隔件,属组件语义非材质);
- power_saver/window_focused 轴与 OS 玻璃滑块挂接(壳层 OS 事件流阶段);
- 模糊/噪点 Acrylic 材质(CPU 管线无合成器;降级底线即实色)。

## 4. 验收

1. 设计层:`material_tier` 三分支行为化测试(标准/高对比/ultraclear)。
2. 引擎:表面节点像素 = 材质色 × 角色对应 alpha;Scrim 恒 0.32;Chrome/Transient alpha 随 `glass_opacity` 变;HC 材质描边画出;无 Surface 声明的节点像素不变(回归)。
3. 双前端:同一 Surface 树 + 环境切换,两端像素一致(对拍 M14);`set_adaptive_env` 后 Chrome 节点像素随 glass_opacity 变化(ax 面)。
4. 全门禁 + podman Linux 绿后提交。

## 5. 实现留痕(2026-12-10)

- 内核:`forma_kernel::SCRIM_ALPHA: f32 = 0.32`(extension.rs 导出;曾重复导出,去重单处)。
- 设计层:`material_tier` 三分支;`resolve_material` 既有接口复用。
- 引擎:`surface_roles`/`surface_materials` 两表 + `bind_surface_role`/`bind_surface_material`/`surface_fill_alpha`/`surface_role`;`collect_scene` 接材质底色(替代令牌推断)与角色 alpha、材质描边 push_edge_bars。`AdaptiveEnvironment` 默认 glass_opacity=0.6;`ResolvedTokenSet::from_colors` 默认描边宽 0,描边测试须显式置 2。
- TS 宿主:`Props.surface`(仅 view,unknown 报错);创建时绑定,角色字符串经 `surface_role_from_str` → 设计层 → `kernel_role` 显式映射内核形态(设计/内核两枚举非 Copy 转换,引擎表只收内核形态)。
- DSL:`Element::surface` + `.surface()` builder;mount 时绑定,None 清绑。辅助函数须置于 `#[cfg(test)]` 模块之前(items-after-test-module 被 clippy 拒)。
- ax:`set_adaptive_env` 尾部重绑(§2.5);`ResolvedTokenSet` colors 私有,取值用 `.get(ColorRole)`;材质 border 嵌套 `Option<Option<[u8;4]>>`。
- 对拍 M14:`surface_materials_render_identically_on_both_frontends`。教训:TS 宿主 view 默认 Column 布局且不支持 `x` 定位,横排需根节点显式 `direction:"row"`;TS 只在创建时绑定,对拍用同一份设计层结果手动重绑两端。
