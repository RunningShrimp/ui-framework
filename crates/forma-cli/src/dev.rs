//! `forma dev`: zero-dependency mtime watcher with Forma-TS stateful hot reload (`SPEC-V2-05` §3.2.1).
//!
//! - Uses stdlib `std::fs::metadata().modified()` polling (default `200 ms`, zero new deps).
//! - Forma-TS / DTCG token changes snapshot keyed signals via `hot_reload.snapshot_signals`,
//!   issue `hot_reload.reload`, and restore matching `(scope_id, key, type_tag)` entries while
//!   preserving the previous healthy frame on error.
//! - Rust source changes trigger incremental `cargo build` and restart preserving `--attach-port`.
//! - `--workbench` spawns the outer `forma-workbench` binary (`cargo run -p forma-workbench`)
//!   without linking it into `forma-cli`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime};

use clap::{Args, Parser};
use serde_json::{Value, json};

use crate::attach::{
    self, AttachTarget, DEFAULT_ATTACH_TOKEN_ENV, ProtocolSession, SignalSnapshotWire,
};
use crate::{CliError, EXIT_IO, EXIT_OK, EXIT_USAGE};

/// CLI arguments for `forma dev` (`clap` derive).
#[derive(Args, Clone, Debug, PartialEq, Eq)]
pub struct DevArgs {
    /// Directories watched recursively for source, script, and token changes (repeatable).
    #[arg(long = "watch", value_name = "DIR")]
    pub watch: Vec<PathBuf>,
    /// Loopback TCP attach port preserved across Rust rebuild restarts.
    #[arg(long = "attach-port", value_name = "PORT")]
    pub attach_port: Option<u16>,
    /// Recursive mtime polling interval in milliseconds.
    #[arg(long = "poll-ms", default_value_t = DEFAULT_POLL_INTERVAL_MS, value_name = "MS")]
    pub poll_ms: u64,
    /// Enable MCP endpoint hint/flag when spawning managed child processes.
    #[arg(long = "mcp")]
    pub mcp: bool,
    /// Spawn outer `forma-workbench` binary instead of a bare dev watcher.
    #[arg(long = "workbench")]
    pub workbench: bool,
    /// Export component `llms-api.md` cache via `forma-workbench`.
    #[arg(long = "export-llms", value_name = "DIR")]
    pub export_llms: Option<PathBuf>,
    /// Attach over `unix://<path>` or loopback `tcp://<host:port>`.
    #[arg(long = "attach", value_name = "URI")]
    pub attach: Option<String>,
    /// Headless driver executable path.
    #[arg(long = "bin", value_name = "PATH")]
    pub bin: Option<PathBuf>,
    /// Environment variable holding the Bearer token.
    #[arg(long = "token-env", value_name = "VAR")]
    pub token_env: Option<String>,
    /// Additional argument passed to `--bin` (repeatable).
    #[arg(long = "arg", value_name = "VAL")]
    pub arg: Vec<String>,
}

/// Default recursive mtime polling interval in milliseconds (`ADR-024`).
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 200;
/// Maximum directory recursion depth for the mtime watcher (guards against deep trees).
pub const MAX_WATCH_DEPTH: usize = 32;

/// Configuration for `forma dev`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevConfig {
    /// Directories watched recursively for source, script, and token changes.
    pub watch_dirs: Vec<PathBuf>,
    /// Explicit live app endpoint for `hot_reload.*` operations.
    pub attach: Option<AttachTarget>,
    /// Loopback TCP attach port preserved across Rust rebuild restarts.
    pub attach_port: Option<u16>,
    /// Enable MCP endpoint hint/flag when spawning managed child processes.
    pub mcp: bool,
    /// Spawn outer `forma-workbench` binary instead of a bare dev watcher.
    pub workbench: bool,
    /// Recursive mtime polling interval in milliseconds.
    pub poll_interval_ms: u64,
    /// Optional path to export component `llms-api.md` cache via `forma-workbench`.
    pub export_llms: Option<PathBuf>,
}

