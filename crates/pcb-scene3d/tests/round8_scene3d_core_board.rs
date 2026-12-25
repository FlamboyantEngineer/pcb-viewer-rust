//! PV-SCN-2 to 4: holes, foils, vias, polygons, odd stack regions, placeholders and
//! coordinates far off the board.

use ecad_model::board::{
    Board, BoardText, Component, Drill, Graphic, Hole, Model3d, Pad, PadKind, StackRegion,
    TextRole, Track, Via, ViaMask, ViaProtection, Zone,
};
use ecad_model::geometry::{
    Contour, PathSegment, Point, Polygon, Shape, Size, Stroke, Text, TextStyle, mm,
};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{NetFilter, Scene, SceneOptions, build_net_overlay, build_scene, mat};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn board() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![rect(-10.0, -10.0, 10.0, 10.0)],
        ..Board::default()
    }
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
    Contour::rect(Point::from_mm(x0, y0), Point::from_mm(x1, y1))
}

fn via(x: f64, diameter: f64, drill: f64) -> Via {
    Via {
        position: Point::from_mm(x, 0.0),
        diameter: mm(diameter),
        drill: mm(drill),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
    }
}

fn pad(x: f64, y: f64) -> Pad {
    Pad {
        position: Point::from_mm(x, y),
        size: Size::new(mm(1.0), mm(1.0)),
        ..Pad::default()
    }
}

fn hole(x: f64, y: f64, diameter: f64, plated: bool) -> Hole {
    Hole {
        position: Point::from_mm(x, y),
        drill: Drill {
            diameter: mm(diameter),
            plated,
            ..Drill::default()
        },
        ..Hole::default()
    }
}

fn slot(x: f64, y: f64, turn: f64) -> Hole {
    let mut h = hole(x, y, 1.0, true);
    h.drill.slot_length = Some(mm(5.0));
    h.drill.slot_rotation = turn;
    h
}

fn graphic(shape: Shape, filled: bool, width: i64) -> Graphic {
    Graphic {
        layer: TOP,
        shape,
        stroke: Stroke {
            width,
            ..Stroke::default()
        },
        filled,
        component: None,
        net: None,
        clear: false,
        keepout: None,
    }
}

fn disc(x: f64, y: f64, radius: f64) -> Graphic {
    let shape = Shape::Circle {
        center: Point::from_mm(x, y),
        radius: mm(radius),
    };
    graphic(shape, true, 0)
}

fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Shape {
    Shape::Line {
        start: Point::from_mm(x0, y0),
        end: Point::from_mm(x1, y1),
    }
}

fn track(shape: Shape, width: i64) -> Track {
    Track {
        layer: TOP,
        width,
        shape,
        net: None,
        component: None,
    }
}

fn zone(outline: Contour, holes: Vec<Contour>, fill: Vec<Polygon>) -> Zone {
    Zone {
        layer: TOP,
        net: None,
        outline,
        holes,
        fill,
        priority: 0,
        keepout: None,
        component: None,
        name: None,
    }
}

fn region(layers: Vec<StackEntry>, top: i64, bottom: i64) -> StackRegion {
    StackRegion {
        name: String::new(),
        stack_name: String::new(),
        is_flex: true,
        polygon: Polygon::simple(rect(-5.0, -5.0, 5.0, 5.0)),
        layers,
        materials: Vec::new(),
        top,
        bottom,
    }
}

fn copper_row(layer: Option<Layer>) -> StackEntry {
    StackEntry {
        layer,
        material: StackMaterial::Copper,
        thickness: mm(0.035),
        ..StackEntry::default()
    }
}

fn scene(board: &Board) -> Scene {
    build_scene(board, &SceneOptions::default())
}

fn mesh<'a>(scene: &'a Scene, name: &str) -> Option<&'a Mesh> {
    scene.meshes.iter().find(|m| m.name == name)
}

fn hit(p: [[f32; 2]; 3], [x, y]: [f32; 2]) -> bool {
    let edge = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    let d = [edge(p[0], p[1]), edge(p[1], p[2]), edge(p[2], p[0])];
    let area: f32 = d.iter().sum();
    area.abs() > 1e-8 && d.iter().all(|v| v * area.signum() >= -1e-7)
}

