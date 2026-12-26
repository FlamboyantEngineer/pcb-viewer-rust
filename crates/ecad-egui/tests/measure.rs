//! Measuring (`specs/MEASURE.md`): values against the dimensions the bodies were made with, by calls
//! and with the pointer.

mod fixture;

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::sync::Arc;

use ecad_egui::assembly::{
    Feature, FeatureId, FeatureKind, LengthUnit, Pose, Shape, SuppliedFeature,
};
use ecad_egui::measure::{
    Anchor, BodyId, BodyPart, Direction, MeasureError, MeasureEvent, MeasurePrompt, Measurement,
    Method, PickFilter, Quantity, Query, RoundKind, RoundLength, Spot, Subject,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dEvents, Scene3dView, SceneLayer};
use ecad_egui::{MeshId, Projection};
use ecad_field::Transform;
use ecad_field::geometry::{V3, cross, dot, length, sub};
use ecad_model::Board;
use egui::{Event, Key, Modifiers, Pos2, vec2};
use fixture::Harness;
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::math::{mul, rotate_x, rotate_y, rotate_z, translate};
use pcb_scene3d::mesh::{Mesh, circle};
use pcb_scene3d::{Material, Scene};

const LEFT: u32 = 1;
const RIGHT: u32 = 2;
const PLATE: u32 = 3;
const TIPPED: u32 = 4;
const BALL: u32 = 5;
/// The size of the plate, the radius of its hole and where that is from its middle.
const SIZE: V3 = [30.0, 20.0, 3.0];
const HOLE: f64 = 1.6;
const HOLE_AT: [f64; 2] = [8.0, 4.0];
/// How far the corner of the tipped block is above the left one.
const OBLIQUE: f64 = 0.7;

fn solid(mesh: Mesh) -> Scene3dData {
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
    let scene = Scene {
        materials: vec![metal],
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels)
}

fn rectangle(x: f64, y: f64) -> Vec<[f64; 2]> {
    let (x, y) = (x / 2.0, y / 2.0);
    vec![[-x, -y], [x, -y], [x, y], [-x, y]]
}

/// A block of 10 mm on each side around its origin.
fn block() -> Scene3dData {
    let mut mesh = Mesh::new("block", 0);
    mesh.prism(&[rectangle(10.0, 10.0)], -5.0, 5.0);
    solid(mesh)
}

/// A plate whose underside is at 0, with one hole.
fn plate() -> Scene3dData {
    let mut mesh = Mesh::new("plate", 0);
    let hole = circle(HOLE_AT, HOLE, 64);
    mesh.prism(&[rectangle(SIZE[0], SIZE[1]), hole], 0.0, SIZE[2]);
    solid(mesh)
}

/// A ball of 4 mm radius: triangles only, and no face of it is of a known kind.
fn ball() -> Scene3dData {
    let mut mesh = Mesh::new("ball", 0);
    let at = |i: u32, k: u32| {
        let (a, b) = (
            PI * f64::from(i) / 24.0,
            2.0 * PI * f64::from(k % 48) / 48.0,
        );
        [
            4.0 * a.sin() * b.cos(),
            4.0 * a.sin() * b.sin(),
            4.0 * a.cos(),
        ]
    };
    for i in 0..24 {
        for k in 0..48 {
            let [a, b, c, d] = [at(i, k), at(i + 1, k), at(i + 1, k + 1), at(i, k + 1)];
            if i < 23 {
                mesh.triangle(a, b, c);
            }
            if i > 0 {
                mesh.triangle(a, c, d);
            }
        }
    }
    solid(mesh)
}

fn at(position: V3) -> Transform {
    Pose::at(position).transform().unwrap()
}

/// Two blocks 10 mm apart, a third one that looks down on the left one with a corner, a plate and a
/// ball.
fn bench() -> Scene3dData {
    let mut scene = Scene3dData::default();
    let one = block();
    // A corner of the block straight down, 5 √3 below its middle.
    let tip = mul(
        &rotate_y((1.0 / 3f64.sqrt()).acos().to_degrees()),
        &rotate_z(45.0),
    );
    let up = translate(-19.0, 1.0, 5.0 + 5.0 * 3f64.sqrt() + OBLIQUE);
    let tipped = Transform::new(mul(&up, &tip)).unwrap();
    let parts = [
        (&one, at([-20.0, 0.0, 0.0]), LEFT),
        (&one, at([0.0, 0.0, 0.0]), RIGHT),
        (&plate(), at([30.0, 0.0, 0.0]), PLATE),
        (&one, tipped, TIPPED),
        (&ball(), at([0.0, 25.0, 0.0]), BALL),
    ];
    for (part, place, instance) in parts {
        scene.append(part, &place, instance, 0).unwrap();
    }
    scene
}

struct Shown {
    harness: Harness,
    view: Scene3dView,
}

impl Shown {
    fn new(scene: Scene3dData) -> Self {
        let mut shown = Self {
            harness: Harness::new(),
            view: Scene3dView::new(Arc::new(scene)),
        };
        shown.frame();
        shown
    }

    /// In Measure mode, for a quantity.
    fn measuring(quantity: Quantity) -> Self {
        let mut shown = Self::new(bench());
        shown.view.set_measuring(true);
        shown.view.measure.quantity = quantity;
        shown.frame();
        shown
    }

    fn frame(&mut self) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        let view = &mut self.view;
        (self.harness).frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    fn seen(&self, p: V3) -> Pos2 {
        self.view.project(p.map(|v| v as f32)).unwrap()
    }

    fn hover(&mut self, p: V3) -> Scene3dEvents {
        let at = self.seen(p);
        self.harness.hover(at.x, at.y);
        self.frame()
    }

    fn click(&mut self, p: V3) -> Scene3dEvents {
        let at = self.seen(p);
        self.hover(p);
        // Long enough after the click before that the two are no double click.
        for _ in 0..40 {
            self.frame();
        }
        self.harness.primary(at.x, at.y, true);
        self.frame();
        self.harness.primary(at.x, at.y, false);
        self.frame()
    }

