//! 零 `unsafe` 的 BCP 47 校验、POSIX/区域字符串规范化与环境变量查询（`SPEC-V4-04-R4`）。

/// 无法从宿主系统或环境变量解析有效区域时的统一默认值。
pub(crate) const FALLBACK_LOCALE: &str = "en-US";

/// 校验字符串是否符合基础 BCP 47 语言标签语法（`[A-Za-z]{2,3}(-[A-Za-z0-9]{1,8})*`）。
#[must_use]
pub(crate) fn is_valid_bcp47(tag: &str) -> bool {
    if tag.is_empty() || !tag.is_ascii() {
        return false;
    }
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    parts.all(|sub| (1..=8).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// 将宿主原始区域串（POSIX / BCP 47 / 下划线变体）规范化为 `ll-Title4-UPPER2`。
///
/// 先剥离 `.encoding` 与 `@modifier` 后缀再剔除 `"C"` / `"POSIX"`，确保
/// `"C.UTF-8"`、`"POSIX.UTF-8"`、`"C@euro"` 均安全回退为 `None`。
#[must_use]
pub(crate) fn normalize_bcp47_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
    let base_end = trimmed.find(['.', '@']).unwrap_or(trimmed.len());
    let base = trimmed[..base_end].trim();
    if base.is_empty() || base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
        return None;
    }

    let replaced = base.replace('_', "-");
    if replaced.starts_with('-') || replaced.ends_with('-') || replaced.contains("--") {
        return None;
    }

    let mut out = String::with_capacity(replaced.len());
    for (idx, subtag) in replaced.split('-').enumerate() {
        if idx > 0 {
            out.push('-');
        }
        if idx == 0 {
            for b in subtag.bytes() {
                out.push(b.to_ascii_lowercase() as char);
            }
        } else if subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            for (i, b) in subtag.bytes().enumerate() {
                out.push(if i == 0 {
                    b.to_ascii_uppercase() as char
                } else {
                    b.to_ascii_lowercase() as char
                });
            }
        } else if subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            for b in subtag.bytes() {
                out.push(b.to_ascii_uppercase() as char);
            }
        } else {
            for b in subtag.bytes() {
                out.push(b.to_ascii_lowercase() as char);
            }
        }
    }

    is_valid_bcp47(&out).then_some(out)
}

/// 按 POSIX 优先级（`LC_ALL` → `LC_MESSAGES` → `LANG`）读取环境变量中的有效区域。
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub(crate) fn query_posix_env_locale() -> Option<String> {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key)
            && let Some(tag) = normalize_bcp47_tag(&val)
        {
            return Some(tag);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_bcp47_tag_strips_encoding_and_rejects_c_posix() {
        assert_eq!(normalize_bcp47_tag("zh_CN.UTF-8").as_deref(), Some("zh-CN"));
        assert_eq!(normalize_bcp47_tag("ar_SA.UTF-8").as_deref(), Some("ar-SA"));
        assert_eq!(
            normalize_bcp47_tag("en_US.utf8@euro").as_deref(),
            Some("en-US")
        );
        assert_eq!(
            normalize_bcp47_tag("zh-hans-cn").as_deref(),
            Some("zh-Hans-CN")
        );
        assert_eq!(normalize_bcp47_tag("en_US\0").as_deref(), Some("en-US"));
        assert_eq!(normalize_bcp47_tag("C"), None);
        assert_eq!(normalize_bcp47_tag("C.UTF-8"), None);
        assert_eq!(normalize_bcp47_tag("C@euro"), None);
        assert_eq!(normalize_bcp47_tag("POSIX"), None);
        assert_eq!(normalize_bcp47_tag("POSIX.UTF-8"), None);
        assert_eq!(normalize_bcp47_tag(""), None);
        assert_eq!(normalize_bcp47_tag("??"), None);
        assert_eq!(normalize_bcp47_tag("en-"), None);
        assert_eq!(normalize_bcp47_tag("en--US"), None);
    }

    #[test]
    fn valid_bcp47_accepts_standard_tags_and_rejects_malformed() {
        assert!(is_valid_bcp47("en"));
        assert!(is_valid_bcp47("en-US"));
        assert!(is_valid_bcp47("zh-Hans-CN"));
        assert!(is_valid_bcp47("ar-SA"));
        assert!(is_valid_bcp47("ckb-IQ"));
        assert!(!is_valid_bcp47(""));
        assert!(!is_valid_bcp47("a"));
        assert!(!is_valid_bcp47("en_US"));
        assert!(!is_valid_bcp47("en-"));
        assert!(!is_valid_bcp47("en--US"));
        assert!(!is_valid_bcp47("zh-123456789"));
    }
}
