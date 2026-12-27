//! Where a section through a scene lies and what is in it.

mod tool;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_field::geometry::{V3, add, dot, scaled, sub};
use ecad_field::{CutLine, FieldError, Plane};

use crate::assembly::Axis;
use crate::scene3d::{MeshId, OrbitCamera, Scene3dData, cut};

pub use tool::SectionTool;

/// What the handles of a plane did.
///
/// `Began`, any number of `Previewed`, then one of `Committed` and `Cancelled` make a drag. A commit is one
/// step for an undo history. The view moves nothing itself: it goes on from the plane that the host puts in
/// `Scene3dView::plane_handle`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum PlaneEvent {
    /// A handle was taken hold of.
    Began,
    /// The plane is dragged to another place or direction.
    Previewed {
        /// Where the hand has it: moved along its normal from where the drag began, or turned about the
        /// place of its handles.
        plane: Plane,
        /// The millimetres that a hand's inaccuracy covers at this zoom: how near a plane has to come to
        /// something to snap to it.
        reach: f64,
    },
    /// The handle was let go.
    Committed {
        /// Where the plane was before.
        from: Plane,
        /// Where the hand left it, as the last preview. A host that snaps knows better where it is.
        to: Plane,
    },
    /// The drag ended without a change, by Escape, by the host, or because nothing was moved.
    Cancelled {
        /// The plane as it was before.
        plane: Plane,
    },
}

/// Which way a section lies.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum Facing {
    /// Level, seen from above.
    #[default]
    Xy,
    /// Upright along X, seen from the front (from -Y).
    Xz,
    /// Upright along Y, seen from the right (from +X).
    Yz,
    /// Any way.
    Tilted {
        /// The angle between its normal and Z, degrees.
        tilt: f64,
        /// The direction its normal leans to, counter-clockwise from X, degrees.
        turn: f64,
    },
}

/// Where a section lies. It is plain data for a host to keep with its own state.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
pub struct SectionPlane {
    /// Which way it lies.
    pub facing: Facing,
    /// The scene coordinate it is at, in millimetres: Z, Y or X. A tilted one is this far from the
    /// origin along its normal.
    pub offset: f64,
    /// Whether it is seen from the other side. What a clip takes away is on the side it is seen
    /// from.
    pub reversed: bool,
}

impl SectionPlane {
    /// The section that lies in `plane` and is seen from its front, as for one that was saved. Its
    /// turn in its own plane is that of [`Self::plane`].
    pub fn of(plane: &Plane) -> Self {
        let n = plane.normal();
        let exact = |axis: V3| dot(n, axis).abs() > 1.0 - 1e-12;
        let (facing, toward) = if exact([0.0, 0.0, 1.0]) {
            (Facing::Xy, 1.0)
        } else if exact([0.0, 1.0, 0.0]) {
            (Facing::Xz, -1.0)
        } else if exact([1.0, 0.0, 0.0]) {
            (Facing::Yz, 1.0)
        } else {
            let tilt = n[0].hypot(n[1]).atan2(n[2]).to_degrees();
            let turn = n[1].atan2(n[0]).to_degrees();
            (Facing::Tilted { tilt, turn }, 1.0)
        };
        let mut section = Self {
            facing,
            ..Self::default()
        };
        let axis = section.axis();
        section.offset = dot(plane.origin(), axis);
        section.reversed = dot(n, axis) * toward < 0.0;
        section
    }

    /// The direction in which [`Self::offset`] grows.
    pub fn axis(&self) -> V3 {
        match self.facing {
            Facing::Xy => [0.0, 0.0, 1.0],
            Facing::Xz => [0.0, 1.0, 0.0],
            Facing::Yz => [1.0, 0.0, 0.0],
            Facing::Tilted { tilt, turn } => {
                let (sin, cos) = tilt.to_radians().sin_cos();
                let (y, x) = turn.to_radians().sin_cos();
                [sin * x, sin * y, cos]
            }
        }
    }

    /// The plane, with its normal toward the side it is seen from. It keeps its axes as it moves,
    /// so what is at a place in it stays there.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when a number is not finite.
    pub fn plane(&self) -> Result<Plane, FieldError> {
        let axis = self.axis();
        let toward = match self.facing {
            Facing::Xz => -1.0,
            Facing::Xy | Facing::Yz | Facing::Tilted { .. } => 1.0,
        };
        let side = if self.reversed { -toward } else { toward };
        Plane::across(scaled(axis, self.offset), scaled(axis, side))
    }

