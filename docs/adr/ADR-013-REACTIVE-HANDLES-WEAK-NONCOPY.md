# ADR-013: 响应式句柄 Clone 非 Copy 豁免(红线 4 作用域收窄)

状态:已采纳(2026-12-13) · 关联:AGENTS.md 红线 4、ADR-001(Flat Rust API)、PHASE-0-KERNEL-M1 详设 §3.1、评审 ui-framework-REVIEW-2026-12-13 §3 B-3

## 背景

红线 4(Flat Rust API)规定公共句柄一律 `Copy` 代际句柄(NodeId)。响应式图对外的 `Signal<T>` / `Memo<T>` / `Effect`(`crates/forma-kernel/src/reactive.rs:588-592,661,705`)内部持 `alloc::rc::Weak<GraphCore>` + 代际键 `Rid`,`Owner`(`reactive.rs:728`)持 `Rc<OwnerCell>`——四者均为 `Clone` 非 `Copy`。PHASE-0 详设 §3.1(对外只暴露类型化句柄)是有意选择,但从未落 ADR,构成规范与实现的无痕偏离(评审 B-3)。

## 决策

**红线 4 的 `Copy` 代际句柄要求,作用域收窄为场景/渲染树句柄 `NodeId`**;响应式句柄 `Signal<T>` / `Memo<T>` / `Effect` / `Owner` 是**生命周期受管句柄**,按本 ADR 豁免 `Copy` 要求,契约保持 `Clone`。

理由:

1. `NodeId` 是跨帧稳定、按值传递、无释放语义的 SSOT 键,`Copy` 是其可用性根基;响应式句柄则携带 `Weak` 保活语义——句柄不延长图寿命,`Owner::dispose()` 后旧句柄一律 `Err(Disposed)` 熔断,这是显式的生命周期契约而非代际键可表达的关系。
2. `Weak` 非 `Copy` 是断环(父句柄不阻止子图回收)与 dispose 语义的实现载体;改造成 `Copy` 代际键需要全局句柄注册表与查表开销,并引入跨 session 泄漏面,收益为零。
3. 值读写全部经图(`graph.get/set(signal, …)`),句柄只是键——红线 4 反对的「借用/生命周期泄漏」在响应式 API 面不存在(全部 owned 返回)。

## 放弃方案

- Arc 全局注册表 + 代际 `Copy` 句柄:引入进程级共享状态与原子开销,且仍无法表达 dispose 级联;否决。
- 裸指针 + unsafe 句柄:违反红线 3(no unsafe),否决。

## 后果

- `AGENTS.md` 红线 4 措辞同步收窄:「场景/渲染树公共句柄一律 `Copy` 代际句柄(NodeId);响应式句柄按 ADR-013 豁免(Clone 非 Copy)」。
- `Signal` / `Memo` / `Effect` / `Owner` 的 doc 注释标注本 ADR 出处(后续批次补,不属批次0 代码改动)。
- 未来若引入跨线程响应式(`Send`/`Sync` 句柄),须另立 ADR 重新裁决句柄形态;本 ADR 只裁决单线程 `Rc`/`Weak` 现状。
