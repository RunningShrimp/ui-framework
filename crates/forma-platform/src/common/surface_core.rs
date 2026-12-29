//! 跨平台壳层共享的窗口表与事件队列簿记(零 `unsafe`)。
//!
//! 包装 [`BaseWindowTable<H>`] 与待投递的 [`ShellEvent`] / [`NativeEvent`] 队列,
//! 统一取代 `win32`/`linux`/`android`/`ios`/`harmonyos` 中重复的窗口状态操作。

#[cfg_attr(
    not(any(
        windows,
        target_os = "android",
        target_os = "ios",
        all(target_os = "linux", target_env = "ohos"),
        all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")),
        test
    )),
    allow(dead_code)
)]
mod inner {
    use forma_kernel::FormaError;
    use forma_runtime::native::NativeEvent;
    use forma_runtime::{BaseWindowTable, ShellEvent, Size, WindowEntry, WindowId, WindowSpec};

    /// 跨平台表面共用的窗口状态与事件队列核心。
    #[derive(Debug)]
    pub(crate) struct SurfaceCore<H> {
        windows: BaseWindowTable<H>,
        events: Vec<ShellEvent>,
        native: Vec<NativeEvent>,
    }

    impl<H> Default for SurfaceCore<H> {
        fn default() -> Self {
            Self::new()
        }
    }

    impl<H> SurfaceCore<H> {
        /// 构造空核心。
        #[must_use]
        pub(crate) const fn new() -> Self {
            Self {
                windows: BaseWindowTable::new(),
                events: Vec::new(),
                native: Vec::new(),
            }
        }

        /// 插入新窗口并推送 [`ShellEvent::Opened`]。
        #[cfg_attr(not(any(not(windows), test)), allow(dead_code))]
        pub(crate) fn insert_window(
            &mut self,
            handle: H,
            spec: &WindowSpec,
            focused: bool,
        ) -> WindowId {
            let id = self.windows.insert(
                handle,
                spec.title.clone(),
                spec.width,
                spec.height,
                spec.scale_factor,
                focused,
            );
            self.events.push(ShellEvent::Opened { id });
            id
        }

        /// 先分配 [`WindowId`] 再构造原生句柄(避免构造回调收到错误 ID);失败时回滚记录。
        #[cfg_attr(not(any(windows, test)), allow(dead_code))]
        pub(crate) fn insert_window_with<E>(
            &mut self,
            placeholder: H,
            spec: &WindowSpec,
            focused: bool,
            build: impl FnOnce(WindowId) -> Result<H, E>,
        ) -> Result<WindowId, E> {
            let id = self.windows.insert(
                placeholder,
                spec.title.clone(),
                spec.width,
                spec.height,
                spec.scale_factor,
                focused,
            );
            match build(id) {
                Ok(handle) => {
                    if let Some(entry) = self.windows.get_mut(id) {
                        entry.handle = handle;
                    }
                    self.events.push(ShellEvent::Opened { id });
                    Ok(id)
                }
                Err(err) => {
                    let _ = self.windows.remove(id);
                    Err(err)
                }
            }
        }

