//! Selected copper built at the same heights as the board's own surfaces.

use std::collections::BTreeSet;

use ecad_model::board::{
    Board, Drill, Graphic, Pad, PadKind, PadShape, Track, Via, ViaMask, ViaProtection, Zone,
};
use ecad_model::geometry::{Contour, Point, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan};
use pcb_scene3d::{
    NetFilter, Scene, SceneOptions, build_net_overlay, build_pad_overlay, build_scene,
};

fn board() -> Board {
    let track = |net, x0: f64, x1: f64| Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.5),
        shape: Shape::Line {
            start: Point::from_mm(x0, 0.0),
            end: Point::from_mm(x1, 0.0),
        },
        net: Some(net),
        component: None,
        id: None,
    };
    let pad = |net, x| Pad {
        position: Point::from_mm(x, 2.0),
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        mask: [true; 2],
        net: Some(net),
        ..Pad::default()
    };
    let via = |net, x| Via {
        position: Point::from_mm(x, -2.0),
        diameter: mm(0.8),
        drill: mm(0.4),
        span: LayerSpan::THROUGH,
        net: Some(net),
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    };
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(-10.0, -5.0),
            Point::from_mm(10.0, 5.0),
        )],
        tracks: vec![track(0, -8.0, -1.0), track(1, 1.0, 8.0)],
        pads: vec![pad(0, -3.0), pad(1, 3.0)],
        vias: vec![via(0, -6.0), via(1, 6.0)],
        ..Board::default()
    }
}

// Whether a horizontal triangle of the mesh covers the point.
fn covers(scene: &Scene, name: &str, [x, y]: [f32; 2]) -> bool {
    let Some(mesh) = scene.meshes.iter().find(|m| m.name == name) else {
        return false;
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
        let [a, b, c] = tri.map(|idx| mesh.positions[idx as usize]);
        let edge =
            |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
        let d = [edge(a, b), edge(b, c), edge(c, a)];
        let area = d.iter().sum::<f32>();
        area.abs() > 1e-8 && d.iter().all(|v| *v * area.signum() >= -1e-7)
    })
}

fn names(scene: &Scene) -> Vec<&str> {
    scene.meshes.iter().map(|m| m.name.as_str()).collect()
}

#[test]
fn pad_selection_follows_rotated_lands_without_following_the_net() {
    let mut b = board();
    b.pads[1].net = Some(0);
    b.pads[0].size = Size::new(mm(2.0), mm(0.6));
    b.pads[0].rotation = 90.0;
    // A wider mask opening leaves the entire rotated land exposed, including its edges.
    b.pads[0].mask_margin = Some(mm(0.05));
    b.pads[0].copper = Some(LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::TOP_COPPER,
    });
    let options = SceneOptions::default();
    let selected = build_pad_overlay(&b, &options, &BTreeSet::from([0, usize::MAX]));
    assert_eq!(selected.origin, build_scene(&b, &options).origin);
    assert!(covers(&selected, "finish_top", [-3.0, 2.8]));
    assert!(!covers(&selected, "copper_top", [-2.2, 2.0]));
    assert!(!covers(&selected, "copper_top", [3.0, 2.0]));
    assert!(!covers(&selected, "copper_top", [-5.0, 0.0]));
    assert!(!covers(&selected, "copper_top", [-6.35, -2.0]));
    assert!(
        selected.meshes.iter().all(|m| m.layer.id() == "top_copper"),
        "{:?}",
        names(&selected)
    );
    assert_eq!(selected.components, [] as [pcb_scene3d::ComponentNode; 0]);
}

#[test]
fn unconnected_pads_keep_only_the_selected_plated_holes() {
    let mut b = board();
    for pad in &mut b.pads {
        pad.net = None;
        pad.kind = PadKind::ThroughHole;
        pad.drill = Some(Drill {
            diameter: mm(0.4),
            plated: true,
            ..Drill::default()
        });
    }
    b.pads[1].mask = [false; 2];
    let options = SceneOptions::default();
    let selected = build_pad_overlay(&b, &options, &BTreeSet::from([1]));
    for face in ["copper_top", "copper_bottom"] {
        assert!(!covers(&selected, face, [3.0, 2.0]));
        assert!(covers(&selected, face, [3.4, 2.0]));
        assert!(!covers(&selected, face, [-3.4, 2.0]));
    }
    let mesh = |name| selected.meshes.iter().find(|m| m.name == name).unwrap();
    let plating = mesh("hole_plating");
    assert_eq!(plating.layer.id(), "vias");
    assert!(plating.positions.iter().all(|p| p[0] > 2.0));
    assert_eq!(
        mesh("mask_relief_top")
            .requires
            .map(pcb_scene3d::SceneLayer::id),
        Some("top_copper")
    );
    assert!(!names(&selected).contains(&"via_barrels"));
    let both = build_pad_overlay(&b, &options, &BTreeSet::from([0, 1]));
    assert!(covers(&both, "finish_top", [-3.4, 2.0]));
    assert!(covers(&both, "mask_relief_top", [3.4, 2.0]));
}

