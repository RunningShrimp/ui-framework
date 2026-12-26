# 设计层 M2 · 多皮肤包与材质降级(实现级设计)

> 输入:`docs/architecture/platform-design-languages-and-adaptive-architecture.md` §3.3(五维契约)、§4.2(仲裁 P4=轴 3 DLP)。
> 宿主:`crates/forma-design`(零外部依赖,仅 kernel)。

## 1. 目标

把 DLP 从「两套演示皮肤」推进到可插拔契约:`FocusStyle` / `Anatomy` / 材质四级降级,
新增 **M3 Expressive** 与 **高对比** 两个官方风格包,并提供按 id 查表与 WCAG 对比度校验。

## 2. 契约扩展(§3.3 第 4/5 维)

| 项 | 语义 |
| --- | --- |
| `FocusKind` | `Ring` / `DoubleRing` / `Glow` / `Dashed` 四种焦点指示器 |
| `FocusStyle` | kind + width + offset + color,由平台适配器绘制 |
| `Anatomy` | `button_order`(主行动首/尾)、`primary_modifier`(Cmd/Ctrl)、`scroll_physics`(RubberBand/EdgeGlow/Clamp) |
| `DesignLanguagePack::material_color(role, tier)` | 材质四级降级:`Full/Balanced` 用材质色,`Solid` 退纯色,`HighContrast` 黑底/白面实色。更正留痕(2026-12-10,E-M8):`HighContrast` 分支原为「Elevated 白、其余黑」的二值规则,已改为统一映射到 `HighContrastPack` 令牌(Canvas → 背景,Elevated → 浮层,其余 → 表面),浮层层级改由 2px 描边表达,见 `PHASE-2-ENGINE-M8-ENV-TOKEN-RESOLUTION.md` §1.3 |
| `pack(id)` | 内置包查表(`dlp-default`/`dlp-cjk`/`dlp-android-m3e`/`dlp-high-contrast`),未知返回 `None` |
| `contrast_ratio(a,b)` | WCAG 2.x 相对亮度对比度(1..=21),供高对比与 CI 审计复用 |

## 3. 新皮肤包

- **`M3ExpressivePack`**:紫调主色 `#6750A4`、20dp 胶囊圆角、16dp 内距、双描边焦点、EdgeGlow 滚动。
- **`HighContrastPack`**:黑底白字、黄强调、4dp 实线焦点、零动效、2dp 描边、主行动在首侧。

## 4. 不变量

- 皮肤仅输出值(颜色/圆角/焦点参数),不接触布局与渲染;业务代码不出现硬编码色。
- 降级阶梯单向:`Full → Balanced → Solid → HighContrast`,高对比为终点。
- 高对比包正文对比度 ≥ 7:1、强调色上文字 ≥ 4.5:1(WCAG AA/AAA 边)。

## 5. 测试与演示

- `pack_lookup_resolves_builtin_ids`、`m3_pack_uses_capsule_radius_and_expressive_accent`、
  `material_degradation_walks_to_solid_then_high_contrast`、`high_contrast_pack_meets_wcag_aa_for_text`、
  `focus_styles_differ_between_packs`、`anatomy_declares_platform_idioms`(design 41 测试)。
- 演示:`crates/forma-rust-dsl/examples/dlp_gallery.rs` → `target/dlp-demo/{dlp-id}.png` 四套皮肤同树对比。

## 6. 门禁

`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`,
podman Linux 交叉(`rust:1.99-trixie`)、no_std、wasm32。
