//! `forma docs` 子命令:CLI 侧规范速查打印(H-M5 M1)。
//!
//! 规范锚点:core-engine L146 命令族(dev/inspect/audit/bench/fix/docs)。
//! M1 口径:内置静态速查文本,规范为真相源;不从 `docs/` 动态解析。

use forma_kernel::FormaError;
use std::fs;
use std::path::{Path, PathBuf};

/// `forma docs --llms-txt` 配置(ai-native §7.3 M1,PHASE-8-DOCS-LLMS-TXT-M1)。
#[derive(Clone, Debug, PartialEq)]
pub struct LlmsTxtConfig {
    /// workspace 根(锁文件与 crates/ 所在目录)。
    pub workspace_root: PathBuf,
    /// 输出路径;缺省 `<root>/.forma/llms-local.txt`。
    pub out: Option<PathBuf>,
    /// 在线站点静态产物目录(§7.3「/llms.txt + /llms-full.txt」);None 不产出。
    pub site: Option<PathBuf>,
    /// `--verify-sync`:重算期望内容与哈希并对拍盘上文件,漂移退出 2。
    pub verify_sync: bool,
}

/// `--llms-txt` 执行结果:人类可读输出 + 退出码(§2.4)。
#[derive(Clone, Debug, PartialEq)]
pub struct LlmsTxtOutcome {
    /// 打印给用户的输出。
    pub text: String,
    /// 0 = 生成/同步;2 = verify-sync 漂移。
    pub exit: i32,
}

/// 文档主题:缺省 [`DocTopic::All`] 打印全部三节。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DocTopic {
    /// 命令族速查。
    Commands,
    /// 退出码语义。
    ErrorCodes,
    /// 护栏常量。
    Constants,
    /// 全部三节(缺省)。
    All,
}

/// `forma docs` 配置。
#[derive(Clone, Debug, PartialEq)]
pub struct DocsConfig {
    /// 打印的主题;`None` 等价 [`DocTopic::All`]。
    pub topic: Option<DocTopic>,
    /// `--llms-txt` 模式;`None` 走速查打印。
    pub llms_txt: Option<LlmsTxtConfig>,
    /// `--skills-index` 模式(§7.1/§7.2);`None` 走速查/llms-txt。
    pub skills_index: Option<SkillsIndexConfig>,
}

/// `forma docs --skills-index` 配置(ai-native §7.1/§7.2,PHASE-8-SKILLS-INDEX-M1)。
#[derive(Clone, Debug, PartialEq)]
pub struct SkillsIndexConfig {
    /// workspace 根(扫描 crates/*/SKILL.md 与 features/*/SKILL.md)。
    pub workspace_root: PathBuf,
    /// `--check`:只校验预算不写盘;任一超限 exit 3。
    pub check: bool,
    /// 输出路径;缺省 `<root>/.well-known/skills/index.json`。
    pub out: Option<PathBuf>,
}

/// 切片 SKILL.md 字符预算(§7.2:严格 ≤ 2,000 字符)。
pub const SKILL_BUDGET_CHARS: usize = 2000;

/// 扫描到的单条技能卡索引项。
#[derive(Clone, Debug, PartialEq)]
pub struct SkillEntry {
    /// 技能 id(SKILL.md 所在目录名)。
    pub id: String,
    /// 相对 workspace 根的路径。
    pub path: String,
    /// 一句话触发摘要:首个 `## ` 标题行;无则首个非空行。
    pub summary: String,
    /// 字符数(预算门依据)。
    pub chars: usize,
}

impl DocsConfig {
    /// 按主题渲染速查文本,或执行 `--llms-txt`/`--skills-index`。
    pub fn run(&self) -> Result<String, FormaError> {
        run_docs(self).map(|out| out.text)
    }
}

/// 入口(供集成测试复用):速查打印返回 exit 0;`--llms-txt`/`--skills-index` 返回 [`LlmsTxtOutcome`]。
pub fn run_docs(config: &DocsConfig) -> Result<LlmsTxtOutcome, FormaError> {
    if let Some(llms) = &config.llms_txt {
        return run_llms_txt(llms);
    }
    if let Some(skills) = &config.skills_index {
        return run_skills_index(skills);
    }
    Ok(LlmsTxtOutcome {
        text: render_quickref(config),
        exit: 0,
    })
}