    fn key(&mut self, key: Key) -> Scene3dEvents {
        for pressed in [true, false] {
            self.harness.event(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        self.frame()
    }

    /// The only feature of an instance that fits.
    fn feature(&mut self, instance: u32, fits: impl Fn(&Feature) -> bool) -> FeatureId {
        let all = self.view.features(instance).unwrap();
        let found: Vec<_> = all.into_iter().filter(fits).collect();
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].id
    }

    fn face(&mut self, instance: u32, way: V3) -> FeatureId {
        self.feature(
            instance,
            |f| matches!(f.shape, Shape::Plane { normal, .. } if length(sub(normal, way)) < 1e-4),
        )
    }

    fn body(&self, instance: u32) -> Subject {
        Subject::Body(BodyId::instance(self.view.data(), instance).unwrap())
    }

    fn point(&self, instance: u32, at: V3) -> Subject {
        Subject::Point(Anchor::new(self.view.data(), instance, at).unwrap())
    }

    fn measure<const N: usize>(
        &mut self,
        quantity: Quantity,
        subjects: [Subject; N],
    ) -> Result<Measurement, MeasureError> {
        self.view.measure_now(&Query::new(quantity, subjects))
    }

    fn rim(&mut self) -> FeatureId {
        self.feature(
            PLATE,
            |f| matches!(f.shape, Shape::Circle { center, .. } if center[2] > 1.0),
        )
    }

    fn wall(&mut self) -> FeatureId {
        self.feature(PLATE, |f| matches!(f.shape, Shape::Cylinder { .. }))
    }
}

/// The value is right, and within what it says of itself.
fn is(m: &Measurement, value: f64, most: f64) {
    let off = (m.value - value).abs();
    assert!(off <= m.tolerance, "{} is not {value}: {m:?}", m.value);
    assert!(m.tolerance <= most, "± {} of {value}", m.tolerance);
}

fn round_is(m: &RoundLength, value: f64, most: f64) {
    let off = (m.value - value).abs();
    assert!(off <= m.tolerance, "{} is not {value}: {m:?}", m.value);
    assert!(m.tolerance <= most, "± {} of {value}", m.tolerance);
}

fn measured(events: &Scene3dEvents) -> Option<&Measurement> {
    events.measure.iter().find_map(|e| match e {
        MeasureEvent::Measured { measurement, .. } => Some(measurement),
        _ => None,
    })
}

const BOTH: [Projection; 2] = [Projection::Perspective, Projection::Parallel];

/// PV-MEAS-2.1, PV-MEAS-3.1
#[test]
fn the_gap_of_two_blocks_is_ten_millimetres_by_every_way() {
    let mut shown = Shown::new(bench());
    let (one, two) = (
        shown.face(LEFT, [1.0, 0.0, 0.0]),
        shown.face(RIGHT, [-1.0, 0.0, 0.0]),
    );
    let faces = [Subject::Feature(one), Subject::Feature(two)];
    let gap = shown.measure(Quantity::Clearance, faces).unwrap();
    is(&gap, 10.0, 1e-4);
    assert_eq!(gap.method, Method::Triangles);
    assert_eq!(gap.text(LengthUnit::Mm), "≈ 10 mm");
    let [a, b] = gap.witnesses()[..] else {
        panic!("{gap:?}");
    };
    assert!((a[0] + 15.0).abs() < 1e-4 && (b[0] + 5.0).abs() < 1e-4);
    let along = shown.measure(Quantity::Along(Direction::X), faces).unwrap();
    is(&along, 10.0, 1e-4);
    let normal = Quantity::Along(Direction::Feature(one));
    is(&shown.measure(normal, faces).unwrap(), 10.0, 1e-4);
    let bodies = [shown.body(LEFT), shown.body(RIGHT)];
    is(
        &shown.measure(Quantity::Clearance, bodies).unwrap(),
        10.0,
        1e-4,
    );

    // Beside each other the points are farther than the faces.
    let points = [
        shown.point(LEFT, [-15.0, 0.0, 0.0]),
        shown.point(RIGHT, [-5.0, 3.0, -4.0]),
    ];
    let direct = shown.measure(Quantity::Distance, points).unwrap();
    is(&direct, 125f64.sqrt(), 1e-8);
    assert!(direct.is_exact());
    let parts = direct.components().unwrap();
    assert!(length(sub(parts, [10.0, 3.0, -4.0])) < 1e-9);
    is(
        &shown
            .measure(Quantity::Along(Direction::X), points)
            .unwrap(),
        10.0,
        1e-8,
    );
    is(
        &shown
            .measure(Quantity::Along(Direction::Z), points)
            .unwrap(),
        4.0,
        1e-8,
    );
}

/// PV-MEAS-3.1
#[test]
fn an_oblique_clearance_is_that_of_the_solids_and_not_of_their_boxes() {
    let mut shown = Shown::new(bench());
    let bodies = [shown.body(LEFT), shown.body(TIPPED)];
    let gap = shown.measure(Quantity::Clearance, bodies).unwrap();
    is(&gap, OBLIQUE, 1e-4);
    assert!(length(sub(gap.witnesses()[0], [-19.0, 1.0, 5.0])) < 1e-4);

    // Two ridges across each other.
    let mut scene = Scene3dData::default();
    let one = block();
    let ridge = Transform::new(rotate_x(45.0)).unwrap();
    let height = 10.0 * 2f64.sqrt() + 0.3;
    let over = mul(&translate(1.0, 2.0, height), &rotate_y(45.0));
    scene.append(&one, &ridge, 1, 0).unwrap();
    scene
        .append(&one, &Transform::new(over).unwrap(), 2, 0)
        .unwrap();
    let mut shown = Shown::new(scene);
    let bodies = [shown.body(1), shown.body(2)];
    is(
        &shown.measure(Quantity::Clearance, bodies).unwrap(),
        0.3,
        1e-4,
    );
}

/// PV-MEAS-3.2
#[test]
fn bodies_that_touch_or_cross_have_no_clearance() {
    let mut shown = Shown::new(bench());
    for x in [-10.0, -12.0] {
        shown
            .view
            .set_instance_pose(RIGHT, Pose::at([x, 0.0, 0.0]))
            .unwrap();
        let bodies = [shown.body(LEFT), shown.body(RIGHT)];
        let gap = shown.measure(Quantity::Clearance, bodies).unwrap();
        is(&gap, 0.0, 1e-4);
        assert!(gap.is_touching());
    }
}

/// PV-MEAS-2.5, PV-MEAS-4.1, PV-MEAS-4.2
#[test]
fn a_hole_is_as_wide_as_it_was_drilled_and_says_that_it_was_fitted() {
    let mut shown = Shown::new(bench());
    for id in [shown.rim(), shown.wall()] {
        let hole = shown
            .measure(Quantity::Radius, [Subject::Feature(id)])
            .unwrap();
        is(&hole, HOLE, 1e-4);
        assert!((hole.diameter().unwrap() - 3.2).abs() < 1e-4);
        assert_eq!(hole.method, Method::Fitted);
        assert_eq!(hole.text(LengthUnit::Mm), "≈ Ø 3.2 mm");
        let [center, rim] = hole.witnesses()[..] else {
            panic!("{hole:?}");
        };
        assert!((length(sub(rim, center)) - HOLE).abs() < 1e-4);
        assert!((center[0] - 38.0).abs() < 1e-4 && (center[1] - 4.0).abs() < 1e-4);
    }
    let face = shown.face(PLATE, [0.0, 0.0, 1.0]);
    let flat = shown.measure(Quantity::Radius, [Subject::Feature(face)]);
    assert_eq!(flat, Err(MeasureError::Unsupported));
}

/// PV-MEAS-4.3
#[test]
fn a_ring_of_eight_flat_sides_is_not_called_a_circle_until_the_host_says_so() {
    let mut mesh = Mesh::new("octagon", 0);
    mesh.prism(&[circle([0.0, 0.0], 2.0, 8)], 0.0, 3.0);
    let mut scene = Scene3dData::default();
    scene
        .append(&solid(mesh), &at([5.0, 0.0, 0.0]), 1, 0)
        .unwrap();
    let mut shown = Shown::new(scene);
    let rim = shown.feature(1, |f| {
        f.shape == Shape::Ambiguous && f.kind == FeatureKind::Face
    });
    let found = shown.measure(Quantity::Radius, [Subject::Feature(rim)]);
    assert_eq!(found, Err(MeasureError::Ambiguous));

    let wall = SuppliedFeature {
        number: 7,
        kind: FeatureKind::Face,
        shape: Shape::Cylinder {
            point: [0.0, 0.0, 1.5],
            axis: [0.0, 0.0, 1.0],
            radius: 2.0,
        },
        triangles: Vec::new(),
        outline: Vec::new(),
    };
    shown.view.supply_features(1, vec![wall]).unwrap();
    let given = shown.feature(1, |f| matches!(f.shape, Shape::Cylinder { .. }));
    let hole = shown
        .measure(Quantity::Radius, [Subject::Feature(given)])
        .unwrap();
    assert!(hole.is_exact());
    is(&hole, 2.0, 1e-8);
    assert_eq!(hole.text(LengthUnit::Mm), "Ø 4 mm");
    // Its radius is known, but not how far it goes.
    let query = [Subject::Feature(given), shown.point(1, [20.0, 0.0, 0.0])];
    let gap = shown.measure(Quantity::Clearance, query);
    assert_eq!(gap, Err(MeasureError::NoGeometry));
}

/// PV-MEAS-5.1, PV-MEAS-5.2
#[test]
fn angles_are_between_lines_planes_and_axes() {
    let mut shown = Shown::new(bench());
    let (side, top) = (
        shown.face(LEFT, [1.0, 0.0, 0.0]),
        shown.face(LEFT, [0.0, 0.0, 1.0]),
    );
    let angle = |shown: &mut Shown, a: FeatureId, b: FeatureId| {
        let subjects = [Subject::Feature(a), Subject::Feature(b)];
        shown.measure(Quantity::Angle, subjects).unwrap()
    };
    let corner = angle(&mut shown, side, top);
    is(&corner, 90.0, 0.01);
    assert_eq!(corner.text(LengthUnit::Inch), "≈ 90°");
    let at = corner.witnesses()[1];
    assert!(
        (at[0] + 15.0).abs() < 1e-3 && (at[2] - 5.0).abs() < 1e-3,
        "{at:?}"
    );

    // The hole of the plate runs along Z.
    let wall = shown.wall();
    is(&angle(&mut shown, wall, top), 90.0, 0.01);
    is(&angle(&mut shown, side, wall), 0.0, 0.01);
    let pose = Pose {
        rotation: [0.0, 30.0, 0.0],
        ..Pose::at([0.0, 0.0, 0.0])
    };
    shown.view.set_instance_pose(RIGHT, pose).unwrap();
    let way = [30f64.to_radians().sin(), 0.0, 30f64.to_radians().cos()];
    let leaning = shown.face(RIGHT, way);
    is(&angle(&mut shown, leaning, top), 30.0, 0.01);
    is(&angle(&mut shown, leaning, wall), 60.0, 0.01);
    let bottom = shown.face(LEFT, [0.0, 0.0, -1.0]);
    let parallel = angle(&mut shown, top, bottom);
    is(&parallel, 0.0, 0.01);
    assert_eq!(parallel.witnesses().len(), 2);
}

/// PV-MEAS-6.1, PV-MEAS-6.2
#[test]
fn areas_of_flat_and_round_faces_add_up() {
    let mut shown = Shown::new(bench());
    let top = Subject::Feature(shown.face(PLATE, [0.0, 0.0, 1.0]));
    let side = Subject::Feature(shown.face(PLATE, [1.0, 0.0, 0.0]));
    let wall = Subject::Feature(shown.wall());
    let disc = PI * HOLE * HOLE;
    is(&shown.measure(Quantity::Area, [side]).unwrap(), 60.0, 0.01);
    // A ring of 64 sides leaves out a little of the hole, and the area says how much that may be.
    is(
        &shown.measure(Quantity::Area, [top]).unwrap(),
        600.0 - disc,
        0.05,
    );
    let round = 2.0 * PI * HOLE * 3.0;
    is(&shown.measure(Quantity::Area, [wall]).unwrap(), round, 0.1);
    let all = shown.measure(Quantity::Area, [top, side, wall]).unwrap();
    is(&all, 660.0 - disc + round, 0.2);
    assert_eq!(all.witnesses().len(), 3);
    let square = shown.measure(Quantity::Area, [side]).unwrap();
    assert_eq!(square.text(LengthUnit::Mm), "≈ 60 mm²");
    assert_eq!(square.text(LengthUnit::Inch), "≈ 0.093 in²");
    // No digits that the chords of the hole make meaningless.
    let holed = shown.measure(Quantity::Area, [top]).unwrap();
    assert_eq!(holed.text(LengthUnit::Mm), "≈ 591.97 mm²");
    assert_eq!(holed.tolerance_text(LengthUnit::Mm), "± 0.03 mm²");
    assert_eq!(
        shown.measure(Quantity::Area, [top, top]),
        Err(MeasureError::Same)
    );
}

/// PV-MEAS-3.3
#[test]
fn a_body_of_triangles_alone_tells_how_far_its_curve_may_be() {
    let mut shown = Shown::new(bench());
    let bodies = [shown.body(BALL), shown.body(RIGHT)];
    let gap = shown.measure(Quantity::Clearance, bodies).unwrap();
    // From y = 5 to the ball around y = 25.
    is(&gap, 16.0, 0.05);
    assert!(gap.tolerance > 1e-3, "{}", gap.tolerance);
    let skin = shown.feature(BALL, |f| f.kind == FeatureKind::Face);
    for quantity in [Quantity::Radius, Quantity::Along(Direction::Y)] {
        let subjects = [Subject::Feature(skin), shown.point(RIGHT, [0.0; 3])];
        let (_, most) = quantity.subjects();
        let query = Query::new(quantity, subjects.into_iter().take(most));
        let found = shown.view.measure_now(&query);
        assert_eq!(found, Err(MeasureError::Unsupported), "{quantity:?}");
    }
    let area = shown
        .measure(Quantity::Area, [Subject::Feature(skin)])
        .unwrap();
    is(&area, 4.0 * PI * 16.0, 8.0);
}

/// PV-MEAS-3.4
#[test]
fn the_axes_of_two_holes_are_as_far_apart_as_their_middles() {
    let mut scene = bench();
    scene
        .append(&plate(), &at([30.0, 40.0, 7.0]), 9, 0)
        .unwrap();
    let mut shown = Shown::new(scene);
    let one = shown.wall();
    let two = shown.feature(9, |f| matches!(f.shape, Shape::Cylinder { .. }));
    let axes = [Subject::Axis(one), Subject::Axis(two)];
    is(
        &shown.measure(Quantity::Clearance, axes).unwrap(),
        40.0,
        1e-3,
    );
    let walls = [Subject::Feature(one), Subject::Feature(two)];
    let along = Quantity::Along(Direction::Y);
    assert_eq!(shown.measure(along, walls), Err(MeasureError::Unsupported));
    is(&shown.measure(along, axes).unwrap(), 40.0, 1e-3);
    let point = shown.point(PLATE, [30.0, 4.0, 90.0]);
    let off = shown.measure(Quantity::Clearance, [Subject::Axis(one), point]);
    is(&off.unwrap(), 8.0, 0.1);
}

/// PV-MEAS-3.6
#[test]
fn a_clearance_of_round_things_has_the_distance_of_their_middles_too() {
    let mut scene = bench();
    (scene.append(&plate(), &at([30.0, 40.0, 7.0]), 9, 0)).unwrap();
    let mut shown = Shown::new(scene);
    let (wall, rim) = (shown.wall(), shown.rim());
    let other = shown.feature(9, |f| matches!(f.shape, Shape::Cylinder { .. }));
    let upper = shown.feature(
        9,
        |f| matches!(f.shape, Shape::Circle { center, .. } if center[2] > 8.0),
    );
    let mm = LengthUnit::Mm;
    let mut both = |a, b| {
        let pair = [Subject::Feature(a), Subject::Feature(b)];
        shown.measure(Quantity::Clearance, pair).unwrap()
    };
    // The rims are 7 mm apart in height. The axes are as far apart at any height.
    for (a, b, kind, name, middles) in [
        (wall, other, RoundKind::AxisToAxis, "Between axes ≈ ", 40.0),
        (
            rim,
            other,
            RoundKind::AxisToCenter,
            "Axis to centre ≈ ",
            40.0,
        ),
        (
            rim,
            upper,
            RoundKind::CenterToCenter,
            "Centre to centre ≈ ",
            (40.0_f64 * 40.0 + 7.0 * 7.0).sqrt(),
        ),
    ] {
        let found = both(a, b);
        assert!(found.value < middles - HOLE, "{found:?}");
        let round = found.round().unwrap();
        assert_eq!(round.kind, kind);
        round_is(round, middles, 1e-3);
        assert!(round.text(mm).starts_with(name), "{}", round.text(mm));
    }
    // From a flat face only the hole has a middle.
    let side = shown.face(RIGHT, [1.0, 0.0, 0.0]);
    let pair = [Subject::Feature(wall), Subject::Feature(side)];
    let found = shown.measure(Quantity::Clearance, pair).unwrap();
    let middle = found.round().unwrap();
    assert_eq!(middle.kind, RoundKind::ToAxis);
    assert!(
        (middle.value - found.value - HOLE).abs() < 0.05,
        "{found:?}"
    );
    let parts = sub(middle.to, middle.from);
    assert!(parts[0] < 0.0 && parts[1].abs() < 1e-3, "{parts:?}");
    assert!(middle.text(mm).starts_with("To axis ≈ "));
    // Flat things have none.
    let left = shown.face(LEFT, [1.0, 0.0, 0.0]);
    let pair = [Subject::Feature(left), Subject::Feature(side)];
    let found = shown.measure(Quantity::Clearance, pair).unwrap();
    assert_eq!(found.round(), None);
    // Nor has another quantity of the same walls.
    let walls = [wall, other].map(Subject::Feature);
    let axes = [wall, other].map(Subject::Axis);
    for (quantity, pair) in [
        (Quantity::Angle, walls),
        (Quantity::Along(Direction::Y), axes),
    ] {
        assert_eq!(shown.measure(quantity, pair).unwrap().round(), None);
    }
    let radius = shown.measure(Quantity::Radius, [walls[0]]).unwrap();
    assert_eq!(radius.round(), None);
}

/// A plate with a hole at 38, 4 and other parts beside, over and above it.
fn around_the_hole(parts: &[(Scene3dData, Pose)]) -> Shown {
    let mut scene = bench();
    for ((part, pose), instance) in parts.iter().zip(10..) {
        (scene.append(part, &pose.transform().unwrap(), instance, 0)).unwrap();
    }
    Shown::new(scene)
}

/// PV-MEAS-3.6
#[test]
fn the_axis_of_a_hole_does_not_reach_a_lid_over_it_or_the_hole_in_a_side_wall() {
    let upright = Pose {
        rotation: [0.0, 90.0, 0.0],
        ..Pose::at([90.0, 0.0, 20.0])
    };
    let mut shown = around_the_hole(&[
        // Its underside is 10 mm over the plate.
        (block(), Pose::at([38.0, 4.0, 18.0])),
        // The axis of its hole goes through that of the plate, 12 mm over the top.
        (plate(), upright),
    ]);
    let (wall, rim) = (shown.wall(), shown.rim());
    let lid = shown.face(10, [0.0, 0.0, -1.0]);
    let other = shown.feature(11, |f| matches!(f.shape, Shape::Cylinder { .. }));
    let upright_rim = shown.feature(
        11,
        |f| matches!(f.shape, Shape::Circle { center, .. } if center[0] < 91.0),
    );
    for lid in [Subject::Feature(lid), shown.body(10)] {
        for pair in [[Subject::Feature(wall), lid], [lid, Subject::Feature(wall)]] {
            let gap = shown.measure(Quantity::Clearance, pair).unwrap();
            is(&gap, 10.0, 0.01);
            assert_eq!(gap.round(), None);
        }
        let pair = [Subject::Feature(rim), lid];
        let gap = shown.measure(Quantity::Clearance, pair).unwrap();
        let round = gap.round().unwrap();
        assert_eq!(round.kind, RoundKind::ToCenter);
        round_is(round, 10.0, 1e-3);
    }
    for other in [other, upright_rim] {
        let pair = [Subject::Feature(wall), Subject::Feature(other)];
        let gap = shown.measure(Quantity::Clearance, pair).unwrap();
        assert!(gap.value > 40.0, "{gap:?}");
        assert_eq!(gap.round(), None);
    }
    // Asked for by name the axes have no ends.
    let axes = [Subject::Axis(wall), Subject::Axis(other)];
    let crossing = shown.measure(Quantity::Clearance, axes).unwrap();
    assert!(crossing.is_touching(), "{crossing:?}");
}

/// PV-MEAS-3.4, PV-MEAS-3.6
#[test]
fn an_axis_reaches_what_lies_along_it_at_any_height() {
    // From 5 mm beside the axis on, and 50 mm up.
    let mut shown = around_the_hole(&[(block(), Pose::at([48.0, 4.0, 58.0]))]);
    let wall = shown.wall();
    let side = Subject::Feature(shown.face(10, [-1.0, 0.0, 0.0]));
    let under = Subject::Feature(shown.face(10, [0.0, 0.0, -1.0]));
    let body = shown.body(10);
    for (first, sign) in [(true, 1.0), (false, -1.0)] {
        let ordered = |a, b| if first { [a, b] } else { [b, a] };
        for other in [side, body, under] {
            let axis = ordered(Subject::Axis(wall), other);
            let found = shown.measure(Quantity::Clearance, axis).unwrap();
            is(&found, 5.0, 0.01);
            let parts = found.components().unwrap();
            assert!(
                length(sub(parts, [5.0 * sign, 0.0, 0.0])) < 0.01,
                "{parts:?}"
            );
            let walls = ordered(Subject::Feature(wall), other);
            let gap = shown.measure(Quantity::Clearance, walls).unwrap();
            assert!(gap.value > 50.0);
            // The side runs along the axis. The underside and the body do not.
            assert_eq!(gap.round().is_some(), other == side, "{gap:?}");
            if let Some(round) = gap.round() {
                round_is(round, 5.0, 0.01);
                let parts = sub(round.to, round.from);
                assert!(
                    length(sub(parts, [5.0 * sign, 0.0, 0.0])) < 0.01,
                    "{parts:?}"
                );
            }
        }
    }
}

/// PV-MEAS-3.4
#[test]
fn an_axis_is_the_less_certain_the_farther_from_its_wall_it_is_used() {
    let places = [-2.0, 58.0, 508.0].map(|z| (block(), Pose::at([48.0, 4.0, z])));
    let mut shown = around_the_hole(&places);
    let wall = shown.wall();
    let mut last = 0.0;
    for instance in 10..13 {
        let side = Subject::Feature(shown.face(instance, [-1.0, 0.0, 0.0]));
        let pair = [Subject::Axis(wall), side];
        let found = shown.measure(Quantity::Clearance, pair).unwrap();
        is(&found, 5.0, 0.01);
        assert!(found.tolerance > 2.0 * last, "{found:?} after ± {last}");
        last = found.tolerance;
    }
}

/// Numbers that look random and are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn between(&mut self, low: f64, high: f64) -> f64 {
        self.0 = (self.0)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        low + (high - low) * (self.0 >> 33) as f64 / f64::from(1u32 << 31)
    }

    fn vector(&mut self, reach: f64) -> V3 {
        [0; 3].map(|_| self.between(-reach, reach))
    }
}

