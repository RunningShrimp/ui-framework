# PHASE-5-SHELL E-M12d:全局菜单栏桥接同步(sync_global_menu_bar)

规范锚点:core-engine §5.2(OsShellBridge 契约,`sync_global_menu_bar(&CommandTree)`)。
前置:E-M12b/c 已落 `ShellRuntime.bridge` 推送管线;本里程碑接通契约第三个方法。

## 现状与缺口

- `CommandTree` 为 M1 占位(仅 `root_label`,规范 §5.2 全局菜单首项);引擎侧尚无命令表模型,菜单项结构化建模留待后续里程碑。
- `sync_global_menu_bar` 无调用方。

## 设计(最小接线)

1. `ShellRuntime` 增 `menu_root_label: Option<String>`:`open()` 时取 `WindowSpec.title` 记录(macOS 全局菜单栏首项 = 应用名,窗口标题即当前唯一可靠来源)。
2. `attach()` 成功后,若桥接在位且标签已记录,推一次 `sync_global_menu_bar(&CommandTree { root_label })`;无桥接/未 open 过则跳过,零开销。
3. `CommandTree` 结构化扩展(子菜单/快捷键)须先改内核规范再动代码,不在本里程碑;占位语义下 attach 时一次全量推送即契约完整(幂等,平台侧可重复应用)。

## 测试(行为化)

- `menu_bar_synced_to_bridge_on_attach`:open(标题 X)+attach(桥接在位)→桥接收到 `root_label == "X"` 恰一次;
- `menu_bar_not_synced_without_bridge`:桥接后置(set_bridge 在 attach 之后)不追溯推送,updates/menus 为空——后置桥接的菜单同步归入后续窗口生命周期事件,不在本里程碑。

## 门禁

fmt + clippy(-D warnings)+ rehearse-ci.sh 全量 + podman Linux 全量,绿后提交。
