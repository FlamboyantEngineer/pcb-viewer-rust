//! Filled, capped, plugged and covered holes (PV-SCN-3.13 to 3.15) on a 1.6 mm board of four
//! layers without a stack-up.

use ecad_model::board::{Board, Drill, Hole, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Contour, Point, mm};
use ecad_model::layer::{Layer, LayerSpan};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{NetFilter, Scene, SceneOptions, build_net_overlay, build_scene, mat};

const NONE: ViaProtection = ViaProtection {
    filled: false,
    capped: false,
    plugged: [false; 2],
    covered: [false; 2],
};
/// Outer surface of the default outer copper.
const COPPER: f32 = 0.775;
/// How far fill stays below a cap or an inner foil.
const GAP: f32 = 0.01;
const TOP_TO_IN1: LayerSpan = LayerSpan {
    from: Layer::TOP_COPPER,
    to: Layer::Copper(1),
};

fn board() -> Board {
    let mut board = Board {
        thickness: mm(1.6),
        copper_layer_count: 4,
        outlines: vec![Contour::rect(
            Point::from_mm(-10.0, -6.0),
            Point::from_mm(10.0, 6.0),
        )],
        ..Board::default()
    };
    board.intern_net("GND");
    board
}

/// A 1.2 mm via with a 0.6 mm hole and open mask at the middle of the board.
fn via(span: LayerSpan, protection: ViaProtection) -> Board {
    let mut board = board();
    board.vias.push(Via {
        position: Point::ZERO,
        diameter: mm(1.2),
        drill: mm(0.6),
        span,
        net: Some(0),
        mask: [ViaMask::Open { diameter: mm(1.2) }; 2],
        layer_diameters: Vec::new(),
        protection,
        component: None,
        id: None,
    });
    board
}

fn scene(board: &Board) -> Scene {
    build_scene(board, &SceneOptions::default())
}

fn mesh<'a>(scene: &'a Scene, name: &str) -> Option<&'a Mesh> {
    scene.meshes.iter().find(|m| m.name == name)
}

/// Whether a face of the mesh lies over the point.
fn covers(scene: &Scene, name: &str, [x, y]: [f32; 2]) -> bool {
    mesh(scene, name).is_some_and(|m| {
        m.indices.as_chunks::<3>().0.iter().any(|t| {
            let [a, b, c] = t.map(|i| m.positions[i as usize]);
            let edge =
                |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
            let side = [edge(a, b), edge(b, c), edge(c, a)];
            let area: f32 = side.iter().sum();
            area.abs() > 1e-8 && side.iter().all(|s| s * area.signum() > 0.0)
        })
    })
}

/// A point inside the hole that is on no edge between triangles.
const IN_HOLE: [f32; 2] = [0.011, 0.007];

/// The fill's faces from the top: height, and whether they look up.
fn fill_faces(scene: &Scene) -> Vec<(f32, bool)> {
    let Some(fill) = mesh(scene, "via_fill") else {
        return Vec::new();
    };
    assert_eq!(fill.layer.id(), "vias");
    assert_eq!(fill.material, mat::VIA_FILL);
    let mut faces: Vec<_> = std::iter::zip(&fill.positions, &fill.normals)
        .map(|(p, n)| (p[2], n[2] > 0.0))
        .collect();
    faces.sort_by(|a, b| b.0.total_cmp(&a.0));
    faces.dedup();
    faces
}

fn assert_faces(scene: &Scene, expected: &[(f32, bool)]) {
    let faces = fill_faces(scene);
    assert_eq!(faces.len(), expected.len(), "{faces:?}");
    for (found, wanted) in faces.iter().zip(expected) {
        assert!((found.0 - wanted.0).abs() < 1e-5, "{faces:?}");
        assert_eq!(found.1, wanted.1, "{faces:?}");
    }
}

#[test]
fn an_open_via_has_no_fill() {
    let scene = scene(&via(LayerSpan::THROUGH, NONE));
    assert_faces(&scene, &[]);
    assert!(!covers(&scene, "copper_top", IN_HOLE));
}

