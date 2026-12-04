//! Window-free status-line, top-bar message and running-work state owned by
//! [`crate::app::core::AppCore`].
//!
//! [`Messages::note`] stays in the status line. [`Messages::done`], a result,
//! shows in the top bar briefly, where its progress was; [`Messages::warn`],
//! for a refusal or a partial result, for longer; [`Messages::fail`], for what
//! the user asked for and did not happen, stays there until dismissed. A
//! failure a later event ends is posted with a [`Topic`] ([`Messages::fail_on`])
//! and [`Messages::settle`]d by that event, so a retried save neither repeats a
//! dismissed message nor leaves a stale one.
use std::time::Duration;

/// How much a message matters, least first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) enum Level {
    /// Progress and small confirmations: the status line only.
    #[default]
    Note,
    /// A result: the top bar, briefly and without a tint.
    Done,
    /// Refused, or only partly done: the top bar, for a while.
    Warning,
    /// What was asked for did not happen: the top bar, until it is dismissed.
    Failure,
}

/// What a failure is about, when a later event ends it: a save that went
/// through on retry leaves no entry saying it did not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Topic {
    Save,
    Load,
    Render,
}

/// The status line's text.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Line {
    text: String,
    level: Level,
    detail: Option<String>,
}

/// One top-bar message entry.
#[derive(Clone, Debug)]
pub(in crate::app) struct Entry {
    pub(in crate::app) id: u64,
    pub(in crate::app) level: Level,
    pub(in crate::app) text: String,
    pub(in crate::app) detail: Option<String>,
    topic: Option<Topic>,
    /// Seconds still to show; `None` until dismissed.
    pub(in crate::app) left: Option<f64>,
    /// The UI time it first showed, which its tint fades from.
    pub(in crate::app) shown: Option<f64>,
    /// Its time has started: said anew, it starts on the next frame.
    counting: bool,
}

/// Something the user started that is still running. It is asked for afresh
/// each frame from the state that owns the work, so a row can't outlive it:
/// there is nothing to finish, whichever way it ends.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct Work {
    /// Which work this is, whatever its text says now.
    pub(in crate::app) key: &'static str,
    pub(in crate::app) text: String,
}

/// Work done sooner than this never shows: a flicker tells nothing.
pub(in crate::app) const WORK_DELAY: f64 = 0.35;
/// Messages kept at most: the oldest that can go by itself goes first.
pub(in crate::app) const MOST_ENTRIES: usize = 32;
/// The seconds a problem's tint fades over as it arrives.
pub(in crate::app) const TINT: f64 = 1.6;
/// The seconds a message fades out over, at the end of its time.
pub(in crate::app) const FADE: f64 = 0.3;

