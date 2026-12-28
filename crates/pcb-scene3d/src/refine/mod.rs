//! Makes a supplied STEP, IGES or VRML model look right: gives its colours the look of metals and
//! standard plastics, and takes writing off it.
//!
//! [`survey`] reads a file and says what is there: each colour with the [`Finish`] it most likely
//! stands for, and each piece of writing with whether it should go. Nothing is changed. [`refine`]
//! then does what a user or a program chose, and nothing that was not named. What it writes is
//! a model file of the same format, STEP for IGES, whose finishes the readers of this crate know again.
//!
//! ```
//! use ecad_model::board::ModelFormat;
//! use pcb_scene3d::refine::{refine, survey};
//!
//! let file = b"#VRML V2.0 utf8
//! Shape {
//!   appearance Appearance { material Material { diffuseColor 0.75 0.75 0.75 } }
//!   geometry IndexedFaceSet {
//!     coord Coordinate { point [0 0 0, 1 0 0, 0 1 0] }
//!     coordIndex [0 1 2 -1]
//!   }
//! }";
//! let found = survey(file, ModelFormat::Wrl)?;
//! assert_eq!(found.colors[0].suggested.id, "metal");
//! let shiny = refine(file, ModelFormat::Wrl, &found.recommended())?;
//! assert_eq!(survey(&shiny, ModelFormat::Wrl)?.colors[0].finish.unwrap().id, "metal");
//! # Ok::<(), pcb_scene3d::refine::RefineError>(())
//! ```
//!
//! Specification: [refining](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/REFINE.md).

mod finish;
mod marks;
mod pieces;
mod skin;
mod triangles;

#[cfg(feature = "step")]
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use ecad_model::board::ModelFormat;
use ecad_model::geometry::Color;

pub use finish::{FINISHES, Finish, FinishKind, finish, suggest};
use marks::Found;
pub use pieces::{FaceShape, ModelFace, ModelPart, Pieces, Select, Spread, pieces};
use skin::Skin;

use crate::loaders::{LoadedModel, ModelError, UNCOLORED, read_bytes};
use crate::math::{cross, length, normalize, sub};
use crate::mesh::Mesh;
use crate::{Material, linear_to_srgb};

type Vec3 = [f64; 3];

/// The key in [`Survey::colors`] and [`Choices::finishes`] of the surfaces to which the file gives
/// no colour.
pub const NO_COLOR: &str = "none";

/// A colour of a model.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ColorUse {
    /// Its sRGB value; `None` for surfaces to which the file gives none.
    pub color: Option<Color>,
    /// Whether it can be seen through somewhere.
    pub is_clear: bool,
    /// How much of the surface of the model has it, from 0 to 1.
    pub share: f64,
    /// The finish that it already has.
    pub finish: Option<&'static Finish>,
    /// The finish that it most likely stands for: the one it has, or [`suggest`]'s.
    pub suggested: &'static Finish,
}

impl ColorUse {
    /// Names it in [`Choices::finishes`]: `#rrggbb`, or [`NO_COLOR`].
    pub fn key(&self) -> String {
        self.color.map_or_else(|| NO_COLOR.to_owned(), key_of)
    }
}

/// What a [`Mark`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarkKind {
    /// A row of letters or digits.
    Writing,
    /// One piece, such as a logo.
    Sign,
}

/// How a [`Mark`] is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Form {
    /// Surfaces of their own that are not joined to the model.
    Loose,
    /// Stands out of a face.
    Raised,
    /// Cut into a face.
    Engraved,
    /// Outlined on a face without a height.
    Flat,
}

/// Writing or a sign on a model.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Mark {
    /// Names it in [`Choices::remove`]. The same for each survey of the same bytes.
    pub id: String,
    /// What it is.
    pub kind: MarkKind,
    /// How it is made.
    pub form: Form,
    /// How many letters or pieces it has.
    pub pieces: usize,
    /// How long it is, how high and how deep, millimetres.
    pub size: [f64; 3],
    /// The corners of the box around it, millimetres.
    pub bounds: [[f64; 3]; 2],
    /// The way it faces.
    pub normal: [f64; 3],
    /// Its surface, to show it.
    pub triangles: Vec<[[f64; 3]; 3]>,
    /// Whether it should go. What only might be writing is not recommended.
    pub is_recommended: bool,
}

/// What is in a model file.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Survey {
    /// The colours, the most used one first.
    pub colors: Vec<ColorUse>,
    /// The writing and signs, the longest first.
    pub marks: Vec<Mark>,
}

