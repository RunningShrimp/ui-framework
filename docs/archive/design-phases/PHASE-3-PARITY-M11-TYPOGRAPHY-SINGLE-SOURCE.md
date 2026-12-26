# 对拍 M11 详设:双前端排版单一真源

状态:已实现(提交见工作日志)
范围:`crates/forma-design/src/typography.rs`(新增出口)、`crates/forma-ax/src/typography.rs`、`crates/forma-runtime-ts/src/bridge.rs`、`crates/forma-rust-dsl/src/{lib,view,mount}.rs`、`crates/forma-parity/tests/{parity,parity_m4_text}.rs`。
前置:[platform-dlp §3.3](../architecture/platform-design-languages.md) 排版令牌;[E-M7](PHASE-2-ENGINE-M7-DECLARED-LINE-HEIGHT.md) 让声明行高真正生效。

## 1. 背景与缺口

E-M7 之前,两端声明的行高都被引擎丢弃,一律落到字体度量默认值,所以排版差异被完全掩盖。行高贯通后,`cargo test --workspace` 立刻暴露两条对拍失败:

| 失败测试 | 现象 |
| --- | --- |
| `overflow_shrinks_identically_on_both_frontends` | 同一棵树收缩后,「删除」按钮高 TS 19 / Rust 20 |
| `text_editing_state_matches_on_both_frontends` | 光标纵向差 1.8px,超过既有的 1px 容差 |

两条失败各有根因,不是同一件事:

| 失败测试 | 根因 | 归属 |
| --- | --- | --- |
| 收缩用例 | 排版常量有两份(下节),最小内容高不同 | §2.1–§2.2 |
| 光标用例 | 控件容器的交叉轴对齐不同源,值文本在 Rust 侧被拉伸 | §2.4 |

排版常量有两份:

- Forma-TS 宿主取 DLP 令牌:`TypeScale{body:14, title:20, caption:12, line_height_pct:140}`,正文行高 `14 × 140% = 19.6`。
- Forma-Rust DSL 的 `TextKind::style()` 手写第二张表:`Title 20/600/28`、`Body 14/400/20`、`Caption 12/400/18`。该枚举的文档注释写明「M1 固化档;M2 接 DLP `TypeScale`」,这一步一直没有做。

TS 桥里控件内联标签另有一处硬编码 `14.0 / 400 / Some(20.0)`,同样绕过了令牌。

### 作废留痕

**作废对象**:`crates/forma-parity/tests/parity.rs` 文件头「差异只在两端排版常量(TS 走 `Tokens.type_scale` 的 140% 行高,Rust DSL 走 `TextKind::style()` 的整数行高),因此像素对拍限定在矩形与 Title 文本」这句口径,以及 `TextKind` 各变体注释里的「20px / 600 / 行高 28」等固定数值。

**作废原因**:本里程碑之后两端都从同一份 DLP 排版令牌取字号、字重、行高,「两端排版常量不同」这个前提不再成立;像素对拍的范围是否可以放宽,另行验证后登记,本里程碑不直接改对拍范围。

**作废对象(二,§2.5)**:`crates/forma-runtime-ts/src/bridge.rs` 表单分支注释与[对拍 M8](PHASE-3-PARITY-M8-FRONTEND-ALIGNMENT.md)所称「与 Forma-Rust DSL 的 Input/Checkbox/Radio 展开结构保持一致」,以及 DSL 里复选/单选禁用标签色 `[150, 150, 150, 255]` 这一无令牌出处的字面量。

**作废原因(二)**:对选择控件该说法不成立——DSL 在标签前放 16×16 视觉标记,TS 宿主只建了一个文本子节点,标签横向位置相差 24px(标记 16 + 间距 8);此前对拍只比过选择控件的无障碍树条目,没比过几何与像素。禁用标签色改为取 `text_muted` 令牌,是因为两侧必须同源且样式只应取自令牌。

## 2. 方案

### 2.1 设计层唯一出口

`forma-design`(只依赖内核,红线 2 不受影响)新增:

```rust
pub const fn role_weight(role: TextRole) -> u16;                       // Title 600,其余 400
pub fn text_metrics(scale: TypeScale, role: TextRole) -> (f32, u16, f32); // (字号, 字重, 行高)
```

