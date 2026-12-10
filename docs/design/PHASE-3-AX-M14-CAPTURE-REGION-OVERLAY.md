# PHASE-3 · AX-M14 · `capture_frame` 局部裁剪与诊断叠加(`region` / `overlay`)

状态:已实现(提交见工作日志;§3.7 的像素采样为同里程碑的补充提交)。前序:AX-M11(hit_rect 投影)、AX-M13(`root` 下钻)。

## 1. 契约(规范依据,不改规范)

| 规范锚点 | 原文要点 | 本里程碑的落点 |
| --- | --- | --- |
| `docs/architecture/ai-native-harness-and-governance.md:218` | `forma/capture_frame`:裁剪 PNG + 摘要 `≤ 400` tok;支持 `region="@e6"` 局部裁剪与 `overlay="hit_rects\|apca"` 诊断叠加 | 两个参数落地;摘要字段带条数上限 |
| `docs/architecture/ai-native-harness-and-governance.md:587` | `visual_diff.png`:以违例节点为中心的局部裁剪标注图(叠加红色 HitRect / APCA 数值热区) | `hit_rects` 叠加画红色 1px 描边;`apca` 叠加画状态色描边 + Lc 数值标签 |
| `docs/architecture/ai-native-harness-and-governance.md:573` | EI-02:按 WCAG 2.2 与 APCA Lc 双算法校验(正文 `≥ 4.5:1 & Lc ≥ 75`,大字 `≥ 3:1 & Lc ≥ 60`) | `audit_ergonomics` 的 EI-02 补上 APCA 判定;`inspect_node` 输出对比度 |
| `docs/architecture/ai-native-harness-and-governance.md:217` | `inspect_node`:布局矩形、HitSlop、解析后 DLP Token、焦点与 APCA 对比度 | 本轮只补 APCA 对比度;HitSlop 与 DLP Token 见 §6 |
| `docs/architecture/ai-native-harness-and-governance.md:658` | 升级简报样例:「`@e6` 警告标签 APCA 实测 `Lc 63`(红线 `≥ 75`)」 | 同一套阈值函数:`audit_ergonomics`、`inspect_node`、`capture_frame` 三处判定一致 |

## 2. 问题

1. `capture_frame` 自 AX-M6B 起只出整帧,`payload` 整个被丢弃;4K 全屏图进多模态模型浪费 Token(规范 L587 的原话)。
2. 工具 schema 里的 `format` 参数从未被读取,传 `webp` 也静默返回 PNG。
3. EI-02 只算了 WCAG 比值,规范要求的双算法里 APCA Lc 一直缺位;`inspect_node` 也没有任何对比度输出。
4. 三处(审计、单节点查询、截图)若各写一套阈值,就会出现「图上画绿勾、审计报违例」的自相矛盾。

## 3. 决策

### 3.1 参数

```json
{ "region": "@e6", "overlay": "hit_rects,apca", "format": "png" }
```

- `region`(可选字符串):必须是当帧紧凑快照里已发布的 `@eN`,与 `inspect_node` / `dispatch_input` 走同一个 `node_for_eid`(AX-M11:同源,保证同一个 `@eN` 处处指向同一节点)。
- `overlay`(可选字符串):逗号分隔,取值只能是 `hit_rects`、`apca`;空串等价于不传;重复项去重。未知取值报错,不静默忽略——静默忽略会让 Agent 以为叠加层画上了。
- `format`(可选字符串):只接受 `png`。其他取值报错(理由同上)。

### 3.2 裁剪规则

1. 取 `engine.hit_rect(node)` 得整数矩形(与紧凑快照里的 `hit_rect` 同源)。
2. 四周各扩 `CAPTURE_REGION_PADDING_PX = 8`(与 EI-01 的最小间距 8dp 同量级,保证描边与标签不被裁掉)。
3. 与视口求交。交集为空(节点滚出视口,或尚无布局矩形)返回 `CapabilityDenied`,不回退成整帧——回退会让 Agent 误以为拿到的是局部图。
4. 用 `RenderBackend::readback_rgba(Some(rect))` 回读,后端自己负责夹取到像素图范围。

不传 `region` 时保持整帧,行为与此前逐字节一致(既有测试 `capture_frame_emits_png_image_base64` 不改断言)。

### 3.3 叠加层:画在回读后的像素缓冲上

