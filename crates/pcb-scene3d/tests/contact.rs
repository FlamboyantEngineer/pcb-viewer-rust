//! Contacts, gaps and overlaps of bodies with known answers.
#![allow(
    clippy::unwrap_used,
    reason = "a test that cannot go on has to fail with the place it stopped at"
)]

use std::f64::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use pcb_scene3d::contact::{
    Assembly, AssemblyError, Class, ContactShape, Geometry, GeometryError, PairResult, Reason,
    Scope, Settings, Stale, Surface, V3, Validity, check_pair,
};
use pcb_scene3d::math::{
    IDENTITY, Mat4, apply, mul, rigid_inverse, rotate_x, rotate_y, rotate_z, scale, translate,
};
use pcb_scene3d::mesh::{Mesh, circle};

fn block_mesh(low: V3, high: V3) -> Mesh {
    let mut mesh = Mesh::new("block", 0);
    let ring = vec![
        [low[0], low[1]],
        [high[0], low[1]],
        [high[0], high[1]],
        [low[0], high[1]],
    ];
    mesh.prism(&[ring], low[2], high[2]);
    mesh
}

fn one(mesh: &Mesh) -> Geometry {
    Geometry::from_meshes([(mesh, &IDENTITY)]).unwrap()
}

fn block(low: V3, high: V3) -> Geometry {
    one(&block_mesh(low, high))
}

/// A cube of 10 mm on the origin's positive side.
fn cube() -> Geometry {
    block([0.0; 3], [10.0; 3])
}

fn bar(radius: f64, segments: usize, height: f64) -> Geometry {
    let mut mesh = Mesh::new("bar", 0);
    mesh.prism(&[circle([0.0, 0.0], radius, segments)], 0.0, height);
    one(&mesh)
}

/// The two walls of a hollow box, wound outward and inward.
fn hollow() -> Geometry {
    let outside = block_mesh([0.0; 3], [20.0; 3]);
    let mut void = block_mesh([5.0; 3], [15.0; 3]);
    for t in void.indices.as_chunks_mut::<3>().0 {
        t.swap(1, 2);
    }
    Geometry::from_meshes([(&outside, &IDENTITY), (&void, &IDENTITY)]).unwrap()
}

fn check(a: &Geometry, at_a: &Mat4, b: &Geometry, at_b: &Mat4) -> PairResult {
    check_pair(a, at_a, b, at_b, &Settings::default()).unwrap()
}

/// Placements that turn both bodies together: the answer is the same in each.
fn views() -> [Mat4; 3] {
    let turned = mul(&rotate_z(31.0), &mul(&rotate_y(-17.0), &rotate_x(63.0)));
    [
        IDENTITY,
        mul(&translate(120.0, -80.0, 33.0), &turned),
        mul(&translate(-3.3, 0.7, 250.1), &rotate_x(90.0)),
    ]
}

fn near(got: f64, expected: f64, tolerance: f64) {
    assert!(
        (got - expected).abs() <= tolerance,
        "{got} is not {expected} within {tolerance}"
    );
}

#[test]
fn blocks_that_share_a_whole_face_or_a_part_of_one_have_its_area() {
    for view in views() {
        for (x, y, area) in [(0.0, 0.0, 100.0), (4.0, 0.0, 60.0), (-7.0, 6.0, 12.0)] {
            let above = mul(&view, &translate(x, y, 10.0));
            let found = check(&cube(), &view, &cube(), &above);
            assert_eq!(found.class, Class::Touching, "{found:?}");
            assert!(found.separation < 1e-9);
            let [contact] = found.contacts.as_slice() else {
                panic!("one contact, not {:?}", found.contacts);
            };
            assert!(matches!(contact.shape, ContactShape::Face { .. }));
            near(found.area(), area, 1e-3);
            assert!(found.is_certain(&Settings::default()));
            let (positions, indices) = contact.triangles();
            let drawn: f64 = (indices.as_chunks::<3>().0.iter())
                .map(|t| {
                    let [a, b, c] = t.map(|i| positions[i as usize]);
                    let (u, v) = (pcb_scene3d::math::sub(b, a), pcb_scene3d::math::sub(c, a));
                    let n = pcb_scene3d::math::cross(u, v);
                    pcb_scene3d::math::dot(n, n).sqrt() / 2.0
                })
                .sum();
            near(drawn, area, 1e-3);
        }
    }
}

#[test]
fn a_shared_edge_is_a_line_and_a_shared_corner_a_point() {
    for view in views() {
        let found = check(
            &cube(),
            &view,
            &cube(),
            &mul(&view, &translate(10.0, 3.0, 10.0)),
        );
        assert_eq!(found.class, Class::Touching, "{found:?}");
        let [contact] = found.contacts.as_slice() else {
            panic!("one contact, not {:?}", found.contacts);
        };
        let ContactShape::Line { length, .. } = &contact.shape else {
            panic!("a line, not {contact:?}");
        };
        near(*length, 7.0, 0.01);

        let corner = mul(&view, &translate(10.0, 10.0, 10.0));
        let found = check(&cube(), &view, &cube(), &corner);
        assert_eq!(found.class, Class::Touching, "{found:?}");
        let [contact] = found.contacts.as_slice() else {
            panic!("one contact, not {:?}", found.contacts);
        };
        let ContactShape::Point { at } = contact.shape else {
            panic!("a point, not {contact:?}");
        };
        let expected = apply(&view, [10.0; 3]);
        for i in 0..3 {
            near(at[i], expected[i], 0.01);
        }
    }
}

#[test]
fn an_edge_and_a_corner_standing_on_a_face_touch_along_a_line_and_at_a_point() {
    let plate = block([-20.0, -20.0, -1.0], [20.0, 20.0, 0.0]);
    // On its edge along Y.
    let found = check(&plate, &IDENTITY, &cube(), &rotate_y(-45.0));
    assert_eq!(found.class, Class::Touching, "{found:?}");
    assert!(found.area() < 1e-9);
    let ContactShape::Line { length, .. } = &found.contacts[0].shape else {
        panic!("a line, not {:?}", found.contacts);
    };
    assert_eq!(found.contacts.len(), 1);
    near(*length, 10.0, 0.01);

    let tip = mul(
        &rotate_x((1.0 / 3f64.sqrt()).acos().to_degrees()),
        &rotate_z(45.0),
    );
    let found = check(&plate, &IDENTITY, &cube(), &tip);
    assert_eq!(found.class, Class::Touching, "{found:?}");
    assert_eq!(found.contacts.len(), 1);
    assert!(matches!(
        found.contacts[0].shape,
        ContactShape::Point { .. }
    ));

    // Two ridges, one across the other.
    let below = mul(&translate(0.0, -5.0, -(200f64.sqrt())), &rotate_y(-45.0));
    let ridge = mul(&translate(-5.0, 0.0, 0.0), &rotate_x(45.0));
    let found = check(&cube(), &below, &cube(), &ridge);
    assert_eq!(found.class, Class::Touching, "{found:?}");
    assert_eq!(found.contacts.len(), 1, "{:?}", found.contacts);
    assert!(matches!(
        found.contacts[0].shape,
        ContactShape::Point { .. }
    ));
}

