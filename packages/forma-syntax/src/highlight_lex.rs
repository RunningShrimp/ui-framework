//! 跨行词法扫描辅助函数(ADR-021,`highlight` 内部子模块)。

use crate::highlight::LexerState;
use crate::highlight::TokenSpan;
use crate::highlight_langs::{HighlightLang, LangRules, TokenKind, in_word_list};

#[inline]
pub(crate) fn matches_hashes(bytes: &[u8], start: usize, hashes: u8) -> bool {
    let h = usize::from(hashes);
    start + h <= bytes.len() && bytes[start..start + h].iter().all(|&b| b == b'#')
}

pub(crate) fn scan_block_comment(
    bytes: &[u8],
    mut i: usize,
    mut depth: u8,
    nested: bool,
) -> (usize, LexerState) {
    while i < bytes.len() {
        if nested && i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth = depth.saturating_add(1);
            i += 2;
        } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
            i += 2;
            if depth <= 1 {
                return (i, LexerState::Normal);
            }
            depth -= 1;
        } else {
            i += 1;
        }
    }
    (i, LexerState::BlockComment { depth })
}

pub(crate) fn scan_raw_string(bytes: &[u8], mut i: usize, hashes: u8) -> (usize, LexerState) {
    while i < bytes.len() {
        if bytes[i] == b'"' && matches_hashes(bytes, i + 1, hashes) {
            return (i + 1 + usize::from(hashes), LexerState::Normal);
        }
        i += 1;
    }
    (i, LexerState::RawString { hashes })
}

pub(crate) fn scan_triple_string(bytes: &[u8], mut i: usize, quote: u8) -> (usize, LexerState) {
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
        } else if i + 2 < bytes.len()
            && bytes[i] == quote
            && bytes[i + 1] == quote
            && bytes[i + 2] == quote
        {
            return (i + 3, LexerState::Normal);
        } else {
            i += 1;
        }
    }
    (i, LexerState::TripleString { quote })
}

pub(crate) fn scan_template_string(
    bytes: &[u8],
    mut i: usize,
    allow_escape: bool,
) -> (usize, LexerState) {
    while i < bytes.len() {
        if allow_escape && bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
        } else if bytes[i] == b'`' {
            return (i + 1, LexerState::Normal);
        } else {
            i += 1;
        }
    }
    (i, LexerState::TemplateString)
}

pub(crate) fn scan_raw_string_start(
    bytes: &[u8],
    i: usize,
    rules: LangRules,
) -> Option<(usize, u8)> {
    if !rules.raw_strings || (i > 0 && is_ident_continue(bytes[i - 1])) {
        return None;
    }
    let mut p = i + usize::from(matches!(bytes.get(i), Some(b'b' | b'c')));
    if bytes.get(p) != Some(&b'r') {
        return None;
    }
    p += 1;
    let mut hashes: u8 = 0;
    while bytes.get(p) == Some(&b'#') {
        hashes = hashes.saturating_add(1);
        p += 1;
    }
    (bytes.get(p) == Some(&b'"')).then_some((p + 1, hashes))
}

pub(crate) fn skip_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
        } else if bytes[i] == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

pub(crate) fn skip_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start
        + if bytes.get(start + 1) == Some(&b'\\') {
            3
        } else {
            2
        };
    while i < bytes.len() && (bytes[i] & 0xC0) == 0x80 {
        i += 1;
    }
    (bytes.get(i) == Some(&b'\'')).then_some(i + 1)
}

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

#[inline]
fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

#[inline]
fn push_tok(tokens: &mut Vec<TokenSpan>, start: usize, end: usize, kind: TokenKind) {
    if start < end {
        tokens.push(TokenSpan { start, end, kind });
    }
}

