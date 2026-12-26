//! The move that aligns one feature with another.

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};

use super::{AssemblyError, Pose, Shape, rotation};

/// Sine below which two directions count as parallel. Corners in single precision do not tell
/// better, and a part that already lies flat must not be turned by a millionth of a degree.
const PARALLEL: f64 = 2e-6;
/// Two scene axes are as square to a direction as each other when their cosines differ by less.
const TIE: f64 = 1e-6;
/// Millimetres that rounding leaves of a move, mostly that of the angles of a pose to their last digit.
const STILL: f64 = 1e-8;
/// Scenes are drawn in single precision, which ends a little above this many millimetres.
const FARTHEST: f64 = 1e30;

/// What is meant by aligning two shapes. [`Shape::relations`] tells which ones two shapes can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum Relation {
    /// The usual one for the two shapes: [`Self::Mate`] for two planes, [`Self::Collinear`] for two
    /// straight edges, [`Self::Concentric`] for two circles, [`Self::Coaxial`] with a cylinder and
    /// [`Self::Touch`] for an edge and a plane. Others have none.
    #[default]
    Auto,
    /// Two planes touch face to face, or lie flush when reversed. A circle counts as the flat face that
    /// it is the rim of.
    Mate,
    /// Two straight edges lie on one line.
    Collinear,
    /// Two circles or cylinders have one axis. The part keeps its place along it.
    Coaxial,
    /// Two circles have one axis and one middle.
    Concentric,
    /// A straight edge or a circle and a plane: the part moves along the normal of the plane until the
    /// two touch, and does not turn.
    Touch,
    /// A cylinder lies along a plane, outside of the body that the plane belongs to. The part turns until
    /// the axis runs along the plane.
    Tangent,
    /// The middles of two edges, straight or round, are one point. The part does not turn.
    Centers,
}

impl Relation {
    /// The relation that two shapes get by this: itself, or the usual one for [`Self::Auto`].
    ///
    /// # Errors
    /// - [`AssemblyError::Incompatible`] when the two cannot have it.
    /// - [`AssemblyError::Unsupported`] and [`AssemblyError::Ambiguous`] for shapes that say so.
    /// - [`AssemblyError::Range`] when a direction is 0 or not finite.
    pub fn between(self, source: &Shape, target: &Shape) -> Result<Self, AssemblyError> {
        datum(source)?;
        datum(target)?;
        let mut fitting = fitting(source, target).iter().copied();
        let found = match self {
            Self::Auto => fitting
                .next()
                .filter(|first| !matches!(first, Self::Tangent | Self::Centers)),
            _ => fitting.find(|r| *r == self),
        };
        found.ok_or(AssemblyError::Incompatible)
    }

    /// Whether [`Alignment::reversed`] makes a difference. For [`Self::Auto`] that depends on the shapes:
    /// ask what [`Self::between`] gives.
    #[must_use]
    pub fn uses_direction(self) -> bool {
        match self {
            Self::Auto | Self::Mate | Self::Collinear | Self::Coaxial | Self::Concentric => true,
            Self::Touch | Self::Tangent | Self::Centers => false,
        }
    }
}

/// How two features are aligned.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
#[non_exhaustive]
pub struct Alignment {
    /// What the two have in common afterwards.
    pub relation: Relation,
    /// Millimetres. With a face it is the gap along the normal of the target, or of the source when the
    /// target is an edge or a cylinder. Between two edges or axes it moves the part on, in the direction
    /// of the target.
    pub offset: f64,
    /// Turns the source the other way round: faces look the same way in place of touching, edges and
    /// axes run against each other. Where [`Relation::uses_direction`] says no it does nothing.
    pub reversed: bool,
}

impl Alignment {
    /// Without an offset, and not reversed.
    #[must_use]
    pub fn new(relation: Relation) -> Self {
        Self {
            relation,
            ..Self::default()
        }
    }

    /// With this offset, millimetres.
    #[must_use]
    pub fn with_offset(self, offset: f64) -> Self {
        Self { offset, ..self }
    }

