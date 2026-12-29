//! The exact geometry behind a STEP model: its bodies, faces, loops and edges with their ids in the
//! file, what is open or missing in them, and where the bodies stand.
//!
//! Loading a model for display ([`super::read`]) keeps triangles only. [`Source`] is for a host
//! that measures, picks or edits. Reading it costs the parsing of the file; triangles are made the
//! first time something asks for them.
//!
//! Lengths are in millimetres. The coordinates of a body are its own, before the assembly of the
//! file places it; [`Body::placements`] take them to the coordinates of the model.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::{
    Index, Loading, Parameter, Record, Records, TOLERANCE_MM, args, as_f64, as_ref, mesh_shells,
    refs, repair,
};
use crate::feature::Feature;
use crate::loaders::{LoadedModel, ModelError};
use crate::math::{IDENTITY, Mat4, apply, cross, dot, length, mul, normalize, sub};

/// A point or a direction.
pub type Vec3 = [f64; 3];

/// A corner of the box around something, and the opposite one.
pub type Bounds = (Vec3, Vec3);

/// An origin with two directions at right angles; the third is `axis` × `reference`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Frame {
    /// The origin.
    pub origin: Vec3,
    /// Unit normal of a plane, or axis of what turns about one.
    pub axis: Vec3,
    /// Unit direction at right angles to the axis.
    pub reference: Vec3,
}

/// Saves the values that have no name of their own beside the ones that have.
#[cfg(feature = "serde")]
mod saved {
    pub(super) mod frame {
        use super::super::Frame;

        #[derive(serde::Serialize, serde::Deserialize)]
        struct Named {
            frame: Frame,
        }

        pub(crate) fn serialize<S: serde::Serializer>(
            frame: &Frame,
            to: S,
        ) -> Result<S::Ok, S::Error> {
            serde::Serialize::serialize(&Named { frame: *frame }, to)
        }

        pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(
            from: D,
        ) -> Result<Frame, D::Error> {
            <Named as serde::Deserialize>::deserialize(from).map(|named| named.frame)
        }
    }

    pub(super) mod name {
        use std::borrow::Cow;

        #[derive(serde::Serialize, serde::Deserialize)]
        struct Named<'a> {
            name: Cow<'a, str>,
        }

        pub(crate) fn serialize<S: serde::Serializer>(
            name: &str,
            to: S,
        ) -> Result<S::Ok, S::Error> {
            serde::Serialize::serialize(&Named { name: name.into() }, to)
        }

        pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(
            from: D,
        ) -> Result<String, D::Error> {
            <Named<'_> as serde::Deserialize>::deserialize(from)
                .map(|named| named.name.into_owned())
        }
    }
}

/// The surface a face lies on.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Surface {
    /// A plane; the axis is its normal.
    Plane(#[cfg_attr(feature = "serde", serde(with = "saved::frame"))] Frame),
    /// A cylinder about the axis.
    Cylinder {
        /// Its axis.
        frame: Frame,
        /// Radius.
        radius: f64,
    },
    /// A cone about the axis.
    Cone {
        /// Its axis; the origin is where the radius is measured.
        frame: Frame,
        /// Radius at the origin.
        radius: f64,
        /// Half of the opening angle, radians.
        half_angle: f64,
    },
    /// A sphere about the origin.
    Sphere {
        /// Its centre.
        frame: Frame,
        /// Radius.
        radius: f64,
    },
    /// A torus about the axis.
    Torus {
        /// Its centre and axis.
        frame: Frame,
        /// Radius of the circle that the tube follows.
        major: f64,
        /// Radius of the tube.
        minor: f64,
    },
    /// Any other surface, by its name in the file.
    Other(#[cfg_attr(feature = "serde", serde(with = "saved::name"))] String),
}

/// The curve an edge runs along.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Curve {
    /// A straight line between the ends.
    Line,
    /// A circle or a part of one, counter-clockwise about the axis unless `reversed`.
    Circle {
        /// Its centre and axis.
        frame: Frame,
        /// Radius.
        radius: f64,
        /// Whether the edge runs clockwise about the axis.
        reversed: bool,
    },
    /// Any other curve, by its name in the file.
    Other(#[cfg_attr(feature = "serde", serde(with = "saved::name"))] String),
}

/// An edge.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Edge {
    /// Where it starts and ends; the same point for a closed one.
    pub ends: [Vec3; 2],
    /// The `VERTEX_POINT`s there.
    pub vertices: [u64; 2],
    /// Its curve.
    pub curve: Curve,
}

/// An edge as a loop runs along it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Coedge {
    /// The edge.
    pub edge: u64,
    /// Whether from its start to its end.
    pub forward: bool,
}

/// A closed outline of a face.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Loop {
    /// Whether the file names it the outer one.
    pub is_outer: bool,
    /// Its edges in order, with the face on the left seen from outside the body.
    pub edges: Vec<Coedge>,
}

/// A face.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Face {
    /// The shell it belongs to.
    pub shell: u64,
    /// Its surface.
    pub surface: Surface,
    /// Whether the outside of the body is on the side of the surface's normal.
    pub is_along_normal: bool,
    /// Its outlines; none for a closed surface.
    pub loops: Vec<Loop>,
    /// sRGB, its own or that of its body.
    pub color: Option<[f32; 4]>,
}

