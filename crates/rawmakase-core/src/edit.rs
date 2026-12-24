//! Changing a recipe through the model's rules: a slider as a parameter, by
//! its id, so that what depends on it follows; what a front end needs to draw
//! the slider; presets, and Auto.
use crate::{Error, Image, Photo, Recipe, Result};
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop::black_white::TreatmentChoice;
use rawmakase_engine::develop::{self, Measures, guided};
use rawmakase_interop::{presets, xmp};
use rawmakase_model::model::edit::{change_setting, turn_on_edited_panel};
use rawmakase_model::model::params::ParameterId;

pub use rawmakase_model::model::params::{Control, Scale};

macro_rules! library_parameters {
    ($($id:ident $name:literal => { $($field:tt)+ })*) => {
        /// A develop setting a slider moves, named by [`Parameter::name`]
        /// (`exposure`, `temperature`) and found by [`Parameter::named`]:
        /// the model's list of them, in the desktop's order.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum Parameter {
            $(
                #[doc = concat!("The `", $name, "` setting.")]
                $id,
            )*
        }

        impl Parameter {
            /// Every setting, in the desktop's order.
            pub const ALL: [Self; [$(Self::$id),*].len()] = [$(Self::$id),*];

            pub(crate) const fn id(self) -> ParameterId {
                match self {
                    $(Self::$id => ParameterId::$id,)*
                }
            }

            const fn of(id: ParameterId) -> Self {
                match id {
                    $(ParameterId::$id => Self::$id,)*
                }
            }
        }
    };
}

rawmakase_model::with_parameters!(library_parameters);

impl Parameter {
    /// The setting's name, as RAWmakase's MIDI mappings, control socket and
    /// command line spell it: `exposure`, `sharpening_amount`.
    pub const fn name(self) -> &'static str {
        self.id().name()
    }

    /// The setting named `name`, if there is one.
    pub fn named(name: &str) -> Option<Self> {
        ParameterId::named(name).map(Self::of)
    }
}

/// A Develop preset: an XMP preset, Lightroom's or Camera Raw's, or one of
/// RAWmakase's own. Applied with [`Photo::apply_preset`].
#[derive(Clone, Debug, PartialEq)]
pub struct Preset(pub(crate) xmp::Preset);

impl Preset {
    /// What a preset is known by: `builtin:<UUID>` for one of RAWmakase's,
    /// else its file's path.
    pub fn id(&self) -> &str {
        &self.0.id
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// The group it is listed in.
    pub fn group(&self) -> &str {
        &self.0.group
    }

    /// Whether it is one of RAWmakase's own, which come with it.
    pub fn is_builtin(&self) -> bool {
        self.0.builtin
    }

    /// Whether applying it measures the photo, so it needs the photo's full
    /// decode: Auto Settings, Auto white balance, an automatic B&W mix, or an
    /// Upright mode, which [`Photo::apply_preset`] measures for this photo on
    /// a full decode so that a render shows it as an export does. A preset
    /// that changes a lens setting also drops the photo's own Upright
    /// corrections, which this can't see from the preset alone: pass the full
    /// decode whenever the app holds one.
    pub fn measures_photo(&self) -> bool {
        self.0.measures_photo() || self.0.names_upright()
    }
}

/// A preset applied to a photo's settings, by [`Photo::apply_preset`],
/// [`Photo::apply_settings`] or [`Photo::apply_settings_lenient`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Applied {
    /// The settings, with the preset applied.
    pub recipe: Recipe,
    /// What of the preset did not fit this photo and was left as it was, one
    /// line each. [`Photo::apply_settings`] refuses settings that don't fit,
    /// except a Kelvin white balance on a rendered file, which applies to RAW
    /// files only: it is left out and listed here, as `apply_preset` and
    /// `apply_settings_lenient` list it.
    pub skipped: Vec<String>,
    /// The profile used in place of one the preset names that this camera
    /// lacks, by name. [`Photo::apply_settings`] stands one in as a photo's
    /// own settings or a built-in preset do (RAWmakase's own for a missing
    /// Adobe profile), and refuses other settings that name such a profile.
    pub substitute: Option<String>,
    /// Why the edit's Guided Upright, measured on the full decode the call
    /// was given, corrects less than its guides might. `None` when its
    /// guides solve, when there was nothing to measure, and when there was
    /// no full decode to measure it on. A [`GuidedUpright::Partial`] is
    /// reported once: the recipe then holds its correction, so later calls
    /// and the export measure nothing and return nothing. A
    /// [`GuidedUpright::NotApplied`] leaves the Upright unmeasured, and is
    /// reported again each time it is measured.
    pub upright: Option<GuidedUpright>,
}

