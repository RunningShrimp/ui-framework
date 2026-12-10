# AX-M17 · `set_adaptive_env` 运行时环境切换 · 详细设计

状态:已实现(提交见工作日志)
规范锚点:`docs/architecture/ai-native-harness-and-governance.md` §2.3(`forma/set_adaptive_env`,ReversibleMutation,≤ 600 tok);`docs/architecture/platform-design-languages-and-adaptive-architecture.md` §4.1(四轴信号)、§4.2(仲裁链)、§5.1(EI-01/EI-03/EI-05)、§6.1(`AdaptiveEnvironment` 契约示例);`docs/architecture/core-engine-and-ergonomic-api.md` §4.1 P0(同一帧内环境快照冻结)。

## 1. 背景与缺口

AX-M16 逐工具核对时登记:`set_adaptive_env` 在 `crates/` 下没有任何实现。内核的 `AdaptiveEnvironment` 是 M1 占位(只有 `platform`),设计层有完整的 `EnvironmentInput → resolve → AdaptiveResolution` 模型但无人调用,`FrameEngine` 不持有环境。

本里程碑让该工具真实可用:**参数一经接受,至少有一处可观测的帧级或审计级后果**;做不到的轴在工具描述里写明,不留给调用方猜。

## 2. 方案

### 2.1 内核:占位升级为四轴子集(`crates/forma-kernel/src/extension.rs`)

规范 §6.1 的字段集里,本里程碑取「工具面能切、引擎或审计能消费」的七项:

```rust
pub enum PointerPrecision { Fine, Coarse, None }          // 轴 2,默认 Fine
pub enum ContrastMode { Standard, High, ForcedColors }     // 轴 4,默认 Standard

#[derive(Clone, Debug, PartialEq)]
pub struct AdaptiveEnvironment {
    pub platform: String,               // 轴 3
    pub dlp: String,                    // 轴 3;空串 = 由平台自动选择
    pub primary_pointer: PointerPrecision,
    pub text_scale: f32,                // 0.8 ..= 3.0,默认 1.0
    pub contrast_mode: ContrastMode,
    pub reduced_motion: bool,           // 默认 false
    pub glass_opacity: f32,             // 0.0 ..= 1.0,默认 0.6(设计层既有默认)
}

impl AdaptiveEnvironment {
    pub fn validate(&self) -> Result<(), FormaError>;   // 有限性 + 区间
}
```

- 枚举定义在内核(单一真源);设计层 `environment.rs` 的 `PointerKind` / `ContrastMode` 改为内核类型的再导出(`ContrastMode::Forced` 更名 `ForcedColors`,与规范 §6.1 一致)。
- `Default` 手写:倍率 1.0、玻璃透明度 0.6,不能靠派生得到 0.0。
- `validate`:倍率有限且在 0.8..=3.0,玻璃透明度有限且在 0..=1。越界**拒绝**而不是夹取——夹取是给宿主上报的 OS 原始值用的(设计层 `resolve`),Agent 入参按「错误即 Prompt」回报合法区间。
- 内核零依赖不变,不引入布局知识。

### 2.2 引擎:持有环境并消费三根轴(`crates/forma-engine/src/engine.rs`)