    /// Reversed or not.
    #[must_use]
    pub fn with_reversed(self, reversed: bool) -> Self {
        Self { reversed, ..self }
    }
}

/// What of a shape is aligned: a point and a direction, square to a plane and along the others.
struct Datum {
    point: V3,
    along: V3,
}

fn datum(shape: &Shape) -> Result<Datum, AssemblyError> {
    let (point, along) = match *shape {
        Shape::Plane { point, normal } => (point, normal),
        Shape::Line { from, to } => (from, sub(to, from)),
        Shape::Circle { center, axis, .. } => (center, axis),
        Shape::Cylinder { point, axis, .. } => (point, axis),
        Shape::Freeform => return Err(AssemblyError::Unsupported),
        Shape::Ambiguous => return Err(AssemblyError::Ambiguous),
    };
    let is_finite = along.iter().all(|c| c.is_finite());
    let along = unit(along)
        .filter(|_| is_finite)
        .ok_or(AssemblyError::Range)?;
    Ok(Datum { point, along })
}

/// The relations that two kinds of shapes can have, the usual one first.
fn fitting(source: &Shape, target: &Shape) -> &'static [Relation] {
    use Relation::{Centers, Coaxial, Collinear, Concentric, Mate, Tangent, Touch};
    use Shape::{Circle, Cylinder, Line, Plane};
    match (source, target) {
        (Plane { .. }, Plane { .. }) => &[Mate],
        (Line { .. }, Line { .. }) => &[Collinear, Centers],
        (Circle { .. }, Circle { .. }) => &[Concentric, Coaxial, Centers],
        (Line { .. }, Circle { .. }) | (Circle { .. }, Line { .. }) => &[Centers],
        (Cylinder { .. }, Cylinder { .. } | Circle { .. }) | (Circle { .. }, Cylinder { .. }) => {
            &[Coaxial]
        }
        (Line { .. }, Plane { .. }) | (Plane { .. }, Line { .. }) => &[Touch],
        (Circle { .. }, Plane { .. }) | (Plane { .. }, Circle { .. }) => &[Touch, Mate],
        (Cylinder { .. }, Plane { .. }) | (Plane { .. }, Cylinder { .. }) => &[Tangent],
        (Line { .. }, Cylinder { .. })
        | (Cylinder { .. }, Line { .. })
        | (Shape::Freeform | Shape::Ambiguous, _)
        | (_, Shape::Freeform | Shape::Ambiguous) => &[],
    }
}

/// Whether anything can be aligned with a shape.
pub(super) fn usable(shape: &Shape) -> Result<(), AssemblyError> {
    datum(shape).map(|_| ())
}

/// The relations that two shapes can have, none when one of them cannot be used.
pub(super) fn relations(source: &Shape, target: &Shape) -> &'static [Relation] {
    if usable(source).and_then(|()| usable(target)).is_err() {
        return &[];
    }
    fitting(source, target)
}

/// The least of a straight edge or a rim along a direction. `None` for what is neither.
fn lowest(shape: &Shape, along: V3) -> Option<f64> {
    match *shape {
        Shape::Line { from, to } => Some(dot(from, along).min(dot(to, along))),
        Shape::Circle {
            center,
            axis,
            radius,
        } => {
            let tilt = length(cross(unit(axis)?, along));
            Some(dot(center, along) - radius * tilt)
        }
        Shape::Plane { .. } | Shape::Cylinder { .. } | Shape::Freeform | Shape::Ambiguous => None,
    }
}

/// The middle of an edge.
fn middle(shape: &Shape) -> Option<V3> {
    match *shape {
        Shape::Line { from, to } => Some(scaled(add(from, to), 0.5)),
        Shape::Circle { center, .. } => Some(center),
        Shape::Plane { .. } | Shape::Cylinder { .. } | Shape::Freeform | Shape::Ambiguous => None,
    }
}

