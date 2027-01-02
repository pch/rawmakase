//! Declare the desktop surface's pixel color space to the macOS compositor,
//! and find the display profile the system assigns to a window's display.

/// What the system says about the display a window is on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum SystemDisplay {
    /// No profile is known; sRGB pixels are shown as they are (Linux).
    #[default]
    Unknown,
    /// The compositor converts sRGB to the display itself: macOS, and Windows
    /// with automatic color management or HDR on.
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    Managed,
    /// The display's ICC profile, which nothing else applies (Windows).
    #[cfg_attr(not(windows), allow(dead_code))]
    Profile(std::path::PathBuf),
}

/// The display a window is on, compared to notice the window reaching another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Monitor(isize);

#[cfg(windows)]
pub(crate) mod changes;

#[cfg(target_os = "linux")]
pub(crate) mod hyprland;

/// How often the window reads its display again where the system announces no
/// change to it: everywhere but Windows, and there while [`changes_announced`]
/// is false.
pub(crate) const RECHECK: std::time::Duration = std::time::Duration::from_secs(2);

/// When the system's description of a window's display was read, to tell
/// whether to read it again.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reading {
    monitor: Monitor,
    /// How many changes the system had announced then.
    changes: u64,
    at: std::time::Instant,
}

impl Reading {
    /// A reading of `monitor` now.
    #[allow(dead_code)]
    pub(crate) fn of(monitor: Monitor) -> Self {
        Self::of_at(monitor, std::time::Instant::now())
    }
    /// A reading of `monitor` stamped at `now`.
    pub(crate) fn of_at(monitor: Monitor, now: std::time::Instant) -> Self {
        Self {
            monitor,
            changes: change_count(),
            at: now,
        }
    }
    pub(crate) fn monitor(&self) -> Monitor {
        self.monitor
    }
    /// Whether what was read at `self` may be out of date by `now`: the window
    /// reached another display, the system announced a change, or [`RECHECK`]
    /// passed where the system announces none or the read `failed`, which
    /// may have been passing (a display connected while it was asked).
    pub(crate) fn outdated_by(&self, now: &Self, failed: bool) -> bool {
        self.outdated_with(now, changes_announced() && !failed)
    }
    fn outdated_with(&self, now: &Self, announced: bool) -> bool {
        self.monitor != now.monitor
            || self.changes != now.changes
            || (!announced && now.at.duration_since(self.at) >= RECHECK)
    }
}

