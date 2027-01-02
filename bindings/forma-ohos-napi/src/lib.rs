//! Thin HarmonyOS NEXT ArkTS NAPI facade over FormaUI's Rust SSOT (`SPEC-V3-03-R6`).
//!
//! Lives outside `crates/` to keep the core crate count locked at 11 (`ADR-018`).
//! ArkTS only forwards `FUIC v2`, `FUEV v2`, `AvoidArea`, and `FHMC` continuity calls —
//! zero duplicated reactive graph or layout engine lives in ArkTS.

#![deny(unsafe_code)]

mod capi;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use forma_kernel::{
    AxStates, ClipboardPayload, ColorRole, ColorScheme, ContrastMode, DirtyFlags, EventType,
    FoldPosture, FoldState, FormaError, ImageBuffer, InputSource, Key, KeyModifiers,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_IMAGE_DIM, Modifiers, MouseButton, NodeId, PixelBuffer,
    PointerButton, PointerKind, PointerSample, ReactiveGraph, Rect, Role, ScrollDelta, ScrollPhase,
};
use forma_platform::harmonyos::{
    CONTINUITY_VERSION, ContinuityEnvelope, HarmonyAvoidAreaType, HarmonyFoldPosture,
    HarmonyFormFactor, HarmonySafeInsets, HarmonySurfaceAdapter, ImeCursorRect, OhosSemanticAction,
    OhosTouchPoint, UdmfDropPayload, keymap::map_harmonyos_key_full, map_ohos_a11y_action,
    ohos_semantic_to_ax_action, parse_fold_creases_json, validate_bcp47_locale,
    validate_ime_commit_v3,
};
use forma_render::CpuBackend;
use forma_runtime::{
    BorderSpec, CallbackEvent, ColorSpec, CommandNodeId, ExtendedEngineInput, FrameEngine, Insets,
    LayoutAlign, LayoutDirection, LayoutJustify, ModifierMode, ModifierOp, Platform, Point,
    RadiusSpec, SafeAreaInsets, Size, SizeSpec, ThemeAppearance, ThemeProvider, UiCommand,
    UiCommandExecutor, decode_batch, encode_batch, encode_events, ir_schema::NodeKind,
    native::NativeKey,
};

pub use capi::{
    FORMA_OHOS_ABI_VERSION, FORMA_OHOS_ERR_ABI_MISMATCH, FormaOhosAppearance, FormaOhosFormFactor,
    FormaOhosImeCursorRect, FormaOhosNodeContentHooks, FormaOhosNodeContentMountFn,
    FormaOhosNodeContentSyncFn, FormaOhosNodeContentUnmountFn, FormaOhosTouchPoint,
};

/// Single ArkTS-hosted FormaUI session backed by the Rust microkernel SSOT.
pub struct OhosNapiSession {
    engine: FrameEngine,
    executor: UiCommandExecutor,
    graph: ReactiveGraph,
    surface: HarmonySurfaceAdapter,
    fold_posture: FoldPosture,
    fold_posture_creases: HarmonyFoldPosture,
    pending_extended: Vec<ExtendedEngineInput>,
    last_route: String,
    last_state_json: Vec<u8>,
    needs_tick: bool,
    form_factor: HarmonyFormFactor,
    dark_mode: bool,
    theme_provider: ThemeProvider,
    demo_root: Option<CommandNodeId>,
    next_demo_id: u32,
    clipboard_image: Option<ImageBuffer>,
    hover_state: (bool, f32, f32),
}

/// Hard cap on live NAPI sessions per thread-local host.
pub const MAX_SESSIONS: usize = 64;

/// Single-thread / thread-local registry of live NAPI sessions keyed by monotonic `u32` ID.
pub struct OhosNapiHost {
    next_id: u32,
    sessions: BTreeMap<u32, OhosNapiSession>,
}

impl Default for OhosNapiHost {
    fn default() -> Self {
        Self::new()
    }
}

