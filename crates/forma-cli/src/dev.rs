//! `forma dev`: zero-dependency mtime watcher for stateful hot reload, Rust rebuild/restart, and workbench launch (`SPEC-V2-05` §3.2.1, `SPEC-V4-05-R4`).
//!
//! - Uses stdlib `std::fs::metadata().modified()` polling (default `200 ms`, zero new deps).
//! - Rust source changes trigger incremental `cargo build` and restart preserving `--attach-port`.
//! - `.js`/`.mjs`/JS-compatible `.ts`/`.tsx`, `.fuic` binary IR, and DTCG `.json` changes dispatch
//!   `dev/reload_script` over the existing `forma attach` IPC transport (production `TsRuntime`
//!   executes JS only; `.ts`/`.tsx` syntax errors emit a JS-only diagnostic hint, and `.fuic`
//!   changes send rollback-safe `fuic_base64` frames).
//! - `--workbench` spawns the outer `forma-workbench` binary (`cargo run -p forma-workbench`)
//!   without linking it into `forma-cli`.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, SystemTime};

use clap::{Args, Parser};
use serde_json::{Map, Value, json};

use crate::attach::{self, AttachTarget, DEFAULT_ATTACH_TOKEN_ENV, ProtocolSession};
use crate::{CliError, EXIT_IO, EXIT_OK, EXIT_SECURITY, EXIT_USAGE};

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
/// JSON-RPC 2.0 method name for stateful hot reload (`SPEC-V4-05-R4`).
pub const METHOD_DEV_RELOAD_SCRIPT: &str = "dev/reload_script";
/// Maximum inline JS/TS bundle size accepted per reload (512 KiB; matches `forma-runtime-ts`).
pub const MAX_RELOAD_BUNDLE_BYTES: usize = 512 * 1024;
/// Maximum inline DTCG 2025.10 JSON override accepted per reload (128 KiB; matches `forma-runtime-ts`).
pub const MAX_RELOAD_DTCG_BYTES: usize = 128 * 1024;
/// Maximum raw `.fuic` v2 binary payload accepted per reload (512 KiB; base64 <= 699,052 B).
pub const MAX_RELOAD_FUIC_BYTES: usize = 512 * 1024;
/// Read/write timeout applied to `dev/reload_script` RPCs (matches `LiveAxBridge::REPLY_WAIT_TIMEOUT`).
pub const DEV_RELOAD_TIMEOUT: Duration = Duration::from_secs(5);

/// Result emitted by [`run_dev_with_events`] for structured logging and deterministic tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevReloadEvent {
    /// Changed file path label sent to the host (script path when script + tokens are batched).
    pub path: PathBuf,
    /// Classified change kind (`TsScript` or `Tokens`).
    pub kind: ChangeKind,
    /// RPC result JSON on transport success, or error message when dispatch/validation failed.
    pub outcome: Result<Value, String>,
}

/// Configuration for `forma dev`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevConfig {
    /// Directories watched recursively for source, script, and token changes.
    pub watch_dirs: Vec<PathBuf>,
    /// Explicit target restarted on Rust rebuilds.
    pub attach: Option<AttachTarget>,
    /// Loopback TCP attach port preserved across Rust rebuild restarts.
    pub attach_port: Option<u16>,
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
            workbench: false,
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
            export_llms: None,
        }
    }
}

