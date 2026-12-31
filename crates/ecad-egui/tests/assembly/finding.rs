//! The faces and edges of copies of a model and of boards without some of their layers.

use ecad_egui::assembly::Features;
use ecad_egui::scene3d::SetupAnchor;
use ecad_field::geometry::scaled;

use super::*;

/// PV-ASM-4.2, PV-ASM-4.5
#[test]
fn a_face_of_a_board_keeps_its_height_without_its_copper_and_mask() {
    let bare = |scene: &Scene3dData| {
        scene.filtered(|m| {
            let is_mask = matches!(m.surface, Surface::Mask | Surface::CoveredCopper);
            !is_mask && !m.surface.is_copper()
        })
    };
    let own = board();
    let mut from_bare = Scene3dData::default();
    let place = place([0.0; 3]);
    from_bare.append(&bare(&own), &place, LEFT, 0).unwrap();
    let mut whole = Scene3dData::default();
    whole.append(&own, &place, LEFT, 0).unwrap();
    let scenes = [
        (bare(&own), 0),
        (bare(&bare(&own)), 0),
        (own, 0),
        (from_bare, LEFT),
        (bare(&whole), LEFT),
        (whole, LEFT),
    ];
    for (scene, instance) in scenes {
        let all = Features::default().all(&scene, instance).unwrap();
        let is_level = |f: &&Feature, up: f64| {
            matches!(f.shape, Shape::Plane { point, normal }
                if normal[2] * up > 0.999 && (point[2] - 0.8 * up).abs() < 1e-6)
        };
        for up in [1.0, -1.0] {
            assert_eq!(all.iter().filter(|f| is_level(f, up)).count(), 1);
        }
    }
}

/// PV-V3D-10.2
#[test]
fn a_lit_face_of_a_board_takes_its_mask_and_copper_along() {
    let scene = Arc::new(board());
    let all = Features::default().all(&scene, 0).unwrap();
    for up in [1.0, -1.0] {
        let is_level =
            |f: &&Feature| matches!(f.shape, Shape::Plane { normal, .. } if normal[2] * up > 0.999);
        let anchor = SetupAnchor::Surface {
            face: all.iter().find(is_level).unwrap().id,
            point: [0.0; 3],
        };
        let mut view = Scene3dView::new(Arc::clone(&scene));
        let lit = view
            .setup_highlight(anchor, egui::Color32::RED, 1.0)
            .unwrap();
        assert!(
            lit.meshes.is_empty(),
            "the rest of the board keeps its look"
        );
        let mut found = Vec::new();
        for part in &lit.surfaces {
            let mesh = scene.mesh(part.mesh).unwrap();
            found.push(mesh.surface);
            for i in part.triangles.as_deref().unwrap() {
                let at = mesh.positions().nth(*i as usize).unwrap();
                assert!(at[2] * up as f32 > 0.7, "{} at {at:?}", mesh.name);
            }
        }
        for surface in [Surface::Laminate, Surface::Mask, Surface::CoveredCopper] {
            assert!(found.contains(&surface), "{surface:?} in {found:?}");
        }
    }
}

/// Some bodies with flat, straight and round features, once at the origin.
fn bracket() -> Scene3dData {
    let mut mesh = Mesh::new("bracket", 0);
    mesh.prism(
        &[rectangle(6.0, 4.0), circle([2.0, 1.0], 1.2, 24)],
        0.0,
        3.0,
    );
    solid(vec![mesh])
}