/// Whether a triangle of the named meshes covers a point seen from above.
fn covers(scene: &Scene, name: &str, at: [f32; 2]) -> bool {
    scene.meshes.iter().filter(|m| m.name == name).any(|m| {
        m.indices.as_chunks::<3>().0.iter().any(|t| {
            let corners = t.map(|i| {
                let [x, y, _] = m.positions[i as usize];
                [x, y]
            });
            hit(corners, at)
        })
    })
}

/// The same for a layer of the 2D drawing.
fn drawn_2d(board: &Board, layer: Layer, at: [f32; 2]) -> bool {
    let options = ecad_draw::board::BoardOptions::default();
    let drawing = ecad_draw::board::board_drawing(board, &options);
    let Some(layer) = drawing.layer(&layer.key()) else {
        return false;
    };
    let m = ecad_draw::tess::Mesh2::board_layer(layer);
    m.indices
        .as_chunks::<3>()
        .0
        .iter()
        .any(|t| hit(t.map(|i| m.positions[i as usize]), at))
}

/// How many wall panels of a mesh have their middle within `radius` of a point, between two
/// heights. Panels that only touch a corner of the opening do not count.
fn panels_in(mesh: Option<&Mesh>, at: [f32; 2], radius: f32, z: [f32; 2]) -> usize {
    let Some(mesh) = mesh else { return 0 };
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| {
            let p = t.map(|i| mesh.positions[i as usize]);
            let mid = |k: usize| {
                let v = p.map(|q| q[k]);
                let lo = v.into_iter().fold(f32::MAX, f32::min);
                let hi = v.into_iter().fold(f32::MIN, f32::max);
                f32::midpoint(lo, hi)
            };
            (mid(0) - at[0]).hypot(mid(1) - at[1]) < radius && mid(2) > z[0] && mid(2) < z[1]
        })
        .count()
}

const ALL_Z: [f32; 2] = [-10.0, 10.0];

/// The length seen from above of all wall panels, millimetres.
fn wall_length(mesh: &Mesh) -> f32 {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let p = t.map(|i| mesh.positions[i as usize]);
            let len = |a: usize, b: usize| (p[a][0] - p[b][0]).hypot(p[a][1] - p[b][1]);
            // Two triangles make one panel.
            len(0, 1).max(len(1, 2)).max(len(2, 0)) / 2.0
        })
        .sum()
}

/// S38-1: two plated slots of one routed path that meet at a right angle.
#[test]
fn a_plated_routed_corner_has_no_wall_across_the_channel() {
    let mut b = board();
    b.holes.extend([slot(2.0, 0.0, 0.0), slot(0.0, 2.0, 90.0)]);
    let s = scene(&b);
    let plating = mesh(&s, "hole_plating");
    for at in [[0.0, 0.0], [0.45, 0.0], [0.0, 0.45]] {
        assert_eq!(panels_in(plating, at, 0.44, ALL_Z), 0, "at {at:?}");
    }
    // The channel is still lined: at its far end, outside and at the inner corner.
    for at in [[4.5, 0.0], [2.0, -0.5], [2.0, 0.5], [-0.5, 2.0]] {
        assert!(panels_in(plating, at, 2.0, ALL_Z) > 0, "at {at:?}");
    }
    // Every wall faces the opening: its normal points at the axis of one of the slots.
    let m = plating.expect("plating");
    for (p, n) in m.positions.iter().zip(&m.normals) {
        let axis = |at: [f32; 2], along: usize| {
            let mut q = at;
            q[along] = p[along].clamp(0.0, 4.0);
            (q[0] - p[0]) * n[0] + (q[1] - p[1]) * n[1]
        };
        let inward = axis([0.0, 0.0], 0).max(axis([0.0, 0.0], 1));
        assert!(inward > 0.4, "{p:?} {n:?}");
    }
}

