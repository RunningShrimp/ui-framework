# E-M8 详设:环境裁决驱动的令牌/材质重解析

状态:已实现(提交见工作日志)
范围:`crates/forma-kernel/src/extension.rs` 与 `lib.rs`;`crates/forma-design/src/{resolution.rs, dlp.rs, lib.rs}`;`crates/forma-engine/src/engine.rs`;`crates/forma-runtime-ts/src/bridge.rs`;`crates/forma-rust-dsl/src/{view.rs, mount.rs}`;`crates/forma-ax/src/{server.rs, audit.rs}`;`crates/forma-parity/tests/parity.rs`。不动布局/文本/渲染层,不新增外部依赖。
前置:[platform-design-languages §4](../architecture/platform-design-languages-and-adaptive-environment.md) 四轴模型与仲裁链、[§6.1/§6.2](../architecture/platform-design-languages-and-adaptive-environment.md) 令牌/材质解析契约与降级阶梯;[core-engine §4.1](../architecture/core-engine-and-ergonomic-api.md) P2「四轴冲突仲裁与 DLP Token/材质解析」;AX-M17(提交 `5e0a414`,环境已能在运行时切换)。

## 1. 缺口与作废声明

### 1.1 现象

`set_adaptive_env` 把 `contrast_mode` 切到 `high`、或把 `dlp` 换成另一个包之后:

| 观测点 | 规范期望 | 实测(本里程碑之前) |
| --- | --- | --- |
| 已挂载的树 | 轴 4 优先级仅次于 EI,重解析令牌与材质,落到高对比安全态 | 帧像素零变化 |
| 文字/底色 | 走高对比调色板(实色 + 2px 描边) | 仍是挂载期取自 `DefaultPack` 的字面色 |
| `glass_opacity` | 材质沿 `Full → Balanced → Solid → HighContrast` 降级 | 只入环境与裁决回报 |

### 1.2 根因

- 引擎只有一种颜色表达:`FrameEngine::colors: BTreeMap<NodeId, [u8; 4]>`(`crates/forma-engine/src/engine.rs:345`),值是明值。三个前端都在挂载期把令牌解析成字面色写进去,此后令牌集与节点之间没有任何联系。
- `FrameEngine::set_adaptive_environment`(`engine.rs:538`)只消费 `text_scale` 与 `reduced_motion` 两根轴;`contrast_mode`、`dlp`、`glass_opacity` 只被持有。
- 内核的解析契约是占位:`ResolvedTokenSet { token_count }`、`ResolvedMaterial { material_token: String }`、`SurfaceRole` 只有 3 个值(规范是 5 个),trait `DesignLanguagePack` 全仓零实现零调用。
- 设计层有两套高对比定义并存:`HighContrastPack` 的令牌,以及 `DesignLanguagePack::material_color` 的「Elevated 白、其余黑」分支(`crates/forma-design/src/dlp.rs:247–262`)。

### 1.3 作废留痕

**作废对象一**:`docs/design/PHASE-3-AX-M17-ADAPTIVE-ENV.md` 的三处口径——§2.2「轴 2 `pointer`、轴 3 `dlp`、轴 4 `contrast_mode` / `glass_opacity`:引擎只持有不消费——令牌与材质解析在前端/DLP 层」;§2.3「`contrast_mode` / `glass_opacity` / `dlp` 只入环境与裁决,本里程碑不改变帧像素」;§5 差距表首行「换环境后已挂载的树没有重解析路径」。

**作废原因**:该口径把「重解析归前端还是引擎」当成未决问题挂起。本里程碑定了归属:解析函数在设计层(包与令牌的真源),解析结果的持有与消费在引擎(节点颜色的真源),前端只负责把「这个节点的颜色是哪个语义角色」绑定上去。`contrast_mode` 与 `dlp` 自此有像素后果;`glass_opacity` 仍无(见 §5)。

