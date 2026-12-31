//! Faces and edges of an instance that others can be aligned with.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, dot, length, scaled, sub, unit};

use super::align::{relations, usable};
use super::infer::{ALIKE, Boxes, Model, NONE, Topology};
use super::{AssemblyError, Relation};
use crate::ParseNameError;
use crate::scene3d::{BufferKey, Buffers, CpuMesh, MeshId, Scene3dData, Surface};

/// What a feature is, in millimetres. Which frame it is in depends on where it comes from: a
/// [`Feature`] has it in the scene, a [`SuppliedFeature`] in the frame of its instance.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum Shape {
    /// A flat face.
    Plane {
        /// A point of it, the middle of the face when it was found in a mesh.
        point: V3,
        /// The way it faces, out of the body. Length 1.
        normal: V3,
    },
    /// A round wall, of a hole or of a post.
    Cylinder {
        /// A point of the axis, half way along the wall when it was found in a mesh.
        point: V3,
        /// The direction of the axis. Length 1.
        axis: V3,
        /// The radius.
        radius: f64,
    },
    /// A straight edge.
    Line {
        /// One end.
        from: V3,
        /// The other end.
        to: V3,
    },
    /// A round rim, or an arc of one.
    Circle {
        /// The middle.
        center: V3,
        /// The direction square to it. Length 1.
        axis: V3,
        /// The radius.
        radius: f64,
    },
    /// Something else, which nothing can be aligned with.
    Freeform,
    /// Triangles that fit more than one of these. The host can say what it is with a
    /// [`SuppliedFeature`].
    Ambiguous,
}

impl Shape {
    /// The name of its kind, which it has in JSON too.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Plane { .. } => "plane",
            Self::Cylinder { .. } => "cylinder",
            Self::Line { .. } => "line",
            Self::Circle { .. } => "circle",
            Self::Freeform => "freeform",
            Self::Ambiguous => "ambiguous",
        }
    }

    /// The shape after a rigid transform.
    #[must_use]
    pub fn placed(&self, by: &Transform) -> Self {
        let (at, to) = (|p: V3| by.point(p), |v: V3| by.direction(v));
        match *self {
            Self::Plane { point, normal } => Self::Plane {
                point: at(point),
                normal: to(normal),
            },
            Self::Cylinder {
                point,
                axis,
                radius,
            } => Self::Cylinder {
                point: at(point),
                axis: to(axis),
                radius,
            },
            Self::Line { from, to } => Self::Line {
                from: at(from),
                to: at(to),
            },
            Self::Circle {
                center,
                axis,
                radius,
            } => Self::Circle {
                center: at(center),
                axis: to(axis),
                radius,
            },
            Self::Freeform => Self::Freeform,
            Self::Ambiguous => Self::Ambiguous,
        }
    }

    /// The point that stands for it: that of a plane or of the axis of a cylinder, the middle of an edge.
    #[must_use]
    pub fn middle(&self) -> Option<V3> {
        match *self {
            Self::Plane { point, .. } | Self::Cylinder { point, .. } => Some(point),
            Self::Line { from, to } => Some(scaled(add(from, to), 0.5)),
            Self::Circle { center, .. } => Some(center),
            Self::Freeform | Self::Ambiguous => None,
        }
    }

    /// The endless line along a straight edge or through the middle of what is round: [`Self::middle`] and
    /// a direction of length 1.
    #[must_use]
    pub fn axis(&self) -> Option<(V3, V3)> {
        let along = match *self {
            Self::Line { from, to } => unit(sub(to, from))?,
            Self::Cylinder { axis, .. } | Self::Circle { axis, .. } => axis,
            Self::Plane { .. } | Self::Freeform | Self::Ambiguous => return None,
        };
        Some((self.middle()?, along))
    }

    /// The way a flat face looks.
    #[must_use]
    pub fn normal(&self) -> Option<V3> {
        match *self {
            Self::Plane { normal, .. } => Some(normal),
            Self::Cylinder { .. }
            | Self::Line { .. }
            | Self::Circle { .. }
            | Self::Freeform
            | Self::Ambiguous => None,
        }
    }

    /// The radius of what is round, millimetres.
    #[must_use]
    pub fn radius(&self) -> Option<f64> {
        match *self {
            Self::Cylinder { radius, .. } | Self::Circle { radius, .. } => Some(radius),
            Self::Plane { .. } | Self::Line { .. } | Self::Freeform | Self::Ambiguous => None,
        }
    }

    /// Whether something can be aligned with it.
    ///
    /// # Errors
    /// [`AssemblyError::Unsupported`], [`AssemblyError::Ambiguous`], or [`AssemblyError::Range`] for
    /// one without a direction.
    pub fn usable(&self) -> Result<(), AssemblyError> {
        usable(self)
    }

    /// The relations that this shape can have with another one, for a list to choose from. Whichever of
    /// the two moves, they are the same. Empty when they do not go together or one cannot be used;
    /// [`Relation::between`] tells why, and what [`Relation::Auto`] stands for.
    #[must_use]
    pub fn relations(&self, other: &Self) -> &'static [Relation] {
        relations(self, other)
    }

    /// With directions of length 1, or an error for numbers that mean nothing.
    fn checked(self) -> Result<Self, AssemblyError> {
        let direction = |v: V3| unit(v).ok_or(AssemblyError::Range);
        let point = |p: V3| {
            let finite = p.iter().all(|v| v.is_finite());
            finite.then_some(p).ok_or(AssemblyError::Range)
        };
        let size = |r: f64| {
            let some = r.is_finite() && r > 0.0;
            some.then_some(r).ok_or(AssemblyError::Range)
        };
        Ok(match self {
            Self::Plane { point: p, normal } => Self::Plane {
                point: point(p)?,
                normal: direction(point(normal)?)?,
            },
            Self::Cylinder {
                point: p,
                axis,
                radius,
            } => Self::Cylinder {
                point: point(p)?,
                axis: direction(point(axis)?)?,
                radius: size(radius)?,
            },
            Self::Line { from, to } => {
                size(length(sub(to, from)))?;
                Self::Line {
                    from: point(from)?,
                    to: point(to)?,
                }
            }
            Self::Circle {
                center,
                axis,
                radius,
            } => Self::Circle {
                center: point(center)?,
                axis: direction(point(axis)?)?,
                radius: size(radius)?,
            },
            Self::Freeform | Self::Ambiguous => self,
        })
    }
}

