//! Faces and edges of an instance that others can be aligned with.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::{V3, dot, length, sub, unit};

use super::AssemblyError;
use super::align::fits;
use super::infer::{ALIKE, NONE, Topology};
use crate::scene3d::{BufferKey, CpuMesh, MeshId, Scene3dData, Surface};

/// What a feature is, in millimetres. Which frame it is in depends on where it comes from: a
/// [`Feature`] has it in the scene, a [`SuppliedFeature`] in the frame of its instance.
#[derive(Debug, Clone, Copy, PartialEq)]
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

    /// Whether something can be aligned with it.
    ///
    /// # Errors
    /// [`AssemblyError::Unsupported`], [`AssemblyError::Ambiguous`], or [`AssemblyError::Range`] for
    /// one without a direction.
    pub fn usable(&self) -> Result<(), AssemblyError> {
        fits(self, self)
    }

    /// Whether two shapes can be aligned with each other.
    ///
    /// # Errors
    /// [`AssemblyError::Incompatible`], or what [`Self::usable`] says of one of them.
    pub fn fits(&self, other: &Self) -> Result<(), AssemblyError> {
        fits(self, other)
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

/// Whether a feature is a surface or a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FeatureKind {
    /// A surface.
    Face,
    /// A line between faces, straight or round.
    Edge,
}

/// Which feature of a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FeatureId {
    /// The mesh, and with it the instance.
    pub mesh: MeshId,
    /// [`Scene3dData::instance_revision`] when it was found.
    pub revision: u64,
    /// Which one.
    pub part: FeaturePart,
}

/// Where the numbers of a feature come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Certainty {
    /// The host gave them.
    Exact,
    /// They were worked out from triangles, whose corners are rounded to single precision and lie
    /// on a curve but whose sides do not.
    Inferred,
}

/// A face or an edge of an instance where it is in the scene now.
#[derive(Debug, Clone, Copy, PartialEq)]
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
#[derive(Debug, Default)]
pub(crate) struct Drawn {
    pub lines: Vec<Vec<V3>>,
    /// The corners of the triangles in `fill`. Each is there once where triangles share it.
    pub corners: Vec<V3>,
    pub fill: Vec<[u32; 3]>,
}

impl Drawn {
    pub fn triangles(&self) -> impl Iterator<Item = [V3; 3]> {
        (self.fill.iter()).map(|t| t.map(|i| self.corners[i as usize]))
    }
}

/// Copper and mask on one side of a laminate are together thinner than this, in millimetres.
const COAT: f64 = 0.4;

type Key = (BufferKey, [u32; 16], [u64; 2]);

#[derive(Clone)]
struct Known {
    /// Kept so that the address in the key names no other buffer.
    _source: (Arc<[f32]>, Arc<[u32]>),
    topology: Arc<Topology>,
}

#[derive(Clone)]
struct Supplied {
    revision: u64,
    /// Shared, so that what is worked out from them can name them by their address.
    features: Arc<[SuppliedFeature]>,
    /// The place in `features` of the face that a triangle of a mesh is seen as.
    faces: HashMap<(Option<usize>, u32, u32), usize>,
}

/// Finds the features of the instances of a scene and keeps them. Copies of a part share the work,
/// and moving one costs nothing.
///
/// What it found can be made elsewhere, such as on the thread that loads a part, and be given to a view
/// with [`Scene3dView::adopt_features`](crate::Scene3dView::adopt_features).
#[derive(Default, Clone)]
pub struct Features {
    known: HashMap<Key, Known>,
    supplied: BTreeMap<u32, Supplied>,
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
pub(crate) fn is_body(mesh: &CpuMesh) -> bool {
    if mesh.id.component.is_some() {
        return mesh.color[3] > 0.0;
    }
    match mesh.surface {
        Surface::Laminate | Surface::FlexLaminate | Surface::Model => true,
        _ => &*mesh.name == "hole_plating",
    }
}

fn key(mesh: &CpuMesh, place: &Transform, coats: [f64; 2]) -> Key {
    let place = place.matrix().map(|v| (v as f32).to_bits());
    (BufferKey::of(mesh), place, coats.map(f64::to_bits))
}

/// How thick copper and solder mask lie on the bottom and the top of a laminate. A board touches
/// others with them and not with the laminate, which alone is thinner than the board.
fn coats(scene: &Scene3dData, laminate: &CpuMesh) -> [f64; 2] {
    let is_laminate = |m: &CpuMesh| matches!(m.surface, Surface::Laminate | Surface::FlexLaminate);
    let mut out = [0.0_f64; 2];
    if laminate.id.component.is_some() || !is_laminate(laminate) {
        return out;
    }
    let (low, high) = scene.box_in_instance(laminate);
    let coats = scene.meshes.iter().filter(|m| {
        let is_coat = matches!(m.surface, Surface::Mask | Surface::CoveredCopper);
        m.id.instance == laminate.id.instance
            && m.id.component.is_none()
            && (is_coat || m.surface.is_copper())
    });
    for coat in coats {
        let (bottom, top) = scene.box_in_instance(coat);
        let over = [low[2] - bottom[2], top[2] - high[2]].map(f64::from);
        for (thickness, over) in out.iter_mut().zip(over) {
            // Farther away it is on another region of a board that is part rigid and part flexible.
            if over < COAT {
                *thickness = thickness.max(over);
            }
        }
    }
    out
}

impl Features {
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
        let supplied = Supplied {
            revision,
            features: features.into(),
            faces,
        };
        self.supplied.insert(instance, supplied);
        Ok(())
    }