impl OhosNapiHost {
    /// Create an empty NAPI host registry.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next_id: 1,
            sessions: BTreeMap::new(),
        }
    }

    /// Create a session bound to an `OHNativeWindow` address and return its ID.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if dimensions or `surface_ptr` are invalid.
    pub fn create_session(
        &mut self,
        width: u32,
        height: u32,
        surface_ptr: u64,
    ) -> Result<u32, FormaError> {
        if self.sessions.len() >= MAX_SESSIONS {
            return Err(invalid_napi(format!(
                "session limit {MAX_SESSIONS} reached"
            )));
        }
        if width == 0 || height == 0 {
            return Err(invalid_napi(format!(
                "invalid session dimensions {width}x{height}"
            )));
        }
        let bw = u16::try_from(width)
            .map_err(|_| invalid_napi(format!("session width {width} exceeds u16::MAX")))?;
        let bh = u16::try_from(height)
            .map_err(|_| invalid_napi(format!("session height {height} exceeds u16::MAX")))?;
        let mut surface = HarmonySurfaceAdapter::new();
        let _ = surface.on_surface_created(width, height, surface_ptr, true)?;
        surface.on_surface_shown()?;

        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| invalid_napi("session ID overflow"))?;

        let mut engine = FrameEngine::new(Size {
            width: width as f32,
            height: height as f32,
        });
        engine.set_backend(Box::new(CpuBackend::new(bw, bh)));
        let theme_provider = ThemeProvider::new(
            Platform::HarmonyMobile,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        engine.set_theme(Arc::new(theme_provider.resolved_theme()));
        self.sessions.insert(
            id,
            OhosNapiSession {
                engine,
                executor: UiCommandExecutor::new(),
                graph: ReactiveGraph::new(),
                surface,
                fold_posture: FoldPosture::default(),
                fold_posture_creases: HarmonyFoldPosture::default(),
                pending_extended: Vec::new(),
                last_route: "/".to_owned(),
                last_state_json: b"{}".to_vec(),
                needs_tick: true,
                form_factor: HarmonyFormFactor::Mobile,
                dark_mode: false,
                theme_provider,
                demo_root: None,
                next_demo_id: 1,
                clipboard_image: None,
                hover_state: (false, 0.0, 0.0),
            },
        );
        Ok(id)
    }

    /// Resize a live session's surface adapter, CPU render backend, and engine viewport.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session ID, zero dimensions,
    /// or dimensions exceeding `u16::MAX`.
    pub fn resize_session(
        &mut self,
        session_id: u32,
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        let bw = u16::try_from(width)
            .map_err(|_| invalid_napi(format!("session width {width} exceeds u16::MAX")))?;
        let bh = u16::try_from(height)
            .map_err(|_| invalid_napi(format!("session height {height} exceeds u16::MAX")))?;
        let (remount_demo, dark) = {
            let session = self.session_mut(session_id)?;
            session.surface.on_surface_resized(width, height)?;
            session.engine.set_viewport(Size {
                width: width as f32,
                height: height as f32,
            })?;
            session.engine.on_backend_resize(bw, bh);
            session.needs_tick = true;
            (session.demo_root.is_some(), session.dark_mode)
        };
        if remount_demo {
            self.mount_demo(session_id, dark)?;
        }
        Ok(())
    }

    /// Queue a pointer event for the next [`Self::tick_session`] frame.
    ///
    /// `event_kind`: `0 = down`, `1 = move`, `2 = up`, `3 = cancel`.
    /// `button`: `0 = primary`, `1 = secondary`, `2 = middle`, `3 = back`, `4 = forward`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session, non-finite coordinates,
    /// or unrecognized `event_kind` / `button` discriminants.
    pub fn dispatch_pointer(
        &mut self,
        session_id: u32,
        event_kind: u8,
        x: f32,
        y: f32,
        button: u8,
    ) -> Result<(), FormaError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(invalid_napi(format!(
                "non-finite pointer coordinates ({x}, {y})"
            )));
        }
        let pointer_button = match button {
            0 => PointerButton::Primary,
            1 => PointerButton::Secondary,
            2 => PointerButton::Middle,
            3 => PointerButton::Back,
            4 => PointerButton::Forward,
            _ => {
                return Err(invalid_napi(format!("unknown pointer button={button}")));
            }
        };
        if event_kind == 3 {
            let session = self.session_mut(session_id)?;
            session
                .pending_extended
                .retain(|ev| !matches!(ev, ExtendedEngineInput::Pointer { .. }));
            let _ = session.engine.cancel_pointer(0);
            return Ok(());
        }
        let event_type = match event_kind {
            0 => EventType::PointerDown,
            1 => EventType::PointerMove,
            2 => EventType::PointerUp,
            _ => {
                return Err(invalid_napi(format!(
                    "unknown pointer event_kind={event_kind}"
                )));
            }
        };
        let session = self.session_mut(session_id)?;
        session.pending_extended.push(ExtendedEngineInput::Pointer {
            event_type,
            button: pointer_button,
            at: Point { x, y },
            source: InputSource::Human,
        });
        session.needs_tick = true;
        Ok(())
    }

    /// Queue an OHOS key event for the next [`Self::tick_session`] frame.
    ///
    /// Covers ASCII, function, navigation, editing, modifier, punctuation, and media keys with
    /// non-empty `key_name`. Unknown OHOS key codes are ignored safely rather than coerced to `Escape`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn dispatch_key(
        &mut self,
        session_id: u32,
        key_code: i32,
        modifiers_bits: u8,
        pressed: bool,
    ) -> Result<(), FormaError> {
        let session = self.session_mut(session_id)?;
        let Some(mapping) = map_harmonyos_key_full(key_code) else {
            return Ok(());
        };
        session.pending_extended.push(ExtendedEngineInput::Key {
            key: mapping.key.map(NativeKey::to_kernel),
            key_name: Some(mapping.key_name),
            modifiers: KeyModifiers::from_bits(modifiers_bits),
            pressed,
            source: InputSource::Human,
        });
        session.needs_tick = true;
        Ok(())
    }

    /// Queue a validated two-axis scroll/axis event (`SPEC-V6-03-R2`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session or non-finite deltas.
    pub fn dispatch_axis(
        &mut self,
        session_id: u32,
        delta_x: f32,
        delta_y: f32,
    ) -> Result<(), FormaError> {
        if !delta_x.is_finite() || !delta_y.is_finite() {
            return Err(invalid_napi(format!(
                "non-finite axis deltas ({delta_x}, {delta_y})"
            )));
        }
        let session = self.session_mut(session_id)?;
        let at = Point {
            x: session.hover_state.1,
            y: session.hover_state.2,
        };
        session.pending_extended.push(ExtendedEngineInput::Scroll {
            at,
            delta: ScrollDelta {
                dx: delta_x,
                dy: delta_y,
                phase: ScrollPhase::Update,
            },
            modifiers: Modifiers::NONE,
            source: InputSource::Human,
        });
        session.needs_tick = true;
        Ok(())
    }

    /// Record pointer hover state and forward finite hover moves (`SPEC-V6-03-R2`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session or non-finite coordinates.
    pub fn dispatch_hover(
        &mut self,
        session_id: u32,
        is_hover: bool,
        x: f32,
        y: f32,
    ) -> Result<(), FormaError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(invalid_napi(format!(
                "non-finite hover coordinates ({x}, {y})"
            )));
        }
        let session = self.session_mut(session_id)?;
        session.hover_state = (is_hover, x, y);
        if is_hover {
            session
                .pending_extended
                .push(ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerMove,
                    sample: PointerSample {
                        pointer_id: 0,
                        kind: PointerKind::Mouse,
                        button: None,
                        buttons_mask: 0,
                        x,
                        y,
                        pressure: 0.0,
                        tilt_x: 0.0,
                        tilt_y: 0.0,
                        twist: 0.0,
                    },
                    modifiers: Modifiers::NONE,
                    source: InputSource::Human,
                });
            session.needs_tick = true;
        }
        Ok(())
    }

    /// Queue a validated multi-touch batch preserving per-point `pointer_id` and `pressure` (`SPEC-V6-03-R2`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session, empty/oversized batch,
    /// non-finite values, or invalid `kind`.
    pub fn dispatch_pointer_batch(
        &mut self,
        session_id: u32,
        points: &[OhosTouchPoint],
    ) -> Result<(), FormaError> {
        if points.is_empty() || points.len() > forma_kernel::MAX_TOUCH_POINTS {
            return Err(invalid_napi(format!(
                "touch batch len={} out of range 1..={}",
                points.len(),
                forma_kernel::MAX_TOUCH_POINTS
            )));
        }
        let mut clean = Vec::with_capacity(points.len());
        for &pt in points {
            clean.push(pt.sanitized()?);
        }
        let session = self.session_mut(session_id)?;
        for pt in clean {
            let event_type = match pt.kind {
                0 => EventType::PointerDown,
                1 => EventType::PointerMove,
                2 => EventType::PointerUp,
                _ => {
                    session
                        .pending_extended
                        .push(ExtendedEngineInput::CancelPointer {
                            pointer_id: pt.pointer_id,
                        });
                    continue;
                }
            };
            session
                .pending_extended
                .push(ExtendedEngineInput::PointerEvent {
                    event_type,
                    sample: PointerSample {
                        pointer_id: pt.pointer_id,
                        kind: PointerKind::Touch,
                        button: (pt.kind != 1).then_some(MouseButton::Primary),
                        buttons_mask: u16::from(pt.kind == 0 || pt.kind == 1),
                        x: pt.x,
                        y: pt.y,
                        pressure: pt.pressure,
                        tilt_x: 0.0,
                        tilt_y: 0.0,
                        twist: 0.0,
                    },
                    modifiers: Modifiers::NONE,
                    source: InputSource::Human,
                });
        }
        session.needs_tick = true;
        Ok(())
    }

    /// Validate and store an RGBA8 image payload in the session clipboard slot (`SPEC-V6-03-R2`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session, invalid/oversized dimensions,
    /// overflow, or byte-length mismatch.
    pub fn clipboard_set_image_rgba(
        &mut self,
        session_id: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), FormaError> {
        if width == 0
            || height == 0
            || width > MAX_CLIPBOARD_IMAGE_DIM
            || height > MAX_CLIPBOARD_IMAGE_DIM
        {
            return Err(invalid_napi(format!(
                "invalid clipboard image dimensions {width}x{height}"
            )));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| invalid_napi("clipboard image size overflow"))?;
        if expected > MAX_CLIPBOARD_BYTES || rgba.len() != expected {
            return Err(invalid_napi(format!(
                "clipboard image byte length invalid: got {}, expected {expected} (max {MAX_CLIPBOARD_BYTES})",
                rgba.len()
            )));
        }
        let img = ImageBuffer::new(width, height, rgba.to_vec());
        ClipboardPayload {
            image_rgba: Some(img.clone()),
            ..ClipboardPayload::default()
        }
        .validate()?;
        let session = self.session_mut(session_id)?;
        session.clipboard_image = Some(img);
        Ok(())
    }

    /// Read the stored RGBA8 image payload from the session clipboard slot.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn clipboard_get_image_rgba(
        &self,
        session_id: u32,
    ) -> Result<Option<ImageBuffer>, FormaError> {
        Ok(self.session_ref(session_id)?.clipboard_image.clone())
    }

    /// Insert committed text into the currently focused editable node.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn dispatch_text_input(&mut self, session_id: u32, text: &str) -> Result<bool, FormaError> {
        let session = self.session_mut(session_id)?;
        let changed = session.engine.insert_text_to_focus(text);
        if changed {
            mark_focus_text_dirty(session);
        }
        Ok(changed)
    }

    /// Begin an IME composition session on the currently focused editable node.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn dispatch_composition_began(&mut self, session_id: u32) -> Result<bool, FormaError> {
        let session = self.session_mut(session_id)?;
        let changed = session.engine.begin_composition_to_focus();
        if changed {
            mark_focus_text_dirty(session);
        }
        Ok(changed)
    }

    /// Update the active IME preedit text on the currently focused editable node.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn dispatch_composition_updated(
        &mut self,
        session_id: u32,
        preedit: &str,
    ) -> Result<bool, FormaError> {
        let session = self.session_mut(session_id)?;
        let changed = session.engine.update_composition_to_focus(preedit);
        if changed {
            mark_focus_text_dirty(session);
        }
        Ok(changed)
    }

    /// Commit final IME composition text on the currently focused editable node.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn dispatch_composition_ended(
        &mut self,
        session_id: u32,
        committed: &str,
    ) -> Result<bool, FormaError> {
        let session = self.session_mut(session_id)?;
        let changed = session.engine.commit_composition_to_focus(committed);
        if changed {
            mark_focus_text_dirty(session);
        }
        Ok(changed)
    }

    /// Cancel the active IME composition session on the currently focused editable node.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn dispatch_composition_cancelled(&mut self, session_id: u32) -> Result<bool, FormaError> {
        let session = self.session_mut(session_id)?;
        let changed = session.engine.cancel_composition_to_focus();
        if changed {
            mark_focus_text_dirty(session);
        }
        Ok(changed)
    }

    /// Register raw font bytes (SFNT/TTC) into the session's text engine and invalidate caches.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` is unknown or `data` is empty.
    pub fn register_font_data(&mut self, session_id: u32, data: Vec<u8>) -> Result<(), FormaError> {
        if data.is_empty() {
            return Err(invalid_napi("font data must not be empty"));
        }
        let session = self.session_mut(session_id)?;
        session.engine.register_font_data(data);
        session.needs_tick = true;
        Ok(())
    }

    /// Dispatch an ABI v3 IME commit or composing update using validated UTF-8 byte offsets.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` is unknown or offsets fail
    /// [`validate_ime_commit_v3`].
    pub fn dispatch_ime_commit_v3(
        &mut self,
        session_id: u32,
        text: &str,
        cursor: i32,
        composing_start: i32,
        composing_end: i32,
    ) -> Result<bool, FormaError> {
        let v = validate_ime_commit_v3(text, cursor, composing_start, composing_end)?;
        let session = self.session_mut(session_id)?;
        let changed = if let Some((s, e)) = v.composing {
            let updated = session.engine.update_composition_to_focus(&v.text);
            if updated {
                if let Some(g) = session.engine.focused_text_geometry() {
                    let leaf_start = g
                        .caret_byte
                        .unwrap_or(g.text.len())
                        .saturating_sub(v.text.len());
                    session
                        .engine
                        .set_text_caret(g.node, leaf_start.saturating_add(v.cursor_byte));
                    session.engine.set_text_selection(
                        g.node,
                        leaf_start.saturating_add(s),
                        leaf_start.saturating_add(e),
                    );
                }
                mark_focus_text_dirty(session);
            }
            updated
        } else {
            let mut committed = session.engine.commit_composition_to_focus(&v.text);
            if !committed && !v.text.is_empty() {
                committed = session.engine.insert_text_to_focus(&v.text);
            }
            if committed {
                if v.cursor_byte < v.text.len()
                    && let Some(g) = session.engine.focused_text_geometry()
                {
                    let leaf_start = g
                        .caret_byte
                        .unwrap_or(g.text.len())
                        .saturating_sub(v.text.len());
                    session
                        .engine
                        .set_text_caret(g.node, leaf_start.saturating_add(v.cursor_byte));
                }
                mark_focus_text_dirty(session);
            }
            committed
        };
        Ok(changed)
    }

    /// Apply form factor and full theme appearance atomically and idempotently (`SPEC-V5-02-R1`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` is unknown.
    pub fn set_appearance(
        &mut self,
        session_id: u32,
        form_factor: HarmonyFormFactor,
        appearance: ThemeAppearance,
    ) -> Result<(), FormaError> {
        let session = self.session_mut(session_id)?;
        let platform = match form_factor {
            HarmonyFormFactor::Mobile => Platform::HarmonyMobile,
            HarmonyFormFactor::Pc2In1 => Platform::HarmonyPc,
        };
        // Both calls must run unconditionally so neither platform nor appearance update is skipped.
        let plat_changed = session.theme_provider.set_platform(platform);
        let app_changed = session.theme_provider.update(appearance);
        session.form_factor = form_factor;
        session.dark_mode = appearance.scheme == ColorScheme::Dark;
        if plat_changed || app_changed {
            let theme = session.theme_provider.resolved_theme();
            session.engine.set_theme(Arc::new(theme));
            session.needs_tick = true;
        }
        Ok(())
    }

    /// Return the session's active [`HarmonyFormFactor`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn form_factor(&self, session_id: u32) -> Result<HarmonyFormFactor, FormaError> {
        Ok(self.session_ref(session_id)?.form_factor)
    }

    /// Return the session's active [`ThemeAppearance`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn theme_appearance(&self, session_id: u32) -> Result<ThemeAppearance, FormaError> {
        Ok(self.session_ref(session_id)?.theme_provider.appearance())
    }

    /// Switch the session between light and dark themes idempotently.
    ///
    /// Preserves the current `form_factor`, `contrast_mode`, and `reduced_motion` updated by
    /// [`Self::set_appearance`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` is unknown.
    pub fn set_dark_mode(&mut self, session_id: u32, dark: bool) -> Result<(), FormaError> {
        let session = self.session_mut(session_id)?;
        if !session.theme_provider.set_dark_mode(dark) {
            return Ok(());
        }
        let theme = session.theme_provider.resolved_theme();
        session.engine.set_theme(Arc::new(theme));
        session.dark_mode = dark;
        session.needs_tick = true;
        Ok(())
    }

    /// Return how many times this session's [`ThemeProvider`] has computed a theme (Rust-only).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn theme_recompute_count(&self, session_id: u32) -> Result<u64, FormaError> {
        Ok(self
            .session_ref(session_id)?
            .theme_provider
            .recompute_count())
    }

    /// Query whether dark mode is currently enabled on the session.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn is_dark_mode(&self, session_id: u32) -> Result<bool, FormaError> {
        Ok(self.session_ref(session_id)?.dark_mode)
    }

    /// Validate and apply a BCP-47 system locale tag on `session_id` (`SPEC-V6-03-R2`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for malformed locale tags or unknown sessions.
    pub fn set_system_locale(
        &mut self,
        session_id: u32,
        raw_locale: &str,
    ) -> Result<(), FormaError> {
        let normalized = validate_bcp47_locale(raw_locale)?;
        let session = self.session_mut(session_id)?;
        session.engine.set_locale(normalized);
        session.needs_tick = true;
        Ok(())
    }

    /// Return the active BCP-47 locale tag for `session_id`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn system_locale(&self, session_id: u32) -> Result<String, FormaError> {
        Ok(self.session_ref(session_id)?.engine.locale())
    }

    /// Query the focused text input's caret rectangle for IME candidate window placement.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` is unknown or rect is invalid.
    pub fn ime_cursor_rect(
        &mut self,
        session_id: u32,
    ) -> Result<Option<ImeCursorRect>, FormaError> {
        let session = self.session_mut(session_id)?;
        let Some(geom) = session.engine.focused_text_geometry() else {
            return Ok(None);
        };
        let Some(rect) = geom.caret_rect else {
            return Ok(None);
        };
        Ok(Some(ImeCursorRect::new(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        )?))
    }

    /// Dispatch an `OH_ArkUI_AccessibilityProvider` semantic action into `FrameEngine`.
    ///
    /// Returns `Ok(true)` if applied, `Ok(false)` if the node is absent/stale or unsupported.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for invalid action arguments or unknown session.
    pub fn dispatch_ax_action(
        &mut self,
        session_id: u32,
        element_id: u64,
        action_code: u32,
        text_arg: Option<String>,
    ) -> Result<bool, FormaError> {
        let input = map_ohos_a11y_action(element_id, action_code, text_arg)?;
        let session = self.session_mut(session_id)?;
        let node = NodeId {
            index: (input.node_id >> 32) as u32,
            generation: (input.node_id & 0xFFFF_FFFF) as u32,
        };
        if !session.engine.ax().is_registered(node) {
            return Ok(false);
        }
        let handled = match input.action {
            OhosSemanticAction::ClearFocus => {
                if session.engine.focus() == Some(node) {
                    session.engine.set_focus(None)?;
                    true
                } else {
                    false
                }
            }
            other => {
                let Some(ax_action) = ohos_semantic_to_ax_action(other) else {
                    return Ok(false);
                };
                let Some(root_cmd) = session.executor.root_command_id() else {
                    return Ok(false);
                };
                let Some(root) = session.executor.node_id(root_cmd) else {
                    return Ok(false);
                };
                session
                    .engine
                    .apply_semantic_action(root, node, ax_action)?
            }
        };
        if handled {
            session.needs_tick = true;
        }
        Ok(handled)
    }

    /// Return the number of live accessibility nodes currently registered in the session.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn accessibility_node_count(&self, session_id: u32) -> Result<usize, FormaError> {
        Ok(self.session_ref(session_id)?.engine.ax().len())
    }

    /// Export the ABI v3 accessibility snapshot JSON (strict superset of v2 summary keys).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn accessibility_snapshot_v3(&self, session_id: u32) -> Result<String, FormaError> {
        let session = self.session_ref(session_id)?;
        let ax = session.engine.ax();
        let mut out = String::from("{\"version\":3,\"count\":");
        let _ = write!(out, "{}", ax.len());
        out.push_str(",\"focus\":");
        match ax.focus() {
            Some(node) => {
                let _ = write!(out, "{}", pack_node_id(node));
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"nodes\":[");
        for (idx, (node, entry)) in ax.entries().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str("{\"id\":");
            let _ = write!(out, "{}", pack_node_id(node));
            out.push_str(",\"role\":\"");
            push_json_escaped(&mut out, &format!("{:?}", entry.role));
            out.push_str("\",\"name\":\"");
            push_json_escaped(&mut out, &entry.name);
            out.push_str("\",\"states\":");
            let _ = write!(out, "{}", entry.states.bits());
            out.push_str(",\"focused\":");
            out.push_str(if entry.states.intersects(AxStates::FOCUSED) {
                "true"
            } else {
                "false"
            });
            out.push_str(",\"disabled\":");
            out.push_str(if entry.states.intersects(AxStates::DISABLED) {
                "true"
            } else {
                "false"
            });
            out.push_str(",\"rect\":");
            push_ax_rect_json(&mut out, session.engine.world_rect(node).or(entry.rect));
            out.push_str(",\"live_region\":");
            let _ = write!(out, "{}", ax.live_region(node).as_u8());
            out.push_str(",\"relations\":[");
            for (ridx, (rel, target)) in ax.relations_of(node).into_iter().enumerate() {
                if ridx > 0 {
                    out.push(',');
                }
                let _ = write!(
                    out,
                    "{{\"rel\":{},\"target\":{}}}",
                    rel.as_u8(),
                    pack_node_id(target)
                );
            }
            out.push_str("],\"agent_actions\":[");
            for (aidx, act) in ax.agent_actions(node).into_iter().enumerate() {
                if aidx > 0 {
                    out.push(',');
                }
                out.push_str("{\"name\":\"");
                push_json_escaped(&mut out, &act.name);
                out.push_str("\",\"description\":\"");
                push_json_escaped(&mut out, &act.description);
                out.push_str("\",\"risk\":");
                let _ = write!(out, "{}", act.risk.as_u8());
                out.push('}');
            }
            out.push_str("]}");
        }
        out.push_str("]}");
        Ok(out)
    }

    /// Export a compact JSON summary of the session's accessibility tree.
    ///
    /// Delegates to [`Self::accessibility_snapshot_v3`], which is a strict superset of v2 keys.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn accessibility_summary(&self, session_id: u32) -> Result<String, FormaError> {
        self.accessibility_snapshot_v3(session_id)
    }

    /// Render the session via `forma_render::CpuBackend` and return straight RGBA8 pixels.
    ///
    /// Automatically advances one P0-P7 frame first when session state changed since the last tick.
    ///
    /// # Errors
    /// Returns [`FormaError`] if `session_id` is unknown, frame ticking fails, or readback fails.
    pub fn render_session_rgba(&mut self, session_id: u32) -> Result<PixelBuffer, FormaError> {
        let needs_tick = self.session_ref(session_id)?.needs_tick;
        if needs_tick {
            let _ = self.tick_session(session_id)?;
        }
        let session = self.session_mut(session_id)?;
        session.engine.capture_rgba()
    }

    /// Advance a session by one P0-P7 frame, draining queued inputs and forwarding gestures.
    ///
    /// Returns the engine frame counter (`0` when no root node has been committed yet).
    ///
    /// # Errors
    /// Returns [`FormaError`] if `session_id` is unknown or a frame-loop invariant fails.
    pub fn tick_session(&mut self, session_id: u32) -> Result<u64, FormaError> {
        let session = self.session_mut(session_id)?;
        sync_surface_insets(session)?;
        let extended = std::mem::take(&mut session.pending_extended);
        let Some(cmd_id) = session.executor.root_command_id() else {
            return Ok(0);
        };
        let Some(root) = session.executor.node_id(cmd_id) else {
            return Ok(0);
        };
        let report =
            session
                .engine
                .tick_with_extended_inputs(&session.graph, root, &[], &extended)?;
        session.needs_tick = false;
        let outcomes = session.engine.drain_gesture_outcomes();
        if !outcomes.is_empty() {
            session.executor.dispatch_gesture_outcomes(&outcomes);
        }
        Ok(report.frame)
    }

    /// Decode and apply a `FUIC v2` binary batch directly to the Rust `FrameEngine`.
    ///
    /// # Errors
    /// Returns [`FormaError`] for unknown session ID or invalid/rejected `FUIC` batch.
    pub fn submit_fuic_v2(&mut self, session_id: u32, bytes: &[u8]) -> Result<u64, FormaError> {
        let session = self.session_mut(session_id)?;
        let cmds = decode_batch(bytes)?;
        let root_id = session.executor.apply_batch(&mut session.engine, &cmds)?;
        session.needs_tick = true;
        Ok(u64::from(root_id.0))
    }

    /// Mount (or re-mount) the styled HarmonyOS host demo scene via `FUIC v2`.
    ///
    /// Colors bind to `ColorRole` tokens resolved from the `harmonyos-mobile` light/dark
    /// theme so subsequent [`Self::set_dark_mode`] calls repaint light/dark pixels cleanly.
    ///
    /// # Errors
    /// Returns [`FormaError`] for unknown session ID, theme lookup failure, ID overflow,
    /// or `FUIC v2` encoding/execution failure.
    pub fn mount_demo(&mut self, session_id: u32, dark: bool) -> Result<(), FormaError> {
        self.set_dark_mode(session_id, dark)?;
        let (viewport, prev_root, base_id) = {
            let session = self.session_mut(session_id)?;
            let next_base = session
                .next_demo_id
                .checked_add(DEMO_NODE_COUNT)
                .ok_or_else(|| invalid_napi("demo CommandNodeId overflow"))?;
            let start = session.next_demo_id;
            session.next_demo_id = next_base;
            (session.engine.viewport(), session.demo_root, start)
        };

        let cmds = build_demo_fuic_commands(viewport, prev_root, base_id);
        let root_id = CommandNodeId(base_id);
        let fuic = encode_batch(&cmds)?;
        let _ = self.submit_fuic_v2(session_id, &fuic)?;
        let session = self.session_mut(session_id)?;
        session.demo_root = Some(root_id);
        Ok(())
    }

    /// Drain pending `FUEV v2` events encoded as deterministic wire bytes.
    ///
    /// # Errors
    /// Returns [`FormaError`] for unknown session ID or wire encoding failure.
    pub fn drain_events_v2(&mut self, session_id: u32) -> Result<Vec<u8>, FormaError> {
        let session = self.session_mut(session_id)?;
        let events = session.executor.drain_events();
        encode_events(&events)
    }

    /// Update `Window.AvoidArea` insets from a compact JSON object
    /// (`{"type":"system|cutout|ime|navigation|titlebar","top":0,"right":0,"bottom":0,"left":0}`).
    ///
    /// Syncs merged insets directly into `FrameEngine` and sets `needs_tick = true` without
    /// re-mounting the demo tree so focus and typed text stay preserved.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session ID, malformed JSON, or negative insets.
    pub fn on_avoid_area(&mut self, session_id: u32, rect_json: &str) -> Result<(), FormaError> {
        let (area_type, insets) = parse_avoid_area_json(rect_json)?;
        let session = self.session_mut(session_id)?;
        session
            .surface
            .avoid_area_mut()
            .set_area(area_type, insets)?;
        sync_surface_insets(session)?;
        session.needs_tick = true;
        Ok(())
    }

    /// Update the live foldable display posture and optional hinge rect without re-mounting.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session ID or invalid `hinge_rect`.
    pub fn on_fold_posture(
        &mut self,
        session_id: u32,
        posture: FoldPosture,
    ) -> Result<(), FormaError> {
        posture.validate()?;
        let canonical = posture.canonicalized();
        let creases = canonical.hinge_rect.into_iter().collect();
        let multi = HarmonyFoldPosture::new(canonical.is_foldable, canonical.state, creases)?;
        let session = self.session_mut(session_id)?;
        session.fold_posture = canonical;
        session.fold_posture_creases = multi;
        sync_surface_insets(session)?;
        session.needs_tick = true;
        Ok(())
    }

    /// Update multi-crease foldable posture from a JSON array of HarmonyOS crease rectangles.
    ///
    /// Preserves all valid non-zero-area creases in [`HarmonyFoldPosture::crease_rects`] and
    /// syncs the primary crease into `FrameEngine`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session ID or malformed/invalid creases.
    pub fn on_fold_creases(
        &mut self,
        session_id: u32,
        is_foldable: bool,
        state: FoldState,
        creases_json: &str,
    ) -> Result<(), FormaError> {
        let rects = parse_fold_creases_json(creases_json)?;
        let posture = HarmonyFoldPosture::new(is_foldable, state, rects)?;
        let kernel_posture = posture.to_kernel_posture();
        let session = self.session_mut(session_id)?;
        session.fold_posture_creases = posture;
        session.fold_posture = kernel_posture;
        sync_surface_insets(session)?;
        session.needs_tick = true;
        Ok(())
    }

    /// Update display scale factor (`densityPixels`) on a live session (`FrameEngine`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` is unknown or `scale_factor` is
    /// non-finite or `<= 0.0`.
    pub fn set_scale_factor(
        &mut self,
        session_id: u32,
        scale_factor: f32,
    ) -> Result<(), FormaError> {
        let session = self.session_mut(session_id)?;
        session.engine.set_scale_factor(scale_factor)?;
        session.needs_tick = true;
        Ok(())
    }

    /// Forward predictive-back / navigate-back to a live session (`onBackPress`).
    ///
    /// Returns `true` when an active overlay or focus trap consumed the back press.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn on_back_press(&mut self, session_id: u32) -> Result<bool, FormaError> {
        let consumed = {
            let session = self.session_mut(session_id)?;
            let had_modal =
                session.engine.overlay_count() > 0 || session.engine.active_focus_trap().is_some();
            for pressed in [true, false] {
                session.pending_extended.push(ExtendedEngineInput::Key {
                    key: Some(Key::Escape),
                    key_name: Some("Back".to_owned()),
                    modifiers: KeyModifiers::default(),
                    pressed,
                    source: InputSource::Human,
                });
            }
            session.needs_tick = true;
            had_modal
        };
        let _ = self.tick_session(session_id)?;
        Ok(consumed)
    }

    /// Read the current canonicalized foldable posture for `session_id`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn fold_posture(&self, session_id: u32) -> Result<FoldPosture, FormaError> {
        Ok(self.session_ref(session_id)?.fold_posture)
    }

    /// Read all preserved crease rectangles for `session_id` (`HarmonyFoldPosture`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn fold_creases(&self, session_id: u32) -> Result<HarmonyFoldPosture, FormaError> {
        Ok(self.session_ref(session_id)?.fold_posture_creases.clone())
    }

    /// Read the active root node's `(left, top)` content inset from `GeometryIndex`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn root_content_inset(&self, session_id: u32) -> Result<(f32, f32), FormaError> {
        let session = self.session_ref(session_id)?;
        let Some(cmd_id) = session.executor.root_command_id() else {
            return Ok((0.0, 0.0));
        };
        let Some(root) = session.executor.node_id(cmd_id) else {
            return Ok((0.0, 0.0));
        };
        Ok(session.engine.content_inset(root).unwrap_or((0.0, 0.0)))
    }

    /// Export the session's current route and state snapshot as a bounded `FHMC` envelope.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the route is disallowed or exceeds `128 KiB`.
    pub fn export_continuity_fhmc(
        &self,
        session_id: u32,
        allowed_routes: &[&str],
    ) -> Result<Vec<u8>, FormaError> {
        let session = self
            .sessions
            .get(&session_id)
            .ok_or_else(|| invalid_napi(format!("unknown session_id={session_id}")))?;
        let env = ContinuityEnvelope {
            version: CONTINUITY_VERSION,
            route: session.last_route.clone(),
            state_json: session.last_state_json.clone(),
        };
        env.encode(allowed_routes)
    }

    /// Validate and restore a bounded `FHMC` continuity envelope into the session.
    ///
    /// # Errors
    /// Returns [`FormaError`] on bad magic, version mismatch, oversize payload, checksum mismatch,
    /// or route outside `allowed_routes` (without mutating existing session state).
    pub fn restore_continuity_fhmc(
        &mut self,
        session_id: u32,
        bytes: &[u8],
        allowed_routes: &[&str],
    ) -> Result<String, FormaError> {
        let decoded = ContinuityEnvelope::decode(bytes, allowed_routes)?;
        let session = self.session_mut(session_id)?;
        session.last_route.clone_from(&decoded.route);
        session.last_state_json = decoded.state_json;
        Ok(decoded.route)
    }

    /// Update the session's continuity route/state snapshot before `onContinue`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn set_continuity_state(
        &mut self,
        session_id: u32,
        route: impl Into<String>,
        state_json: Vec<u8>,
    ) -> Result<(), FormaError> {
        let session = self.session_mut(session_id)?;
        session.last_route = route.into();
        session.last_state_json = state_json;
        Ok(())
    }

    /// Read the merged safe-area insets recorded on the session surface.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `session_id` does not exist.
    pub fn merged_safe_insets(&self, session_id: u32) -> Result<HarmonySafeInsets, FormaError> {
        let session = self
            .sessions
            .get(&session_id)
            .ok_or_else(|| invalid_napi(format!("unknown session_id={session_id}")))?;
        Ok(session.surface.avoid_area().merged_insets())
    }

    /// Dispose a live session and release its resources.
    pub fn close_session(&mut self, session_id: u32) -> bool {
        self.sessions.remove(&session_id).is_some()
    }

    fn session_ref(&self, session_id: u32) -> Result<&OhosNapiSession, FormaError> {
        self.sessions
            .get(&session_id)
            .ok_or_else(|| invalid_napi(format!("unknown session_id={session_id}")))
    }

    fn session_mut(&mut self, session_id: u32) -> Result<&mut OhosNapiSession, FormaError> {
        self.sessions
            .get_mut(&session_id)
            .ok_or_else(|| invalid_napi(format!("unknown session_id={session_id}")))
    }
}

