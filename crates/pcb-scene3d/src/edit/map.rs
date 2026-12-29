//! From the features of a model to those of the edited one.

use std::collections::{BTreeMap, BTreeSet};

use super::model::Model;
use crate::feature::Feature;
use crate::loaders::ModelError;
use crate::math::{IDENTITY, Mat4};
use crate::step::source::{Bounds, Source, Surface, bounds, placed};
use crate::step::surgery::Edited;

/// What became of a feature.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(into = "Saved", try_from = "Saved")
)]
pub enum Fate {
    /// It is there under the same id.
    Kept,
    /// It is these now.
    Split(Vec<Feature>),
    /// The edit took it out and put these in its place.
    Replaced(Vec<Feature>),
    /// The edit took it out.
    Deleted,
    /// The new geometry came from outside, and this is the only feature of it at the same place with
    /// the same size and form. A guess.
    Matched(Feature),
    /// The new geometry came from outside, and none or several of its features could be this one.
    /// Bind what refers to it anew.
    Unresolved(Vec<Feature>),
}

impl Fate {
    /// A stable name, the `kind` in the serde form, such as `replaced`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::Split(_) => "split",
            Self::Replaced(_) => "replaced",
            Self::Deleted => "deleted",
            Self::Matched(_) => "matched",
            Self::Unresolved(_) => "unresolved",
        }
    }

    /// The features of the edited model that it names: none when the feature was kept or deleted, and one
    /// when it was matched.
    pub fn features(&self) -> &[Feature] {
        match self {
            Self::Kept | Self::Deleted => &[],
            Self::Matched(one) => std::slice::from_ref(one),
            Self::Split(list) | Self::Replaced(list) | Self::Unresolved(list) => list,
        }
    }
}

/// How a [`Fate`] is saved: with a list of features whichever it is.
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    kind: std::borrow::Cow<'static, str>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    features: Vec<Feature>,
}

#[cfg(feature = "serde")]
impl From<Fate> for Saved {
    fn from(fate: Fate) -> Self {
        Self {
            kind: fate.name().into(),
            features: fate.features().to_vec(),
        }
    }
}

#[cfg(feature = "serde")]
impl TryFrom<Saved> for Fate {
    type Error = String;

    fn try_from(saved: Saved) -> Result<Self, Self::Error> {
        match (&*saved.kind, &saved.features[..]) {
            ("kept", []) => Ok(Self::Kept),
            ("deleted", []) => Ok(Self::Deleted),
            ("matched", [one]) => Ok(Self::Matched(*one)),
            ("split", _) => Ok(Self::Split(saved.features)),
            ("replaced", _) => Ok(Self::Replaced(saved.features)),
            ("unresolved", _) => Ok(Self::Unresolved(saved.features)),
            (kind, features) => Err(format!("no fate `{kind}` with {} features", features.len())),
        }
    }
}

/// What became of every body, shell, face and edge of the active model.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(transparent)
)]
pub struct Mapping(BTreeMap<Feature, Fate>);

impl Mapping {
    /// What became of a feature; `None` for one that the model before did not have.
    pub fn get(&self, feature: Feature) -> Option<&Fate> {
        self.0.get(&feature)
    }

    /// Every feature that was there, with what became of it.
    pub fn iter(&self) -> impl Iterator<Item = (Feature, &Fate)> {
        self.0.iter().map(|(f, fate)| (*f, fate))
    }

    /// Those whose references need a decision: all that were not kept.
    pub fn changed(&self) -> impl Iterator<Item = (Feature, &Fate)> {
        self.iter().filter(|(_, fate)| **fate != Fate::Kept)
    }
}

fn features(source: &Source) -> impl Iterator<Item = Feature> {
    let bodies = source.bodies().keys().map(|id| Feature::Body(*id));
    let shells = source.shells().keys().map(|id| Feature::Shell(*id));
    let faces = source.faces().keys().map(|id| Feature::Face(*id));
    let edges = source.edges().keys().map(|id| Feature::Edge(*id));
    bodies.chain(shells).chain(faces).chain(edges)
}

/// Where a feature is and what it looks like.
struct Look {
    feature: Feature,
    around: Bounds,
    form: String,
}

/// How far apart the boxes around two features may be that count as the same place.
const NEAR_MM: f64 = 0.02;

