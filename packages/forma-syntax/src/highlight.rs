//! IDE 增量有状态语法高亮器与跨行括号匹配(ADR-021,零外部依赖)。
//!
//! 每行保存词法令牌与退出状态 [`LexerState`];编辑单行时仅向后级联重算,
//! 一旦 `exit_state` 与旧缓存一致立即早停(10k 行文件中改一行常规代码 = O(1) 行重算)。

use crate::highlight_langs::{HighlightLang, SyntaxTheme, TokenKind};
use crate::highlight_lex::{
    lex_line, scan_block_comment, scan_raw_string, scan_raw_string_start, scan_template_string,
    scan_triple_string, skip_char_literal, skip_quoted,
};

/// 语法高亮合并后的富文本样式区间(UTF-8 字节闭开区间,零外部依赖)。
///
/// 字段与 `forma_text::TextSpanSpec` 一一对应,方便上层零成本映射。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyntaxSpan {
    /// 起点字节偏移。
    pub start: u32,
    /// 终点字节偏移(不含)。
    pub end: u32,
    /// 覆盖字重(100–900)。
    pub weight: u16,
    /// 覆盖字号(px)。
    pub size: f32,
    /// 可选前景色(RGBA8)。
    pub color: Option<[u8; 4]>,
    /// 是否斜体。
    pub italic: bool,
    /// 是否带下划线。
    pub underline: bool,
    /// 可选文本背景高亮色(RGBA8)。
    pub background: Option<[u8; 4]>,
}

impl Default for SyntaxSpan {
    fn default() -> Self {
        Self {
            start: 0,
            end: 0,
            weight: 400,
            size: 14.0,
            color: None,
            italic: false,
            underline: false,
            background: None,
        }
    }
}

/// 跨行词法扫描状态机。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum LexerState {
    /// 常规代码态。
    #[default]
    Normal,
    /// 块注释(`depth` 支持 Rust 嵌套 `/* /* */ */`)。
    BlockComment {
        /// 当前嵌套深度(`>= 1`)。
        depth: u8,
    },
    /// Rust 原始字符串(`r#"..."#` / `br#"..."#`)。
    RawString {
        /// 前导 `#` 数量。
        hashes: u8,
    },
    /// Python/TOML 三引号多行字符串(`"""` 或 `'''`)。
    TripleString {
        /// 引号字节(`b'"'` 或 `b'\''`)。
        quote: u8,
    },
    /// TypeScript/JavaScript 反引号模板字符串(`` `...` ``)。
    TemplateString,
}

/// 诊断严重度。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum DiagnosticSeverity {
    /// 提示信息。
    Info,
    /// 警告。
    Warning,
    /// 错误(最高优先级)。
    Error,
}

/// 单行诊断范围(列偏移为 UTF-8 字节闭开区间 `[start_col, end_col)`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct DiagnosticRange {
    /// 0-indexed 行号。
    pub line: usize,
    /// 起始字节列偏移。
    pub start_col: usize,
    /// 结束字节列偏移(不含)。
    pub end_col: usize,
    /// 严重度。
    pub severity: DiagnosticSeverity,
}

/// 单行内的语义令牌字节范围。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct TokenSpan {
    /// 起始字节偏移。
    pub start: usize,
    /// 结束字节偏移(不含)。
    pub end: usize,
    /// 语义令牌类别。
    pub kind: TokenKind,
}

#[derive(Clone, Debug, Default)]
struct CachedLine {
    text: String,
    tokens: Vec<TokenSpan>,
    exit_state: LexerState,
}

/// 增量有状态语法高亮器。
#[derive(Clone, Debug)]
pub struct IncrementalHighlighter {
    lang: HighlightLang,
    lines: Vec<CachedLine>,
}

impl IncrementalHighlighter {
    /// 创建指定语言的空文档高亮器。
    #[must_use]
    pub fn new(lang: HighlightLang) -> Self {
        Self {
            lang,
            lines: Vec::new(),
        }
    }

    /// 返回当前语言。
    #[must_use]
    pub const fn lang(&self) -> HighlightLang {
        self.lang
    }