impl Default for DevConfig {
    fn default() -> Self {
        Self {
            watch_dirs: vec![PathBuf::from("src")],
            attach: None,
            attach_port: None,
            mcp: false,
            workbench: false,
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
            export_llms: None,
        }
    }
}

/// Classification of a detected filesystem modification.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Forma-TS / JS / FUIC script candidate for stateful hot reload.
    TsScript,
    /// W3C DTCG design token file (`*.dtcg.json` / `tokens.json`).
    Tokens,
    /// Rust source or `Cargo.toml` requiring incremental rebuild + restart.
    RustSource,
}

/// Single detected file modification produced by [`poll_changes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    /// Path to the newly created or modified file.
    pub path: PathBuf,
    /// Classified change kind.
    pub kind: ChangeKind,
}

/// Captured modification timestamps for watched directories.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MtimeSnapshot {
    entries: BTreeMap<PathBuf, SystemTime>,
}

impl MtimeSnapshot {
    /// Construct an empty snapshot.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Capture modification timestamps for all classified files under `dirs`.
    #[must_use]
    pub fn capture(dirs: &[PathBuf]) -> Self {
        let mut entries = BTreeMap::new();
        for dir in dirs {
            collect_mtimes(dir, 0, &mut entries);
        }
        Self { entries }
    }

    /// Number of tracked files in this snapshot.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no tracked files are present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Result of attempting a stateful Forma-TS hot reload over MCP JSON-RPC 2.0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReloadSummary {
    /// Script or token file passed to `hot_reload.reload`.
    pub script_path: PathBuf,
    /// Number of keyed signals restored after reload.
    pub restored: usize,
    /// Number of keyed signals skipped (missing key, invalid JSON, or `type_tag` mismatch).
    pub skipped: usize,
    /// `true` when reload failed and the host kept its previous healthy frame.
    pub kept_previous_frame: bool,
    /// Diagnostic error message when reload failed.
    pub error: Option<String>,
}

/// Classify a file path into [`ChangeKind`], returning `None` for unwatched file types.
#[must_use]
pub fn classify_change(path: &Path) -> Option<ChangeKind> {
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if file_name.ends_with(".dtcg.json") || file_name == "tokens.json" {
        return Some(ChangeKind::Tokens);
    }
    if file_name == "Cargo.toml" {
        return Some(ChangeKind::RustSource);
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some("ts" | "tsx" | "js" | "mjs" | "fuic") => Some(ChangeKind::TsScript),
        Some("rs") => Some(ChangeKind::RustSource),
        _ => None,
    }
}

fn should_skip_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some("target" | ".git" | "node_modules" | ".forma")
    )
}

