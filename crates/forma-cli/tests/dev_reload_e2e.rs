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
    AgentActionDispatcher, AgentActionSpec, AuditJournal, AxContext, DevReloadPolicy, LiveAxBridge,
    LiveAxConfig, SessionProfile,
};
use forma_cli::attach::{AttachTarget, DEFAULT_ATTACH_TOKEN_ENV, ProtocolSession};
use forma_cli::dev::{ChangeKind, DevConfig, DevReloadEvent, run_dev_with_events};
use forma_kernel::{FormaError, ReactiveGraph};
use forma_runtime::{HitlLedger, PayloadValue};
use forma_runtime_ts::{TsRuntime, dispatch_dev_reload_rpc};
use serde_json::{Value, json};

const HOST_ENV: &str = "FORMA_DEV_TEST_HOST";
const JOURNAL_DIR_ENV: &str = "FORMA_DEV_TEST_JOURNAL_DIR";
const TOKEN: &str = "dev-reload-e2e-secret";
const HOST_TEST_NAME: &str = "dev_reload_test_host_entry";

struct DirGuard(PathBuf);

impl Drop for DirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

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
    let journal_dir =
        PathBuf::from(std::env::var_os(JOURNAL_DIR_ENV).expect("journal dir env set by parent"));
    let journal = AuditJournal::open(&journal_dir).expect("open AuditJournal");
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
    .with_journal(journal)
    .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev);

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
    _journal_dir: DirGuard,
}

