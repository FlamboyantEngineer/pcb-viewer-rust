//! `assembly::align` against an independent check: for random shapes and poses the outcome is looked at by
//! where its points are, and not by the formulas that made it (`specs/ASSEMBLY.md`, PV-ASM-6).

use ecad_egui::assembly::{Alignment, AssemblyError, Pose, Relation, Shape, align};
use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};

/// Numbers that look random and are the same each time.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn within(&mut self, r: f64) -> f64 {
        (self.next() * 2.0 - 1.0) * r
    }

    fn point(&mut self, r: f64) -> V3 {
        [self.within(r), self.within(r), self.within(r)]
    }

    fn direction(&mut self) -> V3 {
        loop {
            let v = self.point(1.0);
            if length(v) > 0.1 && length(v) < 1.0 {
                return unit(v).unwrap();
            }
        }
    }

    fn shape(&mut self, kind: Kind, along: V3, range: f64) -> Shape {
        let at = self.point(range);
        let radius = 0.1 + self.next() * 20.0;
        match kind {
            Kind::Plane => Shape::Plane {
                point: at,
                normal: along,
            },
            Kind::Line => Shape::Line {
                from: at,
                to: add(at, scaled(along, 0.01 + self.next() * 50.0)),
            },
            Kind::Circle => Shape::Circle {
                center: at,
                axis: along,
                radius,
            },
            Kind::Cylinder => Shape::Cylinder {
                point: at,
                axis: along,
                radius,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plane,
    Line,
    Circle,
    Cylinder,
}

const KINDS: [Kind; 4] = [Kind::Plane, Kind::Line, Kind::Circle, Kind::Cylinder];
const RELATIONS: [Relation; 8] = [
    Relation::Auto,
    Relation::Mate,
    Relation::Collinear,
    Relation::Coaxial,
    Relation::Concentric,
    Relation::Touch,
    Relation::Tangent,
    Relation::Centers,
];

/// What the specification says of a pair, whichever of the two moves.
fn expected(asked: Relation, a: Kind, b: Kind) -> Option<Relation> {
    use Kind::{Circle, Cylinder, Line, Plane};
    let pair = |x: Kind, y: Kind| (a, b) == (x, y) || (b, a) == (x, y);
    let is_axis = |k: Kind| k == Circle || k == Cylinder;
    let usual = if pair(Plane, Plane) {
        Some(Relation::Mate)
    } else if pair(Line, Line) {
        Some(Relation::Collinear)
    } else if pair(Circle, Circle) {
        Some(Relation::Concentric)
    } else if is_axis(a) && is_axis(b) {
        Some(Relation::Coaxial)
    } else if pair(Line, Plane) || pair(Circle, Plane) {
        Some(Relation::Touch)
    } else {
        None
    };
    let can = match asked {
        Relation::Auto => return usual,
        Relation::Mate => pair(Circle, Plane),
        Relation::Coaxial => pair(Circle, Circle),
        Relation::Tangent => pair(Cylinder, Plane),
        Relation::Centers => pair(Line, Line) || pair(Circle, Circle) || pair(Line, Circle),
        _ => false,
    };
    (can || usual == Some(asked)).then_some(asked)
}

fn carried(shape: &Shape, from: &Pose, to: &Pose) -> Shape {
    let there = to.transform().unwrap();
    shape.placed(&there.after(&from.transform().unwrap().inverse()))
}

fn along(shape: &Shape) -> V3 {
    match *shape {
        Shape::Plane { normal, .. } => normal,
        Shape::Line { from, to } => unit(sub(to, from)).unwrap(),
        Shape::Circle { axis, .. } | Shape::Cylinder { axis, .. } => axis,
        _ => panic!("{shape:?} has no direction"),
    }
}

fn point(shape: &Shape) -> V3 {
    match *shape {
        Shape::Plane { point, .. } | Shape::Cylinder { point, .. } => point,
        Shape::Line { from, .. } => from,
        Shape::Circle { center, .. } => center,
        _ => panic!("{shape:?} has no place"),
    }
}

fn middle(shape: &Shape) -> V3 {
    match *shape {
        Shape::Line { from, to } => scaled(add(from, to), 0.5),
        _ => point(shape),
    }
}

/// A point of an edge or a wall, for a number from 0 to 1. A wall is looked at beside its point only.
fn on(shape: &Shape, t: f64) -> V3 {
    match *shape {
        Shape::Line { from, to } => add(from, scaled(sub(to, from), t)),
        Shape::Circle {
            center,
            axis,
            radius,
        }
        | Shape::Cylinder {
            point: center,
            axis,
            radius,
        } => {
            let least = (0..3).min_by(|a, b| axis[*a].abs().total_cmp(&axis[*b].abs()));
            let mut other = [0.0; 3];
            other[least.unwrap()] = 1.0;
            let u = unit(cross(axis, other)).unwrap();
            let v = cross(axis, u);
            let (s, c) = (t * std::f64::consts::TAU).sin_cos();
            add(center, add(scaled(u, radius * c), scaled(v, radius * s)))
        }
        _ => panic!("{shape:?} is no edge"),
    }
}

/// The least height of an edge or a wall over a plane, by looking at many of its points and then nearer
/// and nearer around the lowest one.
fn sampled(edge: &Shape, plane: &Shape) -> f64 {
    let height = |t: f64| dot(sub(on(edge, t), point(plane)), along(plane));
    let is_open = matches!(edge, Shape::Line { .. });
    let (mut best, mut step) = (0.0, 1.0 / 90.0);
    for i in 0..=90 {
        let t = f64::from(i) * step;
        if height(t) < height(best) {
            best = t;
        }
    }
    while step > 1e-9 {
        step /= 2.0;
        for t in [best - step, best + step] {
            let t = if is_open { t.clamp(0.0, 1.0) } else { t };
            if height(t) < height(best) {
                best = t;
            }
        }
    }
    height(best)
}

/// The angle between two directions.
fn between(a: V3, b: V3) -> f64 {
    length(cross(a, b)).atan2(dot(a, b))
}

/// By how much a pose is turned against another one.
fn turned(a: &Pose, b: &Pose) -> f64 {
    let turn = b
        .transform()
        .unwrap()
        .after(&a.transform().unwrap().inverse());
    let m = turn.matrix();
    let sines = [m[6] - m[9], m[8] - m[2], m[1] - m[4]];
    (length(sines) / 2.0).atan2((m[0] + m[5] + m[10] - 1.0) / 2.0)
}

/// PV-ASM-6.1 to 6.9: every pair and relation, with directions that agree, nearly agree, are opposite and
/// are any, near the origin and far from it.
#[test]
fn every_relation_holds_with_the_least_turn_and_the_shortest_move() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut solved = 0;
    for i in 0..19_200 {
        let (a, b) = (KINDS[i % 4], KINDS[i / 4 % 4]);
        let range = [10.0, 300.0, 1e5][i / 16 % 3];
        let to = rng.direction();
        let from = match i / 48 % 5 {
            0 => to,
            1 => scaled(to, -1.0),
            2 => unit(add(to, rng.point(1e-7))).unwrap(),
            3 => unit(add(scaled(to, -1.0), rng.point(1e-5))).unwrap(),
            _ => rng.direction(),
        };
        let asked = RELATIONS[i / 240 % 8];
        let (source, target) = (rng.shape(a, from, range), rng.shape(b, to, range));
        let start = Pose {
            position: rng.point(range),
            rotation: rng.point(360.0),
        };
        let pivot = rng.point(range);
        let how = Alignment::new(asked)
            .with_offset(rng.within(5.0))
            .with_reversed(rng.next() > 0.5);
        let placed = align(&start, pivot, &source, &target, how);

        let wanted = expected(asked, a, b);
        let relation = asked.between(&source, &target);
        assert_eq!(relation, wanted.ok_or(AssemblyError::Incompatible));
        if asked != Relation::Auto {
            let listed = source.relations(&target).contains(&asked);
            assert_eq!(listed, wanted.is_some(), "{asked:?} {a:?} {b:?}");
        }
        let Some(relation) = wanted else {
            assert_eq!(placed, Err(AssemblyError::Incompatible));
            continue;
        };
        let placed = placed.unwrap();
        solved += 1;

        let there = carried(&source, &start, &placed);
        let near = range * 3e-9 + 1e-7;
        // A turn below two millionths is left out on purpose.
        let slack = 2.1e-6;
        let told = format!("{relation:?} {how:?}\n{source:?}\n{target:?}\n{there:?}");

        let nearer = if dot(from, to) >= 0.0 {
            to
        } else {
            scaled(to, -1.0)
        };
        let reversed = |v: V3| if how.reversed { scaled(v, -1.0) } else { v };
        let way = match relation {
            Relation::Mate => reversed(scaled(to, -1.0)),
            Relation::Collinear | Relation::Coaxial | Relation::Concentric => reversed(nearer),
            // Neither of these takes the direction, and only the first turns.
            Relation::Tangent => along(&there),
            _ => from,
        };
        assert!(length(sub(along(&there), way)) < slack, "{told}");
        let least = if relation == Relation::Tangent {
            let off = dot(along(&there), to).abs();
            assert!(off < slack, "it lies along the plane: {told}");
            dot(from, to).abs().min(1.0).asin()
        } else {
            between(from, way)
        };
        let turn = turned(&start, &placed);
        assert!((turn - least).abs() < 3e-6, "{turn} is not {least}: {told}");
        if matches!(relation, Relation::Touch | Relation::Centers) {
            assert_eq!(placed.rotation, start.rotation);
        }

        // Where the pivot went is how far the part moved beside its turn.
        let beside = Shape::Line {
            from: pivot,
            to: add(pivot, [1.0, 0.0, 0.0]),
        };
        let moved = sub(point(&carried(&beside, &start, &placed)), pivot);
        let off = sub(point(&there), point(&target));
        match relation {
            Relation::Mate => {
                assert!((dot(off, to) - how.offset).abs() < near, "{told}");
                assert!(length(cross(moved, to)) < near, "{told}");
            }
            Relation::Collinear | Relation::Coaxial => {
                assert!(length(cross(off, to)) < near, "{told}");
                assert!((dot(moved, to) - how.offset).abs() < near, "{told}");
            }
            Relation::Concentric | Relation::Centers => {
                let apart = sub(middle(&there), middle(&target));
                let on = scaled(to, how.offset);
                assert!(length(sub(apart, on)) < near, "{told}");
            }
            _ => {
                let (gap, normal) = if b == Kind::Plane {
                    (sampled(&there, &target), to)
                } else {
                    (sampled(&target, &there), along(&there))
                };
                // A wall that is a little off the plane reaches it a little farther along.
                assert!((gap - how.offset).abs() < near + 20.0 * slack, "{told}");
                assert!(length(cross(moved, normal)) < near, "{told}");
            }
        }
    }
    assert!(solved > 4000, "{solved}");
}

/// PV-ASM-6.5
#[test]
fn a_half_turn_goes_about_x_whatever_is_left_of_an_angle() {
    let up = Shape::Plane {
        point: [0.0; 3],
        normal: [0.0, 0.0, 1.0],
    };
    for rotation in [
        [0.0; 3],
        [1e-9, 0.0, 0.0],
        [0.0, 1e-9, 0.0],
        [0.0, -1e-9, 0.0],
    ] {
        let start = Pose {
            position: [0.0; 3],
            rotation,
        };
        let normal = start.transform().unwrap().direction([0.0, 0.0, 1.0]);
        let source = Shape::Plane {
            point: [0.0; 3],
            normal,
        };
        let placed = align(&start, [0.0; 3], &source, &up, Alignment::default()).unwrap();
        let x = placed.transform().unwrap().direction([1.0, 0.0, 0.0]);
        assert!(x[0] > 0.999, "{x:?} after a rest of {rotation:?}");
    }
}

/// PV-ASM-6.5
#[test]
fn what_is_aligned_already_keeps_its_pose_to_the_last_digit() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for i in 0..2000 {
        let (a, b) = (KINDS[i % 4], KINDS[i / 4 % 4]);
        let (from, to) = (rng.direction(), rng.direction());
        let (source, target) = (rng.shape(a, from, 100.0), rng.shape(b, to, 100.0));
        for relation in source.relations(&target) {
            let start = Pose {
                position: rng.point(100.0),
                rotation: rng.point(180.0),
            };
            // Along a line or an axis the offset moves the part on from where it is, each time.
            let moves_on = matches!(relation, Relation::Collinear | Relation::Coaxial);
            let offset = if moves_on { 0.0 } else { rng.within(2.0) };
            let how = Alignment::new(*relation).with_offset(offset);
            let first = align(&start, start.position, &source, &target, how).unwrap();
            let there = carried(&source, &start, &first);
            let again = align(&first, first.position, &there, &target, how).unwrap();
            assert_eq!(again, first, "{relation:?} {source:?} {target:?}");
        }
    }
}

/// PV-ASM-6.4
#[test]
fn a_part_does_not_go_farther_than_a_scene_can_show() {
    let floor = Shape::Plane {
        point: [0.0; 3],
        normal: [0.0, 0.0, 1.0],
    };
    let under = Shape::Plane {
        point: [0.0; 3],
        normal: [0.0, 0.0, -1.0],
    };
    let with = |offset: f64| {
        let how = Alignment::default().with_offset(offset);
        align(&Pose::default(), [0.0; 3], &under, &floor, how)
    };
    assert_eq!(with(1e6), Ok(Pose::at([0.0, 0.0, 1e6])));
    assert_eq!(with(1e39), Err(AssemblyError::Range));
}