/// A [`Shape`] as it is read, before its numbers are looked at.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(remote = "Shape", rename_all = "camelCase")]
enum Unchecked {
    Plane { point: V3, normal: V3 },
    Cylinder { point: V3, axis: V3, radius: f64 },
    Line { from: V3, to: V3 },
    Circle { center: V3, axis: V3, radius: f64 },
    Freeform,
    Ambiguous,
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Shape {
    /// Refuses numbers that mean nothing, as [`Features::supply`] does.
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let shape = Unchecked::deserialize(from)?;
        shape.checked().map_err(serde::de::Error::custom)
    }
}

/// Whether a feature is a surface or a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum FeatureKind {
    /// A surface.
    Face,
    /// A line between faces, straight or round.
    Edge,
}

/// Which feature of a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum FeaturePart {
    /// A face found in the mesh, by its number.
    Face(u32),
    /// An edge found in the mesh, by its number.
    Edge(u32),
    /// One that the host gave, by the host's number. The mesh is then that of the instance with
    /// everything else 0.
    Supplied(u32),
}

/// Names a feature of one instance. It stays the same while instances move, layers are switched and
/// the same scene is built again with the same revision. When the geometry of the instance is
/// replaced, the name is refused as [`AssemblyError::Stale`].
///
/// As text it is the name of the mesh, what it is with its number, and the revision in base 16:
/// `3/b/0/face12@1f`, or `edge` and `given` for the others. The feature `serde` saves it so.
///
/// A name that was saved is valid while the instance has the same triangles and [`Features::VERSION`] is
/// the same, for faces and edges are counted by a search. Save both beside it: the version and something
/// that tells one geometry from another, such as a hash of the file. A host that uses this hash as the
/// revision ([`Scene3dData::with_revision`]) can use the saved names as they are. With revisions that
/// count, compare the hashes and take [`FeatureId::rebound`]. Names of features the host gave depend on its
/// own numbers only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FeatureId {
    /// The mesh, and with it the instance.
    pub mesh: MeshId,
    /// [`Scene3dData::instance_revision`] when it was found.
    pub revision: u64,
    /// Which one.
    pub part: FeaturePart,
}

impl FeatureId {
    /// The name of the same feature in `scene`, where its instance has the number `instance` and perhaps
    /// another revision. `None` when that is not there. That the geometry is the one that the name was made
    /// for is for the caller to know.
    #[must_use]
    pub fn rebound(self, scene: &Scene3dData, instance: u32) -> Option<Self> {
        Some(Self {
            mesh: MeshId {
                instance,
                ..self.mesh
            },
            revision: scene.instance_revision(instance)?,
            part: self.part,
        })
    }
}

impl std::fmt::Display for FeatureId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, number) = match self.part {
            FeaturePart::Face(n) => ("face", n),
            FeaturePart::Edge(n) => ("edge", n),
            FeaturePart::Supplied(n) => ("given", n),
        };
        write!(f, "{}/{kind}{number}@{:x}", self.mesh, self.revision)
    }
}

impl std::str::FromStr for FeatureId {
    type Err = ParseNameError;