/// The least value of a function that first falls and then rises, and where it is.
fn least(mut low: f64, mut high: f64, f: impl Fn(f64) -> f64) -> (f64, f64) {
    for _ in 0..90 {
        let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
        if f(a) < f(b) {
            high = b;
        } else {
            low = a;
        }
    }
    (f(f64::midpoint(low, high)), f64::midpoint(low, high))
}

/// How far a point is from a box, a side or an edge of it, by the ends along each of its directions.
fn to_box(place: &Transform, ends: [[f64; 2]; 3], p: V3) -> f64 {
    let own = place.inverse().point(p);
    let near = [0, 1, 2].map(|i| own[i].clamp(ends[i][0], ends[i][1]));
    length(sub(own, near))
}

/// PV-MEAS-3.6
#[test]
fn the_axis_of_a_hole_agrees_with_a_search_along_it() {
    let mut n = Numbers(7);
    let mut counts = BTreeMap::new();
    for round in 0..160 {
        let hole = Pose {
            rotation: n.vector(180.0),
            ..Pose::at(n.vector(40.0))
        };
        let hole = hole.transform().unwrap();
        // Half of the blocks are turned about the axis only and have sides and edges along it.
        let turn = [0.0, 0.0, n.between(-180.0, 180.0)];
        let rotation = if round % 2 == 0 {
            turn
        } else {
            n.vector(180.0)
        };
        let block_at = Pose {
            rotation,
            ..Pose::at(n.vector(25.0))
        };
        let block_at = hole.after(&block_at.transform().unwrap());
        let mut scene = Scene3dData::default();
        scene.append(&plate(), &hole, PLATE, 0).unwrap();
        scene.append(&block(), &block_at, 1, 0).unwrap();
        let mut shown = Shown::new(scene);
        let wall = shown.feature(PLATE, |f| matches!(f.shape, Shape::Cylinder { .. }));
        let on = |t: f64| hole.point([HOLE_AT[0], HOLE_AT[1], t]);
        let along = hole.direction([0.0, 0.0, 1.0]);

        let whole = [-5.0, 5.0];
        let mut others = vec![(shown.body(1), [whole; 3], None)];
        for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (2, -1.0)] {
            let mut way = [0.0; 3];
            way[axis] = sign;
            let mut ends = [whole; 3];
            ends[axis] = [5.0 * sign; 2];
            let way = block_at.direction(way);
            let face = shown.face(1, way);
            others.push((Subject::Feature(face), ends, Some(dot(way, along).abs())));
        }
        for free in 0..3 {
            let mut ends = [[5.0; 2]; 3];
            ends[free] = whole;
            let corners = [0, 1].map(|k| block_at.point(ends.map(|e| e[k])));
            let edge = shown.feature(1, |f| match f.shape {
                Shape::Line { from, to } => {
                    let same = |a, b| length(sub(from, a)) + length(sub(to, b)) < 1e-3;
                    same(corners[0], corners[1]) || same(corners[1], corners[0])
                }
                _ => false,
            });
            let way = block_at.direction([0, 1, 2].map(|i| f64::from(u8::from(i == free))));
            let sine = length(cross(way, along));
            others.push((Subject::Feature(edge), ends, Some(sine)));
        }
        for (i, (other, ends, sine)) in others.into_iter().enumerate() {
            let far = |t: f64| to_box(&block_at, ends, on(t));
            let (endless, _) = least(-300.0, 300.0, far);
            let (own, _) = least(-HOLE, SIZE[2] + HOLE, far);
            let is_along = sine.is_some_and(|s| s < 1e-6);
            let is_face = (1..5).contains(&i);
            let is_through = endless < 1e-4 && i < 5;
            let expected = if is_through || is_face && !is_along {
                None
            } else if is_along {
                Some(endless)
            } else {
                (own < endless + 1e-6).then_some(own)
            };
            let pair = [Subject::Feature(wall), other];
            let gap = shown.measure(Quantity::Clearance, pair).unwrap();
            let kind = if i == 0 {
                "body"
            } else if is_face {
                "face"
            } else {
                "edge"
            };
            let key = (kind, is_along, expected.is_some());
            *counts.entry(key).or_insert(0) += 1;
            match (gap.round(), expected) {
                (Some(found), Some(value)) => {
                    round_is(found, value, 1e-2);
                    let drawn = length(sub(found.to, found.from));
                    assert!((drawn - found.value).abs() < 1e-9);
                    assert!(to_box(&block_at, ends, found.to) < 1e-3);
                }
                (None, None) => {}
                (found, expected) => panic!("{key:?} in {round}: {found:?}, not {expected:?}"),
            }
        }
    }
    // Each case came up often enough to mean something.
    for key in [
        ("body", false, true),
        ("body", false, false),
        ("face", true, true),
        ("face", false, false),
        ("edge", true, true),
        ("edge", false, true),
        ("edge", false, false),
    ] {
        assert!(counts.get(&key).is_some_and(|n| *n > 10), "{counts:?}");
    }
}