    /// 整体载入文档并全量词法扫描。
    pub fn set_document(&mut self, lang: HighlightLang, lines: Vec<String>) {
        self.lang = lang;
        self.lines.clear();
        self.lines.reserve(lines.len());
        let mut state = LexerState::Normal;
        for text in lines {
            let (tokens, exit_state) = lex_line(self.lang, &text, state);
            state = exit_state;
            self.lines.push(CachedLine {
                text,
                tokens,
                exit_state,
            });
        }
    }

    /// 增量更新单行文本并仅在退出状态变更时向后级联重算,返回实际重算的行数。
    pub fn update_line(&mut self, line_idx: usize, new_text: impl Into<String>) -> usize {
        if line_idx >= self.lines.len() {
            return 0;
        }
        let text = new_text.into();
        let entry = if line_idx == 0 {
            LexerState::Normal
        } else {
            self.lines[line_idx - 1].exit_state
        };
        let (tokens, mut exit_state) = lex_line(self.lang, &text, entry);
        let prev_exit = self.lines[line_idx].exit_state;
        self.lines[line_idx] = CachedLine {
            text,
            tokens,
            exit_state,
        };
        let mut relexed = 1;
        if exit_state == prev_exit {
            return relexed;
        }
        for line in self.lines.iter_mut().skip(line_idx + 1) {
            let old_exit = line.exit_state;
            let (next_tokens, next_exit) = lex_line(self.lang, &line.text, exit_state);
            line.tokens = next_tokens;
            line.exit_state = next_exit;
            relexed += 1;
            if next_exit == old_exit {
                break;
            }
            exit_state = next_exit;
        }
        relexed
    }

    /// 返回文档总行数。
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// 返回指定行的缓存令牌切片。
    #[must_use]
    pub fn line_tokens(&self, line_idx: usize) -> &[TokenSpan] {
        self.lines
            .get(line_idx)
            .map_or(&[], |l| l.tokens.as_slice())
    }

    /// 返回指定行文本。
    #[must_use]
    pub fn line_text(&self, line_idx: usize) -> Option<&str> {
        self.lines.get(line_idx).map(|l| l.text.as_str())
    }