fn collect_mtimes(root: &Path, depth: usize, out: &mut BTreeMap<PathBuf, SystemTime>) {
    if depth > MAX_WATCH_DEPTH {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(root) else {
        return;
    };
    // Never follow symlinks: prevents directory cycles (e.g. `src/loop -> .`) and out-of-tree walks.
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_file() {
        if classify_change(root).is_some()
            && let Ok(modified) = meta.modified()
        {
            out.insert(root.to_path_buf(), modified);
        }
        return;
    }
    if !meta.is_dir() || should_skip_dir(root) {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        collect_mtimes(&entry.path(), depth + 1, out);
    }
}

/// Diff `dirs` against `prev`, update `prev` in place, and return classified changes in sorted order.
pub fn poll_changes(prev: &mut MtimeSnapshot, dirs: &[PathBuf]) -> Vec<FileChange> {
    let current = MtimeSnapshot::capture(dirs);
    let mut changes = Vec::new();
    for (path, mtime) in &current.entries {
        let changed = match prev.entries.get(path) {
            Some(old) => mtime > old,
            None => true,
        };
        if changed && let Some(kind) = classify_change(path) {
            changes.push(FileChange {
                path: path.clone(),
                kind,
            });
        }
    }
    *prev = current;
    changes
}

fn parse_snapshot_reply(value: Value) -> Result<SignalSnapshotWire, CliError> {
    let candidate = value.get("snapshot").cloned().unwrap_or(value);
    serde_json::from_value(candidate)
        .map_err(|err| CliError::new(EXIT_IO, format!("malformed signal snapshot: {err}")))
}

fn failed_reload(script_path: &Path, skipped: usize, error: String) -> ReloadSummary {
    ReloadSummary {
        script_path: script_path.to_path_buf(),
        restored: 0,
        skipped,
        kept_previous_frame: true,
        error: Some(error),
    }
}

/// Perform stateful hot reload over a single MCP JSON-RPC 2.0 session
/// (`ProtocolSession` reuses one TCP socket, Unix socket, or `PersistentDriver` process):
/// 1. `hot_reload.snapshot_signals`
/// 2. `hot_reload.reload`
/// 3. `hot_reload.restore_signals`
///
/// Any read/protocol/syntax failure preserves the previous healthy frame and returns
/// [`ReloadSummary`] with `kept_previous_frame: true` and `error: Some(...)` without panicking.
pub fn reload_ts_via_attach(
    target: &AttachTarget,
    script_path: &Path,
) -> Result<ReloadSummary, CliError> {
    let source = match fs::read_to_string(script_path) {
        Ok(text) => text,
        Err(err) => {
            return Ok(failed_reload(
                script_path,
                0,
                format!("read `{}`: {err}", script_path.display()),
            ));
        }
    };

    let mut session = match ProtocolSession::connect(target) {
        Ok(session) => session,
        Err(err) => return Ok(failed_reload(script_path, 0, err.message)),
    };

    let snapshot_reply = match session.send_request("hot_reload.snapshot_signals", json!({})) {
        Ok(reply) => reply,
        Err(err) => return Ok(failed_reload(script_path, 0, err.message)),
    };
    let snapshot = match parse_snapshot_reply(snapshot_reply) {
        Ok(snap) => snap,
        Err(err) => return Ok(failed_reload(script_path, 0, err.message)),
    };

    let reload_params = json!({
        "path": script_path.display().to_string(),
        "source": source,
    });
    if let Err(err) = session.send_request("hot_reload.reload", reload_params) {
        return Ok(failed_reload(
            script_path,
            snapshot.entries.len(),
            err.message,
        ));
    }

    let restore_reply = match session.send_request(
        "hot_reload.restore_signals",
        json!({ "snapshot": snapshot }),
    ) {
        Ok(reply) => reply,
        Err(err) => {
            return Ok(ReloadSummary {
                script_path: script_path.to_path_buf(),
                restored: 0,
                skipped: snapshot.entries.len(),
                kept_previous_frame: false,
                error: Some(err.message),
            });
        }
    };

    let restored = restore_reply
        .get("restored")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    let skipped = restore_reply
        .get("skipped")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);

    Ok(ReloadSummary {
        script_path: script_path.to_path_buf(),
        restored,
        skipped,
        kept_previous_frame: false,
        error: None,
    })
}

/// Validate [`DevConfig`].
pub fn validate(cfg: &DevConfig) -> Result<(), String> {
    if cfg.poll_interval_ms == 0 {
        return Err("--poll-ms must be >= 1".into());
    }
    if cfg.watch_dirs.is_empty() && !cfg.workbench {
        return Err("at least one --watch directory is required".into());
    }
    Ok(())
}

