//! Platform-agnostic hybrid native view geometry, RAII drop-cleanup handle, and registry (`SPEC-V4-06-R1`).
//!
//! Shared across all 8 platform / 9 concrete `HybridSurfaceHost` adapters (`ADR-017`).
//! Zero `unsafe`, zero OS dependencies; compiles on all targets including `wasm32`.

use std::sync::{Arc, Mutex, PoisonError};

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewArena, NativeViewId, NativeViewSlot, Rect,
    validate_native_view_slot,
};

/// Pack a generational [`NativeViewId`] into a flat `u64` (`index << 32 | generation`).
#[must_use]
pub const fn pack_native_view_id(view_id: NativeViewId) -> u64 {
    ((view_id.index as u64) << 32) | (view_id.generation as u64)
}

/// Resolved platform-agnostic geometry produced from a [`NativeViewSlot`].
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedNativeGeometry {
    /// Original unclipped slot bounds in top-left logical/device coordinates.
    pub bounds: Rect,
    /// Effective intersection `rect ∩ clip_rect` (or zero-area rect when `hidden == true`).
    pub visible_rect: Rect,
    /// Clamped uniform corner radius `[0, 0.5 * min(bounds.width, bounds.height)]`.
    pub clip_radius: f32,
    /// Layer stacking order.
    pub z_order: i32,
    /// `true` when `rect` is zero-area/invalid or completely disjoint from `clip_rect` (scrolled off).
    pub hidden: bool,
    /// Validated occluding UI rects clipped to `visible_rect`.
    pub occluding_rects: Vec<Rect>,
}

const ZERO_RECT: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 0.0,
    height: 0.0,
};

fn is_positive_finite_rect(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width > 0.0
        && rect.height > 0.0
}

/// Pure geometry resolver shared by all 9 platform hosts (`ADR-017`).
#[must_use]
pub fn resolve_native_geometry(slot: &NativeViewSlot) -> ResolvedNativeGeometry {
    let max_r = if is_positive_finite_rect(slot.rect) {
        0.5 * slot.rect.width.min(slot.rect.height)
    } else {
        0.0
    };
    let clip_radius = if slot.clip_radius.is_finite() && slot.clip_radius > 0.0 {
        slot.clip_radius.min(max_r)
    } else {
        0.0
    };
    if !is_positive_finite_rect(slot.rect) {
        return ResolvedNativeGeometry {
            bounds: slot.rect,
            visible_rect: ZERO_RECT,
            clip_radius,
            z_order: slot.z_order,
            hidden: true,
            occluding_rects: Vec::new(),
        };
    }
    let visible = match slot.clip_rect {
        Some(clip) => {
            if !is_positive_finite_rect(clip) {
                return ResolvedNativeGeometry {
                    bounds: slot.rect,
                    visible_rect: ZERO_RECT,
                    clip_radius,
                    z_order: slot.z_order,
                    hidden: true,
                    occluding_rects: Vec::new(),
                };
            }
            match slot.rect.intersect(clip) {
                Some(inter) if is_positive_finite_rect(inter) => inter,
                _ => {
                    return ResolvedNativeGeometry {
                        bounds: slot.rect,
                        visible_rect: ZERO_RECT,
                        clip_radius,
                        z_order: slot.z_order,
                        hidden: true,
                        occluding_rects: Vec::new(),
                    };
                }
            }
        }
        None => slot.rect,
    };
    let occluding_rects = slot
        .occluding_rects
        .iter()
        .filter_map(|occ| {
            if !is_positive_finite_rect(*occ) {
                return None;
            }
            occ.intersect(visible)
                .filter(|r| is_positive_finite_rect(*r))
        })
        .collect();
    ResolvedNativeGeometry {
        bounds: slot.rect,
        visible_rect: visible,
        clip_radius,
        z_order: slot.z_order,
        hidden: false,
        occluding_rects,
    }
}

/// RAII handle guaranteeing deterministic unmount cleanup on drop (mirrors [`crate::TrayHandle`]).
#[derive(Debug)]
pub struct NativeViewHandle {
    id: NativeViewId,
    unmounted: bool,
    pending_unmount: Option<Arc<Mutex<Vec<NativeViewId>>>>,
}

impl NativeViewHandle {
    /// Stable generational native view handle.
    #[must_use]
    pub const fn id(&self) -> NativeViewId {
        self.id
    }