/// What to do to a model. The default is nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    /// The [`Finish::id`] for each [`ColorUse::key`]. A colour that is not here stays as it is.
    pub finishes: BTreeMap<String, String>,
    /// The [`Mark::id`]s to take off.
    pub remove: BTreeSet<String>,
    /// Parts of the surface with a finish of their own, whatever their colour. A later one goes over
    /// an earlier one.
    pub areas: Vec<Area>,
}

/// Some pieces of a model and what they are made of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Area {
    /// What a person calls them, such as `Contacts`.
    pub name: String,
    /// The pieces, as [`Pieces::find`] reads them.
    pub pieces: Vec<String>,
    /// The [`Finish::id`].
    pub finish: String,
}

impl Choices {
    /// Whether they leave a model as it is.
    pub fn is_empty(&self) -> bool {
        self.finishes.is_empty() && self.remove.is_empty() && self.areas.is_empty()
    }
}

impl Survey {
    /// The choices to start from: every colour as suggested, except for surfaces without one, and
    /// the recommended marks gone.
    pub fn recommended(&self) -> Choices {
        let colors = self.colors.iter().filter(|c| c.color.is_some());
        let marks = self.marks.iter().filter(|m| m.is_recommended);
        Choices {
            finishes: colors
                .map(|c| (c.key(), c.suggested.id.to_owned()))
                .collect(),
            remove: marks.map(|m| m.id.clone()).collect(),
            areas: Vec::new(),
        }
    }
}

/// Why a model was not refined.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefineError {
    /// The file does not read, or what would be written does not.
    Model(ModelError),
    /// The format cannot be written.
    Unsupported,
    /// The model does not have this colour.
    NoColor(String),
    /// There is no finish with this id.
    NoFinish(String),
    /// The model does not have this mark.
    NoMark(String),
    /// The model has no body, volume or face of this name.
    NoPiece(String),
    /// The mark cannot be taken off, and why.
    Fixed(String, String),
}

impl std::fmt::Display for RefineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Model(e) => e.fmt(f),
            Self::Unsupported => f.write_str("only STEP, IGES and VRML models can be changed"),
            Self::NoColor(key) => write!(f, "the model has no colour {key}"),
            Self::NoFinish(id) => write!(f, "there is no finish {id}"),
            Self::NoMark(id) => write!(f, "the model has no mark {id}"),
            Self::NoPiece(name) => write!(f, "the model has no piece {name}"),
            Self::Fixed(id, why) => write!(f, "mark {id} cannot be removed: {why}"),
        }
    }
}

impl std::error::Error for RefineError {}

impl From<ModelError> for RefineError {
    fn from(e: ModelError) -> Self {
        Self::Model(e)
    }
}

/// A file as the marks were looked for in it.
enum Read {
    #[cfg(feature = "step")]
    Step(Box<crate::step::source::Source>, bool),
    Triangles(LoadedModel),
}

fn open(bytes: &[u8], format: ModelFormat) -> Result<Read, ModelError> {
    match format {
        #[cfg(feature = "step")]
        ModelFormat::Iges => {
            let made = crate::iges::to_step(bytes)?;
            open(made.step.as_bytes(), ModelFormat::Step)
        }
        #[cfg(feature = "step")]
        ModelFormat::Step => {
            let (text, is_latin) = {
                let bytes = plain(bytes)?;
                let text = crate::step::decode(&bytes);
                let is_latin = matches!(text, Cow::Owned(_));
                (text.into_owned(), is_latin)
            };
            let source = crate::step::source::Source::read(&text)?;
            Ok(Read::Step(Box::new(source), is_latin))
        }
        _ => read_bytes(bytes, format).map(Read::Triangles),
    }
}

/// The bytes without the compression that they may have.
#[cfg(feature = "step")]
fn plain(bytes: &[u8]) -> Result<Cow<'_, [u8]>, ModelError> {
    if crate::gzip::is_gzip(bytes) {
        crate::gzip::gunzip(bytes, crate::gzip::MAX_INFLATED).map(Cow::Owned)
    } else {
        Ok(Cow::Borrowed(bytes))
    }
}

