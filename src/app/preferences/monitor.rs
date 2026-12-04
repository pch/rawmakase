//! Preferences > Monitor profile: which profile the viewport converts its sRGB
//! pixels to, and the display profile the system assigns to the window.
//!
//! The choice (System, sRGB or a chosen ICC profile) is resolved here, with what
//! `window_platform::display` reports about the window's display, into the profile each
//! render job captures. `app::shell::display` installs a paint callback for the macOS
//! surface color declaration; `window_platform::display` owns the AppKit/Metal layer
//! access and the Windows display profile and advanced-color queries. Following the
//! system lets macOS's compositor match the display, and on Windows converts to the
//! display's assigned profile unless Windows manages color itself. sRGB and a chosen
//! profile output device RGB and bypass compositor conversion. No choice changes the
//! renderer's output color space or export profiles.
pub(crate) use crate::window_platform::display::SystemDisplay;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The monitor profile the user chose.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum MonitorProfile {
    /// The profile the system assigns to the display the window is on, as
    /// Lightroom does. Saved as no profile, which 0.4 and earlier showed as
    /// "sRGB" and, on macOS, already matched to the display.
    #[default]
    System,
    /// Show the sRGB pixels as they are, for a display set to sRGB.
    Srgb,
    /// A chosen ICC profile.
    Custom(PathBuf),
}

impl MonitorProfile {
    /// The choice saved as the session's `monitor` and `monitor_srgb`.
    pub(crate) fn from_session(monitor: Option<PathBuf>, srgb: bool) -> Self {
        match monitor {
            Some(path) => Self::Custom(path),
            None if srgb => Self::Srgb,
            None => Self::System,
        }
    }
    /// The session's `monitor`: a version without the sRGB choice reads that
    /// as its own "Use sRGB", which leaves pixels as they are outside macOS.
    pub(crate) fn session_path(&self) -> Option<PathBuf> {
        match self {
            Self::Custom(path) => Some(path.clone()),
            Self::System | Self::Srgb => None,
        }
    }
    pub(crate) fn session_srgb(&self) -> bool {
        *self == Self::Srgb
    }
    /// The ICC profile renders convert to, given what the system reports.
    pub(crate) fn transform<'a>(&'a self, system: &'a SystemDisplay) -> Option<&'a Path> {
        match (self, system) {
            (Self::Custom(path), _) | (Self::System, SystemDisplay::Profile(path)) => Some(path),
            _ => None,
        }
    }
    pub(crate) fn follows_system(&self) -> bool {
        *self == Self::System
    }
    /// Whether the window's pixels are device RGB, left unmatched by the
    /// compositor; only following the system lets macOS match them.
    pub(crate) fn device_rgb(&self) -> bool {
        *self != Self::System
    }
}

/// The resolved profile a preview job converts its encoded sRGB pixels to,
/// captured once when the job is asked for ([`MonitorProfile::transform`]);
/// none leaves them as sRGB. Two equal values convert alike, so a result
/// carries the one it was converted for, and one converted for another is
/// stale.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct DisplayProfile(Option<Arc<Path>>);

impl DisplayProfile {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        Self(path.map(Into::into))
    }
    /// Whether pixels are converted at all; none are for sRGB, or for a
    /// display the system matches itself.
    pub(crate) fn converts(&self) -> bool {
        self.0.is_some()
    }
    /// Converts encoded sRGB pixels in place to the monitor. A profile that
    /// can't be used leaves them as sRGB, as Develop shows them (its status
    /// line says why).
    pub(crate) fn convert(&self, image: &mut image::RgbImage) {
        if let Some(path) = &self.0 {
            let _ = crate::color_management::display_transform(path, image);
        }
    }
}

/// The status bar's and Preferences' account of what the viewport does.
pub(crate) fn describe(choice: &MonitorProfile, system: &SystemDisplay) -> String {
    let name = |path: &Path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    match (choice, system) {
        (MonitorProfile::Custom(path), _) => format!("{} (manual conversion)", name(path)),
        (MonitorProfile::Srgb, _) => "sRGB (no conversion)".into(),
        (MonitorProfile::System, SystemDisplay::Profile(path)) => {
            format!("System: {}", name(path))
        }
        (MonitorProfile::System, SystemDisplay::Managed) if cfg!(target_os = "macos") => {
            "System (matched by macOS)".into()
        }
        (MonitorProfile::System, SystemDisplay::Managed) => "System (managed by Windows)".into(),
        (MonitorProfile::System, SystemDisplay::Unknown) => {
            "System: none found, shown as sRGB".into()
        }
    }
}

