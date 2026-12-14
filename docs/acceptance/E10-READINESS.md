<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->

# E10 资源就绪矩阵（2026-12-14 实测）

- 状态：就绪矩阵，**非关账**——验收计划 :205（E10）翻 ✅ 需 §10 全项确认；本文档仅固化本地可验证腿的证据与用户待办清单。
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

## 2. §10 缺失材料逐项（用户裁决项）

| §10 项 | 现状 | 需要用户做的事 |
| :-- | :-- | :-- |
| 1. 8 端最低系统版本确认（§1.1 假设） | 假设未裁决 | 逐端确认最低 OS 版本（iOS 27 / Android 15 / HarmonyOS 7 / 等） |
| 2. 真机/模拟器 CI 预算 | 本地模拟器腿已就绪（§1）；CI runner（GitHub-hosted 3 OS + 端上自托管）未配置 | 决定 CI 托管方案与预算；折叠屏/真机设备采购 |
| 3. 商店账号与签名证书（Apple/Google/华为） | 无 | 注册开发者账号 + 签名证书（含华为实名认证） |
| 4. 移动端包体与冷启动基线（<15 MB/<400 ms） | 假设未裁决 | 确认或修订指标 |
| 5. 品牌策略是否参与验收 | 假设仅开关 | 确认 native-first 口径 |
| 6. 设计语言走查签字方 | 未指定 | 指定内部/第三方 |
| 7. 审计合规基线（等保/保留期/国密） | 未裁决 | 确认等保级别与保留期 |
| 8. Agent 工具面生产允许范围 | 未裁决 | 确认生产环境工具白名单 |

## 3. 关账条件（:205 翻 ✅ 的充分口径）

§1 八腿全部 ✅（**当前 8/8 模拟器腿就绪**）**且** §2 八项全部获得用户裁决/资源。
在此之前 E10 保持 ⚠️ 待确认；本矩阵随证据更新重写。