/// S38-1: nibbled holes, repeated holes and an unplated hole over a plated one.
#[test]
fn overlapping_holes_have_one_wall() {
    let mut b = board();
    for i in 0..4 {
        b.holes.push(hole(f64::from(i) * 0.5, 0.0, 1.0, true));
    }
    let s = scene(&b);
    let plating = mesh(&s, "hole_plating");
    for i in 0..4_u8 {
        let at = [f32::from(i) * 0.5, 0.0];
        assert_eq!(panels_in(plating, at, 0.42, ALL_Z), 0, "hole {i}");
    }

    let single = |holes: Vec<Hole>| {
        let s = scene(&Board { holes, ..board() });
        mesh(&s, "hole_plating").map_or(0.0, wall_length)
    };
    let one = single(vec![hole(0.0, 0.0, 1.0, true)]);
    let two = single(vec![hole(0.0, 0.0, 1.0, true), hole(0.0, 0.0, 1.0, true)]);
    assert!((one - std::f32::consts::PI).abs() < 0.05, "{one}");
    assert!((one - two).abs() < 1e-3, "{one} {two}");
    let gone = single(vec![hole(0.0, 0.0, 1.0, true), hole(0.0, 0.0, 2.0, false)]);
    assert!(gone < 1e-3, "{gone}");
}

/// S38-1: a blind via opens the wall of a hole beside it only as deep as it goes.
#[test]
fn a_blind_via_opens_a_neighbouring_shaft_over_its_own_depth() {
    let mut b = board();
    b.copper_layer_count = 4;
    b.holes.push(hole(0.0, 0.0, 1.0, true));
    b.vias.push(Via {
        span: LayerSpan {
            from: TOP,
            to: Layer::Copper(1),
        },
        ..via(0.5, 1.4, 1.0)
    });
    let s = scene(&b);
    let plating = mesh(&s, "hole_plating");
    // The first inner layer lies about a quarter of a millimetre above the middle.
    assert_eq!(panels_in(plating, [0.5, 0.0], 0.3, [0.35, 10.0]), 0);
    assert!(panels_in(plating, [0.5, 0.0], 0.3, [-10.0, 0.2]) > 0);
    let barrel = mesh(&s, "via_barrels");
    assert_eq!(panels_in(barrel, [0.0, 0.0], 0.42, ALL_Z), 0);
    assert!(panels_in(barrel, [1.0, 0.0], 0.42, ALL_Z) > 0);
}

/// S38-2: a land under a larger drill, a track that ends in a hole, a slot past its pad.
#[test]
fn copper_inside_a_drill_leaves_no_foil_edge() {
    let mut b = board();
    b.graphics.push(disc(0.0, 0.0, 0.5));
    b.holes.push(hole(0.0, 0.0, 3.0, false));
    b.tracks.push(track(line(5.0, 0.0, 8.0, 0.0), mm(0.2)));
    b.holes.push(hole(5.0, 0.0, 2.0, false));
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        size: Size::new(mm(1.6), mm(1.6)),
        drill: Some(Drill {
            diameter: mm(0.8),
            slot_length: Some(mm(3.0)),
            plated: true,
            ..Drill::default()
        }),
        ..pad(-5.0, 0.0)
    });
    let s = scene(&b);
    let edges = mesh(&s, "copper_edges_top");
    for (at, radius) in [([0.0, 0.0], 1.4), ([5.0, 0.0], 0.9), ([-4.2, 0.0], 0.3)] {
        assert_eq!(panels_in(edges, at, radius, ALL_Z), 0, "at {at:?}");
        assert!(!covers(&s, "copper_top", at), "at {at:?}");
    }
    // The copper that is left keeps its edges, facing outwards.
    assert!(panels_in(edges, [8.0, 0.0], 0.2, ALL_Z) > 0);
    let m = edges.expect("edges");
    let sides: Vec<_> = m
        .positions
        .iter()
        .zip(&m.normals)
        .filter(|(p, _)| p[0] > 6.05 && p[0] < 7.95)
        .collect();
    assert!(sides.iter().all(|(p, n)| p[1] * n[1] > 0.0), "{sides:?}");
}