    /// The section through the middle of a scene that opens it for a camera: what a clip takes away is on
    /// the side of the eye.
    pub fn through_middle(facing: Facing, scene: &Scene3dData, camera: &OrbitCamera) -> Self {
        let mut section = Self {
            facing,
            ..Self::default()
        };
        let axis = section.axis();
        section.offset = dot(middle(scene), axis);
        section.reversed = (section.plane()).is_ok_and(|p| is_seen_from_behind(&p, camera));
        section
    }

    /// Goes along with the handles of [`Self::plane`]: where they move and turn it, and back when the drag is
    /// cancelled. A level section goes to one of `heights` when that is near: those of [`layer_heights`] or any
    /// others that the host knows, in millimetres of the scene. Other sections do not snap to them.
    ///
    /// A commit changes nothing: the section is then where the last preview took it, or snapped.
    pub fn follow(&mut self, event: &PlaneEvent, heights: &[f64]) {
        let (plane, reach) = match event {
            PlaneEvent::Previewed { plane, reach } => (plane, Some(*reach)),
            PlaneEvent::Cancelled { plane } => (plane, None),
            PlaneEvent::Began | PlaneEvent::Committed { .. } => return,
        };
        let is_moved =
            (self.plane()).is_ok_and(|own| dot(own.normal(), plane.normal()) > 1.0 - 1e-12);
        let found = Self::of(plane);
        if !is_moved {
            *self = found;
            if let Facing::Tilted { tilt, turn } = &mut self.facing {
                (*tilt, *turn) = (rounded(*tilt, 1e9), rounded(*turn, 1e9));
            }
        }
        let at = dot(plane.origin(), self.axis());
        let near = (heights.iter())
            .filter(|_| is_moved && self.facing == Facing::Xy)
            .copied()
            .filter(|z| reach.is_some_and(|reach| (z - at).abs() <= reach))
            .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()));
        // A micrometre is less than anyone can see, and reads better. A turn keeps its place exactly, so
        // that a turn back ends where it began.
        let digits = if is_moved && reach.is_some() {
            1e3
        } else {
            1e9
        };
        self.offset = near.unwrap_or(rounded(at, digits));
    }

    /// Back through the origin and seen from its usual side.
    pub fn reset(&mut self) {
        self.offset = 0.0;
        self.reversed = false;
        if let Facing::Tilted { tilt, turn } = &mut self.facing {
            (*tilt, *turn) = (45.0, 0.0);
        }
    }
}

/// The middle of a scene, or the origin when nothing is in it.
fn middle(scene: &Scene3dData) -> V3 {
    let (low, high) = scene.bounds;
    if low[0] > high[0] {
        return [0.0; 3];
    }
    [0, 1, 2].map(|k| f64::midpoint(f64::from(low[k]), f64::from(high[k])))
}

fn is_seen_from_behind(plane: &Plane, camera: &OrbitCamera) -> bool {
    let (_, ahead) = camera.ray([0.0, 0.0], 1.0);
    dot(plane.normal(), ahead.map(f64::from)) > 0.0
}

/// A section by the numbers that a person types: across an axis of the scene, and turned from there by an
/// angle about each of the two other axes. It is plain data for a host to keep, and has the numbers that were
/// given, not others that mean the same plane.
///
/// ```
/// use ecad_scene::assembly::Axis;
/// use ecad_scene::section::AxisSection;
///
/// let mut section = AxisSection::across(Axis::Z);
/// section.offset = 2.0;
/// section.angles = [30.0, 0.0];
/// let normal = section.plane()?.normal();
/// assert!((normal[2] - 30_f64.to_radians().cos()).abs() < 1e-12);
/// # Ok::<(), ecad_field::FieldError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct AxisSection {
    /// The axis that it is square to while both angles are 0.
    pub axis: Axis,
    /// How far its direction is turned about each of [`Self::turns_about`], counter-clockwise in degrees. The
    /// turn about the second is made first, so that both axes stay where they are.
    #[cfg_attr(feature = "serde", serde(default))]
    pub angles: [f64; 2],
    /// How far it is from the origin along [`Self::direction`], in millimetres. Without a turn it is the
    /// coordinate on the axis.
    #[cfg_attr(feature = "serde", serde(default))]
    pub offset: f64,
    /// Whether what a clip takes away is on the side where the coordinate is less.
    #[cfg_attr(feature = "serde", serde(default))]
    pub reversed: bool,
}

