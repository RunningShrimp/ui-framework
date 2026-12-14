<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->

# E10 资源就绪矩阵（2026-12-14 实测）

- 状态：**已关账（2026-12-14，模拟器级验收就绪口径）**——§1 八腿 8/8 就绪 + §2 八项对话框逐项裁决；验收计划 :205 已翻 ✅。资源暂缓项（商店账号/真机签名/真机 CI）见 §2，进入上架阶段时重开取证。
- 关联：验收计划 §1 八端清单、§10 缺失材料与假设、E3/E4 交付的壳层与运行级 E2E。

## 1. 八腿运行资源现状（全部本地实测）

| 腿 | 资源 | 实测证据（2026-12-14） | 状态 |
| :-- | :-- | :-- | :-- |
| macOS | 本机（Apple Silicon，TCC 已授权：辅助功能/屏幕录制） | Xcode 27.2 (27B52) + iOS SDK；E4 macOS 运行级 E2E PASS | ✅ 就绪 |
| iOS | Simulator | iPhone 18 Pro (443D6815) **Booted** + iOS 27.2 runtime (24B8117)；截屏 /tmp/ios_sim_ready.png sha256=4a71e34f…4fc9c；`aarch64-apple-ios` target 已装（E3 类型级 PASS） | ✅ 模拟器就绪（真机/签名待用户） |
| Android | AVD + NDK | AVD pixel7_api35（android-35 arm64-v8a）+ NDK 27.2.12479018；E4 运行级 E2E PASS（真实输入 source=Human） | ✅ 模拟器就绪（真机/签名待用户） |
| 鸿蒙移动 | DevEco 模拟器 | DevEco 26.0.1 + Mate 90 Pro 实例（HarmonyOS 7.0.0.130，免登录）；启动/触控/截屏取证 PASS | ✅ 模拟器就绪（真机/签名待用户） |
| 鸿蒙 PC | DevEco 模拟器（2in1 形态） | MateBook Pro 实例启动 PASS：`Emulator -start 'MateBook Pro'`，hdc 127.0.0.1:5555 在线，屏幕 3120×2080（2in1 3:2 形态），snapshot_display 截屏 /tmp/hm_pc_ready.jpeg sha256=55313185…c28b4d；`aarch64-unknown-linux-ohos` target 已装（E3 类型级 PASS） | ✅ 模拟器就绪（真机/签名待用户） |
| Windows | Parallels VM | Windows 11 ARM64 + VS Build Tools 2022（x64/aarch64 link）+ rust stable 1.100.1；E4 Win32 x64 运行级 E2E PASS | ✅ VM 就绪（真机/签名待用户） |
| Linux | 容器 | podman rust:1.99-trixie (1.6 GB)；E3 cross-check 31 slots×5 线 EXIT=0 | ✅ 就绪 |
| Web | wasm 工具链 + 浏览器 | `wasm32-unknown-unknown` target 已装；CI no_std/wasm 线绿；Web E2E 走 CDP（计划 :304） | ✅ 就绪 |

## 2. §10 缺失材料逐项（已全部裁决 · 2026-12-14 ask_user 对话框）

| §10 项 | 裁决（2026-12-14 对话框，用户逐项作答） |
| :-- | :-- |
| 1. 8 端最低系统版本确认 | ✅ 按 §1.1 假设确认（macOS 27 / Windows 11 24H2 / Ubuntu 24.04·GNOME 46 / 鸿蒙 7 / iOS 27 / Android 15 / Web=三浏览器现行版） |
| 2. 真机/模拟器 CI 预算 | ✅ 以本地模拟器取证为准；CI 维持 GitHub-hosted 3 OS（零新增预算）；真机/折叠屏采购暂缓 |
| 3. 商店账号与签名证书 | ✅ 暂缓——验收以模拟器级关账；上架与真机签名归后续阶段 |
| 4. 移动端包体与冷启动基线 | ✅ 按假设确认：<15 MB / <400 ms |
| 5. 品牌策略是否参与验收 | ✅ 确认 native-first；品牌仅开关验证 |
| 6. 设计语言走查签字方 | ✅ 用户本人兼任五角色（signoff 模板保留角色栏） |
| 7. 审计合规基线 | ✅ 不涉及（用户裁定） |
| 8. Agent 工具面生产允许范围 | ✅ 只读 + 受控审计：生产仅 ReadOnly profile + 审计导出；Sandbox/破坏性工具限验收环境 |

## 3. 关账条件（:205 翻 ✅ 的充分口径）

§1 八腿全部 ✅ **且** §2 八项全部获得用户裁决——**两者均已满足（2026-12-14）**：§1 8/8 模拟器腿当日实测就绪，§2 八项经 ask_user 对话框逐项裁决并落盘（本文件 §2 与验收计划 §10 同步注记，E10 行翻 ✅）。
边界如实备案：本关账为**模拟器级验收就绪**口径；商店上架、真机签名、真机 CI 属资源暂缓项（§2 第 2/3 项），进入上架阶段时按届时资源重开取证。