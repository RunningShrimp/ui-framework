# Phase 2 · DLP-M1 设计语言包契约 + 首批两套皮肤

状态:实现完成(forma-design `dlp` 模块)。规范锚点:platform-dlp §3.3(五维可替换,皮肤维度)、§3.2(原语→视觉槽位)、EI-01(业务禁用硬编码色)/EI-04(环境降级)。

## 1. 动机与范围

语义原语层(P-M1)已给出"业务写什么";DLP 层给出"平台画成什么"。本里程碑只做**平台无关的视觉指令解析**:
把 `PrimitiveKind × VisualState × TriggerIntent` 解析为 `SlotDirective`(填充/前景/描边/圆角/内边距/焦点环),
把 `SurfaceRole × MaterialTier` 解析为 `MaterialSpec`。渲染、材质模糊、动效曲线仍留给 L1/EI 层,守住分层。

不在范围:字体文件与字形排布(L-M2/L-M4)、动效曲线采样(EI-M2)、DTCG 导入导出(DLP-M2)。

## 2. 数据模型

- `Colors`(10 语义色:background/surface/elevated/text/text_muted/accent/on_accent/danger/border/focus_ring,RGBA8);
- `SpacingScale`{xs,sm,md,lg}、`TypeScale`{body,title,caption,line_height_pct}、`Motion`{standard_ms,emphasized_ms};
- `Tokens` 为以上四组 + corner_radius/border_width/focus_ring_width 的聚合值;
- `VisualState`{Rest,Hover,Pressed,Disabled},`from_phase(ActionPhase, hovered)` 映射无头状态机相位;
- `SlotDirective{fill,foreground,border,radius,padding,focus_ring}`、`MaterialSpec{tier,color}`。

## 3. 契约

```rust
pub trait DesignLanguagePack {
    fn id(&self) -> &'static str;
    fn tokens(&self) -> Tokens;
    fn directive(&self, kind: PrimitiveKind, state: VisualState, intent: Option<TriggerIntent>) -> SlotDirective;
    fn material(&self, role: SurfaceRole, tier: MaterialTier) -> MaterialSpec;
}
```

- `id()` 返回 `&'static str`(皮肤句柄是静态字面量;与内核 §5.2 `DesignLanguagePack::id` 返回 String 的偏差在 DLP-M2 由注册表适配层处理)。
- `directive` 只读 Token;同输入必同输出(确定性,利于截图回归)。
- 禁用态由 `VisualState::Disabled` 显式表达,不允许调用方自行挑颜色(EI-01)。

## 4. 首批两套皮肤

| 皮肤 | 定位 | 差异 |
| --- | --- | --- |
| `dlp-default` | 中性浅色基准 | 14 号正文、140% 行高、md=12dp、圆角 8dp |
| `dlp-cjk` | 东亚排版 | 15 号正文、160% 行高、md=14dp、圆角 10dp、动效时长 +20ms |

两套皮肤共用色板;`CjkPack::directive` 复用默认解析后套尺寸面,避免视觉逻辑分叉。

## 5. 测试

6 个行为化测试:默认皮肤文字在 surface 上;destructive 用 danger 填充;禁用态压暗但保留不透明;CJK 字号/行高/间距均大于默认;材质档位透传;VisualState 相位映射。

## 6. 验收门禁

`cargo fmt --check` / `clippy -D warnings` / `cargo test --workspace` / kernel no_std;podman Linux rust:1.99-trixie 交叉验证。