/// 扫描 crates/*/SKILL.md 与 features/*/SKILL.md(目录缺失视为空集,不伪造条目)。
fn scan_skill_files(root: &Path) -> Vec<SkillEntry> {
    let mut entries = Vec::new();
    for section in ["crates", "features"] {
        let base = root.join(section);
        let Ok(dirs) = fs::read_dir(&base) else {
            continue;
        };
        let mut names: Vec<String> = dirs
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        for name in &names {
            let path = base.join(name).join("SKILL.md");
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let summary = raw
                .lines()
                .map(str::trim)
                .find(|l| l.starts_with("## "))
                .map(|l| l.trim_start_matches('#').trim().to_owned())
                .or_else(|| {
                    raw.lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            entries.push(SkillEntry {
                id: name.clone(),
                path: format!("{section}/{name}/SKILL.md"),
                summary,
                chars: raw.chars().count(),
            });
        }
    }
    entries
}

/// `forma docs --skills-index`(§7.1/§7.2):生成 index.json 或 --check 预算校验。
/// 零文件 exit 0 空数组;任一超 2,000 字符逐条 WARN + exit 3;不伪造空节。
pub fn run_skills_index(config: &SkillsIndexConfig) -> Result<LlmsTxtOutcome, FormaError> {
    let entries = scan_skill_files(&config.workspace_root);
    let over: Vec<&SkillEntry> = entries
        .iter()
        .filter(|e| e.chars > SKILL_BUDGET_CHARS)
        .collect();
    let mut text = String::new();
    if entries.is_empty() {
        text.push_str("no SKILL.md found\n");
    } else {
        for e in &over {
            text.push_str(&format!(
                "WARN {} {} chars > budget {}\n",
                e.path, e.chars, SKILL_BUDGET_CHARS
            ));
        }
    }
    let exit = if over.is_empty() { 0 } else { 3 };
    if config.check {
        return Ok(LlmsTxtOutcome { text, exit });
    }
    let json = render_skills_json(&entries);
    let out = config.out.clone().unwrap_or_else(|| {
        config
            .workspace_root
            .join(".well-known")
            .join("skills")
            .join("index.json")
    });
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| FormaError::InvalidOperation {
            reason: format!("skills-index: mkdir {}: {e}", parent.display()),
        })?;
    }
    fs::write(&out, &json).map_err(|e| FormaError::InvalidOperation {
        reason: format!("skills-index: write {}: {e}", out.display()),
    })?;
    text.push_str(&format!(
        "wrote {} ({} skills)\n",
        out.display(),
        entries.len()
    ));
    Ok(LlmsTxtOutcome { text, exit })
}

