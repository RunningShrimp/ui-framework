# GPU M4 · 后端工厂与 opt-in 选择(AI-native 工具面不变式)

规范锚点:ADR-011(里程碑 M4);core-engine §6.2 降级阶梯;§2.4 capture_frame 确定性产物。

## 1. 问题
`GpuBackend` 已具备 `RenderBackend` 全契约(M3),但桥接组合根 `BridgeState::new` 与壳层仍是硬编码 CPU。直接默认切换会破坏两条确定性不变式:
1. `capture_frame`/对拍门禁的逐字节 PNG 产物(GPU 渲染不做逐字节对拍,ADR-011 裁决);
2. CI 无 GPU 环境与有 GPU 开发机的产物分叉。

## 2. 设计
- `forma_render::make_backend(width, height, prefer_gpu: bool) -> Box<dyn RenderBackend>`:
  `prefer_gpu && gpu_available()` 成功建 `GpuBackend` → 返回;任何失败(含无适配器)回退 `CpuBackend`(§6.2 阶梯精神:尽力上升、失败落 CPU,不 panic)。
- opt-in 通道:环境变量 `FORMA_GPU=1`(值 `1`/`true` 大小写不敏感;其余值=CPU)。
  `BridgeState::new` 改用 `make_backend(w,h, forma_render::gpu_env_requested())`;
  `gpu_env_requested() -> bool` 为纯函数,便于测试。
- 默认行为不变(不设环境变量 = CPU = 全部门禁产物逐字节稳定);GPU 路径属显式实验通道。
- BackendKind 透出:`capture_frame` 摘要与诊断信封已带 backend 信息(经 engine),无需改协议。

## 3. 非目标
- macOS 壳层真窗口 GPU surface 呈现(vello render_to_surface)留 M5;
- GPU damage 增量提交、显存水位留后续;
- `forma dev --gpu` CLI 旗标(env 通道先验证语义,旗标属工具面收口)。

## 4. 验收
1. `make_backend(false,..)` 恒回 `BackendKind::Cpu`(任何环境);
2. `gpu_env_requested()` 纯函数解析:1/true→真,0/other→假;
3. 无 GPU 环境 `make_backend(true,..)` 回落 CPU;
4. 全门禁绿(fmt/clippy/no_std/arch-lint + mac + podman;GPU 编译线两平台)。
