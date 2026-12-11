# GPU M5E:真窗口人工验证清单(ADR-011)

## 1. 目标与范围
M5 链路(open→金属层挂载→attach→present→CPU 回退)已由测试覆盖到可注入边界;
本清单给出**真机人工验证步骤**——自动化测不了的部分:真实合成器合成、Metal
调试器可见性、真机故障注入回退。

## 2. 启动命令
```sh
cargo run -p forma-shell-native-macos --example window -- --gpu
# 等价:FORMA_GPU=1 cargo run -p forma-shell-native-macos --example window
```
预期 stdout:
- `FORMA_GPU=1:窗口将挂 CAMetalLayer,GPU attach 结果见下行`
- `gpu_attach_windows=1`(窗口在位且金属层已挂)
窗口 30 秒自动退出;`FORMA_SNAPSHOT=1` 时首帧落 `target/native-window-frame.png`。

## 3. 验证项
| # | 项 | 操作 | 通过标准 |
|---|---|---|---|
| 1 | 金属层在位 | `--gpu` 启动 | stdout `gpu_attach_windows=1`;默认(无旗标)为 `0` |
| 2 | GPU 上屏 | Xcode → Debug → Capture GPU Trace 抓 1 帧 | 存在 vello 渲染通道;CPU 回退时无此通道 |
| 3 | 像素一致 | `FORMA_GPU=1 FORMA_SNAPSHOT=1` 与无旗标各存一帧 | 窗口内容目视一致(vello 与 vello_cpu 同场景图语义;不承诺逐字节) |
| 4 | 交互 | 窗口内点击按钮、Tab | 与 CPU 模式行为一致 |
| 5 | 回退 | 临时把 `gpu_window.rs` `present_bitmap` 改返 Err 后 `--gpu` 启动 | stdout 正常、窗口正常显示(CPU 位图通路),不 panic |
| 6 | headless 冒烟 | `cargo test -p forma-render --features gpu` | 27/27(无 GPU 环境探针如实 false) |

## 4. 记录
- 验证人/日期:____
- 结果:____(附截图或 trace 文件路径)

## 5. 非目标
GPU damage 增量(vello 场景按脏区裁剪)与显存水位统计留 M6;Win32/DX12 后端不在
本清单范围。