/// PV-MEAS-3.6
#[test]
fn two_holes_agree_with_a_search_along_both_axes() {
    let mut n = Numbers(11);
    let mut counts = [0; 3];
    for round in 0..240 {
        let is_parallel = round % 3 == 0;
        let one = Pose {
            rotation: n.vector(180.0),
            ..Pose::at(n.vector(40.0))
        };
        let one = one.transform().unwrap();
        let rotation = if is_parallel {
            [0.0, 0.0, n.between(-180.0, 180.0)]
        } else {
            n.vector(180.0)
        };
        let reach = if round % 3 == 1 { 3.0 } else { 40.0 };
        let near = Pose {
            rotation,
            ..Pose::at([HOLE_AT[0], HOLE_AT[1], 0.0])
        };
        // The second hole is about where the first one is, and moved from there.
        let to_hole = Transform::new(translate(-HOLE_AT[0], -HOLE_AT[1], -1.5)).unwrap();
        let near = near.transform().unwrap().after(&to_hole);
        let [x, y, z] = n.vector(reach);
        let two = one
            .after(&Transform::new(translate(x, y, z)).unwrap())
            .after(&near);
        let mut scene = Scene3dData::default();
        scene.append(&plate(), &one, 1, 0).unwrap();
        scene.append(&plate(), &two, 2, 0).unwrap();
        let mut shown = Shown::new(scene);
        let walls = [1, 2].map(|i| shown.feature(i, |f| matches!(f.shape, Shape::Cylinder { .. })));
        let on = |place: &Transform, t: f64| place.point([HOLE_AT[0], HOLE_AT[1], t]);
        let gap = |s: f64, t: f64| length(sub(on(&two, t), on(&one, s)));
        let search =
            |low: f64, high: f64| least(low, high, |s| least(low, high, |t| gap(s, t)).0).0;
        let endless = search(-2000.0, 2000.0);
        let own = search(-HOLE, SIZE[2] + HOLE);
        let pair = walls.map(Subject::Feature);
        let found = shown.measure(Quantity::Clearance, pair).unwrap();
        let middle = on(&two, SIZE[2]);
        let rim = shown.feature(
            2,
            |f| matches!(f.shape, Shape::Circle { center, .. } if length(sub(center, middle)) < 1e-3),
        );
        let (far, at) = least(-2000.0, 2000.0, |s| length(sub(middle, on(&one, s))));
        let to_rim = [Subject::Feature(rim), pair[0]];
        let to_rim = shown.measure(Quantity::Clearance, to_rim).unwrap();
        let is_at_wall = (-HOLE..=SIZE[2] + HOLE).contains(&at);
        assert_eq!(to_rim.round().is_some(), is_parallel || is_at_wall);
        if let Some(round) = to_rim.round() {
            assert_eq!(round.kind, RoundKind::AxisToCenter);
            round_is(round, far, 1e-2);
        }
        // Close to the ends of the walls the search does not tell.
        if !is_parallel && own - endless > 1e-9 && own - endless < 1e-4 {
            continue;
        }
        if is_parallel || own - endless <= 1e-9 {
            let round = found.round().unwrap();
            assert_eq!(round.kind, RoundKind::AxisToAxis);
            round_is(round, endless, 1e-2);
            counts[usize::from(is_parallel)] += 1;
        } else {
            assert_eq!(found.round(), None, "{own} and {endless}");
            counts[2] += 1;
        }
    }
    assert!(counts.iter().all(|n| *n > 10), "{counts:?}");
}