#[test]
fn a_gap_is_measured_and_is_no_contact() {
    let settings = Settings::default();
    for view in views() {
        for (gap, class) in [
            (0.05, Class::WithinTolerance),
            (0.1 - 1e-6, Class::WithinTolerance),
            (0.2, Class::Separated),
        ] {
            let above = mul(&view, &translate(1.0, 2.0, 10.0 + gap));
            let found = check(&cube(), &view, &cube(), &above);
            assert_eq!(found.class, class, "{gap}: {found:?}");
            near(found.separation, gap, 1e-6);
            assert!(found.contacts.is_empty() && found.overlap.is_none());
            assert!(found.is_certain(&settings));
            let [p, q] = found.witness;
            let way = pcb_scene3d::math::sub(p, q);
            near(pcb_scene3d::math::dot(way, way).sqrt(), gap, 1e-6);
        }
    }
}

#[test]
fn bodies_with_boxes_in_one_place_can_be_apart() {
    // Two bars along the diagonals of planes one above the other.
    let bar = block([-10.0, -0.5, -0.5], [10.0, 0.5, 0.5]);
    let other = mul(&translate(3.0, -3.0, 0.0), &rotate_z(45.0));
    let found = check(&bar, &rotate_z(45.0), &bar, &other);
    assert_eq!(found.class, Class::Separated);
    near(found.separation, 18f64.sqrt() - 1.0, 1e-6);
}

#[test]
fn a_body_in_a_void_is_apart_and_one_in_the_material_overlaps() {
    let box_ = hollow();
    assert_eq!(box_.validity(), Validity::Closed);
    for view in views() {
        let small = block([-2.0; 3], [2.0; 3]);
        let inside = mul(&view, &translate(10.0, 10.0, 11.0));
        for found in [
            check(&box_, &view, &small, &inside),
            check(&small, &inside, &box_, &view),
        ] {
            assert_eq!(found.class, Class::Separated, "{found:?}");
            near(found.separation, 2.0, 1e-6);
        }
        // In the wall, 5 mm thick, without reaching its surface.
        let chip = block([-1.0; 3], [1.0; 3]);
        let found = check(
            &box_,
            &view,
            &chip,
            &mul(&view, &translate(2.5, 10.0, 10.0)),
        );
        assert_eq!(found.class, Class::Overlapping);
        near(found.separation, 1.5, 1e-6);
        let overlap = found.overlap.unwrap();
        assert_eq!(overlap.crossing, Vec::<[V3; 2]>::new());
        near(overlap.volume.unwrap().value, 8.0, 0.3);
        near(overlap.thickness, 2.0, 0.01);
        // Standing on the floor of the void.
        let on_floor = mul(&view, &translate(10.0, 10.0, 7.0));
        let found = check(&box_, &view, &small, &on_floor);
        assert_eq!(found.class, Class::Touching, "{found:?}");
        near(found.area(), 16.0, 1e-3);
    }
}

#[test]
fn overlaps_have_a_volume_and_a_thickness() {
    for view in views() {
        let found = check(
            &cube(),
            &view,
            &cube(),
            &mul(&view, &translate(8.0, 5.0, 6.0)),
        );
        assert_eq!(found.class, Class::Overlapping);
        assert!(found.separation < 1e-9);
        let overlap = found.overlap.unwrap();
        // 2 by 5 by 4.
        let volume = overlap.volume.unwrap();
        near(volume.value, 40.0, 0.8);
        assert!(volume.spread < 1.5, "{volume:?}");
        near(overlap.thickness, 2.0, 0.02);
        assert_ne!(overlap.crossing, Vec::<[V3; 2]>::new());
        let back = apply(&rigid_inverse(&view), overlap.at);
        near(back[0], 9.0, 0.02);
        assert!(back[1] > 5.9 && back[1] < 9.1 && back[2] > 6.9 && back[2] < 9.1);
    }
}

#[test]
fn overlaps_are_found_when_no_faces_cross() {
    let settings = Settings::default();
    let half = 50f64.sqrt();
    for view in views() {
        for (name, a, b, at_b, volume) in [
            ("the same body twice", cube(), cube(), IDENTITY, 1000.0),
            (
                "one along the other",
                block([0.0; 3], [20.0, 10.0, 10.0]),
                cube(),
                translate(15.0, 0.0, 0.0),
                500.0,
            ),
            (
                "corners on the inside of the walls",
                block([-10.0, -10.0, 0.0], [10.0, 10.0, 10.0]),
                block([-half, -half, 0.0], [half, half, 10.0]),
                rotate_z(45.0),
                2000.0,
            ),
            (
                "a plus sign, no corner of one in the other",
                block([-10.0, -1.0, 0.0], [10.0, 1.0, 2.0]),
                block([-1.0, -10.0, 0.0], [1.0, 10.0, 2.0]),
                IDENTITY,
                8.0,
            ),
        ] {
            let at_b = mul(&view, &at_b);
            let found = check_pair(&a, &view, &b, &at_b, &settings).unwrap();
            assert_eq!(found.class, Class::Overlapping, "{name}: {found:?}");
            let got = found.overlap.unwrap().volume.unwrap().value;
            near(got, volume, volume * 0.03);
        }
        // Only just deeper than touching.
        for (depth, class) in [(0.0005, Class::Touching), (0.003, Class::Overlapping)] {
            let at = mul(&view, &translate(3.0, 3.0, 10.0 - depth));
            let found = check(&cube(), &view, &cube(), &at);
            assert_eq!(found.class, class, "{depth}: {found:?}");
        }
    }
}

#[test]
fn round_surfaces_say_how_far_they_can_be_trusted() {
    let settings = Settings::default();
    // A pin of the diameter of its hole, divided otherwise.
    let mut plate = Mesh::new("plate", 0);
    let square = vec![[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]];
    plate.prism(&[square, circle([0.0, 0.0], 1.0, 32)], 0.0, 1.6);
    let plate = one(&plate);
    assert_eq!(plate.validity(), Validity::Closed);
    let sagitta = 1.0 - (PI / 32.0).cos();
    near(plate.deviation(), sagitta, sagitta * 0.05);

    let fit = check(&plate, &IDENTITY, &bar(1.0, 24, 1.6), &rotate_z(3.0));
    assert_eq!(fit.class, Class::Unresolved);
    assert_eq!(fit.reason, Some(Reason::Approximation));
    near(fit.area(), 2.0 * PI * 1.6, 0.6);

    // Divided the same, it touches all around, and only as far as the triangles are right.
    let same = check(&plate, &IDENTITY, &bar(1.0, 32, 1.6), &IDENTITY);
    assert_eq!(same.class, Class::Touching, "{same:?}");
    near(same.area(), 2.0 * PI * 1.6, 0.05);
    assert!(!same.is_certain(&settings));

    // Clearly smaller and clearly larger ones are told apart.
    let loose = check(&plate, &IDENTITY, &bar(0.95, 24, 1.6), &IDENTITY);
    assert_eq!(loose.class, Class::WithinTolerance);
    near(loose.separation, 0.05, loose.uncertainty + 1e-9);
    let tight = check(&plate, &IDENTITY, &bar(1.1, 24, 1.6), &IDENTITY);
    assert_eq!(tight.class, Class::Overlapping);
    let volume = tight.overlap.unwrap().volume.unwrap().value;
    near(volume, PI * 0.21 * 1.6, 0.06);

    // A bar lying on a plate.
    let lying = mul(&translate(0.0, 4.0, 1.6 + 1.0), &rotate_x(90.0));
    let found = check(&plate, &IDENTITY, &bar(1.0, 32, 6.0), &lying);
    assert_eq!(found.class, Class::Touching, "{found:?}");
    let ContactShape::Line { length, .. } = &found.contacts[0].shape else {
        panic!("a line, not {:?}", found.contacts);
    };
    // From -2 to 4, over the hole of diameter 2.
    near(*length, 4.0, 0.02);

    let stated = bar(1.0, 24, 1.6).with_deviation(0.02).unwrap();
    near(stated.deviation(), 0.02, 1e-6);
}