#[test]
fn rotated_mask_opening_exposes_a_nearby_selected_pad() {
    let mut b = board();
    b.pads[0].position = Point::from_mm(0.0, 2.0);
    b.pads[0].rotation = 45.0;
    b.pads[0].mask_margin = Some(mm(1.0));
    b.pads[1].position = Point::from_mm(1.9, 2.0);
    b.pads[1].size = Size::new(mm(0.1), mm(0.1));
    b.pads[1].mask = [false; 2];

    let options = SceneOptions::default();
    let full = build_scene(&b, &options);
    let selected = build_pad_overlay(&b, &options, &BTreeSet::from([1]));
    for scene in [&full, &selected] {
        assert!(covers(scene, "finish_top", [1.9, 2.0]));
        assert!(!covers(scene, "mask_relief_top", [1.9, 2.0]));
    }
}

#[test]
fn no_valid_pad_indices_produce_an_empty_overlay() {
    let b = board();
    let options = SceneOptions::default();
    for pads in [BTreeSet::new(), BTreeSet::from([b.pads.len(), usize::MAX])] {
        let selected = build_pad_overlay(&b, &options, &pads);
        assert_eq!(selected.meshes, [] as [pcb_scene3d::mesh::Mesh; 0]);
        assert_eq!(selected.components, [] as [pcb_scene3d::ComponentNode; 0]);
    }
}

#[test]
fn the_overlay_holds_only_the_nets_copper_split_like_the_board() {
    let b = board();
    let net = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(0));
    // The track runs under mask; the pad is exposed and finished.
    assert!(covers(&net, "mask_relief_top", [-5.0, 0.0]));
    assert!(covers(&net, "copper_top", [-5.0, 0.0]));
    assert!(covers(&net, "finish_top", [-3.0, 2.0]));
    assert!(!covers(&net, "mask_relief_top", [-3.0, 2.0]));
    // The tented via's land is under mask on both faces.
    assert!(covers(&net, "mask_relief_top", [-6.35, -2.0]));
    assert!(covers(&net, "mask_relief_bottom", [-6.35, -2.0]));
    // Nothing of the other net.
    for name in names(&net) {
        for x in [3.0, 5.0, 6.35] {
            for y in [-2.0, 0.0, 2.0] {
                assert!(!covers(&net, name, [x, y]), "{name} at {x},{y}");
            }
        }
    }
    let barrels = net.meshes.iter().find(|m| m.name == "via_barrels").unwrap();
    assert!(barrels.positions.iter().all(|p| p[0] < -5.0), "{barrels:?}");
    // No substrate, coating film, paste, silkscreen or component.
    for name in names(&net) {
        assert!(
            !name.starts_with("board_")
                && !name.starts_with("mask_top")
                && !name.starts_with("mask_bottom")
                && !name.starts_with("paste")
                && !name.starts_with("silkscreen"),
            "{name}"
        );
    }
    assert!(net.components.is_empty(), "{:?}", net.components);
}

#[test]
fn the_overlay_lies_on_the_boards_own_surfaces() {
    let b = board();
    let whole = build_scene(&b, &SceneOptions::default());
    let net = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(0));
    assert_eq!(net.origin, whole.origin);
    assert_eq!(net.materials, whole.materials);
    for mesh in &net.meshes {
        let board = whole.meshes.iter().find(|m| m.name == mesh.name).unwrap();
        assert_eq!(mesh.material, board.material, "{}", mesh.name);
        // Every flat triangle sits at a height the board's mesh of that name has, over
        // a point that mesh covers.
        let heights: Vec<f32> = board.positions.iter().map(|p| p[2]).collect();
        for tri in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            // Flat triangles only; walls are vertical.
            if (a[2] - b[2]).abs() > 1e-6 || (b[2] - c[2]).abs() > 1e-6 {
                continue;
            }
            assert!(heights.contains(&a[2]), "{} at {}", mesh.name, a[2]);
            let centre = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
            assert!(
                covers(&whole, &mesh.name, centre),
                "{} {centre:?}",
                mesh.name
            );
        }
    }
}

