//! Cuts of small scenes against the shapes themselves, and what a frame reads for them.

use super::*;
use crate::scene3d::m32;
use ecad_field::{Plane, Transform};
use pcb_scene3d::Material;
use pcb_scene3d::math::IDENTITY;
use pcb_scene3d::mesh::Mesh;

#[test]
fn the_hatch_of_the_next_part_leans_the_other_way() {
    let of = |instance, component, index| {
        lean(MeshId {
            instance,
            component,
            index,
        })
    };
    assert_eq!(of(1, None, 0), of(1, None, 1));
    assert_ne!(of(1, None, 0), of(2, None, 0));
    // The first component on a board, and the next one.
    assert_ne!(of(1, None, 0), of(1, Some(0), 0));
    assert_ne!(of(1, Some(0), 0), of(1, Some(1), 0));
}

/// Upright bodies on each other: 10 mm wide with a hole up to z = 1, then 6 mm wide.
fn tower() -> Scene3dData {
    let ring = |r: f64| vec![[-r, -r], [r, -r], [r, r], [-r, r]];
    let mut data = Scene3dData::default();
    for (name, rings, low, high) in [
        ("foot", vec![ring(5.0), ring(2.0)], 0.0, 1.0),
        ("post", vec![ring(3.0)], 1.5, 4.0),
    ] {
        let mut mesh = Mesh::new(name, 0);
        mesh.prism(&rings, low, high);
        data.push(&mesh, &[], m32(&IDENTITY), None);
    }
    data
}

fn level(z: f64) -> Clip {
    Clip::new(Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap())
}