#[test]
fn an_open_surface_is_reported_and_not_guessed() {
    let mut lidless = block_mesh([0.0; 3], [10.0; 3]);
    lidless.indices.truncate(lidless.indices.len() - 6);
    let open = one(&lidless);
    assert!(matches!(open.validity(), Validity::Open { edges } if edges > 0));
    let small = block([4.0; 3], [6.0; 3]);
    for (at, class) in [
        // In it, which may be its material.
        (IDENTITY, Class::Unresolved),
        // Touching it.
        (translate(6.0, 0.0, 0.0), Class::Unresolved),
        // Outside, where nothing is open to doubt.
        (translate(6.05, 0.0, 0.0), Class::WithinTolerance),
        (translate(16.0, 0.0, 0.0), Class::Separated),
    ] {
        let found = check(&open, &IDENTITY, &small, &at);
        assert_eq!(found.class, class, "{found:?}");
        let is_open = class == Class::Unresolved;
        assert_eq!(found.reason, is_open.then_some(Reason::OpenSurface));
    }
    let beside = check(&open, &IDENTITY, &small, &translate(6.0, 0.0, 0.0));
    near(beside.area(), 4.0, 1e-3);
}

#[test]
fn triangles_wound_either_way_still_bound_a_body() {
    let mut mixed = block_mesh([0.0; 3], [10.0; 3]);
    for (k, t) in mixed.indices.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        if k % 3 == 0 {
            t.swap(1, 2);
        }
    }
    let mixed = one(&mixed);
    assert_eq!(mixed.validity(), Validity::Rewound);
    let on_top = check(&mixed, &IDENTITY, &cube(), &translate(5.0, 0.0, 10.0));
    assert_eq!(on_top.class, Class::Touching, "{on_top:?}");
    near(on_top.area(), 50.0, 1e-3);
    let within = check(&mixed, &IDENTITY, &cube(), &translate(5.0, 0.0, 9.0));
    assert_eq!(within.class, Class::Overlapping);
    near(within.overlap.unwrap().volume.unwrap().value, 50.0, 1.5);

    let mut inside_out = block_mesh([0.0; 3], [10.0; 3]);
    for t in inside_out.indices.as_chunks_mut::<3>().0 {
        t.swap(1, 2);
    }
    assert!(one(&inside_out).contains([5.0; 3]));
    // A mirrored placement keeps the inside inside.
    let mesh = block_mesh([0.0; 3], [10.0; 3]);
    let mirrored = Geometry::from_meshes([(&mesh, &scale(-1.0, 1.0, 1.0))]).unwrap();
    assert!(mirrored.contains([-5.0, 5.0, 5.0]));
    assert!(!mirrored.contains([5.0, 5.0, 5.0]));
}

#[test]
fn unusable_input_is_refused() {
    let mesh = block_mesh([0.0; 3], [1.0; 3]);
    let refused = |p: &[V3], i: &[u32]| Geometry::new(p, i).unwrap_err();
    assert_eq!(refused(&[], &[]), GeometryError::Empty);
    assert_eq!(refused(&[[0.0; 3]; 3], &[0, 1, 2]), GeometryError::Empty);
    assert_eq!(refused(&[[0.0; 3]; 3], &[0, 1, 3]), GeometryError::Index);
    let endless = [[0.0; 3], [f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0]];
    assert_eq!(refused(&endless, &[0, 1, 2]), GeometryError::NotFinite);
    assert_eq!(
        one(&mesh).with_faces(&[1]).unwrap_err(),
        GeometryError::Faces
    );

    let settings = Settings::default();
    let large = scale(2.0, 2.0, 2.0);
    assert!(check_pair(&cube(), &large, &cube(), &IDENTITY, &settings).is_none());
    for wrong in [
        Settings {
            touch: 0.0,
            ..settings
        },
        Settings {
            gap: 0.0001,
            ..settings
        },
        Settings {
            gap: f64::NAN,
            ..settings
        },
    ] {
        assert!(!wrong.is_valid());
        assert_eq!(Assembly::new(wrong).unwrap_err(), AssemblyError::Settings);
    }
}

#[test]
fn surfaces_leave_out_seams_and_take_the_numbers_of_the_host() {
    let sides = |g: &Geometry| {
        let mut all: Vec<Surface> = (0..g.triangle_count())
            .filter_map(|t| g.surface_of(t))
            .collect();
        all.sort_unstable();
        all.dedup();
        all.len()
    };
    assert_eq!(sides(&cube()), 6);
    // Two ends and one round wall.
    assert_eq!(sides(&bar(2.0, 32, 5.0)), 3);

    let count = cube().triangle_count();
    let faces: Vec<u64> = (0..count as u64).map(|t| 100 + t / 6).collect();
    let named = cube().with_faces(&faces).unwrap();
    assert_eq!(named.surface_of(0), Some(Surface::Supplied(100)));
    assert_eq!(named.triangles_of(Surface::Supplied(100)).count(), 6);
}

#[test]
fn a_plate_with_many_holes_is_closed_and_has_one_surface_on_top() {
    let mut rings = vec![vec![[0.0, 0.0], [125.0, 0.0], [125.0, 125.0], [0.0, 125.0]]];
    for k in 0..625 {
        let (x, y) = (f64::from(k % 25) * 5.0, f64::from(k / 25) * 5.0);
        rings.push(circle([x + 4.0, y + 4.0], 0.5, 24));
    }
    let mut mesh = Mesh::new("plate", 0);
    mesh.prism(&rings, 0.0, 1.6);
    let plate = one(&mesh);
    // Such faces are divided into parts whose borders have corners that the walls have not.
    assert_eq!(plate.validity(), Validity::Closed);
    let mut on_top: Vec<Surface> = (0..plate.triangle_count())
        .filter(|&t| plate.triangle(t).unwrap().iter().all(|p| p[2] > 1.59))
        .filter_map(|t| plate.surface_of(t))
        .collect();
    on_top.sort_unstable();
    on_top.dedup();
    assert_eq!(on_top.len(), 1);
}

/// A row of cubes 20 mm apart with one that touches the first.
fn row(settings: Settings) -> Assembly {
    let part = Arc::new(cube());
    let mut assembly = Assembly::new(settings).unwrap();
    for i in 0..5_u32 {
        let at = translate(20.0 * f64::from(i), 0.0, 0.0);
        assembly
            .insert(u64::from(i) + 1, 1, Arc::clone(&part), at)
            .unwrap();
    }
    assembly
        .insert(9, 1, part, translate(10.0, 0.0, 0.0))
        .unwrap();
    assembly
}

