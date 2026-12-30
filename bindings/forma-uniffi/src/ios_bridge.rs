//! Thread-safe UniFFI bridge isolating `!Send + !Sync` `IosSurface` on a worker thread.
//!
//! No raw `CALayer*` pointers cross UniFFI, and non-iOS targets return truthful capability bits
//! (`0`), `platform_supported() == false`, and `CapabilityDenied` for iOS-only mutations.

use std::sync::Mutex;
use std::sync::mpsc::{self, SyncSender};
use std::thread::{self, JoinHandle};

use forma_platform::ios::{IosSurface, PLATFORM_SUPPORTED};
use forma_runtime::{Surface, WindowId};

use crate::error::FormaFfiError;
#[cfg(target_os = "ios")]
use crate::types::{FfiAxAgentAction, FfiAxRelation, FfiRect};
use crate::types::{FfiAxAction, FfiEdgeInsets, FfiIosAxElement, FfiIosSemanticAction};

type Reply<T> = SyncSender<Result<T, FormaFfiError>>;

/// Swap AccessKit `(index << 32) | generation` to UniFFI `(generation << 32) | index`.
#[must_use]
#[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
pub(crate) const fn normalize_ax_node_id(accesskit_packed: u64) -> u64 {
    accesskit_packed.rotate_left(32)
}

#[cfg(not(target_os = "ios"))]
fn ios_capability_denied() -> FormaFfiError {
    FormaFfiError::CapabilityDenied {
        extension: "shell.ios".into(),
        reason: "iOS surface requires target_os=ios".into(),
    }
}

enum IosSurfaceCmd {
    PlatformSupported {
        reply: Reply<bool>,
    },
    CapabilitiesBits {
        reply: Reply<u32>,
    },
    IsOpen {
        window_id: u64,
        reply: Reply<bool>,
    },
    SafeArea {
        reply: Reply<FfiEdgeInsets>,
    },
    SetSafeArea {
        insets: FfiEdgeInsets,
        reply: Reply<()>,
    },
    ApplyAccessKit {
        bytes: Vec<u8>,
        reply: Reply<()>,
    },
    AccessibilityElements {
        reply: Reply<Vec<FfiIosAxElement>>,
    },
    AccessibilityFocus {
        reply: Reply<Option<u64>>,
    },
    PushSemanticAction {
        node_id: u64,
        action: FfiAxAction,
        reply: Reply<()>,
    },
    TakeSemanticActions {
        reply: Reply<Vec<FfiIosSemanticAction>>,
    },
    PushTouchBegan {
        window_id: u64,
        x: f32,
        y: f32,
        reply: Reply<()>,
    },
    PushTouchMoved {
        window_id: u64,
        x: f32,
        y: f32,
        reply: Reply<()>,
    },
    PushTouchEnded {
        window_id: u64,
        x: f32,
        y: f32,
        reply: Reply<()>,
    },
    PushTextInput {
        window_id: u64,
        text: String,
        reply: Reply<()>,
    },
    Resize {
        width: u32,
        height: u32,
        reply: Reply<()>,
    },
    Shutdown,
}

fn validate_finite_touch(x: f32, y: f32) -> Result<(), FormaFfiError> {
    if !x.is_finite() || !y.is_finite() {
        return Err(FormaFfiError::InvalidInput {
            message: format!("non-finite iOS touch coordinate: ({x}, {y})"),
        });
    }
    Ok(())
}