/// 词法扫描单行文本,返回该行令牌列表与行末退出状态。
pub(crate) fn lex_line(
    lang: HighlightLang,
    line: &str,
    entry: LexerState,
) -> (Vec<TokenSpan>, LexerState) {
    if lang == HighlightLang::Plain {
        return (Vec::new(), LexerState::Normal);
    }
    if line.is_empty() {
        return (Vec::new(), entry);
    }
    let rules = lang.rules();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let (mut i, mut state, mut prev_dot) = (0, entry, false);

    while i < len {
        match state {
            LexerState::BlockComment { depth } => {
                let s = i;
                (i, state) = scan_block_comment(bytes, i, depth, rules.nested_block_comment);
                push_tok(&mut tokens, s, i, TokenKind::Comment);
            }
            LexerState::RawString { hashes } => {
                let s = i;
                (i, state) = scan_raw_string(bytes, i, hashes);
                push_tok(&mut tokens, s, i, TokenKind::String);
            }
            LexerState::TripleString { quote } => {
                let s = i;
                (i, state) = scan_triple_string(bytes, i, quote);
                push_tok(&mut tokens, s, i, TokenKind::String);
            }
            LexerState::TemplateString => {
                let s = i;
                (i, state) = scan_template_string(bytes, i, rules.template_strings);
                push_tok(&mut tokens, s, i, TokenKind::String);
            }
            LexerState::Normal => {
                let (next_i, next_state, next_dot, stop) =
                    lex_normal_step(lang, line, bytes, i, rules, prev_dot, &mut tokens);
                i = next_i;
                state = next_state;
                prev_dot = next_dot;
                if stop {
                    break;
                }
            }
        }
    }
    (tokens, state)
}

