# PHASE-5-SHELL E-M12j · macOS 合成器背景平台实装(NSVisualEffectView)

规范锚点:core-engine §4.5(ResolvedMaterial/NativeBackdrop)、platform-design §5(壳层桥接)、ADR-008(macOS 受控 `unsafe` 破例区)。
前置:E-M12f(`ShellRuntime::set_compositor_backdrop` 桥接契约)、E-M12i(环境信号载荷)。

## 1. 目标

把 `OsShellBridge::attach_compositor_backdrop` 的意图落到 macOS 真实合成器:
`NativeBackdrop` → `NSVisualEffectView`(behindWindow 混合),区域/圆角生效,`None` 撤除。

## 2. 设计

### 2.1 材质映射(单向降级,不做 macOS→内核回写)

| NativeBackdrop | macOS 载体 | 理由 |
| --- | --- | --- |
| `None` | 移除 NSVisualEffectView | 恢复不透明白底 |
| `Acrylic` | `.underWindowBackground`(behindWindow) | 最近的强模糊语义 |
| `Mica` | `.sidebar`(behindWindow) | macOS 无 Mica;取最接近的材质级半透明降级 |

### 2.2 视图层级(ffi.rs 改造)

`make_window` 的 contentView 从直接用 NSImageView 改为 **NSView 容器**:
容器下层按需插入 NSVisualEffectView(frame = region,AppKit 左下原点,y 翻转),
上层 NSImageView 照旧承载 CPU 帧。present 路径不受影响(仍只 setImage)。

新增 ffi:`make_effect_view(mtm, material) -> Retained<NSVisualEffectView>`
(blendingMode=BehindWindow,state=Active);圆角经容器层 `wantsLayer + cornerRadius` 由安全层设置。

### 2.3 线程模型(桥接收发分离)

`OsShellBridge: Send + Sync`,而 NSWindow 非 Send ⇒ `MacShellBridge`(forma-shell-native-macos)
只把 `(Rect, f32, NativeBackdrop)` 推进 `Arc<Mutex<Vec<_>>>` 并返回映射成败(`None` 也返回 true,撤除受支持);
`MacSurface::drain_backdrops()` 在主线程泵循环中取出并对**全部打开窗口**应用(与 E-M12i 广播口径一致)。

### 2.4 返回值

`attach_compositor_backdrop -> bool`:恒 true(macOS 三种意图均可表达);将来不可表达的平台返回 false 走自适应降级。

## 3. 测试(macOS 目标,主线程)

1. `acrylic_backdrop_installs_effect_view`:开窗 → apply_backdrop(Acrylic, region, 12) → true,容器首子视图为 NSVisualEffectView,frame 与翻转后区域一致。
2. `none_backdrop_removes_effect_view`:装 Acrylic 再 apply(None) → true,无效果视图。
3. `bridge_request_drains_to_surface`:MacShellBridge.push → drain_backdrops → 同 1。

## 4. 非目标

- 实机视觉验收(无头 CI 无窗口服务器;`cargo test` 在 macOS 主线程可跑,留人工验收)。
- Windows( CompositionBackdrop)/Android 对应实装。
