# E-M11 · 环境切换令牌重解析增量失效审计(结论:已满足,无代码改动)

审计日期:2026-12-10(Round 128,HEAD `458c449`)。审计动机:白板候选「环境切换后令牌/材质重解析的增量失效」——怀疑全量重建或漏失效。逐路径核对 `crates/forma-engine/src/engine.rs` 后,结论是**现有机制与回归测试已完整覆盖,无需新代码**;本文留档证据链,防止后续重复立项。

## 1. 三条增量路径逐项核对

| 路径 | 机制 | 证据 |
| --- | --- | --- |
| 排版轴(text_scale) | `LayoutInputs.text_scale_bits` 入指纹,变化才重排 | engine.rs `layout_inputs()`(≈L833);测试 `environment_without_text_scale_change_keeps_layout_fingerprint`(L5711)断言非排版轴不触发重排;`text_scale_relayouts_wrapped_text`(L5655)断言排版轴触发 |
| 令牌/颜色轴 | 场景每帧全量录制(P5 `record_scene`),提交层做逐项 Diff;令牌换色必然改场景项 → `scene_changed>0` → `submit_frame_damaged(damage)` 局部重绘 | engine.rs L2612-2626(`scene_changed`/`damage_between`);测试 `token_change_repaints_without_relayout`(L6063)断言「换令牌集 → `layout_passes==0` 且 `scene_changed>0`」 |
| 静止帧 | 场景全等则跳过后端提交,不浪费 | `static_frame_skips_relayout_and_backend_submit`(L4823) |

## 2. 辅证

- 令牌注入 `set_resolved_tokens`(L620)同步刷新焦点环/光标/选色三处直存色,无滞后窗口;
- 命中几何:`primary_pointer.min_hit_px()` 每次命中现读 `adaptive_env`(L922/L945),无缓存需失效;
- 材质:`surface_materials` 由 ax `set_adaptive_env` 按新档位重绑(E-M9 落地),对拍 `surface_materials_render_identically` 像素级锁定;
- 动效:切 `reduced_motion` 即清 `fades`/`scroll_inertia`(L773-775),`reduced_motion_skips_enter_and_fling` 回归。

## 3. 结论与后续

原候选「增量失效审计」**作废为已满足**(非缺陷)。残余缺口只剩「显存水位」(依赖未来 GPU 后端,继续顺延)。下一个真实里程碑候选:远端 CI(把双端门禁搬上 GitHub Actions,复用 `scripts/` 与 podman 命令)。
