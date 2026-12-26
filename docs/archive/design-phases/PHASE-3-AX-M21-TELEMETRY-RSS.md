# AX-M21 · query_telemetry 透出进程常驻内存(实现级详设)

规范锚点:`ai-native-harness-and-governance.md` §2.2(内嵌 MCP 让 Agent 检视运行态)、遥测只读分级(ReadOnly);前序 H-M4 bench 红线已在 `forma-cli/src/bench.rs:421` 落 `resident_bytes()`(Linux `/proc/self/smaps_rollup` 的 `Rss:` 行,其他平台 None——红线禁 `unsafe`,无 std 接口)。
缺口:`forma/query_telemetry` 只报帧遥测与节点计数,Agent 无法回答「这个会话吃了多少内存」;跨平台口径与 bench 保持一致。

## 1. 设计

- `crates/forma-ax/src/server.rs` 增 `resident_bytes() -> Option<u64>`:与 bench 同口径复制(kernel/引擎不动;ax 不依赖 cli,L6 内重复 12 行换取层间解耦,留注释互指)。语义:`None` = 平台不支持,工具面仍给 `rss_bytes: null` + `rss_supported: false`;`Some` 时 `rss_supported: true`。
- `query_telemetry` 在 viewport 段后追加:
  ```json
  "rss_bytes": 8421376 | null,
  "rss_supported": true | false
  ```
  ReadOnly 分级不变(纯读,无状态副作用);工具目录数不变。

## 2. 测试(行为化,server.rs tests)

1. `query_telemetry_reports_rss_when_supported`:Linux 下断言 `rss_supported=true` 且 bytes>0;非 Linux 断言 `supported=false` 且值为 null(同分支结构,平台差异内聚在断言里)。
2. `resident_bytes_matches_proc_rss_line`(仅 linux):解析值与手工 smaps_rollup 读值一致(存在时)。

## 3. 门禁

四门禁 + no_std + kernel LOC + podman Linux 双绿照旧;Linux 容器内测试将真读 `/proc`(podman 有该文件,可验证 Some 分支)。

## 4. 明确不做

- 不做历史峰值/曲线(单点足够;趋势属 harness 职责);
- 不动 forma-cli 的 bench 读取逻辑(两处口径由注释互指,避免为 12 行上移公共层);
- macOS/Windows 保持 None,不引 libc/unsafe。

## 5. 实现留痕(2026-12-10)

- `resident_bytes()` 落 `crates/forma-ax/src/server.rs`(query_telemetry 之前);`rss_bytes`/`rss_supported` 插在 viewport 段与 stats 段之间,与 bench 口径注释互指。
- fmt 打回一次:多行 `out.insert("rss_supported"…)` 被 rustfmt 收成单行——**短 insert 一行放得下时直接写单行**,别预折行。
- 门禁:fmt 0、clippy 0;macOS 747/0/40,podman Linux 748/0/40(Linux 多跑的正是 `resident_bytes_matches_proc_rss_line`,在容器内真读 /proc 通过——Some 分支首获跨平台实证)。