/// S38-3: a via keeps its lands and mask opening when its drill is not known.
#[test]
fn a_via_without_a_drill_keeps_its_land() {
    let mut b = board();
    let net = b.intern_net("A");
    b.vias.push(Via {
        net: Some(net),
        mask: [ViaMask::Open { diameter: mm(0.8) }, ViaMask::Covered],
        ..via(0.0, 0.6, 0.0)
    });
    // A span that names one layer twice drills nothing either.
    b.vias.push(Via {
        span: LayerSpan { from: TOP, to: TOP },
        ..via(3.0, 0.6, 0.3)
    });
    let s = scene(&b);
    for (name, layer, x, wanted) in [
        ("copper_top", TOP, 0.05, true),
        ("copper_bottom", BOTTOM, 0.05, true),
        ("copper_top", TOP, 3.2, true),
        ("copper_bottom", BOTTOM, 3.2, false),
    ] {
        assert_eq!(covers(&s, name, [x, 0.02]), wanted, "{name} at {x}");
        assert_eq!(drawn_2d(&b, layer, [x, 0.02]), wanted, "2D {name} at {x}");
    }
    assert!(!covers(&s, "mask_top", [0.35, 0.02]));
    assert!(covers(&s, "mask_bottom", [0.35, 0.02]));
    assert!(covers(&s, "finish_top", [0.05, 0.02]));
    assert!(mesh(&s, "via_barrels").is_none());
    let overlay = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(net));
    assert!(covers(&overlay, "copper_top", [0.05, 0.02]));
    assert!(!covers(&overlay, "copper_top", [3.2, 0.02]));
}

/// S38-4: a hole only ever removes copper of its own polygon.
#[test]
fn polygon_holes_that_overlap_repeat_or_leave_the_outline_stay_holes() {
    let bow_tie = |x: f64| {
        Contour::from_points(&[
            Point::from_mm(x - 1.0, -1.0),
            Point::from_mm(x + 1.0, 1.0),
            Point::from_mm(x + 1.0, -1.0),
            Point::from_mm(x - 1.0, 1.0),
        ])
    };
    let outline = || rect(-5.0, -5.0, 5.0, 5.0);
    for (what, holes, empty) in [
        (
            "repeated",
            vec![rect(-2.0, -2.0, 2.0, 2.0), rect(-2.0, -2.0, 2.0, 2.0)],
            vec![[0.3, 0.2]],
        ),
        (
            "overlapping",
            vec![rect(-2.0, -2.0, 1.0, 1.0), rect(-1.0, -1.0, 2.0, 2.0)],
            vec![[0.3, 0.2], [-1.5, -1.5], [1.5, 1.5]],
        ),
        (
            "nested",
            vec![rect(-3.0, -3.0, 3.0, 3.0), rect(-1.0, -1.0, 1.0, 1.0)],
            vec![[0.3, 0.2], [2.0, 0.2]],
        ),
        (
            "past the outline",
            vec![rect(4.0, -2.0, 8.0, 2.0)],
            vec![[7.0, 0.2], [4.5, 0.2]],
        ),
        (
            "crossing itself",
            vec![bow_tie(0.0)],
            vec![[-0.7, 0.1], [0.7, 0.1]],
        ),
    ] {
        let mut filled = board();
        filled.zones.push(zone(
            outline(),
            Vec::new(),
            vec![Polygon {
                outline: outline(),
                holes: holes.clone(),
            }],
        ));
        let mut drawn = board();
        let polygon = Shape::Polygon(Polygon {
            outline: outline(),
            holes: holes.clone(),
        });
        drawn.graphics.push(graphic(polygon, true, -1));
        let mut plane = board();
        plane.negative_planes.push(TOP);
        plane.zones.push(zone(outline(), holes, Vec::new()));
        for (kind, b) in [("fill", filled), ("graphic", drawn), ("plane", plane)] {
            let s = scene(&b);
            for &at in &empty {
                assert!(!covers(&s, "copper_top", at), "{kind}, {what}: {at:?}");
            }
            assert!(covers(&s, "copper_top", [-4.0, 0.2]), "{kind}, {what}");
        }
    }

    // Both lobes of an outline that crosses itself are copper, also under other copper, and
    // a hole in one polygon leaves another polygon alone.
    let mut b = board();
    b.zones.push(zone(
        Contour::default(),
        Vec::new(),
        vec![
            Polygon::simple(bow_tie(0.0)),
            Polygon::simple(rect(-1.0, -0.2, 1.0, 0.2)),
            Polygon {
                outline: rect(3.0, -2.0, 7.0, 2.0),
                holes: vec![rect(4.0, -1.0, 6.0, 1.0)],
            },
            Polygon::simple(rect(4.5, -0.5, 5.5, 0.5)),
        ],
    ));
    let s = scene(&b);
    for at in [[-0.7, 0.1], [0.7, 0.1], [-0.8, 0.5], [0.8, 0.5], [5.0, 0.1]] {
        assert!(covers(&s, "copper_top", at), "{at:?}");
    }
    assert!(!covers(&s, "copper_top", [4.2, 0.1]));
}