/// Whether the system announces every change to how its displays show color
/// (Windows, once `changes::watch` watches them all), so that nothing reads
/// them on a timer.
pub(crate) fn changes_announced() -> bool {
    #[cfg(windows)]
    {
        changes::announced()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether a linear float surface on this session needs periodic rechecking for
/// compositor SDR-white changes that Wayland's color-management feedback does not
/// announce (Hyprland's `sdr_max_luminance` / `sdr_min_luminance`).
pub(crate) fn hyprland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        hyprland::active()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn change_count() -> u64 {
    #[cfg(windows)]
    {
        changes::count()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

#[cfg(windows)]
pub(crate) fn monitor(window: &impl winit::raw_window_handle::HasWindowHandle) -> Monitor {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use winit::raw_window_handle::RawWindowHandle;
    let Ok(handle) = window.window_handle() else {
        return Monitor(0);
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Monitor(0);
    };
    // SAFETY: the caller holds the live window handle.
    Monitor(unsafe { MonitorFromWindow(handle.hwnd.get() as _, MONITOR_DEFAULTTONEAREST) } as isize)
}

#[cfg(not(windows))]
pub(crate) fn monitor(_window: &impl winit::raw_window_handle::HasWindowHandle) -> Monitor {
    Monitor(0)
}

/// The system's color management of `monitor`.
pub(crate) fn system_display(monitor: Monitor) -> SystemDisplay {
    #[cfg(target_os = "macos")]
    {
        let _ = monitor;
        SystemDisplay::Managed
    }
    #[cfg(windows)]
    {
        windows::system_display(monitor.0)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = monitor;
        SystemDisplay::Unknown
    }
}

/// What Windows reports about HDR on a display. Only the query is Windows's; the
/// arithmetic here is plain, so it is tested on every platform.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct WindowsHdr {
    /// HDR is on (Windows' "Use HDR"): the desktop is composed in scRGB and sent
    /// to the display as HDR10, so the output's color space is BT.2100 PQ.
    pub(crate) on: bool,
    /// HDR could be turned on for the display in Windows' settings.
    pub(crate) supported: bool,
    /// Where SDR content's white sits, in cd/m² (Windows' "SDR content
    /// brightness"); 80 with HDR off.
    pub(crate) sdr_white_nits: f32,
    /// The display's peak luminance, in cd/m², as its EDID gives it to DXGI; 0
    /// when it gives none.
    pub(crate) peak_nits: f32,
}

/// DXGI's description of the output showing a display.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
struct OutputColor {
    /// The output's color space is BT.2100 PQ: Microsoft's guidance for HDR on.
    hdr: bool,
    /// The display's peak luminance, in cd/m²; 0 when its EDID gives none.
    peak_nits: f32,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl WindowsHdr {
    /// scRGB's 1.0, in cd/m².
    const SCRGB_ONE_NITS: f32 = 80.;

    /// What Windows reports, from its display configuration's `hdr_supported`
    /// (`None` when it couldn't be asked) and `sdr_white_nits`, and from DXGI's
    /// `output`. `output`, which creates a DXGI factory and reads every adapter's
    /// outputs, is asked only for a display that may show HDR. Doing that every
    /// few seconds on an SDR display was first suspected in a whole-screen
    /// flicker on an NVIDIA GeForce under Windows 10 (#1126); the window now
    /// reads this only when Windows announces a change (`changes`).
    fn from_parts(
        hdr_supported: Option<bool>,
        sdr_white_nits: f32,
        output: impl FnOnce() -> Option<OutputColor>,
    ) -> Self {
        let output = if hdr_supported == Some(false) {
            None
        } else {
            output()
        };
        let on = output.is_some_and(|o| o.hdr);
        Self {
            on,
            supported: on || hdr_supported == Some(true),
            sdr_white_nits,
            peak_nits: output.map_or(0., |o| o.peak_nits),
        }
    }
    /// How far above SDR white the display shows light, as a linear factor (1 with
    /// HDR off, or when the display gives no usable peak).
    pub(crate) fn headroom(&self) -> f32 {
        let (peak, white) = (self.peak_nits, self.sdr_white_nits);
        if self.on && white > 0. && peak.is_finite() && white.is_finite() {
            (peak / white).max(1.)
        } else {
            1.
        }
    }
    /// The scRGB value SDR white is presented at. With HDR on, scRGB 1.0 is 80
    /// cd/m², not the user's SDR white, which is usually brighter; with HDR off,
    /// Windows shows scRGB 1.0 as the display's white.
    pub(crate) fn scrgb_white(&self) -> f32 {
        let white = self.sdr_white_nits;
        if self.on && white > 0. && white.is_finite() {
            white / Self::SCRGB_ONE_NITS
        } else {
            1.
        }
    }
}

/// What Windows reports about HDR on `monitor`, or `None` when it can't be asked.
#[cfg(windows)]
pub(crate) fn windows_hdr(monitor: Monitor) -> Option<WindowsHdr> {
    windows::hdr(monitor.0)
}

/// Whether any display the desktop shows on can show HDR, its switch on or not.
#[cfg(windows)]
pub(crate) fn any_display_supports_hdr() -> bool {
    windows::any_display(|color| color.hdr_supported)
}

/// Whether any display the desktop shows on has HDR on.
#[cfg(windows)]
pub(crate) fn any_display_has_hdr_on() -> bool {
    windows::any_display(|color| color.hdr_on)
}

#[cfg(windows)]
mod windows {
    use super::{SystemDisplay, WindowsHdr};
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
        QueryDisplayConfig,
    };
    use windows_sys::Win32::Foundation::LUID;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateDCW, DeleteDC, GetMonitorInfoW, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    use windows_sys::Win32::UI::ColorSystem::GetICMProfileW;

    pub(super) fn system_display(monitor: isize) -> SystemDisplay {
        let Some(device) = gdi_device(monitor) else {
            return SystemDisplay::Unknown;
        };
        if target(&device)
            .and_then(advanced_color)
            .is_some_and(|c| c.active)
        {
            SystemDisplay::Managed
        } else {
            profile(&device).map_or(SystemDisplay::Unknown, SystemDisplay::Profile)
        }
    }

    pub(super) fn hdr(monitor: isize) -> Option<WindowsHdr> {
        let device = gdi_device(monitor)?;
        let target = target(&device)?;
        let hdr_supported = advanced_color(target).map(|c| c.hdr_supported);
        let sdr_white_nits = sdr_white_nits(target).unwrap_or(80.);
        Some(WindowsHdr::from_parts(
            hdr_supported,
            sdr_white_nits,
            || dxgi::output(monitor),
        ))
    }

    /// Whether what Windows says of any active display's color passes `has`.
    pub(super) fn any_display(has: impl Fn(AdvancedColor) -> bool) -> bool {
        active_paths().is_some_and(|paths| {
            paths.iter().any(|path| {
                let target = Target(path.targetInfo.adapterId, path.targetInfo.id);
                advanced_color(target).is_some_and(&has)
            })
        })
    }

    /// The GDI name of `monitor`'s display, e.g. `\\.\DISPLAY1`.
    fn gdi_device(monitor: isize) -> Option<[u16; 32]> {
        let monitor = monitor as HMONITOR;
        if monitor.is_null() {
            return None;
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a MONITORINFOEXW with its size set, as asked.
        (unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) } != 0)
            .then_some(info.szDevice)
    }

    /// The ICC profile Windows assigns to the display `device`, e.g. `\\.\DISPLAY1`.
    fn profile(device: &[u16; 32]) -> Option<std::path::PathBuf> {
        // SAFETY: `device` is the NUL-terminated name GetMonitorInfoW returned.
        let dc = unsafe {
            CreateDCW(
                device.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if dc.is_null() {
            return None;
        }
        let mut name = vec![0u16; 1024];
        let mut size = name.len() as u32;
        // SAFETY: `size` is the buffer's length in characters; the DC is ours.
        let found = unsafe {
            let found = GetICMProfileW(dc, &mut size, name.as_mut_ptr()) != 0;
            DeleteDC(dc);
            found
        };
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        (found && len > 0).then(|| std::ffi::OsString::from_wide(&name[..len]).into())
    }

    /// Windows 11 24H2's DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2, which
    /// windows-sys 0.61 does not have yet.
    #[repr(C)]
    #[derive(Default)]
    struct AdvancedColor2 {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        value: u32,
        color_encoding: i32,
        bits_per_color_channel: u32,
        active_color_mode: i32,
    }
    const GET_ADVANCED_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE = 15;

    /// A display path's target: its adapter and id.
    #[derive(Clone, Copy)]
    struct Target(LUID, u32);

    fn header(
        kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
        size: usize,
        adapter: LUID,
        id: u32,
    ) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
        DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: kind,
            size: size as u32,
            adapterId: adapter,
            id,
        }
    }

    /// The target of the active path whose source is the display `device`.
    fn target(device: &[u16; 32]) -> Option<Target> {
        let name = |s: &[u16]| s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())].to_vec();
        active_paths()?.into_iter().find_map(|path| {
            let source = &path.sourceInfo;
            let mut source_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: header(
                    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                    source.adapterId,
                    source.id,
                ),
                ..Default::default()
            };
            // SAFETY: each request is the structure its header names, with its size.
            (unsafe { DisplayConfigGetDeviceInfo(&mut source_name.header) } == 0
                && name(&source_name.viewGdiDeviceName) == name(device))
            .then_some(Target(path.targetInfo.adapterId, path.targetInfo.id))
        })
    }

    pub(super) struct AdvancedColor {
        /// Windows converts sRGB to the display itself: automatic color
        /// management, or HDR.
        active: bool,
        /// The display can show HDR, on or not.
        pub(super) hdr_supported: bool,
        /// HDR is on.
        pub(super) hdr_on: bool,
    }
    /// `active_color_mode` with HDR on (`DISPLAYCONFIG_ADVANCED_COLOR_MODE_HDR`).
    const COLOR_MODE_HDR: i32 = 2;

    fn advanced_color(Target(adapter, id): Target) -> Option<AdvancedColor> {
        let mut info = AdvancedColor2 {
            header: header(
                GET_ADVANCED_COLOR_INFO_2,
                size_of::<AdvancedColor2>(),
                adapter,
                id,
            ),
            ..Default::default()
        };
        // SAFETY: as above.
        if unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } == 0 {
            // advancedColorActive; highDynamicRangeSupported.
            return Some(AdvancedColor {
                active: info.value & 0b10 != 0,
                hdr_supported: info.value & 0b1_0000 != 0,
                hdr_on: info.active_color_mode == COLOR_MODE_HDR,
            });
        }
        // Before 24H2: advancedColorSupported, then advancedColorEnabled (HDR) or
        // wideColorEnforced (ACM).
        let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(),
                adapter,
                id,
            ),
            ..Default::default()
        };
        // SAFETY: as above; the union is a plain bit field.
        if unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } != 0 {
            return None;
        }
        let value = unsafe { info.Anonymous.value };
        Some(AdvancedColor {
            active: value & 0b110 != 0,
            hdr_supported: value & 0b1 != 0,
            hdr_on: value & 0b110 == 0b10,
        })
    }

    /// Windows' SDR content white for the target, in cd/m².
    fn sdr_white_nits(Target(adapter, id): Target) -> Option<f32> {
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
                adapter,
                id,
            ),
            ..Default::default()
        };
        // SAFETY: as above.
        (unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0)
            // In thousandths of 80 cd/m².
            .then_some(white.SDRWhiteLevel as f32 / 1000. * 80.)
    }

    fn active_paths() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
        // A display connected between the two calls needs bigger buffers, which
        // QueryDisplayConfig says with ERROR_INSUFFICIENT_BUFFER; ask again then,
        // as Microsoft's remarks on it suggest.
        const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
        for _ in 0..3 {
            let (mut path_count, mut mode_count) = (0, 0);
            // SAFETY: the counts are written; then the buffers have those lengths.
            unsafe {
                if GetDisplayConfigBufferSizes(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut path_count,
                    &mut mode_count,
                ) != 0
                {
                    return None;
                }
                let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
                let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
                match QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut path_count,
                    paths.as_mut_ptr(),
                    &mut mode_count,
                    modes.as_mut_ptr(),
                    std::ptr::null_mut(),
                ) {
                    0 => {
                        paths.truncate(path_count as usize);
                        return Some(paths);
                    }
                    ERROR_INSUFFICIENT_BUFFER => continue,
                    _ => return None,
                }
            }
        }
        None
    }

    /// DXGI's description of a display, through the COM interfaces windows-sys
    /// has no vtables for.
    mod dxgi {
        use super::super::OutputColor;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
        use windows::core::Interface;

        /// The output showing `monitor`, among every adapter's.
        pub(super) fn output(monitor: isize) -> Option<OutputColor> {
            // SAFETY: plain COM calls on interfaces this function owns.
            unsafe {
                let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
                for a in 0.. {
                    let adapter = factory.EnumAdapters1(a).ok()?;
                    for o in 0.. {
                        let Ok(output) = adapter.EnumOutputs(o) else {
                            break;
                        };
                        let Ok(output) = output.cast::<IDXGIOutput6>() else {
                            continue;
                        };
                        let Ok(desc) = output.GetDesc1() else {
                            continue;
                        };
                        if desc.Monitor.0 as isize == monitor {
                            return Some(OutputColor {
                                hdr: desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                                peak_nits: desc.MaxLuminance,
                            });
                        }
                    }
                }
                None
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) struct Surface(dispatch2::MainThreadBound<objc2::rc::Retained<objc2_app_kit::NSView>>);

#[cfg(target_os = "macos")]
impl Surface {
    pub(crate) fn from_window(
        window: &impl winit::raw_window_handle::HasWindowHandle,
    ) -> Option<Self> {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSView;
        use winit::raw_window_handle::RawWindowHandle;

        let main_thread = MainThreadMarker::new()?;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        // SAFETY: the caller holds the live window handle and we checked that this
        // is AppKit's main thread. The view is borrowed only for this call.
        let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
        use objc2::Message;
        Some(Self(dispatch2::MainThreadBound::new(
            view.retain(),
            main_thread,
        )))
    }

    /// Called while painting, after wgpu has had its last chance to reconfigure.
    /// `layer` says how the surface's pixels are to be read (see [`Layer`]).
    pub(crate) fn prepare(&self, layer: Layer) {
        let Some(main_thread) = objc2::MainThreadMarker::new() else {
            return;
        };
        // Look up the current layer; surface recovery can replace it.
        if let Some(root) = self.0.get(main_thread).layer() {
            prepare_and_remember(&root, layer);
        }
    }
    /// How far above SDR white the window's display can show light, as linear
    /// factors over SDR white (1 on an SDR display): `(now, potential)`. `now` is
    /// macOS's `maximumExtendedDynamicRangeColorComponentValue`, which stays 1 until a
    /// layer asks for EDR and then follows the display's brightness and other HDR
    /// content; `potential` is `maximumPotentialExtendedDynamicRangeColorComponentValue`,
    /// what the display can reach at all.
    pub(crate) fn headroom(&self) -> (f32, f32) {
        let Some(main_thread) = objc2::MainThreadMarker::new() else {
            return (1., 1.);
        };
        let view = self.0.get(main_thread);
        view.window()
            .and_then(|w| w.screen())
            .map_or((1., 1.), |s| {
                (
                    (s.maximumExtendedDynamicRangeColorComponentValue() as f32).max(1.),
                    (s.maximumPotentialExtendedDynamicRangeColorComponentValue() as f32).max(1.),
                )
            })
    }
}

#[cfg(target_os = "macos")]
thread_local! {
    /// The root layer and declaration [`Surface::prepare`] last applied, for
    /// [`prepare_again`]. Weak, so a closed window's layers are not kept alive.
    static LAST_PREPARED: std::cell::Cell<
        Option<(objc2::rc::Weak<objc2_quartz_core::CALayer>, Layer)>,
    > = const { std::cell::Cell::new(None) };
}

#[cfg(target_os = "macos")]
fn prepare_and_remember(root: &objc2::rc::Retained<objc2_quartz_core::CALayer>, layer: Layer) {
    prepare_layer(root, layer);
    LAST_PREPARED.set(Some((objc2::rc::Weak::from_retained(root), layer)));
}

/// Applies the last declaration [`Surface::prepare`] made again. Called right
/// after eframe handles a window event, before control returns to AppKit.
///
/// egui-wgpu reconfigures the surface on every resize with wgpu's `Auto` color
/// space. For a float surface wgpu resolves that to extended *linear* sRGB and
/// turns EDR on. The paint callback puts the declaration back only in the next
/// frame, and during a live resize Core Animation can show the window in
/// between: once, with its sRGB-encoded pixels read as linear, so washed out.
#[cfg(target_os = "macos")]
pub(crate) fn prepare_again() {
    let Some((root, layer)) = LAST_PREPARED.take() else {
        return;
    };
    if let Some(live) = root.load() {
        prepare_layer(&live, layer);
    }
    LAST_PREPARED.set(Some((root, layer)));
}

/// How the window surface's pixels are read on macOS.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layer {
    /// The pixels are already in the monitor's device RGB (a manual monitor
    /// transform): no color space, so nothing converts them twice.
    pub(crate) device_rgb: bool,
    /// The surface holds 16-bit floats: tagged extended sRGB, whose values above 1
    /// are light above SDR white; egui writes sRGB-encoded values to it either way.
    pub(crate) extended: bool,
    /// Asks the compositor for extended dynamic range: an HDR photo is shown.
    pub(crate) edr: bool,
}

#[cfg(target_os = "macos")]
fn prepare_layer(layer: &objc2_quartz_core::CALayer, mode: Layer) {
    use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedSRGB, kCGColorSpaceSRGB};

    // wgpu-hal 30.0.1 resets sRGB surfaces to nil, which means device RGB,
    // not sRGB. Tagging the layer lets Core Animation match the current display.
    // A manual monitor transform already outputs device RGB, so keep nil there.
    let space = (!mode.device_rgb).then(|| {
        // SAFETY: these constants are available on every supported macOS version.
        let name = if mode.extended {
            unsafe { kCGColorSpaceExtendedSRGB }
        } else {
            unsafe { kCGColorSpaceSRGB }
        };
        CGColorSpace::with_name(Some(name)).expect("macOS provides the sRGB color spaces")
    });
    tag_layers(
        layer,
        space.as_deref(),
        mode.edr && mode.extended && !mode.device_rgb,
    );
}