fn go(assembly: &mut Assembly) -> pcb_scene3d::contact::Report {
    assembly.check(&|_| true)
}

#[test]
fn an_assembly_checks_again_only_what_moved() {
    let mut assembly = row(Settings::default());
    let first = go(&mut assembly);
    assert!(first.is_finished());
    // Body 9 fills the space between 1 and 2.
    assert_eq!((first.pairs.len(), first.computed), (2, 2));
    assert_eq!(first.count(Class::Touching), 2);
    assert_eq!(first.count(Class::Separated), 13);
    assert_eq!(first.bodies.len(), 6);
    let kept = first.pair(9, 1).unwrap().clone();
    assert_eq!(kept.bodies, [1, 9]);
    near(kept.area(), 100.0, 1e-3);
    assert!(assembly.is_current(&kept));

    // The same again takes nothing.
    let again = go(&mut assembly);
    assert_eq!(again.computed, 0);
    assert_eq!(again.pairs, first.pairs);
    let is_shared = |(a, b)| Arc::ptr_eq(a, b);
    assert!(first.pairs.iter().zip(&again.pairs).all(is_shared));

    // Turned about the axis through its middle, and into the space after body 3.
    let turned = mul(&translate(50.0, 10.0, 0.0), &rotate_z(-90.0));
    assembly.set_pose(9, turned).unwrap();
    assert!(!assembly.is_current(&kept));
    let moved = go(&mut assembly);
    let pairs: Vec<_> = moved.pairs.iter().map(|p| (p.bodies, p.class)).collect();
    assert_eq!(
        pairs,
        [([3, 9], Class::Touching), ([4, 9], Class::Touching)]
    );

    // A pair that did not move keeps its result while another one is computed.
    assembly.set_pose(1, translate(0.0, 0.5, 0.0)).unwrap();
    assembly.set_pose(2, translate(10.0, 0.0, 0.0)).unwrap();
    let last = go(&mut assembly);
    assert_eq!((last.pairs.len(), last.computed), (3, 1));
    assert_eq!(last.pair(3, 9), moved.pair(3, 9));
    near(last.pair(1, 2).unwrap().area(), 95.0, 1e-3);

    assembly.remove(9).unwrap();
    assert_eq!(go(&mut assembly).pairs.len(), 1);
    assert_eq!(assembly.remove(9), Err(AssemblyError::Unknown(9)));
}

#[test]
fn another_gap_uses_the_distances_that_are_known() {
    let mut assembly = row(Settings::default());
    assembly.set_pose(9, translate(10.05, 0.0, 0.0)).unwrap();
    let narrow = go(&mut assembly);
    // 0.05 from body 1, and as deep in body 2.
    assert_eq!(narrow.count(Class::WithinTolerance), 1);
    assert_eq!(narrow.count(Class::Overlapping), 1);
    let with = |gap: f64| Settings {
        gap,
        ..Settings::default()
    };
    assembly.set_settings(with(0.02)).unwrap();
    let less = go(&mut assembly);
    assert_eq!((less.computed, less.count(Class::WithinTolerance)), (0, 0));
    assembly.set_settings(with(10.0)).unwrap();
    let more = go(&mut assembly);
    // The row itself, 10 mm from one to the next: four pairs.
    assert_eq!(more.count(Class::WithinTolerance), 1 + 4);
    let fresh = {
        let mut fresh = row(with(10.0));
        fresh.set_pose(9, translate(10.05, 0.0, 0.0)).unwrap();
        go(&mut fresh)
    };
    assert_eq!(fresh.pairs, more.pairs);
    let fine = Settings {
        touch: 0.06,
        gap: 0.1,
    };
    assembly.set_settings(fine).unwrap();
    let coarse = go(&mut assembly);
    assert_eq!(coarse.count(Class::Touching), 2, "{:?}", coarse.pairs);
}

#[test]
fn a_stopped_check_goes_on_where_it_was() {
    let mut assembly = row(Settings::default());
    let calls = AtomicUsize::new(0);
    let stopped = assembly.check(&|progress| {
        assert!(progress.done <= progress.total && progress.total == 2);
        calls.fetch_add(1, Ordering::Relaxed);
        false
    });
    assert!(calls.load(Ordering::Relaxed) > 0);
    assert!(!stopped.is_finished());
    assert_eq!((stopped.pairs.len(), stopped.pending.len()), (0, 2));
    let rest = go(&mut assembly);
    assert!(rest.is_finished());
    assert_eq!(rest.pairs, go(&mut row(Settings::default())).pairs);
}

/// PV-CONTACT-7.1: a pair that needs more than one share of time does not begin anew for ever.
#[test]
fn a_check_in_shares_ends_with_the_same_result() {
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    let round = Arc::new(bar(3.0, 40, 5.0));
    for id in 1..=3_u32 {
        let at = translate(0.0, 0.0, 5.0 * f64::from(id));
        assembly
            .insert(id.into(), 1, Arc::clone(&round), at)
            .unwrap();
    }
    let asked = AtomicUsize::new(0);
    let whole = assembly.check(&|_| {
        asked.fetch_add(1, Ordering::Relaxed);
        true
    });
    assert!(asked.load(Ordering::Relaxed) > 2 * whole.pairs.len());
    for id in 1..=3 {
        assembly.replace(id, 2, Arc::clone(&round)).unwrap();
        assembly.replace(id, 1, Arc::clone(&round)).unwrap();
    }
    let mut calls = 1;
    let mut report = assembly.check_some(1);
    while !report.is_finished() && calls < 100 {
        report = assembly.check_some(1);
        calls += 1;
    }
    assert!(report.is_finished() && calls > 1, "{calls}");
    assert_eq!(report.pairs, whole.pairs);
}

/// PV-CONTACT-5.8: every body touches the next, and 1 to 3 and 4 to 5 are one part each.
#[test]
fn bodies_of_one_group_are_not_checked_with_each_other() {
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    let part = Arc::new(cube());
    for id in 1..=6_u32 {
        let at = translate(10.0 * f64::from(id), 0.0, 0.0);
        let own = Arc::clone(&part);
        assembly.insert(id.into(), 1, own, at).unwrap();
    }
    for (id, group) in [(1, 7), (2, 7), (3, 7), (4, 8), (5, 8)] {
        assembly.set_group(id, Some(group)).unwrap();
    }
    // One without geometry makes no pair, whether asked for or not.
    assembly.insert_unavailable(20, 1, "no model").unwrap();
    assembly.set_group(20, Some(7)).unwrap();
    assert_eq!(
        assembly.set_group(30, Some(7)),
        Err(AssemblyError::Unknown(30))
    );
    assert_eq!((assembly.group(5), assembly.group(6)), (Some(8), None));

    let report = go(&mut assembly);
    let bodies = |report: &pcb_scene3d::contact::Report| -> Vec<_> {
        report.pairs.iter().map(|p| p.bodies).collect()
    };
    assert_eq!(bodies(&report), [[3, 4], [5, 6]]);
    // Three pairs within the first group and one within the second, of 15.
    assert_eq!((report.left_out, report.count(Class::Separated)), (4, 9));
    assert!(report.is_left_out(2, 1) && report.is_left_out(4, 5));
    assert!(!report.is_left_out(3, 4) && !report.is_left_out(1, 6));
    assert!(!report.is_left_out(6, 6) && !report.is_left_out(1, 30));
    assert_eq!(report.bodies[0].group, Some(7));

    // One group against the rest, of which nothing has to be computed again.
    assembly.set_scope(Scope::Group(7));
    let one = go(&mut assembly);
    assert_eq!((bodies(&one), one.computed), (vec![[3, 4]], 0));
    assert_eq!((one.left_out, one.count(Class::Separated)), (6, 8));
    assert!(one.is_left_out(5, 6) && one.is_left_out(1, 2));
    assembly.set_scope(Scope::Group(99));
    let none = go(&mut assembly);
    assert_eq!((none.pairs.len(), none.left_out), (0, 15));
    assert!(none.is_finished());
}