    /// 导出全部文档行副本(供跨行括号匹配等只读查询使用)。
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.text.clone()).collect()
    }

    /// 合并词法令牌、搜索命中、括号配对与诊断下划线为**有序、无重叠、UTF-8 安全**的 [`SyntaxSpan`]。
    #[must_use]
    pub fn line_spans(
        &self,
        line_idx: usize,
        base_font_size: f32,
        theme: SyntaxTheme,
        diagnostics: &[DiagnosticRange],
        search_query: &str,
        bracket_pair: Option<((usize, usize), (usize, usize))>,
    ) -> Vec<SyntaxSpan> {
        let Some(line) = self.lines.get(line_idx) else {
            return Vec::new();
        };
        let text = line.text.as_str();
        let len = text.len();
        if len == 0 {
            return Vec::new();
        }
        let mut cuts = vec![0, len];
        for tok in &line.tokens {
            cuts.push(clamp_floor(text, tok.start));
            cuts.push(clamp_ceil(text, tok.end));
        }
        let mut search_ranges = Vec::new();
        if !search_query.is_empty() {
            let mut from = 0;
            while let Some(rel) = text.get(from..).and_then(|s| s.find(search_query)) {
                let s = from + rel;
                let e = s + search_query.len();
                cuts.extend([s, e]);
                search_ranges.push((s, e));
                from = e.max(s + 1);
                if from >= len {
                    break;
                }
            }
        }
        let mut bracket_ranges = Vec::new();
        if let Some(((l1, c1), (l2, c2))) = bracket_pair {
            for (bl, bc) in [(l1, c1), (l2, c2)] {
                if bl == line_idx && bc < len && text.is_char_boundary(bc) {
                    let end = clamp_ceil(text, bc + 1);
                    if end > bc {
                        cuts.extend([bc, end]);
                        bracket_ranges.push((bc, end));
                    }
                }
            }
        }
        let mut diag_ranges = Vec::new();
        for d in diagnostics.iter().filter(|d| d.line == line_idx) {
            let s = clamp_floor(text, d.start_col);
            let e = clamp_ceil(text, d.end_col.max(d.start_col.saturating_add(1)));
            if s < e {
                cuts.extend([s, e]);
                diag_ranges.push((s, e, d.severity));
            }
        }
        cuts.sort_unstable();
        cuts.dedup();

        let mut out: Vec<SyntaxSpan> = Vec::new();
        for win in cuts.windows(2) {
            let (a, b) = (win[0], win[1]);
            if a >= b {
                continue;
            }
            let kind = line
                .tokens
                .iter()
                .rev()
                .find(|t| t.start <= a && b <= t.end)
                .map_or(TokenKind::Plain, |t| t.kind);
            let st = theme.style_for(kind);
            let in_search = search_ranges.iter().any(|&(s, e)| s <= a && b <= e);
            let in_bracket = bracket_ranges.iter().any(|&(s, e)| s <= a && b <= e);
            let max_diag = diag_ranges
                .iter()
                .filter(|&&(s, e, _)| s <= a && b <= e)
                .map(|&(_, _, sev)| sev)
                .max();
            let background = if in_search {
                Some(theme.search_match_bg())
            } else if in_bracket {
                Some(theme.bracket_match_bg())
            } else {
                max_diag.map(|sev| {
                    theme.diagnostic_tint(
                        sev == DiagnosticSeverity::Error,
                        sev == DiagnosticSeverity::Warning,
                    )
                })
            };
            let span = SyntaxSpan {
                start: a as u32,
                end: b as u32,
                weight: st.weight,
                size: base_font_size,
                color: Some(st.color),
                italic: st.italic,
                underline: max_diag.is_some(),
                background,
            };
            if let Some(prev) = out.last_mut()
                && prev.end == span.start
                && prev.weight == span.weight
                && prev.size.to_bits() == span.size.to_bits()
                && prev.color == span.color
                && prev.italic == span.italic
                && prev.underline == span.underline
                && prev.background == span.background
            {
                prev.end = span.end;
            } else {
                out.push(span);
            }
        }
        out
    }
}

/// 跨行括号配对查询(支持 `()`、`[]`、`{}`,自动跳过字符串与单/多行注释,默认按 Rust 规则扫描)。
#[must_use]
pub fn find_matching_bracket(
    lines: &[String],
    line_idx: usize,
    byte_col: usize,
) -> Option<((usize, usize), (usize, usize))> {
    find_matching_bracket_for_lang(HighlightLang::Rust, lines, line_idx, byte_col)
}