/// A shell.
#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    /// The body it belongs to.
    pub body: u64,
    /// Whether the file says that it encloses a volume.
    pub is_closed: bool,
    /// Whether it is the wall of a void in its body.
    pub is_void: bool,
    /// Whether the file uses it with its faces turned over.
    pub(crate) is_turned: bool,
    /// Its faces.
    pub faces: Vec<u64>,
}

/// What a body is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum BodyKind {
    /// A solid.
    Solid,
    /// Faces without a volume.
    Surface,
    /// Triangles alone, of a file that has no exact geometry.
    Triangles,
}

impl BodyKind {
    /// A stable name, the one in the serde form, such as `solid`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Surface => "surface",
            Self::Triangles => "triangles",
        }
    }
}

/// A body.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Body {
    /// Its name in the file or that of its product; may be empty.
    pub name: String,
    /// A solid or faces only.
    pub kind: BodyKind,
    /// Its shells, the outer one first.
    pub shells: Vec<u64>,
    /// sRGB of the whole body.
    pub color: Option<[f32; 4]>,
    /// The `PRODUCT` whose shape it is.
    pub product: Option<u64>,
    /// Millimetres per unit of its coordinates in the file.
    pub mm_per_unit: f64,
    /// From the body's coordinates to those of the model, for each place of it.
    pub placements: Vec<Mat4>,
}

/// A product of the file's assembly.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Product {
    /// Its name.
    pub name: String,
    /// The bodies of its own shape.
    pub bodies: Vec<u64>,
    /// The products it is put together from.
    pub children: Vec<Child>,
}

/// A product used in another.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Child {
    /// The `PRODUCT` used.
    pub product: u64,
    /// The name of this use.
    pub name: String,
    /// Where it stands in the product that uses it; `None` when the file does not say.
    pub placement: Option<Mat4>,
}

/// What a [`Finding`] is about. Only [`Self::MissingFace`] is a hole to fill; a hole that is merely
/// seen in the triangles is [`Self::NotDrawn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum FindingKind {
    /// Edges with a face on one side only, in a shell that should enclose a volume.
    MissingFace,
    /// The same in a shell that the file itself calls open.
    OpenBoundary,
    /// Faces that touch without sharing an edge: the shell was never sewn.
    Unsewn,
    /// An outline within a face that has walls all around it: an opening made on purpose, or the
    /// foot of a post. Nothing is missing there.
    Opening,
    /// The face is there, but could not be cut into triangles.
    NotDrawn,
    /// The file names something it does not hold, or that is not read.
    Unresolved,
    /// Two faces disagree on which side of them is outside.
    Turned,
    /// More than two faces meet in an edge.
    Branching,
}

impl FindingKind {
    /// A stable name, the one in the serde form, such as `missing_face`.
    pub fn name(self) -> &'static str {
        match self {
            Self::MissingFace => "missing_face",
            Self::OpenBoundary => "open_boundary",
            Self::Unsewn => "unsewn",
            Self::Opening => "opening",
            Self::NotDrawn => "not_drawn",
            Self::Unresolved => "unresolved",
            Self::Turned => "turned",
            Self::Branching => "branching",
        }
    }
}

/// Something to know about a body before editing it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Finding {
    /// What it is.
    pub kind: FindingKind,
    /// The body.
    pub body: u64,
    /// The faces and edges it is about.
    pub features: Vec<Feature>,
}

impl Finding {
    /// The ids of the edges it is about.
    pub fn edges(&self) -> Vec<u64> {
        let edges = self.features.iter().filter_map(|f| match f {
            Feature::Edge(id) => Some(*id),
            Feature::Body(_) | Feature::Shell(_) | Feature::Face(_) => None,
        });
        edges.collect()
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            FindingKind::MissingFace => "a face is missing between",
            FindingKind::OpenBoundary => "the surface ends at",
            FindingKind::Unsewn => "faces touch here without sharing an edge:",
            FindingKind::Opening => "an opening or a post with walls all around it at",
            FindingKind::NotDrawn => "the file has this face, but it cannot be drawn:",
            FindingKind::Unresolved => "the file does not say what this is made of:",
            FindingKind::Turned => "faces disagree on the outside at",
            FindingKind::Branching => "more than two faces meet at",
        };
        write!(f, "body #{}: {what}", self.body)?;
        for (i, feature) in self.features.iter().enumerate() {
            write!(f, "{} {feature}", if i == 0 { "" } else { "," })?;
        }
        Ok(())
    }
}

/// Edges that a missing face would run along.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OpenLoop {
    /// The shell.
    pub shell: u64,
    /// The edges in order, in the direction that the missing face needs.
    pub edges: Vec<Coedge>,
    /// Whether they come back to where they started.
    pub is_closed: bool,
}

/// Faces that look like one thing standing on another, found by their form. Nothing in the file says
/// that they are one.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Group {
    /// The body they belong to.
    pub body: u64,
    /// The faces.
    pub faces: Vec<u64>,
    /// The edges between them and the rest of the body.
    pub boundary: Vec<u64>,
}

/// Triangles by face, and the chords of the edges.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    /// The faces that can be drawn. One too thin to see has no triangles.
    pub(crate) faces: BTreeMap<u64, Vec<[Vec3; 3]>>,
    pub(crate) edges: BTreeMap<u64, Vec<Vec3>>,
    /// The faces of each shell that has some to draw, by its id: first those of its body, then those of each thing
    /// that looks like one of its own on it. The wall of a void is all one.
    pub(crate) groups: BTreeMap<u64, Vec<Vec<u64>>>,
}