/// PV-CONTACT-5.9
#[test]
fn another_group_or_scope_computes_only_what_was_not_known() {
    let mut assembly = row(Settings::default());
    assembly.set_group(9, Some(1)).unwrap();
    assembly.set_group(1, Some(1)).unwrap();
    assembly.set_scope(Scope::Group(1));
    let first = go(&mut assembly);
    assert_eq!((first.pairs.len(), first.computed), (1, 1));
    assembly.set_group(9, None).unwrap();
    assembly.set_scope(Scope::All);
    let all = go(&mut assembly);
    assert_eq!((all.pairs.len(), all.computed), (2, 1));
    assert_eq!(all.pairs, go(&mut row(Settings::default())).pairs);
    assert!(all.left_out == 0 && all.pair(1, 9).is_some());

    // What moved while it was left out is computed anew.
    assembly.set_group(9, Some(1)).unwrap();
    assembly.set_pose(1, translate(0.0, 5.0, 0.0)).unwrap();
    assert_eq!(go(&mut assembly).computed, 0);
    assembly.set_group(9, None).unwrap();
    let moved = go(&mut assembly);
    assert_eq!(moved.computed, 1);
    near(moved.pair(1, 9).unwrap().area(), 50.0, 1e-3);
}

#[test]
fn references_end_with_the_geometry_they_name() {
    let mut assembly = row(Settings::default());
    let report = go(&mut assembly);
    let contact = &report.pair(1, 9).unwrap().contacts[0];
    let [of_1, of_9] = contact.surfaces;
    assert_eq!((of_1.body, of_9.body), (1, 9));
    let triangles = assembly.triangles(&of_1).unwrap();
    assert_eq!(triangles.len(), 2);
    assert!(triangles.contains(&of_1.triangle));

    // Moving keeps the surfaces.
    assembly.set_pose(1, translate(0.0, 0.0, 40.0)).unwrap();
    assert!(assembly.triangles(&of_1).is_ok());

    let thin = Arc::new(block([0.0; 3], [10.0, 10.0, 1.0]));
    assert_eq!(
        assembly.replace(1, 1, Arc::clone(&thin)),
        Err(AssemblyError::SameRevision(1))
    );
    assembly.replace(1, 2, thin).unwrap();
    assert_eq!(assembly.triangles(&of_1), Err(Stale::Revision { now: 2 }));
    assert!(assembly.triangles(&of_9).is_ok());
    assembly.set_pose(1, IDENTITY).unwrap();
    let after = go(&mut assembly);
    assert_eq!(after.pair(1, 9).unwrap().revisions, [2, 1]);
    near(after.pair(1, 9).unwrap().area(), 10.0, 1e-3);
    assembly.remove(1).unwrap();
    assert_eq!(assembly.triangles(&of_1), Err(Stale::Body));
}

#[test]
fn a_body_without_geometry_is_named_in_the_report() {
    let mut assembly = row(Settings::default());
    assembly
        .insert_unavailable(30, 4, "the model file is missing")
        .unwrap();
    let report = go(&mut assembly);
    let missing = report.bodies.iter().find(|b| b.body == 30).unwrap();
    assert_eq!(missing.revision, 4);
    assert_eq!(
        missing.geometry,
        Err("the model file is missing".to_owned())
    );
    assert!(report.pairs.iter().all(|p| !p.bodies.contains(&30)));
    assert_eq!(
        assembly.insert_unavailable(30, 1, "again"),
        Err(AssemblyError::Taken(30))
    );
    assert_eq!(
        assembly.set_pose(1, scale(2.0, 1.0, 1.0)),
        Err(AssemblyError::Pose)
    );
}

#[test]
fn a_pair_on_its_own_and_one_in_an_assembly_agree() {
    let mut assembly = row(Settings::default());
    let report = go(&mut assembly);
    for pair in &report.pairs {
        let [a, b] = pair.bodies;
        assert_eq!(assembly.check_pair(b, a).as_ref(), Some(&**pair));
    }
    let apart = assembly.check_pair(1, 5).unwrap();
    assert_eq!(apart.class, Class::Separated);
    near(apart.separation, 70.0, 1e-9);
    assert!(assembly.check_pair(1, 1).is_none());
    assert!(assembly.check_pair(1, 77).is_none());
}

#[test]
fn an_area_with_a_round_rim_is_one_contact() {
    let mut mesh = Mesh::new("plate", 0);
    let square = vec![[-27.0, -17.0], [27.0, -17.0], [27.0, 17.0], [-27.0, 17.0]];
    let holes = [[-22.0, -12.0], [22.0, -12.0], [22.0, 12.0], [-22.0, 12.0]];
    let rings: Vec<_> = std::iter::once(square)
        .chain(holes.map(|at| circle(at, 1.6, 48)))
        .collect();
    mesh.prism(&rings, 0.0, 1.6);
    let plate = one(&mesh);
    let mut mesh = Mesh::new("ring", 0);
    let ring = [2.5, 1.5].map(|radius| circle([0.0; 2], radius, 32));
    mesh.prism(&ring, 0.0, 4.0);
    let ring = one(&mesh);
    for [x, y] in holes {
        let found = check(
            &plate,
            &translate(0.0, 0.0, 6.0),
            &ring,
            &translate(x, y, 2.0),
        );
        let [contact] = found.contacts.as_slice() else {
            panic!("one contact, not {:?}", found.contacts);
        };
        assert!(matches!(contact.shape, ContactShape::Face { .. }));
    }
}

/// Swaps the winding of a mesh.
fn inverted(mut mesh: Mesh) -> Mesh {
    for t in mesh.indices.as_chunks_mut::<3>().0 {
        t.swap(1, 2);
    }
    mesh
}

fn joined(meshes: &[Mesh]) -> Geometry {
    Geometry::from_meshes(meshes.iter().map(|m| (m, &IDENTITY))).unwrap()
}