- 私有字段 `adaptive_env: AdaptiveEnvironment`;`set_adaptive_environment(env)` 先 `validate` 再写入;`adaptive_environment()` 返回 owned 副本(红线 4:公共 API 不返回借用)。
- `set_viewport(viewport)`:有限且 > 0 才接受;视口本来就在布局指纹里,写入即触发 P3 重排。
- **轴 4 `text_scale`**:字号、行高、span 字号同比缩放,且只经 E-M7 的唯一出口——出口改名为 `text_style_at_scale(leaf, text_scale)` / `text_spans_at_scale(leaf, text_scale)`(无倍率的 `text_style` / `text_spans` 包装随之删除,调用点一律显式传倍率);`TextBridgeAdapter` 增 `with_text_scale`。`LayoutInputs` 指纹加入倍率位模式,只改倍率也会重排。字形、选区、光标走同一出口,行距必然一致。
- **轴 4 `reduced_motion`**:`begin_enter_transition` 与 `begin_scroll_fling` 在减少动效时不登记任何动效(EI-05「Reduced Motion 下空间位移归零」);`begin_scroll_fling` 此时的调用一律视为取消(移除该节点已有的惯性)。`set_adaptive_environment` 切到减少动效时,**在途**的入场过渡与滚动惯性立即清空——否则切换前登记的动效会在新环境下继续位移。此前 M4 详设把这条降级约定在宿主侧(宿主读环境后不调);现在引擎侧强制,宿主约定保留但不再是唯一防线。
- 指纹只收倍率:指针、对比度、减少动效、平台与语言包不影响排版,写入环境不触发重排(实现过程中曾把这几轴也打进指纹,导致「只切减少动效也重排」,被用例 `environment_without_text_scale_change_keeps_layout_fingerprint` 拦下后改回)。
- 轴 2 `pointer` 由审计消费(热区下限);轴 4 `contrast_mode` 与轴 3 `dlp` 自 E-M8 起重解析令牌集(`PHASE-2-ENGINE-M8-ENV-TOKEN-RESOLUTION.md`);`glass_opacity` 引擎**只持有不消费**(平面色管线没有对应输出)。工具如实回报,见 §3。
  更正留痕(2026-12-10,E-M8):原文「轴 2 / 轴 3 / 轴 4 引擎只持有不消费——令牌与材质解析在前端/DLP 层,引擎的样式是明值」已作废,原因见 E-M8 §1.3。

### 2.3 工具面(`crates/forma-ax/src/server.rs`)

| 项 | 约定 |
| --- | --- |
| 名称 / 分级 | `forma/set_adaptive_env`;`ReversibleMutation`(规范 §2.3),治理门自动开具事务检查点 |
| 入参 | 偏更新,至少一项:`window_size{width,height}`、`pointer`(`fine|coarse|none`)、`text_scale`、`contrast_mode`(`standard|high|forced_colors`)、`glass_opacity`、`reduced_motion`、`dlp`(非空) |
| 校验 | 逐字段校验,**任一非法整条拒绝且环境不变**;未知字段名拒绝(防静默空操作);空对象拒绝 |
| 应用 | 校验全过 → `set_viewport` → `set_adaptive_environment` → `tick` 发布一帧 |
| 返回 | `untrusted_text` 摘要 + `environment`(生效值)+ `previous`(调用前环境,供调用方还原)+ `resolution`(设计层 `resolve` 的裁决)+ `relayout`(本帧是否重排) |

`resolution` 由 `forma_design::environment::resolve` 计算:窗口宽度类、命中热区下限、动效时长、材质档位、导航形态、建议皮肤。这五项裁决此前没有任何调用方,现在成为工具的回报面。

**工具描述如实声明后果范围**:`window_size` / `text_scale` 触发重排,`reduced_motion` 关闭入场过渡与滚动惯性,`pointer` 决定审计的热区下限;`contrast_mode` / `dlp` 自 E-M8 起重解析令牌与材质并改变帧像素;`glass_opacity` 只入环境与裁决。更正留痕:原文「三者只入环境与裁决,本里程碑不改变帧像素」已作废,见 E-M8 §1.3。

### 2.4 审计跟随指针(`audit_ergonomics`)

未传 `min_target_px` 时,下限取环境指针:`Coarse` → 48dp(EI-01 触控下限),否则 24px。传了则以传参为准。设计层常量 `COARSE_MIN_HIT_DP` / `FINE_MIN_HIT_DP` 为唯一来源。

### 2.5 可逆性

工具输出 `previous`,调用方可按原值再调一次还原;治理通道另有事务检查点。环境写入发生在两帧之间(P0 快照冻结的不变量不受影响)。

## 3. 测试

