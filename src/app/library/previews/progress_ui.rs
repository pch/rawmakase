//! `egui` status-line rendering for [`Progress`].
use super::progress::Progress;
use crate::app::ui::widgets::plural;
use eframe::egui;

/// One line of small text, the same height as the status row it sits in.
/// In a right-to-left layout, so the spinner comes first and sits right.
/// `ahead`: edited previews of photos not shown yet are being rendered.
/// `developing`: photos without an edit being developed in place of an
/// embedded preview their files can't give.
/// `checking_folders`: `(done, total)` folders checked during a slow background
/// availability scan.
pub(in crate::app::library) fn show(
    progress: &Progress,
    ui: &mut egui::Ui,
    edits_pending: usize,
    ahead: bool,
    developing: usize,
    checking_folders: Option<(usize, usize)>,
) {
    let building = progress.completed < progress.total
        || edits_pending > 0
        || ahead
        || developing > 0
        || checking_folders.is_some();
    if building {
        crate::app::ui::widgets::spinner(ui, 11.);
    }
    if let Some((done, total)) = checking_folders {
        ui.small(format!("Checking folders {done} / {total}"))
            .on_hover_text(
                "Checking which cataloged folders are currently online in the background.",
            );
    }
    if edits_pending > 0 {
        ui.small(format!(
            "Rendering {}",
            plural(edits_pending, "edited preview", "edited previews")
        ))
        .on_hover_text(
            "Photos with Lightroom or RAWmakase edits are rendered with them, \
             visible ones first. Each is kept, so this happens once.",
        );
    }
    if developing > 0 {
        ui.small(format!(
            "Rendering {}",
            plural(developing, "preview", "previews")
        ))
        .on_hover_text(
            "Photos whose files have no embedded preview RAWmakase can show are \
             rendered with your raw defaults, as Develop would open them. Each is \
             kept, so this happens once.",
        );
    }
    if ahead && edits_pending == 0 {
        ui.small("Rendering edited previews ahead").on_hover_text(
            "While the Library is in front, edited previews of photos not shown yet \
             are rendered and kept, so they are ready when you scroll to them.",
        );
    }
    if progress.completed < progress.total {
        ui.small(format!(
            "Preparing previews {} / {}",
            progress.completed, progress.total
        ))
        .on_hover_text(
            "Cached previews load first; missing ones are built in the background as you browse.",
        );
    }
    if !progress.failed.is_empty() {
        ui.small(format!(
            "{} unavailable",
            plural(progress.failed.len(), "preview", "previews")
        ))
        .on_hover_text(
            "The original may be offline or damaged, or neither its embedded preview \
             nor the photo itself could be read.",
        );
    }
    if let Some(error) = &progress.cache_error {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            egui::RichText::new("Preview cache could not be updated").small(),
        )
        .on_hover_text(error);
    }
}