#[cfg(target_os = "macos")]
fn tag_layers(
    layer: &objc2_quartz_core::CALayer,
    space: Option<&objc2_core_graphics::CGColorSpace>,
    edr: bool,
) {
    use objc2_quartz_core::CAMetalLayer;

    // raw-window-metal normally installs a sublayer beneath the view's layer.
    if let Some(metal) = layer.downcast_ref::<CAMetalLayer>() {
        if metal.colorspace().as_deref() != space {
            metal.setColorspace(space);
        }
        if metal.wantsExtendedDynamicRangeContent() != edr {
            metal.setWantsExtendedDynamicRangeContent(edr);
        }
    }
    // SAFETY: AppKit layers are visited on the main thread, with no concurrent
    // hierarchy mutation. Tests use isolated layers owned by their test thread.
    if let Some(children) = unsafe { layer.sublayers() } {
        for child in children {
            tag_layers(&child, space, edr);
        }
    }
}

/// What a Wayland compositor says about the light a window's display shows, through
/// the color-management protocol (`wp_color_manager_v1`).
///
/// Only reading: the compositor's image description of a surface (its preferred one)
/// or of an output. The window's own surface is tagged by Mesa's Vulkan WSI from the
/// swapchain's color space (linear extended sRGB on a float surface). Mesa holds a
/// `wp_color_management_surface_v1` on the window for the swapchain's whole life, so
/// asking for a second one here would be a protocol error that ends the connection.
#[cfg(target_os = "linux")]
pub(crate) mod wayland {
    use wayland_client::{
        Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
        protocol::{wl_output::WlOutput, wl_registry::WlRegistry},
    };
    use wayland_protocols::wp::color_management::v1::client::{
        wp_color_management_output_v1::WpColorManagementOutputV1,
        wp_color_management_surface_feedback_v1::{
            self as feedback, WpColorManagementSurfaceFeedbackV1,
        },
        wp_color_manager_v1::{TransferFunction, WpColorManagerV1},
        wp_image_description_info_v1::{self as info, WpImageDescriptionInfoV1},
        wp_image_description_v1::{self as description, WpImageDescriptionV1},
    };