/// index.json 渲染(手工拼接,与 metrics.rs 惯例一致)。
fn render_skills_json(entries: &[SkillEntry]) -> String {
    let items = entries
        .iter()
        .map(|e| {
            format!(
                "{{\"id\":\"{}\",\"path\":\"{}\",\"summary\":\"{}\",\"chars\":{}}}",
                escape_json(&e.id),
                escape_json(&e.path),
                escape_json(&e.summary),
                e.chars
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{{\"version\":1,\"budget_chars\":{SKILL_BUDGET_CHARS},\"skills\":[{items}]}}")
}

/// JSON 字符串转义(引号与反斜杠;SKILL.md 摘要可控但仍防御)。
fn escape_json(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

/// 速查文本渲染(M1 静态口径,规范为真相源)。
fn render_quickref(config: &DocsConfig) -> String {
    let topic = config.topic.unwrap_or(DocTopic::All);
    let mut out = String::new();
    let print_commands = matches!(topic, DocTopic::Commands | DocTopic::All);
    let print_errors = matches!(topic, DocTopic::ErrorCodes | DocTopic::All);
    let print_constants = matches!(topic, DocTopic::Constants | DocTopic::All);
    if print_commands {
        out.push_str("forma commands\n");
        out.push_str("  checkpoint   状态保存/恢复;退出码 0/2\n");
        out.push_str("  bench        基线棘轮;--gate 超线退出 4\n");
        out.push_str("  inspect      紧凑语义快照;--diff 增量,--max-nodes 1..=150\n");
        out.push_str("  dev          --headless --mcp-stdio 无头 MCP 会话\n");
        out.push_str("  audit        EI 静态审计;违例退出 1,--min-target-px 下限\n");
        out.push_str("  docs         本速查;docs [topic]\n");
    }
    if print_errors {
        out.push_str("exit codes (ai-native §2.4)\n");
        out.push_str("  0  OK\n  1  RUNTIME_OR_ENV_ERROR\n  2  ARCH_OR_LINT_VIOLATION\n");
        out.push_str("  3  ERGONOMIC_INVARIANT_FAIL\n  4  PERF_OR_BUDGET_REGRESSION\n");
        out.push_str("  5  SECURITY_OR_HITL_BLOCKED\n  6  ESCALATION_REQUIRED\n");
    }
    if print_constants {
        out.push_str("guardrail constants\n");
        out.push_str("  MAX_REACTIVE_DEPTH=64\n  MAX_LAYOUT_PASSES=4\n");
        out.push_str("  MAX_TEXT_SETTLE_ROUNDS=1\n");
        out.push_str("  LAYOUT_HYSTERESIS_DP=4.0\n  MAX_PENDING_APPROVALS=64\n");
        out.push_str("  MAX_COMPACT_NODES=150\n  MAX_COMPACT_TOKENS=2500\n");
    }
    out
}

/// `forma docs --llms-txt`(§7.3):锁文件精确版本 + 扁平公共 API + sha256。
/// 生成写盘并打印摘要;`verify_sync` 对拍漂移(退出 2)。
fn run_llms_txt(config: &LlmsTxtConfig) -> Result<LlmsTxtOutcome, FormaError> {
    if config.site.is_some() && config.verify_sync {
        return Err(FormaError::InvalidOperation {
            reason: "llms-txt: --llms-site 与 --verify-sync 互斥(站点产物无哈希对拍)".into(),
        });
    }
    let content = expected_llms_content(&config.workspace_root)?;
    let hash = sha256_hex(content.as_bytes());
    let out_path = config
        .out
        .clone()
        .unwrap_or_else(|| config.workspace_root.join(".forma/llms-local.txt"));
    let sha_path = out_path.with_extension("sha256");
    if config.verify_sync {
        // 缺文件或内容不符都是漂移(§7.3 CI 阻断语义),不作为运行时错误。
        let Ok(on_disk) = fs::read_to_string(&out_path) else {
            return Ok(drift_outcome(&out_path));
        };
        let Ok(on_disk_sha) = fs::read_to_string(&sha_path) else {
            return Ok(drift_outcome(&out_path));
        };
        if on_disk != content || on_disk_sha.trim() != hash {
            return Ok(drift_outcome(&out_path));
        }
        return Ok(LlmsTxtOutcome {
            text: "llms-sync: in sync\n".to_string(),
            exit: 0,
        });
    }
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| FormaError::InvalidOperation {
            reason: format!("llms-txt: mkdir {}: {e}", parent.display()),
        })?;
    }
    fs::write(&out_path, &content).map_err(|e| FormaError::InvalidOperation {
        reason: format!("llms-txt: write {}: {e}", out_path.display()),
    })?;
    fs::write(&sha_path, format!("{hash}\n")).map_err(|e| FormaError::InvalidOperation {
        reason: format!("llms-txt: write {}: {e}", sha_path.display()),
    })?;
    let mut site_note = String::new();
    if let Some(site) = &config.site {
        write_llms_site(site, &content)?;
        site_note = format!(
            "llms site written: {}/llms.txt, {}/llms-full.txt\n",
            site.display(),
            site.display()
        );
    }
    let crates = content.matches("\n## ").count();
    Ok(LlmsTxtOutcome {
        text: format!(
            "llms-local.txt written: {crates} crates, sha256 {hash} -> {}\n{site_note}",
            sha_path.display()
        ),
        exit: 0,
    })
}

/// 在线文档站标准协议静态产物(§7.3):`llms.txt` 精简分层导航 + `llms-full.txt` 全量同源文。
fn write_llms_site(site: &Path, content: &str) -> Result<(), FormaError> {
    fs::create_dir_all(site).map_err(|e| FormaError::InvalidOperation {
        reason: format!("llms-txt: mkdir {}: {e}", site.display()),
    })?;
    let mut nav = String::from("# FormaUI llms.txt (layered navigation)\n");
    for section in content.split("\n## ") {
        let Some(first_line) = section.lines().next() else {
            continue;
        };
        // 首段是文档头(`# …`),跳过;每个 crate/SKILL 节首行形如 `name version`。
        if !first_line.starts_with('#') && !first_line.is_empty() {
            nav.push_str(&format!("- {first_line} -> llms-full.txt\n"));
        }
    }
    fs::write(site.join("llms.txt"), nav).map_err(|e| FormaError::InvalidOperation {
        reason: format!("llms-txt: write {}: {e}", site.join("llms.txt").display()),
    })?;
    fs::write(site.join("llms-full.txt"), content).map_err(|e| FormaError::InvalidOperation {
        reason: format!(
            "llms-txt: write {}: {e}",
            site.join("llms-full.txt").display()
        ),
    })?;
    Ok(())
}

/// pnpm-lock.yaml 中 forma-* 包的精确版本(§7.3 前端锁文件绑定);零依赖文本扫描,
/// 兼容 v9 的 `pkg@ver:` 与 `pkg:\n  version: ver` 两种形态;无锁文件返回空表。
fn pnpm_versions(root: &Path) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(root.join("pnpm-lock.yaml")) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut pending: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("forma-") {
            // 形态 A:`forma-foo@1.2.3:`(冒号结尾的键行)
            if let Some((name, ver)) = rest.split_once('@') {
                let name = name.trim_end_matches(':');
                if trimmed.ends_with(':') {
                    out.push((
                        format!("forma-{name}"),
                        ver.trim_end_matches(':').to_string(),
                    ));
                    pending = None;
                    continue;
                }
            }
            // 形态 B 键行:`forma-foo:`(version 在下一行)
            if trimmed.ends_with(':') {
                pending = Some(format!("forma-{}", rest.trim_end_matches(':')));
            }
            continue;
        }
        if let (Some(name), Some(ver)) = (pending.clone(), trimmed.strip_prefix("version:")) {
            out.push((name, ver.trim().to_string()));
            pending = None;
        }
    }
    out.sort();
    out.dedup();
    out
}

/// verify-sync 漂移退出码(§2.4 ARCH_OR_LINT_VIOLATION)。
const EXIT_DRIFT: i32 = 2;

/// 漂移输出:给出再生成命令,退出 2。
fn drift_outcome(out_path: &Path) -> LlmsTxtOutcome {
    LlmsTxtOutcome {
        text: format!(
            "llms-sync drift: regenerate via `forma docs --llms-txt --out {}`\n",
            out_path.display()
        ),
        exit: EXIT_DRIFT,
    }
}

/// 重算期望内容:逐成员 crate 提取扁平公共 API,版本取根 Cargo.lock(§7.3 锁文件绑定)。
fn expected_llms_content(root: &Path) -> Result<String, FormaError> {
    let lock = lockfile_versions(root)?;
    let crates_dir = root.join("crates");
    let mut members: Vec<(String, PathBuf)> = Vec::new();
    let entries = fs::read_dir(&crates_dir).map_err(|e| FormaError::InvalidOperation {
        reason: format!("llms-txt: read {}: {e}", crates_dir.display()),
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| FormaError::InvalidOperation {
            reason: format!("llms-txt: entry: {e}"),
        })?;
        let manifest = entry.path().join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let text = fs::read_to_string(&manifest).map_err(|e| FormaError::InvalidOperation {
            reason: format!("llms-txt: read {}: {e}", manifest.display()),
        })?;
        if let Some(name) = manifest_field(&text, "name")
            && name.starts_with("forma-")
        {
            members.push((name, entry.path()));
        }
    }
    members.sort();
    let mut out = String::from("# FormaUI llms-local (lockfile-bound flat API)\n");
    for (pkg, ver) in pnpm_versions(root) {
        out.push_str(&format!("pnpm: {pkg} {ver}\n"));
    }
    for (name, dir) in &members {
        let version = lock
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| String::from("unknown"));
        out.push_str(&format!("\n## {name} {version}\n"));
        append_crate_api(&mut out, name, dir)?;
    }
    append_skill_summary(&mut out, &members)?;
    Ok(out)
}