/// PV-CONTACT-4.2: the grid is laid where the overlap is, however large the bodies around it are.
#[test]
fn a_small_overlap_of_large_bodies_has_its_volume() {
    let board = block([-75.0, -75.0, 0.0], [75.0, 75.0, 1.6]);
    // A tray over the board, with one boss that is a little too long.
    let boss = |x: f64, y: f64| {
        joined(&[
            block_mesh([-80.0, -80.0, 5.0], [80.0, 80.0, 6.0]),
            block_mesh([-80.0, -80.0, -4.0], [-78.0, 80.0, 5.0]),
            block_mesh([x, y, 1.1], [x + 1.0, y + 1.0, 5.0]),
        ])
    };
    for k in 0..40 {
        let k = f64::from(k);
        let (x, y) = (-71.0 + 3.53 * k, 62.0 - 3.117 * k);
        let found = check(&board, &IDENTITY, &boss(x, y), &IDENTITY);
        assert_eq!(found.class, Class::Overlapping);
        let overlap = found.overlap.unwrap();
        near(overlap.volume.unwrap().value, 0.5, 0.05);
        near(overlap.thickness, 0.5, 0.01);
    }
    let rod = block([-150.0, -0.5, -0.5], [150.0, 0.5, 0.5]);
    for k in 0..40 {
        let way = -120.0 + 6.07 * f64::from(k);
        let other = mul(&rotate_z(135.0), &translate(way, 11.3, 0.0));
        let found = check(&rod, &rotate_z(45.0), &rod, &other);
        assert_eq!(found.class, Class::Overlapping);
        let overlap = found.overlap.unwrap();
        near(overlap.volume.unwrap().value, 1.0, 0.1);
        near(overlap.thickness, 1.0, 0.02);
    }
    // Wholly within the board, so that no surfaces cross.
    let loose = joined(&[
        block_mesh([-80.0, -80.0, 5.0], [80.0, 80.0, 6.0]),
        block_mesh([31.3, 20.1, 0.5], [31.8, 20.6, 1.0]),
    ]);
    let found = check(&loose, &IDENTITY, &board, &IDENTITY);
    assert_eq!(found.class, Class::Overlapping);
    near(found.overlap.unwrap().volume.unwrap().value, 0.125, 0.01);
}

/// PV-CONTACT-4.2: sheets seen from their side lie between the columns of a grid.
#[test]
fn thin_overlaps_at_several_depths_have_their_volume() {
    let a = joined(&[
        block_mesh([0.0; 3], [1.0; 3]),
        block_mesh([2.0, 1.5, 0.0], [3.0, 2.5, 1.0]),
    ]);
    let b = joined(&[
        block_mesh([-1.0, 0.0, 0.0], [0.003, 1.0, 1.0]),
        block_mesh([1.0, 1.5, 0.0], [2.003, 2.5, 1.0]),
    ]);
    for view in views() {
        let overlap = check(&a, &view, &b, &view).overlap.unwrap();
        near(overlap.thickness, 0.003, 1e-5);
        if view == IDENTITY {
            near(overlap.volume.unwrap().value, 0.006, 1e-4);
        }
    }
}

/// PV-CONTACT-1.2: each solid of a body has its material on the inside, whichever way it is wound.
#[test]
fn a_solid_wound_inside_out_beside_another_has_its_material() {
    let large = block_mesh([0.0; 3], [10.0; 3]);
    let small = block_mesh([20.0, 0.0, 0.0], [25.0, 5.0, 5.0]);
    for meshes in [
        [large.clone(), inverted(small.clone())],
        [inverted(small.clone()), large.clone()],
        [inverted(large.clone()), small.clone()],
        [inverted(large.clone()), inverted(small.clone())],
    ] {
        let both = joined(&meshes);
        assert_eq!(both.validity(), Validity::Closed);
        assert!(both.contains([5.0; 3]) && both.contains([22.0, 2.0, 2.0]));
        assert!(!both.contains([15.0, 2.0, 2.0]));
        let chip = block([0.0; 3], [2.0, 2.0, 1.0]);
        let at = |z: f64| check(&both, &IDENTITY, &chip, &translate(21.0, 1.0, z));
        assert_eq!(at(2.0).class, Class::Overlapping);
        let sunk = at(4.5).overlap.unwrap();
        near(sunk.thickness, 0.5, 0.01);
        near(sunk.volume.unwrap().value, 2.0, 0.05);
        let on_top = at(5.0);
        assert_eq!(on_top.class, Class::Touching, "{on_top:?}");
        near(on_top.area(), 4.0, 1e-3);
        assert_eq!(on_top.contacts.len(), 1);
    }
    // A void stays one, also when all of the body is turned inside out or another solid lies beside it.
    let void = block_mesh([3.0; 3], [7.0; 3]);
    for meshes in [
        vec![large.clone(), inverted(void.clone())],
        vec![inverted(large.clone()), void.clone()],
        vec![large, inverted(void), inverted(small)],
    ] {
        let body = joined(&meshes);
        assert!(body.contains([1.0; 3]) && !body.contains([5.0; 3]));
    }
}

/// PV-CONTACT-2.5: only the surfaces that take part make a fit uncertain.
#[test]
fn a_coarse_hole_elsewhere_does_not_make_a_flat_overlap_uncertain() {
    let square = vec![[-30.0, -30.0], [30.0, -30.0], [30.0, 30.0], [-30.0, 30.0]];
    let plate = |holes: &[Vec<[f64; 2]>]| {
        let mut mesh = Mesh::new("plate", 0);
        let rings: Vec<_> = std::iter::once(square.clone())
            .chain(holes.iter().cloned())
            .collect();
        mesh.prism(&rings, 0.0, 1.6);
        one(&mesh)
    };
    let foot = bar(3.0, 48, 5.0);
    for holes in [
        vec![],
        vec![circle([25.0, 25.0], 3.0, 16)],
        vec![circle([25.0, 25.0], 3.0, 8)],
    ] {
        let at = translate(-20.0, -20.0, 1.56);
        let found = check(&plate(&holes), &IDENTITY, &foot, &at);
        assert_eq!(found.class, Class::Overlapping, "{found:?}");
        near(found.overlap.unwrap().thickness, 0.04, 1e-4);
    }
}

/// PV-CONTACT-2.6: a round fit beside the nearest place counts too.
#[test]
fn a_flat_gap_is_not_certain_when_a_round_fit_beside_it_is_finer() {
    let settings = Settings::default();
    let square = |half: f64| {
        let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
        corners.map(|p: [f64; 2]| p.map(|v| v * half)).to_vec()
    };
    let pinned = |pin: Vec<[f64; 2]>, hole: Vec<[f64; 2]>| {
        let mut plate = Mesh::new("plate", 0);
        plate.prism(&[square(5.0), hole], 0.0, 1.6);
        let (mut pin_mesh, mut flange) = (Mesh::new("pin", 0), Mesh::new("flange", 0));
        pin_mesh.prism(&[pin], 0.2, 1.6);
        flange.prism(&[square(3.0)], 1.6, 2.6);
        (one(&plate), joined(&[pin_mesh, flange]))
    };
    let round = pinned(circle([0.0; 2], 1.03, 16), circle([0.0; 2], 1.05, 16));
    let flat = pinned(square(1.03), square(1.05));
    for (up, class) in [(0.01, Class::WithinTolerance), (0.0, Class::Touching)] {
        for ((plate, pin), is_certain) in [(&round, false), (&flat, true)] {
            let found = check(plate, &IDENTITY, pin, &translate(0.0, 0.0, up));
            assert_eq!(found.class, class);
            near(found.separation, up, 1e-6);
            assert_eq!(found.is_certain(&settings), is_certain, "{up}: {found:?}");
        }
    }
    // The wall of a round foot stands across the plate, which its rounding does not bring nearer.
    let plate = block([-5.0, -5.0, 0.0], [5.0, 5.0, 1.0]);
    for up in [0.0, 0.05] {
        let found = check(
            &plate,
            &IDENTITY,
            &bar(1.0, 16, 2.0),
            &translate(0.0, 0.0, 1.0 + up),
        );
        assert!(found.is_certain(&settings), "{found:?}");
    }
}