/// Find the matching bracket pair respecting the given language's comment and string rules.
#[must_use]
pub fn find_matching_bracket_for_lang(
    lang: HighlightLang,
    lines: &[String],
    line_idx: usize,
    byte_col: usize,
) -> Option<((usize, usize), (usize, usize))> {
    let target_line = lines.get(line_idx)?.as_bytes();
    let target_pos = if byte_col < target_line.len() && is_bracket(target_line[byte_col]) {
        byte_col
    } else if byte_col > 0 && byte_col <= target_line.len() && is_bracket(target_line[byte_col - 1])
    {
        byte_col - 1
    } else {
        return None;
    };
    let target = (line_idx, target_pos);
    let mut stack: Vec<(usize, usize, u8)> = Vec::new();
    let mut state = LexerState::Normal;
    let rules = lang.rules();

    for (li, line) in lines.iter().enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match state {
                LexerState::BlockComment { depth } => {
                    (i, state) = scan_block_comment(bytes, i, depth, rules.nested_block_comment);
                }
                LexerState::RawString { hashes } => {
                    (i, state) = scan_raw_string(bytes, i, hashes);
                }
                LexerState::TripleString { quote } => {
                    (i, state) = scan_triple_string(bytes, i, quote);
                }
                LexerState::TemplateString => {
                    (i, state) = scan_template_string(bytes, i, rules.template_strings);
                }
                LexerState::Normal => {
                    if rules.slash_comment
                        && i + 1 < bytes.len()
                        && bytes[i] == b'/'
                        && bytes[i + 1] == b'/'
                    {
                        break;
                    }
                    if rules.hash_comment && bytes[i] == b'#' {
                        break;
                    }
                    if rules.block_comment
                        && i + 1 < bytes.len()
                        && bytes[i] == b'/'
                        && bytes[i + 1] == b'*'
                    {
                        (i, state) =
                            scan_block_comment(bytes, i + 2, 1, rules.nested_block_comment);
                        continue;
                    }
                    if let Some((end, hashes)) = scan_raw_string_start(bytes, i, rules) {
                        (i, state) = scan_raw_string(bytes, end, hashes);
                        continue;
                    }
                    if rules.triple_strings
                        && matches!(bytes[i], b'"' | b'\'')
                        && bytes.get(i + 1) == Some(&bytes[i])
                        && bytes.get(i + 2) == Some(&bytes[i])
                    {
                        (i, state) = scan_triple_string(bytes, i + 3, bytes[i]);
                        continue;
                    }
                    if (rules.template_strings || rules.backtick_raw) && bytes[i] == b'`' {
                        (i, state) = scan_template_string(bytes, i + 1, rules.template_strings);
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i = skip_quoted(bytes, i, b'"');
                        continue;
                    }
                    if bytes[i] == b'\'' {
                        if rules.single_quote_string {
                            i = skip_quoted(bytes, i, b'\'');
                        } else {
                            i = skip_char_literal(bytes, i).unwrap_or(i + 1);
                        }
                        continue;
                    }
                    let b = bytes[i];
                    if matches!(b, b'(' | b'[' | b'{') {
                        stack.push((li, i, b));
                    } else if matches!(b, b')' | b']' | b'}')
                        && let Some((ol, oc, ob)) = stack.pop()
                        && matches!((ob, b), (b'(', b')') | (b'[', b']') | (b'{', b'}'))
                        && ((ol, oc) == target || (li, i) == target)
                    {
                        return Some(((ol, oc), (li, i)));
                    }
                    i += 1;
                }
            }
        }
    }
    None
}

#[inline]
fn is_bracket(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}')
}

#[inline]
fn clamp_floor(text: &str, idx: usize) -> usize {
    let mut p = idx.min(text.len());
    while p > 0 && !text.is_char_boundary(p) {
        p -= 1;
    }
    p
}