    fn from_str(text: &str) -> Result<Self, ParseNameError> {
        let read = || {
            let (path, revision) = text.split_once('@')?;
            let (mesh, part) = path.rsplit_once('/')?;
            let number = |kind: &str| part.strip_prefix(kind)?.parse().ok();
            let part = (number("face").map(FeaturePart::Face))
                .or_else(|| number("edge").map(FeaturePart::Edge))
                .or_else(|| number("given").map(FeaturePart::Supplied))?;
            Some(Self {
                mesh: mesh.parse().ok()?,
                revision: u64::from_str_radix(revision, 16).ok()?,
                part,
            })
        };
        read().ok_or(ParseNameError)
    }
}

#[cfg(feature = "serde")]
crate::name::as_text!(FeatureId);

/// Where the numbers of a feature come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum Certainty {
    /// The host gave them.
    Exact,
    /// They were worked out from triangles, whose corners are rounded to single precision and lie
    /// on a curve but whose sides do not.
    Inferred,
}

/// A face or an edge of an instance where it is in the scene now.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct Feature {
    /// Its name.
    pub id: FeatureId,
    /// Face or edge.
    pub kind: FeatureKind,
    /// What it is.
    pub shape: Shape,
    /// How well that is known.
    pub certainty: Certainty,
}

/// A feature that the host knows, from the file a model came from for instance. It is used in place
/// of what the triangles tell.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SuppliedFeature {
    /// The host's number for it, unique within the instance.
    pub number: u32,
    /// Face or edge.
    pub kind: FeatureKind,
    /// What it is, in the frame of the instance, that is as the appended scene has it.
    pub shape: Shape,
    /// The triangles that it is seen as and found by, each as a mesh and the number of the triangle
    /// in it. The instance in the name does not count. A face without any is only found by its number.
    pub triangles: Vec<(MeshId, u32)>,
    /// The lines around a face or along an edge, in the frame of the instance. An edge is found by
    /// them.
    pub outline: Vec<Vec<V3>>,
}

/// What of a feature is painted, in the frame of its instance.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct Drawn {
    pub lines: Vec<Vec<V3>>,
    /// The corners of the triangles in `fill`. Each is there once where triangles share it.
    pub corners: Vec<V3>,
    pub fill: Vec<[u32; 3]>,
}

#[doc(hidden)]
impl Drawn {
    pub fn triangles(&self) -> impl Iterator<Item = [V3; 3]> {
        (self.fill.iter()).map(|t| t.map(|i| self.corners[i as usize]))
    }
}

/// The buffers of a mesh, the frame it is looked at in and its coats.
type Key = (BufferKey, [u32; 16], [u64; 2]);

#[derive(Clone)]
struct Known {
    /// Kept so that the address in the key names no other buffer.
    _source: Buffers,
    topology: Arc<Topology>,
}

/// The faces and edges of a mesh, shared by all its copies, and where they are.
#[derive(Debug, Clone)]
pub struct Found {
    pub topology: Arc<Topology>,
    /// From the frame of the topology into that of the instance.
    pub place: Transform,
    /// From the frame of the mesh into that of the topology.
    frame: Transform,
}

impl Found {
    /// The shape of a face or an edge in the frame of the instance.
    pub fn shape(&self, part: FeaturePart) -> Option<Shape> {
        match part {
            FeaturePart::Face(i) => self.topology.face(i, &self.place),
            FeaturePart::Edge(i) => self.topology.edge(i, &self.place),
            FeaturePart::Supplied(_) => None,
        }
    }

    /// A face or an edge with its instance at `place`.
    fn feature(&self, id: FeatureId, place: &Transform) -> Result<Feature, AssemblyError> {
        let shape = self.shape(id.part).ok_or(AssemblyError::UnknownFeature)?;
        Ok(Feature {
            id,
            kind: match id.part {
                FeaturePart::Edge(_) => FeatureKind::Edge,
                FeaturePart::Face(_) | FeaturePart::Supplied(_) => FeatureKind::Face,
            },
            shape: shape.placed(place),
            certainty: Certainty::Inferred,
        })
    }
}

struct Supplied {
    revision: u64,
    /// Around each outline, in the order of `lines`.
    boxes: Boxes,
    /// The feature and the number of each outline of an edge.
    lines: Vec<(usize, usize)>,
    /// In the order of their numbers.
    /// Shared, so that what is worked out from them can name them by their address.
    features: Arc<[SuppliedFeature]>,
    /// The place in `features` of the face that a triangle of a mesh is seen as.
    faces: HashMap<(Option<usize>, u32, u32), usize>,
}

/// Finds the features of the instances of a scene and keeps them. Copies of a part share the work,
/// and moving one costs nothing.
///
/// What it found can be made elsewhere, such as on the thread that loads a part, and be given to a view
/// with `Scene3dView::adopt_features`.
#[derive(Default, Clone)]
pub struct Features {
    known: HashMap<Key, Known>,
    supplied: BTreeMap<u32, Arc<Supplied>>,
}

