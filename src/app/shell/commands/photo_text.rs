//! A catalog photo's Title, Caption and Note by command: one undoable step
//! through the Library's own descriptive edit, as the Metadata panel makes
//! it, on the photo named and never on the selection.
use super::{Error, Outcome, Result};
use crate::app::Editor;
use crate::catalog::PhotoId;
use crate::catalog_session::DescriptiveEdit;
use crate::metadata::{TextField, Value};
use serde::Serialize;

/// The fields a change set, as they are after it: a field not asked about,
/// the private note above all, is never read back to the client.
#[derive(Debug, Serialize)]
pub(in crate::app) struct PhotoText {
    pub id: PhotoId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Editor {
    /// Sets the fields given of `photo`, trailing whitespace trimmed as the
    /// panel trims it; empty text clears a field.
    pub(super) fn command_photo_text(
        &mut self,
        photo: PhotoId,
        title: Option<String>,
        caption: Option<String>,
        note: Option<String>,
    ) -> Result<Outcome> {
        let photos = self.catalog_change_allowed(vec![photo])?;
        // A field still being typed in the Library panel saves first, or the
        // next frame's reload would commit the draft over this change.
        if !self.commit_library_drafts() {
            return Err(Error::new(
                "save_failed",
                self.core.messages.line().to_string(),
            ));
        }
        let asked = (title.is_some(), caption.is_some(), note.is_some());
        let library = self.library.as_mut().expect("checked above");
        let trimmed = |text: String| text.trim_end().to_string();
        let texts = [(TextField::Title, title), (TextField::Caption, caption)]
            .into_iter()
            .filter_map(|(field, text)| Some((field, trimmed(text?))))
            .collect();
        library
            .edit_descriptive(
                &photos,
                DescriptiveEdit::Fields {
                    texts,
                    note: note.map(trimmed),
                },
            )
            .map_err(|e| Error::new("not_applied", format!("{e:#}")))?;
        let catalog = library.session.catalog();
        let read = catalog
            .descriptive(photo)
            .and_then(|d| {
                Ok((
                    d,
                    if asked.2 {
                        Some(catalog.note(photo)?)
                    } else {
                        None
                    },
                ))
            })
            .map_err(|e| Error::new("not_applied", format!("{e:#}")))?;
        let (d, note) = read;
        let text = |field, asked: bool| {
            asked.then(|| match d.text(field) {
                Some(Value::Set(langs)) => langs.default_text().unwrap_or_default().to_string(),
                _ => String::new(),
            })
        };
        Ok(Outcome::PhotoText {
            photo: PhotoText {
                id: photo,
                title: text(TextField::Title, asked.0),
                caption: text(TextField::Caption, asked.1),
                note,
            },
        })
    }
}
