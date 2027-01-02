//! Apply the native surface color declaration after wgpu's reconfiguration, and
//! read what the window's display can show of HDR.

/// What the window can show of HDR this frame: a view fact, never part of an edit
/// or a render's identity beyond the HDR preview it asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct HdrDisplay {
    /// The display's headroom now, as a linear factor over SDR white (1 = none):
    /// what the HDR preview is encoded for.
    pub(in crate::app) headroom: f32,
    /// The most headroom the display can have; on macOS the current headroom stays
    /// 1 until the window asks for EDR, which it does only while it shows HDR.
    pub(in crate::app) potential: f32,
    /// The window surface holds floats, so values above white reach the display.
    pub(in crate::app) float_surface: bool,
    /// The display can show HDR, but Windows' HDR switch is off for it.
    pub(in crate::app) hdr_switched_off: bool,
    /// The surface holds floats, but the backend presents them as plain sRGB.
    pub(in crate::app) sdr_float_surface: bool,
    /// Light above `headroom` still reaches the display, which decides what to make of it:
    /// Windows composes scRGB and sends PQ up to 10,000 cd/m², whatever peak the
    /// display's EDID gives. Elsewhere the system holds light to the headroom itself, or
    /// isn't known not to.
    pub(in crate::app) passes_peak: bool,
}
impl Default for HdrDisplay {
    fn default() -> Self {
        Self {
            headroom: 1.,
            potential: 1.,
            float_surface: false,
            hdr_switched_off: false,
            sdr_float_surface: false,
            passes_peak: false,
        }
    }
}
impl HdrDisplay {
    /// Whether an HDR photo would look different from its SDR rendition here.
    pub(in crate::app) fn available(&self) -> bool {
        self.float_surface && self.potential > 1.05
    }
    /// The headroom light above graphics white has on this display now (linear, 1 =
    /// none): what the histogram and the readout mark as shown. None where HDR can't
    /// show at all.
    pub(in crate::app) fn shown_headroom(&self) -> f32 {
        if self.available() {
            self.headroom.max(1.)
        } else {
            1.
        }
    }
    /// The headroom an HDR master's preview is held to: the display's, or, where light past
    /// it still reaches the display and the user hasn't chosen to `limit` it, the signal's.
    pub(in crate::app) fn master_headroom(&self, limit: bool) -> f32 {
        /// Eight stops, the highest HDR limit an edit can have (`model::hdr`). It also
        /// passes every color PQ and Rec. 2020 hold unchanged: with SDR white at 80
        /// cd/m², the dimmest Windows has, 10,000 cd/m² is 125, and the red of
        /// Rec. 2020 at that level 208 in the preview's linear sRGB. Windows clips what
        /// the signal can't hold.
        const SIGNAL: f32 = 256.;
        if self.passes_peak && !limit && self.available() {
            self.headroom.max(SIGNAL)
        } else {
            self.headroom
        }
    }
    /// Why an HDR photo shows as its SDR rendition here, if it does.
    pub(in crate::app) fn unavailable(&self) -> Option<&'static str> {
        if self.available() {
            None
        } else if self.sdr_float_surface {
            // wgpu's OpenGL, or a Vulkan driver without extended sRGB: neither a
            // restart nor Windows' HDR switch changes that.
            Some("the graphics backend shows no HDR")
        } else if self.hdr_switched_off {
            Some("HDR is off in Windows' display settings")
        } else if cfg!(any(target_os = "linux", windows)) && self.potential > 1.05 {
            // The window's surface format was chosen while no display showed HDR.
            Some("HDR shows after RAWmakase restarts")
        } else {
            Some("this display shows no HDR")
        }
    }
    /// The display as the window sees it now.
    pub(in crate::app) fn of(frame: &eframe::Frame, reader: &mut HeadroomReader) -> Self {
        let state = frame.wgpu_render_state();
        let extended =
            state.is_some_and(|s| extended_surface(s.target_format, s.target_color_space));
        let sdr_float_surface =
            !extended && state.is_some_and(|s| s.target_format == wgpu::TextureFormat::Rgba16Float);
        #[cfg(target_os = "macos")]
        let (headroom, potential) = {
            let _ = reader;
            crate::window_platform::display::Surface::from_window(frame)
                .map_or((1., 1.), |s| s.headroom())
        };
        // A Wayland output's description is what it shows now: turning HDR on or
        // off changes it, so the potential headroom is the current one.
        #[cfg(target_os = "linux")]
        let (headroom, potential) = {
            let headroom = reader.read(frame).unwrap_or(1.);
            (headroom, headroom)
        };
        // Windows' HDR switch is a display setting, not something a window asks for:
        // the potential headroom is the current one.
        #[cfg(windows)]
        let (headroom, potential, hdr_switched_off) = {
            let hdr = reader.read(frame);
            let headroom = hdr.map_or(1., |h| h.headroom());
            (
                headroom,
                headroom,
                hdr.is_some_and(|h| h.supported && !h.on),
            )
        };
        #[cfg(not(windows))]
        let hdr_switched_off = false;
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let (headroom, potential) = {
            let _ = reader;
            (1., 1.)
        };
        // Read after the Windows read above, which may have switched a linear
        // float surface to its 8-bit format.
        let float_surface = extended
            && state.is_some_and(|s| s.surface_format().0 == wgpu::TextureFormat::Rgba16Float);
        Self {
            headroom,
            potential,
            float_surface,
            hdr_switched_off,
            sdr_float_surface,
            passes_peak: cfg!(windows),
        }
    }
}