#[test]
fn clear_artwork_still_erases_the_nets_copper() {
    let mut b = board();
    b.graphics.push(Graphic {
        layer: Layer::TOP_COPPER,
        shape: Shape::Rect {
            min: Point::from_mm(-6.0, -1.0),
            max: Point::from_mm(-4.0, 1.0),
            corner_radius: 0,
        },
        stroke: Stroke::default(),
        filled: true,
        component: None,
        net: None,
        clear: true,
        keepout: None,
        id: None,
    });
    // The clear rectangle erases the net's track, drawn before it (S6-1).
    let net = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(0));
    assert!(covers(&net, "copper_top", [-7.0, 0.0]));
    assert!(!covers(&net, "copper_top", [-5.0, 0.0]));
    let other = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(1));
    assert!(!covers(&other, "copper_top", [-7.0, 0.0]));
}

#[test]
fn a_filter_builds_only_the_layers_and_barrels_asked_for() {
    let b = board();
    let filter = NetFilter {
        net: 0,
        layers: Some(vec![Layer::BOTTOM_COPPER]),
        barrels: false,
    };
    let net = build_net_overlay(&b, &SceneOptions::default(), &filter);
    assert!(!net.meshes.is_empty(), "{:?}", names(&net));
    for name in names(&net) {
        assert!(name.ends_with("_bottom"), "{name}");
    }
    let filter = NetFilter {
        net: 0,
        layers: Some(Vec::new()),
        barrels: true,
    };
    assert_eq!(
        names(&build_net_overlay(&b, &SceneOptions::default(), &filter)),
        ["via_barrels"]
    );
    // A net with no copper builds nothing.
    let none = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(7));
    assert!(none.meshes.is_empty(), "{:?}", names(&none));
}

#[test]
fn a_negative_plane_belongs_to_the_net_of_its_zone() {
    let mut b = board();
    b.copper_layer_count = 4;
    let inner = Layer::Copper(1);
    b.negative_planes.push(inner);
    b.zones.push(Zone {
        layer: inner,
        net: Some(1),
        outline: Contour::rect(Point::from_mm(-8.0, -4.0), Point::from_mm(8.0, 4.0)),
        holes: Vec::new(),
        fill: Vec::new(),
        priority: 0,
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    let plane = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(1));
    assert!(covers(&plane, "inner_copper_1", [0.0, 0.0]));
    let other = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(0));
    assert!(!names(&other).contains(&"inner_copper_1"));
}

fn plane_zone(net: usize, from: [f64; 2], to: [f64; 2], priority: i32) -> Zone {
    Zone {
        layer: Layer::Copper(1),
        net: Some(net),
        outline: Contour::rect(
            Point::from_mm(from[0], from[1]),
            Point::from_mm(to[0], to[1]),
        ),
        holes: Vec::new(),
        fill: Vec::new(),
        priority,
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    }
}

#[test]
fn the_overlay_of_a_negative_plane_loses_what_other_nets_draw_on_it() {
    // S3-3 (round 3): a net-less split line and another net's track on the plane are removed
    // copper on the board; the plane's own net is not highlighted there either.
    let mut b = board();
    b.copper_layer_count = 4;
    let inner = Layer::Copper(1);
    b.negative_planes.push(inner);
    b.zones.push(plane_zone(1, [-8.0, -4.0], [8.0, 4.0], 0));
    let line = |x: f64, net| Track {
        layer: inner,
        width: mm(1.0),
        shape: Shape::Line {
            start: Point::from_mm(x, -4.0),
            end: Point::from_mm(x, 4.0),
        },
        net,
        component: None,
        id: None,
    };
    b.tracks.push(line(-4.0, None));
    b.tracks.push(line(4.0, Some(0)));
    let whole = build_scene(&b, &SceneOptions::default());
    let net = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(1));
    for at in [[-4.0, 0.5], [4.0, 0.5]] {
        assert!(!covers(&whole, "inner_copper_1", at), "{at:?}");
        assert!(!covers(&net, "inner_copper_1", at), "{at:?}");
    }
    assert!(covers(&whole, "inner_copper_1", [0.0, 0.5]));
    assert!(covers(&net, "inner_copper_1", [0.0, 0.5]));
}