/// S38-5, CX8-9: a width below zero is no stroke; zero is a hairline.
#[test]
fn a_negative_width_draws_nothing() {
    let points =
        [(4.0, 0.0), (5.0, 1.0), (6.0, 1.0), (7.0, 0.0)].map(|(x, y)| Point::from_mm(x, y));
    let shapes = [
        line(4.0, 0.0, 7.0, 0.0),
        Shape::Polyline {
            points: points.to_vec(),
        },
        Shape::Bezier { points },
        Shape::Arc {
            center: Point::from_mm(5.0, 0.0),
            radius: mm(1.0),
            start_angle: 0.0,
            sweep: 90.0,
        },
    ];
    for shape in shapes {
        for (width, drawn) in [(-1, false), (0, true), (mm(0.1), true)] {
            for filled in [false, true] {
                let mut b = board();
                b.graphics.push(graphic(shape.clone(), filled, width));
                let there = mesh(&scene(&b), "copper_top").is_some();
                assert_eq!(there, drawn, "{shape:?} filled {filled} width {width}");
            }
            let mut b = board();
            b.tracks.push(track(shape.clone(), width));
            let there = mesh(&scene(&b), "copper_top").is_some();
            assert_eq!(there, drawn, "track {shape:?} width {width}");
        }
    }
}

/// S38-6: the gaps that knockout text leaves in a pour are gaps in the net's overlay too.
#[test]
fn knockout_text_erases_the_net_overlay() {
    let mut b = board();
    let net = b.intern_net("A");
    let mut pour = zone(
        Contour::default(),
        Vec::new(),
        vec![Polygon::simple(rect(-5.0, -5.0, 5.0, 0.0))],
    );
    pour.net = Some(net);
    b.zones.push(pour);
    let text = |y: f64, knockout: bool| BoardText {
        layer: TOP,
        text: Text {
            text: "-".into(),
            position: Point::from_mm(0.0, y),
            rotation: 0.0,
            style: TextStyle {
                height: mm(3.0),
                ..TextStyle::default()
            },
            visible: true,
        },
        role: TextRole::Plain,
        component: None,
        knockout,
        frame: None,
    };
    // One label on the pour, one beside it, and plain text that a net overlay ignores.
    b.texts
        .extend([text(-2.5, true), text(5.0, true), text(7.0, false)]);
    let middle = |t: &BoardText| {
        let laid = ecad_draw::board::board_text_prim(t)
            .stroke_text()
            .expect("stroke glyphs");
        let s = &laid.strokes[0];
        [
            f32::midpoint(s[0][0], s[1][0]),
            f32::midpoint(s[0][1], s[1][1]),
        ]
    };
    let at = middle(&b.texts[0]);
    let board_scene = scene(&b);
    let overlay = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(net));
    assert!(!covers(&board_scene, "copper_top", at));
    assert!(!covers(&overlay, "copper_top", at));
    assert!(covers(&overlay, "copper_top", [-4.0, -4.0]));
    // The plate beside the pour belongs to no net.
    let above = mesh(&overlay, "copper_top")
        .and_then(Mesh::bounds)
        .expect("copper");
    assert!(above.1[1] < 0.001, "{above:?}");
}

