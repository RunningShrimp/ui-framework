//! Microsandbox 沙箱编排(ai-native §4;PHASE-8-SANDBOX-ORCH-M1)。
//!
//! M1 只编排协议:命令经注入的 [`SandboxRunner`] 在一次性沙箱内执行,
//! 真 microsandbox 后端由 [`default_runner`] 提供,测试用注入桩,零外部依赖。

use std::path::{Path, PathBuf};

use forma_kernel::FormaError;

/// 沙箱执行结果:非 0 退出码是结果不是错误,由调用方判读。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOutcome {
    /// 进程退出码。
    pub exit_code: i32,
    /// 标准输出(原样透传,不截断)。
    pub stdout: String,
    /// 标准错误(原样透传)。
    pub stderr: String,
}

/// 沙箱执行注入点:(image, argv, workdir) -> 结果;启动失败返回 Err。
pub type SandboxRunner<'a> =
    Box<dyn Fn(&str, &[&str], &Path) -> Result<SandboxOutcome, String> + 'a>;

/// 一次沙箱执行请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSpec {
    /// 容器镜像(如 `docker.io/library/rust:1.99-trixie`)。
    pub image: String,
    /// 待执行命令(argv,不含沙箱本体)。
    pub argv: Vec<String>,
    /// 容器内工作目录(宿主侧挂载点由 Runner 决定)。
    pub workdir: PathBuf,
    /// 资源与隔离策略;缺省逐字节保持历史调用形态(M-14)。
    pub policy: SandboxPolicy,
}

impl SandboxSpec {
    /// 校验:image 与 argv 均非空。
    ///
    /// # Errors
    /// image/argv 为空时返回 [`FormaError`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        if self.image.trim().is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: "sandbox image must be non-empty".into(),
            });
        }
        if self.argv.is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: "sandbox argv must be non-empty".into(),
            });
        }
        Ok(())
    }
}

/// 单个卷挂载:宿主路径 source → 容器路径 dest。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeMount {
    /// 宿主侧源路径(原样透传给沙箱 CLI)。
    pub source: String,
    /// 容器侧目标路径。
    pub dest: String,
    /// true 时以只读挂载。
    pub read_only: bool,
}

/// 沙箱资源与隔离策略(M-14):缺省值逐字节等于历史 default_runner 调用形态。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SandboxPolicy {
    /// 断网隔离(编译为 --no-net)。
    pub network_isolated: bool,
    /// 内存上限(MiB,编译为 -m <N>M)。
    pub memory_limit_mb: Option<u32>,
    /// 最长运行时长(秒,编译为 --max-duration <n>s)。
    pub max_duration_secs: Option<u64>,
    /// 卷挂载清单(按声明顺序编译为 -v SRC:DEST[:ro])。
    pub volumes: Vec<VolumeMount>,
}

/// 把策略编译为沙箱 CLI argv。旗标顺序固定:network → memory → duration →
/// volumes;缺省策略输出与历史 default_runner 调用逐字节一致。纯函数便于
/// 静态审计与测试(M-14:沙箱命令面确定性收敛)。
#[must_use]
pub fn sandbox_argv(
    policy: &SandboxPolicy,
    workdir: &Path,
    image: &str,
    argv: &[&str],
) -> Vec<String> {
    let mut out = vec!["run".to_string(), "--rm".to_string()];
    if policy.network_isolated {
        out.push("--no-net".to_string());
    }
    if let Some(mb) = policy.memory_limit_mb {
        out.push("-m".to_string());
        out.push(format!("{mb}M"));
    }
    if let Some(secs) = policy.max_duration_secs {
        out.push("--max-duration".to_string());
        out.push(format!("{secs}s"));
    }
    for v in &policy.volumes {
        out.push("-v".to_string());
        let ro = if v.read_only { ":ro" } else { "" };
        out.push(format!("{}:{}{}", v.source, v.dest, ro));
    }
    out.push("-w".to_string());
    out.push(workdir.to_string_lossy().into_owned());
    out.push(image.to_string());
    out.push("--".to_string());
    out.extend(argv.iter().map(ToString::to_string));
    out
}

/// 沙箱编排器:持有注入 Runner(Box<dyn Fn>,单线程、无内部锁)。
pub struct SandboxOrchestrator {
    runner: SandboxRunner<'static>,
}

impl SandboxOrchestrator {
    /// 以注入 Runner 构造。
    pub fn new(runner: SandboxRunner<'static>) -> Self {
        Self { runner }
    }