/// What is made of the records of a file, once for all copies of a [`Source`].
#[derive(Debug, Default)]
struct Made {
    /// The records, until there is a shape.
    records: Mutex<Option<Records>>,
    shape: OnceLock<Shape>,
    /// The model as it is shown, until it is taken.
    shown: Mutex<Option<LoadedModel>>,
}

/// A STEP file with its exact geometry.
#[derive(Debug, Clone)]
pub struct Source {
    text: String,
    bodies: BTreeMap<u64, Body>,
    shells: BTreeMap<u64, Shell>,
    faces: BTreeMap<u64, Face>,
    edges: BTreeMap<u64, Edge>,
    products: BTreeMap<u64, Product>,
    unresolved: Vec<Finding>,
    is_in_degrees: bool,
    made: Arc<Made>,
}

impl Source {
    /// Reads the geometry of a STEP file.
    ///
    /// # Errors
    ///
    /// Why the file cannot be read, as [`crate::loaders::read_bytes`] gives it.
    pub fn read(text: &str) -> Result<Self, ModelError> {
        let records = Records::read(text)?;
        let index = Index::new(&records.entities);
        let mut out = Self {
            text: text.to_owned(),
            bodies: BTreeMap::new(),
            shells: BTreeMap::new(),
            faces: BTreeMap::new(),
            edges: BTreeMap::new(),
            products: BTreeMap::new(),
            unresolved: Vec::new(),
            is_in_degrees: repair::angles_are_degrees(&index),
            made: Arc::default(),
        };
        out.read_bodies(&index)?;
        if out.faces.is_empty() {
            return Err(ModelError::Empty);
        }
        out.read_products(&index);
        *lock(&out.made.records) = Some(records);
        Ok(out)
    }

    fn read_bodies(&mut self, index: &Index) -> Result<(), ModelError> {
        let fallback = index.length_scale();
        let colors = index.colors();
        let placements = index
            .shell_placements(fallback)
            .ok_or(ModelError::TooLarge("assembly placements"))?;
        for (&id, records) in &index.records {
            let Some(record) = records.iter().find(|r| is_shell(r)) else {
                continue;
            };
            let owner = index.solid_of_shell.get(&id).copied();
            let body = owner.unwrap_or(id);
            let is_void = index.void_shells.contains(&id);
            let solid = |name| index.record(body, name).is_some();
            let is_solid = solid("MANIFOLD_SOLID_BREP") || solid("BREP_WITH_VOIDS");
            let placed = placements.get(&id);
            let scale = placed
                .and_then(|p| p.first())
                .map_or(fallback, |p| p.mm_per_unit);
            let entry = self.bodies.entry(body).or_insert_with(|| Body {
                name: index.name_of_shell(id),
                kind: if is_solid {
                    BodyKind::Solid
                } else {
                    BodyKind::Surface
                },
                shells: Vec::new(),
                color: colors.get(&body).copied(),
                product: index.product_id_of(body),
                mm_per_unit: scale,
                placements: placed.map_or_else(
                    || vec![IDENTITY],
                    |p| p.iter().map(|p| rigid(&p.matrix, p.mm_per_unit)).collect(),
                ),
            });
            if is_void {
                entry.shells.push(id);
            } else {
                entry.shells.insert(0, id);
            }
            let color = colors.get(&body).or_else(|| colors.get(&id)).copied();
            let mut shell = Shell {
                body,
                is_closed: record.name == "CLOSED_SHELL",
                is_void,
                is_turned: index.turned_shells.contains(&id),
                faces: Vec::new(),
            };
            let mut named = Vec::new();
            if let Some(list) = args(record).get(1) {
                refs(list, &mut named);
            }
            for name in named {
                if let Some((face, read)) = self.read_face(index, name, id, scale) {
                    let color = colors.get(&face).copied().or(color);
                    self.faces.insert(face, Face { color, ..read });
                    shell.faces.push(face);
                } else {
                    self.unresolved.push(Finding {
                        kind: FindingKind::Unresolved,
                        body,
                        features: vec![Feature::Face(name)],
                    });
                }
            }
            self.shells.insert(id, shell);
        }
        Ok(())
    }

    fn read_face(
        &mut self,
        index: &Index,
        named: u64,
        shell: u64,
        scale: f64,
    ) -> Option<(u64, Face)> {
        let (id, turned) = match index.record(named, "ORIENTED_FACE").map(args) {
            Some(a) => (as_ref(a.get(2)?)?, repair::is_false(a.get(3))),
            None => (named, false),
        };
        let a = args(index.face(id)?);
        let turned = turned != index.turned_shells.contains(&shell);
        let mut bounds = Vec::new();
        refs(a.get(1)?, &mut bounds);
        let mut loops = Vec::new();
        for bound in bounds {
            let outer = index.record(bound, "FACE_OUTER_BOUND");
            let b = args(outer.or_else(|| index.record(bound, "FACE_BOUND"))?);
            let of = as_ref(b.get(1)?)?;
            let Some(listed) = index.record(of, "EDGE_LOOP") else {
                // The vertex at the tip of a cone trims nothing.
                index.records.get(&of)?;
                continue;
            };
            let along = repair::is_false(b.get(2)) == turned;
            let mut oriented = Vec::new();
            refs(args(listed).get(1)?, &mut oriented);
            let mut edges = Vec::new();
            for o in oriented {
                let (edge, forward) = match index.record(o, "ORIENTED_EDGE").map(args) {
                    Some(a) => (as_ref(a.get(3)?)?, !repair::is_false(a.get(4))),
                    None => (o, true),
                };
                if let Entry::Vacant(place) = self.edges.entry(edge) {
                    place.insert(read_edge(index, edge, scale)?);
                }
                edges.push(Coedge {
                    edge,
                    forward: forward == along,
                });
            }
            if !along {
                edges.reverse();
            }
            loops.push(Loop {
                is_outer: outer.is_some(),
                edges,
            });
        }
        let face = Face {
            shell,
            surface: read_surface(index, as_ref(a.get(2)?)?, scale)?,
            is_along_normal: repair::is_false(a.get(3)) == turned,
            loops,
            color: None,
        };
        Some((id, face))
    }