thread_local! {
    static HOST: RefCell<OhosNapiHost> = const { RefCell::new(OhosNapiHost::new()) };
}

/// Create a session through the thread-local host singleton (`createSession`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or invalid parameters.
pub fn create_session(width: u32, height: u32, surface_ptr: u64) -> Result<u32, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .create_session(width, height, surface_ptr)
    })
}

/// Resize a live session through the thread-local host singleton (`resizeSession`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or zero dimensions.
pub fn resize_session(session_id: u32, width: u32, height: u32) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .resize_session(session_id, width, height)
    })
}

/// Queue a pointer event through the thread-local host singleton (`dispatchPointer`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid pointer parameters.
pub fn dispatch_pointer(
    session_id: u32,
    event_kind: u8,
    x: f32,
    y: f32,
    button: u8,
) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_pointer(session_id, event_kind, x, y, button)
    })
}

/// Queue a key event through the thread-local host singleton (`dispatchKey`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn dispatch_key(
    session_id: u32,
    key_code: i32,
    modifiers_bits: u8,
    pressed: bool,
) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_key(session_id, key_code, modifiers_bits, pressed)
    })
}

/// Queue an axis scroll event through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or non-finite deltas.
pub fn dispatch_axis(session_id: u32, delta_x: f32, delta_y: f32) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_axis(session_id, delta_x, delta_y)
    })
}