impl AxisSection {
    /// The section across an axis through the origin.
    #[must_use]
    pub fn across(axis: Axis) -> Self {
        Self {
            axis,
            angles: [0.0; 2],
            offset: 0.0,
            reversed: false,
        }
    }

    /// The section through the middle of a scene that opens it for a camera, as
    /// [`SectionPlane::through_middle`].
    #[must_use]
    pub fn through_middle(axis: Axis, scene: &Scene3dData, camera: &OrbitCamera) -> Self {
        let mut section = Self::across(axis);
        section.center(scene);
        section.reversed = (section.plane()).is_ok_and(|p| is_seen_from_behind(&p, camera));
        section
    }

    /// The axes of the two angles.
    #[must_use]
    pub fn turns_about(&self) -> [Axis; 2] {
        [self.axis.next(), self.axis.next().next()]
    }

    /// The direction in which [`Self::offset`] grows.
    #[must_use]
    pub fn direction(&self) -> V3 {
        let [(sin, cos), (up, level)] = self.angles.map(|a| a.to_radians().sin_cos());
        let [first, second] = self.turns_about().map(Axis::direction);
        let parts = [
            scaled(self.axis.direction(), level * cos),
            scaled(first, up),
            scaled(second, -level * sin),
        ];
        parts.into_iter().fold([0.0; 3], add)
    }

    /// The plane, with its normal toward the side that a clip takes away.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when a number is not finite.
    pub fn plane(&self) -> Result<Plane, FieldError> {
        let direction = self.direction();
        let side = if self.reversed { -1.0 } else { 1.0 };
        Plane::across(scaled(direction, self.offset), scaled(direction, side))
    }

    /// Moves it to the middle of a scene.
    pub fn center(&mut self, scene: &Scene3dData) {
        self.offset = dot(middle(scene), self.direction());
    }

    /// Gives it other angles. The point of it that is nearest to the middle of the scene stays in it.
    pub fn turn(&mut self, angles: [f64; 2], scene: &Scene3dData) {
        let (center, before) = (middle(scene), self.direction());
        let away = dot(center, before) - self.offset;
        let stays = sub(center, scaled(before, away));
        self.angles = angles;
        self.offset = dot(stays, self.direction());
    }

    /// Takes the place of a plane. It keeps its axis and its side, and with them angles that go on from those it
    /// has.
    pub fn set_plane(&mut self, plane: &Plane) {
        self.take(plane);
    }

    /// As [`Self::set_plane`]. Whether it was turned.
    fn take(&mut self, plane: &Plane) -> bool {
        let side = if self.reversed { -1.0 } else { 1.0 };
        let direction = scaled(plane.normal(), side);
        let is_turned = dot(direction, self.direction()) <= 1.0 - 1e-12;
        if is_turned {
            let [first, second] = self.turns_about().map(Axis::direction);
            let [a, b, c] = [self.axis.direction(), first, second].map(|k| dot(direction, k));
            // Along the first axis itself, a turn about it changes nothing.
            if a.hypot(c) > 1e-9 {
                self.angles[0] = rounded((-c).atan2(a).to_degrees(), 1e9);
            }
            self.angles[1] = rounded(b.clamp(-1.0, 1.0).asin().to_degrees(), 1e9);
        }
        self.offset = rounded(dot(plane.origin(), self.direction()), 1e9);
        is_turned
    }

    /// Goes along with the handles of [`Self::plane`], as [`SectionPlane::follow`] without heights to snap to. A
    /// commit changes nothing.
    pub fn follow(&mut self, event: &PlaneEvent) {
        match event {
            PlaneEvent::Previewed { plane, .. } => {
                if !self.take(plane) {
                    self.offset = rounded(self.offset, 1e3);
                }
            }
            PlaneEvent::Cancelled { plane } => self.set_plane(plane),
            PlaneEvent::Began | PlaneEvent::Committed { .. } => {}
        }
    }
}

fn rounded(value: f64, digits: f64) -> f64 {
    (value * digits).round() / digits
}

