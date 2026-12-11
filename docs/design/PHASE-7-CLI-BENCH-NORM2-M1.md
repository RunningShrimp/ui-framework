# 详设 · 跨负载形状归一(H4-BENCH-GATE §5 余项,M1)

- 目标:把标尺归一从单一 `frame_p99_norm` 扩到全部时间类指标,便于跨机器/跨负载对比 JSON 报告。
- 字段:`ttff_norm` / `frame_p95_norm` / `resize_p99_norm`(serde default,旧基线兼容;1.2 起出现)。
- 计算:`normalize_all(&mut metrics, ref_ms_per_frame)`——逐指标 `normalize_ratio(value, ref_ms_per_frame)`,参考无效退化 0。
- 报告:markdown 在 `frame_p99_norm` 行后追加三行,未校准显示 n/a;JSON 门禁棘轮不收时间类指标(规范既有口径不变)。
- 测试 +3:calibrates_all_norm_metrics_from_reference(50/3/1/5 ms @ ref 10ms → 5.0/0.3/0.1/0.5)、markdown_reports_all_norm_rows_with_calibrated_reference、markdown_hides_new_norm_rows_without_calibration。
- 教训:`passing_metrics` 夹具结构体字面量需同步新增字段(沿 E0063 教训)。