/// Whether a surface of `format` presented in `color_space` shows values above 1:
/// a float surface, which macOS tags extended sRGB itself (`window_platform::display::Layer`)
/// and other platforms only when it is linear extended sRGB (wgpu's `Auto` may be
/// plain sRGB, which clips).
fn extended_surface(format: wgpu::TextureFormat, color_space: wgpu::SurfaceColorSpace) -> bool {
    format == wgpu::TextureFormat::Rgba16Float
        && (cfg!(target_os = "macos") || color_space == wgpu::SurfaceColorSpace::ExtendedSrgbLinear)
}

/// Reads the window's display's headroom where that needs state kept between frames:
/// on Wayland, the compositor's preferred image description of the window's surface;
/// on Windows, what Windows last said about the window's display.
#[derive(Default)]
pub(in crate::app) struct HeadroomReader {
    /// `None` until the first read; then the window's surface, if it is on a Wayland
    /// compositor with color management.
    #[cfg(target_os = "linux")]
    wayland: Option<Option<crate::window_platform::display::wayland::Surface>>,
    /// Cached Hyprland IPC monitor SDR settings and version capability.
    #[cfg(target_os = "linux")]
    hyprland: HyprlandCache,
    /// The display Windows was last asked about, when, and what it said.
    #[cfg(windows)]
    windows: Option<(
        crate::window_platform::display::Reading,
        Option<crate::window_platform::display::WindowsHdr>,
    )>,
    /// The window had the focus at the last frame.
    #[cfg(any(windows, target_os = "linux"))]
    focused: bool,
    /// The window gained the focus since the last read.
    #[cfg(any(windows, target_os = "linux"))]
    refocused: bool,
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct HyprlandCache {
    scales_ref: Option<bool>,
    last_read: Option<std::time::Instant>,
    last_description: Option<crate::window_platform::display::wayland::Description>,
    monitor: Option<crate::window_platform::display::hyprland::MonitorSdr>,
    pid_matched: bool,
    /// Number of fast `PID_RETRY` attempts spent since startup or the last
    /// Wayland description change; capped so an unmatchable PID (e.g. a PID
    /// namespace) backs off to `RECHECK`.
    fast_retries: u8,
}

#[cfg(target_os = "linux")]
impl HyprlandCache {
    /// Shorter retry interval while waiting for `j/clients` to map our window on
    /// startup or immediately after a cross-monitor move.
    const PID_RETRY: std::time::Duration = std::time::Duration::from_millis(200);
    const MAX_PID_RETRIES: u8 = 5;

    fn pending_fast_retry(&self) -> bool {
        !self.pid_matched
            && self.fast_retries < Self::MAX_PID_RETRIES
            && self.last_description.is_some_and(|d| d.pq)
    }

