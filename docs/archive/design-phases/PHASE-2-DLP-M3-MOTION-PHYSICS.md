# DLP-M3 · 统一弹簧物理动效(MotionPhysicsTable)

## 目标

按 platform-dlp §3.3 第三支柱,把动效从「两个毫秒数占位」升级为统一弹簧物理契约:
每套 DLP 提供 `Spatial(fast, default, slow)` 与 `Effects(fast, default, slow)` 六组
`(damping_ratio, stiffness)`(质量 m=1),避免不同平台混用贝塞尔与弹簧的内核双轨。

## 契约

```rust
pub struct SpringSpec { pub damping_milli: u16, pub stiffness: u16 }  // 0.84 → 840
pub struct Springs { fast, default, slow: SpringSpec }
pub struct MotionPhysicsTable { spatial: Springs, effects: Springs }
```

- 参数以千分比整数存储,保证 `Tokens` 仍为 `Eq + Hash`,且 DLP 预设可为 `const`;
  `sample(t)` 按 m=1 的解析解求单位阶跃响应(ζ<1 欠阻尼可过冲;ζ=1 临界;ζ>1 过阻尼);
- `duration_ms()` 用包络 ±0.1% 的 4/(ζω₀) 估计(仅作视觉稳定参考);
- `validate()` 强制 **Effects 三档 ζ≥1.0**(EI-05:颜色/透明度禁止过冲闪烁);
- `effective(spatial, reduced_motion)`:空间位移在 `Reduced Motion` 下返回 `None`(瞬时完成),
  效果降级为 fast 档(§5 EI-05)。

## 预设

| 预设 | 空间 fast | 效果 fast | 用途 |
| --- | --- | --- | --- |
| `liquid_glass()` | ζ0.84 / k520 | ζ1.0 / k600 | macOS/iOS |
| `material3_expressive()` | ζ0.60 / k800 | ζ1.0 / k700 | Android |
| `fluent()` | ζ0.90 / k500 | ζ1.0 / k550 | Windows |
| `web()` | ζ0.95 / k550 | ζ1.0 / k600 | GNOME/Web |

`Tokens.physics` 由四套内置 DLP 分别引用(Default/Cjk→liquid_glass,M3E→material3_expressive,
HighContrast→web)。

## 验收

- 7 个单测:端点/欠阻尼过冲/效果永不过冲/四预设 validate 通过/次临界效果被拒/
  Reduced Motion 行为/时长有序;
- `cargo test -p forma-design` 48 测试(原 41 + 7)全绿。

## 范围外

- 动画运行时(速度守恒、可中断、采样驱动)依赖引擎帧循环与手势状态,另行落地;
- CubicBezier 兼容层(仅 W3C DTCG 清单导入时映射为等时长弹簧)。