    /// The luminances of an image description, in cd/m².
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(crate) struct Description {
        /// The primary color volume's minimum: black.
        pub(crate) min: f32,
        /// Reference white: where the output shows SDR white.
        pub(crate) reference: u32,
        /// The primary color volume's maximum.
        pub(crate) max: u32,
        /// The most the display reaches, when the description says.
        pub(crate) target_max: Option<u32>,
        /// PQ, whose nominal maximum is always 10000 cd/m², whatever the display.
        pub(crate) pq: bool,
    }

    /// Where a compositor shows a linear surface's 1.0, which is where the interface's
    /// SDR white lands: Mesa declares the window's linear surface with no luminances,
    /// and compositors read that differently.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Anchor {
        /// At the output's reference white, as the protocol's default luminances
        /// (reference white at the maximum) have it.
        Reference,
        /// At 80 cd/m², in absolute terms, whatever the output: Hyprland 0.56 takes an
        /// undescribed linear surface for Windows' scRGB. Its sRGB windows' white is at
        /// `sdr_max_luminance`, 80 cd/m² unless the monitor sets another, so the
        /// interface matches them then.
        Nits80,
    }

    impl Anchor {
        /// The anchor of the compositor this session runs under.
        pub(crate) fn of_session() -> Self {
            if super::hyprland::active() {
                Self::Nits80
            } else {
                Self::Reference
            }
        }
    }

    /// How the compositor maps a linear extended-sRGB surface (`1.0`) and ordinary
    /// sRGB windows on the current output, in cd/m².
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) struct SurfaceCalibration {
        /// Luminance of linear `1.0` on the window's `ExtendedSrgbLinear` surface.
        pub(crate) linear_one_nits: f32,
        /// Where the compositor displays an ordinary sRGB window's white (`1.0`).
        pub(crate) sdr_white_nits: f32,
        /// Where the compositor displays an ordinary sRGB window's black (`0.0`).
        pub(crate) sdr_black_nits: f32,
    }

    /// Whether the Vulkan WSI for this adapter declares scRGB reference white
    /// (`203 cd/m²`) on `VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT`:
    /// - NVIDIA's proprietary Vulkan driver calls `set_luminances(0, 80, 203)`.
    /// - Mesa 27.0+ calls `create_windows_scrgb()` when advertised (Hyprland
    ///   advertises it and assigns `reference = 203`).
    /// - Earlier Mesa omits `set_luminances`, leaving Hyprland's default `80 cd/m²`.
    pub(crate) fn wsi_scrgb_reference_203(vendor: u32, driver: &str, driver_info: &str) -> bool {
        if vendor == 0x10de && driver.eq_ignore_ascii_case("NVIDIA") {
            return true;
        }
        mesa_version(driver_info).is_some_and(|v| v >= (27, 0))
    }

    fn mesa_version(driver_info: &str) -> Option<(u32, u32)> {
        let idx = driver_info.find("Mesa ")?;
        let rest = &driver_info[idx + "Mesa ".len()..];
        let token = rest.split_whitespace().next()?;
        let mut parts = token.split('.');
        let major = parts.next()?.parse::<u32>().ok()?;
        let minor = parts
            .next()?
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()?;
        Some((major, minor))
    }

    impl SurfaceCalibration {
        /// Default calibration when only the compositor's session anchor is known.
        pub(crate) fn for_anchor(desc: &Description, anchor: Anchor) -> Self {
            let white = match anchor {
                Anchor::Reference => desc.reference as f32,
                Anchor::Nits80 => 80.,
            };
            Self {
                linear_one_nits: white,
                sdr_white_nits: white,
                sdr_black_nits: desc.min,
            }
        }

        /// Calibration on Hyprland, combining the output's Wayland description,
        /// the monitor's IPC SDR settings, Hyprland's `EXT_LINEAR` reference-white
        /// scaling (`scales_ref`, Hyprland 0.58+), and whether the swapchain's
        /// Vulkan WSI declares scRGB reference white 203 (`scrgb_ref_203`; see
        /// [`wsi_scrgb_reference_203`]).
        pub(crate) fn for_hyprland(
            desc: &Description,
            monitor: Option<&super::hyprland::MonitorSdr>,
            scales_ref: bool,
            scrgb_ref_203: bool,
        ) -> Self {
            let linear_one_nits = if scales_ref {
                let src_ref = if scrgb_ref_203 { 203. } else { 80. };
                let dst_ref = if desc.reference > 0 {
                    desc.reference as f32
                } else {
                    80.
                };
                80. * (dst_ref / src_ref)
            } else {
                80.
            };
            // Hyprland applies `sdr_max_luminance` and `sdr_min_luminance` to sRGB
            // windows only on HDR outputs (`isSDR2HDR`). On SDR outputs sRGB white
            // stays at 80 cd/m² and black at the output's minimum.
            let (sdr_white_nits, sdr_black_nits) = if desc.pq {
                match monitor.filter(|m| m.hdr_preset) {
                    Some(m) => (
                        m.sdr_max_nits.unwrap_or(80.),
                        m.sdr_min_nits.unwrap_or(desc.min),
                    ),
                    None => (80., desc.min),
                }
            } else {
                (80., desc.min)
            };
            Self {
                linear_one_nits,
                sdr_white_nits,
                sdr_black_nits,
            }
        }
    }

    impl Description {
        /// The most the display reaches: its target luminance, or else the maximum
        /// unless that is PQ's nominal 10000 cd/m², which says nothing of the display.
        fn reach(&self) -> Option<f32> {
            match self.target_max.filter(|&t| t > 0) {
                Some(target) => Some(target as f32),
                None if self.pq && self.max >= 10000 => None,
                None => Some(self.max as f32),
            }
        }

        /// How far above SDR white the display shows light under `cal`, as a linear
        /// factor (1 = none).
        pub(crate) fn headroom_with(&self, cal: SurfaceCalibration) -> f32 {
            let white = cal.sdr_white_nits;
            match self.reach() {
                Some(reach) if white > 0. && white.is_finite() => (reach / white).max(1.),
                _ => 1.,
            }
        }

        /// How far above the interface's white the display shows light, as a linear
        /// factor (1 = none).
        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn headroom(&self, anchor: Anchor) -> f32 {
            self.headroom_with(SurfaceCalibration::for_anchor(self, anchor))
        }

        /// The linear surface value SDR white must be presented at so the interface
        /// matches neighboring sRGB windows under `cal`.
        pub(crate) fn linear_white(&self, cal: SurfaceCalibration) -> f32 {
            if cal.linear_one_nits > 0.
                && cal.sdr_white_nits > 0.
                && cal.linear_one_nits.is_finite()
                && cal.sdr_white_nits.is_finite()
            {
                cal.sdr_white_nits / cal.linear_one_nits
            } else {
                1.
            }
        }

        /// The linear surface value SDR black must be presented at under `cal`,
        /// clamped below [`Self::linear_white`] so output never inverts.
        pub(crate) fn linear_black(&self, cal: SurfaceCalibration) -> f32 {
            let white = self.linear_white(cal);
            if cal.linear_one_nits > 0.
                && cal.sdr_black_nits >= 0.
                && cal.linear_one_nits.is_finite()
                && cal.sdr_black_nits.is_finite()
            {
                let black = cal.sdr_black_nits / cal.linear_one_nits;
                if black < white { black } else { 0. }
            } else {
                0.
            }
        }

        /// The output's black as a fraction of the interface's white: where a linear
        /// surface's black has to be for the interface to look as it does on an sRGB
        /// surface.
        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn black(&self, anchor: Anchor) -> f32 {
            self.linear_black(SurfaceCalibration::for_anchor(self, anchor))
        }
    }

    /// The preferred image description of a window's surface, which the compositor
    /// changes when the window moves to another output or the output changes (HDR
    /// turned on or off, a new SDR brightness). It is read on winit's connection, in
    /// a queue of its own that winit's reads fill and [`Surface::description`] drains.
    pub(crate) struct Surface {
        queue: EventQueue<State>,
        state: State,
    }

    #[derive(Default)]
    struct State {
        manager: Option<WpColorManagerV1>,
        feedback: Option<WpColorManagementSurfaceFeedbackV1>,
        /// The description being read; complete at its info's `done`.
        reading: Description,
        description: Option<Description>,
    }

    impl Surface {
        /// `None` off Wayland, or when the compositor has no color management.
        pub(crate) fn from_window(
            window: &(
                 impl winit::raw_window_handle::HasWindowHandle
                 + winit::raw_window_handle::HasDisplayHandle
             ),
        ) -> Option<Self> {
            // SAFETY: The editor drops the reader before winit closes the display.
            let (connection, surface) = unsafe { super::super::wayland::window_surface(window) }?;
            let mut queue = connection.new_event_queue();
            let handle = queue.handle();
            connection.display().get_registry(&handle, ());
            let mut state = State::default();
            queue.roundtrip(&mut state).ok()?;
            let manager = state.manager.clone()?;
            // Feedback, unlike the surface's color management, may exist more than
            // once per surface: Mesa's own doesn't conflict with it.
            let feedback = manager.get_surface_feedback(&surface, &handle, ());
            feedback.get_preferred(&handle, ());
            state.feedback = Some(feedback);
            queue.roundtrip(&mut state).ok()?;
            queue.roundtrip(&mut state).ok()?;
            Some(Self { queue, state })
        }

        /// The window's display's description now, as far as the compositor has said.
        pub(crate) fn description(&mut self) -> Option<Description> {
            let _ = self.queue.dispatch_pending(&mut self.state);
            self.state.description
        }
    }

    /// Whether any output shows light above SDR white now, read on a connection of
    /// its own: the window's surface format is chosen once, before it is shown.
    pub(crate) fn any_output_has_headroom() -> bool {
        let Ok(connection) = Connection::connect_to_env() else {
            return false;
        };
        let mut queue = connection.new_event_queue();
        let handle = queue.handle();
        connection.display().get_registry(&handle, ());
        let mut outputs = Outputs::default();
        if queue.roundtrip(&mut outputs).is_err() {
            return false;
        }
        let Some(manager) = outputs.manager.clone() else {
            return false;
        };
        outputs
            .readings
            .resize(outputs.outputs.len(), Description::default());
        for (idx, output) in outputs.outputs.iter().enumerate() {
            let output = manager.get_output(output, &handle, ());
            output.get_image_description(&handle, idx);
        }
        // The descriptions get ready, then their information arrives (along with
        // each `wl_output`'s v4 connector name).
        for _ in 0..3 {
            if queue.roundtrip(&mut outputs).is_err() {
                return false;
            }
        }
        let anchor = Anchor::of_session();
        let hypr_monitors = if anchor == Anchor::Nits80 {
            super::hyprland::monitors()
        } else {
            None
        };
        let described: Vec<_> = outputs
            .described
            .iter()
            .map(|&(idx, desc)| (outputs.names.get(idx).and_then(Clone::clone), desc))
            .collect();
        outputs_have_headroom(&described, anchor, hypr_monitors.as_deref())
    }

    /// Whether any output in `described` has usable headroom (`> 1.05`) above its
    /// actual SDR white, incorporating Hyprland's per-monitor `sdr_max_luminance`
    /// when matched by `wl_output` connector name.
    pub(super) fn outputs_have_headroom(
        described: &[(Option<String>, Description)],
        anchor: Anchor,
        hypr_monitors: Option<&[super::hyprland::MonitorSdr]>,
    ) -> bool {
        described.iter().any(|(name, desc)| {
            let cal = if anchor == Anchor::Nits80 {
                let matched = name
                    .as_deref()
                    .and_then(|n| hypr_monitors?.iter().find(|m| m.name == n));
                SurfaceCalibration::for_hyprland(desc, matched, false, false)
            } else {
                SurfaceCalibration::for_anchor(desc, anchor)
            };
            desc.headroom_with(cal) > 1.05
        })
    }

    #[derive(Default)]
    struct Outputs {
        manager: Option<WpColorManagerV1>,
        outputs: Vec<WlOutput>,
        names: Vec<Option<String>>,
        readings: Vec<Description>,
        described: Vec<(usize, Description)>,
    }

    /// Records an image description's information into `reading`; `true` at its end.
    fn read(reading: &mut Description, event: info::Event) -> bool {
        match event {
            info::Event::Luminances {
                min_lum,
                max_lum,
                reference_lum,
            } => {
                // min_lum is in 0.0001 cd/m².
                reading.min = min_lum as f32 / 10000.;
                reading.max = max_lum;
                reading.reference = reference_lum;
            }
            info::Event::TargetLuminance { max_lum, .. } => reading.target_max = Some(max_lum),
            info::Event::TfNamed { tf } => {
                reading.pq = tf == WEnum::Value(TransferFunction::St2084Pq);
            }
            info::Event::Done => return true,
            _ => {}
        }
        false
    }

    fn bind_manager<D>(
        registry: &WlRegistry,
        event: &wayland_client::protocol::wl_registry::Event,
        qh: &QueueHandle<D>,
    ) -> Option<WpColorManagerV1>
    where
        D: Dispatch<WpColorManagerV1, ()> + 'static,
    {
        match event {
            wayland_client::protocol::wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == WpColorManagerV1::interface().name => {
                Some(registry.bind(*name, (*version).min(1), qh, ()))
            }
            _ => None,
        }
    }

    impl Dispatch<WlRegistry, ()> for State {
        fn event(
            state: &mut Self,
            registry: &WlRegistry,
            event: wayland_client::protocol::wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let Some(manager) = bind_manager(registry, &event, qh) {
                state.manager = Some(manager);
            }
        }
    }

    impl Dispatch<WpColorManagementSurfaceFeedbackV1, ()> for State {
        fn event(
            _: &mut Self,
            feedback: &WpColorManagementSurfaceFeedbackV1,
            event: feedback::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let feedback::Event::PreferredChanged { .. } = event {
                feedback.get_preferred(qh, ());
            }
        }
    }

    impl Dispatch<WpImageDescriptionV1, ()> for State {
        fn event(
            state: &mut Self,
            description: &WpImageDescriptionV1,
            event: description::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            match event {
                description::Event::Ready { .. } => {
                    state.reading = Description::default();
                    description.get_information(qh, ());
                    description.destroy();
                }
                description::Event::Failed { .. } => {
                    state.description = None;
                    description.destroy();
                }
                _ => {}
            }
        }
    }

    impl Dispatch<WpImageDescriptionInfoV1, ()> for State {
        fn event(
            state: &mut Self,
            _: &WpImageDescriptionInfoV1,
            event: info::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if read(&mut state.reading, event) {
                state.description = Some(state.reading);
            }
        }
    }

    impl Dispatch<WlRegistry, ()> for Outputs {
        fn event(
            outputs: &mut Self,
            registry: &WlRegistry,
            event: wayland_client::protocol::wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let Some(manager) = bind_manager(registry, &event, qh) {
                outputs.manager = Some(manager);
            } else if let wayland_client::protocol::wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
                && interface == WlOutput::interface().name
            {
                let idx = outputs.outputs.len();
                outputs.names.push(None);
                outputs
                    .outputs
                    .push(registry.bind(name, version.min(4), qh, idx));
            }
        }
    }

    impl Dispatch<WlOutput, usize> for Outputs {
        fn event(
            outputs: &mut Self,
            _: &WlOutput,
            event: wayland_client::protocol::wl_output::Event,
            &idx: &usize,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wayland_client::protocol::wl_output::Event::Name { name } = event
                && let Some(slot) = outputs.names.get_mut(idx)
            {
                *slot = Some(name);
            }
        }
    }

    impl Dispatch<WpImageDescriptionV1, usize> for Outputs {
        fn event(
            _: &mut Self,
            description: &WpImageDescriptionV1,
            event: description::Event,
            &idx: &usize,
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            match event {
                description::Event::Ready { .. } => {
                    description.get_information(qh, idx);
                    description.destroy();
                }
                description::Event::Failed { .. } => {
                    description.destroy();
                }
                _ => {}
            }
        }
    }

    impl Dispatch<WpImageDescriptionInfoV1, usize> for Outputs {
        fn event(
            outputs: &mut Self,
            _: &WpImageDescriptionInfoV1,
            event: info::Event,
            &idx: &usize,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let Some(reading) = outputs.readings.get_mut(idx)
                && read(reading, event)
            {
                outputs.described.push((idx, std::mem::take(reading)));
            }
        }
    }

    wayland_client::delegate_noop!(State: ignore WpColorManagerV1);
    wayland_client::delegate_noop!(Outputs: ignore WpColorManagerV1);
    wayland_client::delegate_noop!(Outputs: ignore WpColorManagementOutputV1);
}