    fn needs_refresh(
        &self,
        now: std::time::Instant,
        description: crate::window_platform::display::wayland::Description,
        refocused: bool,
        linear_float: bool,
    ) -> bool {
        // On SDR outputs `for_hyprland` ignores `monitor`, so IPC is needed only
        // once (to learn `j/version`) when presenting a linear float surface.
        if !description.pq {
            if !linear_float || self.scales_ref.is_some() {
                return false;
            }
            return self.last_read.is_none_or(|last| {
                now.duration_since(last) >= crate::window_platform::display::RECHECK
            });
        }
        let Some(last) = self.last_read else {
            return true;
        };
        if self.last_description != Some(description) || refocused {
            return true;
        }
        let elapsed = now.duration_since(last);
        if self.pending_fast_retry() && elapsed >= Self::PID_RETRY {
            return true;
        }
        elapsed >= crate::window_platform::display::RECHECK
    }

    fn refresh_with(
        &mut self,
        now: std::time::Instant,
        description: crate::window_platform::display::wayland::Description,
        refocused: bool,
        linear_float: bool,
        query_scales_ref: impl FnOnce() -> Option<bool>,
        query_monitor: impl FnOnce(
            bool,
        )
            -> Option<crate::window_platform::display::hyprland::WindowMonitor>,
    ) {
        let description_changed = self.last_description != Some(description);
        if !description.pq {
            if description_changed {
                self.monitor = None;
                self.pid_matched = false;
                self.fast_retries = 0;
                self.last_description = Some(description);
            }
            if linear_float
                && self.scales_ref.is_none()
                && self.needs_refresh(now, description, refocused, linear_float)
            {
                self.last_read = Some(now);
                if let Some(scales) = query_scales_ref() {
                    self.scales_ref = Some(scales);
                }
            }
            return;
        }
        if !self.needs_refresh(now, description, refocused, linear_float) {
            return;
        }
        if description_changed {
            self.fast_retries = 0;
        } else if !self.pid_matched && !refocused {
            self.fast_retries = self.fast_retries.saturating_add(1);
        }
        self.last_read = Some(now);
        self.last_description = Some(description);
        if linear_float
            && self.scales_ref.is_none()
            && let Some(scales) = query_scales_ref()
        {
            self.scales_ref = Some(scales);
        }
        match query_monitor(description.pq) {
            Some(found) => {
                self.monitor = found.monitor;
                self.pid_matched = found.pid_matched;
                if self.pid_matched {
                    self.fast_retries = 0;
                }
            }
            None => {
                // Preserve the last known calibration across transient IPC errors
                // when the output description has not changed, so the UI doesn't
                // flash dark or trigger a bogus HDR re-render.
                if description_changed {
                    self.monitor = None;
                }
                self.pid_matched = false;
            }
        }
    }
}

impl HeadroomReader {
    /// Whether the window has the focus this frame.
    pub(in crate::app) fn focus(&mut self, focused: bool) {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.refocused |= focused && !self.focused;
            self.focused = focused;
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = focused;
    }

