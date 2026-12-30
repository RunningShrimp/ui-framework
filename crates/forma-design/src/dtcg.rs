//! 零外部依赖 W3C DTCG 2025.10 JSON 令牌加载器(SPEC-03-R3.2)。
//!
//! 支持 `$value` / `$type` 令牌、嵌套令牌组、十六进制颜色(`#RGB`/`#RGBA`/
//! `#RRGGBB`/`#RRGGBBAA`)、尺寸(`Npx`/`Ndp`/数值)、别名引用(`{group.token}`,
//! 带环路深度护栏)以及可选的 `light` / `dark` 配色分组。

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use forma_kernel::FormaError;

use crate::dlp::{
    Anatomy, ButtonOrder, Colors, CornerRadii, ExtendedColors, FocusKind, FocusStyle, PackSpec,
    PrimaryModifier, ScrollPhysics, ShadowLevel, ShadowScale, SpacingScale, Tokens, TypeScale,
};
use crate::motion::MotionPhysicsTable;

/// 别名解析最大嵌套深度(防循环引用)。
const MAX_ALIAS_DEPTH: u32 = 16;

/// 极简 JSON 值树(仅 DTCG 所需子集)。
#[derive(Clone, Debug)]
enum JsonVal {
    Null,
    Bool,
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(BTreeMap<String, JsonVal>),
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn err(&self, msg: &str) -> FormaError {
        FormaError::InvalidOperation {
            reason: format!("DTCG JSON parse error at byte {}: {msg}", self.pos),
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), FormaError> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            _ => Err(self.err(&format!("expected '{}'", expected as char))),
        }
    }

    fn parse_value(&mut self) -> Result<JsonVal, FormaError> {
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonVal::Str),
            Some(b't') => self.parse_literal(b"true", JsonVal::Bool),
            Some(b'f') => self.parse_literal(b"false", JsonVal::Bool),
            Some(b'n') => self.parse_literal(b"null", JsonVal::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(JsonVal::Num),
            _ => Err(self.err("unexpected token")),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, FormaError> {
        let end = self.pos + lit.len();
        if self.bytes.get(self.pos..end) == Some(lit) {
            self.pos = end;
            Ok(val)
        } else {
            Err(self.err("invalid literal"))
        }
    }

    fn parse_object(&mut self) -> Result<JsonVal, FormaError> {
        self.expect_byte(b'{')?;
        let mut map = BTreeMap::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Obj(map));
        }
        loop {
            let key = self.parse_string()?;
            self.expect_byte(b':')?;
            let val = self.parse_value()?;
            map.insert(key, val);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Obj(map));
                }
                _ => return Err(self.err("expected ',' or '}' in object")),
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonVal, FormaError> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Arr(items));
        }
        loop {
            items.push(self.parse_value()?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Arr(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, FormaError> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self
                        .bytes
                        .get(self.pos)
                        .copied()
                        .ok_or_else(|| self.err("unterminated escape"))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex_bytes = self
                                .bytes
                                .get(self.pos..self.pos + 4)
                                .ok_or_else(|| self.err("truncated \\u escape"))?;
                            let hex_str = core::str::from_utf8(hex_bytes)
                                .map_err(|_| self.err("invalid \\u escape"))?;
                            let code = u32::from_str_radix(hex_str, 16)
                                .map_err(|_| self.err("invalid hex in \\u escape"))?;
                            self.pos += 4;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                        }
                        _ => return Err(self.err("unsupported escape sequence")),
                    }
                }
                _ => {
                    // Decode UTF-8 directly from the input slice to keep multi-byte chars intact.
                    let start = self.pos - 1;
                    let tail = core::str::from_utf8(&self.bytes[start..])
                        .ok()
                        .and_then(|s| s.chars().next());
                    if let Some(ch) = tail {
                        out.push(ch);
                        self.pos = start + ch.len_utf8();
                    } else if b < 0x80 {
                        out.push(b as char);
                    } else {
                        let end = self.pos.min(self.bytes.len());
                        let mut len = 1;
                        while len < 4 && end - 1 + len <= self.bytes.len() {
                            if let Ok(s) = core::str::from_utf8(&self.bytes[start..start + len]) {
                                out.push_str(s);
                                self.pos = start + len;
                                break;
                            }
                            len += 1;
                        }
                        if self.pos == start + 1 {
                            return Err(self.err("invalid UTF-8 byte in string"));
                        }
                    }
                }
            }
        }
        Err(self.err("unterminated string"))
    }

    fn parse_number(&mut self) -> Result<f64, FormaError> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == digits_start {
            return Err(self.err("invalid number"));
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            while let Some(&b) = self.bytes.get(self.pos) {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while let Some(&b) = self.bytes.get(self.pos) {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        let raw = core::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.err("invalid number encoding"))?;
        raw.parse::<f64>().map_err(|_| self.err("invalid number"))
    }
}

