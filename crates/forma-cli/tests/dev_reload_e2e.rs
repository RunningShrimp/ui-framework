//! End-to-end integration tests for stateful `forma dev` hot-reload RPC (`SPEC-V4-05-R4`).
//!
//! Spawns a real child OS host process running `forma_runtime_ts::TsRuntime` +
//! `forma_ax::LiveAxBridge::with_dev_reload` (zero mocks, zero `unsafe std::env::set_var`),
//! and drives it through `forma_cli::dev::run_dev_with_events` over both loopback TCP
//! and (on Unix) a `0600` Unix domain socket.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AxContext, LiveAxBridge, LiveAxConfig, SessionProfile,
};
use forma_cli::attach::{AttachTarget, DEFAULT_ATTACH_TOKEN_ENV, ProtocolSession};
use forma_cli::dev::{ChangeKind, DevConfig, DevReloadEvent, run_dev_with_events};
use forma_kernel::{FormaError, ReactiveGraph};
use forma_runtime::{HitlLedger, PayloadValue};
use forma_runtime_ts::{TsRuntime, dispatch_dev_reload_rpc};
use serde_json::{Value, json};

const HOST_ENV: &str = "FORMA_DEV_TEST_HOST";
const TOKEN: &str = "dev-reload-e2e-secret";
const HOST_TEST_NAME: &str = "dev_reload_test_host_entry";

struct NullActions;

impl AgentActionDispatcher for NullActions {
    fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        _action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        Err(FormaError::InvalidOperation {
            reason: "no actions".to_owned(),
        })
    }
}

fn app_js(prefix: &str) -> String {
    format!(
        r#"
const count = FormaTS.signal(0, "count");
globalThis.count = count;
const app = FormaTS.defineView({{
  render: () => FormaTS.column(
    {{ name: "dev-reload-app", role: "generic", gap: 8, padding: 8 }},
    FormaTS.button("{prefix}" + count.get(), () => {{}}),
  ),
}});
if (app.mount() < 0) {{
  throw new Error(forma.lastError());
}}
"#
    )
}

fn dtcg_json(primary_hex: &str) -> String {
    format!(
        r#"{{
  "color": {{
    "primary": {{ "$type": "color", "$value": "{primary_hex}" }}
  }}
}}"#
    )
}

/// Child-process host entrypoint executed via `Command::env("FORMA_DEV_TEST_HOST", "1")`.
#[test]
#[ignore = "invoked as child host process by dev_reload_e2e tests"]
fn dev_reload_test_host_entry() {
    if std::env::var_os(HOST_ENV).is_none() {
        return;
    }
    let token = std::env::var(DEFAULT_ATTACH_TOKEN_ENV).expect("token env set by parent");
    let unix_sock = std::env::var_os("FORMA_DEV_TEST_UNIX_SOCK").map(PathBuf::from);
    let mut runtime = TsRuntime::new(320, 240);
    runtime.eval(&app_js("Before: ")).expect("initial eval");
    let _ = runtime.tick_with_inputs(&[]).expect("initial tick");

    let mut bridge = LiveAxBridge::from_config(LiveAxConfig {
        tcp_addr: Some("127.0.0.1:0".parse().unwrap()),
        unix_socket: unix_sock.clone(),
        named_pipe: None,
        bearer_token: token,
        profile: SessionProfile::Sandbox,
    })
    .expect("bind LiveAxBridge")
    .with_dev_reload();

    let ready = json!({
        "pid": std::process::id(),
        "tcp_addr": bridge.tcp_addr().expect("tcp addr").to_string(),
        "unix_socket": unix_sock.map(|p| p.display().to_string()),
    });
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "READY {ready}").unwrap();
    stdout.flush().unwrap();
    drop(stdout);

    let (cmd_tx, cmd_rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines().map_while(Result::ok) {
            if cmd_tx.send(line).is_err() {
                break;
            }
        }
    });

    let graph = ReactiveGraph::new();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;

    loop {
        while let Ok(cmd) = cmd_rx.try_recv() {
            let trimmed = cmd.trim();
            if let Some(raw_n) = trimmed.strip_prefix("SET_COUNT ") {
                let n: i64 = raw_n.trim().parse().expect("valid count");
                runtime
                    .eval(&format!("globalThis.count.set({n});"))
                    .expect("set count");
                let _ = runtime.tick_with_inputs(&[]).expect("tick after set count");
                let mut out = std::io::stdout().lock();
                writeln!(out, "COUNT {n}").unwrap();
                out.flush().unwrap();
            } else if trimmed == "THEME_ACCENT" {
                let accent = runtime.engine().theme().tokens.colors.accent;
                let mut out = std::io::stdout().lock();
                writeln!(
                    out,
                    "ACCENT #{:02x}{:02x}{:02x}",
                    accent[0], accent[1], accent[2]
                )
                .unwrap();
                out.flush().unwrap();
            } else if trimmed == "QUIT" {
                return;
            }
        }

        let _ = bridge.poll_dev_reload(|params| dispatch_dev_reload_rpc(&mut runtime, params));

        // Re-fetch root_node() on every poll because hot reload swaps in a new NodeId root.
        if let Some(root) = runtime.root_node() {
            let mut engine = runtime.engine_mut();
            let mut ctx = AxContext {
                graph: &graph,
                engine: &mut engine,
                root,
                hitl: &mut hitl,
                actions: &mut actions,
            };
            let _ = bridge.poll_once(&mut ctx);
        }

        thread::sleep(Duration::from_millis(5));
    }
}

