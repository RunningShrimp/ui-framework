# PHASE-2 · ENGINE R-M5:按脏矩形的局部重绘

> 依据:core-engine §4.5(增量重绘)、R-M4 脏矩形契约(`TickReport.damage`)。
> 状态:已实现,提交待记。

## 1. 契约

- `forma_kernel::RenderBackend` 新增默认方法:

  ```rust
  fn submit_frame_damaged(&mut self, frame: &RecordedSceneFrame, damage: &[Rect])
      -> Result<FrameStats, FormaError>
  ```

  默认实现忽略 `damage` 直接整帧重绘——无状态平台后端零改动;有状态后端可覆盖。

- 不变量:对任意帧与脏区集合,`submit_frame_damaged` 的输出必须与 `submit_frame`
  整帧重绘**逐字节一致**。脏区只影响性能,不影响像素。

## 2. CpuBackend 实现

1. 脏区取整像素(floor 左上/ceil 右下)并按视口裁剪,空区丢弃;
2. 脏区面积 ≥ 视口一半,或块数 > 32 时退化为整帧(逐块光栅化的固定开销超过收益);
3. 每个脏区:
   - 新建 `rw×rh` 的 `Pixmap`+`RenderContext`,用 `set_transform(Affine::translate(-x0,-y0))`
     把场景坐标平移到局部;
   - 只绘制「包围盒 ∩ 裁剪」与脏区相交的项(顺序不变,保证混合结果一致);
   - `render` 后逐行 `copy_from_slice` 回主像素缓冲。
4. 首帧由引擎给出内容包围盒作为脏区;无变化帧引擎直接跳过提交(R-M3)。

## 3. 引擎接线

`tick` 的 P5 在 `scene_changed > 0 || frame == 0` 时调用 `submit_frame_damaged(&scene, &damage)`;
`damage` 与 `TickReport.damage` 同源(R-M4)。

## 4. 边界

- 脏区重叠:引擎侧 `merge_rects` 已合并为不相交集合;后端仍逐区独立处理,重叠不导致错误(只会重复绘制同一区域,结果幂等)。
- 透明区域:局部重绘把透明像素一并写回,与整帧一致(场景是权威,不在旧帧上叠加)。
- 字形路径按控制点包围盒筛选(保守上界),不做精确几何求交。

## 5. 测试

- `forma-render`: `damaged_repaint_matches_full_repaint_bytes`(改一块颜色 → 局部重绘 vs 整帧逐字节相等);
- `forma-engine`: `damaged_submit_receives_change_region`(首帧覆盖根内容、干净帧零提交、改色帧脏区非空且不越视口)。

## 6. 后续

- R-M6:脏区与 P7 @eN 增量合并为「Agent 可见的增量帧」(MCP 通知 `forma/changed`);
- 平台后端(Web Canvas/Mac NSImageView)接入 `submit_frame_damaged` 做局部贴图。
