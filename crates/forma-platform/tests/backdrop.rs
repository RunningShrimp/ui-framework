#![allow(clippy::unwrap_used, clippy::expect_used)]
//! E-M12j 合成器背景行为测试(harness=false:测试以普通 `main` 在**主线程**顺序执行,
//! 满足 AppKit 的主线程约束;`cargo test` 默认的每测试一线程会触发 AppKit 异常)。

#[cfg(target_os = "macos")]
mod imp {
    use forma_kernel::{NativeBackdrop, Rect};
    use forma_platform::macos::MacSurface;
    use forma_runtime::{Surface, WindowSpec};
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSVisualEffectMaterial;

    fn open_window(surface: &mut MacSurface, title: &str) -> forma_runtime::WindowId {
        surface
            .open(&WindowSpec {
                title: String::from(title),
                width: 320,
                height: 240,
                scale_factor: 1.0,
            })
            .expect("open window")
    }

    fn acrylic_backdrop_installs_effect_view() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);
        let id = open_window(&mut surface, "bd");
        let ok = surface.apply_backdrop(
            Rect {
                x: 8.0,
                y: 8.0,
                width: 100.0,
                height: 40.0,
            },
            12.0,
            NativeBackdrop::Acrylic,
        );
        assert!(ok);
        let w = surface.window_state(id).expect("window state");
        let effect = w.effect.as_ref().expect("effect view installed");
        assert_eq!(
            effect.material(),
            NSVisualEffectMaterial::UnderWindowBackground
        );
        let f = effect.frame();
        assert!((f.origin.x - 8.0).abs() < 0.01);
        assert!((f.origin.y - (240.0 - 8.0 - 40.0)).abs() < 0.01);
        assert!((f.size.width - 100.0).abs() < 0.01);
        surface.close(id).expect("close");
    }

    fn none_backdrop_removes_effect_view() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);
        let id = open_window(&mut surface, "bd-none");
        assert!(surface.apply_backdrop(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 50.0,
                height: 20.0
            },
            8.0,
            NativeBackdrop::Acrylic,
        ));
        assert!(surface.apply_backdrop(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 50.0,
                height: 20.0
            },
            8.0,
            NativeBackdrop::None,
        ));
        assert!(
            surface
                .window_state(id)
                .expect("window state")
                .effect
                .is_none()
        );
        surface.close(id).expect("close");
    }

    fn macos_backdrop_resize() {
        use objc2_app_kit::NSAutoresizingMaskOptions;
        use objc2_foundation::NSSize;

        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);
        let id = open_window(&mut surface, "bd-resize");
        assert!(surface.apply_backdrop(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 240.0,
            },
            0.0,
            NativeBackdrop::Mica,
        ));
        {
            let w = surface.window_state(id).expect("window state");
            w.window.setContentSize(NSSize::new(500.0, 400.0));
        }
        let _ = surface.poll();
        let w = surface.window_state(id).expect("window state");
        let effect = w.effect.as_ref().expect("effect view installed");
        let mask = effect.autoresizingMask();
        assert!(mask.contains(NSAutoresizingMaskOptions::ViewWidthSizable));
        assert!(mask.contains(NSAutoresizingMaskOptions::ViewHeightSizable));
        let f = effect.frame();
        assert!(
            (f.size.width - 500.0).abs() < 0.5 && (f.size.height - 400.0).abs() < 0.5,
            "expected effect frame (500, 400), got ({}, {})",
            f.size.width,
            f.size.height
        );
        // Sub-region backdrop must NOT autoresizing-stretch when window resizes.
        assert!(surface.apply_backdrop(
            Rect {
                x: 12.0,
                y: 16.0,
                width: 120.0,
                height: 60.0,
            },
            0.0,
            NativeBackdrop::Acrylic,
        ));
        {
            let w = surface.window_state(id).expect("window state");
            let sub_effect = w.effect.as_ref().expect("sub-region effect installed");
            assert_eq!(
                sub_effect.autoresizingMask(),
                NSAutoresizingMaskOptions::ViewNotSizable
            );
            w.window.setContentSize(NSSize::new(640.0, 480.0));
        }
        let _ = surface.poll();
        let w = surface.window_state(id).expect("window state");
        let sub_f = w.effect.as_ref().expect("sub-region effect").frame();
        assert!(
            (sub_f.size.width - 120.0).abs() < 0.5 && (sub_f.size.height - 60.0).abs() < 0.5,
            "sub-region effect must preserve size (120, 60), got ({}, {})",
            sub_f.size.width,
            sub_f.size.height
        );
        surface.close(id).expect("close");
    }

    fn macos_fresh_subregion_backdrop_preserves_size_on_resize() {
        use objc2_app_kit::NSAutoresizingMaskOptions;
        use objc2_foundation::NSSize;

        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);
        let id = open_window(&mut surface, "bd-fresh-sub");
        assert!(surface.apply_backdrop(
            Rect {
                x: 12.0,
                y: 16.0,
                width: 120.0,
                height: 60.0,
            },
            0.0,
            NativeBackdrop::Acrylic,
        ));
        {
            let w = surface.window_state(id).expect("window state");
            let sub_effect = w.effect.as_ref().expect("fresh sub-region effect");
            assert_eq!(
                sub_effect.autoresizingMask(),
                NSAutoresizingMaskOptions::ViewNotSizable
            );
            w.window.setContentSize(NSSize::new(640.0, 480.0));
        }
        let _ = surface.poll();
        let w = surface.window_state(id).expect("window state");
        let sub_f = w.effect.as_ref().expect("sub-region effect").frame();
        assert!(
            (sub_f.size.width - 120.0).abs() < 0.5 && (sub_f.size.height - 60.0).abs() < 0.5,
            "fresh sub-region effect must preserve size (120, 60), got ({}, {})",
            sub_f.size.width,
            sub_f.size.height
        );
        surface.close(id).expect("close");
    }

    pub fn run() {
        acrylic_backdrop_installs_effect_view();
        none_backdrop_removes_effect_view();
        macos_backdrop_resize();
        macos_fresh_subregion_backdrop_preserves_size_on_resize();
        println!("backdrop tests: 4/4 passed");
    }
}

fn main() {
    // 该集成测试依赖 AppKit,只在 macOS 目标下编译执行;其他目标空跑。
    #[cfg(target_os = "macos")]
    imp::run();
}