/// Record pointer hover state through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or non-finite coordinates.
pub fn dispatch_hover(session_id: u32, is_hover: bool, x: f32, y: f32) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_hover(session_id, is_hover, x, y)
    })
}

/// Queue a multi-touch batch through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid touch points.
pub fn dispatch_pointer_batch(
    session_id: u32,
    points: &[OhosTouchPoint],
) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_pointer_batch(session_id, points)
    })
}

/// Store a validated RGBA8 image in the session clipboard slot.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid image payload.
pub fn clipboard_set_image_rgba(
    session_id: u32,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .clipboard_set_image_rgba(session_id, width, height, rgba)
    })
}

/// Read the session clipboard RGBA8 image slot.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn clipboard_get_image_rgba(session_id: u32) -> Result<Option<ImageBuffer>, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .clipboard_get_image_rgba(session_id)
    })
}

/// Validate a UDMF drop payload honestly without claiming `UDMF_DRAG_DROP` on `Pc2In1`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if text, URI, or coordinates are invalid.
pub fn udmf_validate_payload(
    text: Option<String>,
    uri: Option<String>,
    x: f32,
    y: f32,
) -> Result<(), FormaError> {
    if text.as_deref().is_some_and(|s| s.contains('\0')) {
        return Err(invalid_napi("UDMF text must not contain NUL bytes"));
    }
    let mut mime_types = Vec::new();
    if text.is_some() {
        mime_types.push("text/plain".to_owned());
    }
    let uri_list = match uri {
        Some(u) => {
            mime_types.push("text/uri-list".to_owned());
            vec![u]
        }
        None => Vec::new(),
    };
    let payload = UdmfDropPayload {
        mime_types,
        text,
        uri_list,
        point: (x, y),
    };
    // Run `UdmfDropPayload::validate` first so empty payloads and control/NUL URIs fail explicitly.
    payload.validate()?;
    let _ = payload.into_unified_drop()?;
    Ok(())
}

/// Advance one frame through the thread-local host singleton (`tickSession`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or frame-loop error.
pub fn tick_session(session_id: u32) -> Result<u64, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .tick_session(session_id)
    })
}

/// Update continuity route/state through the thread-local host singleton (`setContinuityState`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn set_continuity_state(
    session_id: u32,
    route: impl Into<String>,
    state_json: Vec<u8>,
) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .set_continuity_state(session_id, route, state_json)
    })
}

/// Submit a `FUIC v2` batch through the thread-local host singleton (`submitFuicV2`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid batch.
pub fn submit_fuic_v2(session_id: u32, bytes: &[u8]) -> Result<u64, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .submit_fuic_v2(session_id, bytes)
    })
}

/// Mount the styled HarmonyOS host demo scene through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or `FUIC v2` failure.
pub fn mount_demo(session_id: u32, dark: bool) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .mount_demo(session_id, dark)
    })
}

/// Drain `FUEV v2` bytes through the thread-local host singleton (`drainEventsV2`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn drain_events_v2(session_id: u32) -> Result<Vec<u8>, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .drain_events_v2(session_id)
    })
}

/// Apply an `AvoidArea` JSON update through the thread-local host singleton (`onAvoidArea`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, malformed JSON, or invalid insets.
pub fn on_avoid_area(session_id: u32, rect_json: &str) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .on_avoid_area(session_id, rect_json)
    })
}

/// Apply a foldable posture update through the thread-local host singleton (`onFoldPosture`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid `hinge_rect`.
pub fn on_fold_posture(session_id: u32, posture: FoldPosture) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .on_fold_posture(session_id, posture)
    })
}

/// Apply multi-crease foldable posture JSON through the thread-local host singleton (`onFoldCreases`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid crease JSON.
pub fn on_fold_creases(
    session_id: u32,
    is_foldable: bool,
    state: FoldState,
    creases_json: &str,
) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .on_fold_creases(session_id, is_foldable, state, creases_json)
    })
}

/// Query preserved multi-crease posture through the thread-local host singleton (`foldCreases`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn fold_creases(session_id: u32) -> Result<HarmonyFoldPosture, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .fold_creases(session_id)
    })
}

/// Update display scale factor (`densityPixels`) through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid scale factor.
pub fn set_scale_factor(session_id: u32, scale_factor: f32) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .set_scale_factor(session_id, scale_factor)
    })
}

/// Forward predictive back / navigate-back through the thread-local host singleton (`onBackPress`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn on_back_press(session_id: u32) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .on_back_press(session_id)
    })
}

fn sync_surface_insets(session: &mut OhosNapiSession) -> Result<(), FormaError> {
    let merged = session.surface.avoid_area().merged_insets();
    session.engine.set_safe_area(SafeAreaInsets {
        top: merged.top,
        right: merged.right,
        bottom: merged.bottom,
        left: merged.left,
    })?;
    session.engine.set_fold_posture(session.fold_posture)
}

/// Export an `FHMC` continuity packet through the thread-local host singleton (`exportContinuityFhmc`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or continuity validation error.
pub fn export_continuity_fhmc(
    session_id: u32,
    allowed_routes: &[&str],
) -> Result<Vec<u8>, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .export_continuity_fhmc(session_id, allowed_routes)
    })
}

/// Restore an `FHMC` continuity packet through the thread-local host singleton (`restoreContinuityFhmc`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or continuity validation error.
pub fn restore_continuity_fhmc(
    session_id: u32,
    bytes: &[u8],
    allowed_routes: &[&str],
) -> Result<String, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .restore_continuity_fhmc(session_id, bytes, allowed_routes)
    })
}

/// Dispose a live session through the thread-local host singleton (`closeSession`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow.
pub fn close_session(session_id: u32) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))
            .map(|mut h| h.close_session(session_id))
    })
}

/// Render a session's RGBA8 pixel buffer via `CpuBackend` (`renderSessionRgba`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, tick failure, or readback failure.
pub fn render_session_rgba(session_id: u32) -> Result<PixelBuffer, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .render_session_rgba(session_id)
    })
}

/// Register raw font bytes on a live session (`registerFontData`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or empty font bytes.
pub fn register_font_data(session_id: u32, data: Vec<u8>) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .register_font_data(session_id, data)
    })
}

/// Insert committed text into the focused node (`dispatchTextInput`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn dispatch_text_input(session_id: u32, text: &str) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_text_input(session_id, text)
    })
}

/// Begin IME composition on the focused node (`dispatchCompositionBegan`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn dispatch_composition_began(session_id: u32) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_composition_began(session_id)
    })
}

/// Update IME composition preedit text on the focused node (`dispatchCompositionUpdated`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn dispatch_composition_updated(session_id: u32, preedit: &str) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_composition_updated(session_id, preedit)
    })
}

/// Commit final IME composition text on the focused node (`dispatchCompositionEnded`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn dispatch_composition_ended(session_id: u32, committed: &str) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_composition_ended(session_id, committed)
    })
}

/// Cancel IME composition on the focused node (`dispatchCompositionCancelled`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn dispatch_composition_cancelled(session_id: u32) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_composition_cancelled(session_id)
    })
}