/// What became of a Guided Upright whose guides could not be solved as
/// drawn, measured on the photo's full decode. `{}` prints the reason, in
/// Develop's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GuidedUpright {
    /// Corrected as nearly as the guides allow, and kept in the recipe, so a
    /// render shows what an export writes.
    Partial(UprightIssue),
    /// Corrected nothing, and left unmeasured: a render leaves it out, and
    /// [`Photo::export`](crate::Photo::export) measures it again on its full
    /// decode and reports the same reason
    /// ([`Notice::GuidedUpright`](crate::Notice::GuidedUpright)).
    NotApplied(UprightIssue),
}

impl GuidedUpright {
    /// Why, whether the guides corrected anything or not.
    pub const fn issue(self) -> UprightIssue {
        match self {
            Self::Partial(issue) | Self::NotApplied(issue) => issue,
        }
    }
}

impl std::fmt::Display for GuidedUpright {
    /// The reason, as Develop's status line shows it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.issue().fmt(f)
    }
}

/// Why a Guided Upright's guides correct less than they might: the reasons
/// Develop gives, for an app to match on, and [`UprightIssue::message`] to
/// show, which `{}` prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UprightIssue {
    /// Fewer than two guides to go by.
    TooFew,
    /// A guide too short to measure was left out.
    TooShort,
    /// Two guides of one kind lie along one line, so they count as one.
    SameLine,
    /// The guides call for turning the camera too far.
    TooSteep,
    /// The guides ask for more than one turn of the camera can give.
    Disagree,
}

impl UprightIssue {
    pub(crate) const fn of(issue: guided::Issue) -> Self {
        match issue {
            guided::Issue::TooFew => Self::TooFew,
            guided::Issue::TooShort => Self::TooShort,
            guided::Issue::SameLine => Self::SameLine,
            guided::Issue::TooSteep => Self::TooSteep,
            guided::Issue::Disagree => Self::Disagree,
        }
    }

    const fn engine(self) -> guided::Issue {
        match self {
            Self::TooFew => guided::Issue::TooFew,
            Self::TooShort => guided::Issue::TooShort,
            Self::SameLine => guided::Issue::SameLine,
            Self::TooSteep => guided::Issue::TooSteep,
            Self::Disagree => guided::Issue::Disagree,
        }
    }

    /// The reason in Develop's words, as its status line shows it: "Guided
    /// Upright: draw two or more guides along verticals or horizontals".
    pub fn message(self) -> &'static str {
        self.engine().message()
    }
}

