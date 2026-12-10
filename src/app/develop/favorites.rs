//! Develop's Favorites: the controls pinned to the right rail's Favorites tab,
//! in the user's order, and whether the rail shows them. The tab and its
//! Customize view are drawn by `panels::inspector::favorites`; each pinned
//! control is drawn there by its own panel's code.
use crate::app::develop::ops::BANDS;
use crate::model::params::ParameterId;

/// A control that can be pinned to Favorites.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::app) enum Favorite {
    /// A develop setting's slider. Temperature and Tint stand for a rendered
    /// file's relative Temp and Tint too, as their sliders do.
    Setting(ParameterId),
    /// One color band's (0 Red .. 7 Magenta) Hue (0), Saturation (1) or
    /// Luminance (2) in the Color Mixer.
    Hsl { band: usize, channel: usize },
    /// One color band's slider in the Black & White Mix.
    Gray(usize),
    /// The Tone Curve panel's curves, Parametric or Point as the panel shows them.
    ToneCurve,
    /// Crop's Rotate and Flip buttons.
    Orientation,
    /// Basic's Profile Amount, for a profile that has one.
    ProfileAmount,
    /// Lens Corrections' Defringe Amount and hue range of one color, 0 Purple
    /// or 1 Green.
    Defringe(usize),
}

const DEFRINGE: [&str; 2] = ["purple", "green"];

const CHANNELS: [&str; 3] = ["hue", "saturation", "luminance"];

impl Favorite {
    /// The name the session keeps it by: a setting's own name
    /// ([`ParameterId::name`]), `hsl_orange_luminance`, `bw_orange`,
    /// `tone_curve` or `orientation`.
    pub(in crate::app) fn key(self) -> String {
        match self {
            Self::Setting(id) => id.name().into(),
            Self::Hsl { band, channel } => format!(
                "hsl_{}_{}",
                BANDS[band].to_ascii_lowercase(),
                CHANNELS[channel]
            ),
            Self::Gray(band) => format!("bw_{}", BANDS[band].to_ascii_lowercase()),
            Self::ToneCurve => "tone_curve".into(),
            Self::Orientation => "orientation".into(),
            Self::ProfileAmount => "profile_amount".into(),
            Self::Defringe(color) => format!("defringe_{}", DEFRINGE[color]),
        }
    }
    /// The control `key` names, or `None` for a name this release does not know.
    pub(in crate::app) fn from_key(key: &str) -> Option<Self> {
        match key {
            "tone_curve" => return Some(Self::ToneCurve),
            "orientation" => return Some(Self::Orientation),
            "profile_amount" => return Some(Self::ProfileAmount),
            _ => {}
        }
        if let Some(color) = key.strip_prefix("defringe_") {
            return DEFRINGE
                .iter()
                .position(|c| *c == color)
                .map(Self::Defringe);
        }
        let band = |name: &str| BANDS.iter().position(|b| b.eq_ignore_ascii_case(name));
        if let Some(name) = key.strip_prefix("bw_") {
            return band(name).map(Self::Gray);
        }
        if let Some(rest) = key.strip_prefix("hsl_") {
            let (name, channel) = rest.split_once('_')?;
            return Some(Self::Hsl {
                band: band(name)?,
                channel: CHANNELS.iter().position(|c| *c == channel)?,
            });
        }
        ParameterId::named(key).map(Self::Setting)
    }
}

/// The Favorites tab's state: what is pinned, and the Customize view's.
#[derive(Default)]
pub(in crate::app) struct Favorites {
    /// The pinned controls' [`Favorite::key`]s in the user's order, with any a
    /// later release wrote: they are kept, unshown, so they survive going back
    /// to that release.
    keys: Vec<String>,
    /// Whether the rail shows Favorites in Edit's place.
    shown: bool,
    /// Whether `keys` or `shown` changed since the session last saved them.
    unsaved: bool,
    /// Whether the tab shows its Customize view.
    pub(in crate::app) customizing: bool,
    /// Customize's filter text.
    pub(in crate::app) filter: String,
    /// The pinned control Customize is dragging.
    pub(in crate::app) dragged: Option<Favorite>,
}