        /// 按 ID 只读查询窗口记录。
        #[cfg_attr(
            not(any(
                windows,
                target_os = "ios",
                all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")),
                test
            )),
            allow(dead_code)
        )]
        #[must_use]
        pub(crate) fn get(&self, id: WindowId) -> Option<&WindowEntry<H>> {
            self.windows.get(id)
        }

        /// 按 ID 可变查询窗口记录。
        #[cfg_attr(not(windows), allow(dead_code))]
        pub(crate) fn get_mut(&mut self, id: WindowId) -> Option<&mut WindowEntry<H>> {
            self.windows.get_mut(id)
        }

        /// 取出首个窗口 ID(单窗宿主便利方法)。
        #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
        #[must_use]
        pub(crate) fn first_id(&self) -> Option<WindowId> {
            self.windows.first_id()
        }

        /// 当前窗口数量。
        #[cfg_attr(not(any(not(windows), test)), allow(dead_code))]
        #[must_use]
        pub(crate) fn len(&self) -> usize {
            self.windows.len()
        }

        /// 遍历全部窗口记录(可变)。
        #[cfg_attr(
            not(any(
                target_os = "android",
                all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi"))
            )),
            allow(dead_code)
        )]
        pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (WindowId, &mut WindowEntry<H>)> {
            self.windows.iter_mut()
        }

        /// 查询窗口逻辑尺寸。
        #[must_use]
        pub(crate) fn size(&self, id: WindowId) -> Option<Size<f32>> {
            self.windows.size(id)
        }

        /// 查询窗口缩放因子。
        #[must_use]
        pub(crate) fn scale_factor(&self, id: WindowId) -> Option<f32> {
            self.windows.scale_factor(id)
        }

        /// 查询窗口是否处于打开态。
        #[must_use]
        pub(crate) fn is_open(&self, id: WindowId) -> bool {
            self.windows.is_open(id)
        }

        /// 标记窗口已关闭;仅在窗口先前处于打开态时返回其记录供平台层销毁原生句柄。
        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn close_window(&mut self, id: WindowId) -> Option<&mut WindowEntry<H>> {
            let entry = self.windows.get_mut(id)?;
            if entry.open {
                entry.open = false;
                Some(entry)
            } else {
                None
            }
        }

        /// 标记已知窗口已关闭;未知窗口返回 [`FormaError::InvalidOperation`],
        /// 已关闭窗口返回 `Ok(None)` 以保持重复关闭幂等。
        pub(crate) fn close_window_checked(
            &mut self,
            id: WindowId,
            label: &str,
        ) -> Result<Option<&mut WindowEntry<H>>, FormaError> {
            let entry = self
                .windows
                .get_mut(id)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("{label} 窗口句柄未知"),
                })?;
            if entry.open {
                entry.open = false;
                Ok(Some(entry))
            } else {
                Ok(None)
            }
        }

        /// 取得打开态窗口的拷贝句柄;未知或已关闭时返回 [`FormaError::InvalidOperation`]。
        #[cfg_attr(
            not(any(
                target_os = "android",
                all(target_os = "linux", target_env = "ohos"),
                test
            )),
            allow(dead_code)
        )]
        pub(crate) fn open_handle(&self, id: WindowId, label: &str) -> Result<H, FormaError>
        where
            H: Copy,
        {
            self.windows
                .get(id)
                .filter(|w| w.open)
                .map(|w| w.handle)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("{label} 窗口 {id:?} 未打开或已关闭"),
                })
        }

        /// 更新焦点状态并推送 [`ShellEvent::FocusChanged`]。
        #[cfg_attr(not(any(not(windows), test)), allow(dead_code))]
        pub(crate) fn set_focus(&mut self, id: WindowId, focused: bool) {
            if let Some(window) = self.windows.get_mut(id) {
                window.focused = focused;
                self.events.push(ShellEvent::FocusChanged { id, focused });
            }
        }

        /// 批量更新窗口几何并在首窗口上推送 [`ShellEvent::Resized`]。
        #[cfg_attr(
            not(any(
                target_os = "android",
                all(target_os = "linux", target_env = "ohos"),
                all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")),
                test
            )),
            allow(dead_code)
        )]
        pub(crate) fn resize_all(&mut self, width: u32, height: u32, mut on_each: impl FnMut(&H)) {
            let mut first = None;
            for (id, window) in self.windows.iter_mut() {
                if first.is_none() {
                    first = Some((id, window.scale_factor));
                }
                window.width = width;
                window.height = height;
                on_each(&window.handle);
            }
            if let Some((id, scale_factor)) = first {
                self.events.push(ShellEvent::Resized {
                    id,
                    width,
                    height,
                    scale_factor,
                });
            }
        }

        /// 推入一个壳层事件。
        #[cfg_attr(
            not(any(
                windows,
                all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi"))
            )),
            allow(dead_code)
        )]
        pub(crate) fn push_event(&mut self, event: ShellEvent) {
            self.events.push(event);
        }

        /// 推入一个原生输入事件。
        #[cfg_attr(target_os = "android", allow(dead_code))]
        pub(crate) fn push_native(&mut self, event: NativeEvent) {
            self.native.push(event);
        }

        /// 取走全部待投递壳层事件。
        pub(crate) fn drain_events(&mut self) -> Vec<ShellEvent> {
            std::mem::take(&mut self.events)
        }

        /// 取走全部待投递原生输入事件。
        pub(crate) fn drain_native(&mut self) -> Vec<NativeEvent> {
            std::mem::take(&mut self.native)
        }

        /// 取得待投递原生输入事件队列的可变引用(供平台泵直接追加)。
        #[cfg_attr(not(target_os = "android"), allow(dead_code))]
        pub(crate) fn native_mut(&mut self) -> &mut Vec<NativeEvent> {
            &mut self.native
        }

        /// 更新已知窗口标题(窗口未知时返回 [`FormaError::InvalidOperation`])。
        #[cfg_attr(not(any(not(windows), test)), allow(dead_code))]
        pub(crate) fn set_title_checked(
            &mut self,
            id: WindowId,
            title: &str,
            label: &str,
        ) -> Result<&mut WindowEntry<H>, FormaError> {
            let window = self
                .windows
                .get_mut(id)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("{label} 窗口句柄未知"),
                })?;
            window.title = title.to_owned();
            Ok(window)
        }

        /// 校验窗口存在并推入 [`ShellEvent::RedrawRequested`]。
        #[cfg_attr(not(any(not(windows), test)), allow(dead_code))]
        pub(crate) fn request_redraw_checked(
            &mut self,
            id: WindowId,
            label: &str,
        ) -> Result<(), FormaError> {
            let _ = self
                .windows
                .get(id)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("{label} 窗口句柄未知"),
                })?;
            self.events.push(ShellEvent::RedrawRequested { id });
            Ok(())
        }
    }
}