impl std::fmt::Display for UprightIssue {
    /// [`UprightIssue::message`].
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl Photo {
    /// Sets `parameter` of `recipe` to `value`, in the recipe's units, and
    /// brings along what the change implies: a new Temp or Tint gives the white
    /// balance the renderer multiplies by, for this photo. A switched-off
    /// panel the slider is in is turned back on, as Lightroom does, so the
    /// change shows; so it is by the other changes here, a profile, a preset
    /// and Auto, when they touch only that panel.
    ///
    /// On a rendered file (a JPEG, say) Temp and Tint are relative sliders, and
    /// `Parameter::Temperature` and `Parameter::Tint` move those.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a value a recipe
    /// may not hold; the recipe is then unchanged.
    pub fn set(&self, recipe: &mut Recipe, parameter: Parameter, value: f32) -> Result<()> {
        let id = parameter.id().for_photo(Some(self.facts()));
        let d = id.descriptor();
        if !value.is_finite() || !d.valid.contains(&value) {
            return Err(Error::of(
                rawmakase_model::error::Invalid::new(format!(
                    "{} must be between {} and {}",
                    d.label,
                    id.text(*d.valid.start()),
                    id.text(*d.valid.end()),
                ))
                .into(),
            ));
        }
        let before = recipe.0.clone();
        change_setting(&mut recipe.0, id, Some(self.facts()), |r| {
            *id.value_mut(r) = value;
        });
        turn_on_edited_panel(&before, &mut recipe.0);
        Ok(())
    }

    /// Chooses `profile`, one of [`Photo::profiles`] or one read for this
    /// photo ([`Photo::load_profile`]), as the desktop's Profile menu does: a newly chosen profile starts at 100%, as in
    /// Lightroom, the camera baseline and white balance controls become the
    /// new profile's, and the treatment follows it: a monochrome profile
    /// turns Black & White on, and a colour one after it turns it off.
    /// Choosing the profile the recipe has changes nothing.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a profile of
    /// another camera.
    pub fn set_profile(&self, recipe: &mut Recipe, profile: &crate::Profile) -> Result<()> {
        let listed = self
            .camera_profiles()
            .iter()
            .any(|p| std::sync::Arc::ptr_eq(p, &profile.0));
        if !listed {
            profile
                .0
                .ensure_camera(self.facts())
                .map_err(|e| Error::of(rawmakase_model::error::Invalid::from_error(e).into()))?;
        }
        let before = recipe.0.clone();
        let r = &mut recipe.0;
        if r.profile.as_ref() != Some(&profile.0) {
            let old = r.profile.replace(profile.0.clone());
            r.profile_amount = 1.;
            r.profile_changed(self.facts());
            // Black & White follows a monochrome profile, and Color a colour
            // one after it. Without the decoded photo there is no Auto mix to
            // measure for a first conversion, as when the desktop fits a
            // Camera Look.
            r.follow_profile_treatment(old.as_deref(), None);
        }
        turn_on_edited_panel(&before, r);
        Ok(())
    }

    /// Reads the camera profile at `path` for this photo: a DCP made for its
    /// camera, or an XMP look over a profile installed for it. Chosen with
    /// [`Photo::set_profile`].
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a profile of
    /// another camera, [`ErrorKind::Missing`](crate::ErrorKind::Missing) when
    /// there is no file.
    pub fn load_profile(&self, path: impl AsRef<std::path::Path>) -> Result<crate::Profile> {
        self.context()
            .profiles()
            .load(path.as_ref(), self.facts())
            .map(crate::Profile)
            .map_err(Error::of)
    }

    /// `parameter`'s value in `recipe`, in the recipe's units, for the setting
    /// it moves on this photo.
    pub fn value(&self, recipe: &Recipe, parameter: Parameter) -> f32 {
        parameter
            .id()
            .for_photo(Some(self.facts()))
            .value(&recipe.0)
    }

    /// `parameter`'s slider for this photo, with its value in `recipe`.
    pub fn control(&self, recipe: &Recipe, parameter: Parameter) -> Control {
        let mut control = parameter
            .id()
            .for_photo(Some(self.facts()))
            .control(&recipe.0);
        // Named as asked: a rendered file's relative Temp is still Temp's.
        control.id = parameter.name();
        control
    }

    /// `preset` applied at 100% to `recipe`, as Develop applies one: what
    /// fits this photo, the rest reported. Its Auto settings (Auto Tone, Auto
    /// White Balance, an automatic B&W mix) are measured on `image`, this
    /// photo's decode; without it they leave the settings as they are. A
    /// preset's Upright mode, or its Straighten Auto, is measured for this
    /// photo on `image` when it is a full decode, as Develop measures it once
    /// the full image is there, so a render shows what an export writes.
    /// Measured on nothing or on a half-size draft, which gives other
    /// corrections, it is left without them: a render leaves it out and
    /// [`Photo::export`](crate::Photo::export) measures it on its full decode.
    /// A Guided Upright whose guides can't be solved as drawn says why in
    /// [`Applied::upright`]: guides that correct nothing are left
    /// unmeasured too, for the export to measure and report
    /// ([`Notice::GuidedUpright`](crate::Notice::GuidedUpright)), and guides
    /// that correct only as nearly as they allow are measured here. Pass the
    /// full decode whenever the app holds one: a preset that changes a lens
    /// setting drops this photo's Upright corrections too.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for an image that is
    /// not this photo's decode.
    pub fn apply_preset(
        &self,
        recipe: &Recipe,
        preset: &Preset,
        image: Option<&Image>,
    ) -> Result<Applied> {
        image.map(|i| self.decoded_here(i)).transpose()?;
        let measures = image.map(|i| Measures(i.camera()));
        let applied = presets::apply_to_photo(
            &preset.0,
            &recipe.0,
            self.facts(),
            self.camera_profiles(),
            measures
                .as_ref()
                .map(|m| m as &dyn rawmakase_interop::xmp::PhotoMeasures),
            self.context().lensfun(),
        )
        .map_err(Error::of)?;
        let mut done = turned_on(&recipe.0, applied.recipe);
        let upright = measured_on(&mut done, image);
        Ok(Applied {
            recipe: Recipe(done),
            skipped: applied.skipped,
            substitute: applied.substitute,
            upright,
        })
    }

    /// The XMP's settings as they stand, applied over `recipe` whole or not
    /// at all: what they record is kept, Upright's corrections and the panel
    /// switches among them, where [`Photo::apply_preset`] applies what fits
    /// this photo, with its own Upright, as Develop applies a preset. Whether
    /// the XMP is a photo's own settings (a sidecar, as Camera Raw writes
    /// one) or a preset is the file's to say, and the settings mean what it
    /// says. Its Auto settings are measured on `image`, this photo's decode,
    /// which only a preset that [measures the photo](Preset::measures_photo)
    /// needs; without it they leave the settings as they are, as
    /// [`Photo::apply_preset`]'s do. An Upright mode recorded without its
    /// corrections is measured on a full decode, as `apply_preset` measures
    /// one, and a Guided Upright's guides that can't be solved say why in
    /// [`Applied::upright`]; settings that change a lens setting drop the
    /// photo's own corrections too, so pass the full decode whenever the app
    /// holds one. A Kelvin white balance on a rendered file is left out, as
    /// Lightroom leaves it, and listed in [`Applied::skipped`]; nothing else
    /// is skipped. A profile stood in for one this camera lacks is named in
    /// [`Applied::substitute`], as `apply_preset` names it.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for an image that is
    /// not this photo's decode; settings that can't be applied whole (a
    /// profile this camera lacks with no stand-in, a setting RAWmakase
    /// doesn't render) are
    /// refused saying why, as `Missing(Profile)` for a profile and otherwise
    /// `Other`. For Lightroom-style best effort that skips unsupported spots,
    /// masks or settings and reports them in [`Applied::skipped`], use
    /// [`Photo::apply_settings_lenient`].
    pub fn apply_settings(
        &self,
        recipe: &Recipe,
        settings: &Preset,
        image: Option<&Image>,
    ) -> Result<Applied> {
        image.map(|i| self.decoded_here(i)).transpose()?;
        let measures = image.map(|i| Measures(i.camera()));
        settings
            .0
            .apply(
                &recipe.0,
                self.facts(),
                self.camera_profiles(),
                measures
                    .as_ref()
                    .map(|m| m as &dyn rawmakase_interop::xmp::PhotoMeasures),
                self.context().lensfun(),
            )
            .map(|mut done| {
                let upright = measured_on(&mut done, image);
                Applied {
                    recipe: Recipe(done),
                    skipped: settings
                        .0
                        .ignored_white_balance(self.facts())
                        .into_iter()
                        .collect(),
                    substitute: settings
                        .0
                        .profile_substitute(self.facts(), self.camera_profiles())
                        .map(|(_, used)| used),
                    upright,
                }
            })
            .map_err(Error::of)
    }

    /// The XMP's settings applied over `recipe` on a best-effort basis, through
    /// the same lenient pipeline as Lightroom catalog import: keeping what the
    /// file records of this photo (Upright's stored corrections and panel
    /// switches, as [`Photo::apply_settings`] does, rather than re-analysing
    /// Upright or turning panels back on as [`Photo::apply_preset`] does),
    /// translating pre-2012 tone controls on photo sidecars, and preserving
    /// `CameraProfile` when an enhanced `Look` is missing. Unsupported spots,
    /// masks or settings — such as `heal_patchmatch` spots, AI masks, unknown
    /// settings or a profile this camera lacks with no stand-in — are left out
    /// and listed in [`Applied::skipped`] while the remaining settings apply. A
    /// profile stood in for one this camera lacks is named in
    /// [`Applied::substitute`], as [`Photo::apply_settings`] and
    /// [`Photo::apply_preset`] name it.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for an image that is
    /// not this photo's decode or when the resulting recipe does not validate.
    pub fn apply_settings_lenient(
        &self,
        recipe: &Recipe,
        settings: &Preset,
        image: Option<&Image>,
    ) -> Result<Applied> {
        image.map(|i| self.decoded_here(i)).transpose()?;
        let measures = image.map(|i| Measures(i.camera()));
        rawmakase_interop::lr_develop::apply_settings_lenient(
            &settings.0,
            &recipe.0,
            self.facts(),
            self.camera_profiles(),
            measures
                .as_ref()
                .map(|m| m as &dyn rawmakase_interop::xmp::PhotoMeasures),
            self.context().lensfun(),
        )
        .map(|mut out| {
            let upright = measured_on(&mut out.recipe, image);
            Applied {
                recipe: Recipe(out.recipe),
                skipped: out.skipped,
                substitute: out.substitute.map(|(_, used)| used),
                upright,
            }
        })
        .map_err(Error::of)
    }

    /// Saves `recipe`, this photo's edit, as a RAWmakase preset at `path`,
    /// for other photos to start from: what
    /// [`Context::recipe_from_preset`](crate::Context::recipe_from_preset) and
    /// `rawmakase render --recipe` read.
    ///
    /// A preset is not the whole edit: spot removal stays with its photo, and
    /// a mask made from a selection is refused. An app that keeps a photo's
    /// edit keeps [`Recipe::to_json`](crate::Recipe::to_json), the whole of it.
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a recipe that does
    /// not validate.
    pub fn save_as_preset(&self, recipe: &Recipe, path: impl AsRef<std::path::Path>) -> Result<()> {
        recipe.validate()?;
        presets::save_preset(path.as_ref(), &recipe.0, self.facts()).map_err(Error::of)
    }

    /// `recipe` with Exposure, Contrast, Highlights, Shadows, Whites, Blacks
    /// and Vibrance estimated from `image`, this photo's decode, as the Basic
    /// panel's Auto applies them; white balance and the rest are kept.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for an image that is
    /// not this photo's decode.
    pub fn auto_tone(&self, recipe: &Recipe, image: &Image, cancel: Cancel<'_>) -> Result<Recipe> {
        self.decoded_here(image)?;
        develop::auto_tone(image.camera(), &recipe.0, cancel)
            .map(|r| Recipe(turned_on(&recipe.0, r)))
            .map_err(Error::of)
    }

    /// `recipe` with the white balance that renders `image`'s near-neutral
    /// areas neutral, as the As Shot menu's Auto.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for an image that is
    /// not this photo's decode.
    pub fn auto_white_balance(
        &self,
        recipe: &Recipe,
        image: &Image,
        cancel: Cancel<'_>,
    ) -> Result<Recipe> {
        self.decoded_here(image)?;
        develop::auto_white_balance(image.camera(), &recipe.0, cancel)
            .map(|r| Recipe(turned_on(&recipe.0, r)))
            .map_err(Error::of)
    }

    /// The film this photo is a negative of, as far as its file says:
    /// [`Film::BlackWhite`] for one that stores a single grey sample a pixel,
    /// a monochrome DNG ([`Metadata::monochrome`](crate::Metadata::monochrome))
    /// or a rendered file (a TIFF, a PNG…), as a scanner writes black & white
    /// film; [`Film::Color`] for any other. Nothing is guessed from the
    /// picture: black & white film scanned in colour, or saved as RGB, is a
    /// colour file. Known once the photo is open, without decoding it.
    pub fn film_of(&self) -> Film {
        let facts = self.facts();
        if facts.monochrome || facts.grey_file {
            Film::BlackWhite
        } else {
            Film::Color
        }
    }

    /// `recipe` converting a negative of `film`, as the Negative panel's Film
    /// choice sets it: a conversion the recipe has keeps its film base, with
    /// its levels carried to the new film as the panel carries them; a new
    /// one has neither measured yet; and Color on the default
    /// look, RAWmakase Color, takes RAWmakase Standard as its profile.
    pub fn convert_negative(&self, recipe: &Recipe, film: Film) -> Recipe {
        let mut converted = recipe.0.clone();
        // As the panel: a conversion measured in an earlier release's decode of
        // this scan is carried into the current one before its film changes, so
        // its levels are averaged in the values they render in.
        if let Some(n) = converted.negative.as_mut() {
            *n = n.for_photo(self.facts());
        }
        converted.set_negative_film(Some(film.model()));
        Recipe(converted)
    }

    /// `recipe` with its negative conversion's levels measured on `image`,
    /// this photo's decode, as the Negative panel's Auto measures them, inside
    /// the recipe's crop: only the levels change, so the film, a picked film
    /// base and every other setting are kept. Not the Basic panel's Auto
    /// ([`auto_tone`](Self::auto_tone)), which measures the positive this
    /// gives.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for an image that is
    /// not this photo's decode. An error too for a recipe without a
    /// conversion ([`convert_negative`](Self::convert_negative)) and for a
    /// frame Auto can't level: one blank or flat inside the crop, or with too
    /// little unclipped film there.
    pub fn auto_negative_levels(
        &self,
        recipe: &Recipe,
        image: &Image,
        cancel: Cancel<'_>,
    ) -> Result<Recipe> {
        self.decoded_here(image)?;
        let measured =
            develop::auto_negative(image.camera(), &recipe.0, cancel).map_err(Error::of)?;
        let mut levelled = recipe.0.clone();
        if let Some(n) = levelled.negative.as_mut() {
            *n = n.with_levels_of(&measured.conversion);
        }
        Ok(Recipe(levelled))
    }
}

/// The kind of film a scan is a negative of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Film {
    /// A colour negative, orange mask and all.
    Color,
    /// A black & white negative.
    BlackWhite,
}