/// The mode for the system report, without the profile's name.
pub(crate) fn report_mode(
    choice: &MonitorProfile,
    system: &SystemDisplay,
) -> crate::diagnostics::Monitor {
    use crate::diagnostics::{Monitor, SystemProfile};
    match (choice, system) {
        (MonitorProfile::Custom(_), _) => Monitor::Custom,
        (MonitorProfile::Srgb, _) => Monitor::Srgb,
        (MonitorProfile::System, SystemDisplay::Profile(_)) => {
            Monitor::System(SystemProfile::Found)
        }
        (MonitorProfile::System, SystemDisplay::Managed) => Monitor::System(SystemProfile::Managed),
        (MonitorProfile::System, SystemDisplay::Unknown) => {
            Monitor::System(SystemProfile::NotFound)
        }
    }
}

/// Asks the system for the window's display profile, again when the window
/// reaches another display or a profile may have been assigned
/// ([`Reading::outdated_by`](crate::window_platform::display::Reading::outdated_by)).
#[derive(Default)]
pub(crate) struct SystemProbe {
    display: SystemDisplay,
    last: Option<crate::window_platform::display::Reading>,
}

impl SystemProbe {
    pub(crate) fn display(&self) -> &SystemDisplay {
        &self.display
    }
    /// Refreshes the display, returning whether it changed.
    #[allow(dead_code)]
    pub(crate) fn update(
        &mut self,
        window: &impl winit::raw_window_handle::HasWindowHandle,
    ) -> bool {
        self.update_at(window, std::time::Instant::now())
    }
    /// [`Self::update`] evaluated at `now`.
    pub(crate) fn update_at(
        &mut self,
        window: &impl winit::raw_window_handle::HasWindowHandle,
        now: std::time::Instant,
    ) -> bool {
        use crate::window_platform::display;
        let reading = display::Reading::of_at(display::monitor(window), now);
        let failed = self.display == SystemDisplay::Unknown;
        if self
            .last
            .is_some_and(|last| !last.outdated_by(&reading, failed))
        {
            return false;
        }
        self.last = Some(reading);
        self.set(display::system_display(reading.monitor()))
    }
    /// Records the display, returning whether it changed.
    pub(crate) fn set(&mut self, display: SystemDisplay) -> bool {
        let changed = self.display != display;
        self.display = display;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::preferences::session::Session;

    #[test]
    fn the_default_converts_to_the_system_display_profile() {
        // Issue 550: on Windows with automatic color management off, the default
        // showed sRGB pixels unconverted on a wide-gamut display.
        let panel = PathBuf::from(r"C:\Windows\System32\spool\drivers\color\panel.icm");
        let system = SystemDisplay::Profile(panel.clone());
        assert_eq!(
            MonitorProfile::default().transform(&system),
            Some(panel.as_path())
        );
        assert!(!MonitorProfile::default().device_rgb());
    }

    #[test]
    fn a_managed_or_unknown_display_is_left_to_the_system() {
        for system in [SystemDisplay::Managed, SystemDisplay::Unknown] {
            assert_eq!(MonitorProfile::System.transform(&system), None);
        }
    }

    #[test]
    fn srgb_and_custom_ignore_the_system_profile() {
        let system = SystemDisplay::Profile("panel.icm".into());
        assert_eq!(MonitorProfile::Srgb.transform(&system), None);
        assert!(MonitorProfile::Srgb.device_rgb());
        let custom = MonitorProfile::Custom("calibrated.icc".into());
        assert_eq!(custom.transform(&system), Some(Path::new("calibrated.icc")));
        assert_eq!(
            custom.transform(&SystemDisplay::Managed),
            Some(Path::new("calibrated.icc"))
        );
        assert!(custom.device_rgb());
    }

    #[test]
    fn saved_choices_keep_their_meaning() {
        let read = |json: &str| {
            let session: Session = serde_json::from_str(json).unwrap();
            MonitorProfile::from_session(session.monitor, session.monitor_srgb)
        };
        // Sessions from 0.4 and earlier: no profile follows the system now, as
        // it always did on macOS; a chosen profile stays chosen.
        assert_eq!(
            read(r#"{"last_path":null,"monitor":null}"#),
            MonitorProfile::System
        );
        assert_eq!(
            read(r#"{"last_path":null,"monitor":"/p/display.icc"}"#),
            MonitorProfile::Custom("/p/display.icc".into())
        );
        for choice in [
            MonitorProfile::System,
            MonitorProfile::Srgb,
            MonitorProfile::Custom("/p/display.icc".into()),
        ] {
            let session = Session {
                monitor: choice.session_path(),
                monitor_srgb: choice.session_srgb(),
                ..Default::default()
            };
            let json = serde_json::to_string(&session).unwrap();
            assert_eq!(read(&json), choice);
            // Only the new choice is saved with the new field.
            assert_eq!(
                json.contains("monitor_srgb"),
                choice == MonitorProfile::Srgb
            );
        }
    }

    #[test]
    fn the_probe_reports_changes_once() {
        let mut probe = SystemProbe::default();
        assert!(probe.set(SystemDisplay::Profile("a.icm".into())));
        assert!(!probe.set(SystemDisplay::Profile("a.icm".into())));
        assert!(probe.set(SystemDisplay::Managed));
    }
}