/// The part of a direction that is square to another one, at length 1. When they agree, any would do:
/// then it is that of the axis of the scene most nearly square to them, the first one of several.
fn square_to(along: V3, other: V3) -> Option<V3> {
    let across = |v: V3| sub(v, scaled(other, dot(v, other)));
    let own = across(along);
    if length(own) > PARALLEL {
        return unit(own);
    }
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let off = axes.map(|axis: V3| dot(axis, other).abs());
    let least = off.into_iter().fold(f64::INFINITY, f64::min);
    let first = axes.into_iter().zip(off).find(|(_, o)| *o < least + TIE)?;
    unit(across(first.0))
}

/// The smallest turn that takes direction `from` to `to`, as an axis and an angle in degrees.
/// `None` when they agree. For a half turn, whose axis is not determined, it is the axis of the
/// scene that is most nearly square to them, X before Y before Z.
fn smallest_turn(from: V3, to: V3) -> Option<(V3, f64)> {
    let across = cross(from, to);
    let (sine, cosine) = (length(across), dot(from, to));
    if sine > PARALLEL {
        return Some((scaled(across, 1.0 / sine), sine.atan2(cosine).to_degrees()));
    }
    if cosine > 0.0 {
        return None;
    }
    Some((square_to(from, from)?, 180.0))
}

/// Which way the source runs once it is aligned.
fn facing(relation: Relation, source: &Datum, target: &Datum, reversed: bool) -> Option<V3> {
    let same = |is_same: bool| scaled(target.along, if is_same { 1.0 } else { -1.0 });
    match relation {
        Relation::Mate => Some(same(reversed)),
        // The nearer way round.
        Relation::Collinear | Relation::Coaxial | Relation::Concentric => {
            Some(same((dot(source.along, target.along) >= 0.0) != reversed))
        }
        Relation::Tangent => square_to(source.along, target.along),
        Relation::Auto | Relation::Touch | Relation::Centers => Some(source.along),
    }
}