    /// 执行一次沙箱命令。启动失败透传 [`FormaError`];非 0 退出码如实回传 Outcome。
    ///
    /// # Errors
    /// spec 校验失败或 Runner 启动失败时返回 [`FormaError`]。
    pub fn run(&self, spec: &SandboxSpec) -> Result<SandboxOutcome, FormaError> {
        spec.validate()?;
        let argv_refs: Vec<&str> = spec.argv.iter().map(String::as_str).collect();
        let compiled = sandbox_argv(&spec.policy, &spec.workdir, &spec.image, &argv_refs);
        let argv: Vec<&str> = compiled.iter().map(String::as_str).collect();
        let outcome =
            (self.runner)(spec.image.as_str(), &argv, spec.workdir.as_path()).map_err(|e| {
                FormaError::InvalidOperation {
                    reason: format!("sandbox launch failed: {e}"),
                }
            })?;
        Ok(outcome)
    }
}

/// 真 microsandbox 后端:`microsandbox run --rm -w <workdir> <image> -- <argv...>`。
/// 二进制缺失时如实失败。
pub fn default_runner() -> SandboxRunner<'static> {
    Box::new(|image: &str, argv: &[&str], workdir: &Path| {
        let output = std::process::Command::new("microsandbox")
            .arg("run")
            .arg("--rm")
            .arg("-w")
            .arg(workdir)
            .arg(image)
            .arg("--")
            .args(argv)
            .output()
            .map_err(|e| format!("microsandbox not runnable: {e}"))?;
        Ok(SandboxOutcome {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn stub(runner: SandboxRunner<'static>) -> SandboxOrchestrator {
        SandboxOrchestrator::new(runner)
    }

    #[test]
    fn launch_failure_surfaces_as_err() {
        let orch = stub(Box::new(|_, _, _| Err("no such image".into())));
        let spec = SandboxSpec {
            image: "img".into(),
            argv: vec!["true".into()],
            workdir: PathBuf::from("/tmp"),
            policy: SandboxPolicy::default(),
        };
        let err = match orch.run(&spec) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected launch failure"),
        };
        assert!(err.contains("sandbox launch failed"), "{err}");
    }

    #[test]
    fn nonzero_exit_is_result_not_error() {
        let orch = stub(Box::new(|_, _, _| {
            Ok(SandboxOutcome {
                exit_code: 3,
                stdout: String::new(),
                stderr: "boom".into(),
            })
        }));
        let spec = SandboxSpec {
            image: "img".into(),
            argv: vec!["false".into()],
            workdir: PathBuf::from("/tmp"),
            policy: SandboxPolicy::default(),
        };
        let out = orch.run(&spec).unwrap();
        assert_eq!(out.exit_code, 3);
        assert_eq!(out.stderr, "boom");
    }

    #[test]
    fn argv_and_workdir_pass_through_unchanged() {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(
            None::<(String, Vec<String>, String)>,
        ));
        let seen2 = std::rc::Rc::clone(&seen);
        let orch = stub(Box::new(move |img, argv, wd| {
            *seen2.borrow_mut() = Some((
                img.to_string(),
                argv.iter().map(ToString::to_string).collect(),
                wd.to_string_lossy().into_owned(),
            ));
            Ok(SandboxOutcome {
                exit_code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        }));
        let spec = SandboxSpec {
            image: "rust:1.99".into(),
            argv: vec!["cargo".into(), "test".into()],
            workdir: PathBuf::from("/w"),
            policy: SandboxPolicy::default(),
        };
        orch.run(&spec).unwrap();
        let seen = seen.borrow().clone().unwrap();
        assert_eq!(seen.0, "rust:1.99");
        // 编译层透传不变式:镜像/workdir/argv 逐字节保留(M-14 后 run() 经 sandbox_argv 编译)。
        assert_eq!(
            seen.1,
            vec![
                "run",
                "--rm",
                "-w",
                "/w",
                "rust:1.99",
                "--",
                "cargo",
                "test"
            ]
        );
        assert_eq!(seen.2, "/w");
    }

    #[test]
    fn sandbox_argv_defaults_to_current_invocation() {
        let argv = sandbox_argv(
            &SandboxPolicy::default(),
            Path::new("/tmp"),
            "img",
            &["true"],
        );
        assert_eq!(argv, vec!["run", "--rm", "-w", "/tmp", "img", "--", "true"]);
    }

    #[test]
    fn sandbox_argv_applies_policy_flags() {
        let policy = SandboxPolicy {
            network_isolated: true,
            memory_limit_mb: Some(512),
            max_duration_secs: Some(120),
            volumes: vec![
                VolumeMount {
                    source: "/h".into(),
                    dest: "/c".into(),
                    read_only: false,
                },
                VolumeMount {
                    source: "/h2".into(),
                    dest: "/c2".into(),
                    read_only: true,
                },
            ],
        };
        let argv = sandbox_argv(&policy, Path::new("/tmp"), "img", &["true"]);
        assert_eq!(
            argv,
            vec![
                "run",
                "--rm",
                "--no-net",
                "-m",
                "512M",
                "--max-duration",
                "120s",
                "-v",
                "/h:/c",
                "-v",
                "/h2:/c2:ro",
                "-w",
                "/tmp",
                "img",
                "--",
                "true",
            ]
        );
    }
}