    fn read_products(&mut self, index: &Index) {
        let text = |r: &Record, i: usize| match args(r).get(i) {
            Some(Parameter::String(s)) => super::parts::decoded(s.trim()),
            _ => String::new(),
        };
        for (&id, records) in &index.records {
            if let Some(r) = records.iter().find(|r| r.name == "PRODUCT") {
                let name = [text(r, 1), text(r, 0)].into_iter().find(|n| !n.is_empty());
                let product = Product {
                    name: name.unwrap_or_default(),
                    bodies: Vec::new(),
                    children: Vec::new(),
                };
                self.products.insert(id, product);
            }
        }
        for (&id, body) in &self.bodies {
            if let Some(product) = body.product.and_then(|p| self.products.get_mut(&p)) {
                product.bodies.push(id);
            }
        }
        let places = index.occurrence_placements();
        for (&id, records) in &index.records {
            let Some(r) = (records.iter()).find(|r| r.name == "NEXT_ASSEMBLY_USAGE_OCCURRENCE")
            else {
                continue;
            };
            let product = |i: usize| {
                let definition = args(r).get(i).and_then(as_ref)?;
                super::parts::product_of_definition(index, definition)
            };
            let (Some(parent), Some(child)) = (product(3), product(4)) else {
                continue;
            };
            let name = [text(r, 1), text(r, 0)].into_iter().find(|n| !n.is_empty());
            if let Some(parent) = self.products.get_mut(&parent) {
                parent.children.push(Child {
                    product: child,
                    name: name.unwrap_or_default(),
                    placement: places.get(&id).copied(),
                });
            }
        }
    }

    /// Forgets where the bodies stand, after their coordinates were moved there.
    pub(crate) fn unplace(&mut self) {
        for body in self.bodies.values_mut() {
            body.placements = vec![IDENTITY];
        }
    }

    /// The text of the file.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The bodies by id.
    pub fn bodies(&self) -> &BTreeMap<u64, Body> {
        &self.bodies
    }

    /// The shells by id.
    pub fn shells(&self) -> &BTreeMap<u64, Shell> {
        &self.shells
    }

    /// The faces by id.
    pub fn faces(&self) -> &BTreeMap<u64, Face> {
        &self.faces
    }

    /// The edges by id.
    pub fn edges(&self) -> &BTreeMap<u64, Edge> {
        &self.edges
    }

    /// The products of the file's assembly by id. One used in several places is listed once.
    pub fn products(&self) -> &BTreeMap<u64, Product> {
        &self.products
    }

    /// The body that a feature belongs to; an edge belongs to that of its faces.
    pub fn body_of(&self, feature: Feature) -> Option<u64> {
        let of_shell = |shell: u64| self.shells.get(&shell).map(|s| s.body);
        match feature {
            Feature::Body(id) => self.bodies.contains_key(&id).then_some(id),
            Feature::Shell(id) => of_shell(id),
            Feature::Face(id) => of_shell(self.faces.get(&id)?.shell),
            Feature::Edge(id) => {
                let on = |f: &&Face| f.loops.iter().flat_map(|l| &l.edges).any(|e| e.edge == id);
                of_shell(self.faces.values().find(on)?.shell)
            }
        }
    }

    /// The faces of a feature: its own, or those on both sides of an edge.
    pub fn faces_of(&self, feature: Feature) -> Vec<u64> {
        let of_shell = |id: &u64| self.shells.get(id).map_or(&[][..], |s| &s.faces);
        match feature {
            Feature::Body(id) => {
                let shells = self.bodies.get(&id).into_iter().flat_map(|b| &b.shells);
                shells.flat_map(of_shell).copied().collect()
            }
            Feature::Shell(id) => of_shell(&id).to_vec(),
            Feature::Face(id) => self.faces.get(&id).map(|_| id).into_iter().collect(),
            Feature::Edge(id) => {
                let on = |f: &Face| f.loops.iter().flat_map(|l| &l.edges).any(|e| e.edge == id);
                let faces = self.faces.iter().filter(|(_, f)| on(f));
                faces.map(|(id, _)| *id).collect()
            }
        }
    }

    /// The faces that share an edge with one of `faces` and are not among them.
    pub fn neighbours(&self, faces: &BTreeSet<u64>) -> BTreeSet<u64> {
        let edges: HashSet<u64> = faces
            .iter()
            .filter_map(|f| self.faces.get(f))
            .flat_map(Face::edges)
            .map(|e| e.edge)
            .collect();
        let beside = self.faces.iter().filter(|(id, face)| {
            !faces.contains(id) && face.edges().any(|e| edges.contains(&e.edge))
        });
        beside.map(|(id, _)| *id).collect()
    }