/// 汇总各 crate 的 SKILL.md 技能卡(§7.3「SKILL.md 汇总」);无 SKILL.md 的 crate 不出现,不伪造空节。
fn append_skill_summary(out: &mut String, members: &[(String, PathBuf)]) -> Result<(), FormaError> {
    let have_skill: Vec<&(String, PathBuf)> = members
        .iter()
        .filter(|(_, dir)| dir.join("SKILL.md").is_file())
        .collect();
    if have_skill.is_empty() {
        return Ok(());
    }
    out.push_str("\n## SKILL.md 汇总\n");
    for (name, dir) in have_skill {
        let path = dir.join("SKILL.md");
        let text = fs::read_to_string(&path).map_err(|e| FormaError::InvalidOperation {
            reason: format!("llms-txt: read {}: {e}", path.display()),
        })?;
        out.push_str(&format!("\n### {name}  (SKILL.md)\n"));
        out.push_str(text.trim_end());
        out.push('\n');
    }
    Ok(())
}

/// 提取单个 crate 的公共 API 签名(扁平首行,跳过 `#[cfg(test)]` 起的测试段与 `pub(crate)`)。
fn append_crate_api(out: &mut String, crate_name: &str, dir: &Path) -> Result<(), FormaError> {
    let src = dir.join("src");
    let mut files: Vec<PathBuf> = Vec::new();
    collect_rs(&src, &mut files)?;
    files.sort();
    for file in files {
        let text = fs::read_to_string(&file).map_err(|e| FormaError::InvalidOperation {
            reason: format!("llms-txt: read {}: {e}", file.display()),
        })?;
        let rel = file
            .strip_prefix(dir)
            .unwrap_or(&file)
            .display()
            .to_string();
        let mut in_tests = false;
        for (idx, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            // `#[cfg(test)] mod tests` 段整体跳过;段末顶层 `}` 复位(测试后仍可有公共 API)。
            if trimmed.starts_with("#[cfg(test)]") {
                in_tests = true;
            } else if in_tests && line.starts_with('}') {
                in_tests = false;
            }
            if in_tests || !is_pub_item(trimmed) {
                continue;
            }
            out.push_str(&format!("{trimmed}  ({crate_name}/{rel}:{})\n", idx + 1));
        }
    }
    Ok(())
}