    /// Mark explicitly unmounted after [`HybridSurfaceHost::unmount`] succeeds so `Drop` skips enqueue.
    pub fn mark_unmounted(&mut self) {
        self.unmounted = true;
        self.pending_unmount = None;
    }
}

impl Drop for NativeViewHandle {
    fn drop(&mut self) {
        if !self.unmounted
            && let Some(queue) = self.pending_unmount.take()
            && let Ok(mut guard) = queue.lock()
        {
            guard.push(self.id);
        }
    }
}

/// Owner-thread registry combining [`NativeViewArena`] + deferred unmount queue.
#[derive(Debug, Default)]
pub struct NativeViewRegistry {
    arena: NativeViewArena,
    slots: Vec<NativeViewSlot>,
    pending_unmount: Arc<Mutex<Vec<NativeViewId>>>,
}

impl NativeViewRegistry {
    /// Create an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocate a fresh [`NativeViewId`] wrapped in a drop-safe [`NativeViewHandle`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the arena index space is exhausted.
    pub fn allocate_handle(&mut self) -> Result<NativeViewHandle, FormaError> {
        let id = self.arena.allocate()?;
        Ok(NativeViewHandle {
            id,
            unmounted: false,
            pending_unmount: Some(Arc::clone(&self.pending_unmount)),
        })
    }

    /// Check whether `id` is currently live.
    #[must_use]
    pub fn is_live(&self, id: NativeViewId) -> bool {
        self.arena.is_live(id)
    }

    /// Drain all handles dropped without explicit teardown and unmount them from `host`.
    ///
    /// Only releases the slot and arena ID when `host.unmount(id)` returns `Ok(())` or
    /// `Err(FormaError::StaleNode)`. Any other error (e.g. `CapabilityDenied` or `Platform`)
    /// retains the slot, keeps the ID live, and re-queues it for a subsequent retry.
    ///
    /// Returns the count of newly unmounted live IDs.
    pub fn drain_pending_unmounts(&mut self, host: &mut impl HybridSurfaceHost) -> usize {
        let drained: Vec<NativeViewId> = {
            let mut guard = self
                .pending_unmount
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.drain(..).collect()
        };
        let mut retry = Vec::new();
        let mut unmounted = 0usize;
        for id in drained {
            match host.unmount(id) {
                Ok(()) | Err(FormaError::StaleNode) => {
                    self.slots.retain(|slot| slot.view_id != id);
                    if self.arena.release(id).is_ok() {
                        unmounted += 1;
                    }
                }
                Err(_) => {
                    retry.push(id);
                }
            }
        }
        if !retry.is_empty() {
            let mut guard = self
                .pending_unmount
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.extend(retry);
        }
        unmounted
    }

    /// Validate and insert/update `slot` (rejects stale or unknown IDs with [`FormaError::StaleNode`]).
    ///
    /// # Errors
    /// Returns [`FormaError::StaleNode`] if `slot.view_id` is not live, or
    /// [`FormaError::InvalidOperation`] for invalid geometry/limits.
    pub fn upsert_slot(&mut self, slot: NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(&slot)?;
        if !self.arena.is_live(slot.view_id) {
            return Err(FormaError::StaleNode);
        }
        if let Some(existing) = self.slots.iter_mut().find(|s| s.view_id == slot.view_id) {
            *existing = slot;
        } else {
            self.slots.push(slot);
        }
        Ok(())
    }

