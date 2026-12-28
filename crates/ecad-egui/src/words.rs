//! What the lists, buttons and titles beside the views say, in the language of the host.

mod panels;

use std::borrow::Cow;
use std::fmt;

use ecad_draw::measure::Snap;

use crate::assembly::LengthUnit;
use crate::navigation::{Gesture, Motion, NavigationScheme};
use crate::scene3d::{SceneWord, triangles_text};

pub use panels::{ContactWord, FieldWord, FormWord, MaterialWord, PlayWord, SectionWord};

/// What `ItemView`, the lists of layers and gestures, the buttons of the views, the panels, the legends of fields and
/// materials and the rows of controls write and tell a screen reader. [`Display`](fmt::Display) has it in English, and
/// [`translate`] puts other words in its place. The names of layers are those of the drawing or the scene. What a 3D
/// or section view writes itself is in [`SceneWord`], and a panel has the same words in [`Self::Scene`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ViewWord<'a> {
    /// The title of a symbol with one unit.
    Symbol,
    /// The title of a symbol with several units.
    SymbolUnit {
        /// The unit on screen, from 1.
        unit: usize,
        /// How many there are.
        count: usize,
    },
    /// A button.
    PreviousUnit,
    /// A button.
    NextUnit,
    /// The title of a footprint without a name.
    Footprint,
    /// The title of a 3D model.
    Model,
    /// The title of a 3D model whose file was not loaded.
    ModelNotLoaded,
    /// How many triangles a 3D model has.
    Triangles(usize),
    /// The name of a list of layers.
    Layers,
    /// The switch of the layer with this name.
    ShowLayer(&'a str),
    /// An entry in the menu of a layer.
    OnlyThisLayer,
    /// An entry in the menu of a layer.
    ShowAll,
    /// An entry in the menu of a layer.
    HideAll,
    /// The entry in the menu of a layer that shows the copper only.
    Copper,
    /// The entry in the menu of a layer that shows what is shown at first.
    Defaults,
    /// What a gesture does.
    Motion(Motion),
    /// How it is made.
    Gesture(Gesture),
    /// The name of a scheme in the menu.
    Scheme(NavigationScheme),
    /// The name of the list of gestures, before the gestures.
    Navigation(NavigationScheme),
    /// The tooltip of that list.
    ChooseNavigation,
    /// A button.
    FitToView,
    /// A button.
    ZoomIn,
    /// A button.
    ZoomOut,
    /// How large a drawing is shown, in per cent of the size that just fits, after the name of a button.
    ZoomNow(u32),
    /// The switch of a 3D view without perspective.
    Orthographic,
    /// What that means, after its name.
    AboutOrthographic,
    /// The switch of a 3D view of edges.
    Wireframe,
    /// What that means, after its name.
    AboutWireframe,
    /// What a place is on that the pointer takes while measuring in a drawing.
    Snap(Snap),
    /// What a view writes too, such as why there is no value.
    Scene(SceneWord),
    /// The panel of contacts.
    Contact(ContactWord<'a>),
    /// The list of materials.
    Material(MaterialWord<'a>),
    /// The legends, lists and plots of fields.
    Field(FieldWord<'a>),
    /// The form of a generator.
    Form(FormWord<'a>),
    /// The controls of a sequence of frames.
    Play(PlayWord<'a>),
    /// The controls of a section.
    Section(SectionWord<'a>),
}

impl fmt::Display for ViewWord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match *self {
            Self::Symbol => "Symbol",
            Self::SymbolUnit { unit, count } => return write!(f, "Symbol, unit {unit} of {count}"),
            Self::PreviousUnit => "Previous unit",
            Self::NextUnit => "Next unit",
            Self::Footprint => "Footprint",
            Self::Model => "3D model",
            Self::ModelNotLoaded => "3D model (file not loaded)",
            Self::Triangles(count) => return f.write_str(&triangles_text(count)),
            Self::Layers => "Layers",
            Self::ShowLayer(name) => return write!(f, "Show {name}"),
            Self::OnlyThisLayer => "Show only this layer",
            Self::ShowAll => "Show all",
            Self::HideAll => "Hide all",
            Self::Copper => "Copper",
            Self::Defaults => "Defaults",
            Self::Motion(motion) => motion.label(),
            Self::Gesture(gesture) => return gesture.fmt(f),
            Self::Scheme(scheme) => scheme.label(),
            Self::Navigation(scheme) => return write!(f, "Mouse navigation, {}", scheme.label()),
            Self::ChooseNavigation => "Choose how the mouse moves the view",
            Self::FitToView => "Fit to view",
            Self::ZoomIn => "Zoom in",
            Self::ZoomOut => "Zoom out",
            Self::ZoomNow(percent) => return write!(f, "now {percent}%"),
            Self::Orthographic => "Orthographic",
            Self::AboutOrthographic => {
                "parallel edges stay parallel and sizes do not depend on the distance"
            }
            Self::Wireframe => "Wireframe",
            Self::AboutWireframe => "show the models as the edges of their triangles",
            Self::Snap(snap) => snap.label(),
            Self::Scene(word) => return word.fmt(f),
            Self::Contact(word) => return word.fmt(f),
            Self::Material(word) => return word.fmt(f),
            Self::Field(word) => return word.fmt(f),
            Self::Form(word) => return word.fmt(f),
            Self::Play(word) => return word.fmt(f),
            Self::Section(word) => return word.fmt(f),
        };
        f.write_str(text)
    }
}

impl From<SceneWord> for ViewWord<'_> {
    fn from(word: SceneWord) -> Self {
        Self::Scene(word)
    }
}

/// Gives the words of the host for a [`ViewWord`].
pub type Translation = fn(ViewWord<'_>) -> Cow<'static, str>;

fn id() -> egui::Id {
    egui::Id::unique("ecad-egui words")
}

/// Has everything in `ctx` that writes a [`ViewWord`] write what `words` gives for it, from the next frame on:
///
/// ```
/// use ecad_egui::ViewWord;
/// use std::borrow::Cow;
///
/// fn german(word: ViewWord<'_>) -> Cow<'static, str> {
///     match word {
///         ViewWord::ShowAll => "Alle einblenden".into(),
///         ViewWord::ShowLayer(name) => format!("{name} einblenden").into(),
///         other => other.to_string().into(),
///     }
/// }
///
/// ecad_egui::translate(&egui::Context::default(), german);
/// ```
pub fn translate(ctx: &egui::Context, words: Translation) {
    ctx.data_mut(|d| d.insert_temp(id(), words));
}

/// What `ctx` writes for `word`.
pub(crate) fn say<'a>(ctx: &egui::Context, word: impl Into<ViewWord<'a>>) -> Cow<'static, str> {
    let word = word.into();
    match ctx.data(|d| d.get_temp::<Translation>(id())) {
        Some(words) => words(word),
        None => word.to_string().into(),
    }
}

/// The decimals of a length written in `unit` that say as much as `mm` decimals of a millimetre, or a little more.
pub(crate) fn decimals(unit: LengthUnit, mm: usize) -> usize {
    match unit {
        LengthUnit::Mm => mm,
        LengthUnit::Inch => mm + 1,
        LengthUnit::Mil => mm.saturating_sub(2).max(1),
    }
}