叠加是工具面的诊断标注,不是 UI 内容,所以不进场景帧(`RecordedSceneFrame`),也不参与脏矩形与黄金图对比;它只改 `capture_frame` 这一次回读出来的 `PixelBuffer` 副本。实现是纯函数式的像素写入(描边、填充、3×5 像素数字),零外部依赖,输出确定性字节。

- `hit_rects`:当帧快照里每个交互角色锚点(`role.is_interactive()`)、矩形与裁剪区相交的,画 1px 红色描边(规范 L587「红色 HitRect」)。
- `apca`:裁剪区内每个可算对比度的文本叶子(`leaf_texts` 有内容、节点有文字色,且能按 §3.7 取到背景色),按 §3.4 算 Lc,画 1px 状态色描边,并在矩形左上角内侧画 Lc 整数值标签(黑字白底,越界按缓冲区裁剪)。

状态色是工具面自定,规范只规定了 HitRect 用红色。`apca` 用品红 / 橙 / 绿三档,避免与 `hit_rects` 的红色混淆:两个叠加层同时请求时,红色只表示命中盒。

| 档位 | 条件 | 颜色 |
| --- | --- | --- |
| 失败 | Lc 低于该文本的下限 | `[255, 0, 255]` 品红 |
| 仅大字达标 | `60 ≤ Lc < 75` | `[255, 165, 0]` 橙 |
| 达标 | Lc ≥ 下限 | `[0, 150, 0]` 绿 |

标签只画数字与负号(浅色字深色底时 Lc 为负),不画文字:文字需要字体光栅,把文本引擎拉进诊断标注不值得。

### 3.4 APCA Lc 与阈值

- 算法取 APCA 0.0.98G-4g 的常量:通道指数 2.4 与系数 `0.2126729 / 0.7151522 / 0.0721750`;暗端软钳位阈值 0.022、指数 1.414;深色字浅色底 `Ybg^0.56 − Ytext^0.57`,偏移 0.027;浅色字深色底 `Ybg^0.65 − Ytext^0.62`,偏移 0.026;缩放 1.14。校验值:黑字白底 `Lc 106`,白字黑底 `Lc −108`。
- `apca_lc(text, bg) -> f32` 带符号:正值为深色字浅色底,负值相反,同色为 0。判定取绝对值。
- 阈值:`MIN_TEXT_APCA_LC = 75`、`MIN_LARGE_TEXT_APCA_LC = 60`,大字阈值沿用既有的 `LARGE_TEXT_PX = 24`。
- 文字色一律取节点自身的声明色(理由见 §6 第 1 条:细笔画抗锯齿后没有满覆盖像素)。
- 背景色分两处口径:`capture_frame` 的 `apca` 叠加按合成后的真实像素采样(§3.7);`inspect_node` 与 `audit_ergonomics` 不光栅化,取最近的带色祖先(声明色口径)。三处共用同一套算法与阈值,只有底色来源不同——截图回答「用户实际看到的」,单节点查询与审计回答「按声明该是什么」。
- 单一出口 `audit::text_contrast_against(engine, node, background) -> Option<TextContrast>`:同时给 WCAG 比值与 APCA Lc、两个下限、是否通过;`text_contrast(engine, node)` 是它以最近带色祖先为底色的便捷形式。三个工具都经由它。

`audit_ergonomics` 的 EI-02 判定改为「WCAG 比值或 APCA Lc 任一不达标即违例」,一个节点仍只报一条,消息同时给出两个实测值与两个下限。这会让一部分此前「WCAG 达标但 Lc 不足」的中灰文本新报出违例,属于向规范对齐,不是回归。

### 3.5 摘要(除 `data` 外合计不超过 400 tok)

| 字段 | 何时出现 | 内容 |
| --- | --- | --- |
| `type` / `mimeType` / `data` / `width` / `height` | 恒有 | 与此前一致 |
| `region` | 传了 `region` | 回显 `@eN` |
| `overlay` | 传了 `overlay` | 去重后的叠加层名 |
| `hit_rects` | 请求了 `hit_rects` | 画出的命中盒个数 |
| `apca` | 请求了 `apca` | JSON 字符串数组,每项 `{"anchor","text","lc","min","pass"}` |
| `apca_truncated` | 文本叶子超过上限 | 被省略的条数 |

