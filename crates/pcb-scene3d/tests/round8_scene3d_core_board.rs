//! PV-SCN-2 to 4: holes, foils, vias, polygons, odd stack regions, placeholders and
//! coordinates far off the board.

use ecad_model::board::{
    Board, BoardText, Component, Drill, Graphic, Hole, Model3d, Pad, PadKind, StackRegion,
    TextRole, Track, Via, ViaMask, Zone,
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