#[test]
fn equal_priority_plane_islands_keep_their_own_net_in_both_orders() {
    let mut b = board();
    b.copper_layer_count = 4;
    b.negative_planes.push(Layer::Copper(1));
    b.zones.push(plane_zone(2, [2.0, -2.0], [6.0, 2.0], 0));
    b.zones.push(plane_zone(1, [-8.0, -4.0], [8.0, 4.0], 0));
    for _ in 0..2 {
        let host = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(1));
        let island = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(2));
        assert!(!covers(&host, "inner_copper_1", [4.0, 0.5]));
        assert!(covers(&island, "inner_copper_1", [4.0, 0.5]));
        assert!(covers(&host, "inner_copper_1", [-4.0, 0.5]));
        assert!(!covers(&island, "inner_copper_1", [-4.0, 0.5]));
        b.zones.reverse();
    }
}

#[test]
fn a_higher_priority_island_on_a_negative_plane_is_highlighted_for_its_own_net_only() {
    // S3-3 (round 3): the plane net at a point is the net of the highest-priority zone there,
    // as `ecad_draw::board::negative_plane` decides it.
    let mut b = board();
    b.copper_layer_count = 4;
    b.negative_planes.push(Layer::Copper(1));
    b.zones.push(plane_zone(1, [-8.0, -4.0], [8.0, 4.0], 0));
    b.zones.push(plane_zone(2, [2.0, -2.0], [6.0, 2.0], 1));
    let gnd = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(1));
    let vcc = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(2));
    assert!(!covers(&gnd, "inner_copper_1", [4.0, 0.5]));
    assert!(covers(&vcc, "inner_copper_1", [4.0, 0.5]));
    assert!(covers(&gnd, "inner_copper_1", [-4.0, 0.5]));
    assert!(!covers(&vcc, "inner_copper_1", [-4.0, 0.5]));
    // A lower-priority island under a higher-priority plane zone belongs to the plane's net.
    b.zones[1].priority = -1;
    let gnd = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(1));
    let vcc = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(2));
    assert!(covers(&gnd, "inner_copper_1", [4.0, 0.5]));
    assert!(
        !names(&vcc).contains(&"inner_copper_1"),
        "{:?}",
        names(&vcc)
    );
}

#[test]
fn a_net_that_spans_the_board_costs_its_own_items_not_the_board() {
    // S3-4 (round 3): two pads of net 1 in opposite corners of a board full of other nets'
    // pads and vias. Only the openings and drills that meet the net's own items go into the
    // overlay's booleans, so it costs a small part of the board. Before, one box around the
    // net took in the whole board and the overlay cost about half of it.
    let mut b = board();
    b.copper_layer_count = 4;
    b.outlines = vec![Contour::rect(
        Point::from_mm(0.0, 0.0),
        Point::from_mm(100.0, 100.0),
    )];
    b.tracks.clear();
    b.vias.clear();
    b.pads.clear();
    for i in 0..48 {
        for j in 0..48 {
            let (x, y) = (2.0 + 2.0 * i as f64, 2.0 + 2.0 * j as f64);
            let net = if (i, j) == (0, 0) || (i, j) == (47, 47) {
                1
            } else {
                2 + (i + j) % 7
            };
            b.pads.push(Pad {
                position: Point::from_mm(x, y),
                shape: PadShape::Rect,
                size: Size::new(mm(0.6), mm(0.5)),
                mask: [true; 2],
                net: Some(net),
                ..Pad::default()
            });
            if (i + j) % 3 == 0 {
                b.vias.push(Via {
                    position: Point::from_mm(x + 1.0, y + 1.0),
                    diameter: mm(0.6),
                    drill: mm(0.3),
                    span: LayerSpan::THROUGH,
                    net: Some(net + 1),
                    mask: [ViaMask::Covered; 2],
                    layer_diameters: Vec::new(),
                    protection: ViaProtection::default(),
                    component: None,
                    id: None,
                });
            }
        }
    }
    let options = SceneOptions {
        components: false,
        ..SceneOptions::default()
    };
    let start = std::time::Instant::now();
    let whole = build_scene(&b, &options);
    let board_time = start.elapsed();
    let start = std::time::Instant::now();
    let net = build_net_overlay(&b, &options, &NetFilter::all(1));
    let net_time = start.elapsed();
    assert!(
        net_time * 8 < board_time,
        "overlay {net_time:?}, board {board_time:?}"
    );
    // The overlay still matches the board at both pads.
    for at in [[-48.0, -48.0], [46.0, 46.0], [-47.9, -48.1]] {
        for name in ["copper_top", "finish_top"] {
            assert!(covers(&whole, name, at), "{name} {at:?}");
            assert!(covers(&net, name, at), "{name} {at:?}");
        }
    }
}
