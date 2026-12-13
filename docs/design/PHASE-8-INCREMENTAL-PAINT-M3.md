# PHASE-8 · 批次5 增量绘制 M-10(M1)详设

> 评审来源:`ui-framework-REVIEW-2026-12-13.md` M-10「增量渲染无消费者」。SDD 先行:本文是唯一实现依据;实现落地前先过本节裁决。

## 1. 缺口(评审原文事实)

- `DirtyFlags::needs_layout / needs_repaint / SUBTREE_DIRTY`(forma-kernel dirty.rs:23-97)上行传播(tree.rs:249-263)后引擎零消费;
- P5 场景录制 `record_scene`(engine.rs:2092)在帧路径(engine.rs:2665)**每帧无条件全树遍历**,干净帧也付全量录制成本;
- 既有帧间机制只到「录制后逐项比较」:R-M3 `scene_changed`/`damage_between`(:129/:244)只省**后端提交**(:2682-2688),省不掉**录制本身**;
- `RepaintBoundary` 分层复用(core-engine §:316)零实装。

## 2. 设计

### 2.1 范围裁决(M1)

- **做**:帧粒度场景复用——干净帧(场景输入指纹全等)直接复用 `prev_scene`,跳过全树 `collect_scene`;`TickReport` 新增 `scene_reused: bool` 遥测。
- **不做(M2,记录不动工)**:`RepaintBoundary` Scene 片段缓存与分层重录(P5 全文),离屏纹理合成——需先有分层渲染数据结构,风险与收益单独评审。

### 2.2 场景输入指纹(scene fingerprint)

复用当且仅当以下全等/全真(任一不满足→全量录制):

1. `tree.scene_epoch()` 与上一录制帧相等——kernel `Tree` 新增树级 `scene_epoch: u64`,在全部 7 个突变入口自增:`create_node / insert_child / detach / remove_subtree / propagate_dirty / set_flags / clear_flags`(tree.rs:85-278);公开只读 `pub fn scene_epoch(&self) -> u64`。kernel 零依赖不变(纯 u64 字段);
2. 本帧 `relayout == false`(engine.rs:2589 已有判定);
3. `self.fades.is_empty()`——入场过渡每 tick 改 alpha/offset,属于可见变化;
4. viewport 尺寸与上一录制帧相等(set_viewport 路径);
5. 非首帧(`frame > 0`,R-M5 首帧整帧语义不变)。

glyphs 由文本+布局派生,输入指纹不变则 glyph 不变(黄金等价测试兜底)。

### 2.3 数据流

- engine 新字段 `scene_inputs: Option<SceneInputs>`(`{ tree_epoch: u64, viewport: Size<f32> }`):每次全量录制成功后写入;
- P5 分支:`scene_inputs 与现值全等 && relayout==false && fades 空` → 构造 `RecordedSceneFrame { frame_index: self.frame, items: prev_scene.clone() }`(items 语义与前帧全等,黄金测试保证);否则走原 `record_scene` 并更新 `scene_inputs`;
- 后端提交逻辑(:2682-2688)不动——复用帧 `scene_changed` 恒为 0,天然走 skip 分支;
- `TickReport.scene_reused` 填充;`scene_items` 取复用 items 长度,口径不变。

### 2.4 规范对齐

- P5(:270)「未脏层零拷贝复用上一帧 Scene 片段」:M1 以整帧为最小复用单位,是 P5 的保守子集;逐层复用属 M2;
- 不新增规范常量,不走 ADR;kernel 公共 API 新增按 §4 附出处注释(core-engine §4.3 P5)。

## 3. 测试计划(TDD,forma-engine `#[cfg(test)]`)

| 行为化命名 | 断言 | 基线 |
| --- | --- | --- |
| `clean_tree_reuses_previous_scene_without_rerecording` | 同树连 tick 两次,第 2 帧 `scene_reused==true` 且 `scene_items` 与第 1 帧相等 | 编译红(TickReport 无 scene_reused 字段) |
| `dirty_mark_forces_full_scene_rerecord` | 第 2 帧前 `propagate_dirty(NEEDS_REPAINT)` → `scene_reused==false` | 编译红 |
| `viewport_resize_forces_full_scene_rerecord` | `set_viewport` 后 tick → `scene_reused==false` | 编译红 |
| `reused_scene_equals_fully_recorded_scene` | 复用帧 items 与随后手动 `record_scene` 结果逐项相等(黄金等价) | 编译红 |

kernel 侧:`tree_scene_epoch_bumps_on_every_mutation_entry`(7 入口逐一断言 epoch 递增,lib.rs 测试)。

## 4. 验证口径

1. `cargo test -p forma-kernel --lib` + `cargo test -p forma-engine --lib` 先绿;
2. mac 八门:fmt --check / clippy --workspace --all-targets --all-features -D warnings / test --workspace / arch-lint / agents --check / check;
3. podman rust:1.99-trixie 双挂载 `bash -c` 全量(b4 脚本同款,改名 b5);
4. e2e 自证:干净帧 telemetry `scene_reused=true` + 黄金等价,在测试内闭环(无新增 CLI 面)。

## 5. 非目标

- RepaintBoundary 分层缓存/离屏纹理(M2);滚动偏移参与指纹(M1 中滚动走 fades 同层的每帧变化,复用条件天然排除——滚动表变化必伴随 dirty 标记,若实测存在不改 dirty 的滚动入口,在 M2 指纹中补滚动版本号)。
## 6. 修订记录(M1 实现期,2026-12-13)

- §2.3/§5 的事件式指纹判定(「滚动表变化必伴随 dirty 标记」)**作废留痕**:绿翻转实跑 3 个既有测试红(`damaged_submit_receives_change_region` 直写 `engine.colors`、`damage_covers_old_and_new_bounds_on_scroll` 直写 `engine.scroll`、`token_change_repaints_without_relayout` 走 `set_resolved_tokens`)——公开表直写绕过任何事件计数,且滚动/颜色/令牌变化不触发 dirty 上行,干净帧被误复用。
- 落地口径改为**状态式指纹**:`SceneFingerprint { digest: u64, tokens: Option<ResolvedTokenSet> }`;`scene_input_digest()` 以 FNV-1a 按序混入 `tree.scene_epoch()`、视口宽高、`ax.focus`、caret/selection/focus-ring 三色、滚动表、colors 表、caret/selection 矩形表、surface_roles、surface_materials、leaf_texts(逐字节);复用条件 = 帧序 >0 ∧ 无重排 ∧ fades 空 ∧ 指纹相等。构建成本 O(表项数+文本字节),远小于全树录制;kernel `scene_epoch`(7 突变入口 bump)仍是 digest 首项,保证拓扑/脏标记变化必破指纹。
- 测试面不变(§3 五测试全绿);另 3 个既有测试由指纹修复,workspace 1247 passed(+5)。