/// 扁平化后的 DTCG 令牌。
#[derive(Clone, Debug)]
struct FlatToken {
    value: JsonVal,
    ty: Option<String>,
}

fn flatten_tokens(
    obj: &BTreeMap<String, JsonVal>,
    prefix: &str,
    out: &mut BTreeMap<String, FlatToken>,
) {
    for (k, v) in obj {
        if k.starts_with('$') {
            continue;
        }
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        if let JsonVal::Obj(child) = v {
            if let Some(val) = child.get("$value") {
                let ty = child.get("$type").and_then(|t| match t {
                    JsonVal::Str(s) => Some(s.clone()),
                    _ => None,
                });
                out.insert(
                    path,
                    FlatToken {
                        value: val.clone(),
                        ty,
                    },
                );
            } else {
                flatten_tokens(child, &path, out);
            }
        }
    }
}

fn resolve_alias<'a>(
    tokens: &'a BTreeMap<String, FlatToken>,
    val: &'a JsonVal,
    depth: u32,
) -> Result<&'a JsonVal, FormaError> {
    if depth > MAX_ALIAS_DEPTH {
        return Err(FormaError::InvalidOperation {
            reason: "DTCG token alias cycle or depth exceeded".to_string(),
        });
    }
    if let JsonVal::Str(s) = val
        && let Some(inner) = s.strip_prefix('{').and_then(|t| t.strip_suffix('}'))
    {
        let target = tokens
            .get(inner)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("DTCG unresolved alias `{{{inner}}}`"),
            })?;
        return resolve_alias(tokens, &target.value, depth + 1);
    }
    Ok(val)
}

fn parse_hex_color(raw: &str) -> Result<[u8; 4], FormaError> {
    let hex = raw
        .trim()
        .strip_prefix('#')
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("DTCG color must start with '#': `{raw}`"),
        })?;
    let parse_pair = |idx: usize| -> Result<u8, FormaError> {
        let slice = hex
            .get(idx..idx + 2)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("DTCG hex color truncated: `{raw}`"),
            })?;
        u8::from_str_radix(slice, 16).map_err(|_| FormaError::InvalidOperation {
            reason: format!("DTCG invalid hex byte in `{raw}`"),
        })
    };
    let expand_nibble = |idx: usize| -> Result<u8, FormaError> {
        let slice = hex
            .get(idx..idx + 1)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("DTCG hex color truncated: `{raw}`"),
            })?;
        let n = u8::from_str_radix(slice, 16).map_err(|_| FormaError::InvalidOperation {
            reason: format!("DTCG invalid hex digit in `{raw}`"),
        })?;
        Ok((n << 4) | n)
    };
    match hex.len() {
        3 => Ok([expand_nibble(0)?, expand_nibble(1)?, expand_nibble(2)?, 255]),
        4 => Ok([
            expand_nibble(0)?,
            expand_nibble(1)?,
            expand_nibble(2)?,
            expand_nibble(3)?,
        ]),
        6 => Ok([parse_pair(0)?, parse_pair(2)?, parse_pair(4)?, 255]),
        8 => Ok([
            parse_pair(0)?,
            parse_pair(2)?,
            parse_pair(4)?,
            parse_pair(6)?,
        ]),
        _ => Err(FormaError::InvalidOperation {
            reason: format!("DTCG unsupported hex color length: `{raw}`"),
        }),
    }
}

fn parse_dimension(val: &JsonVal) -> Result<f32, FormaError> {
    match val {
        JsonVal::Num(n) if n.is_finite() => Ok(*n as f32),
        JsonVal::Str(s) => {
            let trimmed = s.trim();
            let num_str = trimmed
                .strip_suffix("px")
                .or_else(|| trimmed.strip_suffix("dp"))
                .or_else(|| trimmed.strip_suffix("pt"))
                .unwrap_or(trimmed);
            num_str
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("DTCG invalid dimension: `{s}`"),
                })
        }
        _ => Err(FormaError::InvalidOperation {
            reason: "DTCG dimension must be a number or 'Npx'/'Ndp' string".to_string(),
        }),
    }
}