`text_metrics` 是「语义角色 → 排版三元组」的唯一算法定义;行高 = `字号 × line_height_pct / 100`,不做整数取整(令牌给的是百分比,取整会丢精度)。

### 2.2 四个消费点收敛

| 消费点 | 原状 | 改为 |
| --- | --- | --- |
| `forma-ax::typography::text_style` | 本地常量 `TITLE_WEIGHT` | `text_metrics` |
| Forma-TS `set_text` / `createNode` 文本节点 | 本地 `match role` 算字重 | `text_metrics` |
| Forma-TS 控件内联标签 | 硬编码 `14.0 / 400 / 20.0` | `text_metrics(.., TextRole::Body)` |
| Forma-Rust `TextKind::style()` | 手写第二张表 | `text_metrics(DefaultPack.tokens().type_scale, self.role())` |

`TextKind` 保留(它是 DSL 的公开类型),新增 `role()` 映射到 `TextRole`;`style()` 从 `const fn` 变为普通函数(读令牌不是常量求值)。

### 2.3 字号倍率的位置

系统字号倍率(AX-M17)今后作用在 `text_metrics` 的结果上,四个消费点自动跟随,不需要再各自接线。

### 2.4 控件内标签对齐同源

排版同源之后,光标用例仍然差 1.8px:TS 侧值文本叶子矩形 `(8, 6, 18, 20)`,Rust 侧 `(8, 8, 18, 16)`。差别不在文本,在容器——

| 控件 | Forma-TS 桥(`bridge.rs`) | Forma-Rust DSL(改前) |
| --- | --- | --- |
| `button` | 交叉轴居中 + 主轴居中 | 无对齐能力(交叉轴拉伸、主轴起点) |
| `input` / `checkbox` / `radio` | 交叉轴居中 | 无对齐能力 |

DSL 的 `Element` 没有对齐字段,输入框的值文本被拉伸填满 32 高的内腔,叶子高变成 16 而不是行高 20,光标随之下移。

方案:给 `Element` 增加两个构建器字段,并把四个控件的展开结果对齐到 TS 桥:

```rust
pub enum Align { #[default] Stretch, Start, Center, End }      // align_items
pub enum Justify { #[default] Start, Center, End }             // justify_content
```

| 控件 | `align` | `justify` |
| --- | --- | --- |
| `Button` | `Center` | `Center` |
| `Input` / `Checkbox` / `Radio` | `Center` | `Start`(默认) |
| 普通容器 | `Stretch`(默认) | `Start`(默认) |

挂载时 `element_style` 把 `Stretch` / `Start` 写成 `None`(即布局默认值),其余映射到对应的 `AlignItems` / `JustifyContent`;两个枚举从 crate 根导出。

### 2.5 选择控件展开同源

本节为事后补记:缺口在交付自查补「表单控件面像素对拍」时由红测试暴露(首差异在第二行左侧标记位置),修复先于本节落笔。

- 设计层新增唯一规则(`crates/forma-design/src/state.rs`):`SELECTION_MARKER_PX = 16.0`、`selection_marker_rgba(tokens, checked, disabled)`(禁用最优先 → 已选取 `accent` → 否则 `surface`;禁用色 `[200, 200, 200, 255]` 为固定值,令牌表里没有对应的弱化色)、`selection_label_rgba(tokens, disabled)`(禁用取 `text_muted`,否则取 `text`)。
- Forma-TS 宿主:`checkbox` / `radio` 在标签文本之前插入一个 16×16 匿名标记节点(不注册语义,不进紧凑快照);标签按同一规则取色。
- Forma-Rust DSL:`Checkbox` / `Radio` 的标记尺寸、标记色、标签色全部改为调用上述规则,删除两份字面量实现。

## 3. 测试