/// PV-CONTACT-2.4: a sheet has no material that could be in the other body.
#[test]
fn an_open_surface_within_a_body_is_not_an_overlap() {
    let mut lidless = block_mesh([4.0; 3], [6.0; 3]);
    lidless.indices.truncate(lidless.indices.len() - 6);
    let open = one(&lidless);
    for found in [
        check(&cube(), &IDENTITY, &open, &IDENTITY),
        check(&open, &IDENTITY, &cube(), &IDENTITY),
    ] {
        assert_eq!(found.class, Class::Unresolved);
        assert_eq!(found.reason, Some(Reason::OpenSurface));
        assert_eq!(found.overlap, None);
        near(found.separation, 4.0, 1e-6);
    }
}

/// PV-CONTACT-3.3: where the surfaces of an unresolved pair cross is a line.
#[test]
fn an_open_surface_through_a_body_is_marked_along_its_outline() {
    // A post without one of its walls.
    let mut post = block_mesh([4.0, 4.0, 5.0], [6.0, 6.0, 15.0]);
    post.indices.truncate(post.indices.len() - 6);
    for view in views() {
        let found = check(&cube(), &view, &one(&post), &view);
        assert_eq!(found.reason, Some(Reason::OpenSurface));
        let lengths = found.contacts.iter().map(|c| match &c.shape {
            ContactShape::Line { length, .. } => *length,
            shape => panic!("a line, not {shape:?}"),
        });
        near(lengths.sum(), 6.0, 0.01);
        assert_eq!(found.contacts.len(), 3);
    }
}

/// PV-CONTACT-3.3: only a strip narrower than `touch` is a line, however far apart the areas lie.
#[test]
fn small_areas_far_apart_on_one_surface_are_faces() {
    let ring = vec![
        [0.0, 0.0],
        [100.2, 0.0],
        [100.2, 10.0],
        [100.0, 10.0],
        [100.0, 1.0],
        [0.2, 1.0],
        [0.2, 10.0],
        [0.0, 10.0],
    ];
    let mut arms = Mesh::new("arms", 0);
    arms.prism(&[ring], 0.0, 5.0);
    let arms = one(&arms);
    // The two ends as one face, as a host may name them.
    let faces: Vec<u64> = (0..arms.triangle_count())
        .map(|t| {
            let is_end = arms.triangle(t).unwrap().iter().all(|p| p[1] > 9.99);
            if is_end { 1 } else { 100 + t as u64 }
        })
        .collect();
    let arms = arms.with_faces(&faces).unwrap();
    let across = block([0.0, 10.0, 2.0], [100.2, 11.0, 2.2]);
    for view in views() {
        let found = check(&arms, &view, &across, &view);
        assert_eq!(found.class, Class::Touching);
        let [contact] = found.contacts.as_slice() else {
            panic!("one contact, not {:?}", found.contacts);
        };
        assert!(matches!(contact.shape, ContactShape::Face { .. }));
        near(found.area(), 0.08, 1e-3);
    }
}

/// PV-CONTACT-1.5: what the host states holds in whichever order the geometry is made.
#[test]
fn a_stated_deviation_stays_when_faces_are_named() {
    let round = || bar(1.0, 24, 1.6);
    let faces = vec![7; round().triangle_count()];
    let before = round().with_deviation(0.02).unwrap().with_faces(&faces);
    let after = round().with_faces(&faces).unwrap().with_deviation(0.02);
    near(before.unwrap().deviation(), 0.02, 1e-6);
    near(after.unwrap().deviation(), 0.02, 1e-6);
}

/// PV-CONTACT-1.1: also when another mesh of the body has a corner with that number.
#[test]
fn an_index_past_the_end_of_one_mesh_is_refused() {
    let (mut wrong, right) = (
        block_mesh([0.0; 3], [1.0; 3]),
        block_mesh([2.0; 3], [3.0; 3]),
    );
    wrong.indices[4] = wrong.positions.len() as u32;
    let made = |meshes: [&Mesh; 2]| Geometry::from_meshes(meshes.map(|m| (m, &IDENTITY)));
    assert_eq!(made([&wrong, &right]).unwrap_err(), GeometryError::Index);
    assert_eq!(made([&right, &wrong]).unwrap_err(), GeometryError::Index);
}

/// A ball of radius 1 around the origin whose first triangles are those at its top.
fn ball(segments: u32) -> Geometry {
    let rings = segments / 2;
    let point = |ring: u32, k: u32| {
        let (down, around) = (
            PI * f64::from(ring) / f64::from(rings),
            2.0 * PI * f64::from(k % segments) / f64::from(segments),
        );
        let wide = if ring == rings { 0.0 } else { down.sin() };
        [wide * around.cos(), wide * around.sin(), down.cos()]
    };
    let mut positions = Vec::new();
    for ring in 0..rings {
        for k in 0..segments {
            let [a, b] = [point(ring, k), point(ring, k + 1)];
            let [c, d] = [point(ring + 1, k), point(ring + 1, k + 1)];
            if ring > 0 {
                positions.extend([a, d, b]);
            }
            if ring + 1 < rings {
                positions.extend([a, c, d]);
            }
        }
    }
    let indices: Vec<u32> = (0..positions.len() as u32).collect();
    Geometry::new(&positions, &indices).unwrap()
}

/// PV-CONTACT-2.3: a body in the material overlaps it, also when all that is near the skin is so fine
/// that it lies on it.
#[test]
fn a_ball_that_touches_the_skin_from_inside_overlaps() {
    for segments in [64, 128] {
        let ball = ball(segments);
        assert_eq!(ball.validity(), Validity::Closed);
        let found = check(&cube(), &IDENTITY, &ball, &translate(5.0, 5.0, 9.0));
        assert_eq!(found.class, Class::Overlapping, "{segments}");
        near(found.overlap.unwrap().thickness, 2.0, 0.01);
    }
}

/// Numbers that look random and are the same on every run.
struct Numbers(u64);

impl Numbers {
    /// One of `0..below`.
    fn next(&mut self, below: i32) -> i32 {
        self.0 = (self.0)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % below as u64) as i32
    }
}

/// Steps of random height, 1 mm wide, as a body and as the lowest corners of the unit cubes in it.
fn stairs(numbers: &mut Numbers) -> (Geometry, Vec<[i32; 3]>) {
    let heights: Vec<i32> = (0..=numbers.next(4)).map(|_| 1 + numbers.next(4)).collect();
    let deep = 1 + numbers.next(3);
    let mut ring = vec![[0, 0], [heights.len() as i32, 0]];
    for (i, &h) in heights.iter().enumerate().rev() {
        let i = i as i32;
        // Two steps of one height have no corner between them.
        if ring.last() == Some(&[i + 1, h]) {
            ring.pop();
        } else {
            ring.push([i + 1, h]);
        }
        ring.push([i, h]);
    }
    let ring = ring.iter().map(|p| p.map(f64::from)).collect();
    let mut mesh = Mesh::new("stairs", 0);
    mesh.prism(&[ring], 0.0, f64::from(deep));
    let cells = heights
        .iter()
        .enumerate()
        .flat_map(|(i, &h)| (0..h).flat_map(move |j| (0..deep).map(move |k| [i as i32, j, k])));
    (one(&mesh), cells.collect())
}

