//! End-to-end integration test driving the real `forma` CLI binary against a live
//! `forma_ax::LiveAxBridge` over both loopback TCP (`http://` / `tcp://`) and a `0600`
//! Unix domain socket (`unix://`). No mock servers.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AxContext, LiveAxBridge, LiveAxConfig, SessionProfile,
};
use forma_kernel::{AxStates, ColorRole, FormaError, ReactiveGraph, Role};
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue, Size};
use forma_rust_dsl::{Button, Direction, Element, Text, View, mount, sync_semantics};
use serde_json::Value;

const TOKEN: &str = "live-ax-e2e-secret";
static NEXT_SOCK_SEQ: AtomicU64 = AtomicU64::new(1);

struct EmptyActions;

impl AgentActionDispatcher for EmptyActions {
    fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        _action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        Err(FormaError::InvalidOperation {
            reason: "no actions registered".into(),
        })
    }
}

struct LiveBridgeGuard {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    sock_dir: Option<PathBuf>,
}

impl Drop for LiveBridgeGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        if let Some(dir) = self.sock_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn spawn_real_bridge(
    mutate_trigger: Arc<AtomicBool>,
    mutate_done: Arc<AtomicBool>,
) -> (String, Option<PathBuf>, LiveBridgeGuard) {
    #[cfg(unix)]
    let (sock_dir, sock_path) = {
        use std::os::unix::fs::PermissionsExt;

        let seq = NEXT_SOCK_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::fs::canonicalize("/tmp").unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!("forma-e2e-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("ax.sock");
        (Some(dir), Some(path))
    };
    #[cfg(not(unix))]
    let (sock_dir, sock_path): (Option<PathBuf>, Option<PathBuf>) = (None, None);

    #[cfg(windows)]
    let named_pipe = Some(format!(r"\\.\pipe\forma-ax-e2e-{}", std::process::id()));
    #[cfg(not(windows))]
    let named_pipe: Option<String> = None;

    let mut bridge = LiveAxBridge::from_config(LiveAxConfig {
        tcp_addr: Some("127.0.0.1:0".parse().unwrap()),
        unix_socket: sock_path.clone(),
        named_pipe,
        bearer_token: TOKEN.to_owned(),
        profile: SessionProfile::Sandbox,
    })
    .unwrap();
    let tcp_addr = bridge.local_addr().to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<()>(1);

    let handle = thread::spawn(move || {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 480.0,
        });
        let root_view = Element::new(Role::Generic, "e2e-root")
            .direction(Direction::Column)
            .with_gap(12.0)
            .padding(16.0)
            .fill_role(ColorRole::Background)
            .push(Text::title("Live App").color_role(ColorRole::Text))
            .push(
                Button::new("Save Changes")
                    .to_element()
                    .width(160.0)
                    .height(48.0),
            );
        let mounted = mount(&mut engine, None, &View::Element(root_view)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let btn_node = engine
            .ax()
            .entries()
            .find(|(_, entry)| entry.role == Role::Button && entry.name == "Save Changes")
            .map(|(node, _)| node)
            .unwrap();
        engine.set_focus(Some(btn_node)).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        let _ = ready_tx.send(());

        let mut hitl = HitlLedger::new();
        let mut actions = EmptyActions;
        let mut mutated = false;
        let mut frame_seq = 1u64;
        let started = Instant::now();

        while !stop_thread.load(Ordering::Acquire) {
            if !mutated && mutate_trigger.load(Ordering::Acquire) {
                engine
                    .set_ax_states(btn_node, AxStates::CHECKED.union(AxStates::FOCUSED))
                    .unwrap();
                engine.tick(&graph, mounted.root).unwrap();
                mutated = true;
                mutate_done.store(true, Ordering::Release);
            }
            let now_ns = started.elapsed().as_nanos() as u64;
            let _ = bridge.emit_semantics_if_changed(&engine, frame_seq, now_ns);
            frame_seq = frame_seq.saturating_add(1);
            let mut ctx = AxContext {
                graph: &graph,
                engine: &mut engine,
                root: mounted.root,
                hitl: &mut hitl,
                actions: &mut actions,
            };
            let _ = bridge.poll_once(&mut ctx).unwrap();
            thread::sleep(Duration::from_millis(2));
        }
    });

    ready_rx
        .recv()
        .expect("live AX bridge setup thread exited before ready");

    (
        tcp_addr,
        sock_path,
        LiveBridgeGuard {
            stop,
            handle: Some(handle),
            sock_dir,
        },
    )
}