| 测试 | 验证的行为 |
| --- | --- |
| `forma-design` `text_metrics_follows_type_scale` | 三元组的字号与行高与 `TypeScale` 一致,标题字重 600、其余 400 |
| `forma-design` `text_metrics_changes_with_scale` | 换一份字号表,三元组随之变化(证明没有写死) |
| `forma-rust-dsl` `text_kinds_carry_distinct_type_scale` | 三档的字号/字重/行高等于 DLP 令牌折算值 |
| `forma-rust-dsl` `mount_text_writes_leaf_payload` | 挂载后的叶子行高 = 说明档令牌折算值 |
| `forma-rust-dsl` `controls_center_their_label_like_forma_ts` | 四个控件展开后的 `align` / `justify` 与 TS 桥一致 |
| `forma-rust-dsl` `plain_containers_default_to_stretch_and_start` | 普通容器默认拉伸 + 起点,构建器可改写 |
| `forma-rust-dsl` `mounted_controls_carry_alignment_into_layout_styles` | 挂载后输入框 `align_items = Center`,按钮另带 `justify_content = Center` |
| 对拍 `overflow_shrinks_identically_on_both_frontends` | 收缩后两侧按钮矩形逐值相等;期望改为 `[10,10,100,20]` 与 `[10,38,100,19]`(行高 19.6,取整所致) |
| 对拍 `text_editing_state_matches_on_both_frontends` | 光标四个分量逐亚像素一致;原先的 1px 纵向容差收紧为 0.01 |
| `forma-design` `selection_marker_prefers_disabled_then_checked` | 标记取色:禁用优先于已选;未选取表面色;标签禁用取次要文字色 |
| `forma-rust-dsl` `selection_markers_follow_the_design_rule` | 复选/单选首子项是 16×16 标记,三种状态取色等于设计层规则 |
| `forma-rust-dsl` `selection_label_uses_design_rule` | 标签色等于设计层规则(禁用为 `text_muted`) |
| `forma-runtime-ts` `selection_controls_carry_a_marker_before_the_label` | TS 复选/单选 = 标记 + 标签两个子节点;标记尺寸 16、取色同规则、不进语义树 |
| 对拍 `form_controls_pixels_match_byte_for_byte` | 输入框 + 复选(未选/已选)+ 禁用单选整面逐字节相等;两侧另断言已选标记的强调色像素确有绘制(排除空比较) |
| 对拍 `labeled_buttons_pixels_match_byte_for_byte` | 带内联标签的按钮面逐字节相等:TS 侧 `button` 以 `background:5` 声明强调色底、标签 `color:6`,Rust 侧用 `Button` 快捷件;两侧另断言强调色底与反色标签像素确有绘制(排除空比较) |

## 4. 边界与登记

- 默认 DLP 的正文行高是 19.6px,不是整数。字形基线落在小数像素上,光栅化结果由两端、两平台共同承担,对拍与跨平台门禁会兜住不一致;是否把行高取整到整像素属于排版规范决定,本里程碑不自行发明规则。
- **作废留痕**:「光标纵向 1px 既有差异属已知布局差异、暂不处理」的口径——见 [对拍 M4 §4](PHASE-3-PARITY-M4-TEXT-EDITING.md) 与 `parity_m4_text.rs` 的原注释——自本里程碑起作废。作废原因:那 1px 不是行盒差异,而是 Forma-Rust `Input` 容器缺交叉轴居中对齐(§2.4);对齐同源后两侧值文本矩形相同,断言已收紧为逐亚像素一致。
- **像素对拍范围已放宽(原「是否可放宽:未验证,登记为后续项」的口径作废)**:排版与对齐同源后,带内联标签的按钮面参与逐字节比较并通过。此前像素对拍只覆盖定宽色块与单行标题;相等的前提是外层容器的 `padding` / `gap` 与按钮尺寸两侧同构,且 TS 侧以 `background` / `color` 显式声明外观(TS 的 `button` 默认无底色,`Button` 快捷件默认强调色底 + 反色标签)。

- **像素对拍范围再放宽(表单控件面)**:输入框、复选、单选参与逐字节比较并通过(§2.5)。相等的前提仍是两侧容器尺寸、`padding` / `gap` 同构;复选/单选的默认外观(16×16 标记 + 间距 8 + 行高 24)由 DSL 快捷件定义,TS 宿主按同一规则展开。

## 5. 门禁

同 [E-M7 §5](PHASE-2-ENGINE-M7-DECLARED-LINE-HEIGHT.md)。本里程碑不改内核,内核 LOC 不变。
