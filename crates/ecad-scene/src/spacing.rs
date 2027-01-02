//! The shortest clearance and creepage in a scene: between nets of its boards, or a net and a housing, with the
//! packages on the boards and the other bodies of the scene in the way, or without them.
//!
//! Specification: [clearance and creepage](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/SPACING.md).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use ecad_field::V3;
use ecad_field::geometry::around;
use ecad_model::Board;
use ecad_model::board::NetId;
use ecad_model::layer::Layer;
use pcb_scene3d::SceneLayer;
use pcb_scene3d::math::{Mat4, apply, mul, translate};
use pcb_scene3d::spacing::{
    BodyPath, Conductor, On, SpacingEnd, SpacingNote, SpacingOptions, Surroundings, pieces,
};

use crate::scene3d::{CpuMesh, Scene3dData};

/// A mesh whose [`CpuMesh::metallic`] is more than this is metal.
const METAL: f32 = 0.5;

/// What is there besides the boards and what the ways go between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
pub struct Included {
    /// The components on the boards: their bodies are in the way of air and carry creepage, and the leads on
    /// the pads of a net belong to it.
    pub packages: bool,
    /// Everything else in the scene: housings, heat sinks, other boards.
    pub others: bool,
}

/// One of the two things that a way goes between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
pub enum SceneEnd {
    /// The copper of a net.
    Net {
        /// The instance of its board.
        instance: u32,
        /// The net, by its number in that board.
        net: NetId,
    },
    /// A body as a whole, whatever it is made of.
    Part {
        /// Its instance.
        instance: u32,
        /// The component, for one of a board.
        component: Option<usize>,
    },
}

impl SceneEnd {
    fn instance(self) -> u32 {
        match self {
            Self::Net { instance, .. } | Self::Part { instance, .. } => instance,
        }
    }
}

/// What a way starts at, ends at or runs over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
pub enum SceneOn {
    /// Nothing but air.
    Air,
    /// The bare board of an instance.
    Board {
        /// The instance.
        instance: u32,
    },
    /// A body.
    Part {
        /// Its instance.
        instance: u32,
        /// The component, for one of a board.
        component: Option<usize>,
    },
}

/// Something that conducts and is under a creepage path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
pub enum SceneConductor {
    /// Copper of a board.
    Copper {
        /// The instance of the board.
        instance: u32,
        /// Its net. `None` for copper without one.
        net: Option<NetId>,
    },
    /// Metal of a body.
    Part {
        /// Its instance.
        instance: u32,
        /// The component, for one of a board.
        component: Option<usize>,
    },
}

/// A shortest way in a scene.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct ScenePath {
    /// Its length, millimetres.
    pub length: f64,
    /// Its corners in the scene, from the first end to the second.
    pub points: Vec<V3>,
    /// What each line between two corners runs over.
    pub legs: Vec<SceneOn>,
    /// What it starts at and ends at: a board, for its copper, or a body.
    pub ends: [SceneOn; 2],
    /// The copper layer at each end, `None` where there is none.
    pub layers: [Option<Layer>; 2],
    /// The other conductors that a creepage path runs over.
    pub over: Vec<SceneConductor>,
}

/// What a [`SceneSpacing`] leaves out or takes from a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum PartNote {
    /// The component has pads or names a 3D model and shows none, so it is not there.
    NoModel {
        /// The instance of the board.
        instance: u32,
        /// The component.
        component: usize,
    },
    /// The model of the component does not say what is metal. What stands on the pads counts as its leads.
    AssumedLeads {
        /// The instance of the board.
        instance: u32,
        /// The component.
        component: usize,
    },
    /// No metal of the component was found on its pads of a net that was asked for: only the pads count.
    NoLeads {
        /// The instance of the board.
        instance: u32,
        /// The component.
        component: usize,
    },
}

