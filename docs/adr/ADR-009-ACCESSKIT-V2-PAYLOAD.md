# ADR-009:AccessKit TreeUpdate v2 线格式(语义载荷)

- 状态:Accepted(2026-12-11)
- 关联:E-M12o(v1 解码)、E-M12p(v2 编码/解码);规范锚点 platform-design-languages §5.2(桥接契约)、core-engine §4.1 P7。

## 背景

E-M12n/E-M12o 落地了 `push_accesskit_update` 的桥接队列与 macOS 侧 v1 载荷解码。v1 线格式只携带节点 id(`index<<32|generation`),不含任何语义。macOS 要把树更新映射成 NSAccessibility 元素(role/名称/状态),必须有节点级语义载荷,否则消费端无法建立无障碍元素树。

## 决策

1. 引入 v2 线格式,由内核 `TreeUpdate::encode_v2(&AccessibilityTree)` 产出:
   - 版本字节 `2`;头部与 v1 同构(changed 计数 u32、removed 计数 u32、focus 存在字节)。
   - 每个 changed 节点对后追加载荷:`role u8`(`Role as u8`,消费端越界即拒)+ `name len u16 LE + utf8 字节` + `states u16 LE`(AxStates 位)+ `intent u8`(ActionIntent)。
   - removed 与 focus 节点仍为纯节点对(注销/焦点无语义载荷)。
2. v1 `encode()` 保留且继续是 shell/runtime 现行默认;v2 仅供桥接消费端(当前 macOS `decode_tree_update_v2`)显式升级使用,encode_v2 签名收 `&AccessibilityTree` 以同模块直读 entries 镜像(规避红线 4 的借用返回)。
3. 解码端纪律不变(沿 E-M12o):版本字节不符、长度截断、role/name/utf8/states/intent 任一非法、尾部多余字节 → 整体拒绝(`None`),无部分应用;坏载荷保留上一次好状态。

## 后果

- macOS NSAccessibility 元素映射(E-M12q 起)具备完整输入。
- name 走 len+utf8,允许任意 Unicode;len u16 上限 65535 字节,超长名应在内核 `register` 层截断(现契约未截断,消费端越界即拒,不静默截断)。
- 后续若追加字段(如 rect),升 v3 走新 ADR;v2 布局冻结。
