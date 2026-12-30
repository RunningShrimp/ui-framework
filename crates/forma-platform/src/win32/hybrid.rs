//! Windows `ICoreWebView2` / DirectComposition hybrid native view host (`SPEC-V4-06-R1`, `PENDING-HARDWARE-WIN32-WEBVIEW2`).
//!
//! Geometry resolution compiles and tests on every non-`wasm32` target. Lazy `LoadLibraryW` loading
//! of `WebView2Loader.dll` and `dcomp.dll` plus `#[repr(C)]` COM vtables live strictly inside
//! `win32/ffi.rs` (`#[cfg(windows)]`).

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

const EXT: &str = "hybrid.win32";

/// Resolved Win32 HWND / DirectComposition visual geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct Win32HybridGeometry {
    /// Clipped host container rect (`ShowWindow(SW_HIDE)` when `hidden == true`).
    pub visible_rect: Rect,
    /// Unclipped child content offset inside the clipped container (`bounds - visible_rect`).
    pub content_offset: (f32, f32),
    /// Content width/height.
    pub content_size: (f32, f32),
    /// Clamped rounded-corner clip radius.
    pub clip_radius: f32,
    /// Z-order for DirectComposition visual insertion.
    pub z_order: i32,
    /// Whether the native window/visual should be hidden (`SW_HIDE`).
    pub hidden: bool,
}

/// Resolve [`NativeViewSlot`] into Win32 container + content geometry.
#[must_use]
pub fn resolve_win32_hybrid_geometry(slot: &NativeViewSlot) -> Win32HybridGeometry {
    let resolved = resolve_native_geometry(slot);
    if resolved.hidden {
        return Win32HybridGeometry {
            visible_rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            content_offset: (0.0, 0.0),
            content_size: (0.0, 0.0),
            clip_radius: resolved.clip_radius,
            z_order: resolved.z_order,
            hidden: true,
        };
    }
    Win32HybridGeometry {
        visible_rect: resolved.visible_rect,
        content_offset: (
            resolved.bounds.x - resolved.visible_rect.x,
            resolved.bounds.y - resolved.visible_rect.y,
        ),
        content_size: (resolved.bounds.width, resolved.bounds.height),
        clip_radius: resolved.clip_radius,
        z_order: resolved.z_order,
        hidden: false,
    }
}

/// Windows `HybridSurfaceHost` backed by lazy-loaded `WebView2Loader.dll` & `dcomp.dll`.
#[derive(Debug, Default)]
pub struct Win32HybridSurfaceHost {
    #[cfg(windows)]
    views: std::collections::BTreeMap<NativeViewId, super::ffi::Win32HybridView>,
}

impl Win32HybridSurfaceHost {
    /// Construct a Win32 hybrid host.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether both `WebView2Loader.dll` and `dcomp.dll` are loadable at runtime.
    #[must_use]
    pub fn runtime_available(&self) -> bool {
        #[cfg(windows)]
        {
            super::ffi::win32_hybrid_runtime_available()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

impl HybridSurfaceHost for Win32HybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(windows)]
        {
            let geom = resolve_win32_hybrid_geometry(slot);
            let view = super::ffi::win32_hybrid_mount(&geom)?;
            self.views.insert(slot.view_id, view);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err(capability_denied(
                EXT,
                "Win32 WebView2/DirectComposition unavailable on this target",
            ))
        }
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(windows)]
        {
            let geom = resolve_win32_hybrid_geometry(slot);
            let Some(view) = self.views.get_mut(&slot.view_id) else {
                return Err(FormaError::StaleNode);
            };
            super::ffi::win32_hybrid_sync(view, &geom)
        }
        #[cfg(not(windows))]
        {
            Err(capability_denied(
                EXT,
                "Win32 WebView2/DirectComposition unavailable on this target",
            ))
        }
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        #[cfg(windows)]
        {
            if self.views.remove(&view_id).is_none() {
                return Err(FormaError::StaleNode);
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err(FormaError::StaleNode)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn win32_hybrid_geometry_and_missing_dll_returns_capability_denied() {
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 1,
                generation: 1,
            },
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width: 300.0,
                height: 200.0,
            },
            clip_radius: 12.0,
            clip_rect: Some(Rect {
                x: 10.0,
                y: 50.0,
                width: 300.0,
                height: 160.0,
            }),
            z_order: 3,
            occluding_rects: Vec::new(),
        };
        let geom = resolve_win32_hybrid_geometry(&slot);
        assert!(!geom.hidden);
        assert_eq!(geom.visible_rect.y, 50.0);
        assert_eq!(geom.content_offset, (0.0, -40.0));
        assert_eq!(geom.content_size, (300.0, 200.0));

        let hidden_slot = NativeViewSlot {
            clip_rect: Some(Rect {
                x: 900.0,
                y: 900.0,
                width: 20.0,
                height: 20.0,
            }),
            ..slot.clone()
        };
        assert!(resolve_win32_hybrid_geometry(&hidden_slot).hidden);

        let mut host = Win32HybridSurfaceHost::new();
        if !host.runtime_available() {
            assert!(matches!(
                host.mount(&slot),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
    }
}
