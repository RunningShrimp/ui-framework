//! End-to-end integration test driving the real `forma` CLI binary against a live
//! `forma_ax::LiveAxBridge` over loopback TCP (`http://` / `tcp://`), `0600` Unix domain
//! socket (`unix://`), and Windows named pipe (`pipe://`), plus real desktop Accessibility
//! bridges on Linux (`dbus-run-session` + `at-spi2-bus`) and macOS (`NSAccessibility`).
//! Runs with `harness = false` so AppKit `MainThreadMarker` runs on the true main thread.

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

fn run_live_ax_bridge_tcp_unix_pipe_e2e() {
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

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "macos",
    target_os = "windows"
))]
fn pack_node(node: forma_kernel::NodeId) -> u64 {
    (u64::from(node.index) << 32) | u64::from(node.generation)
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod linux_atspi_e2e {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use forma_kernel::{AxRelation, ColorRole, ReactiveGraph, Role};
    use forma_platform::linux::atspi_dbus::{
        ATSPI_RELATION_LABELLED_BY, ATSPI_ROOT_PATH, AtSpiBridgeConfig, AtSpiDbusBridge,
        node_object_path,
    };
    use forma_runtime::{AxAction, FrameEngine, Size};
    use forma_rust_dsl::{Button, Direction, Element, Text, View, mount, sync_semantics};

    use super::pack_node;

    struct ChildGuard {
        child: Child,
    }

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            // Send SIGTERM cleanly (no `unsafe`, no `libc`) so at-spi-bus-launcher tears down its
            // child dbus-daemon instead of orphaning it on SIGKILL.
            let pid = self.child.id().to_string();
            let _ = Command::new("kill")
                .args(["-TERM", &pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match self.child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    _ => break,
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn command_available(bin: &str) -> bool {
        let Some(paths) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&paths).any(|dir| {
            let candidate = dir.join(bin);
            candidate.is_file()
        })
    }

    fn query_atspi_bus_address() -> Option<String> {
        let out = Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply=literal",
                "--dest=org.a11y.Bus",
                "/org/a11y/bus",
                "org.a11y.Bus.GetAddress",
            ])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let addr = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        addr.contains("unix:path=").then_some(addr)
    }

    fn spawn_atspi_launcher() -> ChildGuard {
        for path in [
            "/usr/libexec/at-spi-bus-launcher",
            "/usr/lib/at-spi2-core/at-spi-bus-launcher",
        ] {
            if std::path::Path::new(path).is_file() {
                let child = Command::new(path)
                    .arg("--launch-immediately")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap_or_else(|e| panic!("failed to spawn {path}: {e}"));
                return ChildGuard { child };
            }
        }
        panic!(
            "at-spi-bus-launcher not found at /usr/libexec/at-spi-bus-launcher or /usr/lib/at-spi2-core/at-spi-bus-launcher"
        );
    }

    fn dbus_send_call(
        bus_addr: &str,
        dest: &str,
        path: &str,
        method: &str,
        args: &[&str],
    ) -> std::process::Output {
        let mut cmd = Command::new("dbus-send");
        cmd.arg(format!("--bus={bus_addr}"))
            .arg("--print-reply")
            .arg(format!("--dest={dest}"))
            .arg(path)
            .arg(method)
            .args(args);
        cmd.output().expect("failed to execute dbus-send")
    }

    /// Returns `true` when the live AT-SPI2 bus E2E executed and passed, or `false` only on an
    /// unprovisioned local environment without `FORMA_REQUIRE_LIVE_ATSPI=1`.
    pub fn run(reexec_nocapture: bool) -> bool {
        let require_live = std::env::var("FORMA_REQUIRE_LIVE_ATSPI").as_deref() == Ok("1");
        let existing_atspi = std::env::var("AT_SPI_BUS_ADDRESS")
            .ok()
            .filter(|s| !s.is_empty());
        let existing_session = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .filter(|s| !s.is_empty());

        if existing_atspi.is_none() && existing_session.is_none() {
            if std::env::var("FORMA_ATSPI_REEXEC").as_deref() == Ok("1") {
                panic!("dbus-run-session re-exec did not export DBUS_SESSION_BUS_ADDRESS");
            }
            if !command_available("dbus-run-session") {
                if require_live {
                    panic!(
                        "FORMA_REQUIRE_LIVE_ATSPI=1 but dbus-run-session is not installed on PATH"
                    );
                }
                eprintln!(
                    "SKIPPED (dbus-run-session not installed; CI requires FORMA_REQUIRE_LIVE_ATSPI=1)"
                );
                return false;
            }
            let exe = std::env::current_exe().expect("current_exe");
            let mut cmd = Command::new("dbus-run-session");
            cmd.arg("--").arg(exe);
            if reexec_nocapture {
                cmd.arg("--nocapture");
            }
            cmd.env("FORMA_ATSPI_REEXEC", "1");
            if require_live {
                cmd.env("FORMA_REQUIRE_LIVE_ATSPI", "1");
            }
            let status = cmd.status().expect("failed to exec dbus-run-session");
            assert!(
                status.success(),
                "dbus-run-session child live_ax_attach_e2e failed: {status}"
            );
            return true;
        }

        assert!(
            command_available("dbus-send"),
            "dbus-send must be installed to probe live AT-SPI2 bus"
        );

        let mut _launcher: Option<ChildGuard> = None;
        let (atspi_addr, via_env) = if let Some(addr) = existing_atspi {
            assert!(
                addr.contains("unix:path="),
                "AT_SPI_BUS_ADDRESS must use unix:path=, got: {addr}"
            );
            (addr, true)
        } else if let Some(addr) = query_atspi_bus_address() {
            (addr, false)
        } else {
            _launcher = Some(spawn_atspi_launcher());
            let deadline = Instant::now() + Duration::from_secs(5);
            let addr = loop {
                if let Some(a) = query_atspi_bus_address() {
                    break a;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for org.a11y.Bus.GetAddress to return unix:path= after spawning at-spi-bus-launcher"
                );
                std::thread::sleep(Duration::from_millis(50));
            };
            (addr, false)
        };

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
        let title_node = engine
            .ax()
            .entries()
            .find(|(_, entry)| entry.name == "Live App")
            .map(|(node, _)| node)
            .expect("Live App title node registered");
        let btn_node = engine
            .ax()
            .entries()
            .find(|(_, entry)| entry.role == Role::Button && entry.name == "Save Changes")
            .map(|(node, _)| node)
            .expect("Save Changes button registered");
        engine
            .set_ax_relation(btn_node, AxRelation::LabelledBy, Some(title_node))
            .unwrap();
        engine.set_focus(Some(btn_node)).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        let v4_bytes = engine
            .take_encoded_ax_update()
            .expect("encoded AccessKit v4 tree update");

        let bus_name = format!("org.formaui.AtSpiE2E.P{}", std::process::id());
        let cfg = AtSpiBridgeConfig::new().with_bus_name(Some(bus_name.clone()));
        let bridge = if via_env {
            AtSpiDbusBridge::connect_from_env(cfg)
        } else {
            AtSpiDbusBridge::connect_address(&atspi_addr, cfg)
        }
        .expect("connect live AT-SPI2 D-Bus bridge");
        bridge
            .apply_accesskit(&v4_bytes)
            .expect("apply AccessKit v4 update to AT-SPI2 bridge");

        let btn_path = node_object_path(pack_node(btn_node));
        let title_path = node_object_path(pack_node(title_node));

        let children_out = dbus_send_call(
            &atspi_addr,
            &bus_name,
            ATSPI_ROOT_PATH,
            "org.a11y.atspi.Accessible.GetChildren",
            &[],
        );
        assert!(
            children_out.status.success(),
            "GetChildren stderr: {}",
            String::from_utf8_lossy(&children_out.stderr)
        );
        let children_stdout = String::from_utf8_lossy(&children_out.stdout);
        assert!(
            children_stdout.contains(&btn_path) && children_stdout.contains(&title_path),
            "GetChildren missing expected node paths ({btn_path}, {title_path}):\n{children_stdout}"
        );

        let role_out = dbus_send_call(
            &atspi_addr,
            &bus_name,
            &btn_path,
            "org.a11y.atspi.Accessible.GetRole",
            &[],
        );
        assert!(
            role_out.status.success(),
            "GetRole stderr: {}",
            String::from_utf8_lossy(&role_out.stderr)
        );
        let role_stdout = String::from_utf8_lossy(&role_out.stdout);
        assert!(
            role_stdout.contains("uint32 43"),
            "expected ATSPI_ROLE_PUSH_BUTTON (43):\n{role_stdout}"
        );

        let name_out = dbus_send_call(
            &atspi_addr,
            &bus_name,
            &btn_path,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.a11y.atspi.Accessible", "string:Name"],
        );
        assert!(
            name_out.status.success(),
            "Properties.Get(Name) stderr: {}",
            String::from_utf8_lossy(&name_out.stderr)
        );
        let name_stdout = String::from_utf8_lossy(&name_out.stdout);
        assert!(
            name_stdout.contains("string \"Save Changes\""),
            "expected Name \"Save Changes\":\n{name_stdout}"
        );

        let rel_out = dbus_send_call(
            &atspi_addr,
            &bus_name,
            &btn_path,
            "org.a11y.atspi.Accessible.GetRelationSet",
            &[],
        );
        assert!(
            rel_out.status.success(),
            "GetRelationSet stderr: {}",
            String::from_utf8_lossy(&rel_out.stderr)
        );
        let rel_stdout = String::from_utf8_lossy(&rel_out.stdout);
        assert!(
            rel_stdout.contains(&format!("uint32 {ATSPI_RELATION_LABELLED_BY}"))
                && rel_stdout.contains(&title_path),
            "expected LabelledBy ({ATSPI_RELATION_LABELLED_BY}) -> {title_path}:\n{rel_stdout}"
        );

        let attrs_out = dbus_send_call(
            &atspi_addr,
            &bus_name,
            &btn_path,
            "org.a11y.atspi.Accessible.GetAttributes",
            &[],
        );
        assert!(
            attrs_out.status.success(),
            "GetAttributes stderr: {}",
            String::from_utf8_lossy(&attrs_out.stderr)
        );
        let attrs_stdout = String::from_utf8_lossy(&attrs_out.stdout);
        assert!(
            attrs_stdout.contains("string \"live\""),
            "expected \"live\" attribute:\n{attrs_stdout}"
        );

        let do_ok = dbus_send_call(
            &atspi_addr,
            &bus_name,
            &btn_path,
            "org.a11y.atspi.Action.DoAction",
            &["int32:0"],
        );
        assert!(
            do_ok.status.success(),
            "DoAction(0) stderr: {}",
            String::from_utf8_lossy(&do_ok.stderr)
        );
        let do_ok_stdout = String::from_utf8_lossy(&do_ok.stdout);
        assert!(
            do_ok_stdout.contains("boolean true"),
            "expected DoAction(0) boolean true:\n{do_ok_stdout}"
        );
        let action_deadline = Instant::now() + Duration::from_millis(500);
        let actions = loop {
            let drained = bridge.take_semantic_actions();
            if !drained.is_empty() || Instant::now() >= action_deadline {
                break drained;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(actions, vec![(btn_node, AxAction::Press)]);

        let do_bad = dbus_send_call(
            &atspi_addr,
            &bus_name,
            &btn_path,
            "org.a11y.atspi.Action.DoAction",
            &["int32:99"],
        );
        assert!(
            do_bad.status.success(),
            "DoAction(99) stderr: {}",
            String::from_utf8_lossy(&do_bad.stderr)
        );
        assert!(
            String::from_utf8_lossy(&do_bad.stdout).contains("boolean false"),
            "expected DoAction(99) boolean false"
        );
        assert!(bridge.take_semantic_actions().is_empty());

        let stale = dbus_send_call(
            &atspi_addr,
            &bus_name,
            "/org/a11y/atspi/accessible/999999999",
            "org.a11y.atspi.Accessible.GetRole",
            &[],
        );
        assert!(!stale.status.success(), "expected UnknownObject error");
        let stale_stderr = String::from_utf8_lossy(&stale.stderr);
        assert!(
            stale_stderr.contains("org.freedesktop.DBus.Error.UnknownObject"),
            "expected UnknownObject stderr, got:\n{stale_stderr}"
        );

        let drop_start = Instant::now();
        drop(bridge);
        assert!(
            drop_start.elapsed() < Duration::from_millis(500),
            "AtSpiDbusBridge::drop took {:?}",
            drop_start.elapsed()
        );
        drop(_launcher);
        true
    }
}

#[cfg(target_os = "macos")]
fn run_macos_nsaccessibility_live_e2e() {
    use forma_kernel::{AccessKitTreeUpdate, ColorRole, ReactiveGraph, Role};
    use forma_platform::macos::{
        MacSurface, MainThreadMarker, ax_probe_voiceover_and_parent_cycle,
    };
    use forma_runtime::{AxAction, FrameEngine, Size, Surface, WindowSpec};
    use forma_rust_dsl::{Button, Checkbox, Direction, Element, Text, View, mount, sync_semantics};

    let mtm = MainThreadMarker::new()
        .expect("live_ax_attach_e2e must run on main thread on macOS (harness = false)");
    let mut surface = MacSurface::new(mtm);
    let win_id = surface
        .open(&WindowSpec {
            title: String::from("live-ax-e2e"),
            width: 640,
            height: 480,
            scale_factor: 1.0,
        })
        .expect("open headless MacSurface window");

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
        )
        .push(Checkbox::new("Accept Terms").checked(true).to_element());
    let mounted = mount(&mut engine, None, &View::Element(root_view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    let btn_node = engine
        .ax()
        .entries()
        .find(|(_, entry)| entry.role == Role::Button && entry.name == "Save Changes")
        .map(|(node, _)| node)
        .expect("Save Changes button registered");
    let cb_node = engine
        .ax()
        .entries()
        .find(|(_, entry)| entry.role == Role::Checkbox && entry.name == "Accept Terms")
        .map(|(node, _)| node)
        .expect("Accept Terms checkbox registered");
    engine.set_focus(Some(btn_node)).unwrap();
    engine.tick(&graph, mounted.root).unwrap();
    let serialized = engine
        .take_encoded_ax_update()
        .expect("encoded AccessKit v4 tree update");
    surface.apply_accesskit(&AccessKitTreeUpdate { serialized });

    let children = surface
        .query_ns_accessibility_tree(win_id)
        .expect("query live NSAccessibility tree");
    assert!(
        children.len() >= 2,
        "expected >= 2 NSAccessibility children, got {children:?}"
    );
    let btn_ident = format!("forma-ax-{}", pack_node(btn_node));
    let btn_snap = children
        .iter()
        .find(|c| c.identifier == btn_ident)
        .unwrap_or_else(|| panic!("missing button {btn_ident} in {children:?}"));
    assert_eq!(btn_snap.role, "AXButton");
    assert_eq!(btn_snap.label, "Save Changes");
    assert!(btn_snap.enabled);
    assert!(btn_snap.focused);
    assert!(btn_snap.parent_matches_container);

    let cb_ident = format!("forma-ax-{}", pack_node(cb_node));
    let cb_snap = children
        .iter()
        .find(|c| c.identifier == cb_ident)
        .unwrap_or_else(|| panic!("missing checkbox {cb_ident} in {children:?}"));
    assert_eq!(cb_snap.role, "AXCheckBox");
    assert_eq!(cb_snap.value.as_deref(), Some("1"));

    surface
        .perform_ns_accessibility_press(win_id, &btn_ident)
        .expect("perform accessibilityPerformPress");
    assert_eq!(
        surface.take_semantic_actions(),
        vec![(btn_node, AxAction::Press)]
    );

    surface.close(win_id).expect("close MacSurface window");
    let post_close = surface
        .query_ns_accessibility_tree(win_id)
        .expect("post-close query returns empty Vec");
    assert!(
        post_close.is_empty(),
        "expected zero NSAccessibility children after close, got {post_close:?}"
    );

    ax_probe_voiceover_and_parent_cycle(mtm).expect("ax_probe_voiceover_and_parent_cycle");
}

#[cfg(target_os = "windows")]
fn run_windows_uia_live_e2e() {
    use forma_kernel::{ColorRole, ReactiveGraph, Role};
    use forma_platform::win32::Win32Surface;
    use forma_runtime::{AxAction, FrameEngine, Size, Surface, WindowSpec};
    use forma_rust_dsl::{Button, Direction, Element, Text, View, mount, sync_semantics};

    let mut surface = Win32Surface::new().expect("init Win32Surface");
    let win_id = surface
        .open(&WindowSpec {
            title: String::from("live-ax-e2e"),
            width: 640,
            height: 480,
            scale_factor: 1.0,
        })
        .expect("open Win32Surface window");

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
        .expect("Save Changes button registered");
    engine.set_focus(Some(btn_node)).unwrap();
    engine.tick(&graph, mounted.root).unwrap();
    let serialized = engine
        .take_encoded_ax_update()
        .expect("encoded AccessKit v4 tree update");
    surface
        .apply_accesskit(&serialized)
        .expect("apply_accesskit");

    let probe = surface
        .probe_uia_simple_and_invoke(win_id)
        .expect("probe IRawElementProviderSimple + IInvokeProvider");
    assert!(
        probe.wm_getobject_nonzero,
        "WM_GETOBJECT must return non-zero UIA provider token"
    );
    assert_eq!(probe.name, "Save Changes");
    assert_eq!(probe.control_type_id, 50000);
    assert!(probe.is_enabled);
    assert_eq!(
        probe.invoke_hr, 0,
        "IInvokeProvider::Invoke must return S_OK"
    );

    surface.pump_os();
    let packed = pack_node(btn_node);
    assert_eq!(
        surface.take_semantic_actions(&[packed]),
        vec![(btn_node, AxAction::Press)]
    );

    surface.close(win_id).expect("close Win32Surface window");
}

fn main() {
    let mut nocapture = false;
    for arg in std::env::args().skip(1) {
        if arg == "--nocapture" {
            nocapture = true;
        } else {
            eprintln!("live_ax_attach_e2e: unexpected argument: {arg}");
            std::process::exit(2);
        }
    }
    let _ = nocapture;
    let is_reexec = std::env::var("FORMA_ATSPI_REEXEC").as_deref() == Ok("1");
    let mut passed = 0usize;

    if !is_reexec {
        run_live_ax_bridge_tcp_unix_pipe_e2e();
        passed += 1;
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        if linux_atspi_e2e::run(nocapture) {
            passed += 1;
        }
    }

    #[cfg(target_os = "macos")]
    {
        run_macos_nsaccessibility_live_e2e();
        passed += 1;
    }

    #[cfg(target_os = "windows")]
    {
        run_windows_uia_live_e2e();
        passed += 1;
    }

    println!("live_ax_attach_e2e: {passed}/{passed} passed");
}
