//! `forma dev`: zero-dependency mtime watcher for Rust rebuild/restart and workbench launch (`SPEC-V2-05` §3.2.1).
//!
//! - Uses stdlib `std::fs::metadata().modified()` polling (default `200 ms`, zero new deps).
//! - Rust source changes trigger incremental `cargo build` and restart preserving `--attach-port`.
//! - Forma-TS / DTCG token changes are reported honestly (no live `hot_reload.*` RPC server exists yet).
//! - `--workbench` spawns the outer `forma-workbench` binary (`cargo run -p forma-workbench`)
//!   without linking it into `forma-cli`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime};

use clap::{Args, Parser};

use crate::attach::{self, AttachTarget, DEFAULT_ATTACH_TOKEN_ENV};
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

/// Run the `forma dev` loop (or delegate to `forma-workbench` when `--workbench` is set).
///
/// `managed_child` tracks restarted Rust app binaries (preserving `FORMA_ATTACH_PORT`) and is
/// killed/reaped automatically on drop.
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
                    eprintln!(
                        "forma dev: detected change {} (no live hot-reload RPC available; rebuild/restart required)",
                        change.path.display()
                    );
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
}
