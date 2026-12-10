# E-M12v:材质档位 → NativeBackdrop 映射(规范先行的映射切片)

## 1. 规范锚点
- 总纲/平台规范 L246:系统级合成器材质 =「OS 挂钩 + 引擎回退」;无合成器支持时回退实色。
- 平台规范 L487:失焦/节能 → 中性纯色;高对比 → 实色 + 分割线。
- 形式化契约(OsShellBridge::attach_compositor_backdrop,平台规范 L424)与内核 `NativeBackdrop{None,Acrylic,Mica}`(extension.rs:209)已落地(E-M12f/j)。
- 缺口:`MaterialTier`(Full→Balanced→Solid→HighContrast)到 `NativeBackdrop` 的裁决规则没有任何实现层承载——桥接调用方自行猜。

## 2. 设计
`forma-design`(仅依赖 kernel,红线 2)新增纯函数 `backdrop_for_material`:

```
backdrop_for_material(tier: MaterialTier, solid_supported: bool) -> NativeBackdrop
```

裁决表(唯一真相源,文档化于本文件):
- Full / Balanced → `Mica`(常驻底板语义;Acrylic 是瞬态浮层专属,由调用方按角色直接指名,不在此映射)。
- Solid / HighContrast → `None`(规范 L487:节能/失焦与高对比都退实色)。
- `solid_supported == false`(宿主无实色回退能力,例如过渡帧)→ 无论档位一律 `None`(宁可无背景不可错背景)。

刻意不做的:
- 不按 SurfaceRole 自动选 Acrylic(桥接调用方持有区域语义;引擎不持区域,避免越层)。
- 不把环境轴(ContrastMode/ReducedTransparency)折进来:环境→档位降级已有 `degrade()`/AX-M17 通路,映射只消费降级结果。

## 3. 测试
- full/balanced → Mica;solid/high_contrast → None。
- solid_supported=false 时 Full 也 → None(宁缺勿错)。
- 纯函数、无状态、无环境读取(确定性,ADR-003 精神)。

## 4. 非目标
- Win32 `DwmSetWindowAttribute` 实装(无 Windows 机器);macOS NSGlassEffectView 角色化挂接;引擎自动推送(仍由 ShellRuntime 调用方驱动)。
