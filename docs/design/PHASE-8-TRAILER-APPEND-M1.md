# PHASE-8-TRAILER-APPEND-M1 · `forma trailer --append-to` 提交链打通

规范出处:`docs/architecture/ai-native.md` §6.1(标准化 Git Commit Trailer 遥测契约——"由 Harness 在生成最终 Commit 时自动附加")、§7.2(Flatten Rust / 最小 CLI 面)。

## 目标

M1(`3a94007`)已交付渲染端(stdout/JSON)。本里程碑补**附加端**:把渲染好的 Trailer 块追加进一份 commit message 文件,供 `git commit -F <file>` / `-t <file>` 消费,零脚本胶水。

## 设计

- `Command::Trailer` 增 `append_to: Option<PathBuf>`;与 `--json` 互斥(同时给 → usage)。
- `append_trailer(path, &TrailerInput) -> Result<(String, i32)>`(trailer.rs,显式路径变体,进程 cwd 无关):
  1. 读文件(缺 → `CliError` exit 1)。
  2. 幂等守卫:文件已含 `Forma-Agent-Session:` → 报"already carries a Forma trailer",exit 1,不重复附加。
  3. 校验输入(`validate`),渲染 `render_trailer`,以空行接续追加(原文件以 `\n` 结尾则直接接,否则补一个空行)。
  4. 写回,stdout 输出一行摘要(`trailer: appended to <path> (<n> chars)`),exit 0。
- stdout 契约不变:不指定 `--append-to` 时行为与 M1 完全一致(渲染打印)。

## 验收口径

1. `append_trailer` 往返:写 message → append → 读回,尾部 == `render_trailer`,且中间恰一个空行。
2. 幂等守卫:二次 append 报错 exit 1,文件内容不被改写。
3. 原文件无尾换行也产生正确空行分隔。
4. 渲染结果仍通过 `metrics::parse_trailers` 聚合(契约不变,M1 测试继续守)。

## 非目标

不解析既有 trailer 做合并/更新(那是 metrics 的读路径);不动 git 钩子(用户显式 `-F`)。