#[cfg_attr(
    not(any(
        windows,
        target_os = "android",
        target_os = "ios",
        all(target_os = "linux", target_env = "ohos"),
        all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")),
        test
    )),
    allow(unused_imports)
)]
pub(crate) use inner::SurfaceCore;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::FormaError;
    use forma_runtime::native::{NativeEvent, NativeKey};
    use forma_runtime::{ShellEvent, Size, WindowId, WindowSpec};

    use super::SurfaceCore;

    #[test]
    fn surface_core_manages_window_lifecycle_events_and_guards() {
        let mut core = SurfaceCore::new();
        let spec = WindowSpec {
            title: "demo".to_owned(),
            width: 320,
            height: 240,
            scale_factor: 2.0,
        };
        let id = core.insert_window(7usize, &spec, true);
        assert_eq!(core.len(), 1);
        assert_eq!(core.first_id(), Some(id));
        assert_eq!(core.open_handle(id, "test").unwrap(), 7);
        assert_eq!(
            core.size(id),
            Some(Size {
                width: 320.0,
                height: 240.0
            })
        );
        assert_eq!(core.scale_factor(id), Some(2.0));
        assert!(core.is_open(id));

        core.set_focus(id, false);
        let mut seen = Vec::new();
        core.resize_all(640, 480, |handle| seen.push(*handle));
        assert_eq!(seen, vec![7]);
        core.set_title_checked(id, "next", "test").unwrap();
        assert_eq!(core.get(id).unwrap().title, "next");
        core.request_redraw_checked(id, "test").unwrap();
        core.push_native(NativeEvent::KeyPressed {
            id,
            key: NativeKey::Enter,
            shift: false,
        });
        assert_eq!(core.drain_native().len(), 1);
        assert_eq!(
            core.drain_events(),
            vec![
                ShellEvent::Opened { id },
                ShellEvent::FocusChanged { id, focused: false },
                ShellEvent::Resized {
                    id,
                    width: 640,
                    height: 480,
                    scale_factor: 2.0,
                },
                ShellEvent::RedrawRequested { id },
            ]
        );

        assert!(core.close_window(id).is_some());
        assert!(!core.is_open(id));
        assert!(core.close_window(id).is_none());
        assert!(matches!(
            core.open_handle(id, "test"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            core.set_title_checked(WindowId(99), "x", "test"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            core.request_redraw_checked(WindowId(99), "test"),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn insert_window_with_assigns_id_before_build_and_rolls_back_on_err() {
        let mut core = SurfaceCore::new();
        let spec = WindowSpec {
            title: "w".to_owned(),
            width: 100,
            height: 80,
            scale_factor: 1.5,
        };
        let failed = core.insert_window_with(0isize, &spec, false, |id| {
            assert_eq!(id, WindowId(1));
            Err::<isize, _>("boom")
        });
        assert_eq!(failed, Err("boom"));
        assert_eq!(core.len(), 0);
        assert!(core.drain_events().is_empty());

        let id = core
            .insert_window_with(0isize, &spec, false, |id| Ok::<isize, &str>(id.0 as isize))
            .unwrap();
        assert_eq!(core.get(id).unwrap().handle, id.0 as isize);
        assert_eq!(core.drain_events(), vec![ShellEvent::Opened { id }]);
    }
}