#[cfg(all(test, target_os = "linux"))]
mod wayland_tests {
    use super::hyprland::MonitorSdr;
    use super::wayland::{
        Anchor, Description, SurfaceCalibration, outputs_have_headroom, wsi_scrgb_reference_203,
    };

    /// Hyprland 0.56's SDR output: sRGB, black at 0.2 cd/m², reference white and
    /// maximum at 80 cd/m².
    const SDR: Description = Description {
        min: 0.2,
        reference: 80,
        max: 80,
        target_max: Some(80),
        pq: false,
    };
    /// Hyprland 0.56's HDR output (`cm = "hdr"`): PQ, reference white at 203 cd/m²,
    /// and the display's 600 cd/m² from its EDID as the target.
    const HDR: Description = Description {
        min: 0.005,
        reference: 203,
        max: 10000,
        target_max: Some(600),
        pq: true,
    };

    /// An SDR output shows nothing above SDR white, whichever way the compositor
    /// reads a linear surface.
    #[test]
    fn an_sdr_output_has_no_headroom() {
        assert_eq!(SDR.headroom(Anchor::Nits80), 1.);
        assert_eq!(SDR.headroom(Anchor::Reference), 1.);
    }

    /// Hyprland shows a linear surface's 1.0 at 80 cd/m², where its sRGB windows'
    /// white is (`sdr_max_luminance`'s default), not at the output's 203 cd/m²
    /// reference: the display's 600 cd/m² is 7.5 times the interface's white.
    #[test]
    fn hyprland_measures_headroom_from_80_nits() {
        assert!((HDR.headroom(Anchor::Nits80) - 7.5).abs() < 1e-6);
    }