impl std::fmt::Debug for Features {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Features")
            .field("meshes", &self.known.len())
            .field("supplied", &self.supplied.len())
            .finish_non_exhaustive()
    }
}

/// Whether the faces and edges of a mesh are those of a body. Coatings, foil and print of a board
/// are left out: they are no more than its surface, and full of edges.
pub fn is_body(mesh: &CpuMesh) -> bool {
    if mesh.id.component.is_some() {
        return mesh.has_pixels();
    }
    mesh.surface.is_laminate() || mesh.surface == Surface::Model || &*mesh.name == "hole_plating"
}

fn key(model: &Model) -> Key {
    let frame = model.frame.matrix().map(|v| (v as f32).to_bits());
    let coats = model.coats.map(f64::to_bits);
    (BufferKey::of(&model.mesh), frame, coats)
}

impl Features {
    /// Which search for faces and edges this is. It rises when the same triangles get other faces, edges or
    /// numbers, and with it every [`FeatureId`] that was saved becomes void.
    pub const VERSION: u32 = 1;

    /// Gives the features the host knows of an instance, in place of those it gave before. They hold
    /// for the geometry that the instance has now.
    ///
    /// # Errors
    /// [`AssemblyError::UnknownInstance`], or [`AssemblyError::Range`] when a number is there twice or
    /// a shape has no size or direction. Nothing is changed then.
    pub fn supply(
        &mut self,
        scene: &Scene3dData,
        instance: u32,
        mut features: Vec<SuppliedFeature>,
    ) -> Result<(), AssemblyError> {
        let revision = scene
            .instance_revision(instance)
            .ok_or(AssemblyError::UnknownInstance)?;
        features.sort_by_key(|f| f.number);
        if features.windows(2).any(|f| f[0].number == f[1].number) {
            return Err(AssemblyError::Range);
        }
        for feature in &mut features {
            feature.shape = feature.shape.checked()?;
            let mut points = feature.outline.iter().flatten().flatten();
            if !points.all(|v| v.is_finite()) {
                return Err(AssemblyError::Range);
            }
        }
        let mut faces = HashMap::new();
        for (i, feature) in features.iter().enumerate() {
            if feature.kind == FeatureKind::Face {
                for (mesh, triangle) in &feature.triangles {
                    let key = (mesh.component, mesh.index, *triangle);
                    faces.entry(key).or_insert(i);
                }
            }
        }
        let edges = features.iter().enumerate();
        let edges = edges.filter(|(_, f)| f.kind == FeatureKind::Edge);
        let lines: Vec<_> = edges
            .flat_map(|(i, f)| (0..f.outline.len()).map(move |k| (i, k)))
            .collect();
        let supplied = Supplied {
            revision,
            boxes: Boxes::new((lines.iter()).map(|(i, k)| features[*i].outline[*k].as_slice())),
            lines,
            features: features.into(),
            faces,
        };
        self.supplied.insert(instance, Arc::new(supplied));
        Ok(())
    }

    /// Forgets the geometry that `scene` no longer has.
    pub fn retain(&mut self, scene: &Scene3dData) {
        let used: std::collections::HashSet<_> = scene.meshes.iter().map(BufferKey::of).collect();
        self.known.retain(|(buffer, ..), _| used.contains(buffer));
        (self.supplied).retain(|i, s| scene.instance_revision(*i) == Some(s.revision));
    }

    fn supplied(&self, scene: &Scene3dData, instance: u32) -> Option<&Supplied> {
        let supplied = self.supplied.get(&instance).map(Arc::as_ref);
        supplied.filter(|s| scene.instance_revision(instance) == Some(s.revision))
    }

    fn given(&self, scene: &Scene3dData, instance: u32) -> &[SuppliedFeature] {
        self.supplied(scene, instance).map_or(&[], |s| &s.features)
    }

    /// One of the features that the host gave, by its number.
    pub(crate) fn given_one(
        &self,
        scene: &Scene3dData,
        instance: u32,
        number: u32,
    ) -> Option<&SuppliedFeature> {
        let given = self.given(scene, instance);
        let i = given.binary_search_by_key(&number, |f| f.number).ok()?;
        given.get(i)
    }

    /// The model of a mesh as the scene has it, and where its frame is in that of the instance.
    fn model(scene: &Scene3dData, mesh: &CpuMesh) -> (Model, Transform) {
        Model::new(mesh, &scene.place_in_instance(mesh), scene.coats(mesh))
    }

    /// All that the host gave of an instance, if that holds for its geometry.
    pub(crate) fn supply_of(
        &self,
        scene: &Scene3dData,
        instance: u32,
    ) -> Option<Arc<[SuppliedFeature]>> {
        self.supplied(scene, instance)
            .map(|s| Arc::clone(&s.features))
    }