#[test]
fn a_filled_via_is_closed_flush_with_its_copper() {
    let filled = ViaProtection {
        filled: true,
        ..NONE
    };
    let through = scene(&via(LayerSpan::THROUGH, filled));
    assert_faces(&through, &[(COPPER, true), (-COPPER, false)]);
    assert!(covers(&through, "via_fill", IN_HOLE));
    // The copper stays drilled: resin shows, not metal.
    assert!(!covers(&through, "copper_top", IN_HOLE));
    assert!(!covers(&through, "finish_top", IN_HOLE));

    let blind = scene(&via(TOP_TO_IN1, filled));
    let faces = fill_faces(&blind);
    let inner = mesh(&blind, "inner_copper_1").unwrap().positions[0][2];
    assert_faces(&blind, &[(COPPER, true), (inner + GAP, false)]);
    assert_eq!(faces.len(), 2);
}

#[test]
fn a_cap_closes_the_foils_at_both_ends_of_the_span() {
    let capped = ViaProtection {
        filled: true,
        capped: true,
        ..NONE
    };
    let through = scene(&via(LayerSpan::THROUGH, capped));
    for name in ["copper_top", "finish_top", "copper_bottom", "finish_bottom"] {
        assert!(covers(&through, name, IN_HOLE), "{name}");
    }
    for name in ["inner_copper_1", "inner_copper_2"] {
        assert!(!covers(&through, name, IN_HOLE), "{name}");
    }
    assert_faces(&through, &[(COPPER - GAP, true), (GAP - COPPER, false)]);

    let blind = scene(&via(TOP_TO_IN1, capped));
    assert!(covers(&blind, "copper_top", IN_HOLE));
    assert!(covers(&blind, "inner_copper_1", IN_HOLE));
}

#[test]
fn a_plug_closes_only_its_own_end() {
    let third = 2.0 * COPPER / 3.0;
    let plugged = |plugged| scene(&via(LayerSpan::THROUGH, ViaProtection { plugged, ..NONE }));
    assert_faces(
        &plugged([true, false]),
        &[(COPPER, true), (COPPER - third, false)],
    );
    assert_faces(
        &plugged([false, true]),
        &[(third - COPPER, true), (-COPPER, false)],
    );
    assert_eq!(fill_faces(&plugged([true; 2])).len(), 4);
}

#[test]
fn a_covered_side_has_no_opening_of_the_via() {
    let covered = ViaProtection {
        filled: true,
        covered: [true, false],
        ..NONE
    };
    let scene = scene(&via(LayerSpan::THROUGH, covered));
    assert!(covers(&scene, "mask_top", IN_HOLE));
    assert!(!covers(&scene, "mask_bottom", IN_HOLE));
}

#[test]
fn a_cap_belongs_to_the_overlay_of_its_net_and_the_fill_does_not() {
    let capped = ViaProtection {
        filled: true,
        capped: true,
        ..NONE
    };
    let board = via(LayerSpan::THROUGH, capped);
    let overlay = build_net_overlay(&board, &SceneOptions::default(), &NetFilter::all(0));
    assert!(covers(&overlay, "finish_top", IN_HOLE));
    assert!(mesh(&overlay, "via_fill").is_none());
}

#[test]
fn fill_ends_at_the_edge_of_the_board() {
    let mut board = via(
        LayerSpan::THROUGH,
        ViaProtection {
            filled: true,
            ..NONE
        },
    );
    board.vias[0].position = Point::from_mm(10.0, 0.0);
    let scene = scene(&board);
    let fill = mesh(&scene, "via_fill").unwrap();
    assert!(fill.positions.iter().all(|p| p[0] < 10.0 + 1e-4));
}

/// The holes of a set of Gerbers are its vias: only the mask artwork opens over them.
#[test]
fn a_filled_hole_of_a_fabrication_file_stays_under_the_mask() {
    let hole = |protection| {
        let mut board = board();
        board.holes.push(Hole {
            position: Point::ZERO,
            drill: Drill {
                diameter: mm(0.6),
                plated: true,
                ..Drill::default()
            },
            span: None,
            protection,
            component: None,
            id: None,
        });
        scene(&board)
    };
    assert!(!covers(&hole(NONE), "mask_top", IN_HOLE));
    let filled = hole(ViaProtection {
        filled: true,
        ..NONE
    });
    assert!(covers(&filled, "mask_top", IN_HOLE));
    assert_faces(&filled, &[(COPPER, true), (-COPPER, false)]);
}