/// What a [`LayerHeight`] is the height of.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeightOf {
    /// The middle of the board.
    Middle,
    /// The outer face of a copper layer, by its [`CpuMesh::layer_id`](crate::CpuMesh::layer_id), such as
    /// `top_copper` or `inner_copper_2`.
    Copper(Arc<str>),
}

impl std::fmt::Display for HeightOf {
    /// In English, such as `Top copper`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Middle => f.write_str("Middle"),
            Self::Copper(layer) => match &**layer {
                "top_copper" => f.write_str("Top copper"),
                "bottom_copper" => f.write_str("Bottom copper"),
                other => match other.strip_prefix("inner_copper_") {
                    Some(n) => write!(f, "Inner copper {n}"),
                    None => f.write_str(other),
                },
            },
        }
    }
}

/// A height of a board, for a level section to be put on.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LayerHeight {
    /// What is there.
    pub of: HeightOf,
    /// The instance of the board, 0 for the scene's own.
    pub instance: u32,
    /// The height in the scene, millimetres.
    pub z: f64,
}

impl std::fmt::Display for LayerHeight {
    /// In English, such as `Top copper` or, on a board that was added, `Top copper of instance 2`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.of.fmt(f)?;
        if self.instance != 0 {
            write!(f, " of instance {}", self.instance)?;
        }
        Ok(())
    }
}

/// The outer face of every copper layer and the middle of each board that lies level, where it is now, from
/// the top down. Layers that are filtered out are not among them.
pub fn layer_heights(scene: &Scene3dData) -> Vec<LayerHeight> {
    let copper = cut::copper_heights(scene).into_iter();
    let mut out: Vec<_> = copper
        .map(|(instance, layer, z)| LayerHeight {
            of: HeightOf::Copper(layer.into()),
            instance,
            z,
        })
        .collect();
    let boards = scene.meshes.iter().filter(|m| !m.is_model());
    let boards: BTreeSet<u32> = boards.map(|m| m.id.instance).collect();
    out.extend(boards.into_iter().filter_map(|instance| {
        let z = cut::level(&scene.instance_transform(instance), [0.0; 3])?;
        Some(LayerHeight {
            of: HeightOf::Middle,
            instance,
            z,
        })
    }));
    out.sort_by(|a, b| b.z.total_cmp(&a.z));
    out
}

/// What a plane leaves of a body, or of a part of it with one colour ([`cut_scene`]), in millimetres of
/// the plane.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SectionBody {
    /// The mesh that it is of: [`Scene3dData::mesh`] has its component, layer and colour. Of a body in
    /// several meshes it is the one with most of the outline.
    pub mesh: MeshId,
    /// Where the plane cuts the surface. Closed lines go around a solid body. A foil or a coating is one
    /// face in the scene, which leaves open lines.
    pub lines: Vec<CutLine>,
    /// The inside as triangles that do not overlap, for a foil or a coating as thick as the scene says it is.
    /// Empty for a surface that encloses nothing.
    pub faces: Vec<[[f64; 2]; 3]>,
}

/// Cuts everything in a scene with a plane, for a drawing of the section. What is to be left out is left out of
/// the scene ([`Scene3dData::filtered`]). What lies under others comes first: a laminate before the copper in
/// it, so painted in this order the right one is seen.
///
/// `keep_going` is asked between steps of a few milliseconds and ends the work with `false`; there is no
/// result then.
///
/// ```
/// use ecad_scene::Scene3dData;
/// use ecad_scene::section::{Facing, SectionPlane, cut_scene};
/// # use pcb_scene3d::{Material, mesh::Mesh};
/// # let block = Mesh::block("block", [0.0; 3], [20.0, 10.0, 4.0]);
/// # let scene = Scene3dData::from_meshes([(block, Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3))]);
///
/// let section = SectionPlane { facing: Facing::Xz, offset: 5.0, ..SectionPlane::default() };
/// for body in cut_scene(&scene, &section.plane()?, &|| true).unwrap_or_default() {
///     for line in &body.lines {
///         println!("{} {:?} {}", body.mesh, line.points, line.closed);
///     }
/// }
/// # Ok::<(), ecad_field::FieldError>(())
/// ```
pub fn cut_scene(
    scene: &Scene3dData,
    plane: &Plane,
    keep_going: &dyn Fn() -> bool,
) -> Option<Vec<SectionBody>> {
    let mut cutter = cut::Cutter::default();
    let bodies = loop {
        if !keep_going() {
            return None;
        }
        if let (bodies, true) = cutter.cut(scene, plane) {
            break bodies;
        }
    };
    let bodies = bodies.into_iter().filter_map(|(of, cut)| {
        let cap = cut.cap.iter();
        let triangles = cap.flat_map(|cap| {
            let corners = cap.indices.as_chunks::<3>().0.iter();
            corners.filter_map(|corners| cap.corners(*corners))
        });
        Some(SectionBody {
            mesh: scene.meshes.get(of)?.id,
            lines: cut.lines.clone(),
            faces: triangles.map(|t| t.map(|[u, v, _]| [u, v])).collect(),
        })
    });
    Some(bodies.collect())
}