fn read_line_with_prefix(
    reader: &mut BufReader<std::process::ChildStdout>,
    prefix: &str,
) -> String {
    for _ in 0..32 {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read subprocess stdout");
        assert!(
            n > 0,
            "unexpected EOF waiting for line starting with {prefix:?}"
        );
        if line.trim().starts_with(prefix) {
            return line;
        }
    }
    panic!("did not observe line starting with {prefix:?} within 32 lines");
}

struct HostProcessGuard {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
    pid: u32,
    tcp_addr: String,
    unix_socket: Option<PathBuf>,
    sock_dir: Option<PathBuf>,
}

impl HostProcessGuard {
    fn spawn(with_unix: bool) -> Self {
        let exe = std::env::current_exe().expect("test exe path");
        let mut cmd = Command::new(exe);
        cmd.args(["--exact", HOST_TEST_NAME, "--ignored", "--nocapture"])
            .env(HOST_ENV, "1")
            .env(DEFAULT_ATTACH_TOKEN_ENV, TOKEN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        #[cfg(unix)]
        let sock_dir = if with_unix {
            use std::os::unix::fs::PermissionsExt;

            let base = fs::canonicalize("/tmp").unwrap_or_else(|_| std::env::temp_dir());
            let dir = base.join(format!(
                "fdr-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            let sock = dir.join("ax.sock");
            cmd.env("FORMA_DEV_TEST_UNIX_SOCK", &sock);
            Some(dir)
        } else {
            None
        };
        #[cfg(not(unix))]
        let sock_dir: Option<PathBuf> = {
            let _ = with_unix;
            None
        };

        let mut child = cmd.spawn().expect("spawn host subprocess");
        let stdin = child.stdin.take().expect("child stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("child stdout"));
        let line = read_line_with_prefix(&mut stdout, "READY ");
        let payload = line
            .trim()
            .strip_prefix("READY ")
            .unwrap_or_else(|| panic!("expected READY line, got: {line:?}"));
        let ready: Value = serde_json::from_str(payload).expect("valid READY JSON");
        let pid = ready["pid"].as_u64().expect("pid") as u32;
        assert_eq!(pid, child.id());
        let tcp_addr = ready["tcp_addr"].as_str().expect("tcp_addr").to_owned();
        let unix_socket = ready["unix_socket"].as_str().map(PathBuf::from);
        Self {
            child,
            stdin: Some(stdin),
            stdout,
            pid,
            tcp_addr,
            unix_socket,
            sock_dir,
        }
    }

    fn set_count(&mut self, n: i64) {
        let stdin = self.stdin.as_mut().expect("stdin alive");
        writeln!(stdin, "SET_COUNT {n}").unwrap();
        stdin.flush().unwrap();
        let line = read_line_with_prefix(&mut self.stdout, "COUNT ");
        assert_eq!(line.trim(), format!("COUNT {n}"));
    }

    fn theme_accent(&mut self) -> String {
        let stdin = self.stdin.as_mut().expect("stdin alive");
        writeln!(stdin, "THEME_ACCENT").unwrap();
        stdin.flush().unwrap();
        let line = read_line_with_prefix(&mut self.stdout, "ACCENT ");
        line.trim()
            .strip_prefix("ACCENT ")
            .unwrap_or_else(|| panic!("expected ACCENT line, got: {line:?}"))
            .to_owned()
    }

    fn is_alive(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
}

impl Drop for HostProcessGuard {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = writeln!(stdin, "QUIT");
            let _ = stdin.flush();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(dir) = self.sock_dir.take() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn temp_watch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "forma-dev-e2e-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_with_monotonic_mtime(path: &Path, content: &str, last_mtime: &mut SystemTime) {
    fs::write(path, content).unwrap();
    let cur = fs::metadata(path).unwrap().modified().unwrap();
    let next = (*last_mtime).max(cur) + Duration::from_secs(2);
    let file = OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(next).unwrap();
    *last_mtime = next;
}

fn inspect_tree_text(target: &AttachTarget) -> String {
    let mut session = ProtocolSession::connect(target).expect("connect inspect");
    let res = session
        .send_request(
            "tools/call",
            json!({
                "name": "forma/inspect_tree",
                "arguments": {},
            }),
        )
        .expect("inspect_tree call");
    res.to_string()
}

fn spawn_watcher(
    watch_dir: PathBuf,
    target: AttachTarget,
) -> (
    mpsc::Sender<()>,
    mpsc::Receiver<DevReloadEvent>,
    thread::JoinHandle<()>,
) {
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
    let (event_tx, event_rx) = mpsc::sync_channel::<DevReloadEvent>(8);
    let cfg = DevConfig {
        watch_dirs: vec![watch_dir],
        attach: Some(target),
        attach_port: None,
        workbench: false,
        poll_interval_ms: 25,
        export_llms: None,
    };
    let handle = thread::spawn(move || {
        let _ = run_dev_with_events(&cfg, &stop_rx, Some(&ready_tx), Some(&event_tx));
    });
    ready_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("watcher baseline ready");
    (stop_tx, event_rx, handle)
}

#[test]
fn dev_reload_script_preserves_pid_and_signals() {
    let watch_dir = temp_watch_dir("preserve");
    let script_path = watch_dir.join("app.js");
    let tokens_path = watch_dir.join("tokens.dtcg.json");
    fs::write(&script_path, app_js("Before: ")).unwrap();
    fs::write(&tokens_path, dtcg_json("#1d4ed8")).unwrap();
    let mut script_mtime = fs::metadata(&script_path).unwrap().modified().unwrap();
    let mut tokens_mtime = fs::metadata(&tokens_path).unwrap().modified().unwrap();

    let mut host = HostProcessGuard::spawn(cfg!(unix));
    let host_pid = host.pid;
    host.set_count(7);

    // TCP watcher uses a subprocess with Command::env (no unsafe std::env::set_var).
    let tcp_target = AttachTarget::LoopbackTcp {
        addr: host.tcp_addr.clone(),
        token_env: DEFAULT_ATTACH_TOKEN_ENV.to_owned(),
    };
    let exe = std::env::current_exe().expect("test exe");
    let mut tcp_host_check = Command::new(&exe)
        .args([
            "--exact",
            "dev_reload_tcp_watcher_helper",
            "--ignored",
            "--nocapture",
        ])
        .env("FORMA_DEV_TCP_HELPER", "1")
        .env("FORMA_DEV_TCP_ADDR", &host.tcp_addr)
        .env("FORMA_DEV_WATCH_DIR", &watch_dir)
        .env(DEFAULT_ATTACH_TOKEN_ENV, TOKEN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn tcp watcher helper");
    let mut helper_in = tcp_host_check.stdin.take().unwrap();
    let mut helper_out = BufReader::new(tcp_host_check.stdout.take().unwrap());
    let line = read_line_with_prefix(&mut helper_out, "WATCHER_READY");
    assert_eq!(line.trim(), "WATCHER_READY");

    // Verify pre-reload state via direct Unix socket (or check inside helper).
    #[cfg(unix)]
    let unix_target = AttachTarget::UnixSocket {
        path: host.unix_socket.clone().expect("unix socket"),
        token: Some(TOKEN.to_owned()),
    };
    #[cfg(unix)]
    {
        let before_tree = inspect_tree_text(&unix_target);
        assert!(before_tree.contains("Before: 7"), "{before_tree}");
    }

    write_with_monotonic_mtime(&script_path, &app_js("After: "), &mut script_mtime);
    let ev_line = read_line_with_prefix(&mut helper_out, "EVENT ");
    let ev_json: Value =
        serde_json::from_str(ev_line.trim().strip_prefix("EVENT ").unwrap()).unwrap();
    assert_eq!(ev_json["ok"], true, "{ev_json}");
    assert_eq!(ev_json["pid"], host_pid, "{ev_json}");
    assert_eq!(ev_json["restored"], 1, "{ev_json}");
    assert!(ev_json["elapsed_ms"].is_u64(), "{ev_json}");
    assert!(host.is_alive(), "host PID must remain alive");

    let _ = writeln!(helper_in, "STOP");
    let _ = helper_in.flush();
    let _ = tcp_host_check.wait();

    #[cfg(unix)]
    {
        let after_tree = inspect_tree_text(&unix_target);
        assert!(after_tree.contains("After: 7"), "{after_tree}");
        assert!(!after_tree.contains("Before: 7"), "{after_tree}");

        // Second edit over Unix socket directly (in-process watcher).
        let (stop_tx, event_rx, handle) = spawn_watcher(watch_dir.clone(), unix_target.clone());
        write_with_monotonic_mtime(&tokens_path, &dtcg_json("#0ea5e9"), &mut tokens_mtime);
        let tok_ev = event_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("tokens reload event");
        assert_eq!(tok_ev.kind, ChangeKind::Tokens);
        let tok_res = tok_ev.outcome.expect("tokens reload ok");
        assert_eq!(tok_res["ok"], true, "{tok_res}");
        assert_eq!(tok_res["pid"], host_pid, "{tok_res}");
        assert_eq!(tok_res["tokens_applied"], true, "{tok_res}");
        assert_eq!(host.theme_accent(), "#0ea5e9");
        assert!(host.is_alive());

        let after_tok_tree = inspect_tree_text(&unix_target);
        assert!(after_tok_tree.contains("After: 7"), "{after_tok_tree}");

        let _ = stop_tx.send(());
        handle.join().unwrap();
    }

    let _ = tcp_target;
    let _ = fs::remove_dir_all(watch_dir);
}

#[test]
#[ignore = "invoked as TCP watcher subprocess by dev_reload_script_preserves_pid_and_signals"]
fn dev_reload_tcp_watcher_helper() {
    if std::env::var_os("FORMA_DEV_TCP_HELPER").is_none() {
        return;
    }
    let addr = std::env::var("FORMA_DEV_TCP_ADDR").expect("addr");
    let watch_dir = PathBuf::from(std::env::var("FORMA_DEV_WATCH_DIR").expect("watch dir"));
    let target = AttachTarget::LoopbackTcp {
        addr,
        token_env: DEFAULT_ATTACH_TOKEN_ENV.to_owned(),
    };
    let (stop_tx, event_rx, handle) = spawn_watcher(watch_dir, target);
    let mut out = std::io::stdout().lock();
    writeln!(out, "WATCHER_READY").unwrap();
    out.flush().unwrap();
    let ev = event_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("tcp reload event");
    let val = ev.outcome.expect("tcp reload outcome ok");
    writeln!(out, "EVENT {val}").unwrap();
    out.flush().unwrap();
    let mut buf = String::new();
    let _ = std::io::stdin().read_line(&mut buf);
    let _ = stop_tx.send(());
    handle.join().unwrap();
}

#[test]
fn dev_reload_syntax_error_keeps_previous_state_alive() {
    let watch_dir = temp_watch_dir("syntax");
    let script_path = watch_dir.join("app.js");
    fs::write(&script_path, app_js("Before: ")).unwrap();
    let mut script_mtime = fs::metadata(&script_path).unwrap().modified().unwrap();

    let mut host = HostProcessGuard::spawn(cfg!(unix));
    let host_pid = host.pid;
    host.set_count(7);

    #[cfg(unix)]
    let target = AttachTarget::UnixSocket {
        path: host.unix_socket.clone().expect("unix socket"),
        token: Some(TOKEN.to_owned()),
    };
    #[cfg(not(unix))]
    let target = AttachTarget::LoopbackTcp {
        addr: host.tcp_addr.clone(),
        token_env: DEFAULT_ATTACH_TOKEN_ENV.to_owned(),
    };

    let (stop_tx, event_rx, handle) = spawn_watcher(watch_dir.clone(), target.clone());

    // 1. JS syntax error
    write_with_monotonic_mtime(&script_path, "const broken = {;", &mut script_mtime);
    let ev1 = event_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("syntax error event");
    let res1 = ev1.outcome.expect("structured error result");
    assert_eq!(res1["ok"], false, "{res1}");
    assert_eq!(res1["pid"], host_pid, "{res1}");
    assert!(res1["elapsed_ms"].is_u64(), "{res1}");
    assert_eq!(res1["error"]["stage"], "syntax", "{res1}");
    assert!(
        !res1["error"]["message"].as_str().unwrap_or("").is_empty(),
        "{res1}"
    );
    assert!(host.is_alive());
    let tree1 = inspect_tree_text(&target);
    assert!(tree1.contains("Before: 7"), "{tree1}");

    // 2. Runtime throw
    write_with_monotonic_mtime(
        &script_path,
        r#"throw new Error("boom");"#,
        &mut script_mtime,
    );
    let ev2 = event_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("runtime error event");
    let res2 = ev2.outcome.expect("structured error result");
    assert_eq!(res2["ok"], false, "{res2}");
    assert_eq!(res2["pid"], host_pid, "{res2}");
    assert_eq!(res2["error"]["stage"], "eval", "{res2}");
    assert!(
        res2["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("boom"),
        "{res2}"
    );
    assert!(
        !res2["error"]["stack"].as_str().unwrap_or("").is_empty(),
        "{res2}"
    );
    assert!(host.is_alive());
    let tree2 = inspect_tree_text(&target);
    assert!(tree2.contains("Before: 7"), "{tree2}");

    // 3. Valid recovery preserves count=7
    write_with_monotonic_mtime(&script_path, &app_js("Recovered: "), &mut script_mtime);
    let ev3 = event_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("recovery event");
    let res3 = ev3.outcome.expect("recovery result ok");
    assert_eq!(res3["ok"], true, "{res3}");
    assert_eq!(res3["pid"], host_pid, "{res3}");
    assert_eq!(res3["restored"], 1, "{res3}");
    assert!(host.is_alive());
    let tree3 = inspect_tree_text(&target);
    assert!(tree3.contains("Recovered: 7"), "{tree3}");
    assert!(!tree3.contains("Before: 7"), "{tree3}");

    let _ = stop_tx.send(());
    handle.join().unwrap();
    let _ = fs::remove_dir_all(watch_dir);
}
