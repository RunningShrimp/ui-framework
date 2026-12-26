# 对拍 M5 · 焦点环像素契约

## 目标

证明「焦点状态 → 焦点环」在双前端渲染面上一致:同一棵树、同一焦点节点,
Forma-TS(QuickJS)与 Forma-Rust(DSL)的 P5 场景输出逐字节相等,
且焦点环颜色像素数一致。

## 口径

- 引擎 `focus_ring_color` 是唯一来源,两端共用同一
  `collect_scene` 生成器,不各自实现。更正留痕(2026-12-10,E-M8):原文
  「默认 ink `[24,24,27,255]`」只在没有注入令牌集时成立;两个前端挂载时都注入
  `DefaultPack` 基线令牌集,此后焦点环按 EI-04 取色(与节点底色对比度达标的候选里优先
  `focus_ring` 令牌,强调色按钮上回退为 `on_accent` 即白色),两张证据图已随之重新生成;
- 测试固定 120×40 按钮 + 顶部左对齐标签,焦点设为按钮,`render`/`tick` 后比对:
  1. 两端 `focus_ring_color` 像素数相等且 > 0;
  2. 两端像素缓冲 `first_diff == None`(逐字节一致);
- 产物落盘 `crates/forma-parity/target/parity-m5/{ts,rs}.png` 供人工查看。

## 范围外

- 焦点环圆角/双层(inflate)样式:当前为 2px 直角边框,样式演进另立里程碑;
- 平台层系统焦点环(Cocoa firstResponder 系统绘制)不参与像素对拍。