#[cfg(test)]
mod tests {
    use pcb_scene3d::Material;
    use pcb_scene3d::mesh::Mesh;

    use super::*;

    fn at(facing: Facing, offset: f64, reversed: bool) -> Plane {
        let section = SectionPlane {
            facing,
            offset,
            reversed,
        };
        section.plane().unwrap()
    }

    #[test]
    fn each_section_is_seen_the_way_a_drawing_shows_it() {
        for (facing, u, v) in [
            (Facing::Xy, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            (Facing::Xz, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            (Facing::Yz, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ] {
            let plane = at(facing, 2.5, false);
            let near = |a: V3, b: V3| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-12);
            assert!(near(plane.u(), u) && near(plane.v(), v), "{plane:?}");
            let turned = at(facing, 2.5, true);
            assert!(near(turned.normal(), scaled(plane.normal(), -1.0)));
            assert!(turned.distance(plane.origin()).abs() < 1e-12, "same place");
            // A place in the plane stays as the plane moves.
            let p = plane.project([1.0, 2.0, 3.0]);
            let further = at(facing, -7.0, false).project([1.0, 2.0, 3.0]);
            assert!((p[0] - further[0]).abs() + (p[1] - further[1]).abs() < 1e-12);
        }
        let tilted = Facing::Tilted {
            tilt: 90.0,
            turn: 90.0,
        };
        assert!((at(tilted, 1.0, false).normal()[1] - 1.0).abs() < 1e-12);
        let nowhere = SectionPlane {
            offset: f64::NAN,
            ..SectionPlane::default()
        };
        assert_eq!(nowhere.plane(), Err(FieldError::Transform));
    }

    #[test]
    fn a_section_is_found_again_from_its_plane() {
        let tilted = |tilt, turn| Facing::Tilted { tilt, turn };
        for facing in [Facing::Xy, Facing::Xz, Facing::Yz, tilted(30.0, -75.0)] {
            for reversed in [false, true] {
                let plane = at(facing, -1.25, reversed);
                let found = SectionPlane::of(&plane);
                let again = found.plane().unwrap();
                assert!(dot(again.normal(), plane.normal()) > 1.0 - 1e-12);
                assert!(again.distance(plane.origin()).abs() < 1e-9, "{found:?}");
                if !matches!(facing, Facing::Tilted { .. }) {
                    assert_eq!((found.facing, found.reversed), (facing, reversed));
                    assert_eq!(found.offset, -1.25);
                }
            }
        }
    }

    #[test]
    fn a_dragged_section_snaps_to_layers_in_reach_and_only_when_level() {
        let heights = [0.79, 0.0, -0.79];
        let dragged = |section: SectionPlane, by: f64, reach: f64| {
            let plane = section.plane().unwrap();
            let mut section = section;
            // The normal may point the other way.
            let by = by * dot(plane.normal(), section.axis());
            let plane = plane.moved(by);
            section.follow(&PlaneEvent::Previewed { plane, reach }, &heights);
            section.offset
        };
        let level = SectionPlane {
            offset: 0.5,
            ..SectionPlane::default()
        };
        assert_eq!(dragged(level, 0.25, 0.1), 0.79);
        assert_eq!(dragged(level, 0.25, 0.01), 0.75);
        assert_eq!(dragged(level, -0.45, 0.1), 0.0);
        let turned = SectionPlane {
            reversed: true,
            ..level
        };
        assert_eq!(dragged(turned, 0.25, 0.1), 0.79);
        let upright = SectionPlane {
            facing: Facing::Xz,
            ..level
        };
        assert_eq!(dragged(upright, 0.25, 0.1), 0.75);
        // A drag that is cancelled ends where it began, also close to a layer, and a turn keeps its place.
        let near = SectionPlane {
            offset: 0.75,
            ..level
        };
        let plane = near.plane().unwrap();
        let mut section = level;
        section.follow(&PlaneEvent::Cancelled { plane }, &heights);
        assert_eq!(section.offset, 0.75);
        section.facing = Facing::Yz;
        let reach = 0.1;
        section.follow(&PlaneEvent::Previewed { plane, reach }, &heights);
        assert_eq!((section.facing, section.offset), (Facing::Xy, 0.75));
        let mut back = turned;
        back.reset();
        assert_eq!(back, SectionPlane::default());
    }

    /// PV-FIELD-26.9
    #[test]
    fn a_section_across_an_axis_keeps_the_numbers_that_were_typed() {
        let close = |a: V3, b: V3| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9);
        let turned = |v: V3, about: Axis, degrees: f64| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let (u, w) = (about.next().index(), about.next().next().index());
            let mut out = v;
            out[u] = v[u] * cos - v[w] * sin;
            out[w] = v[u] * sin + v[w] * cos;
            out
        };
        for axis in Axis::ALL {
            for reversed in [false, true] {
                let straight = AxisSection {
                    offset: 3.0,
                    reversed,
                    ..AxisSection::across(axis)
                };
                let side = if reversed { -1.0 } else { 1.0 };
                let normal = straight.plane().unwrap().normal();
                assert!(close(normal, scaled(axis.direction(), side)));
                for angles in [[30.0, 0.0], [0.0, -20.0], [-75.0, 50.0], [120.0, 10.0]] {
                    let section = AxisSection { angles, ..straight };
                    // First about the second axis, then about the first, both where they are.
                    let [first, second] = section.turns_about();
                    let way = turned(axis.direction(), second, angles[1]);
                    let way = turned(way, first, angles[0]);
                    assert!(close(section.direction(), way), "{axis:?} {angles:?}");
                    let plane = section.plane().unwrap();
                    let mut found = straight;
                    found.set_plane(&plane);
                    for (a, b) in found.angles.iter().zip(angles) {
                        assert!((a - b).abs() < 1e-6, "{found:?}");
                    }
                    assert!((found.offset - 3.0).abs() < 1e-9 && found.reversed == reversed);
                }
            }
        }
        // Numbers that say the same in another way stay as they were given.
        let mut steep = AxisSection::across(Axis::Z);
        steep.angles = [10.0, 120.0];
        let before = steep;
        steep.follow(&PlaneEvent::Previewed {
            plane: steep.plane().unwrap().moved(1.25),
            reach: 0.1,
        });
        assert_eq!((steep.angles, steep.offset), (before.angles, 1.25));
        // Square to the axis of the first angle that one means nothing, and stays.
        steep.angles = [25.0, 0.0];
        steep.set_plane(&Plane::across([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap());
        assert_eq!((steep.angles, steep.offset), ([25.0, 90.0], 1.0));
        steep.offset = f64::NAN;
        assert_eq!(steep.plane(), Err(FieldError::Transform));
    }

    /// PV-FIELD-26.9
    #[test]
    fn a_section_across_an_axis_turns_about_what_is_under_the_middle() {
        let block = Mesh::block("block", [0.0; 3], [20.0, 10.0, 4.0]);
        let metal = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
        let scene = Scene3dData::from_meshes([(block, metal)]);
        let camera = OrbitCamera::default();
        let mut section = AxisSection::through_middle(Axis::Z, &scene, &camera);
        assert_eq!(
            (section.offset, section.reversed),
            (2.0, false),
            "seen from above"
        );
        section.offset = 3.0;
        section.turn([30.0, 0.0], &scene);
        section.turn([30.0, 20.0], &scene);
        let plane = section.plane().unwrap();
        assert!(plane.distance([10.0, 5.0, 3.0]).abs() < 0.2, "{section:?}");
        section.turn([0.0, 0.0], &scene);
        section.center(&scene);
        assert_eq!(section.offset, 2.0);
        let empty = AxisSection::through_middle(Axis::X, &Scene3dData::default(), &camera);
        assert_eq!(empty.offset, 0.0);
    }
}