/// Window-free message log and running-work tracker.
#[derive(Debug, Default)]
pub(in crate::app) struct Messages {
    line: Line,
    /// What the status line shows: the last that belongs there. A problem is
    /// said in the bar instead.
    quiet: Line,
    /// `line` is not yet taken by [`Messages::absorb`].
    unread: bool,
    entries: Vec<Entry>,
    next_id: u64,
    /// Failures dismissed while their topic is still open: a retry failing the
    /// same way says so in the line, but does not bring the entry back.
    dismissed: Vec<(Topic, String)>,
    /// The window or pointer paused the timers on the last frame.
    was_paused: bool,
    /// The clock time of the last frame shown, for the entries' timers.
    last_time: Option<f64>,
    /// Running work with the clock time it was first seen.
    working: Vec<(&'static str, f64)>,
    /// The work to show this frame.
    work: Vec<Work>,
}

/// The seconds a message stays, `None` until dismissed. Long enough to read: a
/// long warning gets longer.
pub(in crate::app) fn lifetime(level: Level, text: &str) -> Option<f64> {
    match level {
        Level::Failure => None,
        Level::Note | Level::Done => Some(6.),
        Level::Warning => Some((text.chars().count() as f64 / 12.).max(10.)),
    }
}

/// A message's headline and the rest, split at its first ": " when what comes
/// before it reads as a headline ("No camera look fitted: the preview does
/// not line up").
pub(in crate::app) fn headline(text: &str) -> (&str, Option<&str>) {
    match text.split_once(": ") {
        Some((head, rest)) if head.chars().count() <= 48 && !rest.trim().is_empty() => {
            (head, Some(rest))
        }
        _ => (text, None),
    }
}

impl Messages {
    /// Messages whose status line says `text`, as the app starts.
    pub(in crate::app) fn starting_with(text: &str) -> Self {
        let mut messages = Self::default();
        messages.note(text);
        messages
    }
    /// Says `text` at a level decided elsewhere.
    pub(in crate::app) fn say(&mut self, level: Level, text: impl Into<String>) {
        self.post(level, text.into(), None, None);
    }
    /// Progress or a small confirmation, in the status line alone.
    pub(in crate::app) fn note(&mut self, text: impl Into<String>) {
        self.post(Level::Note, text.into(), None, None);
    }
    /// A result: the top bar, briefly.
    pub(in crate::app) fn done(&mut self, text: impl Into<String>) {
        self.post(Level::Done, text.into(), None, None);
    }
    /// A result with more to say, one item per line, when it is opened.
    pub(in crate::app) fn done_with_detail(&mut self, text: impl Into<String>, detail: String) {
        self.post(Level::Done, text.into(), Some(detail), None);
    }
    /// A refusal or a result only partly as asked: the top bar, for a while.
    pub(in crate::app) fn warn(&mut self, text: impl Into<String>) {
        self.post(Level::Warning, text.into(), None, None);
    }
    /// A warning with more to say, one item per line, when it is opened.
    pub(in crate::app) fn warn_with_detail(&mut self, text: impl Into<String>, detail: String) {
        self.post(Level::Warning, text.into(), Some(detail), None);
    }
    /// What the user asked for did not happen: the top bar, until dismissed.
    pub(in crate::app) fn fail(&mut self, text: impl Into<String>) {
        self.post(Level::Failure, text.into(), None, None);
    }
    /// A failure with more to say, one item per line, when it is opened.
    pub(in crate::app) fn fail_with_detail(&mut self, text: impl Into<String>, detail: String) {
        self.post(Level::Failure, text.into(), Some(detail), None);
    }
    /// A failure [`Messages::settle`] ends once `topic` has moved on.
    pub(in crate::app) fn fail_on(&mut self, topic: Topic, text: impl Into<String>) {
        self.post(Level::Failure, text.into(), None, Some(topic));
    }
    /// `topic` is over: its failures are no longer true.
    pub(in crate::app) fn settle(&mut self, topic: Topic) {
        self.entries.retain(|c| c.topic != Some(topic));
        self.dismissed.retain(|(t, _)| *t != topic);
    }

    /// The open photo is gone: nothing that failed for it is still true.
    pub(in crate::app) fn document_closed(&mut self) {
        self.settle(Topic::Save);
        self.settle(Topic::Load);
        self.settle(Topic::Render);
    }