/// Classification of a detected filesystem modification.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Forma-TS / JS script candidate for stateful hot reload.
    TsScript,
    /// Binary `FUIC` v2 IR frame for rollback-safe hot reload (`SPEC-V5-06-R4`).
    FuicIr,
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
    if is_fuic_path(path) {
        return Some(ChangeKind::FuicIr);
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some("ts" | "tsx" | "js" | "mjs") => Some(ChangeKind::TsScript),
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
    // forma-workbench does not support --attach-port; forward only supported flags.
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

/// Safely read a watched file bounded to `max_bytes`, rejecting symlinks, traversal escapes
/// outside `watch_roots`, and (on Unix) post-stat symlink swaps without `libc`/`unsafe`.
///
/// Note: Windows relies on `symlink_metadata`, `canonicalize`, and bounded read (no Unix `dev`/`ino`).
pub fn read_watched_file_bounded(
    path: &Path,
    watch_roots: &[PathBuf],
    max_bytes: usize,
) -> Result<String, CliError> {
    read_watched_file_opt(path, watch_roots, max_bytes)?.ok_or_else(|| {
        CliError::new(
            EXIT_IO,
            format!("watched file disappeared: {}", path.display()),
        )
    })
}

/// Safely read bounded raw bytes from a watched regular file inside `watch_roots`,
/// refusing symlinks, path swaps, and oversized files (`EXIT_SECURITY`).
pub fn read_watched_bytes_bounded(
    path: &Path,
    watch_roots: &[PathBuf],
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, CliError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(CliError::new(
                EXIT_IO,
                format!("stat {}: {err}", path.display()),
            ));
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "refusing to read symlink or non-regular file {}",
                path.display()
            ),
        ));
    }
    let canon = match fs::canonicalize(path) {
        Ok(p) => p,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(CliError::new(
                EXIT_IO,
                format!("canonicalize {}: {err}", path.display()),
            ));
        }
    };
    if !watch_roots.iter().any(|root| canon.starts_with(root)) {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "refusing to read {} outside configured watch roots",
                path.display()
            ),
        ));
    }
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(CliError::new(
                EXIT_IO,
                format!("open {}: {err}", path.display()),
            ));
        }
    };
    let file_meta = file
        .metadata()
        .map_err(|err| CliError::new(EXIT_IO, format!("fstat {}: {err}", path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.dev() != file_meta.dev() || meta.ino() != file_meta.ino() {
            return Err(CliError::new(
                EXIT_SECURITY,
                format!("refusing to read {} after path swap", path.display()),
            ));
        }
    }
    if file_meta.len() > max_bytes as u64 {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "watched file {} exceeds {max_bytes} byte limit",
                path.display()
            ),
        ));
    }
    let mut buf = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|err| CliError::new(EXIT_IO, format!("read {}: {err}", path.display())))?;
    if buf.len() > max_bytes {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "watched file {} exceeds {max_bytes} byte limit",
                path.display()
            ),
        ));
    }
    Ok(Some(buf))
}

fn read_watched_file_opt(
    path: &Path,
    watch_roots: &[PathBuf],
    max_bytes: usize,
) -> Result<Option<String>, CliError> {
    let Some(buf) = read_watched_bytes_bounded(path, watch_roots, max_bytes)? else {
        return Ok(None);
    };
    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| CliError::new(EXIT_IO, format!("read UTF-8 {}: {err}", path.display())))
}

fn send_reload_params(target: &AttachTarget, params: Value) -> Result<Value, CliError> {
    // Use `u64::MAX` for the preflight envelope check so actual session IDs never push past 1 MiB.
    let probe = json!({
        "jsonrpc": "2.0",
        "id": u64::MAX,
        "method": METHOD_DEV_RELOAD_SCRIPT,
        "params": &params,
    });
    let probe_len = serde_json::to_vec(&probe)
        .map_err(|err| CliError::usage(format!("encode dev/reload_script request: {err}")))?
        .len()
        .saturating_add(1);
    if probe_len > attach::MAX_PROTOCOL_LINE_BYTES {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "encoded dev/reload_script request ({probe_len} bytes) exceeds {} byte limit",
                attach::MAX_PROTOCOL_LINE_BYTES
            ),
        ));
    }
    let mut session = ProtocolSession::connect_with_timeout(target, DEV_RELOAD_TIMEOUT)?;
    session.send_request(METHOD_DEV_RELOAD_SCRIPT, params)
}

/// Send a rollback-safe `.fuic` v2 hot-reload RPC (`fuic_base64`) over `attach::ProtocolSession`.
pub fn send_reload_fuic(
    target: &AttachTarget,
    fuic_bytes: &[u8],
    path_label: Option<&str>,
) -> Result<Value, CliError> {
    use base64::Engine as _;

    if fuic_bytes.len() > MAX_RELOAD_FUIC_BYTES {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("fuic payload exceeds {MAX_RELOAD_FUIC_BYTES} byte limit"),
        ));
    }
    let mut params_obj = Map::new();
    params_obj.insert(
        "fuic_base64".to_owned(),
        Value::String(base64::engine::general_purpose::STANDARD.encode(fuic_bytes)),
    );
    if let Some(p) = path_label {
        params_obj.insert("path".to_owned(), Value::String(p.to_owned()));
    }
    send_reload_params(target, Value::Object(params_obj))
}

