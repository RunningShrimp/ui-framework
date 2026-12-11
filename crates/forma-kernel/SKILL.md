# forma-kernel

## When to use
写内核代码或改护栏常量时,先读本卡对齐冻结语义。

## Contract
- 红线:零外部依赖(仅 core+alloc;std 仅 panic 隔离);不依赖 sibling crate;
  `unsafe_code=deny`;库代码禁 `unwrap/expect`;错误统一 `forma_kernel::FormaError`。
- 常量是护栏不是配置(改前先改规范并走 ADR):
  `MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`。
- 帧循环不变量:菱形依赖仅算一次,单帧重入 ≤64,闭环写入熔断 `ReactiveCycleDetected`。

## Commands
- 构建:`cargo build -p forma-kernel --no-default-features`(no_std 线)
- LOC 预算(≤15000):`find crates/forma-kernel -name '*.rs' | xargs wc -l`
- 测试:`cargo test -p forma-kernel`
