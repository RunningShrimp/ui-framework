# PHASE-8-CLI-AUDIT-MATRIX-CI-FULL-M2 · `forma audit --matrix` ci/full 档

- 规范锚点:ai-native §4.4 L561-578(矩阵仿真三档)、§2.4 L271(exit 3);M1 已落 fast 档(`PHASE-8-CLI-AUDIT-MATRIX-M1`),M2 补 ci/full。
- 现状:`crates/forma-cli/src/audit.rs:43` 拒绝非 fast;`audit_matrix.rs` 仅有 `fast_axes()`(3 宽度 × 2 指针 × 4 极端预设 = 24 笛卡尔积)与 `pairwise_combos`(贪心集合覆盖,输出 12 代表组合)。

## 档位语义(确定性,不引入新轴)

| 档位 | 轴 | 生成算法 | 场景数 |
|---|---|---|---|
| fast | fast_axes()(现 3 轴) | Pairwise 贪心覆盖(M1,不变) | 12 |
| ci | fast_axes()(同 fast) | **全笛卡尔积**(轴序排序) | 24 |
| full | fast 轴 + `Pointer::None` 进指针轴(3×3×4) | 全笛卡尔积 | 36 |

- DLP 轴继续 defer(探针不读 `dlp` 字段,纳入只产生零信号组合,见 audit_matrix.rs 模块注释)——不因扩档位而破。
- 每场景违例探针与 fast 档同构(tiny-button + `audit_with(min_target_px)`),零新探针。

## 接口

- `MatrixProfile { Fast, Ci, Full }`,`parse_profile(&str) -> Option<MatrixProfile>`(接受 `fast|ci|full`)。
- `cartesian_combos(axes)` 新生成器:全积、轴序排序、确定性(与 pairwise 同排序键)。
- `run_matrix_collect(profile)` 签名扩展;`run_matrix_audit(profile)` 透传。
- `audit.rs::validate` 接受三档;`lib.rs` 把 `--matrix <v>` 字符串解析后透传 profile。
- JSON 信封加 `"profile"` 字段(附加式,不破坏既有键);text 输出格式不变(仅场景数变化)。
- exit 语义不变:有违例仍 exit 3 由 lib.rs 既有派发处理。

## 验收

1. `fast` 输出与 M1 字节级一致(旧测试不改即绿)。
2. ci=24、full=36 场景,full 指针轴含 nopointer 标签。
3. 全档 `render_json` 含 `profile`,verdict/violations 与 text 同源。
4. 未知档位仍走 usage 通道(`--matrix only supports fast|ci|full`)。
