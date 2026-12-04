//! Window-free text formatting helpers shared across desktop-core and UI modules.

/// Formats a count with singular (`one`) or plural (`many`) noun phrasing.
pub(in crate::app) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Virtual-copy suffix appended to a photo's filename in status and batch messages.
pub(in crate::app) fn copy_suffix(photo: &crate::catalog::Photo) -> String {
    match photo.master {
        Some(_) if photo.copy_name.is_empty() => " / Copy".into(),
        Some(_) => format!(" / {}", photo.copy_name),
        None => String::new(),
    }
}