fn lex_normal_step(
    lang: HighlightLang,
    line: &str,
    bytes: &[u8],
    mut i: usize,
    rules: LangRules,
    prev_dot: bool,
    tokens: &mut Vec<TokenSpan>,
) -> (usize, LexerState, bool, bool) {
    let len = bytes.len();
    let b = bytes[i];
    if b.is_ascii_whitespace() {
        return (i + 1, LexerState::Normal, prev_dot, false);
    }
    if rules.slash_comment && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
        let doc = matches!(bytes.get(i + 2), Some(b'/' | b'!'));
        push_tok(
            tokens,
            i,
            len,
            if doc {
                TokenKind::DocComment
            } else {
                TokenKind::Comment
            },
        );
        return (len, LexerState::Normal, false, true);
    }
    if rules.hash_comment && b == b'#' {
        push_tok(tokens, i, len, TokenKind::Comment);
        return (len, LexerState::Normal, false, true);
    }
    if rules.block_comment && b == b'/' && bytes.get(i + 1) == Some(&b'*') {
        let doc = matches!(bytes.get(i + 2), Some(b'*' | b'!'));
        let s = i;
        let (end, st) = scan_block_comment(bytes, i + 2, 1, rules.nested_block_comment);
        push_tok(
            tokens,
            s,
            end,
            if doc {
                TokenKind::DocComment
            } else {
                TokenKind::Comment
            },
        );
        return (end, st, false, false);
    }
    if rules.rust_attributes
        && b == b'#'
        && (bytes.get(i + 1) == Some(&b'[')
            || (bytes.get(i + 1) == Some(&b'!') && bytes.get(i + 2) == Some(&b'[')))
    {
        let (s, mut depth) = (i, 0usize);
        while i < len {
            depth += usize::from(bytes[i] == b'[');
            if bytes[i] == b']' {
                depth = depth.saturating_sub(1);
                i += 1;
                if depth == 0 {
                    break;
                }
                continue;
            }
            i += 1;
        }
        push_tok(tokens, s, i, TokenKind::Attribute);
        return (i, LexerState::Normal, false, false);
    }
    if rules.decorator_at && b == b'@' {
        let s = i;
        i += 1;
        while i < len && (is_ident_continue(bytes[i]) || bytes[i] == b'.') {
            i += 1;
        }
        push_tok(tokens, s, i, TokenKind::Attribute);
        return (i, LexerState::Normal, false, false);
    }
    if rules.toml_sections
        && b == b'['
        && tokens.is_empty()
        && let Some(close) = bytes[i + 1..].iter().position(|&c| c == b']')
    {
        let end = i + close + 2;
        push_tok(tokens, i, end, TokenKind::Attribute);
        return (end, LexerState::Normal, false, false);
    }
    if let Some((after_open, hashes)) = scan_raw_string_start(bytes, i, rules) {
        let (end, st) = scan_raw_string(bytes, after_open, hashes);
        push_tok(tokens, i, end, TokenKind::String);
        return (end, st, false, false);
    }
    if rules.triple_strings
        && matches!(b, b'"' | b'\'')
        && bytes.get(i + 1) == Some(&b)
        && bytes.get(i + 2) == Some(&b)
    {
        let (end, st) = scan_triple_string(bytes, i + 3, b);
        push_tok(tokens, i, end, TokenKind::String);
        return (end, st, false, false);
    }
    if (rules.template_strings || rules.backtick_raw) && b == b'`' {
        let (end, st) = scan_template_string(bytes, i + 1, rules.template_strings);
        push_tok(tokens, i, end, TokenKind::String);
        return (end, st, false, false);
    }
    if b == b'"' {
        let end = skip_quoted(bytes, i, b'"');
        let next_non_ws = bytes[end..]
            .iter()
            .find(|c| !c.is_ascii_whitespace())
            .copied();
        let kind = if rules.json_keys && next_non_ws == Some(b':') {
            TokenKind::Property
        } else {
            TokenKind::String
        };
        push_tok(tokens, i, end, kind);
        return (end, LexerState::Normal, false, false);
    }
    if b == b'\'' {
        if rules.single_quote_string {
            let end = skip_quoted(bytes, i, b'\'');
            push_tok(tokens, i, end, TokenKind::String);
            return (end, LexerState::Normal, false, false);
        }
        if rules.rust_lifetimes
            && bytes.get(i + 1).is_some_and(|&c| is_ident_start(c))
            && bytes.get(i + 2) != Some(&b'\'')
        {
            let s = i;
            i += 2;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            if bytes.get(i) != Some(&b'\'') {
                push_tok(tokens, s, i, TokenKind::Lifetime);
                return (i, LexerState::Normal, false, false);
            }
            let end = skip_char_literal(bytes, s).unwrap_or(s + 1);
            push_tok(tokens, s, end, TokenKind::String);
            return (end, LexerState::Normal, false, false);
        }
        let end = skip_char_literal(bytes, i).unwrap_or(i + 1);
        let kind = if end > i + 1 {
            TokenKind::String
        } else {
            TokenKind::Punctuation
        };
        push_tok(tokens, i, end, kind);
        return (end, LexerState::Normal, false, false);
    }
    if b.is_ascii_digit() {
        let s = i;
        i += 1;
        while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.')) {
            i += 1;
        }
        push_tok(tokens, s, i, TokenKind::Number);
        return (i, LexerState::Normal, false, false);
    }
    if is_ident_start(b) {
        let s = i;
        i += 1;
        while i < len && is_ident_continue(bytes[i]) {
            i += 1;
        }
        let word = &line[s..i];
        let next_non_ws = bytes[i..]
            .iter()
            .find(|c| !c.is_ascii_whitespace())
            .copied();
        let kind = if rules.rust_macros && bytes.get(i) == Some(&b'!') {
            i += 1;
            TokenKind::Macro
        } else if in_word_list(word, rules.control_flow) {
            TokenKind::ControlFlow
        } else if in_word_list(word, rules.keywords) {
            TokenKind::Keyword
        } else if in_word_list(word, rules.primitive_types) {
            TokenKind::Type
        } else if next_non_ws == Some(b'(') {
            TokenKind::Function
        } else if (lang == HighlightLang::Toml && next_non_ws == Some(b'=')) || prev_dot {
            TokenKind::Property
        } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            TokenKind::Type
        } else {
            TokenKind::Variable
        };
        push_tok(tokens, s, i, kind);
        return (i, LexerState::Normal, false, false);
    }
    if matches!(
        b,
        b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b':'
    ) {
        push_tok(tokens, i, i + 1, TokenKind::Punctuation);
        return (i + 1, LexerState::Normal, false, false);
    }
    if b == b'.' {
        push_tok(tokens, i, i + 1, TokenKind::Punctuation);
        return (i + 1, LexerState::Normal, true, false);
    }
    if b.is_ascii_punctuation() {
        push_tok(tokens, i, i + 1, TokenKind::Operator);
        return (i + 1, LexerState::Normal, false, false);
    }
    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_tok(tokens, i, i + ch_len, TokenKind::Plain);
    (i + ch_len, LexerState::Normal, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_line_preserves_multiline_block_comment_state() {
        let (_, after_open) = lex_line(HighlightLang::Rust, "/* start", LexerState::Normal);
        assert_eq!(after_open, LexerState::BlockComment { depth: 1 });

        let (blank_toks, after_blank) = lex_line(HighlightLang::Rust, "", after_open);
        assert!(blank_toks.is_empty());
        assert_eq!(after_blank, LexerState::BlockComment { depth: 1 });

        let (cont_toks, after_cont) = lex_line(
            HighlightLang::Rust,
            "still comment */ let x = 1;",
            after_blank,
        );
        assert_eq!(after_cont, LexerState::Normal);
        assert_eq!(cont_toks[0].kind, TokenKind::Comment);
        assert_eq!(cont_toks[0].start, 0);
        assert_eq!(cont_toks[0].end, "still comment */".len());
    }
}
