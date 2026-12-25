//! The move that aligns one feature with another.

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};

use super::{AssemblyError, Pose, Shape, rotation};

/// Sine below which two directions count as parallel. Corners in single precision do not tell
/// better, and a part that already lies flat must not be turned by a millionth of a degree.
const PARALLEL: f64 = 2e-6;

/// How two features are aligned.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Alignment {
    /// Millimetres. With a face it is the gap along the normal of the target, or of the source when the
    /// target is an edge. Between two edges or axes it moves the part on, in the direction of the target.
    pub offset: f64,
    /// Turns the source the other way round: faces look the same way in place of touching, edges and
    /// axes run against each other. Between an edge and a face, where nothing turns, it does nothing.
    pub reversed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plane,
    Edge,
    Axis,
}

/// What of a shape is aligned: a point and a direction, square to a plane and along the others.
struct Datum {
    kind: Kind,
    point: V3,
    along: V3,
}

fn datum(shape: &Shape) -> Result<Datum, AssemblyError> {
    let (kind, point, along) = match *shape {
        Shape::Plane { point, normal } => (Kind::Plane, point, normal),
        Shape::Line { from, to } => (Kind::Edge, from, sub(to, from)),
        Shape::Circle { center, axis, .. } => (Kind::Axis, center, axis),
        Shape::Cylinder { point, axis, .. } => (Kind::Axis, point, axis),
        Shape::Freeform => return Err(AssemblyError::Unsupported),
        Shape::Ambiguous => return Err(AssemblyError::Ambiguous),
    };
    let is_finite = along.iter().all(|c| c.is_finite());
    let along = unit(along)
        .filter(|_| is_finite)
        .ok_or(AssemblyError::Range)?;
    Ok(Datum { kind, point, along })
}