/// PV-ASM-4.1
#[test]
fn copies_of_a_model_on_one_part_are_looked_at_once() {
    let one = bracket();
    let own = Pose::from_transform;
    let places = [
        Pose::at([1.5, -2.25, 4.0]),
        Pose {
            position: [40.0, 7.0, -3.0],
            rotation: [0.0, 0.0, 90.0],
        },
        Pose {
            position: [-40.0, 7.0, 1.0],
            rotation: [180.0, 0.0, 45.0],
        },
        Pose {
            position: [0.0, 60.0, 0.0],
            rotation: [31.0, -12.0, 77.0],
        },
    ];
    // All of them as one instance, as the parts on a board are.
    let mut separate = Scene3dData::default();
    for (i, pose) in (1..).zip(&places) {
        let place = pose.transform().unwrap();
        separate.append(&one, &place, i, 0).unwrap();
    }
    let turned = Pose {
        position: [3.0, 2.0, 1.0],
        rotation: [0.0, 25.0, 0.0],
    };
    let turned = turned.transform().unwrap();
    let mut together = Scene3dData::default();
    together.append(&separate, &turned, 1, 0).unwrap();

    let mut features = Features::default();
    let all = features.all(&together, 1).unwrap();
    assert!(format!("{features:?}").contains("meshes: 1"));
    // They are where the copies of the instance are.
    let mut expected = Vec::new();
    for (i, pose) in (1..).zip(&places) {
        let place = turned.after(&pose.transform().unwrap());
        separate.set_instance_pose(i, own(&place).unwrap()).unwrap();
        expected.extend(features.all(&separate, i).unwrap());
    }
    assert!(format!("{features:?}").contains("meshes: 1"));
    assert_eq!(all.len(), expected.len());
    let same = |a: V3, b: V3| length(sub(a, b)) < 1e-4;
    let line = |a: V3, b: V3| same(a, b) || same(a, scaled(b, -1.0));
    for (a, b) in all.iter().zip(&expected) {
        assert_eq!((a.kind, a.id.part), (b.kind, b.id.part));
        let is_same = match (a.shape, b.shape) {
            (
                Shape::Plane { point, normal },
                Shape::Plane {
                    point: p,
                    normal: n,
                },
            ) => same(point, p) && same(normal, n),
            (Shape::Line { from, to }, Shape::Line { from: p, to: q }) => {
                same(from, p) && same(to, q) || same(from, q) && same(to, p)
            }
            (
                Shape::Circle { axis, radius, .. },
                Shape::Circle {
                    axis: n, radius: r, ..
                },
            )
            | (
                Shape::Cylinder { axis, radius, .. },
                Shape::Cylinder {
                    axis: n, radius: r, ..
                },
            ) => same(center(a), center(b)) && line(axis, n) && (radius - r).abs() < 1e-6,
            _ => false,
        };
        assert!(is_same, "{a:?}\n{b:?}");
        assert_eq!(features.get(&together, a.id), Ok(*a));
    }
}

/// PV-ASM-4.1
#[test]
fn a_scaled_and_a_mirrored_copy_have_shapes_of_their_own() {
    let one = bracket();
    let mut separate = Scene3dData::default();
    let scale = |k: V3, x: f64| {
        let mut m = [0.0; 16];
        for i in 0..3 {
            m[i * 5] = k[i];
        }
        (m[12], m[15]) = (x, 1.0);
        Transform::new(m).unwrap()
    };
    let places = [
        scale([1.0; 3], 0.0),
        scale([2.0; 3], 30.0),
        scale([2.0; 3], 60.0),
        scale([-1.0, 1.0, 1.0], 90.0),
    ];
    for (i, place) in (1..).zip(&places) {
        separate.append(&one, place, i, 0).unwrap();
    }
    let mut together = Scene3dData::default();
    (together.append(&separate, &Transform::IDENTITY, 1, 0)).unwrap();
    let mut features = Features::default();
    let all = features.all(&together, 1).unwrap();
    assert!(format!("{features:?}").contains("meshes: 3"));
    let walls: Vec<(f64, f64)> = (all.iter())
        .filter_map(|f| match f.shape {
            Shape::Cylinder { point, radius, .. } => Some((point[0], radius)),
            _ => None,
        })
        .collect();
    let expected = [(2.0, 1.2), (34.0, 2.4), (64.0, 2.4), (88.0, 1.2)];
    assert_eq!(walls.len(), expected.len());
    for (wall, right) in walls.iter().zip(expected) {
        let off = (wall.0 - right.0).abs() + (wall.1 - right.1).abs();
        assert!(off < 1e-4, "{wall:?} is not {right:?}");
    }
    // Every face looks out of its body.
    for f in &all {
        if let Shape::Plane { point, normal } = f.shape {
            let near = [0.0, 30.0, 60.0, 90.0];
            let middle = near.map(|x| ([x, 0.0, 1.5], (point[0] - x).abs()));
            let middle = middle.into_iter().min_by(|a, b| a.1.total_cmp(&b.1));
            let out = sub(point, middle.unwrap().0);
            assert!(ecad_field::geometry::dot(out, normal) > 0.0, "{f:?}");
        }
    }
}