**作废对象二**:`crates/forma-design/src/dlp.rs` 中 `material_color` 的高对比分支「Elevated 白、其余黑」,以及 `PHASE-2-DLP-M2-MULTI-PACK.md:18` 里对应的降级规则描述。

**作废原因**:高对比表面只能有一套定义。`HighContrastPack` 的令牌(黑底、`[32,32,32]` 浮层、黄强调色、白边框)已通过 WCAG AA 测试(`high_contrast_pack_meets_wcag_aa_for_text`),且与规范 §6.2 材质表的「Canvas → 高对比纯色;Elevated → 纯色 + 2px 高对比实边框」一致;`material_color` 的黑白二值规则没有边框概念,与令牌表并存会让同一个「高对比」在不同调用点得到不同颜色。统一后浮层由黑底 + 白边框表达层级。

**后续**:注入令牌集后,引擎焦点环不再固定取正文墨色,改为按 EI-04 取色(优先 `focus_ring` 令牌,与被聚焦节点的底色对比度不足时回退),见 §2.1 与 §2.3。

## 2. 方案

一句话:**节点绑定语义角色,引擎持有一份解析后的令牌集,录制场景时现查;环境切换只换这一份,不重挂载、不重排。**

### 2.1 内核:占位换成真类型(`crates/forma-kernel/src/extension.rs`)

```rust
pub enum ColorRole { Background, Surface, Elevated, Text, TextMuted, Accent, OnAccent, Danger, Border, FocusRing }

pub struct ResolvedTokenSet {
    colors: [[u8; 4]; 10],   // 按 ColorRole::index() 排列,非预乘 RGBA8
    pub surface_border_width: u16, // 高对比安全态下为 2,其余为 0
}

pub enum SurfaceRole { Canvas, Elevated, Chrome, Transient, Scrim }   // 对齐规范 §6.1

pub struct ResolvedMaterial { pub color: [u8; 4], pub border: Option<[u8; 4]> }

pub const FOCUS_RING_MIN_CONTRAST: f32 = 3.0;   // EI-04:platform-design-languages §5.2

pub fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f32;   // WCAG 2.x 相对亮度对比度(1..=21),忽略 alpha

impl ResolvedTokenSet {
    pub fn focus_ring_color_for(&self, background: Option<[u8; 4]>) -> [u8; 4];
}
```

- `ColorRole` 带 `index()` / `name()`(与 `FramePhase` 同样的显式 match,不用宏);`ResolvedTokenSet::get(ColorRole) -> [u8; 4]`、`from_colors(...)` 构造。
- 内核不认识任何具体的包,也不做降级判断——它只提供「解析结果长什么样」。降级阶梯与高对比调色板属于设计层。
- **焦点环取色也放内核**(`focus_ring_color_for`):环画在节点自己的边缘上,必须与被聚焦节点的底色形成 ≥ 3:1。候选顺序 `focus_ring` → `on_accent` → `text` → `background`,取第一个与 `background` 对比度达标的;都不达标或没有背景时保持 `focus_ring`。实现中发现的设计缺陷:`DefaultPack` 的 `focus_ring` 与 `accent` 同为强调色,直接取令牌会让默认强调色按钮上的焦点环与底色同色(对拍 M5 的证据图因此缩水),EI-04 审计也会判不合格。`contrast_ratio` 落在内核作为唯一实现,设计层与审计侧原有两份私有拷贝改为委托,通道线性化阈值统一为 WCAG 2.1 的 `0.04045`(只影响取值为 10 的通道)。内核 no_std 线没有 `f32::powf` / `f32::sqrt`(两者都只在 `std` 里),线性化的 2.4 次幂按二进制展开 `10.0110 0110 …` 用私有牛顿平方根逐位相乘得到(`pow_2_4`),std 线上以 `powf` 逐点对照(`pow_2_4_matches_std_powf`)。
- `SurfaceRole` 由 3 值改为规范的 5 值是破坏性变更;全仓没有调用方,不需要兼容层。
- 内核依赖不变(零外部依赖)。LOC 增量约 190 行,预算内(现状 7602 / 15000)。