/// 判定首行是否为要收录的公共项签名。
fn is_pub_item(trimmed: &str) -> bool {
    if trimmed.contains("pub(crate)") {
        return false;
    }
    [
        "pub fn ",
        "pub struct ",
        "pub enum ",
        "pub trait ",
        "pub const ",
        "pub type ",
    ]
    .iter()
    .any(|kw| trimmed.starts_with(kw))
}

/// 递归收集 `src/**/*.rs`(忽略 target)。
fn collect_rs(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), FormaError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|e| FormaError::InvalidOperation {
        reason: format!("llms-txt: read {}: {e}", dir.display()),
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| FormaError::InvalidOperation {
            reason: format!("llms-txt: entry: {e}"),
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, files)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

/// 解析根 Cargo.toml 的字段值(`key = "value"` 首个匹配)。
fn manifest_field(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(key)
            && rest.trim_start().starts_with('=')
        {
            let value = rest.trim_start()[1..].trim().trim_matches('"');
            return Some(value.to_string());
        }
    }
    None
}

/// 解析 Cargo.lock:`[[package]]` 段的 name/version 对(仅 workspace 内精度所需)。
fn lockfile_versions(root: &Path) -> Result<Vec<(String, String)>, FormaError> {
    let path = root.join("Cargo.lock");
    let text = fs::read_to_string(&path).map_err(|e| FormaError::InvalidOperation {
        reason: format!("llms-txt: read {}: {e}", path.display()),
    })?;
    let mut pairs = Vec::new();
    let mut name: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            if let Some(n) = name.take() {
                pairs.push((n, String::from("unknown")));
            }
            name = None;
            continue;
        }
        if let Some(v) = line.strip_prefix("name = ") {
            name = Some(v.trim_matches('"').to_string());
        } else if let Some(v) = line.strip_prefix("version = ")
            && let Some(n) = name.take()
        {
            pairs.push((n, v.trim_matches('"').to_string()));
        }
    }
    Ok(pairs)
}

