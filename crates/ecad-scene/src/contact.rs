//! The bodies of a scene for [`pcb_scene3d::contact`], and the clearances between them.
//!
//! Specification: [contacts](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/CONTACTS.md).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use pcb_scene3d::SceneLayer;
use pcb_scene3d::contact::{
    self, Assembly, AssemblyError, Class, ContactShape, Geometry, GeometryError, PairResult,
    Progress, Reason, Report, Settings,
};
use pcb_scene3d::math::{IDENTITY, Mat4};

use crate::MeshId;
use crate::assembly::LengthUnit;
use crate::measure::{BodyId, BodyPart, Unit};
use crate::scene3d::{BufferKey, CpuMesh, Scene3dData};

/// The geometry of the body that some meshes of a scene are together, in the frame of the scene.
///
/// For a body that will be moved, take it from the scene that is added to the assembly, before
/// [`Scene3dData::append`], and give the placement to
/// [`Assembly::insert`](pcb_scene3d::contact::Assembly::insert). Layers that the view hides are part
/// of it as long as their meshes are named. The laminate of a board is a closed body; its copper and
/// solder mask are sheets, which are not.
///
/// # Errors
/// [`GeometryError::Empty`] also when the scene has none of the meshes.
pub fn geometry_of(
    scene: &Scene3dData,
    mut is_part: impl FnMut(MeshId) -> bool,
) -> Result<Geometry, GeometryError> {
    join(scene.meshes.iter().filter(|m| is_part(m.id)))
}

fn join<'a>(meshes: impl Iterator<Item = &'a CpuMesh>) -> Result<Geometry, GeometryError> {
    made(meshes.map(|mesh| (mesh, mesh.transform.map(f64::from))))
}

fn made<'a>(meshes: impl Iterator<Item = (&'a CpuMesh, Mat4)>) -> Result<Geometry, GeometryError> {
    #[cfg(test)]
    MADE.set(MADE.get() + 1);
    Geometry::from_parts(meshes.map(|(mesh, place)| (mesh.positions(), &mesh.indices[..], place)))
}