### 2.2 设计层:解析函数与高对比调色板(`crates/forma-design/src/resolution.rs`,新模块)

```rust
pub fn tokens_to_resolved(tokens: &Tokens) -> ResolvedTokenSet;
pub fn material_tier(env: &AdaptiveEnvironment) -> MaterialTier;
pub fn resolve_tokens(pack: &dyn DesignLanguagePack, tier: MaterialTier) -> ResolvedTokenSet;
pub fn resolve_material(pack: &dyn DesignLanguagePack, role: SurfaceRole, tier: MaterialTier) -> ResolvedMaterial;
pub enum FillBinding { None, Role(ColorRole), Custom }
pub fn fill_role_of_literal(tokens: &Tokens, rgba: [u8; 4]) -> Option<ColorRole>;
pub fn ink_role_of_literal(tokens: &Tokens, rgba: [u8; 4], on_fill: FillBinding) -> Option<ColorRole>;
```

- **契约的 env 形参在这里拆成两步**:env → 档位 → 令牌。档位有两条阶梯——内核环境的 `material_tier(&AdaptiveEnvironment)` 只看得到 `contrast_mode`(High | ForcedColors → HighContrast,否则 Full);`environment::resolve(&EnvironmentInput)` 看得到完整输入(透明度偏好、节能、GPU 档位)。两条阶梯产出同一个 `MaterialTier`,`resolve_tokens` 只吃档位,于是两条路径得到同一份令牌。
- `resolve_tokens(pack, tier)`:`HighContrast` → `HighContrastPack` 的令牌(任何包在高对比下都落到这一套系统高对比调色板,这是规范 §6.2 的降级底线),`surface_border_width = HighContrastPack` 的 `border_width`(2);`Solid` → 包自身令牌,但三个表面角色 alpha 强制 255;`Full` / `Balanced` → 包自身令牌(平面色下两档同色)。
- `resolve_material(pack, role, tier)`:`color` 沿用包的 `material_color(role, tier)`;`border` 仅在 `HighContrast` 且角色为 `Elevated` | `Transient` 时为 `Some(border 令牌)`。Chrome 在高对比下的「分割线」是分隔件不是边框,本里程碑不画(§5)。
- `material_color` 的高对比分支改为统一映射:Canvas → `HighContrastPack.background`、Elevated → `.elevated`、Chrome | Transient | Scrim → `.surface`(与 Full 档取令牌的分支同构)。
- **字面色绑定分底色与墨色两个函数**(实现中发现的设计缺陷,已在本里程碑内修正):单一顺序的 `role_of_literal` 无法工作——`DefaultPack` 的 `on_accent`、`surface`、`elevated` 同为纯白,「取首个相等」把强调底上的白色标签判成 `Surface`,高对比下会跟着表面变黑。
  - `fill_role_of_literal(tokens, rgba)`:底色与某个令牌色**完全相等**才返回该角色,顺序 Background → Surface → Elevated → Accent → Danger → Border → FocusRing → Text。Surface 与 Elevated 同为纯白时白色底色绑到 `Surface`;要让容器在高对比下拿到边框,前端应显式绑定 `Elevated`。
  - `ink_role_of_literal(tokens, rgba, on_fill)`:墨色推断带底色上下文 `FillBinding`。`Custom`(底色是自定义字面色)→ 不推断;底色已绑 `Accent` | `Danger` 且墨色等于 `on_accent` 令牌 → `OnAccent`;其余按 Text → TextMuted → Accent → Danger → Border → FocusRing 取首个匹配。墨色永不绑到表面三角色:底色未知时的纯白保持字面值。

### 2.3 引擎:角色绑定 + 一份解析令牌集(`crates/forma-engine/src/engine.rs`)

新增公开面:

