# PHASE-7 · GPU M6a 脏区增量上屏

规范锚点:core-engine §6.2(降级阶梯 L0/L1 执行体)+ §4.5 呈现管线(R-M4 脏区语义);ADR-011「M6 增量」。

## 1. 决策
- 脏区语义复用 R-M4(`TickReport.damage`),后端只做**安全裁剪**,不做合并(合并属规划器 R-M4/呈现规划器),避免双处语义漂移。
- 空脏区:跳过拷贝但仍 acquire+present(满足交换链节奏),保留上一帧内容。
- 多脏区逐矩形 `copy_texture_to_texture`(rgba8 块尺寸 1,无对齐风险);全帧通路 `present_bitmap` 不变,M6a 只在上屏面减负,vello 重绘仍整帧(M6b 课题:scene 复用 + push_layer clip)。

## 2. 接口
- `gpu_window::clipped_damage(&[Rect], w, h) -> Vec<(x,y,w,h)>`:裁到帧内、round 到像素、零/负尺寸丢弃。
- `gpu_window::copy_regions(encoder, upload, target, regions)`:逐矩形拷贝(origin 走 `TexelCopyTextureInfo`,非 `as_image_copy()`)。
- `GpuWindowBackend::present_bitmap_damaged(frame, damage)`。
- `MacWindow.pending_damage`:`present_damaged` 写入、`blit` take 一次;GPU 分支按 Some/None 分派,失败置空回退 CPU(§6.2)。CPU 位图通路(NSImageView 整图替换)行为不变。

## 3. 测试
- `clipped_damage_rounds_and_clamps_to_frame`(空表/取整/越界裁剪/出帧丢弃/零负尺寸丢弃)。
- 门禁:gpu 特性线、双平台 workspace 全量、no_std、arch-lint。

## §3 M6b 场景帧增量渲染(2026-12-11)

- **持久离屏**:`GpuWindowBackend.offscreen: Option<Texture>`;整帧 `present_frame` 尺寸不符即重建,`resize` 失效。
- **增量路径 `present_frame_damaged(frame, damage)`**:离屏缺失退化整帧;`clipped_damage` 空表只 present 不渲染;否则取 `union_bbox`(外接框)建临时纹理,`Scene::push_layer(Fill::NonZero, BlendMode::new(Mix::Normal, Compose::SrcOver), 1.0, Affine::translate((-bx,-by)), &bbox_rect)` 包住 `encode_items` 后 `pop_layer`,vevello 在包围盒尺寸的临时纹理上只光栅脏区;`copy_region_at` 把临时纹理拷进持久离屏偏移处,再整幅离屏拷上屏。
- **口径**:swapchain 缓冲不保证保留上帧内容,故增量只落在持久离屏,上屏仍整幅拷贝(后续可换 dirty-region present 扩展)。
- 测试:`union_bbox_merges_to_outer_rect_or_none`;设备级行为仍归 M5E 真窗口清单。
