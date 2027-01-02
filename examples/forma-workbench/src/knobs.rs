//! Knob model for live interactive story tweaking (`SPEC-04-R3.2`).

use forma_kernel::FormaError;

/// Typed knob value supported by the workbench inspector.
#[derive(Clone, Debug, PartialEq)]
pub enum KnobValue {
    /// Boolean toggle value.
    Bool(bool),
    /// Signed 64-bit integer value.
    Int(i64),
    /// Floating-point numeric value.
    Double(f64),
    /// Free-form string value.
    String(String),
    /// Unpremultiplied RGBA8 color swatch.
    Color([u8; 4]),
    /// Indexed choice among fixed labels.
    Enum {
        /// Selected option index.
        index: usize,
        /// Available option labels.
        options: Vec<String>,
    },
    /// Bounded numeric slider value.
    Slider {
        /// Current value.
        value: f64,
        /// Minimum allowed value.
        min: f64,
        /// Maximum allowed value.
        max: f64,
        /// Step increment.
        step: f64,
    },
    /// Optional nested knob value.
    Nullable(Option<Box<KnobValue>>),
}

impl KnobValue {
    /// Return a short deterministic string encoding for `RouterState`.
    #[must_use]
    pub fn encode(&self) -> String {
        match self {
            Self::Bool(b) => format!("b:{b}"),
            Self::Int(i) => format!("i:{i}"),
            Self::Double(d) => format!("d:{d:.4}"),
            Self::String(s) => format!("s:{s}"),
            Self::Color([r, g, b, a]) => format!("c:{r:02x}{g:02x}{b:02x}{a:02x}"),
            Self::Enum { index, .. } => format!("e:{index}"),
            Self::Slider { value, .. } => format!("f:{value:.4}"),
            Self::Nullable(None) => String::from("n:none"),
            Self::Nullable(Some(inner)) => format!("n:{}", inner.encode()),
        }
    }

    /// Apply an encoded router value against this knob's schema/type.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the encoded token is malformed
    /// or incompatible with this knob variant.
    pub fn decode_into(&mut self, encoded: &str) -> Result<(), FormaError> {
        let invalid = |msg: String| FormaError::InvalidOperation { reason: msg };
        match self {
            Self::Bool(b) => {
                let raw = encoded
                    .strip_prefix("b:")
                    .ok_or_else(|| invalid(format!("expected bool knob, got `{encoded}`")))?;
                *b = match raw {
                    "true" | "1" => true,
                    "false" | "0" => false,
                    _ => return Err(invalid(format!("invalid bool knob `{raw}`"))),
                };
            }
            Self::Int(i) => {
                let raw = encoded
                    .strip_prefix("i:")
                    .ok_or_else(|| invalid(format!("expected int knob, got `{encoded}`")))?;
                *i = raw
                    .parse::<i64>()
                    .map_err(|e| invalid(format!("invalid int knob `{raw}`: {e}")))?;
            }
            Self::Double(d) => {
                let raw = encoded
                    .strip_prefix("d:")
                    .ok_or_else(|| invalid(format!("expected double knob, got `{encoded}`")))?;
                let parsed = raw
                    .parse::<f64>()
                    .map_err(|e| invalid(format!("invalid double knob `{raw}`: {e}")))?;
                if !parsed.is_finite() {
                    return Err(invalid(format!("non-finite double knob `{raw}`")));
                }
                *d = parsed;
            }
            Self::String(s) => {
                let raw = encoded
                    .strip_prefix("s:")
                    .ok_or_else(|| invalid(format!("expected string knob, got `{encoded}`")))?;
                *s = raw.to_owned();
            }
            Self::Color(rgba) => {
                let raw = encoded
                    .strip_prefix("c:")
                    .ok_or_else(|| invalid(format!("expected color knob, got `{encoded}`")))?;
                if raw.len() != 8 {
                    return Err(invalid(format!("invalid rgba hex `{raw}`")));
                }
                for (slot, chunk) in rgba.iter_mut().enumerate() {
                    let start = slot * 2;
                    let byte = u8::from_str_radix(&raw[start..start + 2], 16)
                        .map_err(|e| invalid(format!("invalid color byte `{raw}`: {e}")))?;
                    *slot_mut(slot, chunk) = byte;
                }
            }
            Self::Enum { index, options } => {
                let raw = encoded
                    .strip_prefix("e:")
                    .ok_or_else(|| invalid(format!("expected enum knob, got `{encoded}`")))?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|e| invalid(format!("invalid enum index `{raw}`: {e}")))?;
                let max = options.len().saturating_sub(1);
                *index = parsed.min(max);
            }
            Self::Slider {
                value, min, max, ..
            } => {
                let raw = encoded
                    .strip_prefix("f:")
                    .ok_or_else(|| invalid(format!("expected slider knob, got `{encoded}`")))?;
                let parsed = raw
                    .parse::<f64>()
                    .map_err(|e| invalid(format!("invalid slider value `{raw}`: {e}")))?;
                if !parsed.is_finite() {
                    return Err(invalid(format!("non-finite slider value `{raw}`")));
                }
                *value = parsed.clamp(*min, *max);
            }
            Self::Nullable(slot) => {
                let raw = encoded
                    .strip_prefix("n:")
                    .ok_or_else(|| invalid(format!("expected nullable knob, got `{encoded}`")))?;
                if raw == "none" {
                    *slot = None;
                } else if let Some(inner) = slot.as_mut() {
                    inner.decode_into(raw)?;
                } else {
                    *slot = Some(Box::new(KnobValue::String(raw.to_owned())));
                }
            }
        }
        Ok(())
    }

    /// Return a concise display label for the workbench inspector UI.
    #[must_use]
    pub fn display_value(&self) -> String {
        match self {
            Self::Bool(b) => {
                if *b {
                    String::from("true")
                } else {
                    String::from("false")
                }
            }
            Self::Int(i) => i.to_string(),
            Self::Double(d) => format!("{d:.2}"),
            Self::String(s) => s.clone(),
            Self::Color([r, g, b, a]) => format!("#{r:02X}{g:02X}{b:02X}{a:02X}"),
            Self::Enum { index, options } => options
                .get(*index)
                .cloned()
                .unwrap_or_else(|| index.to_string()),
            Self::Slider { value, .. } => format!("{value:.2}"),
            Self::Nullable(None) => String::from("None"),
            Self::Nullable(Some(v)) => v.display_value(),
        }
    }
}