/// Where a part at `pose` goes for its feature `source` to be aligned with `target`. Both are where
/// they are in the scene while the part is at `pose`.
///
/// What they have in common afterwards is the [`Relation`] of `how`. The radii of circles and cylinders
/// do not have to agree. An edge that is not parallel to a plane touches it with its nearest point,
/// outside of the body that the plane belongs to.
///
/// Where the relation needs a turn, it is the smallest one, about `pivot`. Then the part moves the
/// shortest way. So it keeps its place along a face, along an edge or along an axis, and its angle about
/// a normal or an axis, as far as the turn leaves them. Edges and axes have no direction of their own:
/// the nearer one is taken, or the other one when reversed. A part that is aligned already keeps exactly
/// the pose it has.
///
/// # Errors
/// - [`AssemblyError::Incompatible`] when the shapes cannot have the relation, [`Relation::between`].
/// - [`AssemblyError::Unsupported`] and [`AssemblyError::Ambiguous`] for shapes that say so.
/// - [`AssemblyError::Range`] when a number is not finite, a direction is 0 or the part would go farther
///   than a scene can show.
pub fn align(
    pose: &Pose,
    pivot: V3,
    source: &Shape,
    target: &Shape,
    how: Alignment,
) -> Result<Pose, AssemblyError> {
    if !(how.offset.is_finite() && pose.is_finite() && pivot.iter().all(|v| v.is_finite())) {
        return Err(AssemblyError::Range);
    }
    let relation = how.relation.between(source, target)?;
    let (from, to) = (datum(source)?, datum(target)?);
    let way = facing(relation, &from, &to, how.reversed).ok_or(AssemblyError::Range)?;
    let turn = smallest_turn(from.along, way).map(|(axis, angle)| rotation(axis, angle));
    let (turned, at) = turn.map_or((*pose, from.point), |turn| {
        let moved = add(pivot, turn.direction(sub(from.point, pivot)));
        (pose.turned_by(&turn, pivot), moved)
    });
    let gap = sub(to.point, at);
    let far = dot(gap, to.along);
    let on = scaled(to.along, how.offset);
    let is_on_target = matches!(target, Shape::Plane { .. });
    let step = match relation {
        Relation::Mate => scaled(to.along, far + how.offset),
        Relation::Collinear | Relation::Coaxial => add(sub(gap, scaled(to.along, far)), on),
        Relation::Concentric => add(gap, on),
        // With either of these the gap is on the outer side of the plane, whichever of the two has it.
        Relation::Touch if is_on_target => {
            let low = lowest(source, to.along).ok_or(AssemblyError::Incompatible)?;
            scaled(to.along, dot(to.point, to.along) - low + how.offset)
        }
        Relation::Touch => {
            let low = lowest(target, from.along).ok_or(AssemblyError::Incompatible)?;
            scaled(from.along, low - dot(from.point, from.along) - how.offset)
        }
        Relation::Tangent => match (*source, *target) {
            (Shape::Cylinder { radius, .. }, _) => scaled(to.along, far + radius + how.offset),
            (_, Shape::Cylinder { radius, .. }) => scaled(way, dot(gap, way) - radius - how.offset),
            _ => return Err(AssemblyError::Incompatible),
        },
        Relation::Centers => {
            let ends = middle(source).zip(middle(target));
            let (a, b) = ends.ok_or(AssemblyError::Incompatible)?;
            add(sub(b, a), on)
        }
        Relation::Auto => return Err(AssemblyError::Incompatible),
    };
    let step = step.map(|v| if v.abs() < STILL { 0.0 } else { v });
    let placed = Pose {
        position: add(turned.position, step),
        ..turned
    };
    let is_near = placed.position.iter().all(|v| v.abs() < FARTHEST);
    (is_near && placed.is_finite())
        .then_some(placed)
        .ok_or(AssemblyError::Range)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: V3 = [0.0, 0.0, 1.0];

    fn near(a: V3, b: V3) -> bool {
        length(sub(a, b)) < 1e-9
    }

    /// The feature after its part went from one pose to another.
    fn carried(shape: &Shape, from: &Pose, to: &Pose) -> Shape {
        let there = to.transform().unwrap();
        shape.placed(&there.after(&from.transform().unwrap().inverse()))
    }

    /// PV-ASM-6.1
    #[test]
    fn a_tilted_face_is_seated_with_a_gap_and_keeps_its_place_on_the_target() {
        let start = Pose {
            position: [7.0, -3.0, 20.0],
            rotation: [20.0, -35.0, 60.0],
        };
        let normal = start.transform().unwrap().direction([0.0, 0.0, -1.0]);
        let source = Shape::Plane {
            point: start.transform().unwrap().point([3.0, 1.0, -0.8]),
            normal,
        };
        let target = Shape::Plane {
            point: [100.0, 50.0, 4.0],
            normal: UP,
        };
        for (reversed, facing) in [(false, -1.0), (true, 1.0)] {
            let how = Alignment::default()
                .with_offset(0.25)
                .with_reversed(reversed);
            let placed = align(&start, start.position, &source, &target, how).unwrap();
            let Shape::Plane { point, normal } = carried(&source, &start, &placed) else {
                panic!("a plane stays one");
            };
            assert!((point[2] - 4.25).abs() < 1e-9, "{point:?}");
            assert!(near(normal, [0.0, 0.0, facing]), "{normal:?}");
            assert!((placed.position[0] - 7.0).abs() < 1e-12);
            assert!((placed.position[1] + 3.0).abs() < 1e-12);
        }
    }

    /// PV-ASM-6.3
    #[test]
    fn a_hole_goes_over_an_axis_and_keeps_its_height_and_its_seat() {
        let start = Pose {
            position: [10.0, 0.0, 8.0],
            rotation: [0.0, 0.0, 30.0],
        };
        let hole = Shape::Circle {
            center: [14.0, 3.0, 8.8],
            axis: UP,
            radius: 1.6,
        };
        let standoff = Shape::Cylinder {
            point: [-20.0, 5.0, 0.0],
            axis: [0.0, 0.0, -1.0],
            radius: 1.5,
        };
        let placed = align(
            &start,
            start.position,
            &hole,
            &standoff,
            Alignment::default(),
        )
        .unwrap();
        assert!(near(placed.position, [-24.0, 2.0, 8.0]), "{placed:?}");
        assert_eq!(placed.rotation, start.rotation);
        let how = Alignment::default().with_offset(2.0).with_reversed(true);
        let over = align(&start, start.position, &hole, &standoff, how).unwrap();
        let Shape::Circle { center, axis, .. } = carried(&hole, &start, &over) else {
            panic!("a circle stays one");
        };
        assert!((center[0] + 20.0).abs() < 1e-9 && (center[1] - 5.0).abs() < 1e-9);
        assert!(near(axis, [0.0, 0.0, -1.0]));
    }

    /// PV-ASM-6.7
    #[test]
    fn two_rims_get_one_axis_and_one_middle() {
        let start = Pose::at([10.0, 0.0, 8.0]);
        let hole = Shape::Circle {
            center: [14.0, 3.0, 7.2],
            axis: UP,
            radius: 1.6,
        };
        let post = Shape::Circle {
            center: [-20.0, 5.0, 3.0],
            axis: [0.0, 0.6, 0.8],
            radius: 3.0,
        };
        for (offset, reversed) in [(0.0, false), (0.5, false), (0.0, true), (0.5, true)] {
            let how = Alignment::default()
                .with_offset(offset)
                .with_reversed(reversed);
            let placed = align(&start, start.position, &hole, &post, how).unwrap();
            let Shape::Circle { center, axis, .. } = carried(&hole, &start, &placed) else {
                panic!("a circle stays one");
            };
            let there = add([-20.0, 5.0, 3.0], scaled([0.0, 0.6, 0.8], offset));
            assert!(near(center, there), "{center:?}");
            let sign = if reversed { -1.0 } else { 1.0 };
            assert!(near(axis, scaled([0.0, 0.6, 0.8], sign)), "{axis:?}");
        }
    }

    /// PV-ASM-6.2
    #[test]
    fn an_edge_lies_on_the_line_of_the_other_the_nearer_way_round() {
        let start = Pose::at([0.0, 0.0, 5.0]);
        let source = Shape::Line {
            from: [-10.0, 5.0, 5.0],
            to: [10.0, 5.0, 5.0],
        };
        let target = Shape::Line {
            from: [3.0, 0.0, 0.0],
            to: [3.0 - 8.0, 2.0, 0.0],
        };
        let along = unit([-8.0, 2.0, 0.0]).unwrap();
        for (reversed, sign) in [(false, -1.0), (true, 1.0)] {
            let how = Alignment::default().with_reversed(reversed);
            let placed = align(&start, start.position, &source, &target, how).unwrap();
            let Shape::Line { from, to } = carried(&source, &start, &placed) else {
                panic!("a line stays one");
            };
            assert!(near(unit(sub(to, from)).unwrap(), scaled(along, sign)));
            for p in [from, to] {
                let off = sub(p, [3.0, 0.0, 0.0]);
                assert!(near(off, scaled(along, dot(off, along))), "{p:?}");
            }
            let on = Alignment { offset: 4.0, ..how };
            let further = align(&start, start.position, &source, &target, on).unwrap();
            assert!(near(
                sub(further.position, placed.position),
                scaled(along, 4.0)
            ));
        }
    }

    /// PV-ASM-6.6
    #[test]
    fn an_edge_goes_to_a_face_and_the_part_does_not_turn() {
        let start = Pose {
            position: [7.0, -3.0, 20.0],
            rotation: [20.0, -35.0, 60.0],
        };
        let floor = Shape::Plane {
            point: [100.0, 50.0, 4.0],
            normal: UP,
        };
        let flat = Shape::Line {
            from: [0.0, 0.0, 18.0],
            to: [9.0, 2.0, 18.0],
        };
        let steep = Shape::Line {
            from: [0.0, 0.0, 25.0],
            to: [0.0, 0.0, 18.0],
        };
        let rim = Shape::Circle {
            center: [1.0, 2.0, 18.0],
            axis: [0.0, 0.0, -3.0],
            radius: 5.0,
        };
        // Its lowest point is 5 mm times the sine of 30 degrees under its centre.
        let tilted = Shape::Circle {
            center: [1.0, 2.0, 20.5],
            axis: [0.5, 0.0, 0.75_f64.sqrt()],
            radius: 5.0,
        };
        for edge in [flat, steep, rim, tilted] {
            for reversed in [false, true] {
                let how = Alignment::default()
                    .with_offset(0.5)
                    .with_reversed(reversed);
                let placed = align(&start, [9.0; 3], &edge, &floor, how).unwrap();
                assert_eq!(placed.rotation, start.rotation);
                assert!(
                    near(placed.position, [7.0, -3.0, 6.5]),
                    "{edge:?} {placed:?}"
                );
            }
        }
    }

    /// PV-ASM-6.6
    #[test]
    fn a_face_goes_to_an_edge_from_its_outer_side() {
        let start = Pose::at([0.0, 0.0, 30.0]);
        let under = Shape::Plane {
            point: [0.0, 0.0, 29.0],
            normal: [0.0, 0.0, -1.0],
        };
        let edge = Shape::Line {
            from: [5.0, 0.0, 3.0],
            to: [5.0, 9.0, 8.0],
        };
        let how = Alignment::default().with_offset(0.25);
        // The highest point of the edge is a quarter of a millimetre under the face.
        let placed = align(&start, start.position, &under, &edge, how).unwrap();
        assert!(near(placed.position, [0.0, 0.0, 9.25]), "{placed:?}");
        assert_eq!(placed.rotation, start.rotation);
    }

    /// PV-ASM-6.4
    #[test]
    fn what_does_not_go_together_is_refused_with_the_reason() {
        let plane = Shape::Plane {
            point: [0.0; 3],
            normal: UP,
        };
        let line = Shape::Line {
            from: [0.0; 3],
            to: UP,
        };
        let circle = Shape::Circle {
            center: [0.0; 3],
            axis: UP,
            radius: 1.0,
        };
        let pose = Pose::default();
        let refused = |a: &Shape, b: &Shape| {
            align(&pose, [0.0; 3], a, b, Alignment::default()).expect_err("refused")
        };
        let cylinder = Shape::Cylinder {
            point: [0.0; 3],
            axis: UP,
            radius: 1.0,
        };
        for (a, b) in [(line, circle), (cylinder, plane), (cylinder, line)] {
            assert_eq!(refused(&a, &b), AssemblyError::Incompatible);
            assert_eq!(refused(&b, &a), AssemblyError::Incompatible);
        }
        assert_eq!(
            refused(&plane, &Shape::Freeform),
            AssemblyError::Unsupported
        );
        assert_eq!(refused(&Shape::Ambiguous, &plane), AssemblyError::Ambiguous);
        let point = Shape::Line { from: UP, to: UP };
        assert_eq!(refused(&point, &line), AssemblyError::Range);
        let far = Alignment::default().with_offset(f64::INFINITY);
        let endless = align(&pose, [0.0; 3], &plane, &plane, far);
        assert_eq!(endless, Err(AssemblyError::Range));
    }

    /// PV-ASM-6.9
    #[cfg(feature = "serde")]
    #[test]
    fn options_that_were_saved_without_a_relation_are_read() {
        let old: Alignment = serde_json::from_str(r#"{"offset":0.5,"reversed":true}"#).unwrap();
        assert_eq!(
            old,
            Alignment::default().with_offset(0.5).with_reversed(true)
        );
        let how = Alignment::new(Relation::Tangent);
        let text = serde_json::to_string(&how).unwrap();
        assert!(text.contains(r#""relation":"tangent""#), "{text}");
        assert_eq!(serde_json::from_str::<Alignment>(&text).unwrap(), how);
    }
}