    fn post(&mut self, level: Level, text: String, detail: Option<String>, topic: Option<Topic>) {
        let detail = detail.filter(|d| !d.is_empty());
        self.line = Line {
            text: text.clone(),
            level,
            detail: detail.clone(),
        };
        self.unread = true;
        if level == Level::Note {
            self.quiet = self.line.clone();
            return;
        }
        if topic.is_some_and(|t| self.dismissed.iter().any(|d| d.0 == t && d.1 == text)) {
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.add_entry(Entry {
            id,
            level,
            left: lifetime(level, &text),
            text,
            detail,
            topic,
            shown: None,
            counting: false,
        });
    }

    /// Newest first. The same message again, as a retry failing or a key held,
    /// is the one entry, shown afresh, not another.
    fn add_entry(&mut self, mut entry: Entry) {
        let same = self.entries.iter().position(|c| {
            c.text == entry.text && c.level == entry.level && c.detail == entry.detail
        });
        if let Some(same) = same {
            // Its time starts afresh, but it tints only as it first arrives.
            entry.shown = self.entries.remove(same).shown;
        }
        self.entries.insert(0, entry);
        if self.entries.len() > MOST_ENTRIES {
            let least = (0..self.entries.len())
                .rev()
                .min_by_key(|&i| self.entries[i].level)
                .expect("entries were just added");
            self.entries.remove(least);
        }
    }

    /// Takes what is running at clock time `now` (seconds): what has run for a
    /// moment shows. Work that stopped forgets when it started. Returns the
    /// soonest remaining wait before a pending work item should be re-checked.
    pub(in crate::app) fn set_work_at(&mut self, now: f64, work: Vec<Work>) -> Option<Duration> {
        self.working
            .retain(|(key, _)| work.iter().any(|w| w.key == *key));
        for w in &work {
            if !self.working.iter().any(|(key, _)| *key == w.key) {
                self.working.push((w.key, now));
            }
        }
        let mut soonest: Option<f64> = None;
        let mut settled = work;
        let working = &self.working;
        settled.retain(|w| {
            let since = working.iter().find(|(key, _)| *key == w.key).map(|w| w.1);
            let left = WORK_DELAY - since.map_or(0., |since| now - since);
            if left > 0. {
                soonest = Some(soonest.map_or(left, |s| s.min(left)));
            }
            left <= 0.
        });
        self.work = settled;
        soonest.map(Duration::from_secs_f64)
    }

    /// Takes on what `other`, the Library's own messages, has said since last
    /// asked. Its line stays readable there.
    pub(in crate::app) fn absorb(&mut self, other: &mut Messages) {
        if other.unread {
            self.line = other.line.clone();
            if other.line.level == Level::Note {
                self.quiet = other.line.clone();
            }
            self.unread = true;
            other.unread = false;
        }
        // Oldest first, so the newest ends on top.
        for mut entry in other.entries.drain(..).rev() {
            entry.id = self.next_id;
            self.next_id += 1;
            self.add_entry(entry);
        }
    }

    /// The last thing said, whatever its level: for what reads it back, as the
    /// control socket and a failed save's caller.
    pub(in crate::app) fn line(&self) -> &str {
        &self.line.text
    }
    #[cfg(test)]
    pub(in crate::app) fn level(&self) -> Level {
        self.line.level
    }
    /// What the status line shows.
    pub(in crate::app) fn quiet_line(&self) -> &str {
        &self.quiet.text
    }
    /// What the status line sums up, one item per line.
    pub(in crate::app) fn quiet_detail(&self) -> Option<&str> {
        self.quiet.detail.as_deref()
    }
    /// Whether the last thing said has the detail, for tests.
    #[cfg(test)]
    pub(in crate::app) fn detail(&self) -> Option<&str> {
        self.line.detail.as_deref()
    }
    /// Whether the bar is saying something about `topic`.
    pub(in crate::app) fn says(&self, topic: Topic) -> bool {
        self.entries.iter().any(|c| c.topic == Some(topic))
    }
    /// Whether a message says `text` in the bar.
    #[cfg(test)]
    pub(in crate::app) fn has_entry(&self, text: &str) -> bool {
        self.entries.iter().any(|c| c.text == text)
    }
    /// What the message saying `text` in the bar has to say in full.
    #[cfg(test)]
    pub(in crate::app) fn entry_detail(&self, text: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|c| c.text == text)?
            .detail
            .as_deref()
    }
    /// Whether a message in the bar says something containing `text`.
    #[cfg(test)]
    pub(in crate::app) fn has_entry_with(&self, text: &str) -> bool {
        self.entries.iter().any(|c| c.text.contains(text))
    }
    /// How many messages the bar holds.
    #[cfg(test)]
    pub(in crate::app) fn entry_count(&self) -> usize {
        self.entries.len()
    }
    /// All active top-bar entries, newest first.
    pub(in crate::app) fn entries(&self) -> &[Entry] {
        &self.entries
    }
    /// Running work items ready to show.
    pub(in crate::app) fn work(&self) -> &[Work] {
        &self.work
    }
    /// Active work keys and start times, for tests.
    #[cfg(test)]
    pub(in crate::app) fn working_empty(&self) -> bool {
        self.working.is_empty()
    }
    /// Empties the status line. The bar's messages stay.
    pub(in crate::app) fn clear_line(&mut self) {
        self.line = Line::default();
        self.quiet = Line::default();
    }
    /// The lines as they are, for [`Messages::restore_line`] after work whose
    /// progress would replace them.
    pub(in crate::app) fn saved_line(&self) -> (Line, Line) {
        (self.line.clone(), self.quiet.clone())
    }
    pub(in crate::app) fn restore_line(&mut self, (line, quiet): (Line, Line)) {
        self.line = line;
        self.quiet = quiet;
    }

