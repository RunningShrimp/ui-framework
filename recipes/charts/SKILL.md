# {{SLICE}} (`charts`)

Ejectable Tier-3 pure-vector micro-charts recipe installed via `forma add charts`.

## Exports

- `Sparkline`, `RealtimeSparkline`: area/line sparklines safe for NaN/Inf/empty inputs.
- `BarChart`: normalized rounded bars with caption labels.
- `LineSeries`, `LineChart`: multi-series line chart with grid lines and legend.
- `DonutSegment`, `DonutChart`: ring chart with centered readout and percentage legend.
- `Gauge`, `LevelMeter`, `WaveformView`: telemetry gauge, segmented level meter, and audio waveform.
- `solid_rect`, `solid_rrect`: self-contained `SceneItem` helpers.
- `ChartsState`: rolling sample window capacity and series selection state.

## Wiring

All dynamic charts attach `CustomPaint::Dynamic(|_rect, _theme, resolved| ...)` so theme switches take effect during P5 scene recording without rebuilding views.

## Running Behavior Tests After Ejection

`forma add` ejects `behavior_test.rs` to `tests/{{SLICE}}_behavior.rs`. Replace `#[path = "mod.rs"]` with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;` with `use <your_crate>::features::{{SLICE}} as recipe;`) so the standalone integration test resolves your ejected module.