    /// Forgets the geometry that `scene` no longer has.
    pub fn retain(&mut self, scene: &Scene3dData) {
        let used: std::collections::HashSet<_> = scene.meshes.iter().map(BufferKey::of).collect();
        self.known.retain(|(buffer, ..), _| used.contains(buffer));
        (self.supplied).retain(|i, s| scene.instance_revision(*i) == Some(s.revision));
    }

    fn supplied(&self, scene: &Scene3dData, instance: u32) -> Option<&Supplied> {
        let supplied = self.supplied.get(&instance);
        supplied.filter(|s| scene.instance_revision(instance) == Some(s.revision))
    }

    fn given(&self, scene: &Scene3dData, instance: u32) -> &[SuppliedFeature] {
        self.supplied(scene, instance).map_or(&[], |s| &s.features)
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
    pub(crate) fn is_known(&self, scene: &Scene3dData, mesh: &CpuMesh) -> bool {
        let place = scene.place_in_instance(mesh);
        (self.known).contains_key(&key(mesh, &place, coats(scene, mesh)))
    }

    /// Takes over the faces and edges that another one found, as far as `scene` has the meshes. What the
    /// host supplied stays with each.
    pub(crate) fn absorb(&mut self, scene: &Scene3dData, other: Self) {
        for (key, known) in other.known {
            self.known.entry(key).or_insert(known);
        }
        self.retain(scene);
    }

    /// Of how many triangles, or points of a line, a feature is made whose mesh is known.
    pub(crate) fn size(&mut self, scene: &Scene3dData, id: FeatureId) -> usize {
        if let FeaturePart::Supplied(number) = id.part {
            let given = self.given(scene, id.mesh.instance).iter();
            let found = given.into_iter().find(|f| f.number == number);
            return found.map_or(0, |f| f.triangles.len() + f.outline.len());
        }
        let Some(mesh) = scene.mesh(id.mesh) else {
            return 0;
        };
        let topology = self.topology(scene, mesh);
        let size = match id.part {
            FeaturePart::Face(i) => topology.faces.get(i as usize).map(|f| f.triangles.len()),
            FeaturePart::Edge(i) => topology.edges.get(i as usize).map(|e| e.points.len()),
            FeaturePart::Supplied(_) => None,
        };
        size.unwrap_or_default()
    }

    /// The meshes whose faces [`Self::face_at`] needs for a triangle: none for one that the host said the
    /// face of, and for a coating those of the board under it.
    pub(crate) fn needed_at(
        &self,
        scene: &Scene3dData,
        mesh: MeshId,
        triangle: u32,
    ) -> Vec<MeshId> {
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
            m.id.instance == mesh.instance
                && m.id.component.is_none()
                && matches!(m.surface, Surface::Laminate | Surface::FlexLaminate)
        };
        let under = scene.meshes.iter().filter(is_under);
        under.map(|m| m.id).collect()
    }