    /// The faces and directions in which a shell uses each of its edges.
    pub(crate) fn uses(
        &self,
        shell: u64,
        without: &BTreeSet<u64>,
    ) -> BTreeMap<u64, Vec<(u64, bool)>> {
        let mut uses: BTreeMap<u64, Vec<(u64, bool)>> = BTreeMap::new();
        let faces = self.shells.get(&shell).into_iter().flat_map(|s| &s.faces);
        for id in faces.filter(|f| !without.contains(f)) {
            for e in self.faces.get(id).into_iter().flat_map(Face::edges) {
                uses.entry(e.edge).or_default().push((*id, e.forward));
            }
        }
        uses
    }

    /// The outlines of what is missing in a shell: chains of edges that have a face on one side.
    pub fn open_loops(&self, shell: u64) -> Vec<OpenLoop> {
        self.open_loops_without(shell, &BTreeSet::new())
    }

    /// [`Self::open_loops`] as they would be without some of the faces.
    pub fn open_loops_without(&self, shell: u64, without: &BTreeSet<u64>) -> Vec<OpenLoop> {
        let uses = self.uses(shell, without);
        let mut open: BTreeMap<u64, bool> = uses
            .iter()
            .filter_map(|(edge, uses)| match uses[..] {
                [(_, forward)] => Some((*edge, !forward)),
                _ => None,
            })
            .collect();
        let ends = |edge: u64, forward: bool| {
            let [a, b] = self.edges.get(&edge).map_or([0; 2], |e| e.vertices);
            if forward { (a, b) } else { (b, a) }
        };
        let mut from: HashMap<u64, Vec<u64>> = HashMap::new();
        for (&edge, &forward) in open.iter().rev() {
            from.entry(ends(edge, forward).0).or_default().push(edge);
        }
        let mut out = Vec::new();
        while let Some((edge, forward)) = open.pop_first() {
            let mut edges = vec![Coedge { edge, forward }];
            let (start, mut at) = ends(edge, forward);
            // Where each corner on the way is left. One that comes again ends a loop of its own,
            // which touches this one there.
            let mut left = HashMap::from([(start, 0)]);
            loop {
                if let Some(&first) = left.get(&at) {
                    let own = edges.split_off(first);
                    left.retain(|_, place| *place < first);
                    out.push(OpenLoop {
                        shell,
                        edges: own,
                        is_closed: true,
                    });
                    if edges.is_empty() {
                        break;
                    }
                }
                left.insert(at, edges.len());
                let next = from.get_mut(&at).and_then(|leaving| {
                    std::iter::from_fn(|| leaving.pop()).find(|e| open.contains_key(e))
                });
                let Some(edge) = next else { break };
                let forward = open.remove(&edge).unwrap_or(true);
                edges.push(Coedge { edge, forward });
                at = ends(edge, forward).1;
            }
            if !edges.is_empty() {
                out.push(OpenLoop {
                    shell,
                    edges,
                    is_closed: false,
                });
            }
        }
        out
    }