| 层 | 用例 | 验证 |
| --- | --- | --- |
| 内核 | `adaptive_environment_defaults_match_spec_matrix` | 默认值:倍率 1.0、透明度 0.6、Fine、Standard |
| 内核 | `adaptive_environment_rejects_out_of_range_axes` | 倍率 0.5 / 3.5 / NaN、透明度 −0.1 / 1.1 / inf 被拒 |
| 引擎 | `text_scale_relayouts_wrapped_text` | 同一叶子 2.0 倍率下高度与行数增加 |
| 引擎 | `text_scale_scales_caret_line_step` | 光标跨行步进随倍率放大 |
| 引擎 | `reduced_motion_skips_enter_and_fling` | 减少动效时两个动效入口都不登记 |
| 引擎 | `set_viewport_rejects_non_positive` | 0 / 负 / NaN / inf 被拒且视口不变 |
| 引擎 | `set_adaptive_environment_rejects_invalid_values` | 非法环境被拒且环境不变 |
| 引擎 | `environment_without_text_scale_change_keeps_layout_fingerprint` | 只改指针/对比度/减少动效时布局指纹不变(不重排) |
| 引擎桥 | `text_scale_scales_font_line_height_and_spans_together` | 字号、行高、span 字号同比缩放 |
| 引擎桥 | `invalid_text_scale_falls_back_to_one` | 非有限倍率回落 1.0 |
| 引擎桥 | `adapter_measure_follows_text_scale` | `with_text_scale` 后测量结果随倍率变化 |
| ax | `set_adaptive_env_resizes_window_and_relayouts` | 视口改变、`relayout` 为真 |
| ax | `set_adaptive_env_text_scale_relayouts_text` | 文本叶子高度变化 |
| ax | `set_adaptive_env_reduced_motion_retires_transitions` | 开启时清空在途动效,之后两个动效入口都不登记 |
| ax | `set_adaptive_env_pointer_sets_audit_hit_target_floor` | coarse 下 30px 按钮违例;显式 `min_target_px` 优先于环境 |
| ax | `set_adaptive_env_rejects_bad_request_without_applying` | 未知字段 / 越界 / 空对象:整条拒绝、环境不变 |
| ax | `set_adaptive_env_reports_previous_and_resolution` | `previous` 为调用前值,`resolution` 随宽度与指针变化 |
| ax | `set_adaptive_env_is_reversible_mutation_per_spec` | 目录分级 ReversibleMutation,治理调用带检查点 |
| ax | 目录与传输 | 目录十一项;`transport` 两处 `tools/list` 数量断言同步为 11;`tools_list_returns_nine_static_specs` 更名为 `tools_list_returns_every_catalog_spec`(原名在十项时就已失真) |
| 对拍 | `text_scale_reflows_both_frontends_identically` | 两侧 1.5 倍率后矩形逐项相等 |

## 4. 文档联动

- `PHASE-3-AX-M16-ADVANCE-CLOCK-SETTLE.md` §7:`set_adaptive_env` 行改为已落地。
- `PHASE-2-ENGINE-M7-DECLARED-LINE-HEIGHT.md` §6:倍率缩放已在本出口落地。
- `PHASE-2-MOTION-M4-RUNTIME.md` 范围外一条:减少动效降级由「宿主侧约定」改为「引擎侧强制」,留作废说明。
- `PHASE-3-AX-M5-ERGONOMICS-AUDIT.md` EI-01 行与签名注释:默认下限改为跟随环境主指针,Coarse 取 48dp;留作废说明。
- `AGENTS.md`:无新外部依赖,不改。

## 5. 登记差距(本里程碑不做)

| 项 | 现状 | 需要先定的事 |
| --- | --- | --- |
| `glass_opacity` 的像素后果 | 平面色管线没有模糊/折射输出 | GPU/合成后端里程碑(E-M8 §5) |
| ~~`contrast_mode` / `dlp` 的像素后果~~ | 已落地(E-M8,`PHASE-2-ENGINE-M8-ENV-TOKEN-RESOLUTION.md`):节点绑语义角色,引擎持有一份解析后的令牌集,换环境只换这一份,不重挂载、不重排。更正留痕:原行「换环境后已挂载的树没有重解析路径」已作废 | — |
| 其余四轴字段(`safe_insets`、`fold_hinge`、`screen_reader_active`、`gpu_tier` 等) | 规范 §6.1 有定义,无消费者 | 逐轴等消费者出现再入内核,不预先占位 |
| EI-01 HitSlop | 仍只有审计,没有命中期热区扩展 | 与命中测试的 Voronoi 归属一起设计 |

## 6. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace --no-fail-fast`、`cargo build -p forma-kernel --no-default-features`、内核 LOC ≤ 15000、podman Linux(`rust:1.99-trixie`,命名卷 `forma-cargo-target`)交叉验证。