fn parse_color_components(
    map: &BTreeMap<String, JsonVal>,
    key: &str,
) -> Result<Option<(String, Vec<f32>, f32)>, FormaError> {
    let Some(cs_val) = map.get("colorSpace") else {
        return Ok(None);
    };
    let JsonVal::Str(cs) = cs_val else {
        return Err(FormaError::InvalidOperation {
            reason: format!("DTCG color `{key}` colorSpace must be a string"),
        });
    };
    let Some(JsonVal::Arr(comp_vals)) = map.get("components") else {
        return Err(FormaError::InvalidOperation {
            reason: format!("DTCG color `{key}` requires `components` array"),
        });
    };
    let mut comps = Vec::with_capacity(comp_vals.len());
    for item in comp_vals {
        match item {
            JsonVal::Num(n) if n.is_finite() => comps.push(*n as f32),
            JsonVal::Null => comps.push(0.0),
            JsonVal::Str(s) if s == "none" => comps.push(0.0),
            _ => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("DTCG color `{key}` component must be number or 'none'"),
                });
            }
        }
    }
    let alpha = match map.get("alpha") {
        Some(JsonVal::Num(a)) if a.is_finite() => *a as f32,
        Some(_) => {
            return Err(FormaError::InvalidOperation {
                reason: format!("DTCG color `{key}` alpha must be a finite number"),
            });
        }
        None => 1.0,
    };
    Ok(Some((cs.clone(), comps, alpha)))
}

fn parse_wide_color_val(
    tokens: &BTreeMap<String, FlatToken>,
    tok: &FlatToken,
    key: &str,
) -> Result<Option<crate::color::WideColor>, FormaError> {
    let is_declared_color = tok.ty.as_deref() == Some("color");
    let resolved = resolve_alias(tokens, &tok.value, 0)?;
    let JsonVal::Obj(map) = resolved else {
        return Ok(None);
    };
    if !is_declared_color && !(map.contains_key("colorSpace") && map.contains_key("components")) {
        return Ok(None);
    }
    let Some((cs, comps, alpha)) = parse_color_components(map, key)? else {
        return Ok(None);
    };
    crate::color::parse_dtcg_wide_color(&cs, &comps, alpha).map(Some)
}

fn parse_color_val(
    tokens: &BTreeMap<String, FlatToken>,
    val: &JsonVal,
    key: &str,
) -> Result<[u8; 4], FormaError> {
    let resolved = resolve_alias(tokens, val, 0)?;
    match resolved {
        JsonVal::Str(s) => parse_hex_color(s),
        JsonVal::Obj(map) => {
            if let Some((cs, comps, alpha)) = parse_color_components(map, key)? {
                crate::color::parse_dtcg_color_space(&cs, &comps, alpha)
            } else if let Some(JsonVal::Str(hex)) = map.get("hex") {
                parse_hex_color(hex)
            } else {
                Err(FormaError::InvalidOperation {
                    reason: format!(
                        "DTCG color object `{key}` requires `colorSpace`+`components` or `hex`"
                    ),
                })
            }
        }
        _ => Err(FormaError::InvalidOperation {
            reason: format!("DTCG color token `{key}` must be a hex string or color object"),
        }),
    }
}

fn lookup_color(
    tokens: &BTreeMap<String, FlatToken>,
    keys: &[&str],
    default: [u8; 4],
) -> Result<[u8; 4], FormaError> {
    for key in keys {
        if let Some(tok) = tokens.get(*key) {
            return parse_color_val(tokens, &tok.value, key);
        }
    }
    Ok(default)
}

fn lookup_typography(
    tokens: &BTreeMap<String, FlatToken>,
    keys: &[&str],
    default_size: u16,
) -> Result<(u16, Option<u16>), FormaError> {
    for key in keys {
        if let Some(tok) = tokens.get(*key) {
            let resolved = resolve_alias(tokens, &tok.value, 0)?;
            return match resolved {
                JsonVal::Obj(map) => {
                    let size = if let Some(fs) = map.get("fontSize") {
                        let v = parse_dimension(resolve_alias(tokens, fs, 0)?)?;
                        crate::math::round_f32(v).clamp(0.0, f32::from(u16::MAX)) as u16
                    } else {
                        default_size
                    };
                    if let Some(ff) = map.get("fontFamily")
                        && !matches!(ff, JsonVal::Str(_) | JsonVal::Arr(_))
                    {
                        return Err(FormaError::InvalidOperation {
                            reason: format!(
                                "DTCG typography `{key}` fontFamily must be string or array"
                            ),
                        });
                    }
                    if let Some(fw) = map.get("fontWeight")
                        && !matches!(fw, JsonVal::Num(_) | JsonVal::Str(_))
                    {
                        return Err(FormaError::InvalidOperation {
                            reason: format!(
                                "DTCG typography `{key}` fontWeight must be number or string"
                            ),
                        });
                    }
                    if let Some(ls) = map.get("letterSpacing") {
                        let _ = parse_dimension(resolve_alias(tokens, ls, 0)?)?;
                    }
                    let line_height_pct = if let Some(lh) = map.get("lineHeight") {
                        let raw = parse_dimension(resolve_alias(tokens, lh, 0)?)?;
                        let pct = if raw <= 10.0 { raw * 100.0 } else { raw };
                        Some(crate::math::round_f32(pct).clamp(0.0, f32::from(u16::MAX)) as u16)
                    } else {
                        None
                    };
                    Ok((size, line_height_pct))
                }
                other => {
                    let v = parse_dimension(other)?;
                    let size = crate::math::round_f32(v).clamp(0.0, f32::from(u16::MAX)) as u16;
                    Ok((size, None))
                }
            };
        }
    }
    Ok((default_size, None))
}

