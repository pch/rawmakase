//! Window-free text formatting helpers shared across desktop-core and UI modules.

/// Formats a count with singular (`one`) or plural (`many`) noun phrasing.
pub(in crate::app) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