- `apca` 每条:`anchor` 是该叶子最近的已发布锚点 `@eN`(没有则 `null`);`text` 是叶子文本的前 12 个字符;`lc` 取一位小数。失败项排前,组内按节点序。
- 条数上限 `CAPTURE_SUMMARY_MAX_ITEMS = 8`:每条含截断到 12 字符的文本,约 30–40 tok,8 条加其余字段不超过 400 tok。
- 用 JSON 字符串而不是嵌套数组,与 `audit_ergonomics` 的 `violations` 同构,宿主侧解析路径不变。

文本叶子本身不是锚点(规范 §7.3 只发布交互与语义锚点),所以 `anchor` 指向它最近的已发布祖先。要改这类叶子的颜色,按 AX-M12 的口径走前端数据更新。

### 3.6 错误映射

全部经既有 `denied()` 出 `CapabilityDenied { extension: "forma-ax", reason }`,消息即修复提示:

| 情形 | `reason` |
| --- | --- |
| `payload` 不是对象 | `payload must be an object` |
| `region` 不是字符串 | `` `region` must be "@eN" `` |
| `region` 不是 `@eN` 形式 | ``invalid `region` `x` (expected `@eN`)`` |
| `@eN` 不在当帧快照 | ``compact anchor `@eN` not found`` |
| 节点无布局矩形或已滚出视口 | `` `region` `@eN` is outside the viewport `` |
| `overlay` 不是字符串 | `` `overlay` must be a string `` |
| `overlay` 含未知取值 | ``unknown overlay `x` (expected hit_rects, apca)`` |
| `format` 不是 `png` | `` `format` supports png only `` |

### 3.7 背景色的像素采样(规范 L573「采样背景高频底图合成后的真实像素亮度」)

`apca` 叠加在回读出的像素缓冲上取底色,所以必须先光栅化、后算对比度(候选叶子在光栅化前收集):

1. 采样范围是叶子矩形在裁剪区内的部分(与缓冲区求交);交集为空则该叶子没有标注。
2. 只统计**不透明(alpha = 255)且 RGB 不等于文字色**的像素——文字内部像素是文字色,不是底色。抗锯齿边缘是文字色与底色的混合色,数量少,不改变高频色;半透明底图(alpha < 255)不参与。
3. 这些像素占交集面积不足 `MIN_BACKGROUND_COVER = 0.25` 时认为采样不可信(文字悬空在透明区、或几乎被文字盖满),回退到最近带色祖先。
4. 否则底色取其中出现最多的颜色;并列时取 RGBA 字节序最小者,保证确定性。
5. 回退后仍无底色(没有带色祖先)则不出标注:没有底色的文字无法判定对比度,不臆造结论。

两个推论:文字色与祖先底色相同的「隐形文字」——矩形内所有像素都等于文字色,第 3 步回退到祖先底色,得到比值 1.0 的失败;文字压在兄弟节点的色块上(祖先无底色)——第 4 步取到色块的真实颜色,给出结论,而声明色口径在这里无色可算。

渐变与图片底图会被第 4 步折成高频色,是近似;当前样式模型没有渐变与图片,不构成偏差。

## 4. 实现结构

- `crates/forma-ax/src/overlay.rs`(新):像素标注原语 `stroke_rect` / `fill_rect` / `draw_tag`、3×5 数字字形表与像素采样 `sampled_background`;全部对越界坐标安全。
- `crates/forma-ax/src/audit.rs`:`apca_lc`、阈值常量、`TextContrast`、`text_contrast_against` 与便捷形式 `text_contrast`;EI-02 改双算法。
- `crates/forma-ax/src/server.rs`:`capture_frame` 解析参数、裁剪、叠加、摘要;`apca` 候选叶子在光栅化前收集,回读后经 `sampled_background` 取底色再算对比度;`inspect_node` 增 `contrast` 键(可算时出现:`lc` / `min_lc` / `ratio` / `min_ratio` / `pass`);工具描述与 schema 同步。
- 内核与布局层不动;无新增外部依赖。

## 5. 测试表

