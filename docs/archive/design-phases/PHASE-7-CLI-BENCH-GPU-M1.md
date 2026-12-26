# 详设 · PHASE-7-CLI-BENCH-GPU-M1 —— `forma bench --gpu`

## 1. 目标与规范锚点

ai-native §2.4 `forma bench` 透出 ADR-011 GPU 后端实测数据:命令行加 `--gpu`
(与 `FORMA_GPU=1` 环境通道等义),信封 `workload.backend` 反映**实际**后端。
当前 bench 恒 `vello_cpu_headless`,GPU 字段无接线。

## 2. 设计

- `forma-render` 新增 `make_backend_named(width, height, prefer_gpu) -> (Box<dyn RenderBackend>, &'static str)`:
  现有 `make_backend` 的命名化版本;返回 `"vello_gpu_headless"` 或 `"vello_cpu_headless"`,
  以实际构造结果为准(适配器不可用即落 CPU 名,不谎报)。`make_backend` 保留为薄封装。
- `forma-cli` 增 feature `gpu = ["forma-render/gpu"]`(默认关,依赖登记见 AGENTS.md 已有 wgpu/vello 行)。
- `BenchConfig` 增 `gpu: bool`;`prefer_gpu = config.gpu || forma_render::gpu_env_requested()`。
- `measure_once` 改用 `make_backend_named`;`run_bench` 在循环前求一次后端与名字,写入 `Workload.backend`。
- 判定不变:门禁阈值仍按 CPU 校准基线棘轮;GPU 运行基线不混用(CI 无 GPU,
  基线文件由 CPU 跑产生,`--gpu` 输出仅报告,operator 自行对比)。

## 3. 非目标

GPU 专属阈值/独立基线族;`--gpu` 下自动放宽门禁;窗口化 surface 后端(仅离屏)。

## 4. 实现留痕

- 落点:`forma-render` `make_backend_named`(命名化工厂,`make_backend` 薄封装保留);`forma-cli` feature `gpu = ["forma-render/gpu"]`;`BenchConfig.gpu` + `prefer_gpu`(flag ∨ `FORMA_GPU`);`measure_once` 走工厂;`run_bench` 循环前解析一次后端名写入 `Workload.backend`;标尺负载 `ref_config.gpu` 与主负载同值(GPU/CPU 混跑会扭曲归一化比率)。
- 门禁语义不变:阈值/基线仍按 CPU 校准;`--gpu` 输出仅报告,operator 自行对比(GPU 基线族为非目标)。
- 测试 +1(gpu_flag_defaults_off_and_names_cpu_backend);forma-cli 71/0,forma-render 10/0;`cargo check -p forma-render --features gpu` 绿(mac)。
- 失败教训:测试夹具 `tiny_config` 结构体字面量缺新字段 → E0063,补 `gpu: false`。