/// PV-MEAS-7.8
#[test]
fn a_clearance_is_picked_from_corners_edges_and_faces() {
    let mut shown = Shown::measuring(Quantity::Clearance);
    let corner = shown.click([5.0, -5.0, 5.0]).measure;
    assert!(
        matches!(corner[..], [MeasureEvent::Picked(Subject::Spot(..))]),
        "{corner:?}"
    );
    // The top of the block to the left, whose nearest edge is 20 mm away.
    let events = shown.click([-17.0, -3.0, 5.0]);
    let found = measured(&events).unwrap();
    assert!(matches!(found.query.subjects[1], Subject::Feature(_)));
    is(found, 20.0, 1e-4);
    assert_eq!(
        found.components_text(LengthUnit::Mm).unwrap(),
        "X -20  Y 0  Z 0"
    );
    let edge = shown.click([0.0, -5.0, 5.0]).measure;
    let [MeasureEvent::Picked(Subject::Feature(id))] = edge[..] else {
        panic!("{edge:?}");
    };
    assert_eq!(shown.view.feature(id).unwrap().kind, FeatureKind::Edge);
}

/// PV-MEAS-7.8
#[test]
fn the_picture_names_the_middles_that_a_distance_is_between() {
    let mut shown = Shown::new(bench());
    let (wall, rim) = (shown.wall(), shown.rim());
    let side = shown.face(RIGHT, [1.0, 0.0, 0.0]);
    for (round, name) in [(wall, "To axis ≈ "), (rim, "To centre ≈ ")] {
        shown.view.clear_annotations();
        let pair = [round, side].map(Subject::Feature);
        let query = Query::new(Quantity::Clearance, pair);
        shown.view.annotate(&query).unwrap();
        let view = &mut shown.view;
        let drawn = shown.harness.output(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        let texts = drawn.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        });
        let own: Vec<_> = texts.filter(|t| t.contains(name)).collect();
        assert!(matches!(own[..], [text] if text.contains("X ")), "{own:?}");
    }
}

/// PV-MEAS-2.2
#[test]
fn a_corner_and_its_own_edge_are_not_two_things() {
    let mut shown = Shown::measuring(Quantity::Clearance);
    let corner = shown.click([5.0, -5.0, 5.0]).measure;
    let [MeasureEvent::Picked(Subject::Spot(edge, end))] = corner[..] else {
        panic!("{corner:?}");
    };
    let Shape::Line { from, to } = shown.view.feature(edge).unwrap().shape else {
        panic!("{edge:?}");
    };
    let refused = [MeasureEvent::Refused(MeasureError::Same)];
    let middle = [0, 1, 2].map(|i| f64::midpoint(from[i], to[i]));
    assert_eq!(shown.click(middle).measure, refused);
    assert_eq!(shown.view.measure_state().unwrap().preview, None);
    let turned = [Subject::Feature(edge), Subject::Spot(edge, end)];
    let same = shown.measure(Quantity::Clearance, turned);
    assert_eq!(same, Err(MeasureError::Same));
}

/// PV-MEAS-2.2
#[test]
fn what_was_replaced_or_is_not_there_has_no_value() {
    let mut shown = Shown::new(bench());
    let face = Subject::Feature(shown.face(LEFT, [1.0, 0.0, 0.0]));
    let (body, point) = (shown.body(RIGHT), shown.point(RIGHT, [0.0; 3]));
    let query = Query::new(Quantity::Clearance, [face, body]);
    let id = shown.view.annotate(&query).unwrap();
    shown.view.set_data(Arc::new(bench()));
    shown.frame();
    assert_eq!(shown.view.annotations()[0].id, id);
    assert_eq!(shown.view.annotations()[0].result, Err(MeasureError::Stale));
    let new = shown.body(LEFT);
    for old in [face, body, point] {
        let found = shown.measure(Quantity::Clearance, [new, old]);
        assert_eq!(found, Err(MeasureError::Stale), "{old:?}");
    }
    let revision = shown.view.data().instance_revision(LEFT).unwrap();
    let part = |instance, part| {
        Subject::Body(BodyId {
            instance,
            revision,
            part,
        })
    };
    let gone = shown.measure(Quantity::Clearance, [new, part(77, BodyPart::Whole)]);
    assert_eq!(gone, Err(MeasureError::UnknownInstance));
    let other = shown.body(PLATE);
    let gone = shown.measure(
        Quantity::Clearance,
        [other, part(LEFT, BodyPart::Component(3))],
    );
    assert_eq!(gone, Err(MeasureError::UnknownFeature));
    let same = shown.measure(Quantity::Clearance, [new, new]);
    assert_eq!(same, Err(MeasureError::Same));
    assert_eq!(
        shown.measure(Quantity::Clearance, [new]),
        Err(MeasureError::Count)
    );
    let zero = Quantity::Along(Direction::Scene([0.0; 3]));
    let points = [shown.point(LEFT, [0.0; 3]), shown.point(RIGHT, [0.0; 3])];
    assert_eq!(shown.measure(zero, points), Err(MeasureError::Range));
}

/// PV-MEAS-7.14
#[test]
fn a_saved_dimension_waits_for_its_part_and_has_its_value_once_that_is_there() {
    let mut first = Shown::new(bench());
    let face = Subject::Feature(first.face(LEFT, [1.0, 0.0, 0.0]));
    let gap = Query::new(Quantity::Clearance, [face, first.body(RIGHT)]);
    let own = Query::new(Quantity::Area, [face]);
    for query in [&gap, &own] {
        first.view.annotate(query).unwrap();
    }
    let values = |shown: &Shown| {
        let all = shown.view.annotations().iter();
        all.map(|a| a.result.clone().map(|m| m.value))
            .collect::<Vec<_>>()
    };
    let saved: Vec<Query> = (first.view.annotations().iter())
        .map(|a| a.query.clone())
        .collect();
    let wanted = values(&first);

    // The parts keep their revisions, and one comes later.
    let whole = Arc::new(bench());
    let early = |scene: &Scene3dData| Arc::new(scene.filtered(|m| m.id.instance != RIGHT));
    let mut shown = Shown::new(Scene3dData::default());
    shown.view.set_data(early(first.view.data()));
    let ids: Vec<u64> = (saved.iter())
        .map(|q| shown.view.restore_annotation(q.clone()))
        .collect();
    shown.frame();
    assert_eq!(
        values(&shown),
        [Err(MeasureError::UnknownFeature), wanted[1]]
    );
    assert_eq!(shown.view.annotations()[0].query, gap, "to be saved again");
    shown.view.set_data(Arc::clone(first.view.data()));
    shown.frame();
    assert_eq!(values(&shown), wanted);
    let now: Vec<u64> = shown.view.annotations().iter().map(|a| a.id).collect();
    assert_eq!(now, ids);

    // They have others, and only the host knows whether they are the same.
    let mut shown = Shown::new(Scene3dData::default());
    let mut part = Scene3dData::default();
    part.append(&block(), &at([-10.0, 0.0, 0.0]), LEFT, 0)
        .unwrap();
    shown.view.set_data(Arc::new(part));
    for query in &saved {
        shown.view.restore_annotation(query.clone());
    }
    shown.frame();
    assert_eq!(values(&shown)[1], Err(MeasureError::Stale));
    assert!(shown.view.rebind_annotations(LEFT));
    assert!(!shown.view.rebind_annotations(LEFT), "it is bound already");
    assert!(!shown.view.rebind_annotations(RIGHT), "it is not there yet");
    shown.frame();
    assert_eq!(values(&shown)[0], Err(MeasureError::UnknownInstance));
    assert!((values(&shown)[1].unwrap() - wanted[1].unwrap()).abs() < 1e-6);
    shown.view.set_data(whole);
    shown.frame();
    assert_eq!(values(&shown), [Err(MeasureError::Stale); 2]);
    for instance in [LEFT, RIGHT] {
        assert!(shown.view.rebind_annotations(instance));
    }
    shown.frame();
    assert_eq!(values(&shown), wanted);
}