```rust
pub fn set_resolved_tokens(&mut self, tokens: ResolvedTokenSet);
pub fn resolved_tokens(&self) -> Option<ResolvedTokenSet>;
pub fn bind_color_role(&mut self, node: NodeId, role: Option<ColorRole));
pub fn color_role(&self, node: NodeId) -> Option<ColorRole>;
pub fn node_color(&self, node: NodeId) -> Option<[u8; 4]>;
```

- **取色顺序**:节点绑定了角色 → 令牌集里对应颜色;没绑定 → `colors` 里的字面色;两者都没有 → `None`(文本在录制期取令牌集的 `Text`,没有令牌集时仍是黑色,保持既有行为)。字面色照旧保留在 `colors` 里,作为解绑后的回退值。
- **绑定是显式覆盖的反面**:绑了角色的节点随环境变;写了自定义字面色且没绑角色的节点不随环境变。前端只在「颜色确实来自令牌」时绑定(§2.4),所以这条规则对使用者是「用令牌就跟随,写字面色就不跟随」。
- **录制期现查**:P5 `collect_scene`(`engine.rs:1659`)每帧全量录制,没有逐节点绘制缓存,帧间只做 `scene_changed` 比较。所以 `set_resolved_tokens` 不需要遍历节点、不需要失效任何缓存——下一帧自然用新色,脏矩形与「帧是否变化」的判断也自然成立。
- **不触发重排**:令牌集不进 `LayoutInputs` 指纹,换令牌后 `layout_passes == 0`。这是「令牌重解析不等于重挂载」的落点。
- **描边**:绑定了 `Elevated` 角色的节点,在 `surface_border_width > 0` 时,底色之后画四条宽度为该值的条(色 = `Border` 令牌),条形算法复用焦点环(`t = width.min(w / 2).min(h / 2)`),保证零尺寸与 1px 节点不会越界。
- **引擎级三色**:`set_resolved_tokens` 同步 `focus_ring_color = tokens.focus_ring`、`caret_color = tokens.text`、`selection_color = accent 预乘 @ alpha 120`(与现有默认值 `[28, 61, 116, 120]` 同一算法:`r * 120 / 255` 等)。行为变更:未注入令牌集时三色保持现有默认;注入后插入符与选区直接取令牌,焦点环经 `focus_ring_color_for(node)` 按 EI-04 取色——背景取 `focus_backdrop(node)`(节点自身有颜色取自身,否则取最近的有色祖先,与审计同口径),`focus_ring` 令牌与背景对比度不足时回退。`focus_ring_color` 字段仍公开,含义是「令牌集的基础环色 / 无令牌集时的默认环色」;逐节点的实际环色以 `focus_ring_color_for` 为准。

### 2.4 前端:绑定角色,并在建立时注入基线令牌

- **组合根注入基线**:TS 宿主 `BridgeState::new`、DSL `mount` 在引擎还没有解析令牌集时,注入 `tokens_to_resolved(&DefaultPack.tokens())`。已经有令牌集(例如 agent 先切过高对比)则不覆盖——避免一次 `update()` 把高对比冲回默认。
- **TS 宿主**(`crates/forma-runtime-ts/src/bridge.rs`):调色板索引写色的两个点(`create_node` L266–271、更新路径 L570–575)同时 `bind_color_role(node, Some(索引对应的角色))`。选择控件:标记在「已选且未禁用」时绑 `Accent`、「未选且未禁用」时绑 `Surface`、禁用时不绑;标签在禁用时绑 `TextMuted`,否则绑 `Text`。字面色照旧写入 `colors`(现有测试 `bridge.rs:1185/1198` 的断言不变)。
- **DSL**(`crates/forma-rust-dsl/src/mount.rs`):`apply_element_style`(L295)、`update_text`(L230)以及 `diff_view` 的更新路径里,写入底色时用 `fill_role_of_literal(&tokens, rgba)` 推断并绑定;写入墨色时用 `ink_role_of_literal(&tokens, rgba, backdrop_binding(engine, node))`;底色上下文取**最近一个有底色的祖先**(`backdrop_binding`:沿祖先上溯,遇已绑角色 → `Role(r)`,遇未绑定的字面色 → `Custom`,透明容器跳过,到根仍无 → `None`)。实现中修正:只看直接父节点时,「强调色容器 → 透明行 → 白字」里的白字拿不到上下文,高对比下会跟着表面变黑;清除颜色时同步解绑。`view.rs` 的默认色都来自 `DefaultPack.tokens()`,所以 `Button` 的底色绑到 `Accent`、其上的白色标签经底色上下文绑到 `OnAccent`、`Input` 的文字绑到 `Text`、正文绑到 `Text`;自定义 `fill(...)` / `.color(...)` 的字面色因为不等于任何令牌色而不绑定,自定义底色上的墨色也不绑定。