    /// Counts down the messages' time since the last frame, from when each
    /// first showed. Only the one the bar shows: those behind it wait their turn.
    /// Not while the window is in the background or `paused` (the pointer is on
    /// it, or the messages are open), so nothing expires unread.
    pub(in crate::app) fn tick(&mut self, now: f64, paused: bool) {
        let mut elapsed = self.last_time.map_or(0., |last| (now - last).max(0.));
        // A span with the pause at either end counts as paused: it was, for all
        // that can be told, as a window coming back from sleep shows.
        if paused || self.was_paused {
            elapsed = 0.;
        }
        self.last_time = Some(now);
        self.was_paused = paused;
        let shown = self.shown_entry().map(|e| e.id);
        for entry in &mut self.entries {
            // Those behind it wait their turn, but for a result: it is news only
            // now, and would be stale by the time it could show.
            if Some(entry.id) != shown && entry.level != Level::Done {
                continue;
            }
            entry.shown.get_or_insert(now);
            // Its time runs from the frame after it was said.
            if std::mem::replace(&mut entry.counting, true)
                && let Some(left) = &mut entry.left
            {
                *left -= elapsed;
            }
        }
        self.entries.retain(|c| c.left.is_none_or(|left| left > 0.));
    }

    /// The message the bar shows: the worst, the newest of those.
    pub(in crate::app) fn shown_entry(&self) -> Option<&Entry> {
        let worst = self.entries.iter().map(|c| c.level).max()?;
        self.entries.iter().find(|c| c.level == worst)
    }

    /// Dismisses all entries matching `which`, remembering topic-bound failures
    /// so retries of the same failure do not reappear until settled.
    pub(in crate::app) fn dismiss(&mut self, which: impl Fn(&Entry) -> bool) {
        for entry in self.entries.iter().filter(|c| which(c)) {
            if let Some(topic) = entry.topic {
                self.dismissed.push((topic, entry.text.clone()));
            }
        }
        self.entries.retain(|c| !which(c));
    }