/// Dispatch an ABI v3 IME commit/composing update (`imeCommitV3`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid byte offsets.
pub fn dispatch_ime_commit_v3(
    session_id: u32,
    text: &str,
    cursor: i32,
    composing_start: i32,
    composing_end: i32,
) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_ime_commit_v3(session_id, text, cursor, composing_start, composing_end)
    })
}

/// Apply form factor and full theme appearance on a live session (`setAppearance`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn set_appearance(
    session_id: u32,
    form_factor: HarmonyFormFactor,
    appearance: ThemeAppearance,
) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .set_appearance(session_id, form_factor, appearance)
    })
}

/// Query the active [`HarmonyFormFactor`] on a live session (`formFactor`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn form_factor(session_id: u32) -> Result<HarmonyFormFactor, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .form_factor(session_id)
    })
}

/// Query the active [`ThemeAppearance`] on a live session (`themeAppearance`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn theme_appearance(session_id: u32) -> Result<ThemeAppearance, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .theme_appearance(session_id)
    })
}

/// Toggle HarmonyOS dark mode theme on a live session (`setDarkMode`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or missing theme pack.
pub fn set_dark_mode(session_id: u32, dark: bool) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .set_dark_mode(session_id, dark)
    })
}

/// Query dark mode state on a live session (`isDarkMode`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn is_dark_mode(session_id: u32) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .is_dark_mode(session_id)
    })
}

/// Validate and apply a BCP-47 system locale tag through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, malformed locale tag, or unknown session.
pub fn set_system_locale(session_id: u32, raw_locale: &str) -> Result<(), FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .set_system_locale(session_id, raw_locale)
    })
}

/// Query the active BCP-47 locale tag through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn system_locale(session_id: u32) -> Result<String, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .system_locale(session_id)
    })
}

/// Query the focused text input's IME cursor rectangle through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, unknown session, or invalid rect.
pub fn ime_cursor_rect(session_id: u32) -> Result<Option<ImeCursorRect>, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .ime_cursor_rect(session_id)
    })
}

/// Dispatch an OHOS accessibility action through the thread-local host singleton.
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow, invalid action arguments, or unknown session.
pub fn dispatch_ax_action(
    session_id: u32,
    element_id: u64,
    action_code: u32,
    text_arg: Option<String>,
) -> Result<bool, FormaError> {
    HOST.with(|host| {
        host.try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .dispatch_ax_action(session_id, element_id, action_code, text_arg)
    })
}

/// Return the accessibility node count on a live session (`accessibilityNodeCount`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn accessibility_node_count(session_id: u32) -> Result<usize, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .accessibility_node_count(session_id)
    })
}

/// Export the ABI v3 accessibility tree JSON snapshot (`accessibilitySnapshotV3`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn accessibility_snapshot_v3(session_id: u32) -> Result<String, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .accessibility_snapshot_v3(session_id)
    })
}

/// Export the accessibility tree JSON summary for a live session (`accessibilitySummary`).
///
/// # Errors
/// Returns [`FormaError`] on re-entrant borrow or unknown session.
pub fn accessibility_summary(session_id: u32) -> Result<String, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .accessibility_summary(session_id)
    })
}

#[cfg(test)]
pub(crate) fn theme_recompute_count(session_id: u32) -> Result<u64, FormaError> {
    HOST.with(|host| {
        host.try_borrow()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?
            .theme_recompute_count(session_id)
    })
}

#[cfg(test)]
pub(crate) fn with_session_engine_mut<R>(
    session_id: u32,
    f: impl FnOnce(&mut FrameEngine) -> R,
) -> Result<R, FormaError> {
    HOST.with(|host| {
        let mut borrowed = host
            .try_borrow_mut()
            .map_err(|_| invalid_napi("NAPI host already borrowed"))?;
        let session = borrowed.session_mut(session_id)?;
        Ok(f(&mut session.engine))
    })
}

fn mark_focus_text_dirty(session: &mut OhosNapiSession) {
    if let Some(node) = session.engine.ax().focus() {
        let _ = session
            .engine
            .mark_node_dirty(node, DirtyFlags::TEXT | DirtyFlags::PAINT);
    }
    session.needs_tick = true;
}

fn pack_node_id(node: NodeId) -> u64 {
    (u64::from(node.index) << 32) | u64::from(node.generation)
}

fn push_ax_rect_json(out: &mut String, rect: Option<Rect>) {
    match rect {
        Some(r) if [r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()) => {
            let _ = write!(out, "[{},{},{},{}]", r.x, r.y, r.width, r.height);
        }
        _ => out.push_str("null"),
    }
}

fn push_json_escaped(out: &mut String, input: &str) {
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn validate_surface_ptr(sign: bool, ptr: u64, lossless: bool) -> Result<u64, FormaError> {
    if sign || !lossless {
        return Err(invalid_napi(
            "surface_ptr must be a non-negative lossless u64 BigInt",
        ));
    }
    Ok(ptr)
}

fn parse_avoid_area_json(
    json: &str,
) -> Result<(HarmonyAvoidAreaType, HarmonySafeInsets), FormaError> {
    let trimmed = json.trim();
    let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
        return Err(invalid_napi("avoid area payload must be a JSON object"));
    };
    let mut area_type = HarmonyAvoidAreaType::System;
    let mut insets = HarmonySafeInsets::ZERO;
    let inner = inner.trim();
    if inner.is_empty() {
        return Ok((area_type, insets));
    }
    if inner.ends_with(',') || inner.starts_with(',') {
        return Err(invalid_napi(
            "avoid area JSON must not have leading/trailing commas",
        ));
    }
    for pair in inner.split(',') {
        let pair = pair.trim();
        if pair.is_empty() {
            return Err(invalid_napi("avoid area JSON contains an empty entry"));
        }
        let Some((raw_k, raw_v)) = pair.split_once(':') else {
            return Err(invalid_napi(format!("invalid avoid area field: {pair}")));
        };
        let key = parse_json_string(raw_k.trim(), "key")?;
        let val = raw_v.trim();
        match key {
            "type" => {
                let name = parse_json_string(val, "type")?;
                area_type = match name {
                    "system" => HarmonyAvoidAreaType::System,
                    "cutout" => HarmonyAvoidAreaType::Cutout,
                    "ime" => HarmonyAvoidAreaType::Ime,
                    "navigation" => HarmonyAvoidAreaType::NavigationIndicator,
                    "titlebar" => HarmonyAvoidAreaType::Titlebar,
                    _ => return Err(invalid_napi(format!("unknown avoid area type: {name}"))),
                };
            }
            "top" => insets.top = parse_inset_number(val, "top")?,
            "right" => insets.right = parse_inset_number(val, "right")?,
            "bottom" => insets.bottom = parse_inset_number(val, "bottom")?,
            "left" => insets.left = parse_inset_number(val, "left")?,
            _ => return Err(invalid_napi(format!("unknown avoid area key: {key}"))),
        }
    }
    insets.validate()?;
    Ok((area_type, insets))
}

fn parse_json_string<'a>(raw: &'a str, label: &str) -> Result<&'a str, FormaError> {
    let Some(unquoted) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Err(invalid_napi(format!(
            "avoid area {label} must be a quoted JSON string: {raw}"
        )));
    };
    if unquoted.contains('"') || unquoted.contains('\\') {
        return Err(invalid_napi(format!(
            "avoid area {label} contains disallowed quote or escape: {raw}"
        )));
    }
    Ok(unquoted)
}

fn parse_inset_number(val: &str, label: &str) -> Result<f32, FormaError> {
    let parsed = val
        .parse::<f32>()
        .map_err(|_| invalid_napi(format!("invalid avoid area number for '{label}': {val}")))?;
    if !parsed.is_finite() {
        return Err(invalid_napi(format!(
            "non-finite avoid area number for '{label}': {val}"
        )));
    }
    Ok(parsed)
}

const DEMO_NODE_COUNT: u32 = 14;

fn role_color(role: ColorRole) -> ColorSpec {
    ColorSpec::Role {
        role,
        fallback: None,
    }
}

fn uniform_insets(px: f32) -> Insets {
    Insets {
        top: px,
        right: px,
        bottom: px,
        left: px,
    }
}

fn uniform_radius(px: f32) -> RadiusSpec {
    RadiusSpec::Explicit([px, px, px, px])
}

/// Returns `(card_gap, bar_h, tile_h, input_h, cta_h)` for the demo card stack.
///
/// Preserves the exact mobile/PC sizing when `inner_h >= 96.0`, and scales all
/// vertical slices proportionally on compact viewports so every element stays
/// strictly positive and fits inside `inner_h`.
fn compute_demo_card_heights(inner_h: f32, gap: f32) -> (f32, f32, f32, f32, f32) {
    if inner_h >= 96.0 {
        let bar_h = (inner_h * 0.08).clamp(6.0, 18.0);
        let input_h = (inner_h * 0.16).clamp(20.0, 44.0);
        let cta_h = (inner_h * 0.24).clamp(24.0, 52.0);
        let tile_h = (inner_h - bar_h - input_h - cta_h - gap * 3.0).max(18.0);
        return (gap, bar_h, tile_h, input_h, cta_h);
    }

    let safe_h = inner_h.max(1.0);
    let raw_gap = gap.max(1.0);
    let raw_bar_h = (safe_h * 0.08).clamp(6.0, 18.0);
    let raw_input_h = (safe_h * 0.16).clamp(20.0, 44.0);
    let raw_cta_h = (safe_h * 0.24).clamp(24.0, 52.0);
    let raw_tile_h = (safe_h - raw_bar_h - raw_input_h - raw_cta_h - raw_gap * 3.0).max(18.0);
    let total = raw_bar_h + raw_tile_h + raw_input_h + raw_cta_h + raw_gap * 3.0;
    let scale = (safe_h / total).min(1.0);
    (
        raw_gap * scale,
        raw_bar_h * scale,
        raw_tile_h * scale,
        raw_input_h * scale,
        raw_cta_h * scale,
    )
}