/// PV-MEAS-2.3
#[test]
fn moving_a_part_keeps_its_own_dimensions_and_changes_those_to_others() {
    let mut shown = Shown::new(bench());
    let hole = Query::new(Quantity::Radius, [Subject::Feature(shown.wall())]);
    let gap = Query::new(Quantity::Clearance, [shown.body(LEFT), shown.body(RIGHT)]);
    let before = shown.view.measure_now(&hole).unwrap();
    shown.view.annotate(&gap).unwrap();
    let pose = Pose {
        rotation: [12.0, 34.0, 56.0],
        ..Pose::at([7.0, -90.0, 3.0])
    };
    shown.view.set_instance_pose(PLATE, pose).unwrap();
    shown
        .view
        .set_instance_pose(RIGHT, Pose::at([2.5, 0.0, 0.0]))
        .unwrap();
    let after = shown.view.measure_now(&hole).unwrap();
    assert!((after.value - before.value).abs() < 1e-9);
    shown.frame();
    let gap = shown.view.annotations()[0].result.clone().unwrap();
    is(&gap, 12.5, 1e-4);
}

/// PV-MEAS-7.1, PV-MEAS-7.2
#[test]
fn picks_give_what_the_same_query_gives_by_a_call() {
    for projection in BOTH {
        let mut shown = Shown::measuring(Quantity::Distance);
        shown.view.camera.projection = projection;
        shown.view.camera.yaw = -60.0;
        shown.frame();
        let start = shown.view.measure_state().unwrap();
        assert_eq!(start.prompt, MeasurePrompt::FirstPoint);
        let (a, b) = ([-15.0, -5.0, 5.0], [5.0, -5.0, 5.0]);
        let picked = shown.click(a);
        assert!(
            matches!(
                picked.measure[..],
                [MeasureEvent::Picked(Subject::Spot(..))]
            ),
            "{:?}",
            picked.measure
        );
        assert_eq!(picked.clicked, None);
        shown.hover(b);
        let state = shown.view.measure_state().unwrap();
        assert_eq!(state.prompt, MeasurePrompt::SecondPoint);
        is(&state.preview.unwrap(), 20.0, 1e-4);
        assert_eq!(shown.view.annotations(), []);
        let events = shown.click(b);
        let found = measured(&events).unwrap().clone();
        is(&found, 20.0, 1e-4);
        assert_eq!(shown.view.measure_now(&found.query), Ok(found));
        // The next one begins, and the first one stays.
        assert_eq!(shown.view.measure_state().unwrap().picks, []);
        shown.view.measure.quantity = Quantity::Radius;
        let rim = [38.0 + HOLE, 4.0, 3.0];
        let events = shown.click(rim);
        is(measured(&events).unwrap(), HOLE, 1e-4);
        assert_eq!(shown.view.annotations().len(), 2);
    }
}

/// PV-MEAS-7.3
#[test]
fn escape_drops_the_picks_and_keeps_the_dimensions() {
    let mut shown = Shown::measuring(Quantity::Clearance);
    shown.view.measure.filter = PickFilter::Faces;
    shown.click([-20.0, 0.0, 5.0]);
    shown.click([0.0, 0.0, 5.0]);
    assert_eq!(shown.view.annotations().len(), 1);
    shown.click([-20.0, 0.0, 5.0]);
    assert_eq!(shown.view.measure_state().unwrap().picks.len(), 1);
    assert_eq!(shown.key(Key::Escape).measure, [MeasureEvent::Cancelled]);
    assert_eq!(shown.view.measure_state().unwrap().picks, []);
    // Nothing is left to cancel, so the key is the host's.
    assert_eq!(shown.key(Key::Escape).measure, []);
    assert_eq!(shown.view.annotations().len(), 1);
    shown.view.set_measuring(false);
    shown.frame();
    assert_eq!(shown.view.measure_state(), None);
    let id = shown.view.annotations()[0].id;
    assert!(shown.view.remove_annotation(id) && !shown.view.remove_annotation(id));
}

/// PV-MEAS-7.4
#[test]
fn faces_are_added_and_taken_out_until_enter() {
    let mut shown = Shown::measuring(Quantity::Area);
    let faces: [V3; 3] = [[-20.0, 0.0, 5.0], [0.0, 0.0, 5.0], [25.0, 0.0, 3.0]];
    for face in faces {
        assert_eq!(measured(&shown.click(face)), None);
    }
    shown.click(faces[2]);
    let state = shown.view.measure_state().unwrap();
    assert_eq!(state.picks.len(), 2);
    is(measured(&shown.key(Key::Enter)).unwrap(), 200.0, 0.1);
}

/// PV-MEAS-7.5
#[test]
fn a_refused_pick_says_why_and_keeps_the_one_before() {
    let mut shown = Shown::measuring(Quantity::Angle);
    shown.click([-20.0, 0.0, 5.0]);
    let refused = shown.click([0.0, 25.0, 4.0]);
    assert_eq!(
        refused.measure,
        [MeasureEvent::Refused(MeasureError::Unsupported)]
    );
    let state = shown.view.measure_state().unwrap();
    assert_eq!(
        (state.picks.len(), state.problem),
        (1, Some(MeasureError::Unsupported))
    );
    let again = shown.click([-20.0, 0.0, 5.0]);
    assert_eq!(again.measure, [MeasureEvent::Refused(MeasureError::Same)]);
    // A click beside everything is none.
    let at = shown.view.project([0.0, -60.0, 0.0]).unwrap();
    shown.harness.hover(at.x, at.y);
    assert_eq!(shown.frame().measure, []);
    assert_eq!(shown.view.measure_state().unwrap().picks.len(), 1);
}

/// PV-MEAS-7.6
#[test]
fn a_hidden_part_is_not_picked_and_still_measured_by_a_call() {
    let mut shown = Shown::measuring(Quantity::Clearance);
    shown.view.measure.filter = PickFilter::Bodies;
    let at = shown.seen([-20.0, 0.0, 5.0]);
    assert!(matches!(
        shown.view.subject_at(at),
        Ok(Some(Subject::Body(_)))
    ));
    let bodies = [shown.body(LEFT), shown.body(RIGHT)];
    shown.view.layers.set(SceneLayer::Board, false);
    shown.frame();
    assert_eq!(shown.view.subject_at(at), Ok(None));
    is(
        &shown.measure(Quantity::Clearance, bodies).unwrap(),
        10.0,
        1e-4,
    );
}

/// PV-MEAS-7.7
#[test]
fn the_camera_turns_while_measuring_and_other_clicks_come_back_afterwards() {
    let mut shown = Shown::measuring(Quantity::Distance);
    shown.click([-15.0, -5.0, 5.0]);
    let yaw = shown.view.camera.yaw;
    let from = shown.seen([0.0, 0.0, 5.0]);
    shown.harness.hover(from.x, from.y);
    shown.harness.primary(from.x, from.y, true);
    shown.frame();
    for i in 1..5 {
        let at = from + vec2(12.0, 0.0) * i as f32;
        shown.harness.hover(at.x, at.y);
        shown.frame();
    }
    let to = from + vec2(48.0, 0.0);
    shown.harness.primary(to.x, to.y, false);
    let events = shown.frame();
    assert!((shown.view.camera.yaw - yaw).abs() > 1.0);
    assert_eq!(events.measure, []);
    assert_eq!(shown.view.measure_state().unwrap().picks.len(), 1);

    shown.view.set_measuring(false);
    let events = shown.click([0.0, 0.0, 5.0]);
    assert!(events.clicked.flatten().is_some(), "the body there");
    assert_eq!(events.measure, []);
}

/// PV-MEAS-7.7
#[test]
fn quick_clicks_and_the_place_of_a_handle_pick_what_is_there() {
    let mut shown = Shown::measuring(Quantity::Clearance);
    shown.view.set_assembly_editing(true);
    shown.view.select_instance(Some(RIGHT)).unwrap();
    shown.view.set_pivot(RIGHT, [0.0, -5.0, 0.0]).unwrap();
    let fronts = [[-20.0, -5.0, 0.0], [0.0, -5.0, 0.0]];
    for (n, at) in fronts.into_iter().enumerate() {
        let at = shown.seen(at);
        shown.harness.hover(at.x, at.y);
        shown.frame();
        for pressed in [true, false] {
            shown.harness.primary(at.x, at.y, pressed);
            shown.frame();
        }
        let done = shown.view.annotations().len();
        assert_eq!(done, n, "after {} picks", n + 1);
    }
}

/// PV-MEAS-2.4
#[test]
fn units_change_the_text_and_not_the_value() {
    let mut shown = Shown::new(bench());
    let points = [
        shown.point(LEFT, [0.0; 3]),
        shown.point(RIGHT, [12.7, 0.0, 0.0]),
    ];
    let found = shown.measure(Quantity::Distance, points).unwrap();
    let texts = LengthUnit::ALL.map(|unit| found.text(unit));
    assert_eq!(texts, ["12.7 mm", "0.5 in", "500 mil"]);
    is(&found, 12.7, 1e-8);
}