/// Convert parsed [`DevArgs`] into [`DevConfig`].
pub fn config_from_args(parsed: DevArgs) -> Result<DevConfig, CliError> {
    if parsed.attach_port == Some(0) {
        return Err(CliError::usage("invalid --attach-port `0`"));
    }
    let mut cfg = DevConfig {
        watch_dirs: if parsed.watch.is_empty() {
            vec![PathBuf::from("src")]
        } else {
            parsed.watch
        },
        attach: None,
        attach_port: parsed.attach_port,
        mcp: parsed.mcp,
        workbench: parsed.workbench,
        poll_interval_ms: parsed.poll_ms,
        export_llms: parsed.export_llms,
    };
    let target_args = attach::TargetArgs {
        attach: parsed.attach,
        bin: parsed.bin,
        story: None,
        token_env: parsed.token_env,
        arg: parsed.arg,
    };
    if !target_args.is_empty() {
        cfg.attach = Some(attach::resolve_target(&target_args)?);
    } else if let Some(port) = cfg.attach_port {
        cfg.attach = Some(AttachTarget::LoopbackTcp {
            addr: format!("127.0.0.1:{port}"),
            token_env: DEFAULT_ATTACH_TOKEN_ENV.to_owned(),
        });
    }
    validate(&cfg).map_err(|msg| CliError::new(EXIT_USAGE, msg))?;
    Ok(cfg)
}

/// Parse CLI arguments for `forma dev` via `clap`.
pub fn parse_args(args: &[String]) -> Result<DevConfig, CliError> {
    #[derive(Parser)]
    #[command(no_binary_name = true)]
    struct Wrapper {
        #[command(flatten)]
        args: DevArgs,
    }

    let parsed = Wrapper::try_parse_from(args)
        .map_err(|err| CliError::usage(err.to_string().trim_end().to_owned()))?;
    config_from_args(parsed.args)
}

/// Build the `cargo run -p forma-workbench` command with only supported workbench flags.
fn build_workbench_command(cfg: &DevConfig) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.args(["run", "-p", "forma-workbench", "--"]);
    // forma-workbench does not support --attach-port or --mcp; forward only supported flags.
    if let Some(export_dir) = &cfg.export_llms {
        cmd.args(["--export-llms", &export_dir.display().to_string()]);
    }
    cmd
}

fn spawn_workbench(cfg: &DevConfig) -> Result<i32, CliError> {
    let mut cmd = build_workbench_command(cfg);
    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|err| CliError::new(EXIT_IO, format!("spawn forma-workbench: {err}")))?;
    Ok(status.code().unwrap_or(EXIT_IO))
}

/// RAII guard for a restarted Rust app child process so early returns or unwinds never orphan it.
struct ManagedChild(Option<Child>);

impl ManagedChild {
    fn kill_and_wait(&mut self) {
        if let Some(mut running) = self.0.take() {
            let _ = running.kill();
            let _ = running.wait();
        }
    }

