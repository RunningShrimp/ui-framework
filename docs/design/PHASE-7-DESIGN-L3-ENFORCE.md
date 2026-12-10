# PHASE-7-DESIGN-L3-ENFORCE · L3 高对比安全态零透明强制(§6.2 R-Ladder-M1 收口)

规范锚点:core-engine §6.2 Level 3 `HighContrastSafe`——零透明、零空间位移、强制 2px 描边;E-M8 已把 HighContrastPack 令牌与 `surface_border_width = 2` 接进解析路径。

## 1. 缺口

`resolve_tokens_from` 在 HighContrast 档直接采用 `HighContrastPack` 令牌,但没有强制每个角色的 alpha = 255;若某个第三方包令牌带半透明,`MaterialTier::HighContrast` 解析结果仍会把透明像素送进 L3 帧violating「零透明」。Solid 档只对三个表面角色强制不透明——那是「材质降级」语义,不是 L3 语义。

## 2. 设计

`resolution.rs` 新增单一出口:

- `enforce_level3(tokens: &mut ResolvedTokenSet) -> ResolvedTokenSet`(返回副本,入参未被借走后修改更利于链式调用):全部 `COLOR_ROLE_COUNT` 个角色 alpha 置 255;`surface_border_width = max(现值, 2)`。
- `resolve_tokens_from` 的 HighContrast 分支改为「取包令牌 → `enforce_level3`」,保证系统高对比调色板与第三方包令牌走同一条出口(参考实现同源,无旁路)。
- `ResolvedMaterial` 侧:`resolve_material` HighContrast 分支输出的 `color`/`border` 同样强制 alpha 255(纯色管线只有这一处材质出口)。

## 3. 测试

1. `level3_forces_opaque_on_every_role`:构造含 alpha=128 的全角色调色板 → enforce 后 10 角色全 255。
2. `level3_border_at_least_two`:border_width=0 输入 → 2;=3 输入 → 3(只抬不降)。
3. `high_contrast_resolution_is_opaque`:对全部 4 个官方包(Default/CJK/M3Expressive/HighContrast) × HighContrast 档,解析后 10 角色无一透明,材质 color/border 不透明。
4. `solid_keeps_non_surface_alpha`(防过收口:Solid 档非表面角色保留原 alpha)。

## 4. 非目标

绘制侧位移/模糊抑制(纯色管线无模糊,位移由布局侧决定,不属样式收口);wgpu 材质管线的半透明混合(GPU 后端里程碑);`glass_opacity`(仍属 E-M9 逐表面材质)。
