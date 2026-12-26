# PHASE-5-SHELL E-M12s:Web 平台合成器背景(纯映射切片)

前置:E-M12f(8aff6dd)落 `set_compositor_backdrop` 推送链、E-M12j(b4c4631)落 macOS `NSVisualEffectView` 实装。Web 无合成器视图 API,等价物是 CSS `backdrop-filter`。本里程碑先落**纯映射切片**(`NativeBackdrop/region/radius → 内联 CSS`),可双平台单测;DOM overlay 接线(真实浏览器渲染)留下一里程碑。

## 1. 目标

`crates/forma-shell-web/src/backdrop.rs` 提供两个纯函数,与 E-M12j 的材质语义对齐:

- `backdrop_filter(material) -> &'static str`:`None→"none"`、`Acrylic→"blur(24px) saturate(150%)"`(更强模糊+饱和,对齐 UnderWindow 级视觉)、`Mica→"blur(8px)"`(弱模糊,对齐 SetBackground 级)。
- `overlay_style(region: Rect, radius_px: f32, material) -> String`:确定性拼接 `left/top/width/height/border-radius/backdrop-filter` 内联样式(px 取整,f32 Display 一位小数截断——实现用 `format!("{:.1}")`),material=None 时 `backdrop-filter:none`。

## 2. 测试

- 三材质 filter 映射全覆盖。
- overlay_style 确定性:同输入两次输出一致;None 材质含 `backdrop-filter:none`;负半径钳 0。
- 布局导出:坐标换算按 CSS 像素直传(不乘 DPR——overlay 与 canvas 同一 stacking context)。

## 3. 非目标

DOM 节点创建/挂接(需浏览器会话)、桥接通路接入 web demo、Safari `-webkit-backdrop-filter` 兼容前缀(留 DOM 接线里程碑)。