    /// How soon the window should repaint next when polling display state:
    /// uses the shorter `PID_RETRY` interval while Hyprland's `j/clients` is
    /// still converging on this window's HDR monitor, and [`RECHECK`] otherwise.
    ///
    /// [`RECHECK`]: crate::window_platform::display::RECHECK
    pub(in crate::app) fn recheck_after(&self) -> std::time::Duration {
        #[cfg(target_os = "linux")]
        if self.hyprland.pending_fast_retry() {
            return HyprlandCache::PID_RETRY;
        }
        crate::window_platform::display::RECHECK
    }
}

#[cfg(windows)]
impl HeadroomReader {
    /// What Windows says about the window's display, asked again when the window
    /// reaches another display or Windows announces a change to the HDR switch or
    /// the SDR content brightness, which winit passes on no message for
    /// ([`Reading::outdated_by`]). A display that can show HDR is also asked
    /// again when the window gains the focus, as Chromium does: those settings
    /// are changed in another window, and Windows documents no notification of
    /// them. An SDR display isn't, since nothing about it can change there. Each
    /// read presents SDR white where Windows shows it
    /// (`WindowsHdr::scrgb_white`), and the 8-bit surface while HDR is off.
    ///
    /// [`Reading::outdated_by`]: crate::window_platform::display::Reading::outdated_by
    fn read(
        &mut self,
        frame: &eframe::Frame,
    ) -> Option<crate::window_platform::display::WindowsHdr> {
        use crate::window_platform::display;
        let now = display::Reading::of(display::monitor(frame));
        let refocused = std::mem::take(&mut self.refocused);
        let hdr = match self.windows {
            Some((last, hdr))
                if !last.outdated_by(&now, hdr.is_none())
                    && !(refocused && hdr.is_some_and(|h| h.supported)) =>
            {
                hdr
            }
            _ => {
                let hdr = display::windows_hdr(now.monitor());
                self.windows = Some((now, hdr));
                hdr
            }
        };
        // scRGB's 1.0 is 80 cd/m² with HDR on, darker than SDR white. While HDR is
        // off the window presents through the surface's 8-bit format, as before 0.5:
        // with a float surface on an SDR desktop, a GeForce under Windows 10
        // flickered the whole screen (#1126). The frame being drawn presents so.
        if let Some(state) = frame.wgpu_render_state() {
            state.present_sdr.store(
                !hdr.is_some_and(|h| h.on),
                std::sync::atomic::Ordering::Relaxed,
            );
            let output = eframe::egui_wgpu::LinearOutput {
                white: hdr.map_or(1., |h| h.scrgb_white()),
                black: 0.,
            };
            let mut current = state.linear_output.write();
            if *current != output {
                *current = output;
            }
        }
        hdr
    }
}

impl HeadroomReader {
    #[cfg(target_os = "linux")]
    fn read(&mut self, frame: &eframe::Frame) -> Option<f32> {
        use crate::window_platform::display::{hyprland, wayland};

        let description = self
            .wayland
            .get_or_insert_with(|| wayland::Surface::from_window(frame))
            .as_mut()?
            .description()?;
        let refocused = std::mem::take(&mut self.refocused);
        let render_state = frame.wgpu_render_state();
        let linear_float = render_state.is_some_and(|s| {
            extended_surface(s.target_format, s.target_color_space)
                && s.surface_format().0 == wgpu::TextureFormat::Rgba16Float
        });
        let cal = if hyprland::active() {
            let now = std::time::Instant::now();
            self.hyprland.refresh_with(
                now,
                description,
                refocused,
                linear_float,
                hyprland::scales_ext_linear_ref,
                |want_hdr| hyprland::window_monitor(std::process::id(), want_hdr),
            );
            let scrgb_ref_203 = render_state.is_some_and(|s| {
                let info = s.adapter.get_info();
                wayland::wsi_scrgb_reference_203(info.vendor, &info.driver, &info.driver_info)
            });
            wayland::SurfaceCalibration::for_hyprland(
                &description,
                self.hyprland.monitor.as_ref(),
                self.hyprland.scales_ref.unwrap_or(false),
                scrgb_ref_203,
            )
        } else {
            wayland::SurfaceCalibration::for_anchor(&description, wayland::Anchor::Reference)
        };
        // Scale SDR white and lift black on the linear float surface so the
        // interface matches neighboring sRGB windows.
        if let Some(state) = render_state {
            let output = eframe::egui_wgpu::LinearOutput {
                white: description.linear_white(cal),
                black: description.linear_black(cal),
            };
            let mut current = state.linear_output.write();
            if *current != output {
                *current = output;
            }
        }
        Some(description.headroom_with(cal))
    }
}

#[cfg(target_os = "macos")]
pub(in crate::app) fn paint(
    ui: &eframe::egui::Ui,
    frame: &eframe::Frame,
    device_rgb: bool,
    hdr_shown: bool,
) {
    use crate::window_platform::display::{Layer, Surface};
    use eframe::{egui, egui_wgpu};

    struct ColorSpace {
        surface: Surface,
        layer: Layer,
    }
    impl egui_wgpu::CallbackTrait for ColorSpace {
        fn paint(
            &self,
            _info: egui::PaintCallbackInfo,
            _pass: &mut wgpu::RenderPass<'static>,
            _resources: &egui_wgpu::CallbackResources,
        ) {
            self.surface.prepare(self.layer);
        }
    }
    let extended = frame
        .wgpu_render_state()
        .is_some_and(|s| extended_surface(s.target_format, s.target_color_space));
    if let Some(surface) = Surface::from_window(frame) {
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            ui.clip_rect(),
            ColorSpace {
                surface,
                layer: Layer {
                    device_rgb,
                    extended,
                    edr: hdr_shown,
                },
            },
        ));
    }
}

#[cfg(not(target_os = "macos"))]
pub(in crate::app) fn paint(
    _ui: &eframe::egui::Ui,
    _frame: &eframe::Frame,
    _device_rgb: bool,
    _hdr_shown: bool,
) {
}