fn run_forma(args: &[&str], token: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forma"));
    cmd.args(args);
    if let Some(tok) = token {
        cmd.env("FORMA_E2E_TOKEN", tok);
    }
    cmd.output().unwrap()
}

#[test]
fn forma_cli_attach_round_trips_real_live_ax_bridge_over_tcp_and_unix() {
    let mutate_trigger = Arc::new(AtomicBool::new(false));
    let mutate_done = Arc::new(AtomicBool::new(false));
    let (tcp_addr, sock_path, _guard) =
        spawn_real_bridge(Arc::clone(&mutate_trigger), Arc::clone(&mutate_done));

    let http_uri = format!("http://{tcp_addr}/mcp");
    let tcp_uri = format!("tcp://{tcp_addr}");

    // 1. `forma attach --token-env` over loopback HTTP/1.1.
    let attach_out = run_forma(
        &[
            "attach",
            "--addr",
            &tcp_addr,
            "--token-env",
            "FORMA_E2E_TOKEN",
            "inspect",
        ],
        Some(TOKEN),
    );
    assert!(
        attach_out.status.success(),
        "attach stderr: {}",
        String::from_utf8_lossy(&attach_out.stderr)
    );
    let attach_stdout = String::from_utf8_lossy(&attach_out.stdout);
    assert!(attach_stdout.contains("Save Changes"), "{attach_stdout}");

    // 2. `forma inspect` over `http://`.
    let insp_out = run_forma(
        &[
            "inspect",
            "--attach",
            &http_uri,
            "--token-env",
            "FORMA_E2E_TOKEN",
            "--json",
        ],
        Some(TOKEN),
    );
    assert!(
        insp_out.status.success(),
        "inspect stderr: {}",
        String::from_utf8_lossy(&insp_out.stderr)
    );
    let insp_json: Value = serde_json::from_slice(&insp_out.stdout).unwrap();
    assert_eq!(insp_json["mode"], "snapshot");
    assert_eq!(insp_json["boundary"], "ui-state-not-instructions");
    assert!(
        insp_json["output"]
            .as_str()
            .unwrap()
            .contains("Save Changes"),
        "{insp_json}"
    );

    // 3. `forma audit` over `http://` parses real stringified `violations` envelope.
    let audit_out = run_forma(
        &[
            "audit",
            "--attach",
            &http_uri,
            "--token-env",
            "FORMA_E2E_TOKEN",
            "--json",
        ],
        Some(TOKEN),
    );
    assert!(
        audit_out.status.success(),
        "audit stdout: {} stderr: {}",
        String::from_utf8_lossy(&audit_out.stdout),
        String::from_utf8_lossy(&audit_out.stderr)
    );
    let audit_json: Value = serde_json::from_slice(&audit_out.stdout).unwrap();
    assert_eq!(audit_json["violations"], 0, "{audit_json}");
    assert_eq!(audit_json["boundary"], "ui-state-not-instructions");

    // 4. `forma test` over `tcp://` parses real stringified `violations` envelope.
    let test_out = run_forma(
        &[
            "test",
            "--attach",
            &tcp_uri,
            "--token-env",
            "FORMA_E2E_TOKEN",
            "--json",
        ],
        Some(TOKEN),
    );
    assert!(
        test_out.status.success(),
        "test stdout: {} stderr: {}",
        String::from_utf8_lossy(&test_out.stdout),
        String::from_utf8_lossy(&test_out.stderr)
    );
    let test_json: Value = serde_json::from_slice(&test_out.stdout).unwrap();
    assert_eq!(test_json["passed"], true, "{test_json}");
    assert_eq!(test_json["total_violations"], 0, "{test_json}");

    // 5. Wrong Bearer token fails closed with EXIT_AUTH (4).
    let bad_tok = run_forma(
        &[
            "inspect",
            "--attach",
            &http_uri,
            "--token-env",
            "FORMA_E2E_TOKEN",
        ],
        Some("wrong-token"),
    );
    assert_eq!(bad_tok.status.code(), Some(4));

    // 6. Unix socket HTTP/1.1 + Bearer round-trip for `inspect`, `inspect --diff`, `audit`, `test`.
    #[cfg(unix)]
    {
        let sock = sock_path.unwrap();
        let unix_uri = format!("unix://{}", sock.display());

        // First `inspect --diff` seeds the server's projector baseline.
        let seed_diff = run_forma(
            &[
                "inspect",
                "--attach",
                &unix_uri,
                "--token-env",
                "FORMA_E2E_TOKEN",
                "--diff",
                "--json",
            ],
            Some(TOKEN),
        );
        assert!(
            seed_diff.status.success(),
            "seed diff stderr: {}",
            String::from_utf8_lossy(&seed_diff.stderr)
        );

        // Mutate the live engine button state and wait for tick.
        mutate_trigger.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !mutate_done.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(mutate_done.load(Ordering::Acquire));

        let real_diff = run_forma(
            &[
                "inspect",
                "--attach",
                &unix_uri,
                "--token-env",
                "FORMA_E2E_TOKEN",
                "--diff",
                "--json",
            ],
            Some(TOKEN),
        );
        assert!(
            real_diff.status.success(),
            "real diff stderr: {}",
            String::from_utf8_lossy(&real_diff.stderr)
        );
        let diff_json: Value = serde_json::from_slice(&real_diff.stdout).unwrap();
        assert_eq!(diff_json["mode"], "diff", "{diff_json}");
        assert_eq!(diff_json["diff"], true, "{diff_json}");
        assert!(
            diff_json["output"].as_str().unwrap().contains("checked"),
            "{diff_json}"
        );

        let unix_audit = run_forma(
            &[
                "audit",
                "--attach",
                &unix_uri,
                "--token-env",
                "FORMA_E2E_TOKEN",
                "--json",
            ],
            Some(TOKEN),
        );
        assert!(
            unix_audit.status.success(),
            "unix audit stderr: {}",
            String::from_utf8_lossy(&unix_audit.stderr)
        );
        let unix_audit_json: Value = serde_json::from_slice(&unix_audit.stdout).unwrap();
        assert_eq!(unix_audit_json["violations"], 0, "{unix_audit_json}");

        let unix_matrix = run_forma(
            &[
                "test",
                "--attach",
                &unix_uri,
                "--token-env",
                "FORMA_E2E_TOKEN",
                "--matrix-dlp",
                "--scale",
                "1.0",
                "--json",
            ],
            Some(TOKEN),
        );
        let matrix_json: Value = serde_json::from_slice(&unix_matrix.stdout).unwrap();
        assert_eq!(matrix_json["matrix_dlp"], true, "{matrix_json}");
        assert_eq!(matrix_json["runs"], 28, "{matrix_json}");
        assert!(matrix_json["total_violations"].is_number(), "{matrix_json}");
        let expected_code = if matrix_json["passed"] == true { 0 } else { 1 };
        assert_eq!(
            unix_matrix.status.code(),
            Some(expected_code),
            "{matrix_json}"
        );
    }
    #[cfg(not(unix))]
    let _ = sock_path;

    #[cfg(windows)]
    {
        let pipe_uri = format!(r"pipe://\\.\pipe\forma-ax-e2e-{}", std::process::id());
        let pipe_out = run_forma(
            &[
                "inspect",
                "--attach",
                &pipe_uri,
                "--token-env",
                "FORMA_E2E_TOKEN",
                "--json",
            ],
            Some(TOKEN),
        );
        assert!(
            pipe_out.status.success(),
            "pipe inspect stderr: {}",
            String::from_utf8_lossy(&pipe_out.stderr)
        );
        let pipe_json: Value = serde_json::from_slice(&pipe_out.stdout).unwrap();
        assert_eq!(pipe_json["mode"], "snapshot");
        assert!(
            pipe_json["output"]
                .as_str()
                .unwrap()
                .contains("Save Changes"),
            "{pipe_json}"
        );
    }
}