/// Says which colours a model has and where writing is on it.
///
/// # Errors
///
/// [`RefineError::Model`] when the file does not read.
pub fn survey(bytes: &[u8], format: ModelFormat) -> Result<Survey, RefineError> {
    let (model, skin) = match open(bytes, format)? {
        #[cfg(feature = "step")]
        Read::Step(source, _) => {
            let skin = Skin::of_step(&source)?;
            let model = source.take_shown().ok_or(ModelError::Unknown)?;
            (model, skin)
        }
        Read::Triangles(model) => {
            let skin = Skin::of_meshes(&model);
            (model, skin)
        }
    };
    if model.is_empty() {
        return Err(ModelError::Empty.into());
    }
    let marks = marks_of(&skin).into_iter().map(|(id, found)| {
        let own = || found.faces.iter().map(|f| &skin.faces[*f]);
        let (lo, hi) = bounds(skin.points(&found.faces));
        Mark {
            id,
            kind: found.kind,
            form: found.form,
            pieces: found.count,
            size: [found.width, found.height, found.depth],
            bounds: [lo, hi],
            normal: found.normal,
            triangles: own().flat_map(|f| f.triangles.iter().copied()).collect(),
            is_recommended: found.is_recommended,
        }
    });
    Ok(Survey {
        colors: colors_of(&model),
        marks: marks.collect(),
    })
}

/// Does to a model what `choices` name, and gives the file with it. Without a choice the bytes come
/// back as they are. Of an IGES file a STEP file is given, without a choice too.
///
/// # Errors
///
/// When the file does not read, a choice names something that is not there, or a mark cannot be
/// taken off. Nothing is done in part.
pub fn refine(
    bytes: &[u8],
    format: ModelFormat,
    choices: &Choices,
) -> Result<Vec<u8>, RefineError> {
    #[cfg(feature = "step")]
    if format == ModelFormat::Iges {
        let made = crate::iges::to_step(bytes)?;
        return refine(made.step.as_bytes(), ModelFormat::Step, choices);
    }
    if choices.is_empty() {
        return Ok(bytes.to_vec());
    }
    if !matches!(format, ModelFormat::Step | ModelFormat::Wrl) {
        return Err(RefineError::Unsupported);
    }
    let mut finishes = BTreeMap::new();
    for (key, id) in &choices.finishes {
        let finish = finish(id).ok_or_else(|| RefineError::NoFinish(id.clone()))?;
        finishes.insert(key.to_ascii_lowercase(), finish);
    }
    let out = match open(bytes, format)? {
        #[cfg(feature = "step")]
        Read::Step(source, is_latin) => {
            // The outlines are only needed to find marks.
            let marks = if choices.remove.is_empty() {
                Vec::new()
            } else {
                let skin = Skin::of_step(&source)?;
                chosen(&skin, &choices.remove)?
                    .into_iter()
                    .map(|(id, found)| found.in_step(&skin, id))
                    .collect()
            };
            let areas = if choices.areas.is_empty() {
                Vec::new()
            } else {
                let found = pieces::Found::of_step(&source)?;
                let painted = found.painted(&choices.areas)?;
                painted
                    .into_iter()
                    .map(|(f, finish)| (found.ids[f], finish))
                    .collect()
            };
            let text = crate::step::refined(&source, &marks, &finishes, &areas)?;
            crate::step::encode(&text, is_latin)
        }
        Read::Triangles(mut model) => {
            check_colors(&model, &finishes)?;
            let mut cover = triangles::Cover::default();
            if !(choices.remove.is_empty() && choices.areas.is_empty()) {
                let skin = Skin::of_meshes(&model);
                if !choices.areas.is_empty() {
                    let found = pieces::Found::of_meshes(&model, &skin);
                    let painted = found.painted(&choices.areas)?.into_iter();
                    let own = painted
                        .flat_map(|(f, finish)| found.own[f].iter().map(move |f| (*f, finish)));
                    cover = triangles::Cover::new(&model, &skin, own.collect());
                }
                let marks = chosen(&skin, &choices.remove)?;
                triangles::remove(&mut model, &skin, &marks, &mut cover);
            }
            triangles::paint(&mut model, &finishes);
            cover.apply(&mut model);
            crate::vrml::write(&model).into_bytes()
        }
    };
    // What cannot be read again is not given out.
    read_bytes(&out, format)?;
    Ok(out)
}

fn check_colors(
    model: &LoadedModel,
    finishes: &BTreeMap<String, &'static Finish>,
) -> Result<(), RefineError> {
    let known: BTreeSet<String> = colors_of(model).iter().map(ColorUse::key).collect();
    match finishes.keys().find(|k| !known.contains(*k)) {
        Some(key) => Err(RefineError::NoColor(key.clone())),
        None => Ok(()),
    }
}