    /// What to know about the bodies before editing them. Asks for the triangles.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn findings(&self) -> Result<Vec<Finding>, ModelError> {
        let shape = self.shape(&AtomicBool::new(false))?;
        let mut out = self.unresolved.clone();
        for (&id, shell) in &self.shells {
            let mut add = |kind, features: Vec<Feature>| {
                if !features.is_empty() {
                    out.push(Finding {
                        kind,
                        body: shell.body,
                        features,
                    });
                }
            };
            let uses = self.uses(id, &BTreeSet::new());
            let mut turned = Vec::new();
            let mut branching = Vec::new();
            for (edge, uses) in &uses {
                match uses[..] {
                    [(_, a), (_, b)] if a == b => turned.push(Feature::Edge(*edge)),
                    [] | [_] | [_, _] => {}
                    _ => branching.push(Feature::Edge(*edge)),
                }
            }
            add(FindingKind::Turned, turned);
            add(FindingKind::Branching, branching);
            let unsewn = self.unsewn(&uses);
            for open in self.open_loops(id) {
                if open.edges.iter().any(|e| unsewn.contains(&e.edge)) {
                    continue;
                }
                let kind = if shell.is_closed {
                    FindingKind::MissingFace
                } else {
                    FindingKind::OpenBoundary
                };
                add(
                    kind,
                    open.edges.iter().map(|e| Feature::Edge(e.edge)).collect(),
                );
            }
            add(
                FindingKind::Unsewn,
                unsewn.iter().map(|e| Feature::Edge(*e)).collect(),
            );
            let not_drawn = shell.faces.iter().filter(|f| !shape.faces.contains_key(f));
            add(
                FindingKind::NotDrawn,
                not_drawn.map(|f| Feature::Face(*f)).collect(),
            );
            for face in &shell.faces {
                let Some(read) = self.faces.get(face) else {
                    continue;
                };
                // Some writers name no outer loop; then none can be said to be an inner one.
                let named = read.loops.iter().any(|l| l.is_outer);
                for inner in read.loops.iter().filter(|l| named && !l.is_outer) {
                    let shared = |e: &Coedge| uses.get(&e.edge).is_some_and(|u| u.len() == 2);
                    if inner.edges.iter().all(shared) {
                        let mut features = vec![Feature::Face(*face)];
                        features.extend(inner.edges.iter().map(|e| Feature::Edge(e.edge)));
                        add(FindingKind::Opening, features);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Open edges that lie on another open edge of the same shell.
    fn unsewn(&self, uses: &BTreeMap<u64, Vec<(u64, bool)>>) -> BTreeSet<u64> {
        let mut open: Vec<(Bounds, u64)> = uses
            .iter()
            .filter(|(_, u)| u.len() == 1)
            .filter_map(|(id, _)| Some((bounds(self.edges.get(id)?.ends)?, *id)))
            .collect();
        open.sort_by(|a, b| a.0.0[0].total_cmp(&b.0.0[0]));
        let near = |a: Vec3, b: Vec3| (0..3).all(|k| (a[k] - b[k]).abs() <= SEW_MM);
        let mut out = BTreeSet::new();
        for (i, (a, one)) in open.iter().enumerate() {
            let close = |(b, _): &&(Bounds, u64)| b.0[0] - a.0[0] <= SEW_MM;
            for (b, other) in open[i + 1..].iter().take_while(close) {
                let same_ends = near(a.0, b.0) && near(a.1, b.1);
                if same_ends && self.runs_along(*one, *other) {
                    out.extend([*one, *other]);
                }
            }
        }
        out
    }

    /// Whether two edges with the same ends run the same way between them.
    fn runs_along(&self, one: u64, other: u64) -> bool {
        match (self.edges.get(&one), self.edges.get(&other)) {
            (Some(a), Some(b)) => match (a.middle(), b.middle()) {
                (Some(a), Some(b)) => distance(a, b) <= SEW_MM,
                _ => false,
            },
            _ => false,
        }
    }

    /// Groups of faces that look like things of their own on a body, for a host that asks where to
    /// split it. Every one of them is a guess from the form.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn inferred_groups(&self) -> Result<Vec<Group>, ModelError> {
        let shape = self.shape(&AtomicBool::new(false))?;
        let mut sides: HashMap<u64, Vec<u64>> = HashMap::new();
        for (&id, face) in &self.faces {
            for e in face.edges() {
                sides.entry(e.edge).or_default().push(id);
            }
        }
        let mut out = Vec::new();
        let standing = shape.groups.values().flat_map(|own| own.iter().skip(1));
        for faces in standing {
            let Some(body) = (faces.first()).and_then(|f| self.body_of(Feature::Face(*f))) else {
                continue;
            };
            let own: BTreeSet<u64> = faces.iter().copied().collect();
            let edges = own.iter().filter_map(|f| self.faces.get(f));
            let edges: BTreeSet<u64> = edges.flat_map(Face::edges).map(|e| e.edge).collect();
            let is_boundary = |e: &u64| sides[e].iter().any(|f| !own.contains(f));
            out.push(Group {
                body,
                boundary: edges.into_iter().filter(is_boundary).collect(),
                faces: faces.clone(),
            });
        }
        Ok(out)
    }

    /// The triangles of the faces, made now unless they are there. `stop` ends the work, with
    /// [`ModelError::Unknown`].
    pub(crate) fn shape(&self, stop: &AtomicBool) -> Result<&Shape, ModelError> {
        // Only one thread makes it; the others wait for that.
        let mut kept = lock(&self.made.records);
        if let Some(shape) = self.made.shape.get() {
            return Ok(shape);
        }
        let Some(records) = &*kept else {
            return Err(ModelError::Unknown);
        };
        let mut shape = Shape::default();
        let mut shown = Loading::default();
        mesh_shells(records, TOLERANCE_MM, |index, shell| {
            if stop.load(Ordering::Relaxed) {
                return Err(ModelError::Unknown);
            }
            let scale = shell.instances.first().map_or(1.0, |i| i.mm_per_unit);
            let mm = |p: &truck_meshalgo::prelude::Point3| [p.x, p.y, p.z].map(|v| v * scale);
            for face in &shell.faces {
                let positions = face.mesh.positions();
                let triangles = face.mesh.faces().triangle_iter().map(|t| {
                    let [a, b, c] = t.map(|v| mm(&positions[v.pos]));
                    if face.orientation {
                        [a, b, c]
                    } else {
                        [a, c, b]
                    }
                });
                let triangles: Vec<_> = triangles.collect();
                if face.is_thin || !triangles.is_empty() {
                    shape.faces.insert(face.id, triangles);
                }
            }
            let edges = shell.edges.iter();
            (shape.edges).extend(edges.map(|(id, line)| (*id, line.iter().map(mm).collect())));
            if !shell.faces.is_empty() {
                let groups = if index.void_shells.contains(&shell.id) {
                    vec![(0..shell.faces.len()).collect()]
                } else {
                    super::parts::features(index, &shell.faces)
                };
                let ids = |g: &Vec<usize>| g.iter().map(|&i| shell.faces[i].id).collect();
                (shape.groups).insert(shell.id, groups.iter().map(ids).collect());
            }
            shown.add(&shell);
            Ok(())
        })?;
        *kept = None;
        *lock(&self.made.shown) = Some(shown.model);
        Ok(self.made.shape.get_or_init(|| shape))
    }

    /// The model as a loader of the file shows it, when it was made with the triangles and nobody
    /// took it yet.
    pub(crate) fn take_shown(&self) -> Option<LoadedModel> {
        lock(&self.made.shown).take()
    }

    /// Whether the file measures plane angles in degrees.
    pub(crate) fn is_in_degrees(&self) -> bool {
        self.is_in_degrees
    }

    /// Looks something up in the records of the file.
    pub(super) fn with_records<T>(&self, ask: impl FnOnce(&Index) -> T) -> Result<T, ModelError> {
        if let Some(records) = &*lock(&self.made.records) {
            return Ok(ask(&Index::new(&records.entities)));
        }
        let records = Records::read(&self.text)?;
        Ok(ask(&Index::new(&records.entities)))
    }

    /// Whether a face can be drawn, be it as nothing because it has no width.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn is_drawn(&self, face: u64) -> Result<bool, ModelError> {
        let shape = self.shape(&AtomicBool::new(false))?;
        Ok(shape.faces.contains_key(&face))
    }

    /// The triangles of a face in its body's coordinates, counter-clockwise seen from outside. Empty
    /// for a face that is not there, cannot be cut ([`Self::is_drawn`]) or has no width.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn triangles(&self, face: u64) -> Result<&[[Vec3; 3]], ModelError> {
        let shape = self.shape(&AtomicBool::new(false))?;
        Ok(shape.faces.get(&face).map_or(&[][..], Vec::as_slice))
    }

    /// The points of an edge from its start to its end, within the tolerance of the triangles.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn polyline(&self, edge: u64) -> Result<Vec<Vec3>, ModelError> {
        Ok(self.chords(self.shape(&AtomicBool::new(false))?, edge))
    }

