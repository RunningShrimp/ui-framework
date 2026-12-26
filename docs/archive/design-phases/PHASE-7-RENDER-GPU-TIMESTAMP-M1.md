# PHASE-7-RENDER-GPU-TIMESTAMP-M1 · FrameStats GPU 耗时位(M8a)

规范锚点:core-engine §6.2(降级阶梯 Level 0/1 执行体诊断)、§6.3(性能预算);ADR-011 里程碑表(§3.4,M8)。

## 1. 目标
给 `forma_kernel::FrameStats` 增加 GPU 侧栅格化耗时位,为 M8b(timestamp query 真耗时)铺数据通路;本片只落字段与构造点收敛,不接 GPU 查询。

## 2. 设计
- `FrameStats` 追加字段 `gpu_time_ns: u64`,语义:**0 = 不可用**(CPU 阶梯、特性未启、查询失败),非 0 才是 GPU 侧真实耗时;与既有 `raster_time_ns`(CPU 虚拟/墙钟口径)并列,不互相取代。
- 全部既有构造点(M13 处)填 `gpu_time_ns: 0`,保持行为不变——增量字段不改变任何既有断言。
- M8b(下一片):`GpuWindowBackend` 请求 `TIMESTAMP_QUERY` 特性,encoder 两侧 `write_timestamp` + resolve buffer + `pollster::block_on` 等待映射,`delta × timestamp_period` 换算纳秒填入 `gpu_time_ns`;特性不支持时如实落 0。
- 非目标:FrameStats 序列化格式变化(MCP 工具面已按字段透传,新增字段对 JSON 消费者向后兼容,不做版本号);查询集复用与跨帧缓冲池(M8b 单查询集即可)。

## 3. 验收
1. `cargo build --workspace` 全绿;kernel no_std 线绿。
2. 既有全部测试不改断言即通过(字段增量向后兼容)。
3. `FrameStats { gpu_time_ns: 0 }` 在 CPU 路径下成立(单元测试:cpu_path_reports_zero_gpu_time)。

## 4. M8b 实现留痕(2026-12-11)
- `GpuWindowBackend` 请求设备前先查 `adapter.features().contains(TIMESTAMP_QUERY)`,支持才请求该特性;不支持如实降级(`gpu_time_ns = 0`)。查询集(2 点)+ 8 字节解析回读缓冲随 `Self` 构造建立。
- 计时夹取点:**present 拷贝**(blit encoder)——vello `render_to_texture` 内建 encoder 不暴露 pass 钩子,栅格侧计时留 M8c。WebGPU 要求 `write_timestamp` 在 pass 内,故用两个空 pass(`forma-gpu-ts-open/close`,Load/Store 不清屏)夹 encoder 级 `copy_texture_to_texture`,delta 经 `resolve_query_set` 落回读缓冲。
- 回读:`map_async + channel` + `device.poll(PollType::wait_indefinitely())`(wgpu 29 无 `Maintain`;`PollType<T>` 是带泛型 struct 变体的 enum,用 `wait_indefinitely()` 构造);`delta × queue.get_timestamp_period()` 换算纳秒,失败如实落 0。
- 验收:单元测试无法无窗口调 `present_frame`(真窗口验证属 M5F 人工清单);`cargo check/test -p forma-render --features gpu` 全绿,真实数值在 `forma dev --gpu` 冒烟与 M5F 手测中确认。
- `RenderPassDescriptor` wgpu 29 必填五字段(label/color_attachments/depth_stencil_attachment/timestamp_writes/occlusion_query_set/multiview_mask=NonZeroU32);`color_attachments` 类型是 `&[Option<RenderPassColorAttachment>]`(裸切片引用,元素包 Some)。

## 5. M7d 实现留痕(2026-12-11,Device Lost 自愈)
- `GpuWindowBackend` 增存 `adapter`;`request_device_pair` / `timestamp_resources` 抽成文件级 helper,attach 与重建共用(时间戳协商口径单一来源)。
- `rebuild_device()`:重请求设备 → 换 vello Renderer(旧设备绑定整只替换)→ 重配置表面 → 重建时间戳资源 → 弃离屏纹理并清零水位 → 复位 degraded;失败保持 degraded 并返回 `CapabilityDenied`(调用方按 ladder `RebuildDevice` 分支回 CPU 阶梯)。
- 真实丢失演练需能注入错误设备,headless 单测不可达——验证途径:M5F 真窗口手测 + `forma dev --gpu` 冒烟;`is_degraded` 置位路径(M7b)已有测试。

## 6. M8c 栅格侧计时调研结论(2026-12-11,作废留痕)
调研对象:vello 0.9(`~/.cargo/registry` 源码核对)。`Renderer::render_to_texture`
公开签名只收 `device/queue/scene/texture_view/params`,内部走
`render_full` → `engine.run_recording`(自建 encoder 并提交)——**没有外部
CommandEncoder 钩子**,栅格期(render pass 时间戳)在 vello 0.9 公共 API 下不可达。
M8b 已落地的「present copy 侧计时」是当前唯一可测段,保持不变。
后续路径(留档,不排期):vello 升级或启用其 `wgpu-profiler` 特性后再评估;
在此之前 `FrameStats.gpu_time_ns` 语义固定为 present copy 段,文档已标注。
