# PHASE-5-SHELL E-M12e:窗口外观桥接同步(sync_window_chrome)

规范锚点:core-engine §5.2(OsShellBridge 契约,`sync_window_chrome(&WindowChromeSpec)`)。
前置:E-M12d 已在 `open()` 记录菜单根标签并随 attach 推送;本里程碑接通契约第四方法。

## 现状与缺口

- `WindowChromeSpec` 为占位(仅 `title`,规范 §5.2 窗口标题栏外观;完整字段——按钮样式/交通灯可见性/拖拽区——须先改规范)。
- `sync_window_chrome` 无调用方。

## 设计(最小接线)

1. `open()` 在 `shell.open(spec)` 成功后,若桥接在位,推一次 `sync_window_chrome(&WindowChromeSpec { title: spec.title })`——chrome 属于窗口本身,归属 open 时点(与 E-M12d 的 attach 时点不同:菜单栏是应用级,chrome 是窗口级)。
2. 无桥接零开销;桥接后置不追溯(与 E-M12d 一致)。
3. 占位语义下 open 时一次全量推送即契约完整(幂等);结构化 chrome 字段留待规范扩展后接续。

## 测试(行为化)

- `window_chrome_synced_to_bridge_on_open`:桥接在位 open(标题 X)→桥接收到 `title == "X"` 恰一次;
- `window_chrome_not_synced_without_bridge`:桥接后置 → chrome 为空(可与 E-M12d 菜单栏测试共用夹具断言)。

## 门禁

fmt + clippy + rehearse-ci.sh 全量 + podman Linux 全量,绿后提交。
