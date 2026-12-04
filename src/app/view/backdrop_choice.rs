//! Window-free backdrop choice behind the photo in Develop and the Library's
//! Loupe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Backdrop {
    /// The palette's photo backdrop, which follows the theme.
    #[default]
    Default,
    White,
    LightGray,
    MediumGray,
    DarkGray,
    DarkerGray,
    Black,
}

impl Backdrop {
    /// In the menu's order: the default, then Lightroom's shades from light to
    /// dark.
    pub(in crate::app) const ALL: [Self; 7] = [
        Self::Default,
        Self::White,
        Self::LightGray,
        Self::MediumGray,
        Self::DarkGray,
        Self::DarkerGray,
        Self::Black,
    ];

    /// The name the session keeps; the default keeps none.
    pub(in crate::app) fn key(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::White => Some("white"),
            Self::LightGray => Some("light-gray"),
            Self::MediumGray => Some("medium-gray"),
            Self::DarkGray => Some("dark-gray"),
            Self::DarkerGray => Some("darker-gray"),
            Self::Black => Some("black"),
        }
    }
    /// A name this release doesn't know reads as the default.
    pub(in crate::app) fn from_key(key: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|b| b.key().is_some() && b.key() == key)
            .unwrap_or_default()
    }
    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::White => "White",
            Self::LightGray => "Light Gray",
            Self::MediumGray => "Medium Gray",
            Self::DarkGray => "Dark Gray",
            Self::DarkerGray => "Darker Gray",
            Self::Black => "Black",
        }
    }
    /// Fixed sRGB grey fill behind the photo, matching Lightroom Classic 15's
    /// backdrop shades (`None` for [`Self::Default`], which uses the theme).
    pub(in crate::app) fn gray_fill(self) -> Option<u8> {
        match self {
            Self::Default => None,
            Self::White => Some(255),
            Self::LightGray => Some(209),
            Self::MediumGray => Some(128),
            Self::DarkGray => Some(64),
            Self::DarkerGray => Some(38),
            Self::Black => Some(0),
        }
    }
    /// Fixed contrasting sRGB grey for text drawn straight on the backdrop
    /// (`None` for [`Self::Default`], which uses the theme's tone).
    pub(in crate::app) fn gray_text(self) -> Option<u8> {
        match self {
            Self::Default => None,
            Self::White | Self::LightGray | Self::MediumGray => Some(40),
            Self::DarkGray | Self::DarkerGray | Self::Black => Some(190),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_keys_round_trip_and_unknown_falls_back_to_default() {
        for backdrop in Backdrop::ALL {
            assert_eq!(Backdrop::from_key(backdrop.key()), backdrop);
        }
        assert_eq!(Backdrop::from_key(Some("mauve")), Backdrop::Default);
        assert_eq!(Backdrop::from_key(Some("")), Backdrop::Default);
        assert_eq!(Backdrop::from_key(None), Backdrop::Default);
    }
}
