//! Plated edges in the scene for pictures (PV-SCN-3.17 and 3.18).

mod common;

use common::{EDGE, GND, HEIGHT, IN1, SIG, at, board};
use ecad_model::board::{Board, Plating, StackRegion};
use ecad_model::geometry::{Contour, Polygon, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use pcb_scene3d::analysis::{AnalysisOptions, Role};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{NetFilter, Scene, SceneOptions, build_net_overlay, build_scene, mat};

fn mesh<'a>(scene: &'a Scene, name: &str) -> &'a Mesh {
    let mut meshes = scene.meshes.iter();
    meshes
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
}

/// The area of the triangles that face along `direction` with a corner that passes `keep`.
fn facing(mesh: &Mesh, direction: [f32; 3], keep: impl Fn([f32; 3]) -> bool) -> f64 {
    let point = |i: u32| mesh.positions[i as usize];
    (mesh.indices.as_chunks::<3>().0.iter())
        .filter(|t| {
            let n = mesh.normals[t[0] as usize];
            n.iter().zip(direction).all(|(a, b)| (a - b).abs() < 1e-3)
                && t.iter().all(|i| keep(point(*i)))
        })
        .map(|t| {
            let [a, b, c] = t.map(point).map(|p| p.map(f64::from));
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            n.iter().map(|x| x * x).sum::<f64>().sqrt() / 2.0
        })
        .sum()
}

/// PV-SCN-3.17
#[test]
fn copper_covers_the_plated_part_of_an_edge_and_laminate_the_rest() {
    let scene = build_scene(&board(), &SceneOptions::default());
    let front = |p: [f32; 3]| p[1] < -4.999;
    let copper = facing(mesh(&scene, "edge_plating"), [0.0, -1.0, 0.0], front);
    let laminate = facing(mesh(&scene, "board_edges"), [0.0, -1.0, 0.0], front);
    let body = HEIGHT - 0.07;
    assert!((copper - 6.0 * body).abs() < 1e-4, "{copper}");
    assert!((laminate - 14.0 * body).abs() < 1e-4, "{laminate}");
    // The outer copper runs over the plating to the edge.
    let foil = facing(mesh(&scene, "copper_edges_top"), [0.0, -1.0, 0.0], front);
    assert!((foil - 6.0 * 0.035).abs() < 1e-4, "{foil}");
    let plating = mesh(&scene, "edge_plating");
    assert_eq!(
        (plating.layer.id(), plating.material),
        ("vias", mat::FINISH)
    );
}

/// PV-SCN-3.17
#[test]
fn a_net_overlay_has_the_edges_plated_on_that_net() {
    let options = SceneOptions::default();
    let has = |net| {
        let overlay = build_net_overlay(&board(), &options, &NetFilter::all(net));
        overlay.meshes.iter().any(|m| m.name == "edge_plating")
    };
    assert!(has(GND) && !has(SIG));
}

/// PV-SCN-3.17: plating between two inner layers, beside a tail that has one of them.
#[test]
fn an_edge_plated_between_layers_that_a_tail_lacks_ends_at_the_tail() {
    let mut b = board();
    let row = |material, layer, t| StackEntry {
        layer,
        material,
        thickness: mm(t),
        ..StackEntry::default()
    };
    b.stack_regions = vec![StackRegion {
        name: "tail".into(),
        stack_name: "flex".into(),
        is_flex: true,
        polygon: Polygon::simple(Contour::rect(at(-10.0, -5.0), at(-5.0, 5.0))),
        layers: vec![
            row(StackMaterial::Adhesive, None, 0.05),
            row(StackMaterial::Copper, Some(IN1), 0.0175),
            row(StackMaterial::Stiffener, None, 0.35),
        ],
        materials: Vec::new(),
        top: mm(0.5675),
        bottom: mm(0.15),
    }];
    b.plated_edges.truncate(1);
    let ends = |b: &Board| {
        let scene = build_scene(b, &SceneOptions::default());
        // One mesh for each section.
        let plating = scene.meshes.iter().filter(|m| m.name == "edge_plating");
        plating
            .filter_map(Mesh::bounds)
            .fold((0.0_f32, -10.0_f32), |(a, b), (lo, hi)| {
                (a.min(lo[0]), b.max(hi[0]))
            })
    };
    assert_eq!(ends(&b), (-6.0, 0.0), "through everything");
    b.plated_edges[0].span = LayerSpan {
        from: IN1,
        to: Layer::Copper(2),
    };
    assert_eq!(ends(&b), (-5.0, 0.0), "between inner layers");
}

/// PV-SCN-3.18
#[test]
fn a_board_without_plated_edges_looks_as_it_does_without_plating_data() {
    let mut with_data = board();
    with_data.plated_edges.clear();
    let mut without = with_data.clone();
    without.plating = Plating::default();
    let options = SceneOptions::default();
    let (a, b) = (
        build_scene(&with_data, &options),
        build_scene(&without, &options),
    );
    assert_eq!(a, b);
    assert!(!a.meshes.iter().any(|m| m.name == "edge_plating"));
    let edge = mesh(&a, "board_edges").bounds().unwrap();
    assert!((f64::from(edge.0[1]) + 5.0).abs() < EDGE / 100.0);
}

/// PV-SCN-3.17, PV-DRAW-9.4: a source that says only that the edge is plated. The picture has the edge that GND reaches
/// on both sides, the overlay of GND too, and the solids for analysis have none.
#[test]
fn an_edge_that_is_only_said_to_be_plated_is_where_copper_reaches_it() {
    let mut b = board();
    b.plated_edges.clear();
    b.build.edge_plating = true;
    for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
        let strip = Contour::rect(at(4.0, -5.0), at(9.0, -4.8));
        b.zones.push(common::zone(layer, GND, strip, Vec::new()));
    }
    let options = SceneOptions::default();
    let scene = build_scene(&b, &options);
    let (lo, hi) = mesh(&scene, "edge_plating").bounds().unwrap();
    assert!((lo[0] - 4.0).abs() < 2e-3 && (hi[0] - 9.0).abs() < 2e-3);
    let has = |net| {
        let overlay = build_net_overlay(&b, &options, &NetFilter::all(net));
        overlay.meshes.iter().any(|m| m.name == "edge_plating")
    };
    assert!(has(GND) && !has(SIG));
    let analysis = pcb_scene3d::analysis::build(&b, &AnalysisOptions::default());
    assert!(!analysis.solids.iter().any(|s| s.role == Role::EdgePlating));
}