/// Class, gap, area and volume of bodies made of unit cubes, against those counted cube by cube.
#[test]
fn stairs_in_random_places_agree_with_their_unit_cubes() {
    let settings = Settings::default();
    let mut numbers = Numbers(85);
    let mut seen = [0; 4];
    for round in 0..400 {
        let (a, cells_a) = stairs(&mut numbers);
        let (b, cells_b) = stairs(&mut numbers);
        // The second one upside down, at whole millimetres and up to a twentieth beside them.
        let whole = [0, 1, 2].map(|_| numbers.next(9) - 4);
        let shift = [0.0, 0.0005, -0.0005, 0.003, -0.003, 0.05, -0.05][numbers.next(7) as usize];
        let mut moved = [whole[0].into(), f64::from(whole[1]) + 5.0, whole[2].into()];
        moved[round % 3] += shift;
        let over = mul(&translate(moved[0], moved[1], moved[2]), &rotate_x(180.0));
        let (mut gap, mut volume, mut depth, mut area) = (f64::INFINITY, 0.0, 0.0_f64, 0.0);
        for p in &cells_a {
            for q in &cells_b {
                let low = [
                    f64::from(q[0]) + moved[0],
                    moved[1] - f64::from(q[1]) - 1.0,
                    moved[2] - f64::from(q[2]) - 1.0,
                ];
                // How far the two reach over each other along each axis, negative for a gap.
                let over: V3 = std::array::from_fn(|i| {
                    let d = low[i] - f64::from(p[i]);
                    1.0 - d.abs()
                });
                let away = over.map(|v| (-v).max(0.0));
                gap = away.iter().map(|v| v * v).sum::<f64>().sqrt().min(gap);
                let least = over.into_iter().fold(f64::INFINITY, f64::min);
                if least > 1e-9 {
                    volume += over.iter().product::<f64>();
                    depth = depth.max(least);
                }
                if over.iter().filter(|v| v.abs() < 1e-9).count() == 1
                    && over.iter().filter(|v| **v > 1e-9).count() == 2
                {
                    area += over.iter().filter(|v| **v > 1e-9).product::<f64>();
                }
            }
        }
        let class = if depth > settings.touch {
            Class::Overlapping
        } else if gap <= settings.touch {
            Class::Touching
        } else if gap <= settings.gap {
            Class::WithinTolerance
        } else {
            Class::Separated
        };
        let view = views()[round % 3];
        let found = check(&a, &view, &b, &mul(&view, &over));
        assert_eq!(found.class, class, "{round}: {depth} {gap} {found:?}");
        match class {
            Class::Overlapping => {
                seen[0] += 1;
                let overlap = found.overlap.unwrap();
                near(overlap.volume.unwrap().value, volume, volume * 0.05);
                assert!(overlap.thickness > depth.min(1.0) * 0.95, "{round}");
            }
            Class::Touching => {
                seen[1] += 1;
                if shift == 0.0 {
                    near(found.area(), area, 0.01);
                }
            }
            Class::WithinTolerance | Class::Separated => {
                seen[2 + usize::from(class == Class::Separated)] += 1;
                near(found.separation, gap, 1e-6);
            }
            Class::Unresolved => panic!("{round}: {found:?}"),
        }
    }
    assert!(seen.iter().all(|n| *n > 5), "{seen:?}");
}

/// A large body with one part that dips into it, one buried in it, one on it, one over it and an open one.
fn six() -> pcb_scene3d::contact::Report {
    let mut open = block_mesh([2.0, 2.0, 0.0], [4.0, 4.0, 1.0]);
    open.indices.truncate(open.indices.len() - 6);
    let parts = [
        (cube(), IDENTITY),
        (block([0.0; 3], [2.0, 2.0, 1.0]), translate(1.0, 1.0, 9.7)),
        (block([0.0; 3], [4.0; 3]), translate(3.0, 3.0, 3.0)),
        (block([0.0; 3], [2.0; 3]), translate(-2.0, 4.0, 4.0)),
        (block([0.0; 3], [2.0; 3]), translate(10.05, 4.0, 4.0)),
        (one(&open), translate(4.0, 4.0, 10.0)),
    ];
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    for (id, (geometry, pose)) in (1..).zip(parts) {
        assembly.insert(id, 1, Arc::new(geometry), pose).unwrap();
    }
    assembly.insert_unavailable(9, 1, "no file").unwrap();
    assembly.check(&|_| true)
}

/// PV-CONTACT-5.10
#[test]
fn the_worst_pair_comes_first_also_when_one_body_is_buried() {
    let report = six();
    let order: Vec<_> = (report.worst_first().iter())
        .map(|p| (p.bodies, p.class))
        .collect();
    assert_eq!(
        order,
        [
            ([1, 3], Class::Overlapping),
            ([1, 2], Class::Overlapping),
            ([1, 6], Class::Unresolved),
            ([1, 4], Class::Touching),
            ([1, 5], Class::WithinTolerance),
        ]
    );
}

/// PV-CONTACT-3.5
#[test]
fn a_pair_without_contact_has_an_area_of_plain_zero() {
    for pair in &six().pairs {
        assert!(pair.area().is_sign_positive(), "{:?}", pair.bodies);
    }
}

/// PV-CONTACT-5.11
#[cfg(feature = "serde")]
#[test]
fn a_report_survives_json_with_stable_names() {
    let mut report = six();
    let text = serde_json::to_string(&report).unwrap();
    let again: pcb_scene3d::contact::Report = serde_json::from_str(&text).unwrap();
    assert_eq!(again, report);
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    for (pair, saved) in report.pairs.iter().zip(json["pairs"].as_array().unwrap()) {
        assert_eq!(saved["class"], pair.class.name());
        assert_eq!(saved["reason"].as_str(), pair.reason.map(Reason::name));
    }
    let unavailable = serde_json::json!({ "kind": "unavailable", "reason": "no file" });
    assert_eq!(json["bodies"][6]["geometry"], unavailable);
    assert_eq!(json["bodies"][0]["geometry"]["kind"], "closed");
    assert_eq!(json["scope"]["kind"], "all");
    let touching = json["pairs"].as_array().unwrap();
    let touching = touching.iter().find(|p| p["class"] == "touching").unwrap();
    assert_eq!(touching["contacts"][0]["shape"]["kind"], "face");
    assert_eq!(touching["surfaces"][0]["surface"]["kind"], "inferred");

    report.scope = Scope::Group(7);
    let text = serde_json::to_string(&report.scope).unwrap();
    assert_eq!(text, r#"{"kind":"group","group":7}"#);
    for class in Class::WORST_FIRST {
        assert_eq!(serde_json::to_value(class).unwrap(), class.name());
    }
    for reason in [Reason::OpenSurface, Reason::Approximation] {
        assert_eq!(serde_json::to_value(reason).unwrap(), reason.name());
    }
}
