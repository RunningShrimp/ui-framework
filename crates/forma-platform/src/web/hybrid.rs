//! Web DOM nested-clip hybrid native view overlay (`SPEC-V4-06-R1`).
//!
//! Uses a two-`<div>` nested clip structure so partial scroll clipping keeps a flat clipped edge
//! while preserving exact rounded corners on unclipped corners (avoiding `clip-path: inset(...) round ...`,
//! which incorrectly rounds the clipped edge). Zero `unsafe`; inherits `#![deny(missing_docs)]`.

#[cfg(any(target_arch = "wasm32", test))]
use forma_kernel::NativeViewId;
use forma_kernel::NativeViewSlot;
#[cfg(target_arch = "wasm32")]
use forma_kernel::{FormaError, HybridSurfaceHost, validate_native_view_slot};

use crate::hybrid::resolve_native_geometry;

/// Inline CSS properties for one `pointer-events: auto` UI occlusion shield `<div>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebShieldCss {
    /// Complete inline `style` declaration relative to the outer clip container.
    pub style: String,
}

/// Complete two-`<div>` nested overlay CSS specification for a [`NativeViewSlot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebOverlayLayout {
    /// Outer clip container `<div>` inline CSS (`overflow: hidden` at `visible_rect`, never `clip-path: ... round ...`).
    pub outer_style: String,
    /// Inner content `<div>` inline CSS positioned at `bounds - visible_rect` with `border-radius`.
    pub inner_style: String,
    /// Occluding UI shield `<div>` inline CSS blocks positioned relative to `visible_rect`.
    pub shields: Vec<WebShieldCss>,
    /// Whether the outer container is hidden (`display: none`).
    pub hidden: bool,
}

/// Format a [`NativeViewSlot`] into deterministic nested outer/inner DOM overlay CSS + occlusion shields.
#[must_use]
pub fn format_overlay_layout(slot: &NativeViewSlot) -> WebOverlayLayout {
    let resolved = resolve_native_geometry(slot);
    if resolved.hidden {
        return WebOverlayLayout {
            outer_style: format!(
                "position: absolute; display: none; overflow: hidden; z-index: {};",
                resolved.z_order
            ),
            inner_style: String::from(
                "position: absolute; left: 0px; top: 0px; width: 0px; height: 0px;",
            ),
            shields: Vec::new(),
            hidden: true,
        };
    }
    let outer_style = format!(
        "position: absolute; left: {}px; top: {}px; width: {}px; height: {}px; overflow: hidden; z-index: {}; pointer-events: none;",
        resolved.visible_rect.x,
        resolved.visible_rect.y,
        resolved.visible_rect.width,
        resolved.visible_rect.height,
        resolved.z_order
    );
    let inner_left = resolved.bounds.x - resolved.visible_rect.x;
    let inner_top = resolved.bounds.y - resolved.visible_rect.y;
    let inner_style = format!(
        "position: absolute; left: {inner_left}px; top: {inner_top}px; width: {}px; height: {}px; border-radius: {}px; overflow: hidden; pointer-events: auto;",
        resolved.bounds.width, resolved.bounds.height, resolved.clip_radius
    );
    let shields = resolved
        .occluding_rects
        .iter()
        .map(|occ| WebShieldCss {
            style: format!(
                "position: absolute; left: {}px; top: {}px; width: {}px; height: {}px; pointer-events: auto;",
                occ.x - resolved.visible_rect.x,
                occ.y - resolved.visible_rect.y,
                occ.width,
                occ.height
            ),
        })
        .collect();
    WebOverlayLayout {
        outer_style,
        inner_style,
        shields,
        hidden: false,
    }
}

/// Live Web DOM `HybridSurfaceHost` using existing `web-sys` element APIs (`#[cfg(target_arch = "wasm32")]`).
#[cfg(target_arch = "wasm32")]
pub struct WebHybridSurfaceHost {
    document: web_sys::Document,
    host_root: web_sys::Element,
    mounted: std::collections::BTreeMap<NativeViewId, MountedWebOverlay>,
}

#[cfg(target_arch = "wasm32")]
struct MountedWebOverlay {
    outer: web_sys::Element,
    inner: web_sys::Element,
    shields: Vec<web_sys::Element>,
}

#[cfg(target_arch = "wasm32")]
impl Drop for MountedWebOverlay {
    fn drop(&mut self) {
        self.outer.remove();
    }
}

#[cfg(target_arch = "wasm32")]
fn dom_err(message: &str) -> FormaError {
    FormaError::Platform {
        code: 0,
        message: String::from(message),
    }
}

#[cfg(target_arch = "wasm32")]
impl WebHybridSurfaceHost {
    /// Construct a Web DOM hybrid overlay host mounted inside `host_root`.
    #[must_use]
    pub fn new(document: web_sys::Document, host_root: web_sys::Element) -> Self {
        Self {
            document,
            host_root,
            mounted: std::collections::BTreeMap::new(),
        }
    }

