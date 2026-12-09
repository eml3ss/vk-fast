//! Windows maximize can show an HWND even when it was constructed invisible.
//! Suppress that native exposure until a frame at the final size is presented.

use egui::ViewportBuilder;

const VISIBLE_PRESENTS_BEFORE_UNCLOAK: u8 = 2;

pub(super) fn construction_builder(requested: &ViewportBuilder) -> ViewportBuilder {
    requested.clone().with_visible(false).with_maximized(false)
}

trait Target {
    fn cloak(&mut self, enabled: bool) -> std::io::Result<()>;
    fn apply_restored(&mut self, builder: &ViewportBuilder, position_pixels: Option<[i32; 2]>);
    fn maximize(&mut self);
    fn hide(&mut self);
}

fn prepare(
    target: &mut impl Target,
    requested: &ViewportBuilder,
    position_pixels: Option<[i32; 2]>,
    owned: &mut bool,
) -> std::io::Result<()> {
    let maximize = requested.maximized == Some(true);
    let reveal_visible = requested.visible != Some(false);
    if maximize {
        target.cloak(true)?;
        *owned = true;
    } else if reveal_visible && target.cloak(true).is_ok() {
        // Cloak non-maximized windows as well so ShowWindow + the initial
        // visible swap buffers happen invisibly behind DWMWA_CLOAK.
        *owned = true;
    }
    // Establish the normal restore placement before maximizing. Never push
    // these normal dimensions back into an already maximized native window.
    let mut restored = requested.clone();
    restored.maximized = None;
    target.apply_restored(&restored, position_pixels);
    if maximize {
        target.maximize();
        target.hide();
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn reveals_window(commands: &[egui::ViewportCommand]) -> bool {
    commands
        .iter()
        .rev()
        .find_map(|command| match command {
            egui::ViewportCommand::Visible(visible) => Some(*visible),
            _ => None,
        })
        .unwrap_or(false)
}

#[cfg(any(target_os = "windows", test))]
struct CloakReveal {
    cloaked: bool,
    remaining_visible_presents: u8,
    pending_focus: bool,
}

#[cfg(any(target_os = "windows", test))]
impl CloakReveal {
    fn new_startup(cloaked: bool) -> Self {
        Self {
            cloaked,
            remaining_visible_presents: if cloaked {
                VISIBLE_PRESENTS_BEFORE_UNCLOAK
            } else {
                0
            },
            pending_focus: false,
        }
    }

    fn new_reveal() -> Self {
        Self {
            cloaked: true,
            remaining_visible_presents: VISIBLE_PRESENTS_BEFORE_UNCLOAK,
            pending_focus: false,
        }
    }

    fn is_cloaked(&self) -> bool {
        self.cloaked
    }

    fn defer_focus(&mut self) {
        if self.cloaked {
            self.pending_focus = true;
        }
    }

    fn release_now(
        &mut self,
        uncloak: impl FnOnce() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        release_cloak(&mut self.cloaked, uncloak)?;
        self.remaining_visible_presents = 0;
        self.pending_focus = false;
        Ok(())
    }

    fn after_present(
        &mut self,
        was_visible: bool,
        now_visible: bool,
        now_minimized: bool,
        mut sync_present: impl FnMut(),
        uncloak: impl FnOnce() -> std::io::Result<()>,
        focus: impl FnOnce(),
    ) -> std::io::Result<bool> {
        if !self.cloaked {
            return Ok(false);
        }
        if !now_visible || now_minimized {
            self.release_now(uncloak)?;
            return Ok(false);
        }
        if !was_visible {
            // Frame 0 swapped while SW_HIDE and only just showed the HWND;
            // keep the cloak up for visible presents into the live DWM surface.
            self.remaining_visible_presents = VISIBLE_PRESENTS_BEFORE_UNCLOAK;
            return Ok(true);
        }
        sync_present();
        self.remaining_visible_presents = self.remaining_visible_presents.saturating_sub(1);
        if self.remaining_visible_presents > 0 {
            return Ok(true);
        }
        release_cloak(&mut self.cloaked, uncloak)?;
        if core::mem::take(&mut self.pending_focus) {
            focus();
        }
        Ok(false)
    }
}

struct Monitor {
    bounds: egui::Rect,
    pixels_per_point: f32,
}

/// Monitors are supplied primary-first. Keep desktop coordinates in physical
/// pixels, including negative origins, rather than mixing per-monitor DPI units.
fn clamp_position(
    position: [i32; 2],
    size_points: egui::Vec2,
    monitors: &[Monitor],
) -> Option<[i32; 2]> {
    if !size_points.is_finite() || size_points.min_elem() <= 0.0 {
        return None;
    }
    let position = egui::pos2(position[0] as f32, position[1] as f32);
    let mut selected = None;
    let mut most_overlap = 0.0;
    for monitor in monitors {
        if !monitor.bounds.is_finite()
            || monitor.bounds.size().min_elem() <= 0.0
            || !monitor.pixels_per_point.is_finite()
            || monitor.pixels_per_point <= 0.0
        {
            continue;
        }
        let window = egui::Rect::from_min_size(position, size_points * monitor.pixels_per_point);
        let overlap = window
            .intersect(monitor.bounds)
            .size()
            .max(egui::Vec2::ZERO);
        let area = overlap.x * overlap.y;
        if selected.is_none() || area > most_overlap {
            selected = Some(monitor);
            most_overlap = area;
        }
    }
    let monitor = selected?;
    let size_pixels = size_points * monitor.pixels_per_point;
    let caption = egui::Rect::from_min_size(
        position,
        egui::vec2(
            size_pixels.x - 1.0,
            (32.0 * monitor.pixels_per_point).min(size_pixels.y) - 1.0,
        ),
    );
    // Preserve intentional placement spanning adjacent displays. A window only
    // needs recovery when its top controls would be outside the desktop.
    if [
        caption.left_top(),
        caption.right_top(),
        caption.left_bottom(),
        caption.right_bottom(),
    ]
    .iter()
    .all(|point| monitors.iter().any(|screen| screen.bounds.contains(*point)))
    {
        return Some([position.x.round() as i32, position.y.round() as i32]);
    }
    let room = (monitor.bounds.size() - size_pixels).max(egui::Vec2::ZERO);
    let position = position.clamp(monitor.bounds.min, monitor.bounds.min + room);
    Some([position.x.round() as i32, position.y.round() as i32])
}

fn release_cloak(
    owned: &mut bool,
    release: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    if *owned {
        release()?;
        *owned = false;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    use std::{
        io,
        sync::{Arc, Weak},
    };
    use winit::window::{Theme, Window};

    #[allow(unsafe_code)]
    fn cloak(window: &Window, enabled: bool) -> io::Result<()> {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
        let RawWindowHandle::Win32(handle) =
            window.window_handle().map_err(io::Error::other)?.as_raw()
        else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let enabled = i32::from(enabled);
        // The HWND is borrowed from a live winit window on its UI thread. The
        // API copies the four-byte BOOL and retains no pointer to this stack.
        let result = unsafe {
            DwmSetWindowAttribute(
                handle.hwnd.get() as _,
                DWMWA_CLOAK as u32,
                (&raw const enabled).cast(),
                size_of::<i32>() as u32,
            )
        };
        if result >= 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "DWM startup cloak failed (HRESULT {result:#010x})"
            )))
        }
    }

    struct NativeTarget<'a> {
        window: &'a Window,
        ctx: &'a egui::Context,
    }
    impl Target for NativeTarget<'_> {
        fn cloak(&mut self, enabled: bool) -> io::Result<()> {
            cloak(self.window, enabled)
        }
        fn apply_restored(&mut self, builder: &ViewportBuilder, position_pixels: Option<[i32; 2]>) {
            let mut builder = builder.clone();
            let mut restored_position = None;
            if let Some(position) = position_pixels {
                let zoom = self.ctx.zoom_factor();
                let scale = self.window.scale_factor() as f32 * zoom;
                let inner = self.window.inner_size();
                let outer = self.window.outer_size();
                let frame = egui::vec2(
                    outer.width.saturating_sub(inner.width) as f32,
                    outer.height.saturating_sub(inner.height) as f32,
                ) / scale;
                let size = builder
                    .inner_size
                    .unwrap_or_else(|| egui::vec2(inner.width as f32, inner.height as f32) / scale)
                    + frame;
                let monitors: Vec<_> = self
                    .window
                    .primary_monitor()
                    .into_iter()
                    .chain(self.window.available_monitors())
                    .map(|monitor| {
                        let origin = monitor.position();
                        let size = monitor.size();
                        Monitor {
                            bounds: egui::Rect::from_min_size(
                                egui::pos2(origin.x as f32, origin.y as f32),
                                egui::vec2(size.width as f32, size.height as f32),
                            ),
                            pixels_per_point: monitor.scale_factor() as f32 * zoom,
                        }
                    })
                    .collect();
                if let Some([x, y]) = clamp_position(position, size, &monitors) {
                    // Moving first lets WM_DPICHANGED select the destination
                    // DPI before the normal client dimensions are reapplied.
                    self.window
                        .set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                    restored_position = Some(winit::dpi::PhysicalPosition::new(x, y));
                }
                builder.position = None;
            }
            egui_winit::apply_viewport_builder_to_window(self.ctx, self.window, &builder);
            // A DPI transition may suggest a shifted outer rectangle. Preserve
            // the requested desktop origin after restoring the normal size.
            if let Some(position) = restored_position
                && self.window.outer_position().ok() != Some(position)
            {
                self.window.set_outer_position(position);
            }
        }
        fn maximize(&mut self) {
            self.window.set_maximized(true);
        }
        fn hide(&mut self) {
            self.window.set_visible(false);
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn dwm_flush() {
        use windows_sys::Win32::Graphics::Dwm::DwmFlush;
        // DwmFlush synchronizes with the DWM composition cycle without
        // passing any pointers or aliasing any Rust state.
        let _ = unsafe { DwmFlush() };
    }

    pub(crate) struct WindowStartup {
        window: Weak<Window>,
        reveal: CloakReveal,
    }
    impl WindowStartup {
        pub(crate) fn prepare(
            ctx: &egui::Context,
            window: &Arc<Window>,
            requested: &ViewportBuilder,
            position_pixels: Option<[i32; 2]>,
        ) -> io::Result<Self> {
            let mut cloaked = false;
            window.set_theme(Some(if ctx.global_style().visuals.dark_mode {
                Theme::Dark
            } else {
                Theme::Light
            }));
            super::prepare(
                &mut NativeTarget { window, ctx },
                requested,
                position_pixels,
                &mut cloaked,
            )?;
            Ok(Self {
                window: Arc::downgrade(window),
                reveal: CloakReveal::new_startup(cloaked),
            })
        }

        pub(crate) fn for_reveal(window: &Arc<Window>) -> io::Result<Self> {
            cloak(window, true)?;
            Ok(Self {
                window: Arc::downgrade(window),
                reveal: CloakReveal::new_reveal(),
            })
        }

        pub(crate) fn is_cloaked(&self) -> bool {
            self.reveal.is_cloaked()
        }

        pub(crate) fn defer_focus(&mut self) {
            self.reveal.defer_focus();
        }

        pub(crate) fn release_now(&mut self) -> io::Result<()> {
            let window = self.window.upgrade();
            self.reveal.release_now(|| {
                if let Some(window) = window {
                    cloak(&window, false)?;
                }
                Ok(())
            })
        }

        pub(crate) fn after_present(
            &mut self,
            was_visible: bool,
            now_visible: bool,
            now_minimized: bool,
            sync_present: impl FnMut(),
        ) -> io::Result<bool> {
            let window = self.window.upgrade();
            self.reveal.after_present(
                was_visible,
                now_visible,
                now_minimized,
                sync_present,
                || {
                    if let Some(window) = window.as_ref() {
                        cloak(window, false)?;
                    }
                    Ok(())
                },
                || {
                    if let Some(window) = window.as_ref() {
                        super::super::windows_focus::focus_window(window);
                    }
                },
            )
        }
    }
    impl Drop for WindowStartup {
        fn drop(&mut self) {
            if self.reveal.is_cloaked()
                && let Some(window) = self.window.upgrade()
            {
                // Failure/abort must not strand a visible, cloaked native
                // window. Hide before releasing the app-owned cloak.
                window.set_visible(false);
                let _ = cloak(&window, false);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) use native::{WindowStartup, dwm_flush};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_keeps_physical_coordinates_across_monitor_scales_and_negative_origins() {
        let monitors = [
            Monitor {
                bounds: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1920.0, 1080.0)),
                pixels_per_point: 1.0,
            },
            Monitor {
                bounds: egui::Rect::from_min_size(
                    egui::pos2(-2560.0, -200.0),
                    egui::vec2(2560.0, 1440.0),
                ),
                pixels_per_point: 1.5,
            },
        ];
        let size = egui::vec2(1040.0, 750.0);
        assert_eq!(
            clamp_position([-2300, -80], size, &monitors),
            Some([-2300, -80])
        );
        assert_eq!(clamp_position([120, 80], size, &monitors), Some([120, 80]));
        let spanning = [
            Monitor {
                bounds: monitors[0].bounds,
                pixels_per_point: 1.0,
            },
            Monitor {
                bounds: egui::Rect::from_min_size(
                    egui::pos2(1920.0, 0.0),
                    egui::vec2(3840.0, 2160.0),
                ),
                pixels_per_point: 2.0,
            },
        ];
        assert_eq!(
            clamp_position([1700, 80], size, &spanning),
            Some([1700, 80])
        );
        // The old left monitor is disconnected; recover onto the primary.
        assert_eq!(
            clamp_position([-2300, -80], size, &monitors[..1]),
            Some([0, 0])
        );
        assert_eq!(
            clamp_position([5000, 5000], size, &monitors[..1]),
            Some([880, 330])
        );
        assert_eq!(
            clamp_position([400, 400], egui::vec2(5000.0, 4000.0), &monitors[..1]),
            Some([0, 0])
        );
        assert_eq!(clamp_position([120, 80], size, &[]), None);
    }
    struct Fake {
        events: Vec<&'static str>,
        cloaked: bool,
        normal_size: egui::Vec2,
        normal_position: Option<[i32; 2]>,
        fail_cloak: bool,
    }
    impl Target for Fake {
        fn cloak(&mut self, enabled: bool) -> std::io::Result<()> {
            self.events.push(if enabled { "cloak" } else { "uncloak" });
            if self.fail_cloak {
                return Err(std::io::ErrorKind::Unsupported.into());
            }
            self.cloaked = enabled;
            Ok(())
        }
        fn apply_restored(&mut self, builder: &ViewportBuilder, position: Option<[i32; 2]>) {
            assert!(builder.maximized.is_none());
            self.events.push("restored-bounds");
            self.normal_size = builder.inner_size.expect("restored dimensions");
            self.normal_position = position;
        }
        fn maximize(&mut self) {
            assert!(self.cloaked || self.fail_cloak);
            self.events.push("maximize");
        }
        fn hide(&mut self) {
            self.events.push("hide");
        }
    }

    #[test]
    fn saved_maximized_constructor_is_hidden_nonmax_and_cloaks_before_any_maximize() {
        let requested = ViewportBuilder::default()
            .with_inner_size([1040.0, 720.0])
            .with_maximized(true);
        let effective = construction_builder(&requested);
        assert_eq!(effective.visible, Some(false));
        assert_eq!(effective.maximized, Some(false));
        assert_eq!(requested.maximized, Some(true));
        assert_eq!(effective.inner_size, requested.inner_size);
        let mut target = Fake {
            events: vec!["create-hidden-nonmax"],
            cloaked: false,
            normal_size: egui::Vec2::ZERO,
            normal_position: None,
            fail_cloak: false,
        };
        let mut owned = false;
        prepare(&mut target, &requested, Some([-1680, 120]), &mut owned).expect("startup cloak");
        assert!(owned);
        assert_eq!(
            target.events,
            [
                "create-hidden-nonmax",
                "cloak",
                "restored-bounds",
                "maximize",
                "hide"
            ]
        );
        assert_eq!(target.normal_size, egui::vec2(1040.0, 720.0));
        assert_eq!(target.normal_position, Some([-1680, 120]));
    }

    #[test]
    fn unsupported_cloak_aborts_before_any_maximize_or_show_and_keeps_preferences() {
        let requested = ViewportBuilder::default()
            .with_inner_size([1040.0, 720.0])
            .with_maximized(true)
            .with_visible(false);
        let mut target = Fake {
            events: vec![],
            cloaked: false,
            normal_size: egui::Vec2::ZERO,
            normal_position: None,
            fail_cloak: true,
        };
        let mut owned = false;
        assert!(prepare(&mut target, &requested, None, &mut owned).is_err());
        assert!(!owned);
        assert!(!target.cloaked);
        assert_eq!(target.events, ["cloak"]);
        assert_eq!(requested.inner_size, Some(egui::vec2(1040.0, 720.0)));
        assert_eq!(requested.visible, Some(false));
    }

    #[test]
    fn intentionally_hidden_first_present_releases_cloak_without_auto_show() {
        let requested = ViewportBuilder::default()
            .with_inner_size([1040.0, 720.0])
            .with_maximized(true)
            .with_visible(false);
        let mut target = Fake {
            events: vec![],
            cloaked: false,
            normal_size: egui::Vec2::ZERO,
            normal_position: None,
            fail_cloak: false,
        };
        let mut owned = false;
        prepare(&mut target, &requested, None, &mut owned).expect("startup cloak");
        let mut gate = super::super::first_frame::FirstFrame::new(Some(false));
        gate.present(
            || {
                target.events.push("present");
                Ok::<_, ()>(())
            },
            || panic!("explicitly hidden window must not auto-show"),
        )
        .expect("synthetic swap");
        release_cloak(&mut owned, || target.cloak(false)).expect("uncloak after hidden paint");
        assert!(!owned && !target.cloaked);
        assert_eq!(
            &target.events[target.events.len() - 2..],
            ["present", "uncloak"]
        );
    }

    #[test]
    fn failed_uncloak_preserves_ownership_for_retry_or_abort_cleanup() {
        let mut owned = true;
        assert!(release_cloak(&mut owned, || Err(std::io::ErrorKind::Other.into())).is_err());
        assert!(owned);
        release_cloak(&mut owned, || Ok(())).expect("retry succeeds");
        assert!(!owned);
    }

    #[test]
    fn cloak_ownership_is_recorded_before_any_fallible_builder_application() {
        struct PanickingTarget;
        impl Target for PanickingTarget {
            fn cloak(&mut self, _: bool) -> std::io::Result<()> {
                Ok(())
            }
            fn apply_restored(&mut self, _: &ViewportBuilder, _: Option<[i32; 2]>) {
                panic!("synthetic native setup failure");
            }
            fn maximize(&mut self) {
                panic!("unreachable after setup failure");
            }
            fn hide(&mut self) {}
        }
        let mut owned = false;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prepare(
                &mut PanickingTarget,
                &ViewportBuilder::default().with_maximized(true),
                None,
                &mut owned,
            )
        }));
        assert!(result.is_err());
        assert!(
            owned,
            "the already-created native guard must own abort cleanup"
        );
    }

    #[test]
    fn non_maximized_startup_cloaks_visible_window_and_ignores_unsupported_cloak() {
        let visible_req = ViewportBuilder::default().with_inner_size([1040.0, 720.0]);
        let mut target = Fake {
            events: vec![],
            cloaked: false,
            normal_size: egui::Vec2::ZERO,
            normal_position: None,
            fail_cloak: false,
        };
        let mut owned = false;
        prepare(&mut target, &visible_req, None, &mut owned).expect("visible startup");
        assert!(owned);
        assert!(target.cloaked);
        assert_eq!(target.events, ["cloak", "restored-bounds"]);

        let hidden_req = ViewportBuilder::default()
            .with_inner_size([1040.0, 720.0])
            .with_visible(false);
        let mut hidden_target = Fake {
            events: vec![],
            cloaked: false,
            normal_size: egui::Vec2::ZERO,
            normal_position: None,
            fail_cloak: false,
        };
        let mut hidden_owned = false;
        prepare(&mut hidden_target, &hidden_req, None, &mut hidden_owned).expect("hidden startup");
        assert!(!hidden_owned);
        assert!(!hidden_target.cloaked);
        assert_eq!(hidden_target.events, ["restored-bounds"]);

        let mut unsupported_target = Fake {
            events: vec![],
            cloaked: false,
            normal_size: egui::Vec2::ZERO,
            normal_position: None,
            fail_cloak: true,
        };
        let mut unsupported_owned = false;
        prepare(
            &mut unsupported_target,
            &visible_req,
            None,
            &mut unsupported_owned,
        )
        .expect("non-maximized startup tolerates unsupported cloak");
        assert!(!unsupported_owned);
        assert!(!unsupported_target.cloaked);
        assert_eq!(unsupported_target.events, ["cloak", "restored-bounds"]);
    }

    #[test]
    fn startup_reveal_waits_for_two_visible_presents_before_uncloak_and_focus() {
        let mut reveal = CloakReveal::new_startup(true);
        reveal.defer_focus();
        let events = core::cell::RefCell::new(Vec::new());

        // Frame 0: swapped while hidden, then ShowWindow transitioned visible=false -> true.
        let keep = reveal
            .after_present(
                false,
                true,
                false,
                || events.borrow_mut().push("sync"),
                || {
                    events.borrow_mut().push("uncloak");
                    Ok(())
                },
                || events.borrow_mut().push("focus"),
            )
            .expect("frame 0");
        assert!(keep);
        assert!(reveal.is_cloaked());
        assert!(events.borrow().is_empty());

        // Visible frame 1: synchronized with DWM, still cloaked.
        let keep = reveal
            .after_present(
                true,
                true,
                false,
                || events.borrow_mut().push("sync"),
                || {
                    events.borrow_mut().push("uncloak");
                    Ok(())
                },
                || events.borrow_mut().push("focus"),
            )
            .expect("frame 1");
        assert!(keep);
        assert!(reveal.is_cloaked());
        assert_eq!(*events.borrow(), ["sync"]);

        // Visible frame 2: synchronized with DWM, uncloaked, then focused.
        let keep = reveal
            .after_present(
                true,
                true,
                false,
                || events.borrow_mut().push("sync"),
                || {
                    events.borrow_mut().push("uncloak");
                    Ok(())
                },
                || events.borrow_mut().push("focus"),
            )
            .expect("frame 2");
        assert!(!keep);
        assert!(!reveal.is_cloaked());
        assert_eq!(*events.borrow(), ["sync", "sync", "uncloak", "focus"]);
    }

    #[test]
    fn tray_reveal_waits_for_two_visible_presents_and_focuses_after_uncloak() {
        let mut reveal = CloakReveal::new_reveal();
        reveal.defer_focus();
        let events = core::cell::RefCell::new(Vec::new());

        assert!(
            reveal
                .after_present(
                    true,
                    true,
                    false,
                    || events.borrow_mut().push("sync"),
                    || {
                        events.borrow_mut().push("uncloak");
                        Ok(())
                    },
                    || events.borrow_mut().push("focus"),
                )
                .expect("reveal frame 1")
        );
        assert!(reveal.is_cloaked());

        assert!(
            !reveal
                .after_present(
                    true,
                    true,
                    false,
                    || events.borrow_mut().push("sync"),
                    || {
                        events.borrow_mut().push("uncloak");
                        Ok(())
                    },
                    || events.borrow_mut().push("focus"),
                )
                .expect("reveal frame 2")
        );
        assert!(!reveal.is_cloaked());
        assert_eq!(*events.borrow(), ["sync", "sync", "uncloak", "focus"]);
    }

    #[test]
    fn hidden_or_minimized_or_failed_uncloak_escapes_cleanly() {
        let mut hidden = CloakReveal::new_startup(true);
        hidden.defer_focus();
        let events = core::cell::RefCell::new(Vec::new());
        assert!(
            !hidden
                .after_present(
                    false,
                    false,
                    false,
                    || events.borrow_mut().push("sync"),
                    || {
                        events.borrow_mut().push("uncloak");
                        Ok(())
                    },
                    || events.borrow_mut().push("focus"),
                )
                .expect("hidden uncloak")
        );
        assert!(!hidden.is_cloaked());
        assert_eq!(*events.borrow(), ["uncloak"]);

        let mut minimized = CloakReveal::new_reveal();
        minimized.defer_focus();
        let events = core::cell::RefCell::new(Vec::new());
        assert!(
            !minimized
                .after_present(
                    true,
                    true,
                    true,
                    || events.borrow_mut().push("sync"),
                    || {
                        events.borrow_mut().push("uncloak");
                        Ok(())
                    },
                    || events.borrow_mut().push("focus"),
                )
                .expect("minimized uncloak")
        );
        assert!(!minimized.is_cloaked());
        assert_eq!(*events.borrow(), ["uncloak"]);

        let mut failing = CloakReveal::new_reveal();
        failing.defer_focus();
        let events = core::cell::RefCell::new(Vec::new());
        assert!(
            failing
                .after_present(
                    true,
                    true,
                    false,
                    || events.borrow_mut().push("sync"),
                    || {
                        events.borrow_mut().push("uncloak-fail");
                        Err(std::io::ErrorKind::Other.into())
                    },
                    || events.borrow_mut().push("focus"),
                )
                .expect("frame 1")
        );
        assert!(
            failing
                .after_present(
                    true,
                    true,
                    false,
                    || events.borrow_mut().push("sync"),
                    || {
                        events.borrow_mut().push("uncloak-fail");
                        Err(std::io::ErrorKind::Other.into())
                    },
                    || events.borrow_mut().push("focus"),
                )
                .is_err()
        );
        assert!(failing.is_cloaked());
        assert_eq!(*events.borrow(), ["sync", "sync", "uncloak-fail"]);
    }

    #[test]
    fn reveals_window_tracks_final_visibility_command_in_batch() {
        use egui::ViewportCommand::{Focus, Minimized, Visible};
        assert!(reveals_window(&[Visible(true), Minimized(false), Focus]));
        assert!(reveals_window(&[Visible(false), Visible(true)]));
        assert!(!reveals_window(&[Visible(false)]));
        assert!(!reveals_window(&[Visible(true), Visible(false)]));
        assert!(!reveals_window(&[Focus]));
    }
}