    /// Whether the faces and edges of a mesh were found before.
    #[doc(hidden)]
    pub fn is_known(&self, scene: &Scene3dData, mesh: &CpuMesh) -> bool {
        self.known.contains_key(&key(&Self::model(scene, mesh).0))
    }

    /// Takes over the faces and edges that another one found, as far as `scene` has the meshes. What the
    /// host supplied stays with each.
    #[doc(hidden)]
    pub fn absorb(&mut self, scene: &Scene3dData, other: Self) {
        for (key, known) in other.known {
            self.known.entry(key).or_insert(known);
        }
        self.retain(scene);
    }

    /// Of how many triangles, or points of a line, a feature is made whose mesh is known.
    pub(crate) fn size(&mut self, scene: &Scene3dData, id: FeatureId) -> usize {
        if let FeaturePart::Supplied(number) = id.part {
            let found = self.given_one(scene, id.mesh.instance, number);
            return found.map_or(0, |f| f.triangles.len() + f.outline.len());
        }
        let Some(mesh) = scene.mesh(id.mesh) else {
            return 0;
        };
        let topology = self.topology(scene, mesh).topology;
        let size = match id.part {
            FeaturePart::Face(i) => topology.faces.get(i as usize).map(|f| f.triangles.len()),
            FeaturePart::Edge(i) => topology.edges.get(i as usize).map(|e| e.points.len()),
            FeaturePart::Supplied(_) => None,
        };
        size.unwrap_or_default()
    }

    /// The meshes whose faces [`Self::face_at`] needs for a triangle: none for one that the host said the
    /// face of, and for a coating those of the board under it.
    #[doc(hidden)]
    pub fn needed_at(&self, scene: &Scene3dData, mesh: MeshId, triangle: u32) -> Vec<MeshId> {
        let key = (mesh.component, mesh.index, triangle);
        let given = self.supplied(scene, mesh.instance);
        let Some(hit) = scene.mesh(mesh) else {
            return Vec::new();
        };
        if given.is_some_and(|s| s.faces.contains_key(&key)) {
            return Vec::new();
        }
        if is_body(hit) {
            return vec![mesh];
        }
        let is_under = |m: &&CpuMesh| {
            m.id.instance == mesh.instance && m.id.component.is_none() && m.surface.is_laminate()
        };
        let under = scene.meshes.iter().filter(is_under);
        under.map(|m| m.id).collect()
    }

    /// The faces and edges of a mesh, found when they are first asked for.
    #[doc(hidden)]
    pub fn topology(&mut self, scene: &Scene3dData, mesh: &CpuMesh) -> Found {
        let (model, place) = Self::model(scene, mesh);
        let known = self.known.get(&key(&model));
        let known = known.map(|known| Arc::clone(&known.topology));
        Found {
            topology: known.unwrap_or_else(|| self.keep(&model, model.topology())),
            place,
            frame: model.frame,
        }
    }

    /// The same if they were found before.
    fn found(&self, scene: &Scene3dData, mesh: &CpuMesh) -> Option<Found> {
        let (model, place) = Self::model(scene, mesh);
        let known = self.known.get(&key(&model))?;
        Some(Found {
            topology: Arc::clone(&known.topology),
            place,
            frame: model.frame,
        })
    }

    /// Takes the faces and edges of a model, which can have been worked out elsewhere.
    pub(crate) fn keep(&mut self, model: &Model, topology: Topology) -> Arc<Topology> {
        let topology = Arc::new(topology);
        let known = Known {
            _source: model.mesh.buffers(),
            topology: Arc::clone(&topology),
        };
        self.known.insert(key(model), known);
        topology
    }

    /// The meshes of an instance that have features, or an error when it cannot have any.
    fn bodies(scene: &Scene3dData, instance: u32) -> Result<(Vec<&CpuMesh>, u64), AssemblyError> {
        let revision = scene
            .instance_revision(instance)
            .ok_or(AssemblyError::UnknownInstance)?;
        // Scaled geometry has other radii, and no pose to align.
        scene
            .instance_pose(instance)
            .ok_or(AssemblyError::NotRigid)?;
        let meshes = scene.meshes.iter().filter(|m| m.id.instance == instance);
        Ok((meshes.filter(|m| is_body(m)).collect(), revision))
    }