    /// The soonest delay until an active message's tint or fade changes without
    /// user input.
    pub(in crate::app) fn next_wake_delay(&self, now: f64) -> Option<Duration> {
        let soonest = self.shown_entry().and_then(|entry| {
            let tint = entry
                .shown
                .filter(|shown| now - shown < TINT)
                .map(|_| 1. / 30.);
            let left = entry
                .left
                .map(|left| if left <= FADE { 1. / 30. } else { left - FADE });
            tint.or(left)
        });
        soonest.map(Duration::from_secs_f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHY: &str = "No camera look fitted: The preview does not line up with the photo (detail correlation 0.40)";

    #[test]
    fn each_thing_is_said_in_one_place() {
        let mut m = Messages::default();
        m.note("Developed in 0.20s");
        m.fail(WHY);
        assert_eq!(
            m.quiet_line(),
            "Developed in 0.20s",
            "not in the status line too"
        );
        assert!(m.has_entry(WHY));
        m.done("Preset created");
        assert_eq!(
            m.quiet_line(),
            "Developed in 0.20s",
            "a result is in the bar, not here"
        );
        assert!(m.has_entry("Preset created"));
        assert_eq!(
            m.line(),
            "Preset created",
            "reading back gets the last said"
        );
    }

    #[test]
    fn a_warning_goes_by_itself_and_not_while_the_pointer_or_window_is_away() {
        let mut m = Messages::default();
        m.warn("Finish what is running first");
        m.tick(0., false);
        m.tick(60., true);
        assert_eq!(m.entries.len(), 1, "paused");
        m.tick(64., false);
        assert_eq!(m.entries.len(), 1, "only the time unpaused counts");
        m.tick(75., false);
        assert!(m.entries.is_empty());
    }

    #[test]
    fn the_bar_shows_the_worst_and_a_warning_behind_it_waits_its_turn() {
        let mut m = Messages::default();
        m.warn("A warning");
        m.fail("A failure");
        assert_eq!(m.shown_entry().unwrap().text, "A failure");
        m.tick(0., false);
        m.tick(3600., false);
        assert!(m.has_entry("A warning"), "not seen yet");
    }

    #[test]
    fn a_result_goes_soon_even_behind_a_failure() {
        let mut m = Messages::default();
        m.done("Exported a.jpg");
        m.tick(0., false);
        m.tick(5., false);
        assert!(m.has_entry("Exported a.jpg"));
        m.tick(7., false);
        assert!(!m.has_entry("Exported a.jpg"), "gone by itself");
        m.done("Exported b.jpg");
        m.fail("A failure");
        m.tick(8., false);
        m.tick(9., false);
        m.tick(16., false);
        assert!(
            !m.has_entry("Exported b.jpg"),
            "stale by the time it could show"
        );
        assert!(m.has_entry("A failure"));
    }

    #[test]
    fn a_new_message_gets_its_whole_time_after_an_idle_window() {
        let mut m = Messages::default();
        m.tick(0., false);
        m.warn("Refused");
        m.tick(60., false);
        assert!(m.has_entry("Refused"));
        m.tick(69., false);
        assert!(m.has_entry("Refused"));
        m.tick(71., false);
        assert!(!m.has_entry("Refused"));
    }

    #[test]
    fn the_same_failure_again_is_one_message() {
        let mut m = Messages::default();
        for _ in 0..50 {
            m.fail("Edits not saved: disk full");
        }
        m.fail("Another");
        assert_eq!(m.entries.len(), 2);
    }

    #[test]
    fn the_same_words_about_different_photos_are_two_messages() {
        let mut m = Messages::default();
        m.fail_with_detail("Exported 0 of 1 · 1 not exported", "a.dng: offline".into());
        m.fail_with_detail("Exported 0 of 1 · 1 not exported", "b.dng: offline".into());
        assert_eq!(m.entries.len(), 2);
    }

    #[test]
    fn closing_the_document_ends_its_failures_only() {
        let mut m = Messages::default();
        m.fail_on(Topic::Save, "Edits not saved: disk full");
        m.fail_on(Topic::Load, "Could not open");
        m.fail_on(Topic::Render, "Render failed");
        m.fail("Preset not created: no room");
        m.document_closed();
        assert_eq!(m.entries.len(), 1);
        assert!(m.has_entry("Preset not created: no room"));
    }

    #[test]
    fn many_messages_keep_failures_over_warnings() {
        let mut m = Messages::default();
        m.fail("The failure");
        for i in 0..100 {
            m.warn(format!("Warning {i}"));
        }
        assert_eq!(m.entries.len(), MOST_ENTRIES);
        assert!(m.has_entry("The failure"));
    }

    #[test]
    fn the_librarys_messages_are_taken_on_once() {
        let mut library = Messages::default();
        let mut m = Messages::default();
        library.fail("Metadata could not be saved: locked");
        m.note("Before");
        m.absorb(&mut library);
        assert_eq!(m.line(), "Metadata could not be saved: locked");
        assert_eq!(m.quiet_line(), "Before");
        assert_eq!(m.entries.len(), 1);
        m.note("After");
        m.absorb(&mut library);
        assert_eq!(m.line(), "After", "already taken");
        assert_eq!(library.line(), "Metadata could not be saved: locked");
    }

    #[test]
    fn a_long_message_splits_into_headline_and_body() {
        assert_eq!(
            headline(WHY),
            (
                "No camera look fitted",
                Some("The preview does not line up with the photo (detail correlation 0.40)")
            )
        );
        assert_eq!(headline("Preset saved"), ("Preset saved", None));
    }

    #[test]
    fn time_paused_is_not_charged_on_resuming() {
        let mut m = Messages::default();
        m.warn("Refused");
        m.tick(0., false);
        m.tick(1., true);
        m.tick(20., false);
        assert!(m.has_entry("Refused"), "almost all of it was paused");
    }

    #[test]
    fn a_new_result_behind_a_failure_gets_its_whole_time() {
        let mut m = Messages::default();
        m.fail("A failure");
        m.tick(2., false);
        m.done("Exported a.jpg");
        m.tick(20., false);
        assert!(m.has_entry("Exported a.jpg"), "posted just now");
        m.tick(25., false);
        assert!(m.has_entry("Exported a.jpg"));
        m.tick(27., false);
        assert!(!m.has_entry("Exported a.jpg"));
    }

    #[test]
    fn the_same_failure_again_keeps_its_place_in_time() {
        let mut m = Messages::default();
        m.fail_on(Topic::Save, "Edits not saved: disk full");
        m.tick(0., false);
        let shown = m.entries[0].shown;
        assert!(shown.is_some());
        m.tick(0.6, false);
        m.fail_on(Topic::Save, "Edits not saved: disk full");
        assert_eq!(m.entries[0].shown, shown, "no new tint on every retry");
    }

    #[test]
    fn a_message_said_again_after_waiting_gets_its_whole_time() {
        let mut m = Messages::default();
        m.warn("A");
        m.tick(0., false);
        m.fail_on(Topic::Save, "A failure");
        m.tick(1., false);
        m.tick(3., false);
        m.settle(Topic::Save);
        m.warn("A");
        m.tick(30., false);
        assert!(m.has_entry("A"), "said just now");
    }
}