/// The marks with their ids: writing `W1`, `W2`, ... and signs `S1`, ..., the longest first.
fn marks_of(skin: &Skin) -> Vec<(String, Found)> {
    let mut found = marks::find(skin);
    found.sort_by(|a, b| {
        let rank = |f: &Found| (f.kind == MarkKind::Sign, !f.is_recommended);
        (rank(a).cmp(&rank(b)))
            .then(b.width.total_cmp(&a.width))
            .then_with(|| a.faces.cmp(&b.faces))
    });
    let mut counts = [0; 2];
    let ids = found.iter().map(|f| {
        let (letter, count) = match f.kind {
            MarkKind::Writing => ('W', &mut counts[0]),
            MarkKind::Sign => ('S', &mut counts[1]),
        };
        *count += 1;
        format!("{letter}{count}")
    });
    let ids: Vec<String> = ids.collect();
    ids.into_iter().zip(found).collect()
}

fn chosen(skin: &Skin, ids: &BTreeSet<String>) -> Result<Vec<(String, Found)>, RefineError> {
    let mut found = marks_of(skin);
    let known: BTreeSet<&String> = found.iter().map(|(id, _)| id).collect();
    if let Some(id) = ids.iter().find(|id| !known.contains(id)) {
        return Err(RefineError::NoMark(id.clone()));
    }
    found.retain(|(id, _)| ids.contains(id));
    Ok(found)
}

/// `#rrggbb` of a colour.
pub(crate) fn key_of(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// The sRGB colour of a material.
pub(crate) fn color_of(material: &Material) -> Color {
    let [r, g, b, _] = material.color;
    let [r, g, b] = [r, g, b].map(|v| (linear_to_srgb(v).clamp(0.0, 1.0) * 255.0).round() as u8);
    Color { r, g, b, a: 255 }
}

fn colors_of(model: &LoadedModel) -> Vec<ColorUse> {
    let mut out: Vec<ColorUse> = Vec::new();
    for mesh in &model.meshes {
        let Some(material) = model.materials.get(mesh.material) else {
            continue;
        };
        let color = (material.name != UNCOLORED).then(|| color_of(material));
        let is_clear = material.color[3] < 0.95;
        let share = area_of(mesh);
        let finish = finish(&material.name);
        if let Some(known) = out.iter_mut().find(|c| c.color == color) {
            known.share += share;
            known.is_clear |= is_clear;
            known.finish = known.finish.or(finish);
        } else {
            out.push(ColorUse {
                color,
                is_clear,
                share,
                finish,
                suggested: &FINISHES[0],
            });
        }
    }
    let whole: f64 = out.iter().map(|c| c.share).sum();
    for c in &mut out {
        c.share /= whole.max(f64::MIN_POSITIVE);
        let by_color = |color| suggest(color, c.is_clear);
        c.suggested = (c.finish).unwrap_or_else(|| c.color.map_or(&FINISHES[0], by_color));
    }
    out.sort_by(|a, b| b.share.total_cmp(&a.share));
    out
}

fn area_of(mesh: &Mesh) -> f64 {
    let at = |i: u32| mesh.positions[i as usize].map(f64::from);
    let triangles = mesh.indices.as_chunks::<3>().0.iter();
    let twice = triangles.map(|t| {
        let [a, b, c] = t.map(at);
        length(cross(sub(b, a), sub(c, a)))
    });
    twice.sum::<f64>() / 2.0
}

/// The box around some points.
fn bounds(points: impl Iterator<Item = [f64; 3]>) -> ([f64; 3], [f64; 3]) {
    let nothing = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let (lo, hi) = points.fold(nothing, |(lo, hi), p| {
        (
            [0, 1, 2].map(|k| lo[k].min(p[k])),
            [0, 1, 2].map(|k| hi[k].max(p[k])),
        )
    });
    if lo[0] > hi[0] {
        ([0.0; 3], [0.0; 3])
    } else {
        (lo, hi)
    }
}

/// The way that a closed line faces as a whole; `None` when it encloses nothing.
fn plane_of(line: &[Vec3]) -> Option<Vec3> {
    let from = *line.first()?;
    let twice = line.windows(2).fold([0.0; 3], |sum: Vec3, p| {
        let n = cross(sub(p[0], from), sub(p[1], from));
        [0, 1, 2].map(|k| sum[k] + n[k])
    });
    (length(twice) > 1e-9).then(|| normalize(twice))
}