fn slot_mut(_slot: usize, val: &mut u8) -> &mut u8 {
    val
}

/// Declarative descriptor for one knob exposed by a use case.
#[derive(Clone, Debug, PartialEq)]
pub struct KnobSpec {
    /// Stable knob key.
    pub name: String,
    /// Human-readable label.
    pub label: String,
    /// Default value for the story.
    pub default: KnobValue,
}

impl KnobSpec {
    /// Build a new knob descriptor.
    #[must_use]
    pub fn new(name: impl Into<String>, label: impl Into<String>, default: KnobValue) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            default,
        }
    }
}

/// Live mutable knob map bound to the currently active story.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KnobState {
    values: Vec<(String, KnobValue)>,
}

impl KnobState {
    /// Initialize knob values from a story's declared specs.
    #[must_use]
    pub fn from_specs(specs: &[KnobSpec]) -> Self {
        let mut state = Self::default();
        for spec in specs {
            state.set(spec.name.clone(), spec.default.clone());
        }
        state
    }

    #[inline(never)]
    fn find_key(&self, name: &str) -> Result<usize, usize> {
        self.values.binary_search_by(|(k, _)| k.as_str().cmp(name))
    }

    /// Read a knob value by key.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&KnobValue> {
        let idx = self.find_key(name).ok()?;
        Some(&self.values[idx].1)
    }

    /// Insert or replace a knob value.
    pub fn set(&mut self, name: impl Into<String>, value: KnobValue) {
        let key = name.into();
        match self.find_key(&key) {
            Ok(idx) => {
                self.values[idx].1 = value;
            }
            Err(idx) => self.values.insert(idx, (key, value)),
        }
    }

    /// Iterate over all knob entries in deterministic key order.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &KnobValue)> {
        self.values.iter().map(|(k, v)| (k, v))
    }

    /// Read a boolean knob, falling back to `default`.
    #[must_use]
    pub fn bool_or(&self, name: &str, default: bool) -> bool {
        match self.get(name) {
            Some(KnobValue::Bool(v)) => *v,
            _ => default,
        }
    }

    /// Read an integer knob, falling back to `default`.
    #[must_use]
    pub fn int_or(&self, name: &str, default: i64) -> i64 {
        match self.get(name) {
            Some(KnobValue::Int(v)) => *v,
            _ => default,
        }
    }

    /// Read a double or slider knob as `f64`, falling back to `default`.
    #[must_use]
    pub fn number_or(&self, name: &str, default: f64) -> f64 {
        match self.get(name) {
            Some(KnobValue::Double(v)) => *v,
            Some(KnobValue::Slider { value, .. }) => *value,
            _ => default,
        }
    }

    /// Read a string knob, falling back to `default`.
    #[must_use]
    pub fn string_or<'a>(&'a self, name: &str, default: &'a str) -> &'a str {
        match self.get(name) {
            Some(KnobValue::String(s)) => s.as_str(),
            _ => default,
        }
    }

    /// Read a color knob, falling back to `default`.
    #[must_use]
    pub fn color_or(&self, name: &str, default: [u8; 4]) -> [u8; 4] {
        match self.get(name) {
            Some(KnobValue::Color(c)) => *c,
            _ => default,
        }
    }

    /// Read an enum knob's active index, falling back to `default`.
    #[must_use]
    pub fn enum_index_or(&self, name: &str, default: usize) -> usize {
        match self.get(name) {
            Some(KnobValue::Enum { index, .. }) => *index,
            _ => default,
        }
    }

    /// Serialize knobs as deterministic `(key, encoded_value)` pairs.
    #[must_use]
    pub fn to_encoded_pairs(&self) -> Vec<(String, String)> {
        self.values
            .iter()
            .map(|(k, v)| (k.clone(), v.encode()))
            .collect()
    }
}