    /// A compositor that anchors a linear surface's 1.0 to reference white, as the
    /// protocol's default luminances have it, gives the target over reference white.
    #[test]
    fn otherwise_headroom_is_over_reference_white() {
        assert!((HDR.headroom(Anchor::Reference) - 600. / 203.).abs() < 1e-6);
    }

    /// PQ's nominal maximum is always 10000 cd/m²: without a target nothing is known
    /// of the display, unless the output's maximum was set to something else.
    #[test]
    fn a_pq_output_without_a_target_reaches_its_maximum_only_when_it_says_one() {
        let unknown = Description {
            target_max: None,
            ..HDR
        };
        assert_eq!(unknown.headroom(Anchor::Nits80), 1.);
        let set = Description {
            max: 400,
            ..unknown
        };
        assert_eq!(set.headroom(Anchor::Nits80), 5.);
    }

    /// A non-PQ description without a target reaches its own maximum; a degenerate
    /// one shows no HDR rather than dividing by zero, and never less than SDR.
    #[test]
    fn otherwise_the_maximum_and_never_below_one() {
        let linear = Description {
            target_max: None,
            max: 320,
            ..SDR
        };
        assert_eq!(linear.headroom(Anchor::Reference), 4.);
        let none = Description {
            reference: 0,
            ..linear
        };
        assert_eq!(none.headroom(Anchor::Reference), 1.);
        assert_eq!(none.black(Anchor::Reference), 0.);
        let dim = Description { max: 40, ..linear };
        assert_eq!(dim.headroom(Anchor::Reference), 1.);
    }

    /// Hyprland reads a linear surface's 0 as no light at all, below the 0.2 cd/m²
    /// its sRGB windows' black shows at on an SDR output: the interface's black is
    /// lifted to the output's, as a fraction of the interface's white.
    #[test]
    fn black_is_the_outputs_minimum_over_the_interfaces_white() {
        assert!((SDR.black(Anchor::Nits80) - 0.0025).abs() < 1e-7);
        assert!((HDR.black(Anchor::Nits80) - 0.005 / 80.).abs() < 1e-9);
        assert!((HDR.black(Anchor::Reference) - 0.005 / 203.).abs() < 1e-9);
    }

    /// Hyprland 0.57.2 with `sdr_max_luminance = 450` and `sdr_min_luminance = 0`
    /// on a 455-nit OLED (#1703): SDR white scales to `450 / 80`, black stays at `0`,
    /// headroom is `455 / 450` (not `455 / 80`), and startup stays on the 8-bit surface
    /// since headroom is below 1.05. Lowering `sdr_max_luminance` to 203 (or using a
    /// brighter HDR mode) exposes real headroom and selects the float surface.
    #[test]
    fn hyprland_scales_white_and_headroom_to_monitor_sdr_max_luminance() {
        let dp3_desc = Description {
            min: 0.0003,
            reference: 203,
            max: 455,
            target_max: Some(455),
            pq: true,
        };
        let dp3_450 = MonitorSdr {
            id: 0,
            name: "DP-3".to_string(),
            hdr_preset: true,
            sdr_min_nits: Some(0.),
            sdr_max_nits: Some(450.),
            focused: true,
        };
        let dp2_sdr = MonitorSdr {
            id: 1,
            name: "DP-2".to_string(),
            hdr_preset: false,
            sdr_min_nits: Some(0.2),
            sdr_max_nits: Some(80.),
            focused: false,
        };

        let cal = SurfaceCalibration::for_hyprland(&dp3_desc, Some(&dp3_450), false, true);
        assert!((dp3_desc.linear_white(cal) - 450. / 80.).abs() < 1e-6);
        assert_eq!(dp3_desc.linear_black(cal), 0.);
        assert!((dp3_desc.headroom_with(cal) - 455. / 450.).abs() < 1e-6);

        // At 455 / 450 = 1.011 <= 1.05, startup keeps an 8-bit surface.
        assert!(!outputs_have_headroom(
            &[
                (Some("DP-3".to_string()), dp3_desc),
                (Some("DP-2".to_string()), SDR),
            ],
            Anchor::Nits80,
            Some(&[dp3_450.clone(), dp2_sdr.clone()]),
        ));

        // Lowering sdr_max_luminance to 203 gives 2.24x headroom and enables float surface.
        let dp3_203 = MonitorSdr {
            sdr_max_nits: Some(203.),
            ..dp3_450.clone()
        };
        let cal_203 = SurfaceCalibration::for_hyprland(&dp3_desc, Some(&dp3_203), false, true);
        assert!((dp3_desc.linear_white(cal_203) - 203. / 80.).abs() < 1e-6);
        assert!((dp3_desc.headroom_with(cal_203) - 455. / 203.).abs() < 1e-6);
        assert!(outputs_have_headroom(
            &[
                (Some("DP-3".to_string()), dp3_desc),
                (Some("DP-2".to_string()), SDR),
            ],
            Anchor::Nits80,
            Some(&[dp3_203, dp2_sdr]),
        ));

        // Peak 1000 mode at sdr_max_luminance = 450 has 2.22x headroom.
        let dp3_1000 = Description {
            max: 1000,
            target_max: Some(1000),
            ..dp3_desc
        };
        assert!(outputs_have_headroom(
            &[(Some("DP-3".to_string()), dp3_1000)],
            Anchor::Nits80,
            Some(&[dp3_450]),
        ));
    }