#[cfg(test)]
thread_local! {
    /// How many geometries were made.
    static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A body of a scene that can touch others.
#[derive(Debug)]
#[non_exhaustive]
pub struct SceneBody {
    /// The placement it belongs to, as [`MeshId::instance`].
    pub instance: u32,
    /// The component of the board, as [`MeshId::component`]. `None` for the bare board, or for all
    /// meshes together of a model that is no board.
    pub component: Option<usize>,
    /// Its geometry in the frame of the scene, or why there is none.
    pub geometry: Result<Geometry, GeometryError>,
}

/// The bodies of a scene: each component, and for each instance what belongs to no component. In the
/// order of the instances, first the board and then its components.
///
/// Of a board the laminate is taken. Copper, mask, silkscreen, paste and what is in the holes lie on
/// it as sheets, known by the [`layer`](CpuMesh::layer) of their meshes, and are no bodies. Neither is what is drawn
/// fully transparent, as for measuring.
///
/// The instance of a body makes a good group for
/// [`Assembly::set_group`](pcb_scene3d::contact::Assembly::set_group), so that components are not
/// checked with their own board. As with [`geometry_of`], take the bodies that will be moved from
/// the scene that is added, and share their geometry between its copies.
///
/// ```
/// use std::sync::Arc;
///
/// use ecad_scene::contact::bodies_of;
/// use ecad_scene::Scene3dData;
/// use pcb_scene3d::contact::{Assembly, AssemblyError, Settings};
/// use pcb_scene3d::math::{IDENTITY, translate};
///
/// fn two_of(part: &Scene3dData) -> Result<Assembly, AssemblyError> {
///     let mut assembly = Assembly::new(Settings::default())?;
///     let mut id = 0;
///     for body in bodies_of(part) {
///         let geometry = body.geometry.map(Arc::new);
///         for (copy, pose) in [(1, IDENTITY), (2, translate(0.0, 0.0, 8.0))] {
///             match &geometry {
///                 Ok(own) => assembly.insert(id, 1, Arc::clone(own), pose)?,
///                 Err(why) => assembly.insert_unavailable(id, 1, why.to_string())?,
///             }
///             assembly.set_group(id, Some(copy))?;
///             id += 1;
///         }
///     }
///     Ok(assembly)
/// }
/// # assert!(two_of(&Scene3dData::default())?.check(&|_| true).bodies.is_empty());
/// # Ok::<(), AssemblyError>(())
/// ```
pub fn bodies_of(scene: &Scene3dData) -> Vec<SceneBody> {
    let bodies = meshes_of(scene).into_iter();
    let bodies = bodies.map(|((instance, component), own)| SceneBody {
        instance,
        component,
        geometry: join(own.into_iter()),
    });
    bodies.collect()
}

/// The meshes of each body, by its instance and its component. What has no pixels is no body, as for
/// measuring and for the pointer.
fn meshes_of(scene: &Scene3dData) -> BTreeMap<(u32, Option<usize>), Vec<&CpuMesh>> {
    let mut meshes: BTreeMap<(u32, Option<usize>), Vec<&CpuMesh>> = BTreeMap::new();
    for mesh in &scene.meshes {
        if !mesh.has_pixels() {
            continue;
        }
        let is_body = mesh.id.component.is_some() || mesh.is_model();
        let own = meshes.entry((mesh.id.instance, mesh.id.component));
        let own = own.or_default();
        if is_body || mesh.layer == SceneLayer::Board {
            own.push(mesh);
        }
    }
    meshes
}

/// The meshes of a body by their buffers and the bits of their places in its instance.
type BodyKey = Vec<(BufferKey, [u64; 16])>;

/// The corners and the triangles of a mesh.
type Buffers = (Arc<[f32]>, Arc<[u32]>);

/// Geometry in the frame of its instance, which copies of a part share.
#[derive(Debug)]
struct Shared {
    made: Result<Arc<Geometry>, GeometryError>,
    /// The buffers that the key names by their addresses. While they are here no others get those.
    _buffers: Vec<Buffers>,
}

/// A body of the last check.
#[derive(Debug)]
struct Kept {
    /// Its number in the assembly, which is its place among [`Clearances::bodies`].
    number: usize,
    key: BodyKey,
    /// Whether it has a geometry of its own, in the frame of the scene, for it is scaled or mirrored.
    is_apart: bool,
    place: Mat4,
}

/// What [`clearances`] found.
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct Clearances {
    /// The bodies. The numbers in [`Self::report`] are places in this list, from 0. After a later check of one
    /// [`ClearanceChecker`] it can also have bodies that are gone, which the report does not name.
    pub bodies: Vec<BodyId>,
    /// The pairs that come as near as was asked, those without an answer and what was left out.
    pub report: Report,
}

impl Clearances {
    /// The body that a number of [`Self::report`] stands for.
    pub fn body(&self, number: contact::BodyId) -> Option<BodyId> {
        self.bodies.get(usize::try_from(number).ok()?).copied()
    }
}

/// Checks all bodies of a scene with those of other instances, where they are now. Bodies of one instance are
/// not checked with each other, as components stand on their own board.
///
/// `settings` has the gap up to which a pair is told. `go_on` is asked between pairs and ends the check with
/// `false`; the report says then what was not looked at. To check some instances only, give the scene
/// [`filtered`](Scene3dData::filtered).
///
/// Copies of a part share their geometry within a call, and each call makes it again. A host that checks again
/// after each move keeps a [`ClearanceChecker`].
///
/// # Errors
/// [`AssemblyError`] when the settings mean nothing.
pub fn clearances(
    scene: &Scene3dData,
    settings: Settings,
    go_on: &(dyn Fn(Progress) -> bool + Sync),
) -> Result<Clearances, AssemblyError> {
    ClearanceChecker::default().check(scene, settings, go_on)
}

/// Clearances of a scene that is checked again and again, as after each move of a part. It keeps the geometry
/// of the bodies and what is known of each pair, so that a check looks only at what is new or was moved.
///
/// The scene can be another one each time. A body is the same one while its instance and component have the
/// same number and its meshes the same buffers, as after [`Scene3dData::assembled`] of the same parts.
///
/// ```
/// use ecad_scene::Scene3dData;
/// use ecad_scene::assembly::Pose;
/// use ecad_scene::contact::ClearanceChecker;
/// use pcb_scene3d::contact::Settings;
///
/// # fn moves(scene: &mut Scene3dData) -> Result<(), Box<dyn std::error::Error>> {
/// let mut checker = ClearanceChecker::default();
/// for x in [0.0, 1.0, 2.0] {
///     scene.set_instance_pose(1, Pose::at([x, 0.0, 0.0]))?;
///     let found = checker.check(scene, Settings::default(), &|_| true)?;
///     println!("{} pairs, {} of them new", found.report.pairs.len(), found.report.computed);
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default)]
pub struct ClearanceChecker {
    assembly: Option<Assembly>,
    /// By instance and component.
    bodies: BTreeMap<(u32, Option<usize>), Kept>,
    /// The name of each number, also of those that are free.
    names: Vec<BodyId>,
    free: Vec<usize>,
    shared: HashMap<BodyKey, Shared>,
}

