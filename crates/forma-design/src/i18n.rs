//! 零外依 `no_std + alloc` 国际化消息目录、CLDR 整数复数规则与书写方向判断（`SPEC-V4-04-R4`）。

use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// 文本/布局书写方向（与 `forma_runtime::LayoutDirection::{Row, Column}` 线协议枚举正交）。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum TextDirection {
    /// 从左到右（默认值）。
    #[default]
    Ltr,
    /// 从右到左（`ar`、`he`/`iw`、`fa`、`ur`、`ps`、`sd`、`yi`、`dv`、`ug`、`ckb`）。
    Rtl,
}

/// CLDR 复数类别（`SPEC-V4-04-R4`）。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum PluralCategory {
    /// `zero`（例如阿拉伯语 `0`）。
    Zero,
    /// `one`。
    One,
    /// `two`（例如阿拉伯语/希伯来语 `2`）。
    Two,
    /// `few`（例如阿拉伯语 `3..=10 mod 100`）。
    Few,
    /// `many`（例如阿拉伯语 `11..=99 mod 100`）。
    Many,
    /// `other`。
    Other,
}

impl PluralCategory {
    /// 返回 CLDR 标准小写标签（`"zero"`..`"other"`）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Zero => "zero",
            Self::One => "one",
            Self::Two => "two",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }
}

fn primary_subtag_lower(locale: &str) -> String {
    let trimmed = locale.trim();
    let end = trimmed.find(['-', '_', '.', '@']).unwrap_or(trimmed.len());
    trimmed[..end].to_ascii_lowercase()
}