fn handle_cmd(surface: &mut IosSurface, cmd: IosSurfaceCmd) -> bool {
    match cmd {
        IosSurfaceCmd::PlatformSupported { reply } => {
            let _ = reply.send(Ok(PLATFORM_SUPPORTED));
        }
        IosSurfaceCmd::CapabilitiesBits { reply } => {
            let _ = reply.send(Ok(surface.capabilities().bits()));
        }
        IosSurfaceCmd::IsOpen { window_id, reply } => {
            let _ = reply.send(Ok(surface.is_open(WindowId(window_id))));
        }
        IosSurfaceCmd::SafeArea { reply } => {
            #[cfg(target_os = "ios")]
            let res = Ok(FfiEdgeInsets::from(surface.safe_area()));
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = &surface;
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::SetSafeArea { insets, reply } => {
            #[cfg(target_os = "ios")]
            let res = surface
                .set_safe_area(forma_platform::ios::IosSafeInsets::from(insets))
                .map_err(FormaFfiError::from);
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = (insets, &surface);
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::ApplyAccessKit { bytes, reply } => {
            #[cfg(target_os = "ios")]
            let res = surface.apply_accesskit(&bytes).map_err(FormaFfiError::from);
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = (bytes, &surface);
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::AccessibilityElements { reply } => {
            #[cfg(target_os = "ios")]
            let res = Ok(surface
                .accessibility_elements()
                .into_iter()
                .map(|el| FfiIosAxElement {
                    id: normalize_ax_node_id(el.id),
                    role: el.role,
                    trait_name: el.trait_name.to_owned(),
                    label: el.label,
                    states: el.states,
                    focused: el.focused,
                    enabled: el.enabled,
                    checked: el.checked,
                    intent: el.intent,
                    rect: el.rect.map(|r| FfiRect {
                        x: r[0],
                        y: r[1],
                        width: r[2],
                        height: r[3],
                    }),
                    live_region: el.live_region.as_u8(),
                    relations: el
                        .relations
                        .into_iter()
                        .map(|(kind, target)| FfiAxRelation {
                            kind: kind.as_u8(),
                            target: normalize_ax_node_id(target),
                        })
                        .collect(),
                    agent_actions: el
                        .agent_actions
                        .into_iter()
                        .map(|(name, description, risk)| FfiAxAgentAction {
                            name,
                            description,
                            risk: risk.as_u8(),
                        })
                        .collect(),
                })
                .collect());
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = &surface;
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::AccessibilityFocus { reply } => {
            #[cfg(target_os = "ios")]
            let res = Ok(surface.accessibility_focus().map(normalize_ax_node_id));
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = &surface;
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::PushSemanticAction {
            node_id,
            action,
            reply,
        } => {
            #[cfg(target_os = "ios")]
            let res = {
                let ak_id = normalize_ax_node_id(node_id);
                let rt_action = match action {
                    FfiAxAction::Press => forma_runtime::AxAction::Press,
                    FfiAxAction::Focus => forma_runtime::AxAction::Focus,
                    FfiAxAction::ScrollBy { dx, dy } => forma_runtime::AxAction::ScrollBy { dx, dy },
                    FfiAxAction::SetValue { value } => forma_runtime::AxAction::SetValue(value),
                };
                surface.push_semantic_action(ak_id, rt_action);
                Ok(())
            };
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = (node_id, action, &surface);
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::TakeSemanticActions { reply } => {
            #[cfg(target_os = "ios")]
            let res = Ok(surface
                .take_semantic_actions()
                .into_iter()
                .map(|(node, action)| {
                    let ak_id = (u64::from(node.index) << 32) | u64::from(node.generation);
                    let ffi_action = match action {
                        forma_runtime::AxAction::Press => FfiAxAction::Press,
                        forma_runtime::AxAction::Focus => FfiAxAction::Focus,
                        forma_runtime::AxAction::ScrollBy { dx, dy } => {
                            FfiAxAction::ScrollBy { dx, dy }
                        }
                        forma_runtime::AxAction::SetValue(value) => FfiAxAction::SetValue { value },
                    };
                    FfiIosSemanticAction {
                        node_id: normalize_ax_node_id(ak_id),
                        action: ffi_action,
                    }
                })
                .collect());
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = &surface;
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::PushTouchBegan {
            window_id,
            x,
            y,
            reply,
        } => {
            let res = validate_finite_touch(x, y).and_then(|()| {
                #[cfg(target_os = "ios")]
                {
                    surface.push_touch_began(WindowId(window_id), x, y);
                    Ok(())
                }
                #[cfg(not(target_os = "ios"))]
                {
                    let _ = window_id;
                    Err(ios_capability_denied())
                }
            });
            let _ = reply.send(res);
        }
        IosSurfaceCmd::PushTouchMoved {
            window_id,
            x,
            y,
            reply,
        } => {
            let res = validate_finite_touch(x, y).and_then(|()| {
                #[cfg(target_os = "ios")]
                {
                    surface.push_touch_moved(WindowId(window_id), x, y);
                    Ok(())
                }
                #[cfg(not(target_os = "ios"))]
                {
                    let _ = window_id;
                    Err(ios_capability_denied())
                }
            });
            let _ = reply.send(res);
        }
        IosSurfaceCmd::PushTouchEnded {
            window_id,
            x,
            y,
            reply,
        } => {
            let res = validate_finite_touch(x, y).and_then(|()| {
                #[cfg(target_os = "ios")]
                {
                    surface.push_touch_ended(WindowId(window_id), x, y);
                    Ok(())
                }
                #[cfg(not(target_os = "ios"))]
                {
                    let _ = window_id;
                    Err(ios_capability_denied())
                }
            });
            let _ = reply.send(res);
        }
        IosSurfaceCmd::PushTextInput {
            window_id,
            text,
            reply,
        } => {
            #[cfg(target_os = "ios")]
            let res = {
                surface.push_text_input(WindowId(window_id), &text);
                Ok(())
            };
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = (window_id, text);
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::Resize {
            width,
            height,
            reply,
        } => {
            #[cfg(target_os = "ios")]
            let res = {
                surface.resize(width, height);
                Ok(())
            };
            #[cfg(not(target_os = "ios"))]
            let res = {
                let _ = (width, height);
                Err(ios_capability_denied())
            };
            let _ = reply.send(res);
        }
        IosSurfaceCmd::Shutdown => return false,
    }
    true
}

/// UniFFI facade isolating `forma_platform::ios::IosSurface` on a dedicated worker thread.
#[derive(uniffi::Object)]
pub struct FormaIosSurfaceBridge {
    tx: Mutex<Option<SyncSender<IosSurfaceCmd>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[uniffi::export]
impl FormaIosSurfaceBridge {
    /// Construct a new isolated `IosSurface` bridge.
    #[uniffi::constructor]
    pub fn new() -> Result<Self, FormaFfiError> {
        let (tx, rx) = mpsc::sync_channel::<IosSurfaceCmd>(32);
        let handle = thread::Builder::new()
            .name("forma-uniffi-ios-surface".into())
            .spawn(move || {
                let mut surface = IosSurface::new();
                while let Ok(cmd) = rx.recv() {
                    if !handle_cmd(&mut surface, cmd) {
                        break;
                    }
                }
            })
            .map_err(|e| FormaFfiError::Internal {
                message: format!("failed to spawn iOS surface thread: {e}"),
            })?;
        Ok(Self {
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(handle)),
        })
    }

    /// Whether real iOS surface operations are supported on the current target OS.
    pub fn platform_supported(&self) -> Result<bool, FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::PlatformSupported { reply })
    }

    /// Return `PlatformCapabilities::bits()` reported by `IosSurface`.
    pub fn capabilities_bits(&self) -> Result<u32, FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::CapabilitiesBits { reply })
    }

    /// Return whether `window_id` is currently open on `IosSurface`.
    pub fn is_open(&self, window_id: u64) -> Result<bool, FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::IsOpen { window_id, reply })
    }

    /// Query safe-area insets from `IosSurface` (`CapabilityDenied` on non-iOS).
    pub fn safe_area(&self) -> Result<FfiEdgeInsets, FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::SafeArea { reply })
    }

    /// Update safe-area insets on `IosSurface` (`CapabilityDenied` on non-iOS).
    pub fn set_safe_area(&self, insets: FfiEdgeInsets) -> Result<(), FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::SetSafeArea { insets, reply })
    }

    /// Apply an AccessKit v3 update payload (`CapabilityDenied` on non-iOS).
    pub fn apply_accesskit(&self, bytes: Vec<u8>) -> Result<(), FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::ApplyAccessKit { bytes, reply })
    }

    /// Return VoiceOver elements normalized to `(generation << 32) | index`.
    pub fn accessibility_elements(&self) -> Result<Vec<FfiIosAxElement>, FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::AccessibilityElements { reply })
    }

    /// Return the focused accessibility node ID normalized to `(generation << 32) | index`.
    pub fn accessibility_focus(&self) -> Result<Option<u64>, FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::AccessibilityFocus { reply })
    }

    /// Queue a reverse semantic action using UniFFI `(generation << 32) | index` node ID order.
    pub fn push_semantic_action(
        &self,
        node_id: u64,
        action: FfiAxAction,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::PushSemanticAction {
            node_id,
            action,
            reply,
        })
    }

    /// Drain validated reverse semantic actions normalized to UniFFI `(generation << 32) | index`.
    pub fn take_semantic_actions(&self) -> Result<Vec<FfiIosSemanticAction>, FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::TakeSemanticActions { reply })
    }

    /// Forward touch-began coordinates (`InvalidInput` for non-finite coords before OS gate).
    pub fn push_touch_began(&self, window_id: u64, x: f32, y: f32) -> Result<(), FormaFfiError> {
        validate_finite_touch(x, y)?;
        self.call(|reply| IosSurfaceCmd::PushTouchBegan {
            window_id,
            x,
            y,
            reply,
        })
    }

    /// Forward touch-moved coordinates (`InvalidInput` for non-finite coords before OS gate).
    pub fn push_touch_moved(&self, window_id: u64, x: f32, y: f32) -> Result<(), FormaFfiError> {
        validate_finite_touch(x, y)?;
        self.call(|reply| IosSurfaceCmd::PushTouchMoved {
            window_id,
            x,
            y,
            reply,
        })
    }

    /// Forward touch-ended coordinates (`InvalidInput` for non-finite coords before OS gate).
    pub fn push_touch_ended(&self, window_id: u64, x: f32, y: f32) -> Result<(), FormaFfiError> {
        validate_finite_touch(x, y)?;
        self.call(|reply| IosSurfaceCmd::PushTouchEnded {
            window_id,
            x,
            y,
            reply,
        })
    }

    /// Forward committed text input (`CapabilityDenied` on non-iOS).
    pub fn push_text_input(&self, window_id: u64, text: String) -> Result<(), FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::PushTextInput {
            window_id,
            text,
            reply,
        })
    }

    /// Notify `IosSurface` of a viewport resize (`CapabilityDenied` on non-iOS).
    pub fn resize(&self, width: u32, height: u32) -> Result<(), FormaFfiError> {
        self.call(|reply| IosSurfaceCmd::Resize {
            width,
            height,
            reply,
        })
    }
}