impl Film {
    fn model(self) -> rawmakase_model::model::negative::FilmType {
        use rawmakase_model::model::negative::FilmType;
        match self {
            Film::Color => FilmType::Colour,
            Film::BlackWhite => FilmType::BlackWhite,
        }
    }
    pub(crate) fn of(film: rawmakase_model::model::negative::FilmType) -> Self {
        use rawmakase_model::model::negative::FilmType;
        match film {
            FilmType::Colour => Film::Color,
            FilmType::BlackWhite => Film::BlackWhite,
        }
    }
}

/// Measures what `recipe` has yet to measure of the photo on `image`, its
/// full decode: a Straighten Auto copied from another photo, and Upright's
/// corrections, as the desktop measures them once a photo's full image is
/// there and its batch export measures them. Returns why a Guided Upright's
/// guides could not be solved, if they couldn't.
pub(crate) fn measure(
    recipe: &mut rawmakase_model::model::recipe::Recipe,
    image: &rawmakase_model::camera_data::CameraImage,
) -> Option<UprightIssue> {
    let issue = rawmakase_engine::develop::upright::complete(recipe, image)?;
    (recipe.upright.mode == rawmakase_model::model::transform::UprightMode::Guided)
        .then_some(UprightIssue::of(issue))
}

/// [`measure`] on `image` when it is a full decode; a half-size draft gives
/// other corrections than the full image, so it measures nothing. Guides
/// that correct nothing, for whatever reason, leave the Upright unmeasured,
/// for the export to measure and say why
/// ([`Notice::GuidedUpright`](crate::Notice)); guides that correct as nearly
/// as they allow are kept, so a render shows what the export writes. Returns
/// which of the two, and why, when the guides could not be solved.
fn measured_on(
    recipe: &mut rawmakase_model::model::recipe::Recipe,
    image: Option<&Image>,
) -> Option<GuidedUpright> {
    use rawmakase_model::model::transform::UprightMode;
    const IDENTITY: [f32; 9] = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
    let image = image.filter(|i| i.camera().photo_scale() >= 1.)?;
    let mut measured = recipe.clone();
    let issue = measure(&mut measured, image.camera());
    let corrected_nothing = measured
        .upright
        .corrections
        .get(UprightMode::Guided.code())
        .is_none_or(|m| m.iter().zip(IDENTITY).all(|(a, b)| (a - b).abs() < 1e-6));
    let upright = issue.map(|issue| {
        if corrected_nothing {
            measured.upright = recipe.upright.clone();
            GuidedUpright::NotApplied(issue)
        } else {
            GuidedUpright::Partial(issue)
        }
    });
    *recipe = measured;
    upright
}

