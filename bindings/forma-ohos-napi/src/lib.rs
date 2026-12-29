//! Thin HarmonyOS NEXT ArkTS NAPI facade over FormaUI's Rust SSOT (`SPEC-V3-03-R6`).
//!
//! Lives outside `crates/` to keep the core crate count locked at 11 (`ADR-018`).
//! ArkTS only forwards `FUIC v2`, `FUEV v2`, `AvoidArea`, and `FHMC` continuity calls —
//! zero duplicated reactive graph or layout engine lives in ArkTS.

#![deny(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;

use forma_kernel::FormaError;
use forma_platform::harmonyos::{
    CONTINUITY_VERSION, ContinuityEnvelope, HarmonyAvoidAreaType, HarmonySafeInsets,
    HarmonySurfaceAdapter,
};
use forma_runtime::{FrameEngine, Size, UiCommandExecutor, decode_batch, encode_events};

/// Single ArkTS-hosted FormaUI session backed by the Rust microkernel SSOT.
pub struct OhosNapiSession {
    engine: FrameEngine,
    executor: UiCommandExecutor,
    surface: HarmonySurfaceAdapter,
    last_route: String,
    last_state_json: Vec<u8>,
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
        let mut surface = HarmonySurfaceAdapter::new();
        let _ = surface.on_surface_created(width, height, surface_ptr, true)?;
        surface.on_surface_shown()?;

        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| invalid_napi("session ID overflow"))?;

        let engine = FrameEngine::new(Size {
            width: width as f32,
            height: height as f32,
        });
        self.sessions.insert(
            id,
            OhosNapiSession {
                engine,
                executor: UiCommandExecutor::new(),
                surface,
                last_route: "/".to_owned(),
                last_state_json: b"{}".to_vec(),
            },
        );
        Ok(id)
    }

    /// Decode and apply a `FUIC v2` binary batch directly to the Rust `FrameEngine`.
    ///
    /// # Errors
    /// Returns [`FormaError`] for unknown session ID or invalid/rejected `FUIC` batch.
    pub fn submit_fuic_v2(&mut self, session_id: u32, bytes: &[u8]) -> Result<u64, FormaError> {
        let session = self.session_mut(session_id)?;
        let cmds = decode_batch(bytes)?;
        let root_id = session.executor.apply_batch(&mut session.engine, &cmds)?;
        Ok(u64::from(root_id.0))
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
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown session ID, malformed JSON, or negative insets.
    pub fn on_avoid_area(&mut self, session_id: u32, rect_json: &str) -> Result<(), FormaError> {
        let (area_type, insets) = parse_avoid_area_json(rect_json)?;
        let session = self.session_mut(session_id)?;
        session.surface.avoid_area_mut().set_area(area_type, insets)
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

fn invalid_napi(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(all(target_os = "linux", target_env = "ohos", feature = "ohos-napi"))]
mod ohos_exports {
    use napi_derive_ohos::napi;
    use napi_ohos::bindgen_prelude::{ArrayBuffer, BigInt, Error, Result};

    fn to_napi_err(err: forma_kernel::FormaError) -> Error {
        Error::from_reason(err.to_string())
    }

    #[napi(js_name = "createSession")]
    pub fn js_create_session(width: u32, height: u32, surface_ptr: BigInt) -> Result<u32> {
        let (sign, ptr, lossless) = surface_ptr.get_u64();
        let validated = super::validate_surface_ptr(sign, ptr, lossless).map_err(to_napi_err)?;
        super::create_session(width, height, validated).map_err(to_napi_err)
    }

    #[napi(js_name = "closeSession")]
    pub fn js_close_session(session_id: u32) -> Result<bool> {
        super::close_session(session_id).map_err(to_napi_err)
    }

    #[napi(js_name = "submitFuicV2")]
    pub fn js_submit_fuic_v2(session_id: u32, bytes: ArrayBuffer) -> Result<u32> {
        let root_id = super::submit_fuic_v2(session_id, bytes.as_ref()).map_err(to_napi_err)?;
        u32::try_from(root_id).map_err(|_| Error::from_reason("root node id overflow"))
    }

    #[napi(js_name = "drainEventsV2")]
    pub fn js_drain_events_v2(session_id: u32) -> Result<ArrayBuffer> {
        let out = super::drain_events_v2(session_id).map_err(to_napi_err)?;
        Ok(ArrayBuffer::from(out))
    }

    #[napi(js_name = "onAvoidArea")]
    pub fn js_on_avoid_area(session_id: u32, rect_json: String) -> Result<()> {
        super::on_avoid_area(session_id, &rect_json).map_err(to_napi_err)
    }

    #[napi(js_name = "exportContinuityFhmc")]
    pub fn js_export_continuity_fhmc(
        session_id: u32,
        allowed_routes: Vec<String>,
    ) -> Result<ArrayBuffer> {
        let refs: Vec<&str> = allowed_routes.iter().map(String::as_str).collect();
        let out = super::export_continuity_fhmc(session_id, &refs).map_err(to_napi_err)?;
        Ok(ArrayBuffer::from(out))
    }

    #[napi(js_name = "restoreContinuityFhmc")]
    pub fn js_restore_continuity_fhmc(
        session_id: u32,
        bytes: ArrayBuffer,
        allowed_routes: Vec<String>,
    ) -> Result<String> {
        let refs: Vec<&str> = allowed_routes.iter().map(String::as_str).collect();
        super::restore_continuity_fhmc(session_id, bytes.as_ref(), &refs).map_err(to_napi_err)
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
}
