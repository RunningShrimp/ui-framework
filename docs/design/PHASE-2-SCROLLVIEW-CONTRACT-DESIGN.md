# ScrollView 组件契约详细设计(组件层 M-SV1)

> 层级:L5 组件契约(`forma-design`,仅依赖 kernel)
> 规范锚点:platform-dlp §3.2 第三族(集合视图)、core-engine §4.1 P0/P3、
> ADR-007(溢出裁剪 + 滚动偏移)、EI-03(内容钳制)
> 对应代码:`crates/forma-design/src/scroll.rs`
> 状态:契约已实现并测试;宿主/前端适配器后续落地

## 1. 范围与定位

ScrollView 是组件层第一个**跨端契约**:它只声明滚动容器「是什么」,
不声明「怎么画」。三条原则:

1. **无像素**:颜色/字体/圆角由 DLP 的 `SlotDirective` 与 `Tokens` 解析;
2. **无偏移**:滚动偏移量属于宿主/引擎状态(ADR-007:offset `f32` 存储
   在引擎 `LayoutCacheTable`,命中用 `hit_test_scrolled` 做 DF 剪枝,
   滚轮按 `delta` 分步钳制累计);
3. **无布局实现**:容器与内容样式由前端适配器(Forma-TS/Rust)按契约
   产出的 `Style` 组装,布局求解仍由 `forma-layout`(taffy)负责。

## 2. 契约 API(`scroll.rs`)

| 项 | 签名/字段 | 说明 |
| --- | --- | --- |
| `ScrollOrientation` | `Vertical`(default)/`Horizontal` + `ALL` + `is_vertical()` | 方向闭集 |
| `ScrollViewProps::new(orientation)` | `-> Self` | 默认 gap 8dp、padding 16dp、步进 24dp、可聚焦、`Role::Generic`、空名 |
| `with_gap/with_padding/with_wheel_step` | `(f32) -> Self` | 间距与滚轮步进 |
| `with_focusable` | `(bool) -> Self` | PageUp/PageDown 与焦点环目标 |
| `with_role/with_name` | `(Role)/(impl Into<String>) -> Self` | AX 角色与名称(P2 校验依据) |
| `ax_role()/is_focusable()` | 读取器 | 宿主登记语义时使用 |

## 3. 宿主适配规则(引擎 + 布局)

1. **容器**:`Display::Flex` + 方向按 orientation + `Overflow::Hidden`
   (裁剪由内核 `SceneItem.clip` 在渲染层实现) + 视口尺寸(100%/固定)。
2. **内容**:同向 Flex 列/行,`flex_shrink: 0`(否则 taffy 会把超出内容
   压扁,滚动失效——demo 已踩坑);间距用 `gap_dp`,padding 用 `padding_dp`。
3. **滚动状态**:引擎每节点 `offset: f32`;`Wheel` 输入按
   `wheel_step_dp` 分步钳制 `[0, content - viewport]`,P3 布局后内容位置
   平移 `-offset`;Swipe/trackpad 由 P0 的 `Scroll` 手势分类单独处理
   (motion 推导,ADR-007 后续)。
4. **内容钳制**:大屏容器宽度经 `forma-layout::ContentClamp` 限幅(EI-03,
   `content_clamp(font_px, cjk)`),ScrollView 自身不重复实现。

## 4. DLP 映射规则

各 `DesignLanguagePack` 的 `SlotDirective` 对滚动容器提供:背景面
(`SurfaceRole::Canvas`)、滚动条/边缘光效策略、内容间距是否随密度档缩放。
契约字段是**意图**,DLP 是**解析**:同一 `ScrollViewProps` 在 Material 与
CJK 皮肤下产出不同视觉,语义与 AX 行为一致。

## 5. 无障碍契约

- 容器节点必须携带 `ax_role()` 与**非空** `with_name(...)`;空名在
  P2 语义同步期被内核 `MissingAccessibleName` 拒绝(core-engine §4.1)。
- `focusable=true` 时容器进入焦点序列(roving tabindex),获得
  PageUp/PageDown 键盘滚动;`focusable=false` 时仅指针滚动。
- 滚动位置变化应触发 P7 语义增量(后续:滚动百分比暴露为 AX value)。

## 6. 测试(3,已实现)

- `default_is_vertical_with_platform_neutral_values`
- `horizontal_orientation_reports_not_vertical`
- `builders_override_fields`

## 7. 非目标(后续里程碑)

- 虚拟化列表/键差量(M3 前端层);
- 惯性/回弹(motion 由 DLP `Motion` 与平台手势分类决定);
- 滚动条绘制(渲染层 + DLP 皮肤);
- 偏移量进 `SceneItem` 的渲染接口扩展(ADR-007 增量)。