impl FormaIosSurfaceBridge {
    fn call<T>(
        &self,
        make_cmd: impl FnOnce(Reply<T>) -> IosSurfaceCmd,
    ) -> Result<T, FormaFfiError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel::<Result<T, FormaFfiError>>(1);
        let guard = self.tx.lock().map_err(|_| FormaFfiError::Internal {
            message: "iOS surface channel mutex poisoned".into(),
        })?;
        let tx = guard.as_ref().ok_or(FormaFfiError::SessionClosed)?;
        tx.send(make_cmd(reply_tx))
            .map_err(|_| FormaFfiError::SessionClosed)?;
        drop(guard);
        reply_rx.recv().map_err(|_| FormaFfiError::SessionClosed)?
    }
}

impl Drop for FormaIosSurfaceBridge {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.tx.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(IosSurfaceCmd::Shutdown);
        }
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use forma_kernel::NodeId;

    use crate::types::pack_node_id;

    use super::*;

    #[test]
    fn ios_bridge_normalize_ax_node_id_swaps_non_zero_generation() {
        let node = NodeId {
            index: 7,
            generation: 3,
        };
        let accesskit_packed = (u64::from(node.index) << 32) | u64::from(node.generation);
        let uniffi_packed = pack_node_id(node);
        assert_eq!(normalize_ax_node_id(accesskit_packed), uniffi_packed);
        // Double swap is an involution (used on incoming push_semantic_action & outgoing relations/actions).
        assert_eq!(normalize_ax_node_id(uniffi_packed), accesskit_packed);
    }

    #[test]
    fn ios_bridge_rejects_non_finite_touch_before_os_gate() {
        let bridge = FormaIosSurfaceBridge::new().unwrap();
        for (x, y) in [
            (f32::NAN, 1.0),
            (1.0, f32::INFINITY),
            (f32::NEG_INFINITY, 0.0),
        ] {
            assert!(matches!(
                bridge.push_touch_began(1, x, y),
                Err(FormaFfiError::InvalidInput { .. })
            ));
            assert!(matches!(
                bridge.push_touch_moved(1, x, y),
                Err(FormaFfiError::InvalidInput { .. })
            ));
            assert!(matches!(
                bridge.push_touch_ended(1, x, y),
                Err(FormaFfiError::InvalidInput { .. })
            ));
        }
    }
}