fn normalize_map_key(locale: &str) -> Option<String> {
    let trimmed = locale.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized: String = trimmed
        .chars()
        .map(|c| {
            if c == '_' {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn canonicalize_bcp47_casing(locale: &str) -> Option<String> {
    let trimmed = locale.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for (idx, raw_subtag) in trimmed.split(['-', '_']).enumerate() {
        if raw_subtag.is_empty() {
            continue;
        }
        let formatted = if idx == 0 {
            raw_subtag.to_ascii_lowercase()
        } else if raw_subtag.len() == 4 && raw_subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            let mut s = String::with_capacity(4);
            for (i, b) in raw_subtag.bytes().enumerate() {
                s.push(if i == 0 {
                    b.to_ascii_uppercase() as char
                } else {
                    b.to_ascii_lowercase() as char
                });
            }
            s
        } else if raw_subtag.len() == 2 && raw_subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            raw_subtag.to_ascii_uppercase()
        } else {
            raw_subtag.to_ascii_lowercase()
        };
        parts.push(formatted);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("-"))
    }
}

/// 判断 BCP 47 / POSIX 标签主语言子标签是否属于 RTL 书写体系。
#[must_use]
pub fn is_rtl_locale(locale: &str) -> bool {
    matches!(
        primary_subtag_lower(locale).as_str(),
        "ar" | "he" | "iw" | "fa" | "ur" | "ps" | "sd" | "yi" | "dv" | "ug" | "ckb"
    )
}

/// 解析 BCP 47 标签（忽略大小写，把 `_` 视作 `-`）对应的整数 CLDR 复数类别。
#[must_use]
pub fn plural_category_for(locale: &str, count: u64) -> PluralCategory {
    match primary_subtag_lower(locale).as_str() {
        "ar" => match count {
            0 => PluralCategory::Zero,
            1 => PluralCategory::One,
            2 => PluralCategory::Two,
            _ => match count % 100 {
                3..=10 => PluralCategory::Few,
                11..=99 => PluralCategory::Many,
                _ => PluralCategory::Other,
            },
        },
        "he" | "iw" => match count {
            1 => PluralCategory::One,
            2 => PluralCategory::Two,
            n if n > 10 && n % 10 == 0 => PluralCategory::Many,
            _ => PluralCategory::Other,
        },
        "zh" | "ja" | "ko" => PluralCategory::Other,
        _ => {
            if count == 1 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
    }
}

type PluralBucket = Vec<((String, PluralCategory), String)>;

/// 零外依 `no_std + alloc` 消息目录与复数选择表（`SPEC-V4-04-R4`）。
///
/// 全部公共查询均返回 owned `String` / `Option<String>`（平扁 API，零 `<'a>` 借用返回）。
/// 内部规范化契约：
/// - `active_locale` / `fallback_locale` 始终保存规范化 BCP 47 形式（`ll-Title4-UPPER2`，例如 `"ar-SA"`、`"zh-Hans-CN"`、`"en"`）；
/// - `messages` / `plurals` 映射表键统一存小写（例如 `"ar-sa"`），`insert`、`insert_plural` 与查询路径均执行相同归一化。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct I18nCatalog {
    active_locale: String,
    fallback_locale: String,
    messages: Vec<(String, Vec<(String, String)>)>,
    plurals: Vec<(String, PluralBucket)>,
}

impl I18nCatalog {
    /// 创建空目录；`default_locale` 为空或仅含空白时回退为 `"en"`（同时作为 `active_locale` 与 `fallback_locale`）。
    #[must_use]
    pub fn new(default_locale: &str) -> Self {
        let canonical =
            canonicalize_bcp47_casing(default_locale).unwrap_or_else(|| String::from("en"));
        Self {
            active_locale: canonical.clone(),
            fallback_locale: canonical,
            messages: Vec::new(),
            plurals: Vec::new(),
        }
    }

    /// 切换活动 locale；空串或仅含空白时忽略，保留原值；非空值规范化为 `ll-Title4-UPPER2`。
    pub fn set_locale(&mut self, locale: &str) {
        if let Some(canonical) = canonicalize_bcp47_casing(locale) {
            self.active_locale = canonical;
        }
    }

    /// 返回当前活动 locale 的规范化 BCP 47 owned 副本（`ll-Title4-UPPER2`）。
    #[must_use]
    pub fn locale(&self) -> String {
        self.active_locale.clone()
    }

    /// 注册单条消息（`locale` 内部规范化为小写映射键；空 `locale` 忽略）。
    pub fn insert(&mut self, locale: &str, key: &str, template: &str) {
        let Some(map_key) = normalize_map_key(locale) else {
            return;
        };
        let loc_idx = match self
            .messages
            .binary_search_by(|(k, _)| k.as_str().cmp(map_key.as_str()))
        {
            Ok(i) => i,
            Err(i) => {
                self.messages.insert(i, (map_key, Vec::new()));
                i
            }
        };
        let bucket = &mut self.messages[loc_idx].1;
        match bucket.binary_search_by(|(k, _)| k.as_str().cmp(key)) {
            Ok(i) => bucket[i].1 = template.to_string(),
            Err(i) => bucket.insert(i, (key.to_string(), template.to_string())),
        }
    }

    /// 注册某 locale + key + CLDR 复数类别的消息模板（支持 `{count}` 占位符；`locale` 内部规范化为小写键；空 `locale` 忽略）。
    pub fn insert_plural(
        &mut self,
        locale: &str,
        key: &str,
        category: PluralCategory,
        template: &str,
    ) {
        let Some(map_key) = normalize_map_key(locale) else {
            return;
        };
        let loc_idx = match self
            .plurals
            .binary_search_by(|(k, _)| k.as_str().cmp(map_key.as_str()))
        {
            Ok(i) => i,
            Err(i) => {
                self.plurals.insert(i, (map_key, Vec::new()));
                i
            }
        };
        let bucket = &mut self.plurals[loc_idx].1;
        match bucket
            .binary_search_by(|((k, c), _)| k.as_str().cmp(key).then_with(|| c.cmp(&category)))
        {
            Ok(i) => bucket[i].1 = template.to_string(),
            Err(i) => bucket.insert(i, ((key.to_string(), category), template.to_string())),
        }
    }

    /// 按「精确 locale → 主语言子标签 → fallback locale」解析消息；缺失返回 `None`。
    #[must_use]
    pub fn get(&self, key: &str) -> Option<String> {
        let exact = self.active_locale.to_ascii_lowercase();
        let lang = primary_subtag_lower(&self.active_locale);
        let fallback = self.fallback_locale.to_ascii_lowercase();

        for candidate in [exact.as_str(), lang.as_str(), fallback.as_str()] {
            if let Ok(li) = self
                .messages
                .binary_search_by(|(k, _)| k.as_str().cmp(candidate))
                && let Ok(ki) = self.messages[li]
                    .1
                    .binary_search_by(|(k, _)| k.as_str().cmp(key))
            {
                return Some(self.messages[li].1[ki].1.clone());
            }
        }
        None
    }

    /// 解析消息；缺失返回 `key.to_owned()`。
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        self.get(key).unwrap_or_else(|| key.to_string())
    }

    /// 按当前活动 locale 与 `count` 选择 CLDR 复数模板并替换全部 `{count}` 占位符。
    /// 回退链：`(active_exact, cat) → (active_exact, Other) → (active_lang, cat) → (active_lang, Other) → (fallback, cat) → (fallback, Other) → key`。
    #[must_use]
    pub fn format_plural(&self, key: &str, count: u64) -> String {
        let category = plural_category_for(&self.active_locale, count);
        let exact = self.active_locale.to_ascii_lowercase();
        let lang = primary_subtag_lower(&self.active_locale);
        let fallback = self.fallback_locale.to_ascii_lowercase();

        let lookup = |loc: &str, cat: PluralCategory| -> Option<&str> {
            let li = self
                .plurals
                .binary_search_by(|(k, _)| k.as_str().cmp(loc))
                .ok()?;
            let ki = self.plurals[li]
                .1
                .binary_search_by(|((k, c), _)| k.as_str().cmp(key).then_with(|| c.cmp(&cat)))
                .ok()?;
            Some(self.plurals[li].1[ki].1.as_str())
        };

        let template = lookup(&exact, category)
            .or_else(|| lookup(&exact, PluralCategory::Other))
            .or_else(|| lookup(&lang, category))
            .or_else(|| lookup(&lang, PluralCategory::Other))
            .or_else(|| lookup(&fallback, category))
            .or_else(|| lookup(&fallback, PluralCategory::Other))
            .unwrap_or(key);

        let count_str = count.to_string();
        template.replace("{count}", &count_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plural_categories_cover_arabic_hebrew_cjk_and_default() {
        assert_eq!(PluralCategory::Zero.as_str(), "zero");
        assert_eq!(PluralCategory::One.as_str(), "one");
        assert_eq!(PluralCategory::Two.as_str(), "two");
        assert_eq!(PluralCategory::Few.as_str(), "few");
        assert_eq!(PluralCategory::Many.as_str(), "many");
        assert_eq!(PluralCategory::Other.as_str(), "other");

        for (count, expected) in [
            (0, PluralCategory::Zero),
            (1, PluralCategory::One),
            (2, PluralCategory::Two),
            (3, PluralCategory::Few),
            (11, PluralCategory::Many),
            (100, PluralCategory::Other),
            (103, PluralCategory::Few),
            (111, PluralCategory::Many),
            (200, PluralCategory::Other),
        ] {
            assert_eq!(plural_category_for("ar_SA", count), expected);
        }

        assert_eq!(plural_category_for("he", 1), PluralCategory::One);
        assert_eq!(plural_category_for("he", 2), PluralCategory::Two);
        assert_eq!(plural_category_for("he", 20), PluralCategory::Many);
        assert_eq!(plural_category_for("iw", 5), PluralCategory::Other);
        assert_eq!(plural_category_for("he", 10), PluralCategory::Other);
        assert_eq!(plural_category_for("zh-Hans-CN", 1), PluralCategory::Other);
        assert_eq!(plural_category_for("ja", 2), PluralCategory::Other);
        assert_eq!(plural_category_for("ko", 0), PluralCategory::Other);
        assert_eq!(plural_category_for("en-US", 1), PluralCategory::One);
        assert_eq!(plural_category_for("fr", 2), PluralCategory::Other);
    }

    #[test]
    fn rtl_detection_and_catalog_normalization_work() {
        for loc in ["ar", "ar-SA", "HE_il", "iw", "fa-IR", "ur-PK", "ug", "ckb"] {
            assert!(is_rtl_locale(loc), "{loc} should be RTL");
        }
        for loc in ["en-US", "zh-Hans-CN", "ja-JP", "ko-KR", "fr-FR", ""] {
            assert!(!is_rtl_locale(loc), "{loc} should be LTR");
        }

        let mut cat = I18nCatalog::new("  ");
        assert_eq!(cat.locale(), "en");
        cat.set_locale("zh_hans_cn");
        assert_eq!(cat.locale(), "zh-Hans-CN");
        cat.set_locale("");
        assert_eq!(cat.locale(), "zh-Hans-CN");

        cat.insert("", "ignored", "nope");
        cat.insert_plural("  ", "ignored", PluralCategory::Other, "nope");
        cat.insert("en", "k", "fallback");
        cat.insert("zh", "k", "lang");
        cat.insert("zh-hans-cn", "exact", "exact-val");
        assert_eq!(cat.get("k").as_deref(), Some("lang"));
        assert_eq!(cat.get("exact").as_deref(), Some("exact-val"));
        assert_eq!(cat.get("ignored"), None);
        assert_eq!(cat.t("missing"), "missing");

        cat.insert_plural("zh", "n", PluralCategory::Other, "{count} 项 ({count})");
        assert_eq!(cat.format_plural("n", 7), "7 项 (7)");
    }
}