/// The shortest ways between two ends in a scene.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SceneSpacing {
    /// The straight distance, through anything. `None` when an end has nothing.
    pub gap: Option<ScenePath>,
    /// The way through air. `None` when no air reaches one of them.
    pub clearance: Option<ScenePath>,
    /// The way over surfaces. `None` when no surface leads from one to the other.
    pub creepage: Option<ScenePath>,
    /// What was left out or assumed of the boards, each with its instance.
    pub notes: Vec<(u32, SpacingNote)>,
    /// What was left out or assumed of the components.
    pub parts: Vec<PartNote>,
}

/// The names of the boards and bodies that were added.
#[derive(Default)]
struct Names {
    boards: Vec<u32>,
    bodies: Vec<(u32, Option<usize>)>,
}

impl Names {
    fn on(&self, on: On) -> SceneOn {
        let part = |body: usize| {
            let (instance, component) = *self.bodies.get(body)?;
            Some(SceneOn::Part {
                instance,
                component,
            })
        };
        let found = match on {
            On::Board { board } => {
                let instance = self.boards.get(board).copied();
                instance.map(|instance| SceneOn::Board { instance })
            }
            On::Body { body } => part(body),
            _ => None,
        };
        found.unwrap_or(SceneOn::Air)
    }

    fn conductor(&self, conductor: Conductor) -> Option<SceneConductor> {
        match conductor {
            Conductor::Copper { board, net } => Some(SceneConductor::Copper {
                instance: *self.boards.get(board)?,
                net,
            }),
            Conductor::Body { body } => {
                let (instance, component) = *self.bodies.get(body)?;
                Some(SceneConductor::Part {
                    instance,
                    component,
                })
            }
            _ => None,
        }
    }

    fn path(&self, path: BodyPath) -> ScenePath {
        let over = path.over.into_iter().filter_map(|c| self.conductor(c));
        let over: BTreeSet<SceneConductor> = over.collect();
        ScenePath {
            length: path.length,
            points: path.points,
            legs: path.legs.into_iter().map(|on| self.on(on)).collect(),
            ends: path.ends.map(|on| self.on(on)),
            layers: path.layers,
            over: over.into_iter().collect(),
        }
    }
}

/// The triangles of a mesh in the scene.
fn triangles(mesh: &CpuMesh) -> Vec<[V3; 3]> {
    let place = mesh.transform.map(f64::from);
    let all = mesh.indices.as_chunks::<3>().0.iter();
    let own = all.filter_map(|t| mesh.corners(*t));
    own.map(|t| t.map(|p| apply(&place, p))).collect()
}

fn is_metal(mesh: &CpuMesh) -> bool {
    mesh.metallic > METAL || mesh.pin.is_some()
}

/// From board millimetres, with the height from the middle of the board, to the scene.
fn board_place(scene: &Scene3dData, instance: u32) -> Option<Mat4> {
    let ([x, y], _) = scene.instance_board(instance)?;
    let place = scene.instance_transform(instance);
    Some(mul(
        place.matrix(),
        &translate(-f64::from(x), -f64::from(y), 0.0),
    ))
}

/// The shortest ways between two ends in a scene. `boards` are those of its instances; the scene's own is
/// instance 0. What the scene does not have, such as a filtered part, is not in the way. `None` when an end is
/// not there or both are the same.
///
/// Without [`Included::packages`] and [`Included::others`] the ways between two nets of one board are those of
/// [`SpacingFinder`](pcb_scene3d::spacing::SpacingFinder). It can take seconds on a large board, more so for ends
/// that are far apart.
///
/// ```
/// use ecad_scene::Scene3dData;
/// use ecad_scene::spacing::{Included, SceneEnd, spacing};
/// use ecad_model::Board;
/// use pcb_scene3d::spacing::SpacingOptions;
///
/// // From net 3 of the board to the housing, which was added to the scene as instance 1.
/// fn to_housing(scene: &Scene3dData, board: &Board) -> Option<f64> {
///     let live = SceneEnd::Net { instance: 0, net: 3 };
///     let housing = SceneEnd::Part { instance: 1, component: None };
///     let all = Included { packages: true, others: true };
///     let found = spacing(scene, &[(0, board)], [live, housing], all, &SpacingOptions::default())?;
///     Some(found.clearance?.length)
/// }
/// # assert_eq!(to_housing(&Scene3dData::default(), &Board::new(2)), None);
/// ```
pub fn spacing(
    scene: &Scene3dData,
    boards: &[(u32, &Board)],
    ends: [SceneEnd; 2],
    included: Included,
    options: &SpacingOptions,
) -> Option<SceneSpacing> {
    spacing_until(
        scene,
        boards,
        ends,
        included,
        options,
        &AtomicBool::new(false),
    )
}