/// How two shapes go together.
enum Pair {
    /// Of one kind: the part turns and moves.
    Alike(Datum, Datum),
    /// An edge or a rim and a face: the part moves by this along the normal of the face, without a
    /// turn, until they touch.
    Touching { normal: V3, travel: f64 },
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

fn pair(source: &Shape, target: &Shape) -> Result<Pair, AssemblyError> {
    let (from, to) = (datum(source)?, datum(target)?);
    if from.kind == to.kind {
        return Ok(Pair::Alike(from, to));
    }
    let above = |edge: &Shape, face: &Datum| {
        lowest(edge, face.along).map(|low| low - dot(face.point, face.along))
    };
    let touching = if to.kind == Kind::Plane {
        above(source, &to).map(|gap| (to.along, -gap))
    } else if from.kind == Kind::Plane {
        above(target, &from).map(|gap| (from.along, gap))
    } else {
        None
    };
    let (normal, travel) = touching.ok_or(AssemblyError::Incompatible)?;
    Ok(Pair::Touching { normal, travel })
}

/// The smallest turn that takes direction `from` to `to`, as an axis and an angle in degrees.
/// `None` when they agree. For a half turn, whose axis is not determined, it is the axis of the
/// scene that is most nearly square to them.
fn smallest_turn(from: V3, to: V3) -> Option<(V3, f64)> {
    let across = cross(from, to);
    let (sine, cosine) = (length(across), dot(from, to));
    if sine > PARALLEL {
        return Some((scaled(across, 1.0 / sine), sine.atan2(cosine).to_degrees()));
    }
    if cosine > 0.0 {
        return None;
    }
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let square = axes
        .into_iter()
        .min_by(|a, b| dot(*a, from).abs().total_cmp(&dot(*b, from).abs()))?;
    let flat = sub(square, scaled(from, dot(square, from)));
    Some((unit(flat)?, 180.0))
}

/// Whether the two can be aligned with each other.
pub(super) fn fits(source: &Shape, target: &Shape) -> Result<(), AssemblyError> {
    pair(source, target).map(|_| ())
}

/// Where a part at `pose` goes for its feature `source` to be aligned with `target`. Both are where
/// they are in the scene while the part is at `pose`.
///
/// - Two planes: the faces touch, or lie flush when reversed.
/// - Two straight edges: they lie on one line.
/// - Two circles: they have one axis and one middle, so that the rims touch or lie within each other.
/// - A cylinder and a cylinder or a circle: they have one axis. The radii do not count, here and above.
/// - A straight edge or a circle and a plane, either way round: the part moves along the normal of the
///   plane until the edge touches it, and does not turn. An edge that is not parallel to the plane
///   touches it with its nearest point, outside of the body that the plane belongs to.
///
/// Otherwise the part turns by the smallest angle that does it, about `pivot`, and then moves the shortest
/// way. So it keeps its place along a face, along an edge or along an axis, and its angle about a
/// normal or an axis, as far as the turn leaves them. Edges and axes have no direction of their own:
/// the nearer one is taken, or the other one when reversed.
///
/// # Errors
/// - [`AssemblyError::Incompatible`] for any other pairing.
/// - [`AssemblyError::Unsupported`] and [`AssemblyError::Ambiguous`] for shapes that say so.
/// - [`AssemblyError::Range`] when a number is not finite or a direction is 0.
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
    let finite = |pose: Pose| pose.is_finite().then_some(pose).ok_or(AssemblyError::Range);
    let are_rims = matches!(
        (source, target),
        (Shape::Circle { .. }, Shape::Circle { .. })
    );
    let (source, target) = match pair(source, target)? {
        Pair::Alike(source, target) => (source, target),
        Pair::Touching { normal, travel } => {
            // The gap is on the outer side of the face, whichever of the two has it.
            let is_on_target = matches!(target, Shape::Plane { .. });
            let gap = if is_on_target {
                how.offset
            } else {
                -how.offset
            };
            return finite(Pose {
                position: add(pose.position, scaled(normal, travel + gap)),
                ..*pose
            });
        }
    };
    let runs_along = match target.kind {
        Kind::Plane => how.reversed,
        // The nearer way round.
        Kind::Edge | Kind::Axis => (dot(source.along, target.along) >= 0.0) != how.reversed,
    };
    let to = scaled(target.along, if runs_along { 1.0 } else { -1.0 });
    let turn = smallest_turn(source.along, to).map(|(axis, angle)| rotation(axis, angle));
    let (turned, at) = turn.map_or((*pose, source.point), |turn| {
        let moved = add(pivot, turn.direction(sub(source.point, pivot)));
        (pose.turned_by(&turn, pivot), moved)
    });
    let gap = sub(target.point, at);
    let (line, far) = (target.along, dot(gap, target.along));
    let step = match target.kind {
        Kind::Plane => scaled(line, far + how.offset),
        // Their middles meet.
        Kind::Axis if are_rims => add(gap, scaled(line, how.offset)),
        Kind::Edge | Kind::Axis => add(sub(gap, scaled(line, far)), scaled(line, how.offset)),
    };
    finite(Pose {
        position: add(turned.position, step),
        ..turned
    })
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
            let how = Alignment {
                offset: 0.25,
                reversed,
            };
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
        let how = Alignment {
            offset: 2.0,
            reversed: true,
        };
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
        for offset in [0.0, 0.5] {
            let how = Alignment {
                offset,
                reversed: false,
            };
            let placed = align(&start, start.position, &hole, &post, how).unwrap();
            let Shape::Circle { center, axis, .. } = carried(&hole, &start, &placed) else {
                panic!("a circle stays one");
            };
            let there = add([-20.0, 5.0, 3.0], scaled([0.0, 0.6, 0.8], offset));
            assert!(near(center, there), "{center:?}");
            assert!(near(axis, [0.0, 0.6, 0.8]), "{axis:?}");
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
            let how = Alignment {
                offset: 0.0,
                reversed,
            };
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
                let how = Alignment {
                    offset: 0.5,
                    reversed,
                };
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
        let how = Alignment {
            offset: 0.25,
            reversed: false,
        };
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
        let far = Alignment {
            offset: f64::INFINITY,
            reversed: false,
        };
        let endless = align(&pose, [0.0; 3], &plane, &plane, far);
        assert_eq!(endless, Err(AssemblyError::Range));
    }
}