    /// Owned Z-order-sorted snapshot `(z_order, insertion_order)` ascending for compositor stacking.
    #[must_use]
    pub fn sorted_slots(&self) -> Vec<NativeViewSlot> {
        let mut indexed: Vec<(usize, &NativeViewSlot)> = self.slots.iter().enumerate().collect();
        indexed.sort_by_key(|(idx, slot)| (slot.z_order, *idx));
        indexed.into_iter().map(|(_, slot)| slot.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    struct RecordingHost {
        live: Vec<NativeViewId>,
        unmounted: Vec<NativeViewId>,
    }

    impl HybridSurfaceHost for RecordingHost {
        fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
            validate_native_view_slot(slot)?;
            self.live.push(slot.view_id);
            Ok(())
        }

        fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
            validate_native_view_slot(slot)?;
            if !self.live.contains(&slot.view_id) {
                return Err(FormaError::StaleNode);
            }
            Ok(())
        }

        fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
            let Some(pos) = self.live.iter().position(|&id| id == view_id) else {
                return Err(FormaError::StaleNode);
            };
            self.live.remove(pos);
            self.unmounted.push(view_id);
            Ok(())
        }
    }

    #[test]
    fn native_view_stale_generation_rejected_and_drop_unmounts() {
        let mut registry = NativeViewRegistry::new();
        let mut host = RecordingHost {
            live: Vec::new(),
            unmounted: Vec::new(),
        };

        let handle = registry.allocate_handle().unwrap();
        let old_id = handle.id();
        let slot = NativeViewSlot {
            view_id: old_id,
            rect: Rect {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 80.0,
            },
            clip_radius: 12.0,
            clip_rect: Some(Rect {
                x: 10.0,
                y: 40.0,
                width: 100.0,
                height: 60.0,
            }),
            z_order: 2,
            occluding_rects: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 50.0,
                height: 50.0,
            }],
        };
        let resolved = resolve_native_geometry(&slot);
        assert!(!resolved.hidden);
        assert_eq!(resolved.visible_rect.y, 40.0);
        assert_eq!(resolved.occluding_rects.len(), 1);
        assert_eq!(resolved.occluding_rects[0].width, 40.0);

        registry.upsert_slot(slot.clone()).unwrap();
        host.mount(&slot).unwrap();
        drop(handle);

        assert_eq!(registry.drain_pending_unmounts(&mut host), 1);
        assert_eq!(host.unmounted, vec![old_id]);
        assert!(registry.sorted_slots().is_empty());
        assert!(!registry.is_live(old_id));
        // Re-draining is idempotent; stale sync/unmount return StaleNode.
        assert_eq!(registry.drain_pending_unmounts(&mut host), 0);
        assert!(matches!(
            registry.upsert_slot(slot.clone()),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(
            host.sync_geometry(&slot),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(host.unmount(old_id), Err(FormaError::StaleNode)));

        // Reallocated handle reuses index with generation 2; explicitly unmounted skips drop enqueue.
        let mut h2 = registry.allocate_handle().unwrap();
        assert_eq!(h2.id().index, old_id.index);
        assert_eq!(h2.id().generation, old_id.generation + 1);
        let slot2 = NativeViewSlot {
            view_id: h2.id(),
            ..slot
        };
        host.mount(&slot2).unwrap();
        host.unmount(h2.id()).unwrap();
        h2.mark_unmounted();
        drop(h2);
        assert_eq!(registry.drain_pending_unmounts(&mut host), 0);
    }

    struct FlakyUnmountHost {
        fail: bool,
        live: Vec<NativeViewId>,
    }

    impl HybridSurfaceHost for FlakyUnmountHost {
        fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
            self.live.push(slot.view_id);
            Ok(())
        }

        fn sync_geometry(&mut self, _slot: &NativeViewSlot) -> Result<(), FormaError> {
            Ok(())
        }

        fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
            if self.fail {
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("hybrid.test"),
                    reason: String::from("transient teardown failure"),
                });
            }
            self.live.retain(|&id| id != view_id);
            Ok(())
        }
    }

    #[test]
    fn drain_pending_unmounts_retains_slot_on_non_stale_error() {
        let mut registry = NativeViewRegistry::new();
        let mut host = FlakyUnmountHost {
            fail: true,
            live: Vec::new(),
        };
        let handle = registry.allocate_handle().unwrap();
        let id = handle.id();
        let slot = NativeViewSlot {
            view_id: id,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 64.0,
                height: 64.0,
            },
            clip_radius: 0.0,
            clip_rect: None,
            z_order: 0,
            occluding_rects: Vec::new(),
        };
        registry.upsert_slot(slot.clone()).unwrap();
        host.mount(&slot).unwrap();
        drop(handle);

        // Non-StaleNode unmount failure keeps slot and ID live and re-queued.
        assert_eq!(registry.drain_pending_unmounts(&mut host), 0);
        assert!(registry.is_live(id));
        assert_eq!(registry.sorted_slots().len(), 1);
        assert_eq!(host.live, vec![id]);

        // Once host recovers, next drain completes teardown and releases slot.
        host.fail = false;
        assert_eq!(registry.drain_pending_unmounts(&mut host), 1);
        assert!(!registry.is_live(id));
        assert!(registry.sorted_slots().is_empty());
        assert!(host.live.is_empty());
    }
}