    /// On an SDR output, Hyprland does not apply `sdr_max_luminance` to sRGB windows,
    /// so `SurfaceCalibration::for_hyprland` keeps SDR white at 80 cd/m² even if the
    /// monitor record carries a higher `sdrMaxLuminance`.
    #[test]
    fn hyprland_sdr_output_ignores_sdr_max_luminance() {
        let sdr_mon = MonitorSdr {
            id: 1,
            name: "DP-2".to_string(),
            hdr_preset: false,
            sdr_min_nits: Some(0.),
            sdr_max_nits: Some(450.),
            focused: true,
        };
        let cal = SurfaceCalibration::for_hyprland(&SDR, Some(&sdr_mon), false, true);
        assert_eq!(SDR.linear_white(cal), 1.);
        assert!((SDR.linear_black(cal) - 0.2 / 80.).abs() < 1e-7);
        assert_eq!(SDR.headroom_with(cal), 1.);
    }

    /// Hyprland 0.58+ scales `EXT_LINEAR` by `DST_REF / SRC_REF`: NVIDIA's WSI sets
    /// `SRC_REF = 203` (so HDR `DST_REF = 203` stays at 80 cd/m² while SDR `DST_REF = 80`
    /// scales down to `80 * 80 / 203`), whereas Mesa leaves `SRC_REF = 80` (so HDR
    /// `DST_REF = 203` moves linear 1.0 to 203 cd/m²).
    #[test]
    fn hyprland_058_ref_scaling_handles_nvidia_and_mesa_wsi() {
        let mon = MonitorSdr {
            id: 0,
            name: "DP-3".to_string(),
            hdr_preset: true,
            sdr_min_nits: Some(0.),
            sdr_max_nits: Some(450.),
            focused: true,
        };
        // NVIDIA on HDR (DST_REF = 203, SRC_REF = 203): linear 1.0 stays at 80 cd/m².
        let nv_hdr = SurfaceCalibration::for_hyprland(&HDR, Some(&mon), true, true);
        assert!((HDR.linear_white(nv_hdr) - 450. / 80.).abs() < 1e-6);
        assert!((HDR.headroom_with(nv_hdr) - 600. / 450.).abs() < 1e-6);

        // NVIDIA moved to SDR (DST_REF = 80, SRC_REF = 203): linear 203/80 lands at 80 cd/m².
        let nv_sdr = SurfaceCalibration::for_hyprland(&SDR, None, true, true);
        assert!((SDR.linear_white(nv_sdr) - 203. / 80.).abs() < 1e-6);
        assert!((SDR.linear_black(nv_sdr) - 0.2 / (80. * 80. / 203.)).abs() < 1e-6);

        // Mesa on HDR (DST_REF = 203, SRC_REF = 80): linear 1.0 lands at 203 cd/m².
        let mesa_hdr = SurfaceCalibration::for_hyprland(&HDR, Some(&mon), true, false);
        assert!((HDR.linear_white(mesa_hdr) - 450. / 203.).abs() < 1e-6);
        assert!((HDR.headroom_with(mesa_hdr) - 600. / 450.).abs() < 1e-6);

        // Mesa on SDR (DST_REF = 80, SRC_REF = 80): linear 1.0 lands at 80 cd/m².
        let mesa_sdr = SurfaceCalibration::for_hyprland(&SDR, None, true, false);
        assert_eq!(SDR.linear_white(mesa_sdr), 1.);
    }

    /// NVIDIA proprietary and Mesa 27.0+ declare scRGB reference white 203, while
    /// earlier Mesa leaves Hyprland's default 80 cd/m² reference white.
    #[test]
    fn detects_wsi_scrgb_reference_203_for_nvidia_and_mesa_27() {
        assert!(wsi_scrgb_reference_203(0x10de, "NVIDIA", "620.85.02"));
        assert!(!wsi_scrgb_reference_203(0x10de, "NVK", "Mesa 26.3.1"));
        assert!(wsi_scrgb_reference_203(0x10de, "NVK", "Mesa 27.0.0-devel"));
        assert!(!wsi_scrgb_reference_203(0x1002, "radv", "Mesa 26.3.4"));
        assert!(wsi_scrgb_reference_203(
            0x8086,
            "Intel open-source Mesa driver",
            "Mesa 27.0.0"
        ));
        assert!(wsi_scrgb_reference_203(
            0x1002,
            "radv",
            "Mesa 28.1.2 (LLVM 21.1)"
        ));
        assert!(!wsi_scrgb_reference_203(0x1002, "radv", ""));
    }

    /// A black level at or above SDR white is clamped to 0 so `LinearOutput` never inverts.
    #[test]
    fn black_never_exceeds_white() {
        let bad = SurfaceCalibration {
            linear_one_nits: 80.,
            sdr_white_nits: 80.,
            sdr_black_nits: 100.,
        };
        assert_eq!(HDR.linear_white(bad), 1.);
        assert_eq!(HDR.linear_black(bad), 0.);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{Layer, prepare_again, prepare_and_remember, prepare_layer};
    const SDR: Layer = Layer {
        device_rgb: false,
        extended: false,
        edr: false,
    };
    const DEVICE: Layer = Layer {
        device_rgb: true,
        ..SDR
    };
    use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
    use objc2_quartz_core::{CALayer, CAMetalLayer};

    fn assert_srgb(layer: &CAMetalLayer) {
        let space = layer
            .colorspace()
            .expect("Metal surface must be color managed");
        let name = CGColorSpace::name(Some(&space)).unwrap();
        // SAFETY: this framework constant is available on every supported macOS.
        assert_eq!(&*name, unsafe { kCGColorSpaceSRGB });
    }

    #[test]
    fn srgb_surface_is_tagged_after_creation_reset_and_replacement() {
        // wgpu installs a Metal sublayer, not necessarily the NSView's root.
        let root = CALayer::new();
        let container = CALayer::new();
        let metal = CAMetalLayer::new();
        root.addSublayer(&container);
        container.addSublayer(&metal);
        metal.setColorspace(None);
        prepare_layer(&root, SDR);
        assert_srgb(&metal);
        // wgpu 30 resets this property when reconfiguring (e.g. on resize).
        metal.setColorspace(None);
        prepare_layer(&root, SDR);
        assert_srgb(&metal);
        metal.removeFromSuperlayer();
        let replacement = CAMetalLayer::new();
        root.addSublayer(&replacement);
        prepare_layer(&root, SDR);
        assert_srgb(&replacement);
    }

    #[test]
    fn manual_device_rgb_is_not_color_converted_twice() {
        let metal = CAMetalLayer::new();
        prepare_layer(&metal, SDR);
        assert_srgb(&metal);
        prepare_layer(&metal, DEVICE);
        assert!(metal.colorspace().is_none());
        prepare_layer(&metal, SDR);
        assert_srgb(&metal);
    }

    /// A float surface is tagged extended sRGB, and asks for EDR only while an HDR
    /// photo is shown; a device-RGB monitor transform never does.
    #[test]
    fn a_float_surface_is_extended_srgb_and_edr_follows_the_photo() {
        use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedSRGB};
        let metal = CAMetalLayer::new();
        let extended = Layer {
            extended: true,
            ..SDR
        };
        prepare_layer(&metal, extended);
        let name = CGColorSpace::name(metal.colorspace().as_deref()).unwrap();
        // SAFETY: this framework constant is available on every supported macOS.
        assert_eq!(&*name, unsafe { kCGColorSpaceExtendedSRGB });
        assert!(!metal.wantsExtendedDynamicRangeContent());
        prepare_layer(
            &metal,
            Layer {
                edr: true,
                ..extended
            },
        );
        assert!(metal.wantsExtendedDynamicRangeContent());
        prepare_layer(
            &metal,
            Layer {
                edr: true,
                ..DEVICE
            },
        );
        assert!(!metal.wantsExtendedDynamicRangeContent());
        assert!(metal.colorspace().is_none());
    }