    /// All features of an instance where they are now, those of the host first. This looks at every
    /// mesh of the instance. The ones that say [`Shape::Freeform`] or [`Shape::Ambiguous`] are there
    /// too.
    ///
    /// # Errors
    /// [`AssemblyError::UnknownInstance`] and [`AssemblyError::NotRigid`].
    pub fn all(
        &mut self,
        scene: &Scene3dData,
        instance: u32,
    ) -> Result<Vec<Feature>, AssemblyError> {
        let (meshes, revision) = Self::bodies(scene, instance)?;
        let place = scene.instance_transform(instance);
        let mut out: Vec<Feature> = (self.given(scene, instance).iter())
            .map(|f| Self::supplied_feature(f, instance, revision, &place))
            .collect();
        for mesh in meshes {
            let found = self.topology(scene, mesh);
            let faces = (0..found.topology.faces.len() as u32).map(FeaturePart::Face);
            let edges = (0..found.topology.edges.len() as u32).map(FeaturePart::Edge);
            out.extend(faces.chain(edges).filter_map(|part| {
                let id = FeatureId {
                    mesh: mesh.id,
                    revision,
                    part,
                };
                found.feature(id, &place).ok()
            }));
        }
        Ok(out)
    }

    fn supplied_feature(
        feature: &SuppliedFeature,
        instance: u32,
        revision: u64,
        place: &Transform,
    ) -> Feature {
        Feature {
            id: FeatureId {
                mesh: MeshId {
                    instance,
                    ..MeshId::default()
                },
                revision,
                part: FeaturePart::Supplied(feature.number),
            },
            kind: feature.kind,
            shape: feature.shape.placed(place),
            certainty: Certainty::Exact,
        }
    }

    /// A feature by its name, where it is now.
    ///
    /// # Errors
    /// [`AssemblyError::Stale`] when the instance has other geometry now,
    /// [`AssemblyError::UnknownInstance`], [`AssemblyError::UnknownFeature`] and
    /// [`AssemblyError::NotRigid`].
    pub fn get(&mut self, scene: &Scene3dData, id: FeatureId) -> Result<Feature, AssemblyError> {
        self.get_at(scene, id, &scene.instance_transform(id.mesh.instance))
    }

    /// A feature by its name as it would be with its instance at `place`.
    pub(super) fn get_at(
        &mut self,
        scene: &Scene3dData,
        id: FeatureId,
        place: &Transform,
    ) -> Result<Feature, AssemblyError> {
        let Some(mesh) = Self::mesh_of(scene, id)? else {
            return self.given_at(scene, id, place);
        };
        self.topology(scene, mesh).feature(id, place)
    }

    /// The same as [`Self::get`] for one whose mesh was looked at before.
    ///
    /// # Errors
    /// Those of [`Self::get`], and [`AssemblyError::Pending`] when it was not.
    pub(super) fn known(
        &self,
        scene: &Scene3dData,
        id: FeatureId,
    ) -> Result<Feature, AssemblyError> {
        let place = scene.instance_transform(id.mesh.instance);
        let Some(mesh) = Self::mesh_of(scene, id)? else {
            return self.given_at(scene, id, &place);
        };
        let found = self.found(scene, mesh).ok_or(AssemblyError::Pending)?;
        found.feature(id, &place)
    }

    /// The mesh that a feature was found on, or `None` for one that the host gave.
    fn mesh_of(scene: &Scene3dData, id: FeatureId) -> Result<Option<&CpuMesh>, AssemblyError> {
        let instance = id.mesh.instance;
        let revision = scene
            .instance_revision(instance)
            .ok_or(AssemblyError::UnknownInstance)?;
        if revision != id.revision {
            return Err(AssemblyError::Stale);
        }
        scene
            .instance_pose(instance)
            .ok_or(AssemblyError::NotRigid)?;
        if matches!(id.part, FeaturePart::Supplied(_)) {
            return Ok(None);
        }
        let mesh = scene.mesh(id.mesh).filter(|m| is_body(m));
        mesh.map(Some).ok_or(AssemblyError::UnknownFeature)
    }

    fn given_at(
        &self,
        scene: &Scene3dData,
        id: FeatureId,
        place: &Transform,
    ) -> Result<Feature, AssemblyError> {
        let given = match id.part {
            FeaturePart::Supplied(number) => self.given_one(scene, id.mesh.instance, number),
            FeaturePart::Face(_) | FeaturePart::Edge(_) => None,
        };
        given
            .map(|f| Self::supplied_feature(f, id.mesh.instance, id.revision, place))
            .ok_or(AssemblyError::UnknownFeature)
    }