### 2.5 `set_adaptive_env`:切环境即重解析(`crates/forma-ax/src/server.rs:1221`)

- 处理流程末尾增加一步:取 `resolution.material_tier`(完整阶梯)与 `next.dlp`(`dlp::pack(id)`,空串或未知 id 回落 `DefaultPack`),`resolve_tokens(pack, tier)` 后 `set_resolved_tokens`。
- 输出新增 `tokens` 对象:`{ "material_tier": "HighContrast", "surface_border_width": 2, "changed": true }`。`changed` = 注入前后的令牌集是否不同,让调用方知道这一帧的像素会不会变。
- **重解析是组合根的职责**:`FrameEngine::set_adaptive_environment` 本身不重解析令牌集(引擎不依赖 `forma-design`,ADR-005 的依赖收口不变)。壳层或测试直接调引擎 API 时,要自己按「档位 + 包」调用 `set_resolved_tokens`;本工具的处理流程是参考实现,对拍 M13 在两端显式调用。
- `changed` 的语义:注入前后令牌集不同即 `true`;此前没有令牌集时(首次注入)也算 `true`。
- 工具描述改写:去掉「不改变帧像素」的免责,改为如实声明三根轴的后果(`window_size` / `text_scale` 触发重排;`reduced_motion` 关闭过渡与惯性;`pointer` 决定热区下限;`contrast_mode` / `dlp` 重解析令牌与材质;`glass_opacity` 仍只入环境)。
- 审计读色(`crates/forma-ax/src/audit.rs:164`、`:322`、`server.rs:1524`)改读 `engine.node_color(node)`,保证绑定角色的节点在高对比下审计的是真实像素色。EI-04 改读 `engine.focus_ring_color_for(focus)` 与 `engine.focus_backdrop(focus)`,审计的是帧里实际画出的环色。
- 分级不变(ReversibleMutation):换令牌集可逆,不进 HITL。

### 2.6 仲裁落点

规范 §4.2 五级链里,本里程碑落地的是 P1 的轴 4(`contrast_mode` → 令牌集与材质档位)与 P4 的轴 3(`dlp` → 换包即换令牌集)。P1 的另外三根轴(减少动效、字号倍率)已在 AX-M17 落地;P2(命中热区)在审计侧落地。`glass_opacity` 属 P1 的透明度偏好,但它需要合成期的模糊/折射,平面色管线里没有对应输出,登记在 §5。

### 2.7 可逆性

切换前后各留一份环境;令牌集由 `(包, 档位)` 纯函数决定,切回原环境即得到原令牌集。字面色从未被改写,解绑角色即回到字面色。

## 3. 测试

