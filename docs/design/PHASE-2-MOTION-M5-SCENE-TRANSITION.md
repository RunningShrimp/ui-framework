# 动效运行时 M5 · 场景过渡(淡入 + 位移)

> 实现级设计 · 依赖规范:platform-dlp §3.3(动效三轴)、ADR-003(渲染)、ADR-005(engine 依赖收口)。契约见 `forma-design::motion`(DLP-M3),运行时见 `forma-engine::motion`(MOTION-M4)。

## 1. 范围

- 入场过渡(enter transition):子树从「不透明度 0 / 下移 8px」过渡到「不透明度 1 / 原位」。
- 只动 **opacity** 与 **位移** 两轴;颜色/材质属性不参与弹簧(避免 EI-05 过冲)。
- 不做:退出过渡、共享元素过渡、逐元素错峰延迟(留待 M5b)。

## 2. 模型

```
EnterFade { alpha: SpringSolver(0→1), offset: SpringSolver(8→0) }   // ζ0.84 / k520
```

- 两轴共用参数集,由 `forma_design::motion::SpringSpec` 经宿主映射(engine 不依赖 design,ADR-005)。
- 因子树继承:`collect_scene` 递归时把 `node_alpha = parent_alpha × fade.alpha()` 与 `y += fade.offset_y()` 下传;子节点各自叠加自己的过渡。
- 字形路径(`refresh_glyphs`)同样叠加位移;选区/光标矩形与字形同源、自动跟随。
- 静止判定:`SpringSolver::is_settled`(α 误差 0.004、位移误差 0.05px),`step_motion` 清理已静止条目。

## 3. 帧序

宿主每帧:`step_motion(dt)` → `tick(graph, root)`。与滚动惯性同一入口,不新增帧相位;
`dt` 钳制 `MAX_STEP_SECONDS = 0.05`,保证低帧率下确定性。

## 4. API

```rust
engine.begin_enter_transition(node);       // 登记/覆盖(可中断)
engine.step_motion(1.0 / 60.0);            // 推进所有过渡与惯性
```

## 5. 验证

- `enter_transition_fades_in_and_settles`:首帧半透明、静止后 alpha=255、位移回到原位、`fades` 清空。
- `with_alpha_scales_alpha_channel_only`:alpha 缩放只改 alpha 通道。
- 演示 `crates/forma-ax/examples/scene_transition_demo.rs` → `target/scene-demo/enter-{0,2,4,8,12}.png`。

## 6. 已知限制

- 过渡不参与命中测试(命中按布局几何,不含过渡位移);过渡期间点击按最终位置判定,符合「动画不阻塞交互」。
- 不透明度乘法只作用于场景颜色 alpha;字体抗锯齿覆盖由后端合成处理。