    /// Return owned handles to the live occlusion shield `<div>` elements for `view_id`
    /// so the host runtime can attach pointer/click listeners routing back to UI dispatch.
    #[must_use]
    pub fn shield_elements(&self, view_id: NativeViewId) -> Option<Vec<web_sys::Element>> {
        self.mounted
            .get(&view_id)
            .map(|entry| entry.shields.clone())
    }

    fn apply_layout(
        &self,
        entry: &mut MountedWebOverlay,
        slot: &NativeViewSlot,
    ) -> Result<(), FormaError> {
        let layout = format_overlay_layout(slot);
        entry
            .outer
            .set_attribute("style", &layout.outer_style)
            .map_err(|_| dom_err("failed to set outer hybrid overlay style"))?;
        entry
            .inner
            .set_attribute("style", &layout.inner_style)
            .map_err(|_| dom_err("failed to set inner hybrid overlay style"))?;
        for old in entry.shields.drain(..) {
            old.remove();
        }
        for shield_css in layout.shields {
            let shield = self
                .document
                .create_element("div")
                .map_err(|_| dom_err("failed to create occlusion shield div"))?;
            shield
                .set_attribute("data-forma-occluder", "1")
                .map_err(|_| dom_err("failed to mark occlusion shield div"))?;
            shield
                .set_attribute("style", &shield_css.style)
                .map_err(|_| dom_err("failed to style occlusion shield div"))?;
            entry
                .outer
                .append_child(&shield)
                .map_err(|_| dom_err("failed to append occlusion shield div"))?;
            entry.shields.push(shield);
        }
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
impl HybridSurfaceHost for WebHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        let outer = self
            .document
            .create_element("div")
            .map_err(|_| dom_err("failed to create outer hybrid div"))?;
        let inner = self
            .document
            .create_element("div")
            .map_err(|_| dom_err("failed to create inner hybrid div"))?;
        outer
            .append_child(&inner)
            .map_err(|_| dom_err("failed to nest inner hybrid div"))?;
        let mut entry = MountedWebOverlay {
            outer,
            inner,
            shields: Vec::new(),
        };
        self.apply_layout(&mut entry, slot)?;
        self.host_root
            .append_child(&entry.outer)
            .map_err(|_| dom_err("failed to mount outer hybrid div"))?;
        // Dropping the replaced `MountedWebOverlay` removes its previous outer DOM element.
        drop(self.mounted.insert(slot.view_id, entry));
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        let Some(mut entry) = self.mounted.remove(&slot.view_id) else {
            return Err(FormaError::StaleNode);
        };
        let res = self.apply_layout(&mut entry, slot);
        self.mounted.insert(slot.view_id, entry);
        res
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        let Some(entry) = self.mounted.remove(&view_id) else {
            return Err(FormaError::StaleNode);
        };
        // `MountedWebOverlay::drop` removes the outer DOM element and nested shields.
        drop(entry);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::Rect;

    use super::*;

    #[test]
    fn web_hybrid_overlay_css_nested_clip_and_shields() {
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 2,
                generation: 1,
            },
            rect: Rect {
                x: 20.0,
                y: 40.0,
                width: 200.0,
                height: 120.0,
            },
            clip_radius: 12.0,
            clip_rect: Some(Rect {
                x: 20.0,
                y: 80.0,
                width: 200.0,
                height: 80.0,
            }),
            z_order: 5,
            occluding_rects: vec![Rect {
                x: 60.0,
                y: 100.0,
                width: 50.0,
                height: 30.0,
            }],
        };
        let layout = format_overlay_layout(&slot);
        assert!(!layout.hidden);
        assert!(layout.outer_style.contains("overflow: hidden"));
        assert!(layout.outer_style.contains("top: 80px"));
        assert!(layout.outer_style.contains("height: 80px"));
        assert!(!layout.outer_style.contains("clip-path"));
        assert!(layout.inner_style.contains("top: -40px"));
        assert!(layout.inner_style.contains("height: 120px"));
        assert!(layout.inner_style.contains("border-radius: 12px"));
        assert_eq!(layout.shields.len(), 1);
        assert!(layout.shields[0].style.contains("left: 40px"));
        assert!(layout.shields[0].style.contains("top: 20px"));
        assert!(layout.shields[0].style.contains("pointer-events: auto"));

        let hidden = NativeViewSlot {
            clip_rect: Some(Rect {
                x: 500.0,
                y: 500.0,
                width: 20.0,
                height: 20.0,
            }),
            ..slot
        };
        let hidden_layout = format_overlay_layout(&hidden);
        assert!(hidden_layout.hidden);
        assert!(hidden_layout.outer_style.contains("display: none"));
        assert!(hidden_layout.shields.is_empty());
    }
}
