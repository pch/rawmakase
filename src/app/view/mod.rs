//! The photo views Develop and the Library's Loupe share: the zoom, the magnifier, the minimap
//! and the backdrop behind the photo.
pub(in crate::app) mod backdrop;
pub(in crate::app) use rawmakase_app::app::view::backdrop_choice;
pub(in crate::app) mod magnifier;
pub(in crate::app) mod minimap;
pub(in crate::app) mod navigator;
pub(in crate::app) use rawmakase_app::app::view::zoom;