/// 纯 Rust SHA-256(零新外部依赖;仅用于内容指纹)。
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn all_topic_prints_three_sections() {
        let out = run_docs(&DocsConfig {
            topic: None,
            llms_txt: None,
            skills_index: None,
        })
        .unwrap()
        .text;
        assert!(out.contains("forma commands"));
        assert!(out.contains("exit codes"));
        assert!(out.contains("guardrail constants"));
    }

    #[test]
    fn sha256_matches_known_vector() {
        // FIPS 180-4 "abc" 向量。
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    fn llms_fixture(root: &std::path::Path) {
        std::fs::create_dir_all(root.join("crates/forma-demo/src")).unwrap();
        std::fs::write(
            root.join("Cargo.lock"),
            "[[package]]\nname = \"forma-demo\"\nversion = \"0.7.0\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("crates/forma-demo/Cargo.toml"),
            "[package]\nname = \"forma-demo\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("crates/forma-demo/src/lib.rs"),
            "pub fn alpha(x: u8) -> u8 { x }\npub(crate) fn hidden() {}\npub struct Beta;\n#[cfg(test)]\nmod tests {\n    pub fn not_api() {}\n}\n",
        )
        .unwrap();
    }

    #[test]
    fn llms_txt_writes_lockfile_bound_doc_and_hash() {
        let root = tempfile_dir("forma-llms-gen");
        llms_fixture(&root);
        let cfg = LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: None,
            verify_sync: false,
        };
        let out = run_llms_txt(&cfg).unwrap();
        assert_eq!(out.exit, 0);
        let doc = std::fs::read_to_string(root.join(".forma/llms-local.txt")).unwrap();
        assert!(doc.contains("## forma-demo 0.7.0"));
        assert!(doc.contains("pub fn alpha(x: u8) -> u8"));
        assert!(doc.contains("pub struct Beta;"));
        assert!(doc.contains("lib.rs:1"));
        assert!(!doc.contains("hidden"));
        assert!(!doc.contains("not_api"));
        let sha = std::fs::read_to_string(root.join(".forma/llms-local.sha256")).unwrap();
        assert_eq!(sha.trim(), sha256_hex(doc.as_bytes()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skill_md_is_aggregated_and_drifts_on_edit() {
        let root = tempfile_dir("forma-llms-skill");
        llms_fixture(&root);
        std::fs::write(
            root.join("crates/forma-demo/SKILL.md"),
            "---\nname: forma-demo-skill\n---\n\n用 `forma-demo` 时:先 alpha 再 Beta。\n",
        )
        .unwrap();
        let cfg = LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: None,
            verify_sync: true,
        };
        run_llms_txt(&LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: None,
            verify_sync: false,
        })
        .unwrap();
        let doc = std::fs::read_to_string(root.join(".forma/llms-local.txt")).unwrap();
        assert!(doc.contains("## SKILL.md 汇总"));
        assert!(doc.contains("### forma-demo  (SKILL.md)"));
        assert!(doc.contains("先 alpha 再 Beta。"));
        // 同步态。
        assert_eq!(run_llms_txt(&cfg).unwrap().exit, 0);
        // 改 SKILL.md → 漂移。
        std::fs::write(
            root.join("crates/forma-demo/SKILL.md"),
            "---\nname: forma-demo-skill\n---\n\n新用法。\n",
        )
        .unwrap();
        assert_eq!(run_llms_txt(&cfg).unwrap().exit, EXIT_DRIFT);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_skill_md_omits_summary_section() {
        let root = tempfile_dir("forma-llms-noskill");
        llms_fixture(&root);
        run_llms_txt(&LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: None,
            verify_sync: false,
        })
        .unwrap();
        let doc = std::fs::read_to_string(root.join(".forma/llms-local.txt")).unwrap();
        assert!(!doc.contains("SKILL.md 汇总"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pnpm_lock_versions_bind_into_header() {
        let root = tempfile_dir("forma-llms-pnpm");
        llms_fixture(&root);
        std::fs::write(
            root.join("pnpm-lock.yaml"),
            "lockfileVersion: '9.0'\n\npackages:\n\n  forma-ui@0.7.0:\n    resolution: {}\n\n  forma-core:\n    resolution: {}\n    version: 0.6.1\n\n  lodash@4.0.0:\n",
        )
        .unwrap();
        run_llms_txt(&LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: None,
            verify_sync: false,
        })
        .unwrap();
        let doc = std::fs::read_to_string(root.join(".forma/llms-local.txt")).unwrap();
        assert!(doc.contains("pnpm: forma-ui 0.7.0"));
        assert!(doc.contains("pnpm: forma-core 0.6.1"));
        assert!(!doc.contains("lodash"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn llms_site_writes_nav_and_full_copy() {
        let root = tempfile_dir("forma-llms-site");
        llms_fixture(&root);
        let site = root.join("site-out");
        run_llms_txt(&LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: Some(site.clone()),
            verify_sync: false,
        })
        .unwrap();
        let local = std::fs::read_to_string(root.join(".forma/llms-local.txt")).unwrap();
        let full = std::fs::read_to_string(site.join("llms-full.txt")).unwrap();
        assert_eq!(local, full);
        let nav = std::fs::read_to_string(site.join("llms.txt")).unwrap();
        assert!(nav.contains("- forma-demo 0.7.0 -> llms-full.txt"));
        // 与 verify-sync 互斥。
        let cfg = LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: Some(site),
            verify_sync: true,
        };
        assert!(run_llms_txt(&cfg).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_sync_passes_when_fresh_and_drifts_after_edit() {
        let root = tempfile_dir("forma-llms-verify");
        llms_fixture(&root);
        let cfg = LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: None,
            verify_sync: true,
        };
        // 未生成时漂移。
        assert_eq!(run_llms_txt(&cfg).unwrap().exit, EXIT_DRIFT);
        // 生成后同步。
        run_llms_txt(&LlmsTxtConfig {
            workspace_root: root.clone(),
            out: None,
            site: None,
            verify_sync: false,
        })
        .unwrap();
        assert_eq!(run_llms_txt(&cfg).unwrap().exit, 0);
        // 源码加一个 pub fn → 漂移。
        let lib = root.join("crates/forma-demo/src/lib.rs");
        std::fs::write(
            &lib,
            std::fs::read_to_string(&lib).unwrap() + "pub fn gamma() {}\n",
        )
        .unwrap();
        let verdict = run_llms_txt(&cfg).unwrap();
        assert_eq!(verdict.exit, EXIT_DRIFT);
        assert!(verdict.text.contains("drift"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 独占临时目录(纳秒时间戳 + 进程号 + 进程内序号)。
    fn tempfile_dir(prefix: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("{prefix}-{nanos}-{}-{seq}", std::process::id()));
            if std::fs::create_dir(&dir).is_ok() {
                return dir;
            }
        }
    }

    #[test]
    fn single_topic_prints_only_its_section() {
        let out = run_docs(&DocsConfig {
            topic: Some(DocTopic::Constants),
            llms_txt: None,
            skills_index: None,
        })
        .unwrap()
        .text;
        assert!(out.contains("guardrail constants"));
        assert!(!out.contains("forma commands"));
        assert!(!out.contains("exit codes"));
    }

    #[test]
    fn constants_section_carries_spec_values() {
        let out = run_docs(&DocsConfig {
            topic: Some(DocTopic::Constants),
            llms_txt: None,
            skills_index: None,
        })
        .unwrap()
        .text;
        for line in [
            "MAX_REACTIVE_DEPTH=64",
            "MAX_LAYOUT_PASSES=4",
            "MAX_TEXT_SETTLE_ROUNDS=1",
            "LAYOUT_HYSTERESIS_DP=4.0",
            "MAX_PENDING_APPROVALS=64",
            "MAX_COMPACT_NODES=150",
            "MAX_COMPACT_TOKENS=2500",
        ] {
            assert!(out.contains(line), "missing {line}");
        }
    }

    // ---- skills-index(PHASE-8-SKILLS-INDEX-M1)----

    #[test]
    fn skills_index_writes_json_with_summary_and_chars() {
        let root = tempfile_dir("skills-idx");
        std::fs::create_dir_all(root.join("crates/forma-demo")).unwrap();
        std::fs::write(
            root.join("crates/forma-demo/SKILL.md"),
            "# forma-demo\n\n## 何时使用\n内核冻结语义速查。\n",
        )
        .unwrap();
        let cfg = SkillsIndexConfig {
            workspace_root: root.clone(),
            check: false,
            out: None,
        };
        let out = run_skills_index(&cfg).unwrap();
        assert_eq!(out.exit, 0);
        let json = std::fs::read_to_string(root.join(".well-known/skills/index.json")).unwrap();
        assert!(json.contains("\"budget_chars\":2000"));
        assert!(json.contains("\"id\":\"forma-demo\""));
        assert!(json.contains("\"summary\":\"何时使用\""));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn skills_index_check_passes_under_budget() {
        let root = tempfile_dir("skills-ok");
        std::fs::create_dir_all(root.join("features/demo")).unwrap();
        std::fs::write(root.join("features/demo/SKILL.md"), "x".repeat(1_999)).unwrap();
        let cfg = SkillsIndexConfig {
            workspace_root: root,
            check: true,
            out: None,
        };
        let out = run_skills_index(&cfg).unwrap();
        assert_eq!(out.exit, 0);
    }

    #[test]
    fn skills_index_check_fails_over_budget_with_exit_3() {
        let root = tempfile_dir("skills-over");
        std::fs::create_dir_all(root.join("crates/forma-demo")).unwrap();
        std::fs::write(root.join("crates/forma-demo/SKILL.md"), "x".repeat(2_001)).unwrap();
        let cfg = SkillsIndexConfig {
            workspace_root: root,
            check: true,
            out: None,
        };
        let out = run_skills_index(&cfg).unwrap();
        assert_eq!(out.exit, 3);
        assert!(out.text.contains("WARN"));
        assert!(out.text.contains("2001 chars > budget 2000"));
    }

    #[test]
    fn skills_index_empty_workspace_is_exit_0_no_entries() {
        let root = tempfile_dir("skills-empty");
        let cfg = SkillsIndexConfig {
            workspace_root: root.clone(),
            check: true,
            out: None,
        };
        let out = run_skills_index(&cfg).unwrap();
        assert_eq!(out.exit, 0);
        assert!(out.text.contains("no SKILL.md found"));
        // 生成模式:空数组照写,不伪造条目。
        let cfg2 = SkillsIndexConfig {
            workspace_root: root.clone(),
            check: false,
            out: None,
        };
        let out2 = run_skills_index(&cfg2).unwrap();
        assert_eq!(out2.exit, 0);
        let json = std::fs::read_to_string(root.join(".well-known/skills/index.json")).unwrap();
        assert_eq!(json, "{\"version\":1,\"budget_chars\":2000,\"skills\":[]}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn skills_index_summary_takes_first_h2_heading() {
        let root = tempfile_dir("skills-h2");
        std::fs::create_dir_all(root.join("crates/forma-demo")).unwrap();
        std::fs::write(
            root.join("crates/forma-demo/SKILL.md"),
            "# title\nbody line\n## Real Summary\nmore\n",
        )
        .unwrap();
        let entries = scan_skill_files(&root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].summary, "Real Summary");
        assert_eq!(entries[0].path, "crates/forma-demo/SKILL.md");
        std::fs::remove_dir_all(&root).ok();
    }
}