fn build_demo_fuic_commands(
    viewport: Size<f32>,
    prev_root: Option<CommandNodeId>,
    base_id: u32,
) -> Vec<UiCommand> {
    use forma_kernel::CommandId;

    let w = viewport.width.max(64.0);
    let h = viewport.height.max(64.0);
    let pad = (w.min(h) * 0.05).clamp(8.0, 28.0);
    let gap = (w.min(h) * 0.03).clamp(6.0, 18.0);
    let content_w = (w - pad * 2.0).max(32.0);
    let usable_h = (h - pad * 2.0).max(32.0);

    let header_h = (usable_h * 0.14).clamp(24.0, 76.0);
    let card_h = (usable_h - header_h - gap).max(24.0);
    let c_pad = (card_h * 0.08).clamp(6.0, 24.0);
    let inner_h = (card_h - c_pad * 2.0).max(16.0);
    let (card_gap, bar_h, tile_h, input_h, cta_h) = compute_demo_card_heights(inner_h, gap);
    let t_pad = (tile_h * 0.12).clamp(4.0, 16.0);
    let small_bar_h = (tile_h * 0.16).clamp(4.0, 12.0);
    let badge_w = (content_w * 0.16).clamp(16.0, 64.0);
    let badge_h = (header_h * 0.34).clamp(6.0, 18.0);
    let h_pad = (header_h * 0.22).clamp(6.0, 20.0);

    let root = CommandNodeId(base_id);
    let header = CommandNodeId(base_id + 1);
    let title = CommandNodeId(base_id + 2);
    let badge = CommandNodeId(base_id + 3);
    let card = CommandNodeId(base_id + 4);
    let accent_bar = CommandNodeId(base_id + 5);
    let tiles_row = CommandNodeId(base_id + 6);
    let tile_a = CommandNodeId(base_id + 7);
    let tile_a_bar = CommandNodeId(base_id + 8);
    let tile_a_label = CommandNodeId(base_id + 9);
    let tile_b = CommandNodeId(base_id + 10);
    let tile_b_bar = CommandNodeId(base_id + 11);
    let cta_btn = CommandNodeId(base_id + 12);
    let quick_note = CommandNodeId(base_id + 13);

    let mut cmds = Vec::with_capacity(48);
    if let Some(old_root) = prev_root {
        cmds.push(UiCommand::RemoveSubtree { id: old_root });
    }

    cmds.extend([
        UiCommand::CreateNode {
            id: root,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: root,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Direction(LayoutDirection::Column),
                ModifierOp::Align {
                    items: Some(LayoutAlign::Center),
                    justify: Some(LayoutJustify::Start),
                    align_self: None,
                },
                ModifierOp::Width(SizeSpec::Fixed(w)),
                ModifierOp::Height(SizeSpec::Fixed(h)),
                ModifierOp::Padding(uniform_insets(pad)),
                ModifierOp::Gap(gap),
                ModifierOp::Background(role_color(ColorRole::Background)),
            ],
        },
        UiCommand::CreateNode {
            id: header,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: header,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Direction(LayoutDirection::Row),
                ModifierOp::Align {
                    items: Some(LayoutAlign::Center),
                    justify: Some(LayoutJustify::SpaceBetween),
                    align_self: None,
                },
                ModifierOp::Width(SizeSpec::Percent(1.0)),
                ModifierOp::Height(SizeSpec::Fixed(header_h)),
                ModifierOp::Flex {
                    grow: None,
                    shrink: Some(1.0),
                    basis: None,
                    wrap: None,
                },
                ModifierOp::Padding(Insets {
                    top: 0.0,
                    right: h_pad,
                    bottom: 0.0,
                    left: h_pad,
                }),
                ModifierOp::Background(role_color(ColorRole::Accent)),
                ModifierOp::CornerRadius(uniform_radius(12.0)),
            ],
        },
        UiCommand::CreateNode {
            id: title,
            kind: NodeKind::Text,
            key: None,
        },
        UiCommand::SetModifiers {
            id: title,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Foreground(role_color(ColorRole::OnAccent)),
                ModifierOp::AxRole(Role::Heading),
                ModifierOp::AxName(String::from("FormaUI HarmonyOS")),
            ],
        },
        UiCommand::SetText {
            id: title,
            text: String::from("FormaUI HarmonyOS"),
            role_discriminant: 1,
            multiline: false,
        },
        UiCommand::CreateNode {
            id: badge,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: badge,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Fixed(badge_w)),
                ModifierOp::Height(SizeSpec::Fixed(badge_h)),
                ModifierOp::Background(role_color(ColorRole::OnAccent)),
                ModifierOp::CornerRadius(uniform_radius(6.0)),
            ],
        },
        UiCommand::CreateNode {
            id: card,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: card,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Direction(LayoutDirection::Column),
                ModifierOp::Align {
                    items: Some(LayoutAlign::Start),
                    justify: Some(LayoutJustify::SpaceBetween),
                    align_self: None,
                },
                ModifierOp::Width(SizeSpec::Percent(1.0)),
                ModifierOp::Flex {
                    grow: Some(1.0),
                    shrink: Some(1.0),
                    basis: Some(SizeSpec::Fixed(0.0)),
                    wrap: None,
                },
                ModifierOp::Padding(uniform_insets(c_pad)),
                ModifierOp::Gap(card_gap),
                ModifierOp::Background(role_color(ColorRole::Surface)),
                ModifierOp::Border(BorderSpec::role(2.0, ColorRole::Border)),
                ModifierOp::CornerRadius(uniform_radius(16.0)),
            ],
        },
        UiCommand::CreateNode {
            id: accent_bar,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: accent_bar,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Percent(0.45)),
                ModifierOp::Height(SizeSpec::Fixed(bar_h)),
                ModifierOp::Flex {
                    grow: None,
                    shrink: Some(1.0),
                    basis: None,
                    wrap: None,
                },
                ModifierOp::Background(role_color(ColorRole::Accent)),
                ModifierOp::CornerRadius(uniform_radius(4.0)),
            ],
        },
        UiCommand::CreateNode {
            id: tiles_row,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: tiles_row,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Direction(LayoutDirection::Row),
                ModifierOp::Width(SizeSpec::Percent(1.0)),
                ModifierOp::Flex {
                    grow: Some(1.0),
                    shrink: Some(1.0),
                    basis: Some(SizeSpec::Fixed(0.0)),
                    wrap: None,
                },
                ModifierOp::Gap(gap),
            ],
        },
        UiCommand::CreateNode {
            id: tile_a,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: tile_a,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Direction(LayoutDirection::Column),
                ModifierOp::Height(SizeSpec::Percent(1.0)),
                ModifierOp::Flex {
                    grow: Some(1.0),
                    shrink: Some(1.0),
                    basis: Some(SizeSpec::Fixed(0.0)),
                    wrap: None,
                },
                ModifierOp::Padding(uniform_insets(t_pad)),
                ModifierOp::Gap(6.0),
                ModifierOp::Background(role_color(ColorRole::Elevated)),
                ModifierOp::Border(BorderSpec::role(1.0, ColorRole::Border)),
                ModifierOp::CornerRadius(uniform_radius(10.0)),
            ],
        },
        UiCommand::CreateNode {
            id: tile_a_bar,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: tile_a_bar,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Percent(0.65)),
                ModifierOp::Height(SizeSpec::Fixed(small_bar_h)),
                ModifierOp::Background(role_color(ColorRole::Success)),
                ModifierOp::CornerRadius(uniform_radius(3.0)),
            ],
        },
        UiCommand::CreateNode {
            id: tile_a_label,
            kind: NodeKind::Text,
            key: None,
        },
        UiCommand::SetModifiers {
            id: tile_a_label,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Foreground(role_color(ColorRole::Text)),
                ModifierOp::AxRole(Role::Text),
                ModifierOp::AxName(String::from("CpuBackend Live")),
            ],
        },
        UiCommand::SetText {
            id: tile_a_label,
            text: String::from("CpuBackend Live"),
            role_discriminant: 3,
            multiline: false,
        },
        UiCommand::CreateNode {
            id: tile_b,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: tile_b,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Direction(LayoutDirection::Column),
                ModifierOp::Height(SizeSpec::Percent(1.0)),
                ModifierOp::Flex {
                    grow: Some(1.0),
                    shrink: Some(1.0),
                    basis: Some(SizeSpec::Fixed(0.0)),
                    wrap: None,
                },
                ModifierOp::Padding(uniform_insets(t_pad)),
                ModifierOp::Gap(6.0),
                ModifierOp::Background(role_color(ColorRole::Elevated)),
                ModifierOp::Border(BorderSpec::role(1.0, ColorRole::Border)),
                ModifierOp::CornerRadius(uniform_radius(10.0)),
            ],
        },
        UiCommand::CreateNode {
            id: tile_b_bar,
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::SetModifiers {
            id: tile_b_bar,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Percent(0.65)),
                ModifierOp::Height(SizeSpec::Fixed(small_bar_h)),
                ModifierOp::Background(role_color(ColorRole::Info)),
                ModifierOp::CornerRadius(uniform_radius(3.0)),
            ],
        },
        UiCommand::CreateNode {
            id: quick_note,
            kind: NodeKind::Input,
            key: None,
        },
        UiCommand::SetModifiers {
            id: quick_note,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Percent(1.0)),
                ModifierOp::Height(SizeSpec::Fixed(input_h)),
                ModifierOp::Flex {
                    grow: None,
                    shrink: Some(1.0),
                    basis: None,
                    wrap: None,
                },
                ModifierOp::Padding(Insets {
                    top: 0.0,
                    right: t_pad,
                    bottom: 0.0,
                    left: t_pad,
                }),
                ModifierOp::Background(role_color(ColorRole::Elevated)),
                ModifierOp::Foreground(role_color(ColorRole::Text)),
                ModifierOp::Border(BorderSpec::role(1.0, ColorRole::Border)),
                ModifierOp::CornerRadius(uniform_radius(10.0)),
                ModifierOp::AxRole(Role::TextInput),
                ModifierOp::AxName(String::from("Quick Note")),
            ],
        },
        UiCommand::SetText {
            id: quick_note,
            text: String::new(),
            role_discriminant: 4,
            multiline: false,
        },
        UiCommand::CreateNode {
            id: cta_btn,
            kind: NodeKind::Button,
            key: None,
        },
        UiCommand::SetModifiers {
            id: cta_btn,
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Align {
                    items: Some(LayoutAlign::Center),
                    justify: Some(LayoutJustify::Center),
                    align_self: None,
                },
                ModifierOp::Width(SizeSpec::Percent(0.6)),
                ModifierOp::Height(SizeSpec::Fixed(cta_h)),
                ModifierOp::Flex {
                    grow: None,
                    shrink: Some(1.0),
                    basis: None,
                    wrap: None,
                },
                ModifierOp::Background(role_color(ColorRole::Accent)),
                ModifierOp::Border(BorderSpec::role(1.0, ColorRole::Border)),
                ModifierOp::CornerRadius(uniform_radius(12.0)),
                ModifierOp::AxRole(Role::Button),
                ModifierOp::AxName(String::from("Explore FormaUI")),
                ModifierOp::Command(CommandId(1)),
            ],
        },
        UiCommand::BindCommand {
            id: cta_btn,
            command: CommandId(1),
            event: CallbackEvent::Click,
        },
        UiCommand::SetText {
            id: cta_btn,
            text: String::from("Explore FormaUI"),
            role_discriminant: 4,
            multiline: false,
        },
        UiCommand::InsertChild {
            parent: header,
            child: title,
            index: None,
        },
        UiCommand::InsertChild {
            parent: header,
            child: badge,
            index: None,
        },
        UiCommand::InsertChild {
            parent: tile_a,
            child: tile_a_bar,
            index: None,
        },
        UiCommand::InsertChild {
            parent: tile_a,
            child: tile_a_label,
            index: None,
        },
        UiCommand::InsertChild {
            parent: tile_b,
            child: tile_b_bar,
            index: None,
        },
        UiCommand::InsertChild {
            parent: tiles_row,
            child: tile_a,
            index: None,
        },
        UiCommand::InsertChild {
            parent: tiles_row,
            child: tile_b,
            index: None,
        },
        UiCommand::InsertChild {
            parent: card,
            child: accent_bar,
            index: None,
        },
        UiCommand::InsertChild {
            parent: card,
            child: tiles_row,
            index: None,
        },
        UiCommand::InsertChild {
            parent: card,
            child: quick_note,
            index: None,
        },
        UiCommand::InsertChild {
            parent: card,
            child: cta_btn,
            index: None,
        },
        UiCommand::InsertChild {
            parent: root,
            child: header,
            index: None,
        },
        UiCommand::InsertChild {
            parent: root,
            child: card,
            index: None,
        },
        UiCommand::Commit { root },
    ]);
    cmds
}

