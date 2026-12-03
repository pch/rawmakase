//! Window-free OS services, independent of GUI, windowing, catalog and
//! rendering policy. Window-bound adapters live in [`crate::window_platform`].
pub(crate) mod clock;
pub(crate) mod credentials;
pub(crate) mod locale;
pub(crate) mod memory;
/// Menu action and key-equivalent data shared across platforms; AppKit
/// transport lives in [`crate::window_platform::menu`].
pub(crate) mod menu;
pub(crate) mod network;
pub(crate) mod open_with;
pub(crate) mod preview_reads;
pub(crate) mod reveal;
pub(crate) mod trash;
pub(crate) mod volume;
pub(crate) mod web;

/// Whether winit opens windows through Wayland rather than X11 on Linux, for
/// the system report, reading the environment through `var`: it does whenever
/// the session offers Wayland, by either variable.
pub(crate) fn wayland_in(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let set = |name| var(name).is_some_and(|value| !value.is_empty());
    set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET")
}

#[cfg(test)]
mod tests {
    use super::wayland_in;
    use std::ffi::OsString;

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, OsString)> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), OsString::from(value)))
            .collect();
        move |name| {
            vars.iter()
                .find(|(set, _)| set == name)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn either_variable_means_wayland() {
        assert!(wayland_in(env(&[("WAYLAND_DISPLAY", "wayland-1")])));
        assert!(wayland_in(env(&[("WAYLAND_SOCKET", "3")])));
    }

    #[test]
    fn without_them_it_is_x11() {
        assert!(!wayland_in(env(&[("DISPLAY", ":0")])));
        assert!(!wayland_in(env(&[
            ("WAYLAND_DISPLAY", ""),
            ("DISPLAY", ":0")
        ])));
    }
}