/// `after`, an edit of `before`, with a switched-off panel turned back on
/// when the edit touched only its settings, as Lightroom does and the
/// desktop's edit session does after each edit, so that the edit shows.
fn turned_on(
    before: &rawmakase_model::model::recipe::Recipe,
    mut after: rawmakase_model::model::recipe::Recipe,
) -> rawmakase_model::model::recipe::Recipe {
    turn_on_edited_panel(before, &mut after);
    after
}

impl crate::Context {
    /// The presets: RAWmakase's built-in ones and those installed in the
    /// context's data folders, in the order the desktop lists them, and the
    /// files that could not be read.
    pub fn presets(&self) -> (Vec<Preset>, Vec<String>) {
        let library = self.preset_library().load();
        (
            library.presets.into_iter().map(Preset).collect(),
            library.errors,
        )
    }

    /// The recipe a RAWmakase preset holds, as [`Photo::save_as_preset`]
    /// writes one and `rawmakase render --recipe` takes, to render as it
    /// stands, without the Upright corrections of the photo it was saved
    /// from. [`Context::load_preset`](crate::Context::load_preset) reads XMP
    /// presets, not this file.
    ///
    /// [`ErrorKind::Missing`](crate::ErrorKind::Missing) when there is no
    /// file.
    pub fn recipe_from_preset(&self, path: impl AsRef<std::path::Path>) -> Result<Recipe> {
        presets::load_preset(path.as_ref())
            .map(|preset| Recipe(preset.recipe))
            .map_err(Error::of)
    }

    /// Reads the XMP preset at `path`, Lightroom's or Camera Raw's, to apply
    /// to a photo with [`Photo::apply_preset`]. A preset
    /// [`Photo::save_as_preset`] wrote is read by
    /// [`Context::recipe_from_preset`](crate::Context::recipe_from_preset) instead.
    ///
    /// [`ErrorKind::Missing`](crate::ErrorKind::Missing) when there is no
    /// file.
    pub fn load_preset(&self, path: impl AsRef<std::path::Path>) -> Result<Preset> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| Error::of(e.into()))?;
        xmp::parse(path, &text).map(Preset).map_err(Error::of)
    }

    /// Reads an XMP photo sidecar at `path` under photo-settings rules even
    /// when the writer omitted `photoshop:SidecarForExtension`.
    pub fn load_photo_settings(&self, path: impl AsRef<std::path::Path>) -> Result<Preset> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| Error::of(e.into()))?;
        xmp::parse_photo_settings(path, &text)
            .map(Preset)
            .map_err(Error::of)
    }
}