fn invalid_napi(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_runtime::ir_schema::{CommandNodeId, NodeKind};
    use forma_runtime::{UiCommand, encode_batch};

    use super::*;

    #[test]
    fn napi_facade_roundtrips_fuic_v2_and_fhmc_without_ohos_sdk() {
        let mut host = OhosNapiHost::new();
        let allowed = ["/", "/home", "/editor"];
        let sid = host.create_session(1280, 800, 0xCAFE).unwrap();

        let cmds = [
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];
        let fuic = encode_batch(&cmds).unwrap();
        assert_eq!(host.submit_fuic_v2(sid, &fuic).unwrap(), 1);

        let events = host.drain_events_v2(sid).unwrap();
        assert!(!events.is_empty());

        host.on_avoid_area(
            sid,
            r#"{"type":"titlebar","top":40,"right":0,"bottom":0,"left":0}"#,
        )
        .unwrap();
        assert_eq!(host.merged_safe_insets(sid).unwrap().top, 40.0);
        assert!(
            host.on_avoid_area(sid, r#"{"type":"ime","bottom":-5}"#)
                .is_err()
        );
        assert!(host.on_avoid_area(sid, r#"{"type":system}"#).is_err());
        assert!(
            host.on_avoid_area(sid, r#"{type:"ime","bottom":8}"#)
                .is_err()
        );
        assert!(
            host.on_avoid_area(sid, r#"{"type":"ime","bottom":8,}"#)
                .is_err()
        );
        assert!(
            host.on_avoid_area(sid, r#"{"type":"ime",,"bottom":8}"#)
                .is_err()
        );
        assert!(
            host.on_avoid_area(sid, r#"{"type":"ime","bottom":NaN}"#)
                .is_err()
        );

        host.set_continuity_state(sid, "/editor", br#"{"tab":2}"#.to_vec())
            .unwrap();
        let packet = host.export_continuity_fhmc(sid, &allowed).unwrap();
        assert!(
            host.restore_continuity_fhmc(sid, &packet, &["/home"])
                .is_err()
        );

        let restored = host
            .restore_continuity_fhmc(sid, &packet, &allowed)
            .unwrap();
        assert_eq!(restored, "/editor");

        assert!(host.close_session(sid));
        assert!(host.drain_events_v2(sid).is_err());
    }

    #[test]
    fn napi_host_enforces_max_sessions_and_validates_surface_ptr() {
        assert_eq!(validate_surface_ptr(false, 0xCAFE, true).unwrap(), 0xCAFE);
        assert!(validate_surface_ptr(true, 1, true).is_err());
        assert!(validate_surface_ptr(false, 1, false).is_err());

        let mut host = OhosNapiHost::new();
        let mut ids = Vec::with_capacity(MAX_SESSIONS);
        for i in 0..MAX_SESSIONS {
            ids.push(host.create_session(64, 64, (i + 1) as u64).unwrap());
        }
        assert!(host.create_session(64, 64, 0xDEAD).is_err());
        assert!(host.close_session(ids[0]));
        assert!(host.create_session(64, 64, 0xBEEF).is_ok());

        let singleton = create_session(64, 64, 0x1234).unwrap();
        assert!(close_session(singleton).unwrap());
        assert!(!close_session(singleton).unwrap());
    }

    #[test]
    fn napi_session_full_roundtrip_resize_input_tick_events_and_continuity() {
        use forma_platform::harmonyos::keymap::KEYCODE_ENTER;
        use forma_runtime::decode_events;

        let allowed = ["/", "/home", "/editor"];
        let sid = create_session(800, 600, 0xABCD).unwrap();
        // Tick before committing any root safely returns 0.
        assert_eq!(tick_session(sid).unwrap(), 0);

        let cmds = [
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];
        let fuic = encode_batch(&cmds).unwrap();
        assert_eq!(submit_fuic_v2(sid, &fuic).unwrap(), 1);

        resize_session(sid, 1024, 768).unwrap();
        assert!(resize_session(sid, 0, 768).is_err());

        dispatch_pointer(sid, 0, 20.0, 20.0, 0).unwrap();
        dispatch_pointer(sid, 2, 20.0, 20.0, 0).unwrap();
        dispatch_pointer(sid, 0, 30.0, 30.0, 1).unwrap();
        assert!(dispatch_pointer(sid, 9, 0.0, 0.0, 0).is_err());
        assert!(dispatch_pointer(sid, 0, f32::NAN, 0.0, 0).is_err());
        assert!(dispatch_pointer(sid, 0, 0.0, 0.0, 9).is_err());

        dispatch_key(
            sid,
            KEYCODE_ENTER,
            KeyModifiers::CTRL | KeyModifiers::SHIFT,
            true,
        )
        .unwrap();
        // Unknown key code must be ignored without error or bogus Escape.
        dispatch_key(sid, 999_999, 0, true).unwrap();

        let frame_after = tick_session(sid).unwrap();
        // Cancel pointer clears queued pointer events safely without panicking.
        dispatch_pointer(sid, 0, 10.0, 10.0, 0).unwrap();
        dispatch_pointer(sid, 3, 10.0, 10.0, 0).unwrap();
        let frame_next = tick_session(sid).unwrap();
        assert_eq!(frame_next, frame_after + 1);

        let events_wire = drain_events_v2(sid).unwrap();
        let _events = decode_events(&events_wire).unwrap();

        set_continuity_state(sid, "/editor", br#"{"tab":3}"#.to_vec()).unwrap();
        let packet = export_continuity_fhmc(sid, &allowed).unwrap();
        assert_eq!(
            restore_continuity_fhmc(sid, &packet, &allowed).unwrap(),
            "/editor"
        );
        assert!(restore_continuity_fhmc(sid, &packet, &["/home"]).is_err());

        assert!(close_session(sid).unwrap());
        assert!(tick_session(sid).is_err());
        assert!(resize_session(sid, 100, 100).is_err());
        assert!(dispatch_pointer(sid, 0, 1.0, 1.0, 0).is_err());
        assert!(dispatch_key(sid, KEYCODE_ENTER, 0, true).is_err());
    }

    #[test]
    fn napi_session_renders_styled_fuic_v2_rgba_and_registers_font_data() {
        use forma_kernel::Role;
        use forma_runtime::{ColorSpec, Insets, ModifierMode, ModifierOp, RadiusSpec, SizeSpec};

        let mut host = OhosNapiHost::new();
        let sid = host.create_session(160, 80, 0xF00D).unwrap();
        let root = CommandNodeId(1);
        let card = CommandNodeId(2);
        let label = CommandNodeId(3);
        let fuic = encode_batch(&[
            UiCommand::CreateNode {
                id: root,
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(160.0)),
                    ModifierOp::Height(SizeSpec::Fixed(80.0)),
                    ModifierOp::Padding(Insets {
                        top: 8.0,
                        right: 8.0,
                        bottom: 8.0,
                        left: 8.0,
                    }),
                    ModifierOp::Gap(6.0),
                    ModifierOp::Background(ColorSpec::Literal([240, 244, 248, 255])),
                ],
            },
            UiCommand::CreateNode {
                id: card,
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: card,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(96.0)),
                    ModifierOp::Height(SizeSpec::Fixed(24.0)),
                    ModifierOp::Background(ColorSpec::Literal([37, 99, 235, 255])),
                    ModifierOp::CornerRadius(RadiusSpec::Explicit([4.0, 4.0, 4.0, 4.0])),
                ],
            },
            UiCommand::CreateNode {
                id: label,
                kind: NodeKind::Text,
                key: None,
            },
            UiCommand::SetModifiers {
                id: label,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Foreground(ColorSpec::Literal([15, 23, 42, 255])),
                    ModifierOp::AxRole(Role::Text),
                    ModifierOp::AxName(String::from("FormaOHOS")),
                ],
            },
            UiCommand::SetText {
                id: label,
                text: String::from("FormaOHOS"),
                role_discriminant: 4,
                multiline: false,
            },
            UiCommand::InsertChild {
                parent: root,
                child: card,
                index: None,
            },
            UiCommand::InsertChild {
                parent: root,
                child: label,
                index: None,
            },
            UiCommand::Commit { root },
        ])
        .unwrap();

        host.submit_fuic_v2(sid, &fuic).unwrap();
        let before = host.render_session_rgba(sid).unwrap();
        assert_eq!(before.width, 160);
        assert_eq!(before.height, 80);
        assert_eq!(before.rgba.len(), 160 * 80 * 4);
        let first_px = [
            before.rgba[0],
            before.rgba[1],
            before.rgba[2],
            before.rgba[3],
        ];
        assert!(
            before
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px != &first_px),
            "expected non-uniform RGBA pixels for styled FUIC v2 batch"
        );

        assert!(host.register_font_data(sid, Vec::new()).is_err());
        let font =
            include_bytes!("../../../crates/forma-text/assets/NotoSans-Regular.ttf").to_vec();
        host.register_font_data(sid, font).unwrap();
        let after = host.render_session_rgba(sid).unwrap();
        assert_eq!(after.width, 160);
        assert_eq!(after.height, 80);
        assert_eq!(after.rgba.len(), 160 * 80 * 4);
        let after_first = [after.rgba[0], after.rgba[1], after.rgba[2], after.rgba[3]];
        assert!(
            after
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px != &after_first),
            "expected non-uniform RGBA pixels after register_font_data"
        );
        assert!(host.close_session(sid));
    }

    #[test]
    fn napi_session_ime_dark_mode_accessibility_and_thread_local_exports() {
        use forma_kernel::Role;
        use forma_platform::harmonyos::keymap::KEYCODE_TAB;
        use forma_runtime::{ModifierMode, ModifierOp, SizeSpec};

        let sid = create_session(240, 120, 0xBEEF).unwrap();
        assert!(!is_dark_mode(sid).unwrap());
        set_dark_mode(sid, true).unwrap();
        assert!(is_dark_mode(sid).unwrap());
        set_dark_mode(sid, false).unwrap();
        assert!(!is_dark_mode(sid).unwrap());

        let root = CommandNodeId(1);
        let input = CommandNodeId(2);
        let fuic = encode_batch(&[
            UiCommand::CreateNode {
                id: root,
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(240.0)),
                    ModifierOp::Height(SizeSpec::Fixed(120.0)),
                ],
            },
            UiCommand::CreateNode {
                id: input,
                kind: NodeKind::Input,
                key: None,
            },
            UiCommand::SetModifiers {
                id: input,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(200.0)),
                    ModifierOp::Height(SizeSpec::Fixed(40.0)),
                    ModifierOp::AxRole(Role::TextInput),
                    ModifierOp::AxName(String::from("Search \"field\"")),
                ],
            },
            UiCommand::SetText {
                id: input,
                text: String::new(),
                role_discriminant: 4,
                multiline: false,
            },
            UiCommand::InsertChild {
                parent: root,
                child: input,
                index: None,
            },
            UiCommand::Commit { root },
        ])
        .unwrap();

        submit_fuic_v2(sid, &fuic).unwrap();
        dispatch_key(sid, KEYCODE_TAB, 0, true).unwrap();
        let _ = tick_session(sid).unwrap();

        // Focus now sits on the TextInput node; IME lifecycle mutates focused editor cleanly.
        assert!(dispatch_composition_began(sid).unwrap());
        assert!(dispatch_composition_updated(sid, "ni").unwrap());
        assert!(dispatch_composition_ended(sid, "你").unwrap());
        assert!(dispatch_composition_began(sid).unwrap());
        assert!(dispatch_composition_updated(sid, "ha").unwrap());
        assert!(dispatch_composition_cancelled(sid).unwrap());
        assert!(dispatch_text_input(sid, "好").unwrap());

        let rendered = render_session_rgba(sid).unwrap();
        assert_eq!(rendered.width, 240);
        assert_eq!(rendered.height, 120);

        let ax_count = accessibility_node_count(sid).unwrap();
        assert!(ax_count >= 1, "expected registered ax node, got {ax_count}");
        let ax_json = accessibility_summary(sid).unwrap();
        assert!(ax_json.contains("\"count\":"), "ax_json={ax_json}");
        assert!(ax_json.contains("TextInput"), "ax_json={ax_json}");
        assert!(
            ax_json.contains("Search \\\"field\\\""),
            "ax_json={ax_json}"
        );
        let mut rect_buf = String::new();
        push_ax_rect_json(
            &mut rect_buf,
            Some(Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            }),
        );
        assert_eq!(rect_buf, "[1,2,3,4]");
        for bad in [
            Some(Rect {
                x: f32::NAN,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            Some(Rect {
                x: 0.0,
                y: f32::INFINITY,
                width: 10.0,
                height: 10.0,
            }),
            Some(Rect {
                x: 0.0,
                y: 0.0,
                width: f32::NEG_INFINITY,
                height: 10.0,
            }),
            None,
        ] {
            rect_buf.clear();
            push_ax_rect_json(&mut rect_buf, bad);
            assert_eq!(rect_buf, "null");
        }

        assert!(register_font_data(sid, Vec::new()).is_err());
        assert!(create_session(u32::from(u16::MAX) + 1, 64, 1).is_err());
        assert!(resize_session(sid, u32::from(u16::MAX) + 1, 64).is_err());
        assert!(close_session(sid).unwrap());
        assert!(render_session_rgba(sid).is_err());
        assert!(dispatch_text_input(sid, "x").is_err());
        assert!(is_dark_mode(sid).is_err());
        assert!(accessibility_node_count(sid).is_err());
        assert!(accessibility_summary(sid).is_err());
    }

    #[test]
    fn slim_default_demo_renders_distinct_light_and_dark_frames() {
        use std::collections::HashSet;

        fn count_distinct_colors(rgba: &[u8]) -> usize {
            let mut colors = HashSet::new();
            for &px in rgba.as_chunks::<4>().0 {
                colors.insert(px);
            }
            colors.len()
        }

        let sid = create_session(320, 640, 0x1000).unwrap();

        mount_demo(sid, false).unwrap();
        let light_frame = tick_session(sid).unwrap();
        let light = render_session_rgba(sid).unwrap();
        assert_eq!((light.width, light.height), (320, 640));
        assert_eq!(light.rgba.len(), 320 * 640 * 4);
        let light_colors = count_distinct_colors(&light.rgba);
        assert!(
            light_colors >= 4,
            "expected >= 4 distinct colors in light frame, got {light_colors}"
        );
        assert_eq!(accessibility_node_count(sid).unwrap(), 4);

        mount_demo(sid, true).unwrap();
        let dark_frame = tick_session(sid).unwrap();
        assert_eq!(
            dark_frame,
            light_frame + 1,
            "expected dark_frame ({dark_frame}) == light_frame + 1 ({})",
            light_frame + 1
        );
        let dark = render_session_rgba(sid).unwrap();
        assert_eq!((dark.width, dark.height), (320, 640));
        assert_eq!(dark.rgba.len(), 320 * 640 * 4);
        let dark_colors = count_distinct_colors(&dark.rgba);
        assert!(
            dark_colors >= 4,
            "expected >= 4 distinct colors in dark frame, got {dark_colors}"
        );
        assert_eq!(accessibility_node_count(sid).unwrap(), 4);
        assert_ne!(
            light.rgba, dark.rgba,
            "expected light and dark frames to differ"
        );

        assert!(close_session(sid).unwrap());
    }

    #[test]
    fn demo_card_stack_fits_inside_inner_height_across_compact_and_full_viewports() {
        use forma_runtime::{ModifierOp, SizeSpec};

        fn fixed_height(cmds: &[UiCommand], target: CommandNodeId) -> f32 {
            cmds.iter()
                .find_map(|cmd| match cmd {
                    UiCommand::SetModifiers { id, ops, .. } if *id == target => {
                        ops.iter().find_map(|op| match op {
                            ModifierOp::Height(SizeSpec::Fixed(h)) => Some(*h),
                            _ => None,
                        })
                    }
                    _ => None,
                })
                .unwrap()
        }

        fn gap_and_pad_y(cmds: &[UiCommand], target: CommandNodeId) -> (f32, f32) {
            cmds.iter()
                .find_map(|cmd| match cmd {
                    UiCommand::SetModifiers { id, ops, .. } if *id == target => {
                        let gap = ops.iter().find_map(|op| match op {
                            ModifierOp::Gap(g) => Some(*g),
                            _ => None,
                        });
                        let pad_y = ops.iter().find_map(|op| match op {
                            ModifierOp::Padding(p) => Some(p.top + p.bottom),
                            _ => None,
                        });
                        Some((gap.unwrap(), pad_y.unwrap()))
                    }
                    _ => None,
                })
                .unwrap()
        }

        let cases = [
            (120.0_f32, 80.0_f32),
            (240.0, 120.0),
            (320.0, 240.0),
            (640.0, 1299.0),
            (1045.0, 662.0),
            (1280.0, 2598.0),
            (2090.0, 1324.0),
        ];

        for (w, h) in cases {
            let base_id = 100;
            let cmds = build_demo_fuic_commands(
                Size {
                    width: w,
                    height: h,
                },
                Some(CommandNodeId(1)),
                base_id,
            );
            assert_eq!(cmds.len(), 48, "unexpected command count for {w}x{h}");

            let root = CommandNodeId(base_id);
            let card = CommandNodeId(base_id + 4);
            let accent_bar = CommandNodeId(base_id + 5);
            let tiles_row = CommandNodeId(base_id + 6);
            let cta_btn = CommandNodeId(base_id + 12);
            let quick_note = CommandNodeId(base_id + 13);

            let outer_gap = (w.min(h) * 0.03).clamp(6.0, 18.0);
            let (root_gap, _) = gap_and_pad_y(&cmds, root);
            assert!(
                (root_gap - outer_gap).abs() <= 1e-4,
                "root gap changed at {w}x{h}: {root_gap} vs {outer_gap}"
            );

            // Execute through a real FrameEngine so flexible Percent/Flex sizing is verified.
            let mut engine = FrameEngine::new(Size {
                width: w,
                height: h,
            });
            let graph = ReactiveGraph::new();
            let mut exec = UiCommandExecutor::new();
            let mounted = build_demo_fuic_commands(
                Size {
                    width: w,
                    height: h,
                },
                None,
                base_id,
            );
            let root_cmd = exec.apply_batch(&mut engine, &mounted).unwrap();
            let root_node = exec.node_id(root_cmd).unwrap();
            let _ = engine.tick(&graph, root_node).unwrap();

            let card_rect = engine.world_rect(exec.node_id(card).unwrap()).unwrap();
            for (name, cid) in [
                ("accent_bar", accent_bar),
                ("tiles_row", tiles_row),
                ("quick_note", quick_note),
                ("cta_btn", cta_btn),
            ] {
                let r = engine.world_rect(exec.node_id(cid).unwrap()).unwrap();
                assert!(
                    r.height > 0.0,
                    "{name} height must be > 0 at {w}x{h}: {r:?}"
                );
                assert!(
                    r.y + r.height <= card_rect.y + card_rect.height + 1.0,
                    "{name} overflowed card at {w}x{h}: child={r:?} card={card_rect:?}"
                );
            }
            let bar_h = fixed_height(&cmds, accent_bar);
            let input_h = fixed_height(&cmds, quick_note);
            let cta_h = fixed_height(&cmds, cta_btn);
            assert!(bar_h > 0.0 && input_h > 0.0 && cta_h > 0.0);
        }
    }

    #[test]
    fn on_avoid_area_and_fold_posture_drive_root_layout_and_trigger_tick() {
        let mut host = OhosNapiHost::new();
        let sid = host.create_session(390, 844, 0xBEEF).unwrap();
        host.mount_demo(sid, false).unwrap();
        let _ = host.tick_session(sid).unwrap();

        let demo_root = host.session_ref(sid).unwrap().demo_root.unwrap();
        let quick_note_cmd = CommandNodeId(demo_root.0 + 13);
        let quick_note_before = host
            .session_ref(sid)
            .unwrap()
            .executor
            .node_id(quick_note_cmd)
            .unwrap();

        // Focus Quick Note via Tab and type text.
        host.dispatch_key(sid, forma_platform::harmonyos::keymap::KEYCODE_TAB, 0, true)
            .unwrap();
        let _ = host.tick_session(sid).unwrap();
        assert!(host.dispatch_text_input(sid, "hello").unwrap());
        let _ = host.tick_session(sid).unwrap();

        let text_before = host
            .session_ref(sid)
            .unwrap()
            .engine
            .leaf_text(quick_note_before)
            .map(|l| l.content.clone());
        assert_eq!(text_before.as_deref(), Some("hello"));

        // Inject cutout + IME keyboard inset; must trigger tick WITHOUT re-mounting demo.
        host.on_avoid_area(
            sid,
            r#"{"type":"cutout","top":44,"right":0,"bottom":0,"left":0}"#,
        )
        .unwrap();
        host.on_avoid_area(
            sid,
            r#"{"type":"ime","top":0,"right":0,"bottom":280,"left":0}"#,
        )
        .unwrap();
        assert!(host.session_ref(sid).unwrap().needs_tick);
        let _ = host.tick_session(sid).unwrap();

        // NodeId, focus, and typed text remain 100% preserved.
        let quick_note_after = host
            .session_ref(sid)
            .unwrap()
            .executor
            .node_id(quick_note_cmd)
            .unwrap();
        assert_eq!(quick_note_after, quick_note_before);
        assert_eq!(
            host.session_ref(sid).unwrap().engine.focus(),
            Some(quick_note_before)
        );
        assert_eq!(
            host.session_ref(sid)
                .unwrap()
                .engine
                .leaf_text(quick_note_after)
                .map(|l| l.content.as_str()),
            Some("hello")
        );

        let root_node = host
            .session_ref(sid)
            .unwrap()
            .executor
            .node_id(demo_root)
            .unwrap();
        let root_layout = host
            .session_ref(sid)
            .unwrap()
            .engine
            .cache()
            .final_layout(root_node)
            .unwrap();
        let expected_pad = (390.0_f32.min(844.0) * 0.05).clamp(8.0, 28.0);
        assert!(
            (root_layout.padding.top - (expected_pad + 44.0)).abs() <= 1.0,
            "padding.top={} expected={}",
            root_layout.padding.top,
            expected_pad + 44.0
        );
        assert!(
            (root_layout.padding.bottom - (expected_pad + 280.0)).abs() <= 1.0,
            "padding.bottom={} expected={}",
            root_layout.padding.bottom,
            expected_pad + 280.0
        );
        let (_, inset_y) = host.root_content_inset(sid).unwrap();
        assert!((inset_y - (expected_pad + 44.0)).abs() <= 1.0);

        // Flexible demo children remain strictly inside the inset root box.
        let card_node = host
            .session_ref(sid)
            .unwrap()
            .executor
            .node_id(CommandNodeId(demo_root.0 + 4))
            .unwrap();
        let card_rect = host
            .session_ref(sid)
            .unwrap()
            .engine
            .world_rect(card_node)
            .unwrap();
        assert!(card_rect.y >= expected_pad + 44.0 - 1.0);
        assert!(card_rect.y + card_rect.height <= 844.0 - 280.0 - expected_pad + 1.0);

        // Zero-area hinge matches None.
        let none_posture = FoldPosture {
            is_foldable: true,
            state: forma_kernel::FoldState::HalfOpened,
            hinge_rect: None,
        };
        host.on_fold_posture(sid, none_posture).unwrap();
        let _ = host.tick_session(sid).unwrap();
        let base_inset = host.root_content_inset(sid).unwrap();

        host.on_fold_posture(
            sid,
            FoldPosture {
                hinge_rect: Some(Rect {
                    x: 195.0,
                    y: 0.0,
                    width: 0.0,
                    height: 844.0,
                }),
                ..none_posture
            },
        )
        .unwrap();
        let _ = host.tick_session(sid).unwrap();
        assert_eq!(host.root_content_inset(sid).unwrap(), base_inset);
        assert_eq!(host.fold_posture(sid).unwrap().hinge_rect, None);
    }

    #[test]
    fn ohos_set_dark_mode_deduplicates_identical_events() {
        assert_eq!(capi::forma_ohos_abi_version(), 3);
        let mut host = OhosNapiHost::new();
        let sid = host.create_session(390, 844, 0xBEEF).unwrap();
        assert_eq!(host.theme_recompute_count(sid).unwrap(), 1);
        host.mount_demo(sid, false).unwrap();
        assert_eq!(host.theme_recompute_count(sid).unwrap(), 1);
        host.set_dark_mode(sid, true).unwrap();
        assert_eq!(host.theme_recompute_count(sid).unwrap(), 2);
        host.set_dark_mode(sid, true).unwrap();
        assert_eq!(host.theme_recompute_count(sid).unwrap(), 2);
    }
}
