# PHASE-10-VERIFY-E8-M1:验证工具齐备(snapshot-a11y / capture --baseline / EI-05-06-07 / bench 裁定)

- 状态:已落地(2026-12-14)
- 依据:验收计划 §11 工具表(`forma snapshot-a11y` 需新建 / `forma capture --baseline` 部分 / `forma audit` 扩 EI-05/06/07 / bench 重裁走 ADR)+ §5 K 表 :147「EI-05/06/07 有实现或书面豁免」+ platform-design-languages §5.1 EI-05/06/07 + core-engine §7.3(@eN 语义快照)+ ADR-008/ADR-014(退出码派生映射范式)。
- 关联:PHASE-9-COMPONENTS-E5-M1(E5 组件层,本工具的验证对象之一);E6 关账备案(G4 像素基线留 E8)。

## 1. 交付物

| 交付物 | 说明 |
| :-- | :-- |
| `forma snapshot-a11y [--out F] [--expect F]` | 导出确定性 a11y 结构树 JSON(角色/名称/状态)+ sha256 摘要;`--expect` 与既有快照比对,结构漂移 exit 1 |
| `forma capture --baseline <dir> [--check]` | 渲染确定性演示场景,CPU 后端出 PNG+raw RGBA+meta.json(rgba_sha256);`--check` 精确哈希回放校验,漂移报 SSIM 诊断值并 exit 1 |
| `forma audit` 报告扩 EI-05/06/07 状态段 | `ErgonomicsReport.ei_status` 静态表:EI-05=implemented(证据引用),EI-06/07=exempted(书面豁免理由);进 `to_json` 与文本输出;violation 计数与 `--gate` 语义不变 |
| ADR-016 | bench `--gate` 预算重裁裁定:护栏常量不降、bench 维持不入 CI、未来方向=相对棘轮(bench-compare),绝对红线待专用测量机重估 |
| CI/gate 接线 | `snapshot-a11y --expect`(提交基线,全平台)+ `capture` 写读自洽(全平台)+ 基线文件入 `.forma/` |

## 2. 共享演示场景(crates/forma-cli/src/demo.rs)

两个工具共用同一确定性场景(320×240,与 audit 视口一致),保证结构快照与像素基线描述同一 UI:

- root `Generic` "demo-root" → header `Generic` "demo-header"(高 40)→ action `Button` "demo-action"(48×48,EI-01 合规)→ option `Checkbox` "demo-option"(24×24,states=CHECKED)→ field `TextInput` "demo-field"(120×32)→ list `List` "demo-list" + 3×`ListItem` "第 N 项"。
- 纯形状场景:**不渲染文本字形**(无字体参与)——像素只由布局矩形与纯色填充决定,跨平台确定性面最小化。
- 场景构建零随机、零时钟、零环境读取;同一二进制输入恒同一输出。

## 3. snapshot-a11y 设计

- 遍历 `engine.tree.children`(文档序)+ `engine.ax.entries`(role/name/states);**不含 rect/intent**(结构等价口径:计划 §3「角色/名称/状态」)。
- JSON 形状:`{"version":1,"scene":"forma-demo","node_count":N,"tree":{"role":"Generic","name":"demo-root","states":[],"children":[…]},"sha256":"…"}`;states 为激活位名数组(按位序 FOCUSED/DISABLED/CHECKED/EXPANDED/SELECTED/REQUIRED/READONLY/MULTISELECTABLE);sha256 = 规范 JSON(canonical,`serde_json::to_string`,字段序固定)除 sha256 字段外全文的 `forma_ax::journal::sha256_hex`。
- `--expect F`:读入既有快照,先比 sha256;不一致再走树找**首个差异路径**(如 `/tree/children[2]/name`)报告 expected/actual,exit `EXIT_RUNTIME=1`(ADR-014 派生映射:工具运行结果判负=运行时错误族,非 2/3/4)。
- 提交基线 `.forma/snapshot-a11y-baseline.json`;**结构不含浮点与布局**,跨架构逐字节稳定 → 进 gate.sh(本机 mac)与 ci.yml 三腿。