#[cfg(test)]
mod tests {
    use super::{HdrDisplay, extended_surface};

    /// Off macOS a float surface shows values above 1 only when it is presented as
    /// linear extended sRGB: wgpu's `Auto` may resolve to plain sRGB, which clips.
    #[test]
    #[cfg(not(target_os = "macos"))]
    fn only_a_linear_float_surface_reaches_above_sdr_white() {
        use wgpu::{SurfaceColorSpace as Space, TextureFormat as Format};
        assert!(extended_surface(
            Format::Rgba16Float,
            Space::ExtendedSrgbLinear
        ));
        assert!(!extended_surface(Format::Rgba16Float, Space::Auto));
        assert!(!extended_surface(Format::Rgba16Float, Space::Srgb));
        assert!(!extended_surface(
            Format::Bgra8Unorm,
            Space::ExtendedSrgbLinear
        ));
    }

    /// On Linux the surface's format is chosen when the window opens, by whether a
    /// display shows HDR then: a display that shows it later needs a restart, and
    /// says so rather than that it can't.
    #[test]
    #[cfg(target_os = "linux")]
    fn an_hdr_display_on_an_8_bit_surface_asks_for_a_restart() {
        let hdr = HdrDisplay {
            headroom: 4.,
            potential: 4.,
            float_surface: true,
            ..HdrDisplay::default()
        };
        assert_eq!(hdr.unavailable(), None);
        assert_eq!(
            HdrDisplay {
                float_surface: false,
                ..hdr
            }
            .unavailable(),
            Some("HDR shows after RAWmakase restarts")
        );
        assert_eq!(
            HdrDisplay {
                headroom: 1.,
                potential: 1.,
                ..hdr
            }
            .unavailable(),
            Some("this display shows no HDR")
        );
    }