    /// The faces and edges of a mesh, found when they are first asked for.
    pub(crate) fn topology(&mut self, scene: &Scene3dData, mesh: &CpuMesh) -> Arc<Topology> {
        let place = scene.place_in_instance(mesh);
        let coats = coats(scene, mesh);
        let known = self
            .known
            .entry(key(mesh, &place, coats))
            .or_insert_with(|| Known {
                _source: (Arc::clone(&mesh.vertices), Arc::clone(&mesh.indices)),
                topology: Arc::new(Topology::of(mesh, &place, coats)),
            });
        Arc::clone(&known.topology)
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
            let topology = self.topology(scene, mesh);
            let feature = |part, kind, shape: &Shape| Feature {
                id: FeatureId {
                    mesh: mesh.id,
                    revision,
                    part,
                },
                kind,
                shape: shape.placed(&place),
                certainty: Certainty::Inferred,
            };
            let faces = (0..).map(FeaturePart::Face).zip(&topology.faces);
            out.extend(faces.map(|(part, f)| feature(part, FeatureKind::Face, &f.shape)));
            let edges = (0..).map(FeaturePart::Edge).zip(&topology.edges);
            out.extend(edges.map(|(part, e)| feature(part, FeatureKind::Edge, &e.shape)));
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
        let place = scene.instance_transform(instance);
        if let FeaturePart::Supplied(number) = id.part {
            let given = self.given(scene, instance);
            let found = given.iter().find(|f| f.number == number);
            return found
                .map(|f| Self::supplied_feature(f, instance, revision, &place))
                .ok_or(AssemblyError::UnknownFeature);
        }
        let mesh = scene.mesh(id.mesh).filter(|m| is_body(m));
        let topology = self.topology(scene, mesh.ok_or(AssemblyError::UnknownFeature)?);
        let (kind, shape) = match id.part {
            FeaturePart::Face(i) => (
                FeatureKind::Face,
                topology.faces.get(i as usize).map(|f| f.shape),
            ),
            FeaturePart::Edge(i) => (
                FeatureKind::Edge,
                topology.edges.get(i as usize).map(|e| e.shape),
            ),
            FeaturePart::Supplied(_) => (FeatureKind::Face, None),
        };
        Ok(Feature {
            id,
            kind,
            shape: shape.ok_or(AssemblyError::UnknownFeature)?.placed(&place),
            certainty: Certainty::Inferred,
        })
    }

    /// The face that a triangle of the scene belongs to. On a coating of a board it is the face of the
    /// board under it.
    pub(crate) fn face_at(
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
            let topology = self.topology(scene, hit);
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
            if !matches!(body.surface, Surface::Laminate | Surface::FlexLaminate) {
                continue;
            }
            let topology = self.topology(scene, body);
            let covering = topology.under(body, &scene.place_in_instance(body), at, facing);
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

    /// The edges that the host gave of an instance, with the lines they are found by.
    pub(crate) fn given_edges(
        &self,
        scene: &Scene3dData,
        instance: u32,
    ) -> impl Iterator<Item = (FeaturePart, &[Vec<V3>])> {
        (self.given(scene, instance).iter())
            .filter(|f| f.kind == FeatureKind::Edge)
            .map(|f| (FeaturePart::Supplied(f.number), f.outline.as_slice()))
    }

    /// The meshes that a feature is seen on.
    pub(crate) fn meshes_of(&self, scene: &Scene3dData, id: FeatureId) -> Vec<MeshId> {
        let FeaturePart::Supplied(number) = id.part else {
            return vec![id.mesh];
        };
        let given = self.given(scene, id.mesh.instance).iter();
        let feature = given.into_iter().find(|f| f.number == number);
        let mut meshes: Vec<MeshId> = (feature.into_iter())
            .flat_map(|f| &f.triangles)
            .map(|(mesh, _)| MeshId {
                instance: id.mesh.instance,
                ..*mesh
            })
            .collect();
        meshes.sort_unstable();
        meshes.dedup();
        meshes
    }

    /// What to paint of a feature.
    pub(crate) fn drawn(&mut self, scene: &Scene3dData, id: FeatureId) -> Drawn {
        let instance = id.mesh.instance;
        if let FeaturePart::Supplied(number) = id.part {
            let given = self.given(scene, instance).iter();
            let Some(feature) = given.into_iter().find(|f| f.number == number) else {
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
        let topology = self.topology(scene, mesh);
        match id.part {
            FeaturePart::Face(i) => {
                let around = topology.edges.iter().filter(|e| e.faces.contains(&i));
                let triangles = topology.faces.get(i as usize).map(|f| &f.triangles);
                let mut corners = Vec::new();
                // Where a corner of the mesh went.
                let mut known = HashMap::new();
                let mut own = |i: u32| {
                    *known.entry(i).or_insert_with(|| {
                        corners.push(topology.corners[i as usize]);
                        corners.len() as u32 - 1
                    })
                };
                let fill = triangles.into_iter().flatten();
                let fill = fill.map(|t| t.map(&mut own)).collect();
                Drawn {
                    lines: around.map(|e| e.points.clone()).collect(),
                    corners,
                    fill,
                }
            }
            FeaturePart::Edge(i) => Drawn {
                lines: (topology.edges.get(i as usize).into_iter())
                    .map(|e| e.points.clone())
                    .collect(),
                ..Drawn::default()
            },
            FeaturePart::Supplied(_) => Drawn::default(),
        }
    }
}