    /// egui-wgpu reconfigures the surface on every resize with wgpu's `Auto`
    /// color space, which tags a float surface extended linear sRGB and turns
    /// EDR on. Applying the declaration again after the window event has to undo
    /// both before Core Animation shows the window washed out.
    #[test]
    fn a_resize_reconfigure_is_undone_before_the_next_paint() {
        use objc2_core_graphics::{
            CGColorSpace, kCGColorSpaceExtendedLinearSRGB, kCGColorSpaceExtendedSRGB,
        };
        let root = CALayer::new();
        let metal = CAMetalLayer::new();
        root.addSublayer(&metal);
        let extended = Layer {
            extended: true,
            ..SDR
        };
        prepare_and_remember(&root, extended);
        // What wgpu-hal 30.0.1's `configure` does for `ExtendedSrgbLinear`.
        // SAFETY: this framework constant is available on every supported macOS.
        let linear =
            CGColorSpace::with_name(Some(unsafe { kCGColorSpaceExtendedLinearSRGB })).unwrap();
        metal.setColorspace(Some(&linear));
        metal.setWantsExtendedDynamicRangeContent(true);
        prepare_again();
        let name = CGColorSpace::name(metal.colorspace().as_deref()).unwrap();
        // SAFETY: as above.
        assert_eq!(&*name, unsafe { kCGColorSpaceExtendedSRGB });
        assert!(!metal.wantsExtendedDynamicRangeContent());
        // A window that is gone leaves nothing to tag.
        drop((root, metal));
        prepare_again();
    }
}

#[cfg(test)]
mod windows_hdr_tests {
    use super::{OutputColor, WindowsHdr};

    /// A display Windows says can't show HDR is never asked about through DXGI,
    /// which creates a factory and reads every adapter's outputs.
    #[test]
    fn an_sdr_display_is_not_asked_about_through_dxgi() {
        let sdr = WindowsHdr::from_parts(Some(false), 80., || {
            panic!("DXGI asked about a display that can't show HDR")
        });
        assert_eq!(
            sdr,
            WindowsHdr {
                on: false,
                supported: false,
                sdr_white_nits: 80.,
                peak_nits: 0.,
            }
        );
    }

    /// A display that can show HDR, or one the display configuration couldn't
    /// describe, takes whether HDR is on and its peak from DXGI.
    #[test]
    fn an_hdr_display_or_an_unknown_one_is_asked_through_dxgi() {
        let pq = || {
            Some(OutputColor {
                hdr: true,
                peak_nits: 600.,
            })
        };
        for hdr_supported in [Some(true), None] {
            let hdr = WindowsHdr::from_parts(hdr_supported, 200., pq);
            assert_eq!(
                hdr,
                WindowsHdr {
                    on: true,
                    supported: true,
                    sdr_white_nits: 200.,
                    peak_nits: 600.,
                },
                "{hdr_supported:?}"
            );
        }
        let off = WindowsHdr::from_parts(Some(true), 80., || {
            Some(OutputColor {
                hdr: false,
                peak_nits: 600.,
            })
        });
        assert!(off.supported && !off.on);
        assert_eq!(off.headroom(), 1.);
    }

    const OFF: WindowsHdr = WindowsHdr {
        on: false,
        supported: true,
        sdr_white_nits: 80.,
        peak_nits: 270.,
    };

    /// With HDR off Windows shows scRGB 1.0 as the display's white, and an SDR
    /// display's peak over its white is no headroom anything can drive.
    #[test]
    fn hdr_off_shows_scrgb_one_as_white_with_no_headroom() {
        assert_eq!(OFF.scrgb_white(), 1.);
        assert_eq!(OFF.headroom(), 1.);
        // ACM or an odd SDR white level change nothing while HDR is off.
        let brighter = WindowsHdr {
            sdr_white_nits: 240.,
            ..OFF
        };
        assert_eq!(brighter.scrgb_white(), 1.);
        assert_eq!(brighter.headroom(), 1.);
    }

    /// With HDR on, scRGB 1.0 is 80 cd/m²: SDR white is the user's SDR content
    /// brightness over 80, and the headroom is the peak over that white.
    #[test]
    fn hdr_on_scales_white_to_the_sdr_content_brightness() {
        let on = WindowsHdr {
            on: true,
            sdr_white_nits: 240.,
            peak_nits: 960.,
            ..OFF
        };
        assert_eq!(on.scrgb_white(), 3.);
        assert_eq!(on.headroom(), 4.);
        // The SDR content brightness slider moves both.
        let dimmer = WindowsHdr {
            sdr_white_nits: 120.,
            ..on
        };
        assert_eq!(dimmer.scrgb_white(), 1.5);
        assert_eq!(dimmer.headroom(), 8.);
    }

    /// A display without a usable peak, or with white at or above it, has none.
    #[test]
    fn a_missing_or_low_peak_gives_no_headroom() {
        let on = WindowsHdr { on: true, ..OFF };
        for peak_nits in [0., 60., f32::NAN, f32::INFINITY] {
            assert_eq!(WindowsHdr { peak_nits, ..on }.headroom(), 1., "{peak_nits}");
        }
        assert_eq!(
            WindowsHdr {
                sdr_white_nits: 0.,
                ..on
            }
            .scrgb_white(),
            1.
        );
    }
}

#[cfg(test)]
mod reading_tests {
    use super::{Monitor, RECHECK, Reading};

    fn reading(monitor: isize, changes: u64, at: std::time::Instant) -> Reading {
        Reading {
            monitor: Monitor(monitor),
            changes,
            at,
        }
    }

    /// Where changes are announced (#1126), time alone never reads the display
    /// again: only another display or an announced change does.
    #[test]
    fn an_announced_display_is_read_again_only_after_a_change() {
        let then = std::time::Instant::now();
        let read = reading(1, 4, then);
        assert!(!read.outdated_with(&reading(1, 4, then + RECHECK * 30), true));
        assert!(read.outdated_with(&reading(1, 5, then), true));
        assert!(read.outdated_with(&reading(2, 4, then), true));
    }

    #[test]
    fn otherwise_the_display_is_read_again_every_recheck() {
        let then = std::time::Instant::now();
        let read = reading(1, 0, then);
        assert!(!read.outdated_with(&reading(1, 0, then + RECHECK / 2), false));
        assert!(read.outdated_with(&reading(1, 0, then + RECHECK), false));
        assert!(read.outdated_with(&reading(2, 0, then), false));
    }
}