/// S38-7: all discs of a via are round within the tolerance.
#[test]
fn large_vias_are_round_within_the_tolerance() {
    let mut b = board();
    b.vias.push(Via {
        mask: [ViaMask::Open { diameter: mm(7.0) }, ViaMask::Covered],
        ..via(0.0, 6.0, 3.2)
    });
    let s = scene(&b);
    let nearest = |name: &str, lo: f32, hi: f32| {
        let m = mesh(&s, name).expect("mesh");
        // The middle of a chord is where a polygon strays most from its circle.
        m.indices
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|t| {
                let p = t.map(|i| m.positions[i as usize]);
                [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])]
            })
            .filter(|(p, q)| [p, q].iter().all(|v| (v[0].hypot(v[1]) - hi).abs() < 1e-3))
            .map(|(p, q)| f32::midpoint(p[0], q[0]).hypot(f32::midpoint(p[1], q[1])))
            .filter(|r| *r > lo)
            .fold(f32::MAX, f32::min)
    };
    for (name, radius) in [("copper_edges_top", 3.0), ("via_barrels", 1.6)] {
        let r = nearest(name, radius * 0.9, radius);
        assert!(r > radius - 0.0101 && r <= radius, "{name}: {r}");
    }
    // Small vias stay cheap.
    let mut b = board();
    b.vias.push(via(0.0, 0.6, 0.3));
    let s = scene(&b);
    assert_eq!(mesh(&s, "via_barrels").map(Mesh::triangle_count), Some(32));
}

/// S38-8: a region that is not built does not change where parts sit.
#[test]
fn a_skipped_region_does_not_move_parts() {
    let copper = || vec![copper_row(Some(TOP))];
    let stiffener = StackEntry {
        material: StackMaterial::Stiffener,
        thickness: mm(0.2),
        ..StackEntry::default()
    };
    for r in [
        region(copper(), 0, 0),
        region(copper(), mm(-0.1), mm(0.1)),
        region(vec![stiffener], mm(0.1), mm(-0.1)),
        region(vec![copper_row(None)], mm(0.1), mm(-0.1)),
        region(Vec::new(), mm(0.1), mm(-0.1)),
    ] {
        let mut b = board();
        b.stack_regions.push(r);
        for x in [0.0, 8.0] {
            b.components.push(Component {
                position: Point::from_mm(x, 0.0),
                ..Component::default()
            });
        }
        let s = scene(&b);
        let z: Vec<_> = s.components.iter().map(|c| c.transform[14]).collect();
        assert!((z[0] - z[1]).abs() < 1e-9, "{z:?}");
    }
}

/// S38-9: a region of one foil has no body, and its foil keeps its thickness.
#[test]
fn a_region_of_one_foil_has_no_laminate() {
    let mut b = board();
    b.outlines = vec![rect(-5.0, -5.0, 5.0, 5.0)];
    b.stack_regions
        .push(region(vec![copper_row(Some(TOP))], mm(0.035), 0));
    b.graphics.push(disc(0.0, 0.0, 1.0));
    let s = scene(&b);
    assert!(!s.meshes.iter().any(|m| m.name.starts_with("board_")));
    let (lo, hi) = mesh(&s, "copper_edges_top")
        .and_then(Mesh::bounds)
        .expect("foil edges");
    assert!(lo[2].abs() < 1e-6 && (hi[2] - 0.035).abs() < 1e-6);
}

/// S38-10: a tolerance that is not a number falls back to the default.
#[test]
fn odd_tolerances_still_build_round_boards() {
    let mut b = board();
    b.outlines = vec![Contour::circle(Point::ZERO, mm(10.0))];
    b.holes.push(hole(0.0, 0.0, 1.0, false));
    for tolerance in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.0, 0.2] {
        let options = SceneOptions {
            tolerance,
            ..SceneOptions::default()
        };
        let s = build_scene(&b, &options);
        assert!(covers(&s, "board_faces", [5.0, 0.1]), "{tolerance}");
        assert!(!covers(&s, "board_faces", [0.0, 0.0]), "{tolerance}");
    }
}

/// S38-11, PV-SCN-4.3: a part whose models are all hidden shows nothing, not the box for a missing model.
/// Neither does a mounting hole or a test point, which has one pad and no body.
#[test]
fn hidden_models_and_single_pads_have_no_placeholder() {
    let mut hidden = Model3d::from_path("a.step");
    hidden.visible = false;
    let shown = Model3d::from_path("b.step");
    let mut b = board();
    for (models, height, pads) in [
        (vec![hidden.clone()], None, 2),
        (vec![hidden, shown.clone()], None, 1),
        (vec![shown], None, 1),
        (Vec::new(), None, 2),
        (Vec::new(), None, 1),
        (Vec::new(), Some(0), 1),
        (Vec::new(), Some(mm(1.0)), 1),
    ] {
        for _ in 0..pads {
            b.pads.push(Pad {
                component: Some(b.components.len()),
                ..pad(0.0, 0.0)
            });
        }
        b.components.push(Component {
            models,
            height,
            ..Component::default()
        });
    }
    let boxes: Vec<_> = scene(&b)
        .components
        .iter()
        .map(|c| c.placeholder.is_some())
        .collect();
    assert_eq!(boxes, [false, true, true, true, false, false, true]);
}

