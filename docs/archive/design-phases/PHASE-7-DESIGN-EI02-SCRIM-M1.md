# PHASE-7-DESIGN-EI02-SCRIM-M1 · EI-02 自适应 Scrim 决策函数

规范锚点:platform-design-languages L333(EI-02:普通文本 `Lc ≥ 75`、大标题 `Lc ≥ 60`、非文本控件 `Lc ≥ 45`;运行期采样底层亮度方差跌破阈值自动抬升背板雾度/Scrim)、L320(实测 `Lc 48` → 自动激活 Adaptive Scrim 拉回 `Lc ≥ 75`)、L352(`α_scrim` 按差额注入,保留镜面高光)。

## 1. 范围裁决(M1 = 纯决策函数)

完整的运行期闭环 = 背景亮度方差采样(L4 mipmap,<0.1ms,core-engine L347)→ EI-02 仲裁 → Scrim 绘制。采样与绘制属渲染管线(依赖 GPU 后端/vello_cpu 帧后处理),M1 只落**决策函数**并锁语义,采样接线随 GPU 后端里程碑。与 R-Ladder-M1 同一策略。

## 2. 接口

```rust
pub const SCRIM_ALPHA_CEILING: f32 = 0.8;   // 遮罩不掩埋内容的实现护栏(非规范常量)
pub fn scrim_alpha_for(measured_lc: f32, target_lc: f32, base_alpha: f32) -> f32
```

- `measured_lc >= target_lc` → 原样返回 `base_alpha`(无增益)。
- 否则按差额比例抬升:`base + (ceiling - base) * deficit_ratio`,`deficit_ratio = (target - measured) / target`(L352「按差额注入」);`f32::clamp` 到 `[0.0, SCRIM_ALPHA_CEILING]`。
- 输入防御:`measured_lc <= 0 || target_lc <= 0` → 返回上限 `SCRIM_ALPHA_CEILING`(不可测时宁可过保护——EI-02 是可读性红线);`base_alpha` 传负值时按 0 处理。
- 纯函数、确定性、无 I/O;调用方(渲染管线 M2)负责提供实测 Lc 与绘制。

## 3. 测试

1. `meets_target_keeps_base_alpha`(达标不加雾)。
2. `deficit_proportional_gain_l048_to_target075`(样例 L320:48 → 增益大于 60 → 的增益,单调)。
3. `gain_monotonic_in_deficit`(deficit 越大 alpha 越高,封顶 0.8)。
4. `unmeasurable_backdrop_falls_to_ceiling`(measured=0 → 0.8)。

## 4. 非目标

背景亮度方差采样、EI-02 仲裁接入帧循环、Scrim 绘制、Δblur 镜面高光保留。