    /// The points along a loop.
    pub(crate) fn line(&self, shape: &Shape, edges: &[Coedge]) -> Vec<Vec3> {
        let mut out: Vec<Vec3> = Vec::new();
        for e in edges {
            let mut points = self.chords(shape, e.edge);
            if !e.forward {
                points.reverse();
            }
            let skip = usize::from(!out.is_empty());
            out.extend(points.into_iter().skip(skip));
        }
        out
    }

    pub(crate) fn chords(&self, shape: &Shape, edge: u64) -> Vec<Vec3> {
        let known = shape.edges.get(&edge).filter(|line| line.len() >= 2);
        known.cloned().unwrap_or_else(|| {
            let edge = self.edges.get(&edge);
            edge.map(Edge::points).unwrap_or_default()
        })
    }
}

/// What a lock holds. Whoever panicked with it left it whole.
fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How far apart two points may be that sewing takes for one, millimetres.
pub(crate) const SEW_MM: f64 = 1e-3;

impl Face {
    /// The edges of all its loops.
    pub fn edges(&self) -> impl Iterator<Item = Coedge> + '_ {
        self.loops.iter().flat_map(|l| l.edges.iter().copied())
    }
}

impl Edge {
    /// Points along a line or an arc of a circle; the ends alone of another curve.
    pub(crate) fn points(&self) -> Vec<Vec3> {
        match &self.curve {
            Curve::Circle {
                frame,
                radius,
                reversed,
            } => {
                let y = cross(frame.axis, frame.reference);
                let angle = |p: Vec3| {
                    let d = sub(p, frame.origin);
                    dot(d, y).atan2(dot(d, frame.reference))
                };
                let (from, to) = (angle(self.ends[0]), angle(self.ends[1]));
                let turn = std::f64::consts::TAU;
                let sign = if *reversed { -1.0 } else { 1.0 };
                let mut sweep = ((to - from) * sign).rem_euclid(turn);
                if self.vertices[0] == self.vertices[1] || sweep < 1e-9 {
                    sweep = turn;
                }
                let steps = 64;
                let point = |k: i32| {
                    let t = from + sign * sweep * f64::from(k) / f64::from(steps);
                    let (s, c) = t.sin_cos();
                    std::array::from_fn(|i| {
                        frame.origin[i] + radius * (c * frame.reference[i] + s * y[i])
                    })
                };
                (0..=steps).map(point).collect()
            }
            Curve::Line | Curve::Other(_) => self.ends.to_vec(),
        }
    }

    /// The point halfway, where the curve is one that this module knows.
    fn middle(&self) -> Option<Vec3> {
        match self.curve {
            Curve::Other(_) => None,
            Curve::Line => Some(half(self.ends[0], self.ends[1])),
            Curve::Circle { .. } => self.points().get(32).copied(),
        }
    }
}

impl Index<'_> {
    /// Where each `NEXT_ASSEMBLY_USAGE_OCCURRENCE` puts its product in the one that uses it.
    fn occurrence_placements(&self) -> HashMap<u64, Mat4> {
        let fallback = self.length_scale();
        let parent_first = self.parent_first_relationships();
        let placement = |r: &Record| {
            let relation = as_ref(args(r).first()?)?;
            let shape = self.record(as_ref(args(r).get(1)?)?, "PRODUCT_DEFINITION_SHAPE")?;
            let occurrence = as_ref(args(shape).get(2)?)?;
            let by = self.record(relation, "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION")?;
            let pair = args(self.record(relation, "REPRESENTATION_RELATIONSHIP")?);
            let pair = [as_ref(pair.get(2)?)?, as_ref(pair.get(3)?)?];
            let m = self.defined_transform(as_ref(args(by).first()?)?, pair, fallback);
            let m = if parent_first.contains(&relation) {
                crate::math::rigid_inverse(&m)
            } else {
                m
            };
            Some((occurrence, m))
        };
        let related = (self.all()).filter(|r| r.name == "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION");
        related.filter_map(placement).collect()
    }

    fn frame(&self, id: u64, scale: f64) -> Frame {
        let m = self.axis(id, scale);
        Frame {
            origin: [m[12], m[13], m[14]],
            axis: [m[8], m[9], m[10]],
            reference: [m[0], m[1], m[2]],
        }
    }

    /// The name of an entity; that of the most telling part of a complex one.
    fn kind(&self, id: u64) -> Option<String> {
        let records = self.records.get(&id)?;
        let telling = records.iter().find(|r| r.name.ends_with("_WITH_KNOTS"));
        Some(telling.or_else(|| records.first())?.name.clone())
    }
}