/// S38-12: the finish is matched by word.
#[test]
fn finish_names_are_matched_by_word() {
    for (finish, material) in [
        ("Electroless nickel-phosphorus / immersion gold", "gold"),
        ("ENIG", "gold"),
        ("None", "gold"),
        ("Copper", "copper"),
        ("Cu", "copper"),
        ("Bare Cu", "copper"),
        ("bare copper", "copper"),
        ("OSP", "copper"),
        ("ENTEK/OSP", "copper"),
        ("HT_OSP", "copper"),
        ("Gold over copper", "gold"),
        ("Immersion silver", "tin"),
        ("Sn/Pb", "tin"),
    ] {
        let b = Board {
            finish: Some(finish.into()),
            ..board()
        };
        assert_eq!(scene(&b).materials[mat::FINISH].name, material, "{finish}");
    }
}

/// S38-14: a height of zero or less is "not stated".
#[test]
fn a_component_without_a_height_gets_the_estimated_one() {
    let height = |height: Option<i64>| {
        let mut b = board();
        b.components.push(Component {
            height,
            ..Component::default()
        });
        for _ in 0..2 {
            b.pads.push(Pad {
                component: Some(0),
                ..pad(0.0, 0.0)
            });
        }
        let s = scene(&b);
        let (lo, hi) = s.components[0]
            .placeholder
            .as_ref()
            .and_then(Mesh::bounds)
            .expect("placeholder");
        assert!(lo[2].abs() < 1e-6, "{lo:?}");
        hi[2]
    };
    assert!((height(Some(mm(2.0))) - 2.0).abs() < 1e-6);
    let estimate = height(None);
    assert!((estimate - 0.4).abs() < 1e-3, "{estimate}");
    for unset in [0, mm(-1.0), i64::MIN] {
        assert!((height(Some(unset)) - estimate).abs() < 1e-6, "{unset}");
    }
}

/// S38-13: what lies far off the board does not cost the board its copper.
#[test]
fn far_items_keep_the_near_ones() {
    let far = Point::from_mm(1e9, 0.0);
    let mut b = board();
    b.pads.push(pad(0.0, 0.0));
    b.vias.push(via(3.0, 0.6, 0.3));
    b.holes.push(hole(-3.0, 0.0, 1.0, true));
    let mut cases = vec![b.clone(); 6];
    cases[0].pads.push(Pad {
        position: far,
        ..pad(0.0, 0.0)
    });
    cases[1].pads.push(Pad {
        position: far,
        kind: PadKind::ThroughHole,
        drill: Some(Drill {
            diameter: mm(0.5),
            plated: true,
            ..Drill::default()
        }),
        ..pad(0.0, 0.0)
    });
    cases[2].vias.push(Via {
        position: far,
        ..via(0.0, 0.6, 0.3)
    });
    cases[3].holes.push(Hole {
        position: far,
        ..hole(0.0, 0.0, 1.0, false)
    });
    // One end on the board, one far away.
    cases[4].tracks.push(track(
        Shape::Line {
            start: Point::from_mm(0.0, 5.0),
            end: Point::from_mm(1e9, 5.0),
        },
        mm(0.2),
    ));
    cases[5].cutouts.push(Contour::circle(far, mm(1.0)));
    for (i, b) in cases.iter().enumerate() {
        let s = scene(b);
        assert!(covers(&s, "copper_top", [0.1, 0.05]), "pad, case {i}");
        assert!(covers(&s, "copper_top", [3.2, 0.03]), "via, case {i}");
        assert!(!covers(&s, "copper_top", [3.0, 0.0]), "drill, case {i}");
        assert!(covers(&s, "board_faces", [6.0, 0.0]), "body, case {i}");
        assert!(!covers(&s, "board_faces", [-3.0, 0.0]), "hole, case {i}");
        assert!(mesh(&s, "hole_plating").is_some(), "plating, case {i}");
    }
}