    fn replace(&mut self, next: Child) {
        self.kill_and_wait();
        self.0 = Some(next);
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

fn rebuild_and_restart(cfg: &DevConfig, child: &mut ManagedChild) -> Result<(), CliError> {
    let status = Command::new("cargo")
        .arg("build")
        .status()
        .map_err(|err| CliError::new(EXIT_IO, format!("run cargo build: {err}")))?;
    if !status.success() {
        return Err(CliError::new(EXIT_IO, "incremental cargo build failed"));
    }
    child.kill_and_wait();
    if let Some(AttachTarget::HeadlessDriver { binary, args }) = &cfg.attach {
        let mut cmd = Command::new(binary);
        cmd.args(args);
        if let Some(port) = cfg.attach_port {
            cmd.env("FORMA_ATTACH_PORT", port.to_string());
        }
        let next = cmd.spawn().map_err(|err| {
            CliError::new(EXIT_IO, format!("restart {}: {err}", binary.display()))
        })?;
        child.replace(next);
    }
    Ok(())
}

/// Run the `forma dev` loop (or delegate to `forma-workbench` when `--workbench` is set).
///
/// TS/token hot reload always routes through `cfg.attach` via [`reload_ts_via_attach`].
/// `managed_child` tracks restarted Rust app binaries (preserving `FORMA_ATTACH_PORT`) and is
/// killed/reaped automatically on drop; it is not treated as a stdio TS hot-reload driver pipe.
pub fn run_dev(cfg: &DevConfig) -> Result<(String, i32), CliError> {
    validate(cfg).map_err(CliError::usage)?;
    if cfg.workbench {
        let code = spawn_workbench(cfg)?;
        return Ok((String::new(), code));
    }

    let mut snapshot = MtimeSnapshot::capture(&cfg.watch_dirs);
    let mut managed_child = ManagedChild(None);
    let interval = Duration::from_millis(cfg.poll_interval_ms);

    loop {
        thread::sleep(interval);
        let changes = poll_changes(&mut snapshot, &cfg.watch_dirs);
        if changes.is_empty() {
            continue;
        }
        let mut needs_rust_rebuild = false;
        for change in changes {
            match change.kind {
                ChangeKind::TsScript | ChangeKind::Tokens => {
                    if let Some(target) = &cfg.attach {
                        let summary = reload_ts_via_attach(target, &change.path)?;
                        if let Some(err) = summary.error {
                            let frame_note = if summary.kept_previous_frame {
                                "kept previous frame"
                            } else {
                                "previous frame NOT kept"
                            };
                            eprintln!(
                                "forma dev: reload failed for {} ({frame_note}): {err}",
                                summary.script_path.display()
                            );
                        } else {
                            eprintln!(
                                "forma dev: reloaded {} (restored={}, skipped={})",
                                summary.script_path.display(),
                                summary.restored,
                                summary.skipped
                            );
                        }
                    } else {
                        eprintln!(
                            "forma dev: detected change {} (no --attach target configured)",
                            change.path.display()
                        );
                    }
                }
                ChangeKind::RustSource => {
                    needs_rust_rebuild = true;
                }
            }
        }
        if needs_rust_rebuild && let Err(err) = rebuild_and_restart(cfg, &mut managed_child) {
            eprintln!(
                "forma dev: rust rebuild failed (continuing watch): {}",
                err.message
            );
        }
    }
}

/// Format a brief startup line for tests and CLI output.
#[must_use]
pub fn format_startup_banner(cfg: &DevConfig) -> String {
    let dirs: Vec<String> = cfg
        .watch_dirs
        .iter()
        .map(|d| d.display().to_string())
        .collect();
    format!(
        "forma dev: watching [{}] every {}ms (workbench={})\n",
        dirs.join(", "),
        cfg.poll_interval_ms,
        cfg.workbench
    )
}

/// Execute `forma dev` from parsed CLI arguments.
pub fn run_from_args(args: &[String]) -> Result<(String, i32), CliError> {
    let cfg = parse_args(args)?;
    let banner = format_startup_banner(&cfg);
    eprint!("{banner}");
    let (_, code) = run_dev(&cfg)?;
    Ok((banner, code.max(EXIT_OK)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::io::{BufRead, BufReader, Write};
    #[cfg(unix)]
    use std::sync::Arc;
    #[cfg(unix)]
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::UNIX_EPOCH;

    static NEXT_DEV_TEMP_ID: AtomicUsize = AtomicUsize::new(1);

    fn temp_dir(prefix: &str) -> PathBuf {
        let id = NEXT_DEV_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("forma-dev-{prefix}-{id}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mtime_watcher_detects_ts_token_and_rust_changes_without_deps() {
        let dir = temp_dir("mtime");
        let ts_path = dir.join("app.ts");
        let tok_path = dir.join("brand.dtcg.json");
        let rs_path = dir.join("main.rs");

        fs::write(&ts_path, "export const count = 1;\n").unwrap();
        fs::write(&tok_path, "{\"$id\":\"brand\"}\n").unwrap();
        fs::write(&rs_path, "fn main() {}\n").unwrap();

        let mut snap = MtimeSnapshot::capture(std::slice::from_ref(&dir));
        assert_eq!(snap.len(), 3);
        assert!(poll_changes(&mut snap, std::slice::from_ref(&dir)).is_empty());

        // Sleep briefly to guarantee filesystem mtime advances across coarse clocks.
        thread::sleep(Duration::from_millis(25));
        let start = SystemTime::now();
        while fs::metadata(&ts_path).unwrap().modified().unwrap() <= snap.entries[&ts_path]
            && start.elapsed().unwrap() < Duration::from_secs(2)
        {
            fs::write(&ts_path, "export const count = 2;\n").unwrap();
            fs::write(&tok_path, "{\"$id\":\"brand\",\"v\":2}\n").unwrap();
            fs::write(&rs_path, "fn main() { let _ = 1; }\n").unwrap();
            thread::sleep(Duration::from_millis(15));
        }

        let changes = poll_changes(&mut snap, std::slice::from_ref(&dir));
        assert_eq!(changes.len(), 3, "{changes:?}");
        assert!(
            changes
                .iter()
                .any(|c| c.path == ts_path && c.kind == ChangeKind::TsScript)
        );
        assert!(
            changes
                .iter()
                .any(|c| c.path == tok_path && c.kind == ChangeKind::Tokens)
        );
        assert!(
            changes
                .iter()
                .any(|c| c.path == rs_path && c.kind == ChangeKind::RustSource)
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    fn spawn_mock_hot_reload_server(fail_reload: bool) -> (PathBuf, thread::JoinHandle<()>) {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        let id = NEXT_DEV_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let sock_path = PathBuf::from(format!("/tmp/fc-dev-{}-{id}.sock", std::process::id()));
        let _ = fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600)).unwrap();
        let fail = Arc::new(AtomicBool::new(fail_reload));
        let handle = thread::spawn(move || {
            let expected_ops = if fail.load(Ordering::Relaxed) { 3 } else { 4 };
            // Accept exactly ONE connection to verify single-session reuse.
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            for expected_id in 1..=expected_ops {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(req["jsonrpc"], "2.0");
                assert_eq!(req["id"].as_u64(), Some(expected_id as u64));
                let method = req["method"].as_str().unwrap_or("");
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": { "protocolVersion": "2025-03-26" }
                    }),
                    "hot_reload.snapshot_signals" => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": {
                            "schema_version": 1,
                            "entries": [
                                {
                                    "scope_id": "counter",
                                    "key": "count",
                                    "value_json": "42",
                                    "type_tag": "number"
                                },
                                {
                                    "scope_id": "counter",
                                    "key": "mode",
                                    "value_json": "\"dark\"",
                                    "type_tag": "string"
                                }
                            ]
                        }
                    }),
                    "hot_reload.reload" => {
                        if fail.load(Ordering::Relaxed) {
                            json!({
                                "jsonrpc": "2.0",
                                "id": req["id"],
                                "error": { "code": -32000, "message": "SyntaxError: unexpected token" }
                            })
                        } else {
                            json!({
                                "jsonrpc": "2.0",
                                "id": req["id"],
                                "result": { "reloaded": true }
                            })
                        }
                    }
                    "hot_reload.restore_signals" => {
                        let entries = req["params"]["snapshot"]["entries"].as_array().unwrap();
                        assert_eq!(entries.len(), 2);
                        let mut restored = 0usize;
                        let mut skipped = 0usize;
                        for entry in entries {
                            if entry["key"] == "count" && entry["type_tag"] == "number" {
                                restored += 1;
                            } else {
                                skipped += 1;
                            }
                        }
                        json!({
                            "jsonrpc": "2.0",
                            "id": req["id"],
                            "result": { "restored": restored, "skipped": skipped }
                        })
                    }
                    other => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "error": { "code": -32601, "message": format!("unexpected method {other}") }
                    }),
                };
                writeln!(stream, "{reply}").unwrap();
                stream.flush().unwrap();
            }
        });
        (sock_path, handle)
    }

    #[cfg(unix)]
    #[test]
    fn reload_ts_via_attach_keeps_healthy_frame_on_syntax_error_and_reports_skipped() {
        let dir = temp_dir("reload");
        let script = dir.join("app.ts");
        fs::write(&script, "export function render() { return null; }\n").unwrap();

        // (a) Valid reload restores matching signal and skips mismatched type_tag.
        let (ok_sock, ok_server) = spawn_mock_hot_reload_server(false);
        let ok_target = AttachTarget::UnixSocket {
            path: ok_sock.clone(),
            token: None,
        };
        let ok_summary = reload_ts_via_attach(&ok_target, &script).unwrap();
        ok_server.join().unwrap();
        let _ = fs::remove_file(&ok_sock);
        assert!(!ok_summary.kept_previous_frame);
        assert_eq!(ok_summary.error, None);
        assert_eq!(ok_summary.restored, 1);
        assert_eq!(ok_summary.skipped, 1);

        // (b) Syntax error preserves previous healthy frame without panicking or stopping watcher.
        let (err_sock, err_server) = spawn_mock_hot_reload_server(true);
        let err_target = AttachTarget::UnixSocket {
            path: err_sock.clone(),
            token: None,
        };
        let err_summary = reload_ts_via_attach(&err_target, &script).unwrap();
        err_server.join().unwrap();
        let _ = fs::remove_file(&err_sock);
        assert!(err_summary.kept_previous_frame);
        assert!(
            err_summary
                .error
                .as_deref()
                .unwrap_or("")
                .contains("SyntaxError"),
            "{:?}",
            err_summary.error
        );
        assert_eq!(err_summary.restored, 0);

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn reload_ts_via_attach_marks_frame_not_kept_when_restore_fails() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        let dir = temp_dir("reload-restore-fail");
        let script = dir.join("app.ts");
        fs::write(&script, "export function render() { return null; }\n").unwrap();

        let id = NEXT_DEV_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let sock_path = PathBuf::from(format!("/tmp/fc-dev-rf-{}-{id}.sock", std::process::id()));
        let _ = fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600)).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            for expected_id in 1..=4_u64 {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(req["jsonrpc"], "2.0");
                assert_eq!(req["id"].as_u64(), Some(expected_id));
                let method = req["method"].as_str().unwrap_or("");
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": { "protocolVersion": "2025-03-26" }
                    }),
                    "hot_reload.snapshot_signals" => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": {
                            "schema_version": 1,
                            "entries": [
                                { "scope_id": "s", "key": "a", "value_json": "1", "type_tag": "number" },
                                { "scope_id": "s", "key": "b", "value_json": "2", "type_tag": "number" }
                            ]
                        }
                    }),
                    "hot_reload.reload" => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": { "reloaded": true }
                    }),
                    "hot_reload.restore_signals" => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "error": { "code": -32000, "message": "restore failed: type mismatch" }
                    }),
                    other => json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "error": { "code": -32601, "message": format!("unexpected method {other}") }
                    }),
                };
                writeln!(stream, "{reply}").unwrap();
                stream.flush().unwrap();
            }
        });

        let target = AttachTarget::UnixSocket {
            path: sock_path.clone(),
            token: None,
        };
        let summary = reload_ts_via_attach(&target, &script).unwrap();
        server.join().unwrap();
        let _ = fs::remove_file(&sock_path);
        assert!(!summary.kept_previous_frame, "{summary:?}");
        assert_eq!(summary.restored, 0);
        assert_eq!(summary.skipped, 2);
        assert!(
            summary
                .error
                .as_deref()
                .unwrap_or("")
                .contains("restore failed"),
            "{:?}",
            summary.error
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn mtime_watcher_skips_symlink_cycles_and_respects_max_depth() {
        let dir = temp_dir("symlink");
        let outside = temp_dir("outside");
        let tracked = dir.join("app.ts");
        let outside_file = outside.join("secret.ts");
        fs::write(&tracked, "export const ok = true;\n").unwrap();
        fs::write(&outside_file, "export const secret = true;\n").unwrap();

        // Symlink cycle (`loop -> dir`) and out-of-tree escape (`escape -> outside`).
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("escape")).unwrap();

        // Nest deeper than MAX_WATCH_DEPTH.
        let mut deep = dir.clone();
        for i in 0..=(MAX_WATCH_DEPTH + 2) {
            deep.push(format!("d{i}"));
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("too_deep.ts"), "export const deep = true;\n").unwrap();

        let snap = MtimeSnapshot::capture(std::slice::from_ref(&dir));
        assert_eq!(
            snap.len(),
            1,
            "{:?}",
            snap.entries.keys().collect::<Vec<_>>()
        );
        assert!(snap.entries.contains_key(&tracked));

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(outside);
    }

    #[cfg(unix)]
    #[test]
    fn reload_ts_via_headless_driver_reuses_single_process() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("driver-session");
        let script = dir.join("app.ts");
        let log_file = dir.join("ops.log");
        let driver_path = dir.join("mock_driver.sh");
        fs::write(&script, "export const x = 1;\n").unwrap();
        let driver_src = format!(
            "#!/bin/sh\nwhile IFS= read -r line; do\n  case \"$line\" in\n    *initialize*)\n      printf '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":\"2025-03-26\"}}}}\\n'\n      ;;\n    *hot_reload.snapshot_signals*)\n      echo \"$$ snapshot\" >> \"{log}\"\n      printf '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"schema_version\":1,\"entries\":[{{\"scope_id\":\"s\",\"key\":\"k\",\"value_json\":\"1\",\"type_tag\":\"number\"}}]}}}}\\n'\n      ;;\n    *hot_reload.reload*)\n      echo \"$$ reload\" >> \"{log}\"\n      printf '{{\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{{\"reloaded\":true}}}}\\n'\n      ;;\n    *hot_reload.restore_signals*)\n      echo \"$$ restore\" >> \"{log}\"\n      printf '{{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{{\"restored\":1,\"skipped\":0}}}}\\n'\n      ;;\n  esac\ndone\n",
            log = log_file.display()
        );
        fs::write(&driver_path, driver_src).unwrap();
        let mut perms = fs::metadata(&driver_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&driver_path, perms).unwrap();

        let target = AttachTarget::HeadlessDriver {
            binary: driver_path,
            args: Vec::new(),
        };
        let summary = reload_ts_via_attach(&target, &script).unwrap();
        assert!(!summary.kept_previous_frame, "{summary:?}");
        assert_eq!(summary.restored, 1);
        assert_eq!(summary.skipped, 0);

        let lines: Vec<String> = fs::read_to_string(&log_file)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        let pids: Vec<&str> = lines
            .iter()
            .map(|l| l.split_whitespace().next().unwrap())
            .collect();
        assert_eq!(pids[0], pids[1], "{lines:?}");
        assert_eq!(pids[1], pids[2], "{lines:?}");

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn managed_child_kills_and_reaps_on_drop() {
        let child = Command::new("sh").args(["-c", "sleep 60"]).spawn().unwrap();
        let pid = child.id().to_string();
        {
            let _guard = ManagedChild(Some(child));
        }
        // After ManagedChild drops, the child process must already be killed and reaped.
        let status = Command::new("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "child pid {pid} still alive after drop");
    }

    #[test]
    fn workbench_command_omits_unsupported_flags_and_forwards_export_llms() {
        let cfg = parse_args(&[
            "--workbench".into(),
            "--attach-port".into(),
            "9345".into(),
            "--mcp".into(),
            "--export-llms".into(),
            ".forma/llms-cache".into(),
        ])
        .unwrap();
        let cmd = build_workbench_command(&cfg);
        let argv: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!argv.iter().any(|a| a == "--attach-port"), "{argv:?}");
        assert!(!argv.iter().any(|a| a == "--mcp"), "{argv:?}");
        assert!(
            argv.windows(2)
                .any(|w| w == ["--export-llms", ".forma/llms-cache"]),
            "{argv:?}"
        );
    }
}