fn lookup_shadow_level(
    tokens: &BTreeMap<String, FlatToken>,
    key: &str,
    default: ShadowLevel,
) -> Result<ShadowLevel, FormaError> {
    let Some(tok) = tokens.get(key) else {
        return Ok(default);
    };
    let resolved = resolve_alias(tokens, &tok.value, 0)?;
    let layer = match resolved {
        JsonVal::Obj(map) => map,
        JsonVal::Arr(items) => match items.first() {
            Some(JsonVal::Obj(map)) => map,
            Some(_) => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("DTCG shadow `{key}` array entries must be objects"),
                });
            }
            None => return Ok(ShadowLevel::NONE),
        },
        _ => {
            return Err(FormaError::InvalidOperation {
                reason: format!("DTCG shadow `{key}` must be an object or array"),
            });
        }
    };
    let dim = |field: &str, fallback: f32| -> Result<f32, FormaError> {
        match layer.get(field) {
            Some(v) => parse_dimension(resolve_alias(tokens, v, 0)?),
            None => Ok(fallback),
        }
    };
    let color = match layer.get("color") {
        Some(v) => parse_color_val(tokens, v, key)?,
        None => default.color,
    };
    Ok(ShadowLevel {
        offset_x: dim("offsetX", default.offset_x)?,
        offset_y: dim("offsetY", default.offset_y)?,
        blur: dim("blur", default.blur)?,
        spread: dim("spread", default.spread)?,
        color,
    })
}

fn lookup_dim_u16(
    tokens: &BTreeMap<String, FlatToken>,
    keys: &[&str],
    default: u16,
) -> Result<u16, FormaError> {
    for key in keys {
        if let Some(tok) = tokens.get(*key) {
            let resolved = resolve_alias(tokens, &tok.value, 0)?;
            let v = parse_dimension(resolved)?;
            return Ok(crate::math::round_f32(v).clamp(0.0, f32::from(u16::MAX)) as u16);
        }
    }
    Ok(default)
}

fn lookup_dim_f32(
    tokens: &BTreeMap<String, FlatToken>,
    keys: &[&str],
    default: f32,
) -> Result<f32, FormaError> {
    for key in keys {
        if let Some(tok) = tokens.get(*key) {
            let resolved = resolve_alias(tokens, &tok.value, 0)?;
            return parse_dimension(resolved);
        }
    }
    Ok(default)
}

fn lookup_str<'a>(
    tokens: &'a BTreeMap<String, FlatToken>,
    keys: &[&str],
) -> Result<Option<&'a str>, FormaError> {
    for key in keys {
        if let Some(tok) = tokens.get(*key) {
            let resolved = resolve_alias(tokens, &tok.value, 0)?;
            if let JsonVal::Str(s) = resolved {
                return Ok(Some(s.as_str()));
            }
        }
    }
    Ok(None)
}

fn extract_colors(
    tokens: &BTreeMap<String, FlatToken>,
    prefix: &str,
    base: Colors,
) -> Result<Colors, FormaError> {
    let k = |name: &str| {
        if prefix.is_empty() {
            format!("color.{name}")
        } else {
            format!("color.{prefix}.{name}")
        }
    };
    let k_alt = |name: &str| {
        if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        }
    };
    let get = |a: &str, b: &str, def: [u8; 4]| {
        let p1 = k(a);
        let p2 = k(b);
        let p3 = k_alt(a);
        lookup_color(tokens, &[&p1, &p2, &p3], def)
    };
    Ok(Colors {
        background: get("background", "bg", base.background)?,
        surface: get("surface", "surface", base.surface)?,
        elevated: get("elevated", "surface-elevated", base.elevated)?,
        text: get("text", "foreground", base.text)?,
        text_muted: get("text_muted", "text-muted", base.text_muted)?,
        accent: get("accent", "primary", base.accent)?,
        on_accent: get("on_accent", "on-accent", base.on_accent)?,
        danger: get("danger", "error", base.danger)?,
        border: get("border", "outline", base.border)?,
        focus_ring: get("focus_ring", "focus-ring", base.focus_ring)?,
    })
}