type Change = (&'static str, fn(&mut Board, i64));

/// FZ8-14: any one extreme coordinate builds without a panic and without NaN.
#[test]
fn extreme_coordinates_do_not_panic() {
    let mut b = board();
    let net = b.intern_net("A");
    b.pads.push(Pad {
        component: Some(0),
        net: Some(net),
        ..pad(0.0, 0.0)
    });
    b.vias.push(Via {
        net: Some(net),
        ..via(3.0, 0.6, 0.3)
    });
    b.holes.push(slot(-3.0, 0.0, 30.0));
    b.tracks.push(track(line(0.0, 5.0, 5.0, 5.0), mm(0.2)));
    b.graphics.push(disc(5.0, -5.0, 1.0));
    b.zones.push(zone(
        Contour::default(),
        Vec::new(),
        vec![Polygon::simple(rect(-5.0, -5.0, 5.0, 0.0))],
    ));
    b.components.push(Component::default());
    let changes: &[Change] = &[
        ("pad x", |b, v| b.pads[0].position.x = v),
        ("pad y", |b, v| b.pads[0].position.y = v),
        ("via x", |b, v| b.vias[0].position.x = v),
        ("via diameter", |b, v| b.vias[0].diameter = v),
        ("via drill", |b, v| b.vias[0].drill = v),
        ("via opening", |b, v| {
            b.vias[0].mask[0] = ViaMask::Open { diameter: v };
        }),
        ("via land", |b, v| b.vias[0].layer_diameters.push((TOP, v))),
        ("hole x", |b, v| b.holes[0].position.x = v),
        ("track end", |b, v| {
            b.tracks[0].shape = Shape::Line {
                start: Point::ZERO,
                end: Point::new(v, v),
            };
        }),
        ("track width", |b, v| b.tracks[0].width = v),
        ("circle centre", |b, v| {
            b.graphics[0].shape = Shape::Circle {
                center: Point::new(v, 0),
                radius: mm(1.0),
            };
        }),
        ("circle radius", |b, v| {
            b.graphics[0].shape = Shape::Circle {
                center: Point::ZERO,
                radius: v,
            };
        }),
        ("fill corner", |b, v| {
            b.zones[0].fill[0].outline.segments[0] = PathSegment::Line {
                to: Point::new(v, 0),
            };
        }),
        ("outline start", |b, v| b.outlines[0].start.x = v),
        ("component x", |b, v| b.components[0].position.x = v),
        ("component height", |b, v| b.components[0].height = Some(v)),
        ("board thickness", |b, v| b.thickness = v),
    ];
    for (what, change) in changes {
        for value in [i64::MIN, i64::MAX] {
            let mut b = b.clone();
            change(&mut b, value);
            let s = scene(&b);
            let overlay = build_net_overlay(&b, &SceneOptions::default(), &NetFilter::all(net));
            let finite = s
                .meshes
                .iter()
                .chain(&overlay.meshes)
                .chain(s.components.iter().filter_map(|c| c.placeholder.as_ref()))
                .flat_map(|m| m.positions.iter().chain(&m.normals))
                .flatten()
                .all(|v| v.is_finite());
            assert!(finite, "{what} = {value}");
            assert!(
                s.components
                    .iter()
                    .all(|c| c.transform.iter().all(|v| v.is_finite())),
                "{what} = {value}"
            );
        }
    }
}

/// A via's mask opening is on its own side only (PV-CONV-7.5).
#[test]
fn a_bottom_opening_opens_the_bottom_only() {
    let mut b = board();
    let mut v = via(0.0, 0.6, 0.3);
    v.mask[Side::Bottom as usize] = ViaMask::Open { diameter: mm(1.0) };
    b.vias.push(v);
    let s = scene(&b);
    assert!(covers(&s, "mask_top", [0.4, 0.02]));
    assert!(!covers(&s, "mask_bottom", [0.4, 0.02]));
}