| 位置 | 用例 | 验证的行为 |
| --- | --- | --- |
| overlay.rs | `stroke_rect_paints_edges_only` | 描边只落在四条边,内部像素不变 |
| overlay.rs | `stroke_rect_clips_to_buffer` | 负坐标与越界宽高不 panic、不写越界 |
| overlay.rs | `fill_rect_matches_size` | 填充面积与颜色 |
| overlay.rs | `draw_tag_paints_digit_pattern` | 数字字形点阵确定,非数字字符被跳过 |
| overlay.rs | `sampled_background_returns_dominant_opaque_color` | 取不透明像素里的高频色;半透明与文字色像素不参与 |
| overlay.rs | `sampled_background_ignores_text_colored_pixels` | 全是文字色时没有底色 |
| overlay.rs | `sampled_background_requires_minimum_cover` | 非文字色不透明像素不足 25% 时没有底色,达到后有 |
| overlay.rs | `sampled_background_clips_to_buffer` | 矩形越界按缓冲区夹取,不 panic;完全在缓冲区外时没有底色 |
| overlay.rs | `sampled_background_takes_smallest_rgba_on_tie` | 两种颜色像素数相同时取 RGBA 字节序最小者 |
| audit.rs | `apca_black_on_white_is_about_106` | 黑字白底 `Lc ≈ 106` |
| audit.rs | `apca_white_on_black_is_about_minus_108` | 白字黑底 `Lc ≈ −108` |
| audit.rs | `apca_same_color_is_zero` | 同色为 0 |
| audit.rs | `ei02_flags_text_that_passes_wcag_but_fails_apca` | WCAG 达标、Lc 不足的文本报违例,消息含两个实测值 |
| audit.rs | `large_text_uses_lower_apca_threshold` | 24px 的 `#808080` 通过,14px 的同色不通过 |
| audit.rs | `text_contrast_is_none_without_text_or_fill` | 没有文本内容或找不到带色祖先时不出对比度结论 |
| server.rs | `capture_frame_region_crops_with_padding` | 输出尺寸 = 命中盒加内边距再与视口求交(贴边被夹、不贴边四向各外扩 8);裁剪原点正确;回显 `region` |
| server.rs | `capture_frame_region_rejects_bad_targets` | 未知 `@eN`、非 `@eN` 形式、非字符串、节点在视口外、payload 非对象各自报错 |
| server.rs | `capture_frame_overlay_hit_rects_paints_red_outline` | 命中盒角点为红色,盒内像素不变;`hit_rects` 计数正确 |
| server.rs | `capture_frame_overlay_apca_marks_text_and_summarizes` | 失败文本被描边、标签出现;摘要含 `lc` 与 `pass:false` |
| server.rs | `capture_frame_summary_caps_apca_entries` | 超过 8 条时 `apca_truncated` 给出省略条数 |
| server.rs | `capture_frame_apca_samples_pixels_under_text` | 文字压在兄弟色块上(祖先无底色,声明色口径无色可算)时按真实像素取到色块颜色并给出结论 |
| server.rs | `capture_frame_apca_skips_text_without_background` | 没有任何底色的文字不出标注 |
| server.rs | `capture_frame_apca_flags_text_invisible_on_ancestor` | 文字色与祖先底色相同时回退到祖先,得到 Lc 0 的失败结论 |
| server.rs | `capture_frame_rejects_unknown_overlay_and_format` | 未知叠加层与非 png 格式报错 |
| server.rs | `inspect_node_reports_contrast_for_text` | 文本节点带 `contrast` 键,非文本节点没有 |

## 6. 未做(登记)

1. **文字色也从像素取**。§3.7 已让背景色按合成后的真实像素采样(首版登记为「另立里程碑」,同里程碑补做,此处留痕);文字色仍取声明色——细笔画抗锯齿后没有满覆盖像素,从像素取会系统性低估对比度,需要先有金标样本再定。`inspect_node` 与 `audit_ergonomics` 仍按声明色(最近带色祖先)计算,不光栅化。
2. **控件边框对比度**(规范 L573「控件 `≥ 3:1 & Lc ≥ 45`」)。样式模型(`taffy::Style`)只有边框尺寸、没有边框色,声明色口径下无色可算;像素口径下要先定「边框像素」的取样规则(取矩形描边一圈的高频色),另立里程碑。
3. **`inspect_node` 的 HitSlop 与解析后 DLP Token**(规范 L217)。HitSlop 由 P4 `Ergonomic Geometry Guard`(core-engine §4.1)求解,引擎尚未实现;DLP Token 的逐节点解析结果尚未暴露到工具面(样式进引擎时已是具体值)。两项都不在截图里程碑里顺带做。
4. **GPU 后端截图**。`capture_frame` 用临时 `CpuBackend` 无头光栅,不读 GPU 后端的前缓冲;规范写的是「无头 `vello_cpu` / GPU 离屏截屏」,后者待 wgpu 后端立项。
5. **叠加层文字标注**。标签只画 Lc 数值;要画 `@eN` 之类的文字需要把文本光栅带进诊断标注。
