//! `forma genui --check <file>`(ai-native §4.5③ / core-engine §5.2,详设
//! PHASE-8-GENUI-CATALOG-M1.md):GenUI 白名单沙箱 CLI 门禁——通过 exit 0,
//! 白名单/脚本逃逸 CapabilityDenied → exit 5(EXIT_SECURITY),形制错误 exit 1。

use std::path::PathBuf;

use forma_ax::{GenUiCatalog, payload_from_json, validate_document};
use forma_kernel::{FormaError, PayloadValue as PV};

use crate::CliError;

/// `forma genui` 配置。
#[derive(Clone, Debug, PartialEq)]
pub struct GenuiConfig {
    /// 待检文档路径;`-` 读 stdin。
    pub path: Option<PathBuf>,
}

/// 统计 GenUI 文档节点数(从 `root` 起算;用于 ok 摘要行)。
fn count_nodes(value: &PV) -> usize {
    match value {
        PV::Map(map) => match map.get("root") {
            Some(root) => count_nodes(root),
            None => {
                let mut count = 1;
                if let Some(PV::List(children)) = map.get("children") {
                    for child in children {
                        count += count_nodes(child);
                    }
                }
                count
            }
        },
        PV::List(items) => items.iter().map(count_nodes).sum(),
        _ => 0,
    }
}

/// 执行 `forma genui --check`。
///
/// # Errors
/// 读文件/JSON 解析失败报运行期 [`CliError`](退出码 1);校验失败本身
/// 不算错误——按规范映射退出码并输出摘要。
pub fn run_genui(config: &GenuiConfig) -> Result<(String, i32), CliError> {
    let path = config
        .path
        .as_ref()
        .ok_or_else(|| CliError::usage("genui requires --check <file>"))?;
    let text = if path.as_os_str() == "-" {
        use std::io::Read;
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::usage(&format!("read stdin failed: {e}")))?;
        buf
    } else {
        std::fs::read_to_string(path)
            .map_err(|e| CliError::usage(&format!("read {} failed: {e}", path.display())))?
    };
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| CliError::usage(&format!("invalid JSON: {e}")))?;
    let payload = payload_from_json(&json);
    match validate_document(&GenUiCatalog::default_catalog(), &payload) {
        Ok(()) => Ok((
            format!("genui: ok ({} nodes)", count_nodes(&payload)),
            crate::EXIT_OK,
        )),
        Err(FormaError::CapabilityDenied { reason, .. }) => {
            Ok((format!("genui: rejected ({reason})"), crate::EXIT_SECURITY))
        }
        Err(FormaError::InvalidOperation { reason, .. }) => {
            Ok((format!("genui: invalid ({reason})"), crate::EXIT_RUNTIME))
        }
        Err(other) => Err(CliError::from(other)),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    // 本地独占创建临时目录(纯纳秒命名在 macOS 粗时钟下并行测试会撞名互删)。
    fn unique_temp_dir(prefix: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        loop {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()));
            if std::fs::create_dir(&path).is_ok() {
                return path;
            }
        }
    }

    #[test]
    fn cli_check_maps_capability_denied_to_security_exit() {
        let dir = unique_temp_dir("forma-genui-check");
        let path = dir.join("doc.json");
        std::fs::write(
            &path,
            r#"{"schema":"forma-genui/1","root":{"primitive":"ShaderView"}}"#,
        )
        .unwrap();
        let config = GenuiConfig {
            path: Some(path.clone()),
        };
        let (text, code) = run_genui(&config).unwrap();
        assert_eq!(code, crate::EXIT_SECURITY);
        assert!(text.contains("not in GenUiCatalog"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cli_check_passes_known_document_with_node_count() {
        let dir = unique_temp_dir("forma-genui-ok");
        let path = dir.join("doc.json");
        std::fs::write(
            &path,
            r#"{"schema":"forma-genui/1","root":{"primitive":"Surface","children":[{"primitive":"TextField"}]}}"#,
        )
        .unwrap();
        let config = GenuiConfig {
            path: Some(path.clone()),
        };
        let (text, code) = run_genui(&config).unwrap();
        assert_eq!(code, crate::EXIT_OK);
        assert!(text.contains("2 nodes"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