    /// The face that a triangle of a mesh belongs to, `world` being the place on it, both as in a
    /// [`Hit`](crate::Hit). On a coating of a board it is the face of the board under it.
    ///
    /// # Errors
    /// [`AssemblyError::UnknownInstance`], [`AssemblyError::NotRigid`], and
    /// [`AssemblyError::UnknownFeature`] when there is no such triangle or no face under a coating.
    pub fn face_at(
        &mut self,
        scene: &Scene3dData,
        mesh: MeshId,
        triangle: u32,
        world: V3,
    ) -> Result<Feature, AssemblyError> {
        let (bodies, revision) = Self::bodies(scene, mesh.instance)?;
        let hit = scene.mesh(mesh).ok_or(AssemblyError::UnknownFeature)?;
        let given = self.supplied(scene, mesh.instance).and_then(|s| {
            let i = s.faces.get(&(mesh.component, mesh.index, triangle))?;
            s.features.get(*i)
        });
        if let Some(given) = given {
            let place = scene.instance_transform(mesh.instance);
            return Ok(Self::supplied_feature(
                given,
                mesh.instance,
                revision,
                &place,
            ));
        }
        let mut id = FeatureId {
            mesh,
            revision,
            part: FeaturePart::Face(NONE),
        };
        if is_body(hit) {
            let topology = self.topology(scene, hit).topology;
            let face = topology.face_of.get(triangle as usize).copied();
            id.part = FeaturePart::Face(face.unwrap_or(NONE));
            return self.get(scene, id);
        }
        // Into the frame of the instance, where the faces of its board are.
        let back = scene.instance_transform(mesh.instance).inverse();
        let at = back.point(world);
        let corner = (hit.indices.as_chunks::<3>().0.get(triangle as usize))
            .and_then(|t| hit.vertices.as_chunks::<6>().0.get(t[0] as usize))
            .ok_or(AssemblyError::UnknownFeature)?;
        let [.., a, b, c] = corner.map(f64::from);
        let facing = scene.place_in_instance(hit).direction([a, b, c]);
        let mut under: Vec<(f64, MeshId, u32, bool)> = Vec::new();
        for body in bodies.into_iter().filter(|m| m.id.component.is_none()) {
            if !body.surface.is_laminate() {
                continue;
            }
            let Found {
                topology,
                place,
                frame,
            } = self.topology(scene, body);
            let back = place.inverse();
            let (at, facing) = (back.point(at), back.direction(facing));
            let covering = topology.under(body, &frame, at, facing);
            for (i, face) in (0..).zip(&topology.faces) {
                let Shape::Plane { point, normal } = face.shape else {
                    continue;
                };
                if dot(normal, facing) < ALIKE {
                    continue;
                }
                let height = dot(sub(at, point), normal).abs();
                under.push((height, body.id, i, covering.contains(&i)));
            }
        }
        // Over a hole nothing is under the coating; the nearest face is meant all the same.
        let best = under
            .into_iter()
            .min_by(|a, b| b.3.cmp(&a.3).then(a.0.total_cmp(&b.0)))
            .ok_or(AssemblyError::UnknownFeature)?;
        id.mesh = best.1;
        id.part = FeaturePart::Face(best.2);
        self.get(scene, id)
    }

    /// The lines by which the edges are found that the host gave of an instance, those whose boxes
    /// `is_near` accepts, in the frame of the instance.
    #[doc(hidden)]
    pub fn given_edges(
        &self,
        scene: &Scene3dData,
        instance: u32,
        is_near: impl FnMut(V3, V3) -> bool,
    ) -> impl Iterator<Item = (FeaturePart, &[V3])> {
        let supplied = self.supplied(scene, instance);
        let near = supplied.map(|s| (s, s.boxes.near(is_near)));
        near.into_iter().flat_map(|(s, near)| {
            near.into_iter().filter_map(|n| {
                let (i, k) = *s.lines.get(n)?;
                let feature = s.features.get(i)?;
                let line = feature.outline.get(k)?.as_slice();
                Some((FeaturePart::Supplied(feature.number), line))
            })
        })
    }

    /// Whether a feature is on a mesh that is seen.
    #[doc(hidden)]
    pub fn is_on(
        &self,
        scene: &Scene3dData,
        id: FeatureId,
        seen: impl Fn(&MeshId) -> bool,
    ) -> bool {
        let FeaturePart::Supplied(number) = id.part else {
            return seen(&id.mesh);
        };
        let instance = id.mesh.instance;
        let feature = self.given_one(scene, instance, number);
        let mut meshes = feature.into_iter().flat_map(|f| &f.triangles);
        // Those of one mesh mostly follow each other.
        let mut last = None;
        let mut is_seen = |(mesh, _): &(MeshId, u32)| {
            let is_new = last.replace(*mesh) != Some(*mesh);
            is_new && seen(&MeshId { instance, ..*mesh })
        };
        // One that the host gave without triangles is on no part, so none can be hidden.
        feature.is_none_or(|f| f.triangles.is_empty()) || meshes.any(&mut is_seen)
    }