impl Favorites {
    /// Favorites as the session saved them: `keys` in order, `shown` on the rail.
    /// A key repeated is read once.
    pub(in crate::app) fn from_session(keys: Vec<String>, shown: bool) -> Self {
        let mut unique = Vec::with_capacity(keys.len());
        for key in keys {
            if !unique.contains(&key) {
                unique.push(key);
            }
        }
        Self {
            keys: unique,
            shown,
            ..Self::default()
        }
    }
    /// The keys to save, unknown ones included.
    pub(in crate::app) fn keys(&self) -> &[String] {
        &self.keys
    }
    /// Whether the rail shows Favorites in Edit's place.
    pub(in crate::app) fn shown(&self) -> bool {
        self.shown
    }
    pub(in crate::app) fn show(&mut self, shown: bool) {
        self.unsaved |= self.shown != shown;
        self.shown = shown;
    }
    /// The pinned controls this release knows, in order.
    pub(in crate::app) fn pinned(&self) -> Vec<Favorite> {
        self.keys
            .iter()
            .filter_map(|key| Favorite::from_key(key))
            .collect()
    }
    pub(in crate::app) fn contains(&self, favorite: Favorite) -> bool {
        self.keys.contains(&favorite.key())
    }
    /// Pins `favorite` at the end, or unpins it.
    pub(in crate::app) fn toggle(&mut self, favorite: Favorite) {
        let key = favorite.key();
        if let Some(at) = self.keys.iter().position(|k| *k == key) {
            self.keys.remove(at);
        } else {
            self.keys.push(key);
        }
        self.unsaved = true;
    }
    /// Moves pinned `favorite` to just before pinned `before`, or to the end
    /// with `None`. Keys this release does not know keep their places among
    /// the rest.
    pub(in crate::app) fn move_before(&mut self, favorite: Favorite, before: Option<Favorite>) {
        let place = |keys: &[String], f: Favorite| keys.iter().position(|k| *k == f.key());
        let Some(from) = place(&self.keys, favorite) else {
            return;
        };
        if before == Some(favorite) {
            return;
        }
        let key = self.keys.remove(from);
        let to = match before {
            None => Some(self.keys.len()),
            Some(before) => place(&self.keys, before),
        };
        let to = to.unwrap_or(from);
        self.unsaved |= to != from;
        self.keys.insert(to, key);
    }
}

impl crate::app::Editor {
    /// Saves the session if Favorites changed since it was last saved. A
    /// failed save is reported once and the change kept: the next session save
    /// (another preference, the next photo opened, this after the next change)
    /// writes it.
    pub(in crate::app) fn save_favorites(&mut self) {
        if !std::mem::take(&mut self.view.favorites.unsaved) {
            return;
        }
        if let Err(e) = self.save_session() {
            self.core
                .messages
                .warn(format!("Favorites not saved: {e:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Favorite, Favorites};
    use crate::model::params::ParameterId;

    #[test]
    fn every_favorite_reads_back_from_its_key() {
        let mut all = vec![
            Favorite::ToneCurve,
            Favorite::Orientation,
            Favorite::ProfileAmount,
            Favorite::Defringe(0),
            Favorite::Defringe(1),
        ];
        all.extend(ParameterId::ALL.map(Favorite::Setting));
        for band in 0..8 {
            all.push(Favorite::Gray(band));
            for channel in 0..3 {
                all.push(Favorite::Hsl { band, channel });
            }
        }
        for favorite in all {
            assert_eq!(Favorite::from_key(&favorite.key()), Some(favorite));
        }
        assert_eq!(
            Favorite::Hsl {
                band: 1,
                channel: 2
            }
            .key(),
            "hsl_orange_luminance"
        );
        assert_eq!(Favorite::from_key("hsl_teal_hue"), None);
        assert_eq!(Favorite::from_key("from_a_later_release"), None);
    }

    /// Reordering moves a known control and keeps an unknown key where it
    /// was, so a later release's pin survives; a repeated key reads once.
    #[test]
    fn moving_keeps_unknown_keys_in_place() {
        use Favorite::{Orientation, Setting};
        let [exposure, contrast] = [ParameterId::Exposure, ParameterId::Contrast].map(Setting);
        let mut f = Favorites::from_session(
            ["exposure", "later", "contrast", "exposure", "orientation"]
                .map(String::from)
                .to_vec(),
            true,
        );
        assert_eq!(f.keys(), ["exposure", "later", "contrast", "orientation"]);
        assert_eq!(f.pinned(), [exposure, contrast, Orientation]);
        f.move_before(Orientation, Some(exposure));
        assert_eq!(f.keys(), ["orientation", "exposure", "later", "contrast"]);
        f.move_before(exposure, None);
        assert_eq!(f.keys(), ["orientation", "later", "contrast", "exposure"]);
        f.toggle(exposure);
        assert_eq!(f.keys(), ["orientation", "later", "contrast"]);
        // Neither moves what isn't pinned, nor before it.
        f.move_before(exposure, Some(Orientation));
        f.move_before(Orientation, Some(exposure));
        assert_eq!(f.keys(), ["orientation", "later", "contrast"]);
    }
}
