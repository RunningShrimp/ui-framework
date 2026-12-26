# PHASE-5-SHELL · E-M12m 菜单命令树 M2 与 macOS NSMenu 实装

## 1. 背景
内核 `CommandTree` 为 M1 占位(仅 `root_label`);规范(platform-design-languages §3.4)要求 macOS 把
`CommandSurface` 映射到屏幕顶部 `NSMenu`。本里程碑把命令树落成完整模型并在 macOS 桥接实装
菜单结构同步(标签/可用态/快捷键)。

## 2. 设计
### 2.1 内核模型(extension.rs)
```rust
pub struct CommandTree { pub root_label: String, pub items: Vec<CommandItem> }
pub struct CommandItem {
    pub id: String,               // 稳定动作 id(回调分发用)
    pub label: String,
    pub enabled: bool,
    pub shortcut: Option<String>, // "Cmd+Q" 形式;平台侧解析
    pub children: Vec<CommandItem>, // 子菜单
}
```
纯数据、无借用生命周期(红线 4)。深嵌套用 `MAX_MENU_DEPTH = 8` 守护(平台侧截断)。

### 2.2 forma-shell
- `ShellRuntime::set_menu_tree(tree: CommandTree)`:记录完整树;窗口打开/桥接挂载时
  `sync_global_menu_bar(&tree)`。保留 `menu_root_label` 路径:仅设置标题时构造零 items 树。

### 2.3 macOS 桥接与 ffi
- `MacShellBridge` 加 `menu_requests: Mutex<Vec<CommandTree>>`;`sync_global_menu_bar` 入队;
  `drain_into` 主线程消费 → `surface.apply_menu(tree)` → `ffi::build_menu(mtm, tree)`。
- `build_menu`:NSMenu(root 标题)+ 递归 NSMenuItem;`enabled` → setEnabled;
  `shortcut` "Cmd+X" → keyEquivalent = X、ModifierFlagCommand(目前仅支持 Cmd 前缀)。
- **动作分发不在本里程碑**:NSMenuItem 的 target/selector 需要自定义 ObjC 类(下一里程碑
  E-M12n,含命令事件上行队列)。菜单结构、标签、可用态、快捷键先真实同步。

### 2.4 测试
- 内核:CommandItem 构造冒烟(树形 + shortcut)。
- forma-shell:set_menu_tree 后桥接收到的树含 items;仅 label 时 items 为空。
- mac 桥接:队列 FIFO;非主线程 defer 不消费。

## 3. 验收
- 全 workspace 门禁(fmt/clippy/test)+ podman Linux + no_std 绿。