fn looks(source: &Source, bodies: &BTreeSet<u64>) -> Result<Vec<Look>, ModelError> {
    let mut out = Vec::new();
    for body in bodies {
        let place = source.bodies().get(body).and_then(|b| b.placements.first());
        let place: &Mat4 = place.unwrap_or(&IDENTITY);
        let mut whole = Vec::new();
        let mut edges = BTreeSet::new();
        for face in source.faces_of(Feature::Body(*body)) {
            let read = &source.faces()[&face];
            edges.extend(read.edges().map(|e| e.edge));
            let points = source.triangles(face)?.iter().flatten();
            let Some(around) = placed(points, place) else {
                continue;
            };
            whole.extend([around.0, around.1]);
            let form = match &read.surface {
                Surface::Plane { .. } => "plane",
                Surface::Cylinder { .. } => "cylinder",
                Surface::Cone { .. } => "cone",
                Surface::Sphere { .. } => "sphere",
                Surface::Torus { .. } => "torus",
                Surface::Other { name } => name,
            };
            out.push(Look {
                feature: Feature::Face(face),
                around,
                form: format!("{form} {}", read.loops.len()),
            });
        }
        for edge in edges {
            let points = source.polyline(edge)?;
            if let Some(around) = placed(&points, place) {
                out.push(Look {
                    feature: Feature::Edge(edge),
                    around,
                    form: "edge".to_owned(),
                });
            }
        }
        let around = bounds(whole).unwrap_or_default();
        for feature in source.bodies()[body]
            .shells
            .iter()
            .take(1)
            .map(|s| Feature::Shell(*s))
            .chain([Feature::Body(*body)])
        {
            let form = match feature {
                Feature::Body(_) => "body",
                _ => "shell",
            };
            out.push(Look {
                feature,
                around,
                form: form.to_owned(),
            });
        }
    }
    out.sort_by(|a, b| a.around.0[0].total_cmp(&b.around.0[0]));
    Ok(out)
}

/// For each of `these` the ones of `those` that look like it.
fn alike(these: &[Look], those: &[Look]) -> BTreeMap<Feature, Vec<Feature>> {
    let mut out = BTreeMap::new();
    for one in these {
        let from = one.around.0[0] - NEAR_MM;
        let first = those.partition_point(|l| l.around.0[0] < from);
        let near = |l: &&Look| {
            l.form == one.form
                && (0..3).all(|k| {
                    (l.around.0[k] - one.around.0[k]).abs() <= NEAR_MM
                        && (l.around.1[k] - one.around.1[k]).abs() <= NEAR_MM
                })
        };
        let found = those[first..]
            .iter()
            .take_while(|l| l.around.0[0] <= one.around.0[0] + NEAR_MM)
            .filter(near)
            .map(|l| l.feature);
        out.insert(one.feature, found.collect());
    }
    out
}

pub(super) fn mapping(
    active: &Model,
    model: &Model,
    edited: Option<&Edited>,
    targets: &BTreeSet<u64>,
) -> Result<Mapping, ModelError> {
    let mut out = BTreeMap::new();
    let Some(old) = active.source() else {
        return Ok(Mapping(out));
    };
    let Some(new) = model.source() else {
        out.extend(features(old).map(|f| (f, Fate::Unresolved(Vec::new()))));
        return Ok(Mapping(out));
    };
    // Bodies that came from outside have ids of their own, which mean nothing for the old ones.
    let given: BTreeSet<u64> = match edited {
        Some(e) => e
            .bodies
            .iter()
            .filter(|b| !old.bodies().contains_key(b))
            .copied()
            .collect(),
        None => new.bodies().keys().copied().collect(),
    };
    let from_outside = edited.is_none_or(|e| e.is_given);
    let mut candidates = BTreeMap::new();
    let mut back = BTreeMap::new();
    if from_outside {
        let (these, those) = (looks(old, targets)?, looks(new, &given)?);
        candidates = alike(&these, &those);
        back = alike(&those, &these);
    }
    let of_target: BTreeSet<Feature> = if from_outside {
        let whole = targets.iter().flat_map(|b| {
            let shells = old.bodies()[b].shells.iter().map(|s| Feature::Shell(*s));
            let faces = old.faces_of(Feature::Body(*b));
            let edges = faces.iter().flat_map(|f| old.faces()[f].edges());
            let edges: Vec<Feature> = edges.map(|e| Feature::Edge(e.edge)).collect();
            let faces = faces.iter().map(|f| Feature::Face(*f)).collect::<Vec<_>>();
            shells.chain([Feature::Body(*b)]).chain(faces).chain(edges)
        });
        whole.collect()
    } else {
        BTreeSet::new()
    };
    for feature in features(old) {
        let fate = if of_target.contains(&feature) || edited.is_none() {
            let found = candidates.remove(&feature).unwrap_or_default();
            match found[..] {
                [one] if back.get(&one).is_some_and(|b| b.len() == 1) => Fate::Matched(one),
                _ => Fate::Unresolved(found),
            }
        } else if let Some(parts) = edited.and_then(|e| e.split.get(&feature)) {
            Fate::Split(parts.clone())
        } else if super::has(new, feature) {
            Fate::Kept
        } else if let (Feature::Face(_), Some(e)) = (feature, edited) {
            Fate::Replaced(e.faces.iter().map(|f| Feature::Face(*f)).collect())
        } else {
            Fate::Deleted
        };
        out.insert(feature, fate);
    }
    Ok(Mapping(out))
}
