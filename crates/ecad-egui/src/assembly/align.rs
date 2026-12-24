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
    /// Millimetres. Between two faces it is the gap along the normal of the target. Along an edge or
    /// an axis it moves the part on, in the direction of the target.
    pub offset: f64,
    /// Turns the source the other way round: faces look the same way in place of touching, edges and
    /// axes run against each other.
    pub reversed: bool,
}

/// What of a shape is aligned.
enum Datum {
    Plane { point: V3, normal: V3 },
    Edge { point: V3, along: V3 },
    Axis { point: V3, along: V3 },
}

fn datum(shape: &Shape) -> Result<Datum, AssemblyError> {
    let direction = |v: V3| {
        let finite = v.iter().all(|c| c.is_finite());
        unit(v).filter(|_| finite).ok_or(AssemblyError::Range)
    };
    Ok(match *shape {
        Shape::Plane { point, normal } => Datum::Plane {
            point,
            normal: direction(normal)?,
        },
        Shape::Line { from, to } => Datum::Edge {
            point: from,
            along: direction(sub(to, from))?,
        },
        Shape::Circle { center, axis, .. } => Datum::Axis {
            point: center,
            along: direction(axis)?,
        },
        Shape::Cylinder { point, axis, .. } => Datum::Axis {
            point,
            along: direction(axis)?,
        },
        Shape::Freeform => return Err(AssemblyError::Unsupported),
        Shape::Ambiguous => return Err(AssemblyError::Ambiguous),
    })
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
    match (datum(source)?, datum(target)?) {
        (Datum::Plane { .. }, Datum::Plane { .. })
        | (Datum::Edge { .. }, Datum::Edge { .. })
        | (Datum::Axis { .. }, Datum::Axis { .. }) => Ok(()),
        (Datum::Plane { .. } | Datum::Edge { .. } | Datum::Axis { .. }, _) => {
            Err(AssemblyError::Incompatible)
        }
    }
}

/// Where a part at `pose` goes for its feature `source` to be aligned with `target`. Both are where
/// they are in the scene while the part is at `pose`.
///
/// - Two planes: the faces touch, or lie flush when reversed.
/// - Two straight edges: they lie on one line.
/// - Two circles or cylinders, in any pairing: they have one axis. The radii do not count.
///
/// The part turns by the smallest angle that does it, about `pivot`, and then moves the shortest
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
    fits(source, target)?;
    let nearer = |from: V3, to: V3| {
        let runs_along = dot(from, to) >= 0.0;
        scaled(
            to,
            if runs_along == how.reversed {
                -1.0
            } else {
                1.0
            },
        )
    };
    let (at, on, from, to, normal) = match (datum(source)?, datum(target)?) {
        (
            Datum::Plane { point, normal },
            Datum::Plane {
                point: on,
                normal: facing,
            },
        ) => {
            let to = scaled(facing, if how.reversed { 1.0 } else { -1.0 });
            (point, on, normal, to, Some(facing))
        }
        (
            Datum::Edge { point, along } | Datum::Axis { point, along },
            Datum::Edge {
                point: on,
                along: line,
            }
            | Datum::Axis {
                point: on,
                along: line,
            },
        ) => (point, on, along, nearer(along, line), None),
        (Datum::Plane { .. } | Datum::Edge { .. } | Datum::Axis { .. }, _) => {
            return Err(AssemblyError::Incompatible);
        }
    };
    let turn = smallest_turn(from, to).map(|(axis, angle)| rotation(axis, angle));
    let (turned, at) = turn.map_or((*pose, at), |turn| {
        let moved = add(pivot, turn.direction(sub(at, pivot)));
        (pose.turned_by(&turn, pivot), moved)
    });
    let gap = sub(on, at);
    let step = if let Some(normal) = normal {
        scaled(normal, dot(gap, normal) + how.offset)
    } else {
        let line = match datum(target)? {
            Datum::Plane { normal, .. } => normal,
            Datum::Edge { along, .. } | Datum::Axis { along, .. } => along,
        };
        add(
            sub(gap, scaled(line, dot(gap, line))),
            scaled(line, how.offset),
        )
    };
    let placed = Pose {
        position: add(turned.position, step),
        ..turned
    };
    placed
        .is_finite()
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
        for (a, b) in [(plane, line), (line, circle), (circle, plane)] {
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