/// Send a single `dev/reload_script` RPC to `target` over `attach::ProtocolSession`
/// using [`DEV_RELOAD_TIMEOUT`] (`5s`), verifying the encoded JSON request fits within
/// [`attach::MAX_PROTOCOL_LINE_BYTES`] (`1 MiB`).
pub fn send_reload_script(
    target: &AttachTarget,
    bundle: Option<&str>,
    dtcg_json: Option<&str>,
    path_label: Option<&str>,
) -> Result<Value, CliError> {
    if bundle.is_none() && dtcg_json.is_none() {
        return Err(CliError::usage(
            "dev/reload_script requires at least one of bundle or dtcg_json",
        ));
    }
    if let Some(b) = bundle
        && b.len() > MAX_RELOAD_BUNDLE_BYTES
    {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("bundle exceeds {MAX_RELOAD_BUNDLE_BYTES} byte limit"),
        ));
    }
    if let Some(d) = dtcg_json
        && d.len() > MAX_RELOAD_DTCG_BYTES
    {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("dtcg_json exceeds {MAX_RELOAD_DTCG_BYTES} byte limit"),
        ));
    }
    let mut params_obj = Map::new();
    if let Some(b) = bundle {
        params_obj.insert("bundle".to_owned(), Value::String(b.to_owned()));
    }
    if let Some(d) = dtcg_json {
        params_obj.insert("dtcg_json".to_owned(), Value::String(d.to_owned()));
    }
    if let Some(p) = path_label {
        params_obj.insert("path".to_owned(), Value::String(p.to_owned()));
    }
    send_reload_params(target, Value::Object(params_obj))
}

fn canonical_watch_roots(watch_dirs: &[PathBuf]) -> Vec<PathBuf> {
    watch_dirs
        .iter()
        .filter_map(|dir| fs::canonicalize(dir).ok())
        .collect()
}

fn is_fuic_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("fuic"))
}

fn emit_reload_event(event_tx: Option<&SyncSender<DevReloadEvent>>, event: DevReloadEvent) {
    if let Some(tx) = event_tx {
        let _ = tx.send(event);
    }
}

fn log_reload_outcome(path: &Path, outcome: &Result<Value, String>) {
    match outcome {
        Ok(val) if val.get("ok").and_then(Value::as_bool) == Some(true) => {
            eprintln!(
                "forma dev: reloaded {} in {}ms (pid={}, restored={}, skipped={}, tokens_applied={})",
                path.display(),
                val.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0),
                val.get("pid").and_then(Value::as_u64).unwrap_or(0),
                val.get("restored").and_then(Value::as_u64).unwrap_or(0),
                val.get("skipped").and_then(Value::as_u64).unwrap_or(0),
                val.get("tokens_applied")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            );
        }
        Ok(val) => {
            let err_obj = val.get("error");
            let stage = err_obj
                .and_then(|e| e.get("stage"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let message = err_obj
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("reload rejected");
            let stack = err_obj
                .and_then(|e| e.get("stack"))
                .and_then(Value::as_str)
                .unwrap_or("");
            eprintln!(
                "forma dev: hot-reload error for {} [stage={stage}] in {}ms (pid={} kept alive): {message}",
                path.display(),
                val.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0),
                val.get("pid").and_then(Value::as_u64).unwrap_or(0),
            );
            if !stack.is_empty() {
                eprintln!("{stack}");
            }
        }
        Err(err) => {
            eprintln!(
                "forma dev: hot-reload failed for {} (continuing watch): {err}",
                path.display()
            );
        }
    }
}

fn dispatch_single_reload(
    target: &AttachTarget,
    path: PathBuf,
    kind: ChangeKind,
    bundle: Option<&str>,
    dtcg_json: Option<&str>,
    event_tx: Option<&SyncSender<DevReloadEvent>>,
) {
    let label = path.display().to_string();
    let outcome =
        send_reload_script(target, bundle, dtcg_json, Some(&label)).map_err(|e| e.message);
    log_reload_outcome(&path, &outcome);
    emit_reload_event(
        event_tx,
        DevReloadEvent {
            path,
            kind,
            outcome,
        },
    );
}