    /// macOS tags the float surface's layer extended sRGB itself.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_macos_float_surface_reaches_above_sdr_white() {
        use wgpu::{SurfaceColorSpace as Space, TextureFormat as Format};
        assert!(extended_surface(Format::Rgba16Float, Space::Auto));
        assert!(!extended_surface(Format::Bgra8Unorm, Space::Auto));
    }

    /// macOS reports no current headroom until a window asks for EDR, and the window
    /// asks only while it shows HDR: availability has to come from the display's
    /// potential headroom, or HDR would never be shown.
    #[test]
    fn hdr_is_available_from_the_displays_potential_before_edr_is_asked_for() {
        let before_edr = HdrDisplay {
            headroom: 1.,
            potential: 16.,
            float_surface: true,
            ..HdrDisplay::default()
        };
        assert!(before_edr.available());
        assert!(
            !HdrDisplay {
                float_surface: false,
                ..before_edr
            }
            .available()
        );
        assert!(
            !HdrDisplay {
                potential: 1.,
                ..before_edr
            }
            .available()
        );
    }

    /// A display that could show HDR with Windows' HDR switch off says where to turn
    /// it on, whether or not the window's surface could show it yet.
    #[test]
    fn a_display_with_hdr_switched_off_says_so() {
        let off = HdrDisplay {
            hdr_switched_off: true,
            ..HdrDisplay::default()
        };
        assert_eq!(
            off.unavailable(),
            Some("HDR is off in Windows' display settings")
        );
        assert_eq!(
            HdrDisplay {
                float_surface: true,
                ..off
            }
            .unavailable(),
            Some("HDR is off in Windows' display settings")
        );
        assert_eq!(
            HdrDisplay::default().unavailable(),
            Some("this display shows no HDR")
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn hyprland_cache_skips_sdr_ipc_bounds_pid_retries_and_survives_transient_errors() {
        use super::{HeadroomReader, HyprlandCache};
        use crate::window_platform::display::{
            RECHECK,
            hyprland::{MonitorSdr, WindowMonitor},
            wayland::Description,
        };

        let hdr = Description {
            min: 0.0003,
            reference: 203,
            max: 455,
            target_max: Some(455),
            pq: true,
        };
        let sdr = Description {
            min: 0.2,
            reference: 80,
            max: 80,
            target_max: Some(80),
            pq: false,
        };
        let dp3 = MonitorSdr {
            id: 0,
            name: "DP-3".to_string(),
            hdr_preset: true,
            sdr_min_nits: Some(0.),
            sdr_max_nits: Some(450.),
            focused: true,
        };
        let t0 = std::time::Instant::now();

        // 1. SDR output on an 8-bit surface never queries IPC.
        let mut sdr_cache = HyprlandCache::default();
        sdr_cache.refresh_with(
            t0,
            sdr,
            false,
            false,
            || panic!("j/version must not be queried on an 8-bit SDR surface"),
            |_| panic!("window_monitor must not be queried on an SDR output"),
        );
        assert!(!sdr_cache.pending_fast_retry());

        // 2. Transient j/version failure does not latch `scales_ref = Some(false)`,
        //    and transient window_monitor failure preserves cached monitor on same description.
        let mut reader = HeadroomReader::default();
        reader.hyprland.refresh_with(
            t0,
            hdr,
            false,
            true,
            || None,
            |_| {
                Some(WindowMonitor {
                    monitor: Some(dp3.clone()),
                    pid_matched: true,
                })
            },
        );
        assert_eq!(reader.hyprland.scales_ref, None);
        assert_eq!(reader.hyprland.monitor, Some(dp3.clone()));
        assert_eq!(reader.recheck_after(), RECHECK);

        // Steady state within RECHECK does not hit IPC.
        reader.hyprland.refresh_with(
            t0 + RECHECK / 2,
            hdr,
            false,
            true,
            || panic!("unexpected refresh before RECHECK"),
            |_| panic!("unexpected refresh before RECHECK"),
        );

        // On RECHECK, transient window_monitor None preserves dp3; j/version now succeeds.
        reader
            .hyprland
            .refresh_with(t0 + RECHECK, hdr, false, true, || Some(true), |_| None);
        assert_eq!(reader.hyprland.scales_ref, Some(true));
        assert_eq!(reader.hyprland.monitor, Some(dp3.clone()));
        assert!(reader.hyprland.pending_fast_retry());
        assert_eq!(reader.recheck_after(), HyprlandCache::PID_RETRY);

        // 3. Unmatched PID fast retries are bounded to MAX_PID_RETRIES, then back off to RECHECK.
        let mut t = t0 + RECHECK;
        for _ in 0..HyprlandCache::MAX_PID_RETRIES {
            t += HyprlandCache::PID_RETRY;
            reader.hyprland.refresh_with(
                t,
                hdr,
                false,
                true,
                || panic!("j/version already latched"),
                |_| {
                    Some(WindowMonitor {
                        monitor: Some(dp3.clone()),
                        pid_matched: false,
                    })
                },
            );
        }
        assert!(!reader.hyprland.pending_fast_retry());
        assert_eq!(reader.recheck_after(), RECHECK);
        // Further ticks at PID_RETRY do not query IPC until RECHECK elapses.
        reader.hyprland.refresh_with(
            t + HyprlandCache::PID_RETRY,
            hdr,
            false,
            true,
            || panic!("j/version already latched"),
            |_| panic!("must back off to RECHECK after MAX_PID_RETRIES"),
        );

        // 4. Moving to SDR clears cached monitor and skips window_monitor IPC.
        reader.hyprland.refresh_with(
            t + HyprlandCache::PID_RETRY + std::time::Duration::from_millis(10),
            sdr,
            false,
            true,
            || panic!("j/version already latched"),
            |_| panic!("window_monitor must not be queried on an SDR output"),
        );
        assert_eq!(reader.hyprland.monitor, None);
        assert!(!reader.hyprland.pending_fast_retry());
        assert_eq!(reader.recheck_after(), RECHECK);
    }

    /// A backend that presents a float surface only as plain sRGB (wgpu's OpenGL, or a
    /// Vulkan driver without extended sRGB) can't show HDR however often RAWmakase
    /// restarts, nor with Windows' switch on: it says so instead.
    #[test]
    fn a_backend_presenting_floats_as_sdr_says_so() {
        let sdr_backend = HdrDisplay {
            headroom: 4.,
            potential: 4.,
            sdr_float_surface: true,
            ..HdrDisplay::default()
        };
        let why = Some("the graphics backend shows no HDR");
        assert_eq!(sdr_backend.unavailable(), why);
        assert_eq!(
            HdrDisplay {
                hdr_switched_off: true,
                ..sdr_backend
            }
            .unavailable(),
            why
        );
    }
}
