//! Deterministic router state serialization for deep links & cross-OS restore (`SPEC-04-R3.4`).

use forma_kernel::FormaError;

use crate::addons::{
    AddonState, AlignmentOption, BrandMode, DevicePreset, InspectorFlags, LocaleOption, ThemeMode,
    parse_platform, platform_slug,
};
use crate::knobs::KnobState;

/// Serializable workbench view state codec (`#case=...`).
///
/// Navigation stack ownership, route normalization, and back history live in
/// [`forma_runtime::Router`] on `WorkbenchApp`; this struct strictly encodes/decodes the
/// fragment payload.
#[derive(Clone, Debug)]
pub struct RouterState {
    /// Active story identifier.
    pub case_id: String,
    /// Encoded knob key/value pairs sorted deterministically.
    pub knobs: Vec<(String, String)>,
    /// Active addon state.
    pub addons: AddonState,
}

impl RouterState {
    /// Snapshot the current router state from live case, knobs, and addons.
    #[must_use]
    pub fn capture(case_id: impl Into<String>, knobs: &KnobState, addons: AddonState) -> Self {
        Self {
            case_id: case_id.into(),
            knobs: knobs.to_encoded_pairs(),
            addons,
        }
    }

    /// Serialize into a deterministic URL hash string (`#case=...&platform=...`).
    #[must_use]
    pub fn to_hash(&self) -> String {
        let mut parts = vec![
            format!("case={}", pct_encode(&self.case_id)),
            format!("platform={}", platform_slug(self.addons.platform)),
            format!("theme={}", self.addons.theme.slug()),
            format!("brand={}", self.addons.brand.slug()),
            format!("device={}", self.addons.device.slug()),
            format!("scale={:.2}", self.addons.text_scale.clamp(0.8, 3.0)),
            format!("locale={}", self.addons.locale.tag()),
            format!("overlay={}", self.addons.overlay.encode()),
            format!("align={}", self.addons.alignment.slug()),
            format!("zoom={:.2}", self.addons.zoom.clamp(0.5, 2.0)),
            format!("pan={:.1},{:.1}", self.addons.pan.0, self.addons.pan.1),
        ];
        for (k, v) in &self.knobs {
            parts.push(format!("k.{}={}", pct_encode(k), pct_encode(v)));
        }
        format!("#{}", parts.join("&"))
    }

    /// Parse a router hash string back into a [`RouterState`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `case` is missing or a parameter is invalid.
    pub fn parse_hash(hash: &str) -> Result<Self, FormaError> {
        let raw = hash.trim().trim_start_matches('#').trim_start_matches('?');
        let mut case_id: Option<String> = None;
        let mut addons = AddonState::default();
        let mut knobs = Vec::new();
        let err = |msg: String| FormaError::InvalidOperation { reason: msg };

        for pair in raw.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair
                .split_once('=')
                .ok_or_else(|| err(format!("invalid router segment `{pair}`")))?;
            let key = pct_decode(k)?;
            let val = pct_decode(v)?;
            if let Some(knob_name) = key.strip_prefix("k.") {
                knobs.push((knob_name.to_owned(), val));
                continue;
            }
            match key.as_str() {
                "case" => case_id = Some(val),
                "platform" => {
                    addons.platform = parse_platform(&val)
                        .ok_or_else(|| err(format!("unknown platform `{val}`")))?;
                }
                "theme" => {
                    addons.theme = ThemeMode::parse(&val)
                        .ok_or_else(|| err(format!("unknown theme `{val}`")))?;
                }
                "brand" => {
                    addons.brand = BrandMode::parse(&val)
                        .ok_or_else(|| err(format!("unknown brand `{val}`")))?;
                }
                "device" => {
                    addons.device = DevicePreset::parse(&val)
                        .ok_or_else(|| err(format!("unknown device `{val}`")))?;
                }
                "scale" => {
                    let parsed = val
                        .parse::<f32>()
                        .map_err(|e| err(format!("invalid scale `{val}`: {e}")))?;
                    if !parsed.is_finite() {
                        return Err(err(format!("non-finite scale `{val}`")));
                    }
                    addons.text_scale = parsed.clamp(0.8, 3.0);
                }
                "locale" => {
                    addons.locale = LocaleOption::parse(&val)
                        .ok_or_else(|| err(format!("unknown locale `{val}`")))?;
                }
                "overlay" => addons.overlay = InspectorFlags::decode(&val),
                "align" => {
                    addons.alignment = AlignmentOption::parse(&val)
                        .ok_or_else(|| err(format!("unknown alignment `{val}`")))?;
                }
                "zoom" => {
                    let parsed = val
                        .parse::<f32>()
                        .map_err(|e| err(format!("invalid zoom `{val}`: {e}")))?;
                    if !parsed.is_finite() {
                        return Err(err(format!("non-finite zoom `{val}`")));
                    }
                    addons.zoom = parsed.clamp(0.5, 2.0);
                }
                "pan" => {
                    let (px, py) = val
                        .split_once(',')
                        .ok_or_else(|| err(format!("invalid pan `{val}`")))?;
                    let x = px
                        .parse::<f32>()
                        .map_err(|e| err(format!("invalid pan x `{px}`: {e}")))?;
                    let y = py
                        .parse::<f32>()
                        .map_err(|e| err(format!("invalid pan y `{py}`: {e}")))?;
                    addons.pan = (x, y);
                }
                _ => {}
            }
        }
        for i in 1..knobs.len() {
            let mut j = i;
            while j > 0 && knobs[j - 1].0 > knobs[j].0 {
                knobs.swap(j - 1, j);
                j -= 1;
            }
        }
        let case_id = case_id.ok_or_else(|| err(String::from("router hash missing `case`")))?;
        Ok(Self {
            case_id,
            knobs,
            addons,
        })
    }
}

fn pct_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            let hi = hex_digit(byte >> 4);
            let lo = hex_digit(byte & 0x0F);
            out.push(hi);
            out.push(lo);
        }
    }
    out
}

fn hex_digit(v: u8) -> char {
    match v {
        0..=9 => char::from(b'0' + v),
        10..=15 => char::from(b'A' + (v - 10)),
        _ => '0',
    }
}

fn pct_decode(input: &str) -> Result<String, FormaError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(FormaError::InvalidOperation {
                    reason: format!("truncated percent escape in `{input}`"),
                });
            }
            let hi = from_hex(bytes[i + 1])?;
            let lo = from_hex(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|e| FormaError::InvalidOperation {
        reason: format!("router utf-8 decode failed: {e}"),
    })
}

fn from_hex(b: u8) -> Result<u8, FormaError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(FormaError::InvalidOperation {
            reason: format!("invalid hex digit `{}`", char::from(b)),
        }),
    }
}