#[inline]
fn clamp_ceil(text: &str, idx: usize) -> usize {
    let mut p = idx.min(text.len());
    while p < text.len() && !text.is_char_boundary(p) {
        p += 1;
    }
    p
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn nested_rust_block_comments_cascade_correctly() {
        let mut hl = IncrementalHighlighter::new(HighlightLang::Rust);
        hl.set_document(
            HighlightLang::Rust,
            vec![
                "/* outer /* inner */".into(),
                "still comment */ let x = 1;".into(),
            ],
        );
        assert!(
            hl.line_tokens(0)
                .iter()
                .all(|t| t.kind == TokenKind::Comment)
        );
        assert_eq!(hl.line_tokens(1)[0].kind, TokenKind::Comment);
        assert!(
            hl.line_tokens(1)
                .iter()
                .any(|t| t.kind == TokenKind::Keyword)
        );
    }

    #[test]
    fn multiline_rust_raw_string_persists_across_lines() {
        let mut hl = IncrementalHighlighter::new(HighlightLang::Rust);
        hl.set_document(
            HighlightLang::Rust,
            vec![
                "let s = r##\"line1".into(),
                "\"# not closed yet".into(),
                "done\"##;".into(),
            ],
        );
        assert!(
            hl.line_tokens(1)
                .iter()
                .all(|t| t.kind == TokenKind::String)
        );
        assert_eq!(hl.line_tokens(2)[0].kind, TokenKind::String);
        assert_eq!(hl.line_tokens(2)[1].kind, TokenKind::Punctuation);
    }

    #[test]
    fn ts_template_and_python_triple_strings_span_lines() {
        let mut ts = IncrementalHighlighter::new(HighlightLang::TypeScript);
        ts.set_document(
            HighlightLang::TypeScript,
            vec!["const s = `hello".into(), "world`;".into()],
        );
        assert!(
            ts.line_tokens(1)
                .iter()
                .any(|t| t.kind == TokenKind::String)
        );
        let mut py = IncrementalHighlighter::new(HighlightLang::Python);
        py.set_document(
            HighlightLang::Python,
            vec!["doc = \"\"\"line 1".into(), "line 2\"\"\"".into()],
        );
        assert!(
            py.line_tokens(1)
                .iter()
                .all(|t| t.kind == TokenKind::String)
        );
    }

    #[test]
    fn ten_thousand_line_rust_file_single_edit_relexes_one_line() {
        let lines: Vec<String> = (0..10_000).map(|i| format!("let var_{i} = {i};")).collect();
        let mut hl = IncrementalHighlighter::new(HighlightLang::Rust);
        hl.set_document(HighlightLang::Rust, lines);
        assert_eq!(hl.update_line(5_000, "let var_5000 = 42;"), 1);
        assert!(hl.update_line(100, "/* open comment") > 1);
        assert!(hl.update_line(105, "close */ let z = 1;") > 1);
    }

    #[test]
    fn cross_line_bracket_matching_skips_strings_and_comments() {
        let lines = vec![
            "fn demo() {".into(),
            "    let s = \"}\"; // }".into(),
            "    /* } */".into(),
            "}".into(),
        ];
        assert_eq!(
            find_matching_bracket(&lines, 0, 10),
            Some(((0, 10), (3, 0)))
        );
        assert_eq!(find_matching_bracket(&lines, 3, 0), Some(((0, 10), (3, 0))));
    }

    #[test]
    fn python_bracket_matching_skips_hash_comments_and_strings() {
        let lines = vec![
            "result = fn(  # ( decoy open".into(),
            "    ' ) ',  # ) decoy close".into(),
            "    \"\"\" ) \"\"\"".into(),
            ")".into(),
        ];
        assert_eq!(
            find_matching_bracket_for_lang(HighlightLang::Python, &lines, 0, 11),
            Some(((0, 11), (3, 0)))
        );
        assert_eq!(
            find_matching_bracket_for_lang(HighlightLang::Python, &lines, 3, 0),
            Some(((0, 11), (3, 0)))
        );
    }

    #[test]
    fn bracket_matching_handles_byte_col_past_line_end_without_panic() {
        let lines = vec!["fn f() {}".into()];
        assert_eq!(find_matching_bracket(&lines, 0, 99), None);
        assert_eq!(
            find_matching_bracket(&lines, 0, lines[0].len()),
            Some(((0, 7), (0, 8)))
        );
    }

    #[test]
    fn line_spans_merge_search_bracket_diag_safely_on_cjk() {
        let mut hl = IncrementalHighlighter::new(HighlightLang::Rust);
        let text = "let x = foo(); // 中文注释 foo";
        hl.set_document(HighlightLang::Rust, vec![text.into()]);
        let diags = [DiagnosticRange {
            line: 0,
            start_col: 8,
            end_col: 11,
            severity: DiagnosticSeverity::Error,
        }];
        let spans = hl.line_spans(
            0,
            13.0,
            SyntaxTheme::DarkPlus,
            &diags,
            "foo",
            Some(((0, 11), (0, 12))),
        );
        let mut prev_end = 0;
        for s in &spans {
            assert!(s.start < s.end && s.start >= prev_end);
            assert!(
                text.is_char_boundary(s.start as usize) && text.is_char_boundary(s.end as usize)
            );
            prev_end = s.end;
        }
        assert!(spans.iter().any(|s| s.underline));
        assert!(
            spans
                .iter()
                .any(|s| s.background == Some(SyntaxTheme::DarkPlus.search_match_bg()))
        );
        assert!(
            spans
                .iter()
                .any(|s| s.background == Some(SyntaxTheme::DarkPlus.bracket_match_bg()))
        );
    }
}