| 层 | 测试 | 断言要点 |
| --- | --- | --- |
| 内核 | `color_role_index_roundtrips_through_resolved_tokens` | 10 个角色 `index()` 互不相同且在 `0..10`,`get(index 对应角色)` 取回构造时放入的颜色 |
| 内核 | `resolved_material_border_is_optional` | 默认无描边;带描边时颜色逐字节相等 |
| 内核 | `focus_ring_color_falls_back_until_contrast_passes` | 无背景或 `focus_ring` 已达标时保持 `focus_ring`;强调色背景上回退到 `on_accent`,其余候选按顺序;全不达标保持 `focus_ring` |
| 内核 | `contrast_ratio_matches_wcag_reference_pairs` | 黑白 21.0、同色 1.0、与参数顺序无关 |
| 内核 | `pow_2_4_matches_std_powf`(仅 std 线) | 牛顿平方根与 `pow_2_4` 对照 std 的 `sqrt` / `powf`,相对误差 ≤ 1e-5;这是 no_std 替身的回归锚点 |
| 设计层 | `tokens_to_resolved_carries_every_role` | 10 个角色逐字节等于 `Tokens.colors` 对应项 |
| 设计层 | `high_contrast_tier_yields_system_palette_for_every_pack` | 四个包在高对比档下得到同一份令牌集,且 `surface_border_width == 2` |
| 设计层 | `solid_tier_forces_opaque_surfaces` | 构造 alpha < 255 的表面色,`Solid` 档下三个表面角色 alpha 为 255 |
| 设计层 | `high_contrast_material_borders_elevated_and_transient_only` | `Elevated`/`Transient` 有白色描边,其余角色 `None`;非高对比档一律 `None` |
| 设计层 | `fill_role_binds_surfaces_and_fills_before_inks` | 底色:令牌色命中对应角色,纯白绑 `Surface`;`[1,2,3,255]` 不命中 |
| 设计层 | `ink_role_separates_on_accent_from_surface_white` | 同一个纯白:作强调底上的墨色绑 `OnAccent`;正文/次要文字各绑其角色 |
| 设计层 | `ink_role_is_not_inferred_without_a_known_fill` | 自定义底色上的墨色、底色未知或为表面时的纯白、`[1,2,3,255]` 均不命中 |
| 设计层 | `kernel_and_design_ladders_agree_on_the_contrast_axis` | 同一组对比度/透明度/节能/失焦输入下,内核环境阶梯与设计层裁决阶梯得到同一个 `MaterialTier` |
| 设计层 | `full_tier_keeps_each_pack_identity` | `Full` 档下 `resolve_tokens` 的结果等于各包自身令牌逐字节转换 |
| 设计层(改) | `material_degradation_walks_to_solid_then_high_contrast` | 高对比断言改为统一映射后的颜色 |
| 引擎 | `bound_role_follows_tokens_without_restyle` | 绑 `Text` + 字面红色;注入新令牌集后 `node_color` 等于新令牌的 Text |
| 引擎 | `literal_color_ignores_token_changes` | 未绑定的字面色在换令牌集后不变 |
| 引擎 | `unbinding_role_falls_back_to_literal` | 解绑后回到 `colors` 里的字面色 |
| 引擎 | `resolved_tokens_drive_ring_caret_and_selection` | 三色分别等于 `focus_ring` / `text` / accent 预乘 @120 |
| 引擎 | `high_contrast_tokens_draw_border_on_elevated_role` | 高对比令牌集下,绑 `Elevated` 的白底容器边缘像素为白色描边色、紧邻内侧为浮层底色 |
| 引擎 | `token_change_repaints_without_relayout` | 换令牌集后 `layout_passes == 0`、`scene_changed > 0` |
| 引擎 | `focus_ring_contrasts_with_accent_fill` | 绑 `Accent` 的聚焦节点环色等于 `on_accent` 令牌,与自身底色对比度 ≥ 3:1;无令牌集时保持默认环色 |
| TS 宿主 | `palette_colors_follow_resolved_tokens` | 建立时已注入基线令牌集且 `focus_ring_color` 等于 `focus_ring` 令牌;`background: 2` 绑 `Elevated`、`color: 6` 绑 `OnAccent`;换高对比令牌集后 `node_color` 跟随,`colors` 里的字面色不改写(选择控件的标记/标签绑定由对拍 M8–M12 的两端像素一致性覆盖) |
| DSL | `mount_injects_default_tokens_and_binds_button_palette` | `mount` 注入基线令牌集;`Button` 底色绑 `Accent`、标签绑 `OnAccent`;`fill([1,2,3,255])` 不绑定 |
| DSL | `token_change_recolors_dsl_button_without_restyle` | 换高对比令牌集后按钮底色变为新令牌色,字面色节点不变 |
| DSL | `update_rebinds_fill_between_token_and_custom` | 同一节点在令牌底色与自定义底色之间更新时,绑定随之建立与解除 |
| DSL | `same_white_binds_differently_by_parent_fill` | 同一个纯白:强调色容器下绑 `OnAccent`,普通容器下不绑定;中间隔一层透明行仍按最近的有底色祖先判定 |
| ax | `set_adaptive_env_contrast_re_resolves_tokens` | `contrast_mode: "high"` 后响应 `tokens.material_tier == "HighContrast"`、`changed == true`,绑 `Text` 的节点取到高对比文字色 |
| ax | `set_adaptive_env_unknown_dlp_falls_back_to_default_pack` | 未知 `dlp` 不报错,令牌集等于 `DefaultPack` 的解析结果 |
| ax | `ei04_passes_on_accent_button_under_default_tokens` | 注入默认令牌集后聚焦强调色按钮,`audit_ergonomics` 无 EI-04 违例 |
| 对拍 M13 | `environment_switch_recolors_both_frontends_identically` | 两端切高对比后缓冲区逐字节一致,且与切换前不同;根节点像素为高对比底色 |

