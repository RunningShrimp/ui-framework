# PHASE-5-SHELL E-M12f:合成器背景挂接(attach_compositor_backdrop)

规范锚点:core-engine §5.2(OsShellBridge 契约,`attach_compositor_backdrop(region: Rect, radius: f32, material: NativeBackdrop) -> bool`;平台不支持返回 `false` 即自适应降级)。
前置:E-M12d/e 已建立"运行时记录意图 → 桥接在位即推送"模式;本里程碑接通契约第五方法。

## 现状与缺口

- 内核 `ResolvedMaterial` 只有实色/描边,无 NativeBackdrop 词汇——节点级背景材质意图尚未建模;自适应环境(AX-M17)持有 `glass_opacity` 但无平台材质映射。
- `attach_compositor_backdrop` 无调用方。

## 设计(最小接线)

1. `ShellRuntime` 增 `pending_backdrop: Option<(Rect, f32, NativeBackdrop)>`,公开 `set_compositor_backdrop(region, radius, material) -> bool`:
   - 桥接在位 → 立即 `attach_compositor_backdrop`,透传其返回值(`true` 挂接成功 / `false` 平台降级);
   - 无桥接 → 记录意图,返回 `false`(当前未挂接)。
2. `set_bridge()` 时若有挂起意图补推一次(幂等;平台重入可接受)。
3. 平台侧(Windows Mica/Acrylic 实装)与引擎侧材质→NativeBackdrop 映射属后续里程碑;本里程碑只通管线与降级语义。

## 测试(行为化)

- `compositor_backdrop_attached_with_args_when_bridge_present`:set+桥接 → 收到 (region,radius,material) 恰一次,返回 `true`;
- `compositor_backdrop_returns_false_without_bridge`:无桥接 set → 返回 `false`,桥接无调用;
- `compositor_backdrop_flushed_on_late_bridge`:先 set 后 set_bridge → 挂起意图补推恰一次。

## 门禁

fmt + clippy + rehearse-ci.sh 全量 + podman Linux 全量,绿后提交。