/// PV-MEAS-3.5
#[test]
fn a_supplied_edge_is_measured_exactly_and_a_scaled_part_only_as_a_body() {
    let mut scene = bench();
    let double = Transform::new([
        2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, -40.0, 0.0, 1.0,
    ]);
    scene.append(&block(), &double.unwrap(), 9, 0).unwrap();
    let mut shown = Shown::new(scene);
    let edge = |number, y: f64| SuppliedFeature {
        number,
        kind: FeatureKind::Edge,
        shape: Shape::Line {
            from: [-5.0, y, 5.0],
            to: [5.0, y, 5.0],
        },
        triangles: Vec::new(),
        outline: vec![vec![[-5.0, y, 5.0], [5.0, y, 5.0]]],
    };
    let given = vec![edge(1, 5.0), edge(2, -5.0)];
    shown.view.supply_features(LEFT, given).unwrap();
    let revision = shown.view.data().instance_revision(LEFT).unwrap();
    let id = |number| FeatureId {
        mesh: MeshId {
            instance: LEFT,
            ..MeshId::default()
        },
        revision,
        part: ecad_egui::assembly::FeaturePart::Supplied(number),
    };
    let edges = [Subject::Feature(id(1)), Subject::Feature(id(2))];
    let gap = shown.measure(Quantity::Clearance, edges).unwrap();
    assert!(gap.is_exact());
    is(&gap, 10.0, 1e-8);
    let ends = [
        Subject::Spot(id(1), Spot::Start),
        Subject::Spot(id(2), Spot::End),
    ];
    is(
        &shown.measure(Quantity::Distance, ends).unwrap(),
        200f64.sqrt(),
        1e-8,
    );

    // From y = -30, the side of the block that is twice as large, to y = -5.
    let bodies = [shown.body(9), shown.body(RIGHT)];
    is(
        &shown.measure(Quantity::Clearance, bodies).unwrap(),
        25.0,
        1e-3,
    );
}

/// PV-MEAS-2.3
#[test]
fn a_dimension_follows_a_part_while_it_is_dragged() {
    use ecad_egui::assembly::{Axis, Handle};
    let mut shown = Shown::new(bench());
    let gap = Query::new(Quantity::Clearance, [shown.body(LEFT), shown.body(RIGHT)]);
    shown.view.annotate(&gap).unwrap();
    shown.view.set_assembly_editing(true);
    shown.view.select_instance(Some(RIGHT)).unwrap();
    shown.frame();
    let from = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
    let way = shown.seen([1.0, 0.0, 0.0]) - shown.seen([0.0; 3]);
    shown.harness.hover(from.x, from.y);
    shown.frame();
    shown.harness.primary(from.x, from.y, true);
    shown.frame();
    for step in [2.0, 4.0] {
        let to = from + way * step;
        shown.harness.hover(to.x, to.y);
        shown.frame();
        let now = shown.view.annotations()[0].result.clone().unwrap();
        assert!(now.value > 10.5, "{}", now.value);
        assert_eq!(Ok(now), shown.view.measure_now(&gap));
    }
}

/// PV-MEAS-3.2
#[test]
fn a_small_gap_under_a_ball_is_no_touch() {
    let mut scene = Scene3dData::default();
    scene.append(&block(), &at([0.0; 3]), 1, 0).unwrap();
    // The lowest corner of the ball is 4 mm under its middle.
    (scene.append(&ball(), &at([0.0, 0.0, 9.005]), 2, 0)).unwrap();
    let mut shown = Shown::new(scene);
    let bodies = [shown.body(1), shown.body(2)];
    let gap = shown.measure(Quantity::Clearance, bodies).unwrap();
    is(&gap, 0.005, 0.05);
    assert!(gap.value < gap.tolerance, "{gap:?}");
    assert!(!gap.is_touching());
    let down = Pose::at([0.0, 0.0, 9.0]);
    shown.view.set_instance_pose(2, down).unwrap();
    let bodies = [shown.body(1), shown.body(2)];
    let none = shown.measure(Quantity::Clearance, bodies).unwrap();
    assert!(none.is_touching(), "{none:?}");
}

/// A plate with a corner that is rounded by an arc of a few degrees, in a frame far from its middle.
fn fillet(radius: f64, span: f64, center: [f64; 2], from: f64) -> Scene3dData {
    let mut ring: Vec<[f64; 2]> = (0..=8)
        .map(|i| (from + span * f64::from(i) / 8.0).to_radians())
        .map(|a| [center[0] + radius * a.cos(), center[1] + radius * a.sin()])
        .collect();
    // Back behind the arc, by corners that are far from smooth.
    let ends = [ring[8], ring[0]];
    ring.extend(ends.map(|p| [0, 1].map(|k| p[k] + 0.3 * (center[k] - p[k]))));
    let mut mesh = Mesh::new("fillet", 0);
    mesh.prism(&[ring], 0.0, 3.0);
    solid(mesh)
}

/// PV-MEAS-2.1, PV-MEAS-3.3, PV-MEAS-4.1
#[test]
fn a_short_arc_says_how_little_it_knows_of_its_radius() {
    let mut closest = f64::INFINITY;
    for (radius, span) in [(100.0, 10.0), (25.0, 15.0), (200.0, 8.0), (10.0, 90.0)] {
        for i in 0..12 {
            let turn = 29.0 * f64::from(i);
            let (s, c) = turn.to_radians().sin_cos();
            let center = [90.0 - radius * c, 85.0 - radius * s];
            let mut scene = Scene3dData::default();
            let plate = fillet(radius, span, center, turn - span / 2.0);
            scene.append(&plate, &at([0.0; 3]), 1, 0).unwrap();
            let mut shown = Shown::new(scene);
            let wall = shown.feature(1, |f| matches!(f.shape, Shape::Cylinder { .. }));
            let rim = shown.feature(
                1,
                |f| matches!(f.shape, Shape::Circle { center, .. } if center[2] > 1.0),
            );
            for id in [wall, rim] {
                let subject = [Subject::Feature(id)];
                let found = shown.measure(Quantity::Radius, subject).unwrap();
                is(&found, radius, 0.05);
                closest = closest.min(found.tolerance);
            }
            let middle = [
                Subject::Spot(rim, Spot::Center),
                shown.point(1, [center[0], center[1], 3.0]),
            ];
            is(
                &shown.measure(Quantity::Distance, middle).unwrap(),
                0.0,
                0.05,
            );
        }
    }
    // A quarter of a circle is known as well as its corners.
    assert!(closest < 4e-4, "{closest}");
}

/// PV-MEAS-2.3, PV-ASM-5.4
#[test]
fn dimensions_follow_the_shapes_that_the_host_gives() {
    let mut shown = Shown::new(bench());
    let post = |radius| SuppliedFeature {
        number: 7,
        kind: FeatureKind::Face,
        shape: Shape::Cylinder {
            point: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            radius,
        },
        triangles: Vec::new(),
        outline: Vec::new(),
    };
    shown.view.supply_features(LEFT, vec![post(2.0)]).unwrap();
    let id = shown.feature(LEFT, |f| matches!(f.shape, Shape::Cylinder { .. }));
    let query = Query::new(Quantity::Radius, [Subject::Feature(id)]);
    shown.view.annotate(&query).unwrap();
    let value = |shown: &Shown| {
        let result = &shown.view.annotations()[0].result;
        result.as_ref().map(|m| m.value).map_err(|e| *e)
    };
    shown.frame();
    assert_eq!(value(&shown), Ok(2.0));
    shown.view.supply_features(LEFT, vec![post(3.0)]).unwrap();
    shown.frame();
    assert_eq!(value(&shown), Ok(3.0));
    shown.view.supply_features(LEFT, Vec::new()).unwrap();
    shown.frame();
    assert_eq!(value(&shown), Err(MeasureError::UnknownFeature));
}

/// PV-MEAS-5.2
#[test]
fn parallel_sides_that_lie_along_no_axis_have_no_corner() {
    for turn in 1..30 {
        let (s, c) = (f64::from(turn) * 2.9).to_radians().sin_cos();
        let ring = rectangle(10.0, 6.0).into_iter();
        let ring = ring.map(|[x, y]| [63.3 + x * c - y * s, 41.7 + x * s + y * c]);
        let mut mesh = Mesh::new("turned", 0);
        mesh.prism(&[ring.collect()], 0.0, 3.0);
        let mut scene = Scene3dData::default();
        scene.append(&solid(mesh), &at([0.0; 3]), 1, 0).unwrap();
        let mut shown = Shown::new(scene);
        for (way, far) in [([c, s, 0.0], 10.0), ([-s, c, 0.0], 6.0)] {
            let sides = [1.0, -1.0].map(|sign| shown.face(1, way.map(|v| v * sign)));
            let subjects = sides.map(Subject::Feature);
            let angle = shown.measure(Quantity::Angle, subjects).unwrap();
            is(&angle, 0.0, 0.01);
            let [a, b] = angle.witnesses()[..] else {
                panic!("a corner between parallel sides: {:?}", angle.witnesses());
            };
            assert!((length(sub(a, b)) - far).abs() < 1e-3);
        }
    }
}