impl ClearanceChecker {
    /// As [`clearances`].
    ///
    /// # Errors
    /// [`AssemblyError`] when the settings mean nothing.
    pub fn check(
        &mut self,
        scene: &Scene3dData,
        settings: Settings,
        go_on: &(dyn Fn(Progress) -> bool + Sync),
    ) -> Result<Clearances, AssemblyError> {
        let mut assembly = match self.assembly.take() {
            Some(mut kept) if settings.is_valid() => {
                kept.set_settings(settings)?;
                kept
            }
            kept => {
                self.assembly = kept;
                Assembly::new(settings)?
            }
        };
        let done = self.follow(&mut assembly, scene);
        if done.is_err() {
            // Half of it is of another scene.
            *self = Self::default();
        }
        done?;
        let report = assembly.check(go_on);
        self.assembly = Some(assembly);
        let bodies = self.names.clone();
        Ok(Clearances { bodies, report })
    }

    /// Brings the bodies of the assembly to those of a scene.
    fn follow(
        &mut self,
        assembly: &mut Assembly,
        scene: &Scene3dData,
    ) -> Result<(), AssemblyError> {
        let mut before = std::mem::take(&mut self.bodies);
        let mut wanted = Vec::new();
        for (of, meshes) in meshes_of(scene) {
            let part = of.1.map_or(BodyPart::Board, BodyPart::Component);
            let Some(name) = BodyId::part(scene, of.0, part) else {
                continue;
            };
            let key: BodyKey = (meshes.iter())
                .map(|m| (BufferKey::of(m), placed(scene, m).map(f64::to_bits)))
                .collect();
            let place = *scene.instance_transform(of.0).matrix();
            let is_kept = before.get(&of).is_some_and(|kept| {
                let is_home = kept.place.map(f64::to_bits) == place.map(f64::to_bits);
                // One in the frame of the scene is another one at another place, and one that is scaled now
                // has no pose.
                let mut goes = || assembly.set_pose(kept.number as u64, place).is_ok();
                kept.key == key && (is_home || !kept.is_apart && goes())
            });
            if is_kept && let Some(kept) = before.remove(&of) {
                if let Some(own) = self.names.get_mut(kept.number) {
                    *own = name;
                }
                self.bodies.insert(of, Kept { place, ..kept });
            } else {
                wanted.push((of, name, key, place, meshes));
            }
        }
        for gone in before.into_values() {
            assembly.remove(gone.number as u64)?;
            self.free.push(gone.number);
        }
        for (of, name, key, place, meshes) in wanted {
            let number = self.free.pop().unwrap_or(self.names.len());
            match self.names.get_mut(number) {
                Some(free) => *free = name,
                None => self.names.push(name),
            }
            let (id, revision) = (number as u64, name.revision);
            let shared = self.shared.entry(key.clone());
            let shared = shared.or_insert_with(|| Shared {
                made: made(meshes.iter().map(|m| (*m, placed(scene, m)))).map(Arc::new),
                _buffers: (meshes.iter())
                    .map(|m| (Arc::clone(&m.vertices), Arc::clone(&m.indices)))
                    .collect(),
            });
            let added = match &shared.made {
                Ok(own) => assembly.insert(id, revision, Arc::clone(own), place),
                Err(why) => assembly.insert_unavailable(id, revision, why.to_string()),
            };
            let is_apart = added == Err(AssemblyError::Pose);
            if is_apart {
                // A scaled or mirrored body has a geometry of its own.
                match join(meshes.into_iter()) {
                    Ok(own) => assembly.insert(id, revision, Arc::new(own), IDENTITY)?,
                    Err(why) => assembly.insert_unavailable(id, revision, why.to_string())?,
                }
            } else {
                added?;
            }
            assembly.set_group(id, Some(u64::from(of.0)))?;
            let kept = Kept {
                number,
                key,
                is_apart,
                place,
            };
            self.bodies.insert(of, kept);
        }
        let used: HashSet<&BodyKey> = self.bodies.values().map(|b| &b.key).collect();
        self.shared.retain(|key, _| used.contains(key));
        Ok(())
    }
}