fn dispatch_dev_changes(
    cfg: &DevConfig,
    changes: &[FileChange],
    managed_child: &mut ManagedChild,
    event_tx: Option<&SyncSender<DevReloadEvent>>,
) {
    if changes.iter().any(|c| c.kind == ChangeKind::RustSource) {
        if let Err(err) = rebuild_and_restart(cfg, managed_child) {
            eprintln!(
                "forma dev: rust rebuild failed (continuing watch): {}",
                err.message
            );
        }
        return;
    }

    let mut text_scripts = Vec::new();
    let mut fuic_files = Vec::new();
    let mut token_files = Vec::new();
    for change in changes {
        match change.kind {
            ChangeKind::TsScript => text_scripts.push(change.path.clone()),
            ChangeKind::FuicIr => fuic_files.push(change.path.clone()),
            ChangeKind::Tokens => token_files.push(change.path.clone()),
            ChangeKind::RustSource => {}
        }
    }
    if text_scripts.is_empty() && fuic_files.is_empty() && token_files.is_empty() {
        return;
    }
    let Some(ref target) = cfg.attach else {
        for path in text_scripts
            .iter()
            .chain(fuic_files.iter())
            .chain(token_files.iter())
        {
            eprintln!(
                "forma dev: detected change {} (no --attach/--attach-port configured)",
                path.display()
            );
        }
        return;
    };

    let watch_roots = canonical_watch_roots(&cfg.watch_dirs);
    for path in fuic_files {
        let outcome = match read_watched_bytes_bounded(&path, &watch_roots, MAX_RELOAD_FUIC_BYTES) {
            Ok(Some(bytes)) => {
                let label = path.display().to_string();
                send_reload_fuic(target, &bytes, Some(&label)).map_err(|e| e.message)
            }
            Ok(None) => {
                eprintln!("forma dev: skipping vanished file {}", path.display());
                continue;
            }
            Err(err) => Err(err.message),
        };
        log_reload_outcome(&path, &outcome);
        emit_reload_event(
            event_tx,
            DevReloadEvent {
                path,
                kind: ChangeKind::FuicIr,
                outcome,
            },
        );
    }
    let mut ready_scripts: Vec<(PathBuf, String)> = Vec::new();
    for path in text_scripts {
        match read_watched_file_opt(&path, &watch_roots, MAX_RELOAD_BUNDLE_BYTES) {
            Ok(Some(content)) => ready_scripts.push((path, content)),
            Ok(None) => {
                eprintln!("forma dev: skipping vanished file {}", path.display());
            }
            Err(err) => {
                let outcome = Err(err.message);
                log_reload_outcome(&path, &outcome);
                emit_reload_event(
                    event_tx,
                    DevReloadEvent {
                        path,
                        kind: ChangeKind::TsScript,
                        outcome,
                    },
                );
            }
        }
    }
    let mut ready_tokens: Vec<(PathBuf, String)> = Vec::new();
    for path in token_files {
        match read_watched_file_opt(&path, &watch_roots, MAX_RELOAD_DTCG_BYTES) {
            Ok(Some(content)) => ready_tokens.push((path, content)),
            Ok(None) => {
                eprintln!("forma dev: skipping vanished file {}", path.display());
            }
            Err(err) => {
                let outcome = Err(err.message);
                log_reload_outcome(&path, &outcome);
                emit_reload_event(
                    event_tx,
                    DevReloadEvent {
                        path,
                        kind: ChangeKind::Tokens,
                        outcome,
                    },
                );
            }
        }
    }

    if !ready_scripts.is_empty() && !ready_tokens.is_empty() {
        let Some((last_script_path, last_script)) = ready_scripts.pop() else {
            return;
        };
        let Some((_last_tok_path, last_tok)) = ready_tokens.pop() else {
            return;
        };
        for (tok_path, tok_json) in ready_tokens {
            dispatch_single_reload(
                target,
                tok_path,
                ChangeKind::Tokens,
                None,
                Some(&tok_json),
                event_tx,
            );
        }
        for (script_path, script) in ready_scripts {
            dispatch_single_reload(
                target,
                script_path,
                ChangeKind::TsScript,
                Some(&script),
                None,
                event_tx,
            );
        }
        dispatch_single_reload(
            target,
            last_script_path,
            ChangeKind::TsScript,
            Some(&last_script),
            Some(&last_tok),
            event_tx,
        );
    } else {
        for (tok_path, tok_json) in ready_tokens {
            dispatch_single_reload(
                target,
                tok_path,
                ChangeKind::Tokens,
                None,
                Some(&tok_json),
                event_tx,
            );
        }
        for (script_path, script) in ready_scripts {
            dispatch_single_reload(
                target,
                script_path,
                ChangeKind::TsScript,
                Some(&script),
                None,
                event_tx,
            );
        }
    }
}