/// PV-MEAS-7.2
#[test]
fn what_is_under_the_pointer_costs_nothing_before_a_value_is_needed() {
    use ecad_egui::assembly::Features;
    use ecad_egui::measure::Measurer;
    let scene = bench();
    let (mut measurer, mut features) = (Measurer::default(), Features::default());
    let body = |i| Subject::Body(BodyId::instance(&scene, i).unwrap());
    let quantities = [Quantity::Clearance, Quantity::Area, Quantity::Angle];
    for instance in [LEFT, BALL, PLATE] {
        let quantity = Quantity::Clearance;
        let accepted = measurer.accepts(&scene, &mut features, quantity, &body(instance));
        assert_eq!(accepted, Ok(()));
        for feature in features.all(&scene, instance).unwrap() {
            let subject = Subject::Feature(feature.id);
            let accepted = quantities.map(|q| measurer.accepts(&scene, &mut features, q, &subject));
            assert_eq!(accepted[0], Ok(()));
            assert_eq!(accepted[1].is_ok(), feature.kind == FeatureKind::Face);
            assert_eq!(accepted[2].is_ok(), feature.shape != Shape::Freeform);
        }
    }
    let gone = BodyId {
        part: BodyPart::Component(3),
        ..BodyId::instance(&scene, LEFT).unwrap()
    };
    let refused = Subject::Body(gone);
    let refused = measurer.accepts(&scene, &mut features, Quantity::Clearance, &refused);
    assert_eq!(refused, Err(MeasureError::UnknownFeature));
    assert!(format!("{measurer:?}").contains("solids: 0"));
    let query = Query::new(Quantity::Clearance, [body(LEFT), body(BALL)]);
    measurer.measure(&scene, &mut features, &query).unwrap();
    assert!(format!("{measurer:?}").contains("solids: 2"));
}

/// PV-MEAS-3.4
#[test]
fn axes_that_are_nearly_parallel_are_as_far_apart_from_both_sides() {
    let mut shown = Shown::new(bench());
    let (s, c) = 0.005f64.to_radians().sin_cos();
    let axis = |number, point, axis| SuppliedFeature {
        number,
        kind: FeatureKind::Face,
        shape: Shape::Cylinder {
            point,
            axis,
            radius: 1.0,
        },
        triangles: Vec::new(),
        outline: Vec::new(),
    };
    let given = vec![
        axis(1, [0.0; 3], [0.0, 0.0, 1.0]),
        axis(2, [20.0, 0.0, 50.0], [s, 0.0, c]),
    ];
    shown.view.supply_features(LEFT, given).unwrap();
    let mut on = |x: f64| {
        shown.feature(LEFT, |f| match f.shape {
            Shape::Cylinder { point, .. } => (point[0] - x).abs() < 1e-9,
            _ => false,
        })
    };
    let axes = [on(-20.0), on(0.0)].map(Subject::Axis);
    let one = shown.measure(Quantity::Clearance, axes).unwrap();
    let other = shown
        .measure(Quantity::Clearance, [axes[1], axes[0]])
        .unwrap();
    is(&one, other.value, 0.01);
    is(&other, one.value, 0.01);
    assert!(one.is_exact());

    // Found in triangles, a hole says less of its axis the farther away that is asked for.
    let mut scene = bench();
    (scene.append(&plate(), &at([30.0, 40.0, 0.0]), 8, 0)).unwrap();
    (scene.append(&plate(), &at([30.0, 40.0, 50.0]), 9, 0)).unwrap();
    let mut shown = Shown::new(scene);
    let own = shown.wall();
    let mut off = |instance| {
        let hole = shown.feature(instance, |f| matches!(f.shape, Shape::Cylinder { .. }));
        let axes = [Subject::Axis(own), Subject::Axis(hole)];
        let found = shown.measure(Quantity::Clearance, axes).unwrap();
        is(&found, 40.0, 0.01);
        found.tolerance
    };
    let (beside, over) = (off(8), off(9));
    assert!(over > 10.0 * beside, "± {beside} and ± {over}");
}

/// PV-MEAS-3.3, PV-MEAS-3.5
#[test]
fn a_point_on_a_scaled_part_is_as_uncertain_as_what_is_seen() {
    let scaled_by = |s: f64, place: V3| {
        Transform::new([
            s, 0.0, 0.0, 0.0, 0.0, s, 0.0, 0.0, 0.0, 0.0, s, 0.0, place[0], place[1], place[2], 1.0,
        ])
        .unwrap()
    };
    let mut found = Vec::new();
    for scale in [0.1, 1.0, 10.0] {
        let mut mesh = Mesh::new("block", 0);
        let side = 10.0 / scale;
        mesh.prism(&[rectangle(side, side)], -side / 2.0, side / 2.0);
        let mut scene = Scene3dData::default();
        (scene.append(&solid(mesh), &scaled_by(scale, [0.0; 3]), 1, 0)).unwrap();
        let mut shown = Shown::new(scene);
        let top = shown.seen([1.0, 1.0, 5.0]);
        let picked = shown.view.subject_at(top).unwrap().unwrap();
        let points = [picked, shown.point(1, [0.0; 3])];
        found.push(shown.measure(Quantity::Distance, points).unwrap().tolerance);
    }
    let least = found.iter().copied().fold(f64::INFINITY, f64::min);
    let most = found.iter().copied().fold(0.0, f64::max);
    assert!(most < 6.0 * least && most < 1e-4, "{found:?}");

    let mut scene = Scene3dData::default();
    (scene.append(&ball(), &scaled_by(2.0, [0.0; 3]), 1, 0)).unwrap();
    let mut shown = Shown::new(scene);
    let picked = shown.view.subject_at(shown.seen([0.0; 3]));
    let points = [picked.unwrap().unwrap(), shown.point(1, [0.0; 3])];
    let radius = shown.measure(Quantity::Distance, points).unwrap();
    is(&radius, 8.0, 0.2);
    assert!(radius.tolerance > 1e-3, "{}", radius.tolerance);
}

/// PV-MEAS-2.1
#[test]
fn a_fully_clear_mesh_is_no_part_of_a_body() {
    let mut both = block();
    let mut far = block().meshes.remove(0);
    far.color[3] = 0.0;
    far.id.index = 1;
    far.transform[12] = 50.0;
    both.meshes.push(far);
    let mut scene = Scene3dData::default();
    scene.append(&both, &at([0.0; 3]), 1, 0).unwrap();
    scene
        .append(&block(), &at([100.0, 0.0, 0.0]), 2, 0)
        .unwrap();
    let mut shown = Shown::new(scene);
    let bodies = [shown.body(1), shown.body(2)];
    let gap = shown.measure(Quantity::Clearance, bodies).unwrap();
    is(&gap, 90.0, 1e-3);
}

/// PV-MEAS-2.3, PV-MEAS-7.2
#[test]
fn a_face_of_the_host_is_put_in_order_once_and_again_when_it_is_another() {
    use ecad_egui::assembly::Features;
    use ecad_egui::measure::Measurer;
    let scene = bench();
    let mesh = scene.meshes.iter().find(|m| m.id.instance == PLATE);
    let mesh = mesh.unwrap().id;
    let face = |triangles: std::ops::Range<u32>| SuppliedFeature {
        number: 1,
        kind: FeatureKind::Face,
        shape: Shape::Freeform,
        triangles: triangles.map(|t| (mesh, t)).collect(),
        outline: Vec::new(),
    };
    let (mut measurer, mut features) = (Measurer::default(), Features::default());
    let mut areas = Vec::new();
    for triangles in [0..40, 0..20, 5000..5001] {
        features
            .supply(&scene, PLATE, vec![face(triangles)])
            .unwrap();
        let id = features.all(&scene, PLATE).unwrap()[0].id;
        let subject = Subject::Feature(id);
        let accepted = measurer.accepts(&scene, &mut features, Quantity::Clearance, &subject);
        let query = Query::new(Quantity::Area, [subject]);
        let found = [0; 2].map(|_| measurer.measure(&scene, &mut features, &query));
        assert_eq!(found[0], found[1]);
        assert_eq!(accepted.err(), found[0].as_ref().err().copied());
        areas.push(found[0].as_ref().map(|m| m.value).map_err(|e| *e));
        let solids = areas.iter().filter(|a| a.is_ok()).count();
        assert!(format!("{measurer:?}").contains(&format!("solids: {solids}")));
    }
    assert!(areas[0].unwrap() > areas[1].unwrap());
    assert_eq!(areas[2], Err(MeasureError::NoGeometry));
    measurer.retain(&Scene3dData::default());
    assert!(format!("{measurer:?}").contains("solids: 0"));
}

/// PV-MEAS-2.6
#[test]
fn the_measurer_keeps_a_limited_number_of_solids() {
    use ecad_egui::assembly::Features;
    use ecad_egui::measure::Measurer;
    let mut scene = Scene3dData::default();
    for i in 1..=200 {
        let place = at([12.0 * f64::from(i), 0.0, 0.0]);
        scene.append(&block(), &place, i, 0).unwrap();
    }
    // Copies share what is known of them, so each block gets a side of its own from the host.
    let (mut measurer, mut features) = (Measurer::default(), Features::default());
    let mut most = 0;
    for instance in 1..=200 {
        let mesh = scene.meshes.iter().find(|m| m.id.instance == instance);
        let mesh = mesh.unwrap().id;
        let side = |number| SuppliedFeature {
            number,
            kind: FeatureKind::Face,
            shape: Shape::Freeform,
            triangles: vec![(mesh, number)],
            outline: Vec::new(),
        };
        let sides = (0..6).map(side).collect();
        features.supply(&scene, instance, sides).unwrap();
        for face in features.all(&scene, instance).unwrap().iter().take(6) {
            let query = Query::new(Quantity::Area, [Subject::Feature(face.id)]);
            measurer.measure(&scene, &mut features, &query).unwrap();
        }
        let text = format!("{measurer:?}");
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        most = most.max(digits.parse().unwrap());
    }
    assert!((200..=512).contains(&most), "{most}");
}