fn extract_ext_colors(
    tokens: &BTreeMap<String, FlatToken>,
    prefix: &str,
    base: ExtendedColors,
) -> Result<ExtendedColors, FormaError> {
    let k = |name: &str| {
        if prefix.is_empty() {
            format!("color.{name}")
        } else {
            format!("color.{prefix}.{name}")
        }
    };
    Ok(ExtendedColors {
        surface_container: lookup_color(
            tokens,
            &[&k("surface_container"), &k("surface-container")],
            base.surface_container,
        )?,
        outline: lookup_color(tokens, &[&k("outline"), &k("border")], base.outline)?,
        warning: lookup_color(tokens, &[&k("warning")], base.warning)?,
        success: lookup_color(tokens, &[&k("success")], base.success)?,
        info: lookup_color(tokens, &[&k("info")], base.info)?,
        scrim: lookup_color(tokens, &[&k("scrim")], base.scrim)?,
        shadow: lookup_color(tokens, &[&k("shadow")], base.shadow)?,
    })
}

/// 从 W3C DTCG 2025.10 JSON 字符串解析 [`PackSpec`](SPEC-03-R3.2)。
///
/// 顶层 `$id` 或 `id` 指定包 ID(缺省拒绝并返回错误,防止匿名覆盖内置包)。
/// 支持 `color.*`、`color.light.*`、`color.dark.*`、`spacing.*`、`radius.*`、
/// `typography.*`、`focus.style`、`anatomy.*` 等分组。
///
/// # Errors
///
/// JSON 非法、缺少包 ID、颜色/尺寸格式错误或别名引用循环时返回
/// [`FormaError::InvalidOperation`]。
pub fn load_dtcg_json(input: &str) -> Result<PackSpec, FormaError> {
    let base = crate::dlp::find_builtin_spec_owned("default").ok_or_else(|| {
        FormaError::InvalidOperation {
            reason: "missing built-in default PackSpec".to_string(),
        }
    })?;
    apply_dtcg_json(base, input, true)
}