/// Run the `forma dev` watcher until `stop_rx` receives or disconnects.
///
/// Handles `cfg.workbench == true` early (before canonicalizing watch dirs or signaling
/// `ready_tx`), signals `ready_tx` (ignoring `Disconnected`) after capturing the baseline
/// [`MtimeSnapshot`], and sends each dispatched hot-reload result to `event_tx` when provided.
pub fn run_dev_with_events(
    cfg: &DevConfig,
    stop_rx: &Receiver<()>,
    ready_tx: Option<&SyncSender<()>>,
    event_tx: Option<&SyncSender<DevReloadEvent>>,
) -> Result<(String, i32), CliError> {
    validate(cfg).map_err(CliError::usage)?;
    if cfg.workbench {
        let code = spawn_workbench(cfg)?;
        return Ok((String::new(), code));
    }

    let mut snapshot = MtimeSnapshot::capture(&cfg.watch_dirs);
    let mut managed_child = ManagedChild(None);
    let interval = Duration::from_millis(cfg.poll_interval_ms);
    if let Some(tx) = ready_tx {
        let _ = tx.send(());
    }

    loop {
        match stop_rx.recv_timeout(interval) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return Ok((String::new(), EXIT_OK)),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let changes = poll_changes(&mut snapshot, &cfg.watch_dirs);
        if changes.is_empty() {
            continue;
        }
        dispatch_dev_changes(cfg, &changes, &mut managed_child, event_tx);
    }
}

/// Run the `forma dev` loop (or delegate to `forma-workbench` when `--workbench` is set).
///
/// `managed_child` tracks restarted Rust app binaries (preserving `FORMA_ATTACH_PORT`) and is
/// killed/reaped automatically on drop.
pub fn run_dev(cfg: &DevConfig) -> Result<(String, i32), CliError> {
    let (_tx, rx) = mpsc::channel();
    run_dev_with_events(cfg, &rx, None, None)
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
        std::thread::sleep(Duration::from_millis(25));
        let start = SystemTime::now();
        while fs::metadata(&ts_path).unwrap().modified().unwrap() <= snap.entries[&ts_path]
            && start.elapsed().unwrap() < Duration::from_secs(2)
        {
            fs::write(&ts_path, "export const count = 2;\n").unwrap();
            fs::write(&tok_path, "{\"$id\":\"brand\",\"v\":2}\n").unwrap();
            fs::write(&rs_path, "fn main() { let _ = 1; }\n").unwrap();
            std::thread::sleep(Duration::from_millis(15));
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
        assert!(
            argv.windows(2)
                .any(|w| w == ["--export-llms", ".forma/llms-cache"]),
            "{argv:?}"
        );
        assert!(parse_args(&["--mcp".into()]).is_err());
    }

    #[test]
    fn read_watched_file_bounded_blocks_symlink_escape_and_oversize() {
        let dir = temp_dir("bounded-root");
        let outside = temp_dir("bounded-out");
        let root = fs::canonicalize(&dir).unwrap();
        let valid = dir.join("app.js");
        fs::write(&valid, "console.log('ok');").unwrap();
        assert_eq!(
            read_watched_file_bounded(&valid, std::slice::from_ref(&root), 1024).unwrap(),
            "console.log('ok');"
        );

        let big = dir.join("big.js");
        fs::write(&big, "a".repeat(MAX_RELOAD_BUNDLE_BYTES + 1)).unwrap();
        let big_err =
            read_watched_file_bounded(&big, std::slice::from_ref(&root), MAX_RELOAD_BUNDLE_BYTES)
                .unwrap_err();
        assert_eq!(big_err.code, crate::EXIT_SECURITY, "{big_err:?}");

        #[cfg(unix)]
        {
            let secret = outside.join("secret.js");
            fs::write(&secret, "secret").unwrap();
            let link = dir.join("escape.js");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            let link_err =
                read_watched_file_bounded(&link, std::slice::from_ref(&root), 1024).unwrap_err();
            assert_eq!(link_err.code, crate::EXIT_SECURITY, "{link_err:?}");
        }

        // Escaped JSON envelope exceeding MAX_PROTOCOL_LINE_BYTES (1 MiB) is rejected pre-IPC.
        let escaped_bundle = "\n".repeat(MAX_RELOAD_BUNDLE_BYTES);
        let target = AttachTarget::LoopbackTcp {
            addr: "127.0.0.1:1".to_owned(),
            token_env: DEFAULT_ATTACH_TOKEN_ENV.to_owned(),
        };
        let oversized_rpc = send_reload_script(
            &target,
            Some(&escaped_bundle),
            Some(&"\n".repeat(MAX_RELOAD_DTCG_BYTES)),
            Some("app.js"),
        )
        .unwrap_err();
        assert_eq!(
            oversized_rpc.code,
            crate::EXIT_SECURITY,
            "{oversized_rpc:?}"
        );

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(outside);
    }
}