/// PV-FIELD-24.7
#[test]
fn a_level_cut_between_the_same_faces_keeps_its_buffers() {
    let data = tower();
    let mut cuts = Cuts::default();
    let mut face = |z: f64| {
        assert!(!cuts.update(Some(&level(z)), &data, None));
        assert_eq!(cuts.frame.caps.len(), 1);
        cuts.frame.caps[0].mesh().unwrap().clone()
    };
    let first = face(0.25);
    for z in [0.75, 0.1] {
        let next = face(z);
        assert!(Arc::ptr_eq(&first.vertices, &next.vertices), "{z}");
        assert!(Arc::ptr_eq(&first.indices, &next.indices));
        assert_eq!(next.bounds, ([-5.0, -5.0, z as f32], [5.0, 5.0, z as f32]));
        // The diagonals of the walls add no corners: eight around the hole and the outside.
        let area: f64 = (next.indices.as_chunks::<3>().0.iter())
            .map(|t| {
                let [a, b, c] = crate::scene3d::picking::face(&next, *t).unwrap();
                f64::from((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
            })
            .sum();
        assert!((area - (100.0 - 16.0)).abs() < 1e-3, "{area}");
    }
    let above = face(2.0);
    assert_eq!(&*above.name, "post");
    assert!(!Arc::ptr_eq(&first.vertices, &above.vertices));
}

/// PV-FIELD-24.4: colours can change without another revision.
#[test]
fn a_kept_cut_face_has_the_colour_that_its_body_has_now() {
    let data = tower();
    let mut cuts = Cuts::default();
    let mut face = |data: &Scene3dData| {
        cuts.update(Some(&level(0.5)), data, None);
        cuts.frame.caps.first().and_then(Cap::mesh).cloned()
    };
    let before = face(&data).unwrap();
    let mut other = data.filtered(|_| true);
    assert_eq!(other.revision(), data.revision());
    other.meshes[0].color = [0.25, 0.5, 0.75, 1.0];
    let after = face(&other).unwrap();
    assert_eq!(
        after.color.map(f32::to_bits),
        other.meshes[0].color.map(f32::to_bits)
    );
    assert!(Arc::ptr_eq(&before.vertices, &after.vertices));
    other.meshes[0].color[3] = 0.0;
    assert!(face(&other.filtered(|_| true)).is_none());
    assert!(face(&data).is_some(), "it is seen again");
}

/// PV-FIELD-24.7
#[test]
fn the_bodies_of_a_scene_are_found_once_for_all_planes() {
    let data = tower();
    let mut cuts = Cuts::default();
    for step in 0..10 {
        let plane = Plane::across([0.0, f64::from(step) * 0.2, 0.0], [0.0, -1.0, 0.0]);
        let slab = Clip::slab(plane.unwrap(), 1.0).unwrap();
        cuts.update(Some(&slab), &data, None);
    }
    assert!(!cuts.frame.caps.is_empty());
    assert_eq!(cuts.scene.searches, 1);
    cuts.scene_changed();
    cuts.update(
        Some(&level(2.0)),
        &data.filtered(|m| &*m.name == "post"),
        None,
    );
    assert_eq!(cuts.scene.searches, 2);
}

/// PV-FIELD-24.2
#[test]
fn a_highlighted_net_is_cut_with_the_layers_that_are() {
    let named = |names: &[&str]| {
        let mut data = Scene3dData::default();
        for name in names {
            let mut mesh = Mesh::new(*name, 0);
            mesh.prism(&[vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]], 0.0, 1.0);
            data.push(&mesh, &[], m32(&IDENTITY), None);
        }
        data
    };
    let (board, net) = (
        named(&["copper_top", "copper_bottom"]),
        named(&["copper_bottom", "copper_top"]),
    );
    let cut = |clip: &Clip| {
        let mut cuts = Cuts::default();
        cuts.update(Some(clip), &board, Some(&net));
        [0, 1, 2].map(|i| cuts.frame.of_overlay(i).is_some())
    };
    assert_eq!(cut(&level(0.5)), [true, true, false]);
    let top = level(0.5).only([board.meshes[0].id]);
    assert_eq!(cut(&top), [false, true, false]);
}

fn square(r: f64) -> Vec<[f64; 2]> {
    vec![[-r, -r], [r, -r], [r, r], [-r, r]]
}

const GRAY: [f32; 4] = [0.5, 0.5, 0.5, 1.0];
const RED: [f32; 4] = [0.9, 0.1, 0.1, 1.0];
const BLUE: [f32; 4] = [0.1, 0.1, 0.9, 1.0];

fn painted(parts: Vec<(Mesh, [f32; 4])>) -> Scene3dData {
    let paint = |c| Material::from_srgb_f32("paint", c, 0.0, 0.5);
    Scene3dData::from_meshes(parts.into_iter().map(|(m, c)| (m, paint(c))))
}

/// A block of 20 by 20 by 10 mm with a bore of 4 by 4 mm through it. Its sides, its top and its bore are
/// meshes of their own, as a file gives a part with three colours. A pin of 2 by 2 mm is in the bore.
fn painted_block() -> Scene3dData {
    let (around, bore) = (square(10.0), square(2.0));
    let mut sides = Mesh::new("step0", 0);
    sides.wall(&around, 0.0, 10.0, true);
    sides.flat(&[around.clone(), bore.clone()], 0.0, false);
    let mut top = Mesh::new("step1", 0);
    top.flat(&[around, bore.clone()], 10.0, true);
    let mut inside = Mesh::new("step2", 0);
    inside.wall(&bore, 0.0, 10.0, false);
    let mut pin = Mesh::new("step3", 0);
    pin.prism(&[square(1.0)], -5.0, 15.0);
    painted(vec![(sides, GRAY), (top, RED), (inside, BLUE), (pin, RED)])
}

/// For each cut face the mesh that gives it its colour and its area.
fn areas(cuts: &Cuts) -> Vec<(usize, f64)> {
    let caps = cuts.frame.caps.iter();
    let mut out: Vec<_> = caps
        .map(|cap| {
            let mesh = cap.mesh().unwrap();
            let corners = mesh.indices.as_chunks::<3>().0.iter();
            let area = corners.map(|t| {
                let [a, b, c] = crate::scene3d::picking::face(mesh, *t).unwrap();
                f64::from((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
            });
            (cap.of, area.sum())
        })
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

fn assert_areas(cuts: &Cuts, wanted: &[(usize, f64)]) {
    let found = areas(cuts);
    let same = |((i, a), (j, b)): (&(usize, f64), &(usize, f64))| i == j && (a - b).abs() < 1e-3;
    let all = found.len() == wanted.len() && found.iter().zip(wanted).all(same);
    assert!(all, "{found:?}, not {wanted:?}");
}

/// PV-FIELD-24.4
#[test]
fn a_part_of_several_colours_is_cut_as_one_body() {
    let data = painted_block();
    let cut = |origin: [f64; 3], normal: [f64; 3]| {
        let mut cuts = Cuts::default();
        let plane = Plane::across(origin, normal).unwrap();
        assert!(!cuts.update(Some(&Clip::new(plane)), &data, None));
        cuts
    };
    // Beside the bore, through the sides and the top.
    let beside = cut([0.0, 5.0, 5.0], [0.0, -1.0, 0.0]);
    assert_areas(&beside, &[(0, 200.0)]);
    let face = beside.frame.caps[0].mesh().unwrap();
    assert_eq!(
        face.color, data.meshes[0].color,
        "most of its outline is gray"
    );
    // Through the bore: a piece on each side of it, and the pin.
    let through = cut([0.0, 0.0, 5.0], [0.0, -1.0, 0.0]);
    assert_areas(&through, &[(0, 80.0), (0, 80.0), (3, 40.0)]);
    // Across the bore, whose wall is closed in a mesh of its own.
    let level = [(0, 400.0 - 16.0), (3, 4.0)];
    assert_areas(&cut([0.0, 0.0, 5.0], [0.0, 0.0, 1.0]), &level);
    assert_areas(&cut([0.0, 0.0, 5.0], [0.0, 0.0, -1.0]), &level);
}

/// PV-FIELD-24.4
#[test]
fn a_mirrored_part_keeps_the_hole_in_its_face() {
    let mirror = Transform::new([
        -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 30.0, 0.0, 0.0, 1.0,
    ]);
    let mut data = Scene3dData::default();
    data.append(&painted_block(), &mirror.unwrap(), 1, 0)
        .unwrap();
    let mut cuts = Cuts::default();
    cuts.update(Some(&level(5.0)), &data, None);
    assert_areas(&cuts, &[(0, 400.0 - 16.0), (3, 4.0)]);
}

/// PV-FIELD-24.2
#[test]
fn only_the_named_bodies_of_a_list_are_cut() {
    let data = tower();
    let upright = Plane::across([0.0, 2.5, 0.0], [0.0, -1.0, 0.0]).unwrap();
    let mut cuts = Cuts::default();
    let mut cut = |only: &[usize]| {
        let only = only.iter().map(|i| data.meshes[*i].id);
        cuts.update(Some(&Clip::new(upright).only(only)), &data, None);
        cuts.frame.caps.iter().map(|c| c.of).collect::<Vec<_>>()
    };
    assert_eq!(cut(&[0]), [0]);
    assert_eq!(cut(&[1]), [1]);
    assert_eq!(cut(&[1, 0]), [0, 1]);
}

/// A tube with two lids, 8 mm high.
fn tube(triangles: usize) -> Scene3dData {
    let round: Vec<[f64; 2]> = (0..50_u8)
        .map(|k| {
            let (sin, cos) = (f64::from(k) * std::f64::consts::TAU / 50.0).sin_cos();
            [2.0 * cos, 2.0 * sin]
        })
        .collect();
    let mut mesh = Mesh::new("tube", 0);
    let rows = triangles / 100;
    let step = 8.0 / rows as f64;
    for k in 0..rows {
        mesh.wall(&round, k as f64 * step, (k + 1) as f64 * step, true);
    }
    mesh.flat(std::slice::from_ref(&round), 0.0, false);
    mesh.flat(&[round], 8.0, true);
    painted(vec![(mesh, GRAY)])
}

fn in_a_row(part: &Scene3dData, count: u32) -> Scene3dData {
    let place = |i: u32| {
        let mut matrix = IDENTITY;
        matrix[12] = f64::from(i) * 5.0;
        (i, part, Transform::new(matrix).unwrap())
    };
    Scene3dData::assembled((1..=count).map(place)).unwrap()
}

/// A plane that rises and turns in small steps.
fn step(k: u32) -> Clip {
    let turn = 0.002 * f64::from(k);
    let origin = [25.0, 0.0, 3.0 + 0.05 * f64::from(k)];
    Clip::new(Plane::across(origin, [turn, 0.0, 1.0]).unwrap())
}

/// A plate with 2500 teeth at `x`, whose outline takes long to fill.
fn comb(x: f64) -> Mesh {
    let mut ring = vec![[0.0, 0.0], [2.6, 0.0], [2.6, 1.0]];
    ring.extend((0..2500_u16).rev().flat_map(|k| {
        let x = f64::from(k) * 0.001;
        [[x + 0.0005, 2.0], [x, 1.0]]
    }));
    for p in &mut ring {
        p[0] += x;
    }
    let mut mesh = Mesh::new("comb", 0);
    mesh.wall(&ring, 0.0, 8.0, true);
    mesh
}

/// PV-FIELD-24.8
#[test]
fn no_body_is_hollow_while_a_plane_moves() {
    let part = painted(vec![(comb(0.0), GRAY)]);
    faces_stay_while_a_plane_moves(&in_a_row(&part, 12));
}

/// PV-FIELD-24.8
#[test]
fn a_body_that_takes_several_frames_is_not_hollow_either() {
    let meshes = (1..=12_u8).map(|i| (comb(f64::from(i) * 5.0), GRAY));
    faces_stay_while_a_plane_moves(&painted(meshes.collect()));
}

/// Moves a plane through a scene of 12 meshes that one frame cannot cut.
fn faces_stay_while_a_plane_moves(data: &Scene3dData) {
    let mut cuts = Cuts::default();
    let mut waits = 0;
    while cuts.update(Some(&step(0)), data, None) {
        waits += 1;
        assert!(waits < 20);
    }
    let count = cuts.frame.caps.len();
    assert_eq!(count, 12);
    let mut late = 0;
    let mut fresh = std::collections::BTreeSet::new();
    for k in 1..8 {
        let clip = step(k);
        let before: Vec<_> = (cuts.frame.caps.iter())
            .map(|c| Arc::clone(&c.mesh().unwrap().vertices))
            .collect();
        late += u32::from(cuts.update(Some(&clip), data, None));
        assert_eq!(cuts.frame.caps.len(), count, "step {k}");
        let plane = clip.planes().next().unwrap();
        for cap in &*cuts.frame.caps {
            let mesh = cap.mesh().unwrap();
            // Each lies in the plane of the frame, also one that was made for another.
            for p in mesh.scene_points().step_by(97) {
                assert!(plane.distance(p).abs() < 1e-4, "step {k}, body {}", cap.of);
            }
            if !before.iter().any(|b| Arc::ptr_eq(b, &mesh.vertices)) {
                fresh.insert(cap.of);
            }
        }
    }
    assert!(late > 3, "the frames have time for all of it");
    assert_eq!(fresh.len(), count, "each body has its turn");
    // At rest all is made for the plane soon, and then there is nothing to do.
    let mut waits = 0;
    while cuts.update(Some(&step(7)), data, None) {
        waits += 1;
        assert!(waits < 10);
    }
    let serial = cuts.serial;
    assert!(!cuts.update(Some(&step(7)), data, None));
    assert_eq!(cuts.serial, serial);
}

/// PV-FIELD-24.8
#[test]
fn a_large_body_is_read_once_and_in_parts() {
    let data = in_a_row(&tube(500_000), 2);
    let mut cuts = Cuts::default();
    let mut frames = 0;
    loop {
        let before = cuts.scene.read;
        let more = cuts.update(Some(&step(0)), &data, None);
        assert!(cuts.scene.read - before < 320_000);
        frames += 1;
        if !more {
            break;
        }
    }
    // Both placements have the same triangles.
    assert_eq!(frames, 2);
    for k in 1..10 {
        let before = cuts.scene.read;
        assert!(!cuts.update(Some(&step(k)), &data, None));
        assert_eq!(cuts.frame.caps.len(), 2);
        let read = cuts.scene.read - before;
        assert!(read < 40_000, "step {k} reads {read} triangles");
    }
}

/// PV-FIELD-24.7
#[test]
fn a_slab_keeps_the_buffers_of_both_its_faces() {
    let data = tower();
    let mut cuts = Cuts::default();
    let mut buffers = |z: f64| {
        let plane = Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap();
        cuts.update(Some(&Clip::slab(plane, 2.0).unwrap()), &data, None);
        let caps = cuts.frame.caps.iter();
        caps.map(|c| (c.of, Arc::clone(&c.mesh().unwrap().vertices)))
            .collect::<Vec<_>>()
    };
    let first = buffers(2.3);
    assert_eq!(first.iter().map(|(of, _)| *of).collect::<Vec<_>>(), [1, 0]);
    for k in 1..5 {
        let next = buffers(2.3 + 0.1 * f64::from(k));
        assert_eq!(next.len(), 2);
        for ((_, a), (_, b)) in first.iter().zip(&next) {
            assert!(Arc::ptr_eq(a, b), "step {k}");
        }
    }
}

/// PV-FIELD-24.10
#[test]
fn nothing_of_a_scene_that_is_gone_is_kept() {
    let weak = |data: &Scene3dData| {
        let mesh = &data.meshes[0];
        (
            Arc::weak_count(&mesh.vertices),
            Arc::weak_count(&mesh.indices),
        )
    };
    for is_open in [false, true] {
        let old = tube(1000);
        let (mut cuts, net) = (Cuts::default(), tube(2000));
        cuts.update(Some(&step(0)), &old, Some(&net));
        assert_ne!(weak(&old), (0, 0));
        let clip = is_open.then(|| step(1));
        cuts.update(clip.as_ref(), &old, Some(&net));
        cuts.scene_changed();
        cuts.update(clip.as_ref(), &tower(), None);
        assert_eq!(weak(&old), (0, 0), "with a clip: {is_open}");
        assert_eq!(weak(&net), (0, 0), "with a clip: {is_open}");
    }
}

/// PV-FIELD-24.8
#[test]
fn bodies_with_one_name_are_cut_once_each() {
    // Two parts of a list that was put together by hand.
    let mut data = Scene3dData::default();
    for x in [0.0, 30.0] {
        let mut copper = Mesh::new("via_fill", 0);
        copper.prism(
            &[square(5.0).into_iter().map(|[a, b]| [a + x, b]).collect()],
            0.0,
            1.0,
        );
        data.push(&copper, &[], m32(&IDENTITY), None);
    }
    data.meshes[1].id = data.meshes[0].id;
    let mut cuts = Cuts::default();
    assert!(!cuts.update(Some(&level(0.5)), &data, None));
    assert_areas(&cuts, &[(0, 100.0), (1, 100.0)]);
    let read = cuts.scene.read;
    cuts.scene_changed();
    assert!(!cuts.update(Some(&level(0.5)), &data, None));
    assert_eq!(cuts.scene.read, read);
}

/// PV-FIELD-24.8
#[test]
fn a_part_that_moves_is_cut_where_it_is() {
    let mut data = in_a_row(&tube(1000), 2);
    let mut cuts = Cuts::default();
    cuts.update(Some(&level(4.0)), &data, None);
    let before = areas(&cuts);
    let pose = crate::assembly::Pose::at([12.0, 3.0, 1.0]);
    data.set_instance_pose(2, pose).unwrap();
    cuts.scene_changed();
    assert!(!cuts.update(Some(&level(4.0)), &data, None));
    assert_eq!(areas(&cuts).len(), before.len());
    let moved = cuts.frame.caps.iter().find(|c| c.of == 1).unwrap();
    let (low, high) = moved.mesh().unwrap().bounds;
    assert!((low[0] - 10.0).abs() < 1e-3 && (high[0] - 14.0).abs() < 1e-3);
    assert!((low[2] - 4.0).abs() < 1e-6);
}