fn is_shell(r: &Record) -> bool {
    matches!(r.name.as_str(), "CLOSED_SHELL" | "OPEN_SHELL")
}

/// A placement without the scale of the file's unit.
fn rigid(matrix: &Mat4, mm_per_unit: f64) -> Mat4 {
    let s = 1.0 / mm_per_unit;
    mul(matrix, &crate::math::scale(s, s, s))
}

fn read_surface(index: &Index, id: u64, scale: f64) -> Option<Surface> {
    let kind = index.kind(id)?;
    let a = index.record(id, &kind).map(args)?;
    let length = |i: usize| a.get(i).and_then(as_f64).map(|v| v * scale);
    let frame = || Some(index.frame(a.get(1).and_then(as_ref)?, scale));
    Some(match kind.as_str() {
        "PLANE" => Surface::Plane(frame()?),
        "CYLINDRICAL_SURFACE" => Surface::Cylinder {
            frame: frame()?,
            radius: length(2)?,
        },
        "CONICAL_SURFACE" => Surface::Cone {
            frame: frame()?,
            radius: length(2)?,
            half_angle: a.get(3).and_then(as_f64)?,
        },
        "SPHERICAL_SURFACE" => Surface::Sphere {
            frame: frame()?,
            radius: length(2)?,
        },
        "TOROIDAL_SURFACE" => Surface::Torus {
            frame: frame()?,
            major: length(2)?,
            minor: length(3)?,
        },
        _ => Surface::Other(kind),
    })
}

fn read_edge(index: &Index, id: u64, scale: f64) -> Option<Edge> {
    let a = args(index.record(id, "EDGE_CURVE")?);
    let vertices = [as_ref(a.get(1)?)?, as_ref(a.get(2)?)?];
    let point = |v: u64| {
        let p = index.direction(args(index.record(v, "VERTEX_POINT")?).get(1))?;
        Some(p.map(|c| c * scale))
    };
    let ends = [point(vertices[0])?, point(vertices[1])?];
    let curve = as_ref(a.get(3)?)?;
    let kind = index.kind(curve)?;
    let curve = match (kind.as_str(), index.record(curve, "CIRCLE").map(args)) {
        ("LINE", _) => Curve::Line,
        ("CIRCLE", Some(c)) => Curve::Circle {
            frame: index.frame(as_ref(c.get(1)?)?, scale),
            radius: c.get(2).and_then(as_f64)? * scale,
            reversed: repair::is_false(a.get(4)),
        },
        _ => Curve::Other(kind),
    };
    Some(Edge {
        ends,
        vertices,
        curve,
    })
}

pub(crate) fn distance(a: Vec3, b: Vec3) -> f64 {
    length(sub(a, b))
}

pub(crate) fn half(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|k| f64::midpoint(a[k], b[k]))
}

/// The box around some points; `None` without any.
pub(crate) fn bounds(points: impl IntoIterator<Item = Vec3>) -> Option<Bounds> {
    let mut points = points.into_iter();
    let first = points.next()?;
    Some(points.fold((first, first), |(lo, hi), p| {
        (
            std::array::from_fn(|k| lo[k].min(p[k])),
            std::array::from_fn(|k| hi[k].max(p[k])),
        )
    }))
}

/// The plane of a closed line of points.
pub(crate) struct Flat {
    /// With the normal about which the line runs counter-clockwise.
    pub(crate) frame: Frame,
    /// How far the points are from it at most.
    pub(crate) off: f64,
    /// What the line encloses.
    pub(crate) area: f64,
}

/// A plane through a closed line of points. `None` when the points enclose no area.
pub(crate) fn plane_through(line: &[Vec3]) -> Option<Flat> {
    let origin = *line.first()?;
    let mut sum = [0.0; 3];
    for pair in line.windows(2) {
        let c = cross(sub(pair[0], origin), sub(pair[1], origin));
        sum = std::array::from_fn(|k| sum[k] + c[k]);
    }
    let size = line
        .iter()
        .map(|p| distance(*p, origin))
        .fold(0.0, f64::max);
    let area = length(sum) / 2.0;
    if 2.0 * area <= 1e-9 * size * size || size <= 0.0 {
        return None;
    }
    let axis = normalize(sum);
    let across = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let reference = normalize(cross(cross(axis, across), axis));
    let off = line.iter().map(|p| dot(sub(*p, origin), axis).abs());
    let frame = Frame {
        origin,
        axis,
        reference,
    };
    Some(Flat {
        frame,
        off: off.fold(0.0, f64::max),
        area,
    })
}

/// `bounds` of points moved by a placement.
pub(crate) fn placed<'a>(
    points: impl IntoIterator<Item = &'a Vec3>,
    placement: &Mat4,
) -> Option<Bounds> {
    bounds(points.into_iter().map(|p| apply(placement, *p)))
}