/// 将 W3C DTCG 2025.10 JSON 覆盖应用到指定基础 [`PackSpec`] 上。
///
/// `require_id = true` 用于注册表加载(防止匿名覆盖内置包);
/// `require_id = false` 用于 [`crate::theme::Theme::with_dtcg_json`] 局部覆写。
pub(crate) fn apply_dtcg_json(
    mut base: PackSpec,
    input: &str,
    require_id: bool,
) -> Result<PackSpec, FormaError> {
    let mut parser = Parser::new(input);
    let root_val = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos < parser.bytes.len() {
        return Err(parser.err("trailing characters after root JSON value"));
    }
    let JsonVal::Obj(root_obj) = root_val else {
        return Err(FormaError::InvalidOperation {
            reason: "DTCG JSON root must be an object".to_string(),
        });
    };

    let mut flat = BTreeMap::new();
    flatten_tokens(&root_obj, "", &mut flat);

    let parsed_id = root_obj
        .get("$id")
        .or_else(|| root_obj.get("id"))
        .and_then(|v| match v {
            JsonVal::Str(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        });
    let id = match parsed_id {
        Some(id) => id,
        None if !require_id => base.id.clone(),
        None => {
            return Err(FormaError::InvalidOperation {
                reason: "DTCG JSON must declare non-empty top-level `id` or `$id`".to_string(),
            });
        }
    };

    let mut light_colors = extract_colors(&flat, "", base.light.colors)?;
    light_colors = extract_colors(&flat, "light", light_colors)?;
    // Partial overlays (`!require_id`) propagate top-level `color.*` into dark tokens
    // before applying any `color.dark.*` overrides so dark themes receive shared edits.
    let dark_base_colors = if require_id {
        base.dark.colors
    } else {
        extract_colors(&flat, "", base.dark.colors)?
    };
    let mut dark_colors = extract_colors(&flat, "dark", dark_base_colors)?;

    let light_ext = extract_ext_colors(&flat, "", base.light_ext)?;
    let light_ext = extract_ext_colors(&flat, "light", light_ext)?;
    let dark_base_ext = if require_id {
        base.dark_ext
    } else {
        extract_ext_colors(&flat, "", base.dark_ext)?
    };
    let dark_ext = extract_ext_colors(&flat, "dark", dark_base_ext)?;

    let spacing = SpacingScale {
        xs: lookup_dim_u16(&flat, &["spacing.xs"], base.light.spacing.xs)?,
        sm: lookup_dim_u16(&flat, &["spacing.sm"], base.light.spacing.sm)?,
        md: lookup_dim_u16(&flat, &["spacing.md"], base.light.spacing.md)?,
        lg: lookup_dim_u16(&flat, &["spacing.lg"], base.light.spacing.lg)?,
    };

    let (display_size, _) = lookup_typography(
        &flat,
        &["typography.display", "font.size.display"],
        base.light.type_scale.display,
    )?;
    let (headline_size, _) = lookup_typography(
        &flat,
        &["typography.headline", "font.size.headline"],
        base.light.type_scale.headline,
    )?;
    let (title_size, _) = lookup_typography(
        &flat,
        &["typography.title", "font.size.title"],
        base.light.type_scale.title,
    )?;
    let (body_size, body_lh) = lookup_typography(
        &flat,
        &["typography.body", "font.size.body"],
        base.light.type_scale.body,
    )?;
    let (label_size, _) = lookup_typography(
        &flat,
        &["typography.label", "font.size.label"],
        base.light.type_scale.label,
    )?;
    let (caption_size, _) = lookup_typography(
        &flat,
        &["typography.caption", "font.size.caption"],
        base.light.type_scale.caption,
    )?;
    let (mono_size, _) = lookup_typography(
        &flat,
        &["typography.mono", "font.size.mono"],
        base.light.type_scale.mono,
    )?;
    let line_height_pct = lookup_dim_u16(
        &flat,
        &["typography.line_height_pct"],
        body_lh.unwrap_or(base.light.type_scale.line_height_pct),
    )?;
    let type_scale = TypeScale {
        display: display_size,
        headline: headline_size,
        title: title_size,
        body: body_size,
        label: label_size,
        caption: caption_size,
        mono: mono_size,
        line_height_pct,
    };

    let corner_radius = lookup_dim_u16(
        &flat,
        &["radius.md", "radius.default", "corner_radius"],
        base.light.corner_radius,
    )?;
    let radii = CornerRadii {
        sm: lookup_dim_f32(
            &flat,
            &["radius.sm"],
            if require_id {
                f32::from(corner_radius.saturating_sub(2))
            } else {
                base.radii.sm
            },
        )?,
        md: lookup_dim_f32(
            &flat,
            &["radius.md", "radius.default", "corner_radius"],
            if require_id {
                f32::from(corner_radius)
            } else {
                base.radii.md
            },
        )?,
        lg: lookup_dim_f32(
            &flat,
            &["radius.lg"],
            if require_id {
                f32::from(corner_radius.saturating_add(4))
            } else {
                base.radii.lg
            },
        )?,
        pill: lookup_dim_f32(
            &flat,
            &["radius.pill"],
            if require_id { 999.0 } else { base.radii.pill },
        )?,
    };

    let mut border_width = lookup_dim_u16(
        &flat,
        &["border.width", "borderWidth"],
        base.light.border_width,
    )?;
    if let Some(border_tok) = flat.get("border.default") {
        let resolved = resolve_alias(&flat, &border_tok.value, 0)?;
        if let JsonVal::Obj(map) = resolved {
            if let Some(w) = map.get("width") {
                let v = parse_dimension(resolve_alias(&flat, w, 0)?)?;
                border_width = crate::math::round_f32(v).clamp(0.0, f32::from(u16::MAX)) as u16;
            }
            if let Some(c) = map.get("color") {
                let border_color = parse_color_val(&flat, c, "border.default.color")?;
                light_colors.border = border_color;
                if !require_id && !flat.contains_key("color.dark.border") {
                    dark_colors.border = border_color;
                }
            }
        } else {
            return Err(FormaError::InvalidOperation {
                reason: "DTCG border.default must be a composite object".to_string(),
            });
        }
    }
    let focus_ring_width = lookup_dim_u16(
        &flat,
        &["focus.width", "focusRingWidth"],
        base.light.focus_ring_width,
    )?;
    let focus_kind = match lookup_str(&flat, &["focus.kind", "focus.style"])? {
        Some("double-ring" | "DoubleRing" | "double_ring") => FocusKind::DoubleRing,
        Some("glow" | "Glow") => FocusKind::Glow,
        Some("dashed" | "Dashed") => FocusKind::Dashed,
        Some("ring" | "Ring") | None => base.focus_style.kind,
        Some(other) => {
            return Err(FormaError::InvalidOperation {
                reason: format!("DTCG unsupported focus kind `{other}`"),
            });
        }
    };

    let primary_modifier = match lookup_str(&flat, &["anatomy.primary_modifier"])? {
        Some("cmd" | "Cmd") => PrimaryModifier::Cmd,
        Some("ctrl" | "Ctrl") => PrimaryModifier::Ctrl,
        _ => base.anatomy.primary_modifier,
    };
    let scroll_physics = match lookup_str(&flat, &["anatomy.scroll_physics"])? {
        Some("rubber-band" | "RubberBand") => ScrollPhysics::RubberBand,
        Some("edge-glow" | "EdgeGlow") => ScrollPhysics::EdgeGlow,
        Some("clamp" | "Clamp") => ScrollPhysics::Clamp,
        _ => base.anatomy.scroll_physics,
    };
    let button_order = match lookup_str(&flat, &["anatomy.button_order"])? {
        Some("primary-leading" | "PrimaryLeading") => ButtonOrder::PrimaryLeading,
        Some("primary-trailing" | "PrimaryTrailing") => ButtonOrder::PrimaryTrailing,
        _ => base.anatomy.button_order,
    };

    let light_tokens = Tokens {
        colors: light_colors,
        spacing,
        type_scale,
        motion: base.light.motion,
        physics: if require_id {
            MotionPhysicsTable::web()
        } else {
            base.light.physics
        },
        corner_radius,
        border_width,
        focus_ring_width,
    };
    let dark_tokens = Tokens {
        colors: dark_colors,
        spacing,
        type_scale,
        motion: base.dark.motion,
        physics: if require_id {
            MotionPhysicsTable::web()
        } else {
            base.dark.physics
        },
        corner_radius,
        border_width,
        focus_ring_width,
    };

    let sm_shadow = lookup_shadow_level(&flat, "shadow.sm", base.shadows.sm)?;
    let md_default = ShadowLevel {
        blur: lookup_dim_f32(&flat, &["shadow.md.blur"], base.shadows.md.blur)?,
        color: if require_id || light_ext.shadow != base.light_ext.shadow {
            light_ext.shadow
        } else {
            base.shadows.md.color
        },
        ..base.shadows.md
    };
    let md_shadow = lookup_shadow_level(&flat, "shadow.md", md_default)?;
    let lg_shadow = lookup_shadow_level(&flat, "shadow.lg", base.shadows.lg)?;
    let shadows = ShadowScale {
        none: ShadowLevel::NONE,
        sm: sm_shadow,
        md: md_shadow,
        lg: lg_shadow,
    };

    let prev_focus_color = base.focus_style.color;
    let prev_light_focus = base.light.colors.focus_ring;
    base.id = id.clone();
    base.aliases.clear();
    base.light = light_tokens;
    base.dark = dark_tokens;
    base.light_ext = light_ext;
    base.dark_ext = dark_ext;
    base.radii = radii;
    base.shadows = shadows;
    base.focus_style = FocusStyle {
        kind: focus_kind,
        width: focus_ring_width,
        offset: base.focus_style.offset,
        color: if require_id || light_colors.focus_ring != prev_light_focus {
            light_colors.focus_ring
        } else {
            prev_focus_color
        },
    };
    base.anatomy = Anatomy {
        button_order,
        primary_modifier,
        scroll_physics,
    };
    base.idiom_pack = id;
    for (key, tok) in &flat {
        if let Some(wide) = parse_wide_color_val(&flat, tok, key)? {
            base.wide_colors.insert(key.clone(), wide);
        } else if tok.ty.as_deref() == Some("color") || base.wide_colors.contains_key(key) {
            base.wide_colors.remove(key);
        }
    }
    Ok(base)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn dtcg_2025_10_parses_structured_colors_composites_and_info() {
        let json = r##"{
            "$id": "dtcg-2025-10-test",
            "color": {
                "accent": {
                    "$type": "color",
                    "$value": {
                        "colorSpace": "oklch",
                        "components": [0.62, 0.40, 255.0],
                        "alpha": 1.0,
                        "hex": "#0000ff"
                    }
                },
                "surface": {
                    "$type": "color",
                    "$value": {
                        "colorSpace": "display-p3",
                        "components": [1.0, 0.0, 0.0],
                        "alpha": 1.0
                    }
                },
                "info": { "$value": "#112233" },
                "dark": {
                    "info": { "$value": "#445566" }
                }
            },
            "typography": {
                "display": {
                    "$type": "typography",
                    "$value": {
                        "fontSize": "34px",
                        "fontWeight": 700
                    }
                },
                "headline": {
                    "$type": "typography",
                    "$value": {
                        "fontSize": "26px",
                        "fontWeight": 600
                    }
                },
                "title": {
                    "$type": "typography",
                    "$value": {
                        "fontFamily": "Inter",
                        "fontSize": "22px",
                        "fontWeight": 600,
                        "letterSpacing": "-0.2px",
                        "lineHeight": 1.3
                    }
                },
                "body": {
                    "$type": "typography",
                    "$value": {
                        "fontFamily": "Inter",
                        "fontSize": "15px",
                        "fontWeight": 400,
                        "lineHeight": 1.5
                    }
                },
                "label": {
                    "$type": "typography",
                    "$value": {
                        "fontSize": "13px",
                        "fontWeight": 500
                    }
                },
                "caption": {
                    "$type": "typography",
                    "$value": {
                        "fontSize": "11px"
                    }
                },
                "mono": {
                    "$type": "typography",
                    "$value": {
                        "fontSize": "12px"
                    }
                }
            },
            "shadow": {
                "sm": {
                    "$type": "shadow",
                    "$value": {
                        "color": "#00000022",
                        "offsetX": "0px",
                        "offsetY": "2px",
                        "blur": "4px",
                        "spread": "1px"
                    }
                },
                "md": {
                    "$type": "shadow",
                    "$value": [
                        {
                            "color": "#00000044",
                            "offsetX": "1px",
                            "offsetY": "6px",
                            "blur": "12px",
                            "spread": "2px"
                        },
                        {
                            "color": "#00000011",
                            "offsetX": "0px",
                            "offsetY": "1px",
                            "blur": "2px",
                            "spread": "0px"
                        }
                    ]
                },
                "lg": {
                    "$type": "shadow",
                    "$value": {
                        "color": { "colorSpace": "srgb", "components": [0.0, 0.0, 0.0], "alpha": 0.5 },
                        "offsetX": "0px",
                        "offsetY": "16px",
                        "blur": "32px",
                        "spread": "0px"
                    }
                }
            },
            "border": {
                "default": {
                    "$type": "border",
                    "$value": {
                        "color": "#abcdef",
                        "width": "2px",
                        "style": "solid"
                    }
                }
            }
        }"##;

        let spec = load_dtcg_json(json).expect("valid DTCG 2025.10 JSON must parse");
        assert!(spec.light.colors.accent[2] > spec.light.colors.accent[0]);
        assert!(spec.light.colors.surface[0] > spec.light.colors.surface[1]);
        assert_eq!(spec.light_ext.info, [0x11, 0x22, 0x33, 255]);
        assert_eq!(spec.dark_ext.info, [0x44, 0x55, 0x66, 255]);
        assert_eq!(spec.light.type_scale.display, 34);
        assert_eq!(spec.light.type_scale.headline, 26);
        assert_eq!(spec.light.type_scale.title, 22);
        assert_eq!(spec.light.type_scale.body, 15);
        assert_eq!(spec.light.type_scale.label, 13);
        assert_eq!(spec.light.type_scale.caption, 11);
        assert_eq!(spec.light.type_scale.mono, 12);
        assert_eq!(spec.light.type_scale.line_height_pct, 150);
        assert_eq!(spec.shadows.sm.blur, 4.0);
        assert_eq!(spec.shadows.sm.offset_y, 2.0);
        assert_eq!(spec.shadows.sm.spread, 1.0);
        assert_eq!(spec.shadows.sm.color, [0, 0, 0, 0x22]);
        assert_eq!(spec.shadows.md.offset_x, 1.0);
        assert_eq!(spec.shadows.md.offset_y, 6.0);
        assert_eq!(spec.shadows.md.blur, 12.0);
        assert_eq!(spec.shadows.md.spread, 2.0);
        assert_eq!(spec.shadows.md.color, [0, 0, 0, 0x44]);
        assert_eq!(spec.shadows.lg.blur, 32.0);
        assert_eq!(spec.shadows.lg.color[3], 128);
        assert_eq!(spec.light.border_width, 2);
        assert_eq!(spec.light.colors.border, [0xab, 0xcd, 0xef, 255]);

        let cycle = r#"{
            "$id": "cycle",
            "color": {
                "a": { "$value": "{color.b}" },
                "b": { "$value": "{color.a}" },
                "accent": { "$value": "{color.a}" }
            }
        }"#;
        assert!(matches!(
            load_dtcg_json(cycle),
            Err(FormaError::InvalidOperation { .. })
        ));
    }
}