impl HostProcessGuard {
    fn spawn(with_unix: bool) -> Self {
        let exe = std::env::current_exe().expect("test exe path");
        let journal_dir = DirGuard(temp_watch_dir("journal"));
        let mut cmd = Command::new(exe);
        cmd.args(["--exact", HOST_TEST_NAME, "--ignored", "--nocapture"])
            .env(HOST_ENV, "1")
            .env(JOURNAL_DIR_ENV, &journal_dir.0)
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
            _journal_dir: journal_dir,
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
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .expect("valid UTF-8 watched filename");
    // Write to a sibling temp file ignored by `classify_change`, set its mtime first, then
    // atomically rename so the watcher observes exactly one event per edit.
    let tmp = path.with_file_name(format!(".{file_name}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
        .expect("open sibling temp file");
    file.write_all(content.as_bytes()).expect("write temp file");
    file.flush().expect("flush temp file");
    let cur = file
        .metadata()
        .expect("stat temp file")
        .modified()
        .expect("temp mtime");
    let next = (*last_mtime).max(cur) + Duration::from_secs(2);
    file.set_modified(next).expect("set temp mtime");
    drop(file);
    fs::rename(&tmp, path).expect("atomic rename into watched path");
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

fn change_kind_label(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::TsScript => "ts",
        ChangeKind::FuicIr => "fuic",
        ChangeKind::Tokens => "tokens",
        ChangeKind::RustSource => "rust",
    }
}

struct TcpWatcherHelperGuard {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
}

impl TcpWatcherHelperGuard {
    fn spawn(tcp_addr: &str, watch_dir: &Path) -> Self {
        let exe = std::env::current_exe().expect("test exe");
        let mut child = Command::new(exe)
            .args([
                "--exact",
                "dev_reload_tcp_watcher_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("FORMA_DEV_TCP_HELPER", "1")
            .env("FORMA_DEV_TCP_ADDR", tcp_addr)
            .env("FORMA_DEV_WATCH_DIR", watch_dir)
            .env(DEFAULT_ATTACH_TOKEN_ENV, TOKEN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn tcp watcher helper");
        let stdin = child.stdin.take().expect("helper stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("helper stdout"));
        let line = read_line_with_prefix(&mut stdout, "WATCHER_READY");
        assert_eq!(line.trim(), "WATCHER_READY");
        Self {
            child,
            stdin: Some(stdin),
            stdout,
        }
    }

    fn next_event(&mut self) -> (String, Value) {
        let stdin = self.stdin.as_mut().expect("helper stdin alive");
        writeln!(stdin, "NEXT_EVENT").unwrap();
        stdin.flush().unwrap();
        let line = read_line_with_prefix(&mut self.stdout, "EVENT ");
        let env: Value =
            serde_json::from_str(line.trim().strip_prefix("EVENT ").unwrap()).expect("event JSON");
        let kind = env["kind"].as_str().expect("event kind").to_owned();
        let outcome = env
            .get("outcome")
            .cloned()
            .unwrap_or_else(|| panic!("expected outcome in helper event: {env}"));
        (kind, outcome)
    }

    fn inspect_tree(&mut self) -> String {
        let stdin = self.stdin.as_mut().expect("helper stdin alive");
        writeln!(stdin, "INSPECT").unwrap();
        stdin.flush().unwrap();
        let line = read_line_with_prefix(&mut self.stdout, "TREE ");
        line.trim()
            .strip_prefix("TREE ")
            .expect("TREE prefix")
            .to_owned()
    }

    fn stop(mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = writeln!(stdin, "STOP");
            let _ = stdin.flush();
        }
        let _ = self.child.wait();
    }
}

impl Drop for TcpWatcherHelperGuard {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = writeln!(stdin, "STOP");
            let _ = stdin.flush();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

enum SyntaxTestClient {
    #[cfg(unix)]
    Unix {
        target: AttachTarget,
        stop_tx: mpsc::Sender<()>,
        event_rx: mpsc::Receiver<DevReloadEvent>,
        handle: Option<thread::JoinHandle<()>>,
    },
    #[cfg(not(unix))]
    TcpHelper(TcpWatcherHelperGuard),
}

impl SyntaxTestClient {
    fn next_event(&mut self) -> Value {
        match self {
            #[cfg(unix)]
            Self::Unix { event_rx, .. } => event_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("unix reload event")
                .outcome
                .expect("structured reload outcome"),
            #[cfg(not(unix))]
            Self::TcpHelper(helper) => helper.next_event().1,
        }
    }

    fn inspect_tree(&mut self) -> String {
        match self {
            #[cfg(unix)]
            Self::Unix { target, .. } => inspect_tree_text(target),
            #[cfg(not(unix))]
            Self::TcpHelper(helper) => helper.inspect_tree(),
        }
    }

    fn stop(self) {
        match self {
            #[cfg(unix)]
            Self::Unix {
                stop_tx,
                mut handle,
                ..
            } => {
                let _ = stop_tx.send(());
                if let Some(h) = handle.take() {
                    h.join().unwrap();
                }
            }
            #[cfg(not(unix))]
            Self::TcpHelper(helper) => helper.stop(),
        }
    }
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

    // TCP watcher + inspect run inside a Command::env subprocess (no unsafe std::env::set_var).
    let mut helper = TcpWatcherHelperGuard::spawn(&host.tcp_addr, &watch_dir);
    let before_tree = helper.inspect_tree();
    assert!(before_tree.contains("Before: 7"), "{before_tree}");

    write_with_monotonic_mtime(&script_path, &app_js("After: "), &mut script_mtime);
    let (ev_kind, ev_json) = helper.next_event();
    assert_eq!(ev_kind, "ts");
    assert_eq!(ev_json["ok"], true, "{ev_json}");
    assert_eq!(ev_json["pid"], host_pid, "{ev_json}");
    assert_eq!(ev_json["restored"], 1, "{ev_json}");
    assert!(ev_json["elapsed_ms"].is_u64(), "{ev_json}");
    assert!(host.is_alive(), "host PID must remain alive");

    let after_tree = helper.inspect_tree();
    assert!(after_tree.contains("After: 7"), "{after_tree}");
    assert!(!after_tree.contains("Before: 7"), "{after_tree}");

    #[cfg(not(unix))]
    {
        write_with_monotonic_mtime(&tokens_path, &dtcg_json("#0ea5e9"), &mut tokens_mtime);
        let (tok_kind, tok_res) = helper.next_event();
        assert_eq!(tok_kind, "tokens");
        assert_eq!(tok_res["ok"], true, "{tok_res}");
        assert_eq!(tok_res["pid"], host_pid, "{tok_res}");
        assert_eq!(tok_res["tokens_applied"], true, "{tok_res}");
        assert_eq!(host.theme_accent(), "#0ea5e9");
        assert!(host.is_alive());

        let after_tok_tree = helper.inspect_tree();
        assert!(after_tok_tree.contains("After: 7"), "{after_tok_tree}");
        helper.stop();
    }

    #[cfg(unix)]
    {
        helper.stop();
        let unix_target = AttachTarget::UnixSocket {
            path: host.unix_socket.clone().expect("unix socket"),
            token: Some(TOKEN.to_owned()),
        };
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

    let _ = fs::remove_dir_all(watch_dir);
}

#[test]
#[ignore = "invoked as TCP watcher/inspect subprocess by dev_reload_e2e tests"]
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
    let (stop_tx, event_rx, handle) = spawn_watcher(watch_dir, target.clone());
    let mut out = std::io::stdout().lock();
    writeln!(out, "WATCHER_READY").unwrap();
    out.flush().unwrap();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        match line.trim() {
            "NEXT_EVENT" => {
                let ev = event_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("tcp reload event");
                let payload = json!({
                    "kind": change_kind_label(ev.kind),
                    "outcome": ev.outcome.expect("tcp reload outcome ok"),
                });
                writeln!(out, "EVENT {payload}").unwrap();
                out.flush().unwrap();
            }
            "INSPECT" => {
                let tree = inspect_tree_text(&target);
                writeln!(out, "TREE {tree}").unwrap();
                out.flush().unwrap();
            }
            "STOP" => break,
            other => panic!("unknown helper command: {other:?}"),
        }
    }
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
    let mut client = {
        let target = AttachTarget::UnixSocket {
            path: host.unix_socket.clone().expect("unix socket"),
            token: Some(TOKEN.to_owned()),
        };
        let (stop_tx, event_rx, handle) = spawn_watcher(watch_dir.clone(), target.clone());
        SyntaxTestClient::Unix {
            target,
            stop_tx,
            event_rx,
            handle: Some(handle),
        }
    };
    #[cfg(not(unix))]
    let mut client =
        SyntaxTestClient::TcpHelper(TcpWatcherHelperGuard::spawn(&host.tcp_addr, &watch_dir));

    // 1. JS syntax error
    write_with_monotonic_mtime(&script_path, "const broken = {;", &mut script_mtime);
    let res1 = client.next_event();
    assert_eq!(res1["ok"], false, "{res1}");
    assert_eq!(res1["pid"], host_pid, "{res1}");
    assert!(res1["elapsed_ms"].is_u64(), "{res1}");
    assert_eq!(res1["error"]["stage"], "syntax", "{res1}");
    assert!(
        !res1["error"]["message"].as_str().unwrap_or("").is_empty(),
        "{res1}"
    );
    assert!(host.is_alive());
    let tree1 = client.inspect_tree();
    assert!(tree1.contains("Before: 7"), "{tree1}");

    // 2. Runtime throw
    write_with_monotonic_mtime(
        &script_path,
        r#"throw new Error("boom");"#,
        &mut script_mtime,
    );
    let res2 = client.next_event();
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
    let tree2 = client.inspect_tree();
    assert!(tree2.contains("Before: 7"), "{tree2}");

    // 3. Valid recovery preserves count=7
    write_with_monotonic_mtime(&script_path, &app_js("Recovered: "), &mut script_mtime);
    let res3 = client.next_event();
    assert_eq!(res3["ok"], true, "{res3}");
    assert_eq!(res3["pid"], host_pid, "{res3}");
    assert_eq!(res3["restored"], 1, "{res3}");
    assert!(host.is_alive());
    let tree3 = client.inspect_tree();
    assert!(tree3.contains("Recovered: 7"), "{tree3}");
    assert!(!tree3.contains("Before: 7"), "{tree3}");

    client.stop();
    let _ = fs::remove_dir_all(watch_dir);
}

#[test]
#[ignore = "invoked as FUIC child host process by dev_reload_e2e tests"]
fn dev_reload_fuic_test_host_entry() {
    use forma_kernel::Role;
    use forma_runtime::Size;
    use forma_runtime::ir_schema::NodeKind;
    use forma_runtime::{
        CommandNodeId, FrameEngine, ModifierMode, ModifierOp, UiCommand, UiCommandExecutor,
        encode_batch,
    };

    if std::env::var_os("FORMA_DEV_FUIC_HOST").is_none() {
        return;
    }
    let token = std::env::var(DEFAULT_ATTACH_TOKEN_ENV).expect("token env set by parent");
    let unix_sock = std::env::var_os("FORMA_DEV_TEST_UNIX_SOCK").map(PathBuf::from);
    let journal_dir =
        PathBuf::from(std::env::var_os(JOURNAL_DIR_ENV).expect("journal dir env set by parent"));
    let journal = AuditJournal::open(&journal_dir).expect("open AuditJournal");
    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let mut exec = UiCommandExecutor::new();
    let init_bytes = encode_batch(&[
        UiCommand::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: CommandNodeId(1),
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::AxRole(Role::TabPanel),
                ModifierOp::AxName("fuic-root".to_owned()),
            ],
        },
        UiCommand::CreateNode {
            id: CommandNodeId(2),
            kind: NodeKind::Text,
            key: None,
        },
        UiCommand::SetText {
            id: CommandNodeId(2),
            text: "FUIC-V1".to_owned(),
            role_discriminant: 0,
            multiline: false,
        },
        UiCommand::InsertChild {
            parent: CommandNodeId(1),
            child: CommandNodeId(2),
            index: None,
        },
        UiCommand::Commit {
            root: CommandNodeId(1),
        },
    ])
    .expect("encode init fuic");
    let _ = exec
        .apply_bytes_rollback_safe(&mut engine, &init_bytes)
        .expect("init apply");
    let graph = ReactiveGraph::new();
    let root_node = exec.node_id(exec.root_command_id().unwrap()).unwrap();
    let _ = engine
        .tick_with_inputs(&graph, root_node, &[])
        .expect("init tick");

    let mut bridge = LiveAxBridge::from_config(LiveAxConfig {
        tcp_addr: Some("127.0.0.1:0".parse().unwrap()),
        unix_socket: unix_sock.clone(),
        named_pipe: None,
        bearer_token: token,
        profile: SessionProfile::Sandbox,
    })
    .expect("bind LiveAxBridge")
    .with_journal(journal)
    .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev);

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

    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    loop {
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd.trim() {
                "TEXT" => {
                    let node = exec.node_id(CommandNodeId(2)).unwrap();
                    let txt = engine.leaf_text(node).unwrap().content.clone();
                    let mut out = std::io::stdout().lock();
                    writeln!(out, "TEXT {txt}").unwrap();
                    out.flush().unwrap();
                }
                "QUIT" => return,
                _ => {}
            }
        }
        let _ = bridge.poll_dev_reload(|params| {
            forma_ax::dispatch_fuic_reload_rpc(&mut exec, &mut engine, params)
        });
        if let Some(root_cmd) = exec.root_command_id()
            && let Some(root) = exec.node_id(root_cmd)
        {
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

#[test]
fn dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state() {
    use forma_cli::dev::{MAX_RELOAD_FUIC_BYTES, classify_change};
    use forma_runtime::{CommandNodeId, UiCommand, encode_batch};

    assert_eq!(
        classify_change(Path::new("view.FUIC")),
        Some(ChangeKind::FuicIr)
    );
    assert_eq!(
        classify_change(Path::new("view.fuic")),
        Some(ChangeKind::FuicIr)
    );

    let watch_dir = temp_watch_dir("fuic-rollback");
    let fuic_path = watch_dir.join("app.FUIC");
    let make_text_fuic = |text: &str| {
        encode_batch(&[
            UiCommand::SetText {
                id: CommandNodeId(2),
                text: text.to_owned(),
                role_discriminant: 0,
                multiline: false,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap()
    };
    let initial = make_text_fuic("FUIC-V1");
    fs::write(&fuic_path, &initial).unwrap();
    let mut mtime = fs::metadata(&fuic_path).unwrap().modified().unwrap();

    let sock_dir = PathBuf::from(format!("/tmp/ffu-{}", std::process::id()));
    let _ = fs::remove_dir_all(&sock_dir);
    fs::create_dir_all(&sock_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&sock_dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let sock_path = sock_dir.join("ax.sock");
    let journal_dir = DirGuard(temp_watch_dir("fuic-journal"));
    let exe = std::env::current_exe().expect("test exe");
    let mut child = Command::new(exe)
        .args([
            "--exact",
            "dev_reload_fuic_test_host_entry",
            "--ignored",
            "--nocapture",
        ])
        .env("FORMA_DEV_FUIC_HOST", "1")
        .env("FORMA_DEV_TEST_UNIX_SOCK", &sock_path)
        .env(JOURNAL_DIR_ENV, &journal_dir.0)
        .env(DEFAULT_ATTACH_TOKEN_ENV, TOKEN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn fuic host");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let ready_line = read_line_with_prefix(&mut stdout, "READY ");
    let ready: Value = serde_json::from_str(ready_line.trim_start_matches("READY ")).unwrap();
    let host_pid = ready["pid"].as_u64().unwrap();

    let target = AttachTarget::UnixSocket {
        path: sock_path,
        token: Some(TOKEN.to_owned()),
    };
    let (stop_tx, event_rx, handle) = spawn_watcher(watch_dir.clone(), target);

    let write_bytes = |path: &Path, bytes: &[u8], prev: &mut SystemTime| {
        for _ in 0..50 {
            fs::write(path, bytes).unwrap();
            let now = fs::metadata(path).unwrap().modified().unwrap();
            if now > *prev {
                *prev = now;
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        panic!("mtime did not advance");
    };
    let query_text = |stdin: &mut ChildStdin, stdout: &mut BufReader<std::process::ChildStdout>| {
        writeln!(stdin, "TEXT").unwrap();
        stdin.flush().unwrap();
        read_line_with_prefix(stdout, "TEXT ")
            .trim_start_matches("TEXT ")
            .trim()
            .to_owned()
    };

    // 1. Valid update commits cleanly.
    let v2 = make_text_fuic("FUIC-V2");
    write_bytes(&fuic_path, &v2, &mut mtime);
    let ev1 = event_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(ev1.kind, ChangeKind::FuicIr);
    let out1 = ev1.outcome.unwrap();
    assert_eq!(out1["ok"], true, "{out1}");
    assert_eq!(out1["pid"], host_pid, "{out1}");
    assert_eq!(query_text(&mut stdin, &mut stdout), "FUIC-V2");

    // 2. Malformed mid-edit truncated .fuic rejected, PID alive, previous UI intact.
    write_bytes(&fuic_path, &v2[..4], &mut mtime);
    let ev2 = event_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(ev2.kind, ChangeKind::FuicIr);
    let out2 = ev2.outcome.unwrap();
    assert_eq!(out2["ok"], false, "{out2}");
    assert_eq!(out2["pid"], host_pid, "{out2}");
    assert_eq!(out2["error"]["stage"], "fuic_decode", "{out2}");
    assert!(
        child.try_wait().unwrap().is_none(),
        "host PID must stay alive"
    );
    assert_eq!(query_text(&mut stdin, &mut stdout), "FUIC-V2");

    // 3. Oversized .fuic (> 512 KiB) blocked by watcher security check.
    write_bytes(
        &fuic_path,
        &vec![0u8; MAX_RELOAD_FUIC_BYTES + 1],
        &mut mtime,
    );
    let ev3 = event_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(ev3.kind, ChangeKind::FuicIr);
    assert!(ev3.outcome.is_err(), "{ev3:?}");
    assert_eq!(query_text(&mut stdin, &mut stdout), "FUIC-V2");

    // 4. Subsequent valid .fuic recovers cleanly.
    let v3 = make_text_fuic("FUIC-V3");
    write_bytes(&fuic_path, &v3, &mut mtime);
    let ev4 = event_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let out4 = ev4.outcome.unwrap();
    assert_eq!(out4["ok"], true, "{out4}");
    assert_eq!(query_text(&mut stdin, &mut stdout), "FUIC-V3");

    let _ = stop_tx.send(());
    handle.join().unwrap();
    let _ = writeln!(stdin, "QUIT");
    let _ = stdin.flush();
    let _ = child.wait();
    let _ = fs::remove_dir_all(watch_dir);
    let _ = fs::remove_dir_all(sock_dir);
}
