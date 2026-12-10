//! Headless keyword list edits and filter-name tracking for the Library.
use super::core::LibraryCore;
use super::facets::Attribute;
use super::undo_commands::KeywordCommand;
use crate::catalog_session::KeywordListEdit;

impl LibraryCore {
    /// Makes `edit` to the Keyword List and hands it to the undo log as
    /// `summary`.
    pub fn edit_keyword_list(&mut self, edit: KeywordListEdit, summary: &str) {
        // People are named by their keywords.
        let people = self.people_before();
        match self.session.edit_keyword_list(edit) {
            Ok(committed) => {
                self.filter();
                self.ui_signals.fields_reload = true;
                self.people_names_changed(people);
                if committed.value.before != committed.value.after {
                    self.messages.note(summary.to_string());
                    self.changes.keyword.push(KeywordCommand {
                        sequence: crate::app::shell::undo_log::sequence(),
                        change: committed.value,
                        place: self.place(),
                        summary: summary.to_string(),
                    });
                }
                if let Err(e) = committed.listed {
                    self.messages
                        .fail(format!("Keywords could not be read again: {e:#}"));
                }
            }
            Err(e) => self.messages.fail(format!("{summary}: {e:#}")),
        }
    }
    /// Puts the Keyword List back as `rows` has it, for undo and redo.
    pub fn restore_keywords(
        &mut self,
        rows: &crate::catalog::KeywordRows,
        other: &crate::catalog::KeywordRows,
    ) -> anyhow::Result<()> {
        let people = self.people_before();
        self.session.restore_keywords(rows, other)?;
        self.filter();
        self.ui_signals.fields_reload = true;
        self.people_names_changed(people);
        Ok(())
    }
    /// The Keyword List changes made since the last call, for the undo log.
    pub fn take_keyword_done(&mut self) -> Vec<KeywordCommand> {
        self.changes.take_keyword()
    }
    /// Whether one of the panel's windows is open.
    pub fn follow_keyword_names(&mut self) {
        let Some(chosen) = self.filters.metadata.get_mut(&Attribute::Keyword) else {
            return;
        };
        let followed: Vec<(String, String)> = chosen
            .iter()
            .flatten()
            .filter_map(|name| {
                let now = self.session.current_keyword_label(name)?;
                (now != name).then(|| (name.clone(), now.to_string()))
            })
            .collect();
        for (old, new) in followed {
            chosen.remove(&Some(old));
            chosen.insert(Some(new));
        }
    }
    /// The keywords a filter kept from an earlier release chose by name
    /// alone (`Paris`) are chosen by the names they now have, which tell
    /// keywords of one name apart (`Paris < France`, `Paris < Texas`).
    pub fn translate_kept_keyword_names(&mut self) {
        let Some(chosen) = self.filters.metadata.get_mut(&Attribute::Keyword) else {
            return;
        };
        let labels = self.session.keyword_labels();
        let mut add = Vec::new();
        chosen.retain(|value| {
            let Some(name) = value else { return true };
            let of_name: Vec<String> = self
                .session
                .keywords()
                .iter()
                .filter(|k| k.name == *name)
                .filter_map(|k| labels.get(&k.id).cloned())
                .collect();
            if of_name.is_empty() {
                return true;
            }
            add.extend(of_name.into_iter().map(Some));
            false
        });
        chosen.extend(add);
    }
}