    /// The triangles of a face as corners in the buffers of their meshes, to draw the surface in another
    /// look. A flat face of a board comes with the copper, mask and print on it, which hide it.
    #[doc(hidden)]
    pub fn surface(&mut self, scene: &Scene3dData, id: FeatureId) -> Vec<(MeshId, Vec<u32>)> {
        /// How far the coats of a board are from its face at most, over or under it, in millimetres. The
        /// face is said to be as high as its coats.
        const COATS: f64 = 0.2;
        let instance = id.mesh.instance;
        if let FeaturePart::Supplied(number) = id.part {
            let feature = self.given_one(scene, instance, number);
            let mut out: BTreeMap<MeshId, Vec<u32>> = BTreeMap::new();
            for (mesh, triangle) in feature.into_iter().flat_map(|f| &f.triangles) {
                let mesh = MeshId { instance, ..*mesh };
                let corners = scene.mesh(mesh).map(|m| m.indices.as_chunks::<3>().0);
                let corners = corners.and_then(|t| t.get(*triangle as usize));
                out.entry(mesh)
                    .or_default()
                    .extend(corners.into_iter().flatten());
            }
            return out.into_iter().collect();
        }
        let (FeaturePart::Face(face), Some(mesh)) = (id.part, scene.mesh(id.mesh)) else {
            return Vec::new();
        };
        let found = self.topology(scene, mesh);
        let triangles = mesh.indices.as_chunks::<3>().0.iter();
        let own = triangles.zip(&found.topology.face_of);
        let own = own.filter(|(_, of)| **of == face).flat_map(|(t, _)| *t);
        let mut out = vec![(id.mesh, own.collect())];
        let is_board = id.mesh.component.is_none() && mesh.surface.is_laminate();
        let Some(Shape::Plane { point, normal }) = found.shape(id.part).filter(|_| is_board) else {
            return out;
        };
        let coats = scene.meshes.iter().filter(|m| {
            m.id.instance == instance && m.id.component.is_none() && !is_body(m) && m.has_pixels()
        });
        for coat in coats {
            let place = scene.place_in_instance(coat);
            let vertices = coat.vertices.as_chunks::<6>().0;
            let is_on = |i: &u32| {
                vertices.get(*i as usize).is_some_and(|v| {
                    let [x, y, z, a, b, c] = v.map(f64::from);
                    let height = dot(sub(place.point([x, y, z]), point), normal);
                    let facing = dot(place.direction([a, b, c]), normal);
                    (-COATS..COATS).contains(&height) && facing >= ALIKE
                })
            };
            let triangles = coat.indices.as_chunks::<3>().0.iter();
            let on: Vec<u32> = triangles
                .filter(|t| t.iter().all(is_on))
                .flatten()
                .copied()
                .collect();
            if !on.is_empty() {
                out.push((coat.id, on));
            }
        }
        out
    }

    /// What to paint of a feature.
    #[doc(hidden)]
    pub fn drawn(&mut self, scene: &Scene3dData, id: FeatureId) -> Drawn {
        let instance = id.mesh.instance;
        if let FeaturePart::Supplied(number) = id.part {
            let Some(feature) = self.given_one(scene, instance, number) else {
                return Drawn::default();
            };
            let corners = |(mesh, triangle): &(MeshId, u32)| {
                let mesh = scene.mesh(MeshId { instance, ..*mesh })?;
                let t = mesh.indices.as_chunks::<3>().0.get(*triangle as usize)?;
                let face = crate::scene3d::picking::face(mesh, *t)?;
                let place = scene.place_in_instance(mesh);
                Some(face.map(|p| place.point(p.map(f64::from))))
            };
            let corners: Vec<V3> = (feature.triangles.iter())
                .filter_map(corners)
                .flatten()
                .collect();
            return Drawn {
                lines: feature.outline.clone(),
                fill: (0..corners.len() as u32 / 3)
                    .map(|t| [0, 1, 2].map(|k| t * 3 + k))
                    .collect(),
                corners,
            };
        }
        let Some(mesh) = scene.mesh(id.mesh) else {
            return Drawn::default();
        };
        let Found {
            topology, place, ..
        } = self.topology(scene, mesh);
        let placed = |points: &[V3]| points.iter().map(|p| place.point(*p)).collect();
        match id.part {
            FeaturePart::Face(i) => {
                let around = topology.edges.iter().filter(|e| e.faces.contains(&i));
                let triangles = topology.faces.get(i as usize).map(|f| &f.triangles);
                let mut corners = Vec::new();
                // Where a corner of the mesh went.
                let mut known = HashMap::new();
                let mut own = |i: u32| {
                    *known.entry(i).or_insert_with(|| {
                        corners.push(place.point(topology.corners[i as usize]));
                        corners.len() as u32 - 1
                    })
                };
                let fill = triangles.into_iter().flatten();
                let fill = fill.map(|t| t.map(&mut own)).collect();
                Drawn {
                    lines: around.map(|e| placed(&e.points)).collect(),
                    corners,
                    fill,
                }
            }
            FeaturePart::Edge(i) => Drawn {
                lines: (topology.edges.get(i as usize).into_iter())
                    .map(|e| placed(&e.points))
                    .collect(),
                ..Drawn::default()
            },
            FeaturePart::Supplied(_) => Drawn::default(),
        }
    }
}
