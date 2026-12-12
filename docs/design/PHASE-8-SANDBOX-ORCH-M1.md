# PHASE-8 · Microsandbox 沙箱编排 M1(crates/forma-harness/src/sandbox.rs)

规范出处:`docs/architecture/ai-native.md` §4 隔离执行;coverage-audit 剩余缺口③。

## 1. 缺口
worktree.rs 只解决文件级隔离(WorktreePool 池化 git worktree);进程级隔离(命令在
一次性沙箱容器内执行)尚未编排。真 microsandbox 二进制依赖外部环境,M1 以
**注入 Runner** 抽象编排协议,测试零依赖真实沙箱;后续接入真实后端只需换 Runner。

## 2. 设计
- `pub type SandboxRunner<'a> = dyn Fn(&str, &[&str], &Path) -> Result<SandboxOutcome, String>`,
  参数 (image, argv, workdir);Runner 拥有真实执行(真 microsandbox 或测试桩)。
- `pub struct SandboxOutcome { pub exit_code: i32, pub stdout: String, pub stderr: String }`。
- `pub struct SandboxSpec { pub image: String, pub argv: Vec<String>, pub workdir: PathBuf }`
  (Validate 校验:image 非空、argv 非空)。
- `pub struct SandboxOrchestrator`:
  - `new(runner: Rc<SandboxRunner>)` —— 单线程 harness,Rc 而非 Arc(Flat Rust,无内部锁)。
  - `run(&self, spec: &SandboxSpec) -> Result<SandboxOutcome, FormaError>`:spec 校验 →
    调 runner(image, argv-as-str-slice, workdir) → 非 0 退出码不视为 Err(退出码是结果,
    启动失败才是 Err),由调用方按输出判读。
- `pub fn default_runner() -> Rc<SandboxRunner>`:`microsandbox run --rm -w <workdir>
  <image> -- <argv...>`,二进制缺失返回 Err(如实失败,不伪造成功)。
- 错误统一 `forma_kernel::FormaError`;无 unsafe、无 unwrap/expect。

## 3. 不做(M1 边界)
不做容器生命周期管理/资源限额/网络策略;不做并发池(与 WorktreePool 编排组合属 M2)。

## 4. 验证
stub Runner 3 测试:启动失败透传 Err、非 0 退出如实回传 Outcome、argv/workdir 原样
注入(default_runner 走 fake PATH 验 spawn 命令行拼装,不真跑容器)。