## 4. 文档联动

- `PHASE-3-AX-M17-ADAPTIVE-ENV.md` §2.2、§2.3、§5:按 §1.3 作废对象一改写,指向本文。
- `PHASE-3-AX-M16-ADJUSTABLE-TYPES.md` §7 差距表:更新「令牌/材质重解析」行。
- `PHASE-2-DLP-M2-MULTI-PACK.md:18`:`material_color` 高对比规则处补作废留痕。
- `PHASE-3-PARITY-M5-FOCUS-RING-PIXELS.md:11` 与 `PHASE-7-SHELL-M7-NATIVE-WINDOW.md:68`:「`focus_ring_color` 默认 ink」的口径随 §2.3 改写——前端挂载后焦点环按 EI-04 取色(强调色按钮上为 `on_accent`)。`PHASE-2-FORM-M8-DETAILED-DESIGN.md:34` 写的「默认 accent」此前与实现不符,本轮起成立。
- 对拍 M5 的两张证据图(`crates/forma-parity/target/parity-m5/{rs,ts}.png`)随焦点环颜色重新生成,两端仍逐字节一致,一并入库。
- 工作日志、交接账本、白板两卡。

## 5. 登记差距(本里程碑不做)

| 差距 | 原因 | 归属待定 |
| --- | --- | --- |
| `glass_opacity` 的像素后果 | 需要合成期的模糊/折射,平面色管线没有对应输出 | GPU/合成后端里程碑 |
| `Balanced` / `Solid` 档位的完整输入轴 | 内核 `AdaptiveEnvironment` 没有 `reduced_transparency` / `power_saver` / `gpu_tier` | 是否扩内核环境字段(需先改规范) |
| Chrome 的高对比分割线 | 需要分隔件语义,当前容器没有对应角色 | 轴 3 仲裁 P1 |
| 选择控件未选中标记的高对比描边 | 标记绑 `Surface`,高对比下是黑底容器里的白块,没有描边语义 | 表单控件高对比专项 |
| 壳层环境 API | 壳层目前不接触令牌 | 原生/Web 壳层接环境信号时一并做 |
| 按节点的 DLP 令牌透出 | 规范允许节点级 DLP 覆盖,当前只有全局一份令牌集 | 令牌级联 |

## 6. 门禁

同 [提交门禁流程](../../.dsh-memory/handoff/PLAN.md):`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace`、`cargo build -p forma-kernel --no-default-features`、内核 LOC 预算、podman Linux 交叉验证。