/// As [`spacing`]. It ends soon after another thread sets `stop`, with `None`.
pub fn spacing_until(
    scene: &Scene3dData,
    boards: &[(u32, &Board)],
    ends: [SceneEnd; 2],
    included: Included,
    options: &SpacingOptions,
    stop: &AtomicBool,
) -> Option<SceneSpacing> {
    let is_stopped = || stop.load(Ordering::Relaxed);
    if ends[0] == ends[1] {
        return None;
    }
    let mut all = Surroundings::new(options);
    all.stop_by(stop);
    let mut names = Names::default();
    let is_wanted =
        |instance: u32| included.others || ends.iter().any(|e| e.instance() == instance);
    for (instance, board) in boards.iter().filter(|(i, _)| is_wanted(*i)) {
        // One that is not in the scene is in nobody's way.
        let Some(place) = board_place(scene, *instance) else {
            continue;
        };
        if is_stopped() {
            return None;
        }
        all.add_board(board, &place);
        names.boards.push(*instance);
    }

    let mut made: [SpacingEnd; 2] = Default::default();
    // Index just the requested nets. Per-package scans of every pad make
    // loading the bodies of a large board quadratic.
    let mut requested = BTreeMap::new();
    for (own, end) in made.iter_mut().zip(ends) {
        if let SceneEnd::Net { instance, net } = end {
            let board = names.boards.iter().position(|i| *i == instance)?;
            let (_, design) = boards
                .iter()
                .find(|(i, b)| *i == instance && net < b.nets.len())?;
            own.nets.push((board, net));
            if included.packages {
                for pad in &design.pads {
                    if pad.net == Some(net)
                        && let Some(component) = pad.component
                    {
                        let (_, asked) = requested
                            .entry((instance, component))
                            .or_insert_with(|| (board, BTreeSet::new()));
                        asked.insert(net);
                    }
                }
            }
        }
    }

    // An explicit endpoint counts even when other bodies of its kind are off.
    let as_end = |instance, component| {
        let part = SceneEnd::Part {
            instance,
            component,
        };
        ends.iter().position(|e| *e == part)
    };
    let mut bodies: BTreeMap<(u32, Option<usize>), Vec<&CpuMesh>> = BTreeMap::new();
    for mesh in &scene.meshes {
        let (instance, component) = (mesh.id.instance, mesh.id.component);
        if !mesh.has_pixels() || mesh.layer == SceneLayer::NotFitted {
            continue;
        }
        let wanted = match component {
            Some(_) => included.packages && is_wanted(instance),
            None if mesh.is_model() => included.others,
            None => continue,
        };
        if wanted || as_end(instance, component).is_some() {
            bodies.entry((instance, component)).or_default().push(mesh);
        }
    }
    let mut parts = BTreeSet::new();
    if included.packages {
        for (instance, board) in boards.iter().filter(|(i, _)| names.boards.contains(i)) {
            let with_pads = board.pads.iter().filter_map(|p| p.component);
            let with_models = board.components.iter().enumerate();
            let with_models = with_models.filter(|(_, c)| c.all_models().next().is_some());
            let expected: BTreeSet<usize> = with_pads.chain(with_models.map(|(i, _)| i)).collect();
            let missing = expected.into_iter().filter(|c| {
                let is_fitted = board.components.get(*c).is_some_and(|c| !c.do_not_populate);
                is_fitted && !bodies.contains_key(&(*instance, Some(*c)))
            });
            parts.extend(missing.map(|component| PartNote::NoModel {
                instance: *instance,
                component,
            }));
        }
    }

    for ((instance, component), meshes) in bodies {
        if is_stopped() {
            return None;
        }
        let end = as_end(instance, component);
        let mut add = |all: &mut Surroundings<'_>, own: Vec<[V3; 3]>, conducts: bool| {
            names.bodies.push((instance, component));
            all.add_body(own, conducts)
        };
        let board = component.filter(|_| end.is_none()).and_then(|component| {
            let (number, asked) = requested.remove(&(instance, component))?;
            Some((number, component, asked))
        });
        let Some((board, component, asked)) = board else {
            for mesh in meshes {
                let body = add(&mut all, triangles(mesh), is_metal(mesh));
                if let Some(end) = end {
                    made[end].bodies.push(body);
                }
            }
            continue;
        };
        // Its leads belong to the nets that they stand on, so each is a body of its own.
        let says_metal = meshes.iter().any(|m| is_metal(m));
        let mut own: Vec<(Vec<[V3; 3]>, bool)> = Vec::new();
        for mesh in meshes {
            let is_lead = is_metal(mesh);
            let triangles = triangles(mesh);
            if is_lead || !says_metal {
                own.extend(pieces(&triangles).into_iter().map(|p| (p, is_lead)));
            } else {
                own.push((triangles, false));
            }
        }
        // Only unlabelled models need a guess. Measure the package body once,
        // even when it is compared with hundreds of much smaller pins.
        let largest = if says_metal {
            None
        } else {
            own.iter()
                .enumerate()
                .map(|(i, (triangles, _))| (i, size(triangles)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        let mut leads = Vec::new();
        for (i, (triangles, is_lead)) in own.into_iter().enumerate() {
            let may_lead = is_lead || !says_metal && Some(i) != largest;
            let body = add(&mut all, triangles, is_lead);
            if may_lead {
                leads.push(body);
            }
        }
        let found = all.nets_of(board, component, &leads, says_metal);
        for (body, net) in leads.iter().zip(&found) {
            for (end, own) in ends.iter().zip(&mut made) {
                if let (
                    SceneEnd::Net {
                        instance: i,
                        net: n,
                    },
                    Some(net),
                ) = (end, net)
                    && (*i, n) == (instance, net)
                {
                    own.bodies.push(*body);
                }
            }
        }
        if asked.iter().any(|net| !found.contains(&Some(*net))) {
            parts.insert(PartNote::NoLeads {
                instance,
                component,
            });
        }
        if !says_metal && asked.iter().any(|net| found.contains(&Some(*net))) {
            parts.insert(PartNote::AssumedLeads {
                instance,
                component,
            });
        }
    }
    if made
        .iter()
        .any(|e| e.nets.is_empty() && e.bodies.is_empty())
    {
        return None;
    }
    let found = all.between(&made[0], &made[1]);
    if is_stopped() {
        return None;
    }
    let instance = |board: usize| names.boards.get(board).copied();
    let notes = found.notes.into_iter();
    Some(SceneSpacing {
        gap: found.gap.map(|p| names.path(p)),
        clearance: found.clearance.map(|p| names.path(p)),
        creepage: found.creepage.map(|p| names.path(p)),
        notes: notes
            .filter_map(|(b, note)| Some((instance(b)?, note)))
            .collect(),
        parts: parts.into_iter().collect(),
    })
}

/// The volume of the box around triangles.
fn size(triangles: &[[V3; 3]]) -> f64 {
    let [low, high] = around(triangles.iter().flatten().copied());
    (0..3).map(|i| (high[i] - low[i]).max(0.0)).product()
}