## 4. capture --baseline 设计

- `engine.backend = CpuBackend::new(w,h)`(同 mac/win32 example 范式)→ `tick` → `capture_rgba()` → `forma_render::encode_png`。
- 产物:`<dir>/forma-capture.png`(人工可查)+ `<dir>/forma-capture.rgba`(原始 RGBA,校验与 SSIM 输入,免 PNG 解码依赖)+ `<dir>/meta.json`(width/height/rgba_sha256/png_sha256/renderer:"cpu")。
- `--check`:重渲染 → rgba_sha256 精确比对;一致 PASS exit 0;不一致计算 **SSIM 诊断值**(亮度 0.299/0.587/0.114,8×8 不重叠窗,C1=(0.01·255)²,C2=(0.03·255)²,全窗均值;双常量窗恒 1.0)并 exit 1。**判定=精确一致**(渲染器确定,SSIM 只作漂移定位诊断,不作放宽阈值)。
- 基线**不提交**:跨架构像素等价未证(LLVM FMA 合并向量差异风险),诚实口径=CI 每腿「写→读」自洽(两次渲染互证确定性);跨端像素等价主张留待专用测量机/同构 runner 时再收(ADR-015/ADR-016 同源裁定)。

## 5. audit EI-05/06/07 状态段

`ErgonomicsReport` 增 `ei_status: Vec<EiStatus>`(静态表,编译期固定):

| 项 | 状态 | 依据(写入报告的 evidence) |
| :-- | :-- | :-- |
| EI-05 动效生理安全 | implemented | 引擎侧:reduced_motion 切换清空在途动效(engine.rs set_adaptive_environment/apply_environment_signal)、reduced_motion 下不登记入场过渡与滚动惯性(begin_enter_transition/begin_scroll_fling),测试 reduced_motion_skips_enter_and_fling;设计侧:MotionPhysicsTable::validate 强制 Effects 三档 ζ≥1.0(motion.rs validate 测试)+ reduced_motion 下 effective() 返回 None |
| EI-06 几何同心度+安全区 | exempted | 引擎无 corner_radius/safe_insets 几何字段(静态审计无从判定;MVP-2 路线 :505 同心圆角推导未落地),落地随几何字段引入 |
| EI-07 危险操作隔离 | exempted | 引擎无表单默认提交按钮概念(M5 :23 更正、AX-M15 :140),FORMA_EI07_DESTRUCTIVE_DEFAULT_ENTER 无从判定;运行期危险操作守卫已由 E-M6 落地 |

- 豁免**不计入** violations,不改 exit 语义与 `--gate` 判定(K10 自检门仍只看 EI-01 注入形态);`to_json` 增 `ei_status` 数组,CLI 文本输出逐行状态。

## 6. CI / gate.sh 接线

- gate.sh(11 步→12 步):g2 后插 `verification snapshot` = `snapshot-a11y --expect .forma/snapshot-a11y-baseline.json`。
- ci.yml gates 矩阵共享步(三腿同跑):同上 + `verification capture` = `capture --baseline "$RUNNER_TEMP/forma-capture" && capture --baseline "$RUNNER_TEMP/forma-capture" --check`。
- 本机 mac 不跑 capture --check 对提交基线(无提交基线);开发者本地可用 `capture --baseline /tmp/fb && capture --baseline /tmp/fb --check` 做回归自检。

## 7. 验证级别声明(不伪造)

- snapshot-a11y:结构确定性=本机实测;跨端结构等价=由「基线跨架构逐字节稳定」论证+CI 三腿实跑背书。
- capture:像素确定性=单机单进程内两次渲染互证;**跨架构像素等价未验证、未主张**;SSIM=诊断值非门槛。
- EI-05 的「有实现」由引擎/设计层既有测试背书(本轮不改引擎);EI-06/07 豁免为书面结论,不改行为。

## 8. 非目标

- 不改 bench 护栏常量与预算(ADR-016 只落裁定);不做深对账(§11 :305 留 E8+);不建 acceptance app(E9);不动端上 E2E harness。