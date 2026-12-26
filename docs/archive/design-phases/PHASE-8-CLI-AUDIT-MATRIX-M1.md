# PHASE-8 · CLI AUDIT MATRIX M1(`forma audit --matrix fast`)

规范锚点:ai-native §4.4 L561-578(三档矩阵策略,fast = Pairwise 120→12 组高危代表组合;EI-01~EI-08 机器断言映射表)、§2.4 L271(exit 3 = ERGONOMIC_INVARIANT_FAIL);实现基座 `forma_ax::audit::audit_with`(AX-M5)+ `forma-cli/src/audit.rs`(CLI-AUDIT-M1,单场景静态五件)。

## 1. 目标与非目标

- **目标**:fast 档矩阵仿真——Pairwise 从四轴笛卡尔积裁出代表组合,逐组设环境跑静态 EI 审计,聚合违例并按组合标注输出;任一违例退出码 3。
- **M1 轴裁剪(显式声明,不伪造)**:规范 ci 档为 5 DLP × 3 宽度 × 2 指针 × 4 极端预设。M1 实装 3 轴:宽度(390/720/1280)、指针(Fine/Coarse)、极端预设(Default / TextScale 200% / HighContrast+ForcedColors / Glass 0.9)。**DLP 轴 defer M2**:现 `audit_with` 五件探针不读 `dlp` 字段,纳入轴只产生零信号组合,属伪覆盖;待 EI 探针接入皮肤派生量后随 M2 补。
- **M1 非目标**:EI-05/06/07 运行期探针(VirtualClock 帧采样/圆角嵌套/事件仲裁——需帧级脚手架,留矩阵 M2)、`--matrix ci/full`、修复补丁生成。

## 2. 设计

- `crates/forma-cli/src/audit_matrix.rs`(新):
  - 轴定义:`MatrixAxis { Width, Pointer, Extreme }`;取值 `MatrixValue` 枚举,各轴固定列表:WIDTH=[390,720,1280]、POINTER=[Fine,Coarse]、EXTREME=[Default,TextScale200,HighContrastForcedColors,Glass09]。
  - `pairwise_combos(values: &[Vec<MatrixValue>]) -> Vec<Vec<MatrixValue>>`:确定性 Pairwise 覆盖生成器(纯函数,无 IO)。算法:按轴序贪心——先放轴 0 全值,再逐轴为每个值挑一个与已放组合配对覆盖率最大的位置;末尾补足任何未覆盖 pair。测试断言:①任意两轴的任意值对至少同现一次(全枚举校验);②组合数 < 笛卡尔积(3×2×4=24)且为确定值(同输入两次调用结果逐项相等)。
  - `combo_env(combo) -> (AdaptiveEnvironment, viewport_w, min_target_px)`:Coarse→`primary_pointer=Coarse` 且 `min_target_px=48.0`,Fine→24.0;TextScale200→`text_scale=2.0`;HighContrastForcedColors→`contrast_mode=ForcedColors`;Glass09→`glass_opacity=0.9`;宽度→viewport 宽,高恒 800。
  - `run_matrix_audit() -> Result<String, FormaError>`:对每组组合 `FrameEngine::new(viewport)` → `set_adaptive_environment`(校验失败即 `InvalidOperation` 上抛)→ 复用 `inspect::build_scene` 追加 10×10 小按钮(与单场景审计同构,保证确定性违例源)→ `tick` → `audit_with(engine, min_target_px)`。输出:首行 `audit-matrix: {n} scenarios, {v} violations`;违例行 `- [{combo_id} {axis kv 摘要}] {invariant} @e{index}: {message}`;零违例 `audit-matrix: clean ({n} scenarios)`。
- `audit.rs`:`exit_code` 复用(违例 3);`lib.rs` 增 `--matrix <fast>` 旗标(仅 `fast` 接受,他值 usage 报错退出 2)。
- 依赖零新增:全部走既有 `forma-ax`/`forma-engine`/`forma-kernel` 公共 API。

## 3. 测试

- pairwise:24 值对全覆盖;组合数确定且 < 24;同输入幂等。
- combo_env:Coarse→48dp、TextScale200→2.0、ForcedColors/Glass09 映射正确。
- 端到端:默认场景(小按钮)矩阵下必产 ≥1 违例(每组合都含 10×10 按钮,Fine 24px/Coarse 48dp 均违);`exit_code` 为 3。
- `--matrix foo` 拒绝;不带 `--matrix` 走原单场景路径不回归。

## 4. 门禁

fmt/clippy `-D warnings`/`cargo test --workspace` + podman Linux + kernel no_std + arch-lint。
