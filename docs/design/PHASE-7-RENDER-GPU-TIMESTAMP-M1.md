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