/// The place of a mesh in its instance.
fn placed(scene: &Scene3dData, mesh: &CpuMesh) -> Mat4 {
    *scene.place_in_instance(mesh).matrix()
}

/// A result in a few words, such as `faces, 60 mm²`.
pub fn describe(pair: &PairResult, unit: LengthUnit) -> String {
    let approximate = if pair.uncertainty > 0.0 {
        format!(" ± {}", unit.text(pair.uncertainty))
    } else {
        String::new()
    };
    match pair.class {
        Class::Separated | Class::WithinTolerance => {
            format!("{}{approximate}", unit.text(pair.separation))
        }
        Class::Touching => touching(pair, unit),
        Class::Overlapping => {
            let Some(overlap) = &pair.overlap else {
                return "in one place".to_owned();
            };
            let volume = (overlap.volume).map_or(String::new(), |v| about(v.value, unit));
            format!("{} thick{volume}", unit.text(overlap.thickness))
        }
        Class::Unresolved => {
            let why = pair.reason.unwrap_or(Reason::OpenSurface);
            if pair.separation > 0.0 {
                format!("{why}, {} apart", unit.text(pair.separation))
            } else {
                why.to_string()
            }
        }
    }
}

/// An estimated volume in cubic millimetres, with three digits that count.
fn about(volume: f64, unit: LengthUnit) -> String {
    let volume = unit.from_mm(unit.from_mm(unit.from_mm(volume)));
    let decimals = (2.0 - volume.max(1e-12).log10().floor()).clamp(0.0, 12.0) as usize;
    format!(", about {volume:.decimals$} {}³", unit.symbol())
}

fn touching(pair: &PairResult, unit: LengthUnit) -> String {
    let area = pair.area();
    if area > 0.0 {
        return format!("faces, {}", Unit::SquareMillimetre.text(area, unit));
    }
    let lines = pair.contacts.iter().map(|c| match c.shape {
        ContactShape::Line { length, .. } => length,
        ContactShape::Face { .. } | ContactShape::Point { .. } => 0.0,
    });
    let long: f64 = lines.sum();
    if long > 0.0 {
        return format!("along {}", unit.text(long));
    }
    match pair.contacts.len() {
        0 | 1 => "at a point".to_owned(),
        count => format!("at {count} points"),
    }
}

/// Which pairs are listed.
#[derive(Debug, Clone, PartialEq)]
pub struct ContactFilter {
    /// The classes listed. Pairs that are apart are not, by default.
    pub classes: Vec<Class>,
    /// Only pairs with this body.
    pub body: Option<contact::BodyId>,
    /// Pairs that have a small gap or are apart, by more than this, are left out, millimetres. Those
    /// that touch, overlap or are unresolved stay.
    pub largest_gap: f64,
    /// Overlaps thinner than this are left out, millimetres.
    pub least_overlap: f64,
}

impl Default for ContactFilter {
    fn default() -> Self {
        Self {
            classes: Class::WORST_FIRST[..4].to_vec(),
            body: None,
            largest_gap: f64::INFINITY,
            least_overlap: 0.0,
        }
    }
}

impl ContactFilter {
    /// Whether a pair is listed.
    pub fn has(&self, pair: &PairResult) -> bool {
        let thickness = pair.overlap.as_ref().map_or(0.0, |o| o.thickness);
        let is_near = match pair.class {
            Class::Separated | Class::WithinTolerance => pair.separation <= self.largest_gap,
            Class::Overlapping => thickness >= self.least_overlap,
            Class::Touching | Class::Unresolved => true,
        };
        is_near
            && self.classes.contains(&pair.class)
            && self.body.is_none_or(|b| pair.bodies.contains(&b))
    }

