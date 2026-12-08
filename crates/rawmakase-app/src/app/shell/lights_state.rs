//! Window-free Lights Out mode state.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lights {
    #[default]
    On,
    /// Everything but the photo under black at 80%.
    Dim,
    /// Everything but the photo black.
    Off,
}

impl Lights {
    /// What the next press of L gives.
    pub fn next(self) -> Self {
        match self {
            Self::On => Self::Dim,
            Self::Dim => Self::Off,
            Self::Off => Self::On,
        }
    }
}