    /// The pairs listed, in the order of [`Report::worst_first`].
    pub fn list<'a>(&self, report: &'a Report) -> Vec<&'a Arc<PairResult>> {
        let pairs = report.worst_first().into_iter();
        pairs.filter(|pair| self.has(pair)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::Pose;
    use ecad_field::Transform;
    use pcb_scene3d::Material;
    use pcb_scene3d::math::{mul, rotate_z, scale, translate};
    use pcb_scene3d::mesh::Mesh;

    fn block(half: f64) -> Scene3dData {
        let mut mesh = Mesh::new("block", 0);
        let ring = [[-half, -half], [half, -half], [half, half], [-half, half]];
        mesh.prism(&[ring.to_vec()], -half, half);
        let metal = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
        Scene3dData::from_meshes([(mesh, metal)])
    }

    /// PV-CONTACT-6.8
    #[test]
    fn copies_share_their_geometry_and_are_checked_as_before() {
        let mut scene = Scene3dData::default();
        let (large, small) = (block(5.0), block(2.0));
        let at = |x: f64| Pose::at([x, 0.0, 0.0]).transform().unwrap();
        let turned = Transform::new(mul(&translate(20.05, 0.0, 0.0), &rotate_z(90.0))).unwrap();
        let wide = Transform::new(mul(&translate(-15.05, 0.0, 0.0), &scale(2.0, 1.0, 1.0)));
        for (instance, part, place) in [
            (1, &large, at(0.0)),
            (2, &large, at(10.05)),
            (3, &large, turned),
            (4, &small, at(27.1)),
            (5, &large, wide.unwrap()),
        ] {
            scene.append(part, &place, instance, 0).unwrap();
        }
        MADE.set(0);
        let found = clearances(&scene, Settings::default(), &|_| true).unwrap();
        // One of each size, and that of the scaled copy.
        assert_eq!(MADE.get(), 3);

        let mut apart = Assembly::new(Settings::default()).unwrap();
        for (number, body) in (0..).zip(bodies_of(&scene)) {
            let own = Arc::new(body.geometry.unwrap());
            apart.insert(number, 0, own, IDENTITY).unwrap();
        }
        let pairs = |report: &Report| {
            let pair = |p: &Arc<PairResult>| (p.bodies, p.class, (p.separation * 1e4).round());
            report.pairs.iter().map(pair).collect::<Vec<_>>()
        };
        let there = pairs(&apart.check(&|_| true));
        assert_eq!(there.len(), 4);
        assert_eq!(pairs(&found.report), there);
    }

    /// PV-CONTACT-6.9
    #[test]
    fn a_checker_looks_again_only_at_what_changed() {
        let (large, small) = (block(5.0), block(2.0));
        let turned = Transform::new(rotate_z(90.0)).unwrap();
        let wide = |x: f64| Transform::new(mul(&translate(x, 0.0, 0.0), &scale(2.0, 1.0, 1.0)));
        let at = |x: f64| Pose::at([x, 0.0, 0.0]).transform().unwrap();
        let mut checker = ClearanceChecker::default();
        MADE.set(0);
        // What is there, how many geometries are new, and how many pairs.
        for (step, parts, new, computed) in [
            (
                "all new",
                vec![
                    (1, &large, at(0.0)),
                    (2, &large, at(10.05)),
                    (3, &small, at(17.1)),
                ],
                2,
                2,
            ),
            (
                "one moved",
                vec![
                    (1, &large, at(0.0)),
                    (2, &large, at(10.05)),
                    (3, &small, at(17.08)),
                ],
                0,
                1,
            ),
            (
                "the first is gone, and another one is there",
                vec![
                    (2, &large, at(10.05)),
                    (3, &small, at(17.08)),
                    (4, &large, at(24.1)),
                ],
                0,
                1,
            ),
            (
                "one has other geometry",
                vec![
                    (2, &large, at(10.05)),
                    (3, &large, at(20.1)),
                    (4, &large, at(30.15)),
                ],
                0,
                2,
            ),
            (
                "one is wider",
                vec![
                    (2, &large, at(10.05)),
                    (3, &large, at(20.1)),
                    (4, &large, wide(35.15).unwrap()),
                ],
                1,
                1,
            ),
            (
                "the wide one goes on",
                vec![
                    (2, &large, at(10.05)),
                    (3, &large, at(20.1)),
                    (4, &large, wide(35.12).unwrap()),
                ],
                1,
                1,
            ),
            (
                "and is as the others again",
                vec![
                    (2, &large, turned),
                    (3, &large, at(10.05)),
                    (4, &large, at(20.1)),
                ],
                0,
                2,
            ),
            (
                "nothing changed",
                vec![
                    (2, &large, turned),
                    (3, &large, at(10.05)),
                    (4, &large, at(20.1)),
                ],
                0,
                0,
            ),
        ] {
            let mut scene = Scene3dData::default();
            for (instance, part, place) in parts {
                scene.append(part, &place, instance, 0).unwrap();
            }
            let before = MADE.get();
            let found = checker
                .check(&scene, Settings::default(), &|_| true)
                .unwrap();
            assert_eq!(MADE.get() - before, new, "{step}");
            assert_eq!(found.report.computed, computed, "{step}");
            let named = |found: &Clearances| {
                let name = |n| found.body(n).unwrap();
                let pair = |p: &Arc<PairResult>| {
                    let mut of = p.bodies.map(name);
                    of.sort_unstable();
                    (of, p.class, (p.separation * 1e4).round())
                };
                let mut all: Vec<_> = found.report.pairs.iter().map(pair).collect();
                all.sort_by_key(|(of, ..)| *of);
                all
            };
            let afresh = clearances(&scene, Settings::default(), &|_| true).unwrap();
            assert_eq!(named(&found), named(&afresh), "{step}");
            assert_eq!(found.report.bodies.len(), 3, "{step}");
            assert!(found.bodies.len() <= 3, "{step}: numbers are given again");
        }
        let nothing = Settings {
            gap: f64::NAN,
            ..Settings::default()
        };
        assert!(
            checker
                .check(&Scene3dData::default(), nothing, &|_| true)
                .is_err()
        );
        let empty = checker.check(&Scene3dData::default(), Settings::default(), &|_| true);
        assert_eq!(empty.unwrap().report.bodies, []);
        assert!(checker.shared.is_empty(), "no geometry is kept for nothing");
    }

    /// PV-CONTACT-1.7: what is not drawn is no body, as for measuring.
    #[test]
    fn a_part_that_is_fully_clear_touches_nothing() {
        let part = |alpha: f32| {
            let mut mesh = Mesh::new("block", 0);
            mesh.prism(
                &[vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]]],
                0.0,
                1.0,
            );
            let look = Material::from_srgb_f32("metal", [0.7, 0.7, 0.7, alpha], 0.9, 0.3);
            Scene3dData::from_meshes([(mesh, look)])
        };
        for (alpha, count) in [(0.0, 0), (0.1, 1)] {
            let mut scene = Scene3dData::default();
            for (instance, own, x) in [(1, part(1.0), 0.0), (2, part(alpha), 2.0)] {
                let place = Pose::at([x, 0.0, 0.0]).transform().unwrap();
                scene.append(&own, &place, instance, 0).unwrap();
            }
            let found = clearances(&scene, Settings::default(), &|_| true).unwrap();
            assert_eq!(found.report.pairs.len(), count, "{alpha}");
            assert_eq!(found.bodies.len(), 1 + count);
            assert_eq!(bodies_of(&scene).len(), 1 + count);
        }
    }

    /// PV-CONTACT-6.1
    #[test]
    fn a_list_without_a_window_has_the_order_and_the_words_of_the_panel() {
        let mut scene = Scene3dData::default();
        let (large, small) = (block(5.0), block(1.0));
        // One in the gap, one that dips in, one buried in the large block.
        for (instance, part, x) in [
            (1, &large, 0.0),
            (2, &small, 6.05),
            (3, &small, -5.5),
            (4, &small, 1.0),
        ] {
            let place = Pose::at([x, 0.0, 0.0]).transform().unwrap();
            scene.append(part, &place, instance, 0).unwrap();
        }
        let report = clearances(&scene, Settings::default(), &|_| true)
            .unwrap()
            .report;
        let filter = ContactFilter::default();
        let list = filter.list(&report);
        let others: Vec<_> = list.iter().map(|p| p.bodies[1] + 1).collect();
        assert_eq!(others, [4, 3, 2]);
        let words = format!("{}: {}", list[2].class, describe(list[2], LengthUnit::Mm));
        assert_eq!(words, "Small gap: 0.05 mm");
        let buried = describe(list[0], LengthUnit::Mm);
        assert!(buried.contains(" mm thick, about "), "{buried}");
    }
}
