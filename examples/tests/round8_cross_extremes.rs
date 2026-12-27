//! A design read from JSON can hold any 64-bit number. Whatever one of them is, the drawings,
//! the SVG and the 3D scene come out without a panic and with finite vertices (PV-LIMIT-1.1).
#![allow(missing_docs, reason = "a test file has no public items to document")]

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::tess::Mesh2;
use ecad_model::board::{Board, BoardText, Graphic, Pad, PadShape, TextFrame, TextRole, Track};
use ecad_model::geometry::{
    Contour, Fill, HAlign, PathSegment, Point, Polygon, Shape, Size, Stroke, Text, TextStyle,
    VAlign, mm,
};
use ecad_model::layer::{Layer, Side};
use ecad_model::schematic::SchGraphic;
use ecad_model::{Design, Schematic};
use pcb_scene3d::{SceneOptions, build_scene};
use serde_json::Value;

const BOTH: [Side; 2] = [Side::Top, Side::Bottom];

fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn every_shape() -> Vec<Shape> {
    let outline = Contour {
        start: p(1.0, 1.0),
        segments: vec![
            PathSegment::Line { to: p(4.0, 1.0) },
            PathSegment::Arc {
                center: p(4.0, 2.0),
                to: p(4.0, 3.0),
                sweep: 180.0,
            },
            PathSegment::Line { to: p(1.0, 1.0) },
        ],
    };
    vec![
        Shape::Line {
            start: p(1.0, 2.0),
            end: p(5.0, 3.0),
        },
        Shape::Arc {
            center: p(5.0, 5.0),
            radius: mm(2.0),
            start_angle: 10.0,
            sweep: 200.0,
        },
        Shape::Circle {
            center: p(6.0, 6.0),
            radius: mm(1.0),
        },
        Shape::Ellipse {
            center: p(6.0, 3.0),
            radius_x: mm(1.0),
            radius_y: mm(2.0),
            rotation: 30.0,
        },
        Shape::Rect {
            min: p(2.0, 2.0),
            max: p(5.0, 4.0),
            corner_radius: mm(0.5),
        },
        Shape::Polyline {
            points: vec![p(1.0, 1.0), p(2.0, 3.0), p(3.0, 1.0)],
        },
        Shape::Polygon(Polygon {
            holes: vec![Contour::rect(p(2.0, 1.5), p(3.0, 2.0))],
            outline,
        }),
        Shape::Bezier {
            points: [p(1.0, 1.0), p(2.0, 4.0), p(4.0, 4.0), p(5.0, 1.0)],
        },
    ]
}

fn stroke() -> Stroke {
    Stroke {
        width: mm(0.2),
        ..Stroke::default()
    }
}

/// The demo board cut down to a few items of each kind, with every shape of graphic and pad.
fn small_board(mut b: Board) -> Board {
    b.components.truncate(2);
    b.tracks.truncate(1);
    b.vias.truncate(1);
    b.texts.truncate(1);
    b.graphics.clear();
    b.zones.truncate(1);
    for z in &mut b.zones {
        z.fill = vec![Polygon {
            outline: Contour::rect(p(3.0, 3.0), p(20.0, 20.0)),
            holes: vec![Contour::rect(p(5.0, 5.0), p(8.0, 8.0))],
        }];
    }
    let drilled = b.pads.iter().find(|p| p.drill.is_some()).cloned();
    b.pads.truncate(1);
    b.pads.extend(drilled);
    let size = Size::new(mm(1.0), mm(2.0));
    for shape in [
        PadShape::Oval,
        PadShape::RoundRect {
            corner_radius: mm(0.2),
        },
        PadShape::Chamfered {
            chamfer: mm(0.3),
            corners: [true, false, true, false],
            corner_radius: mm(0.1),
        },
        PadShape::Octagon,
        PadShape::Trapezoid {
            delta: Size::new(mm(0.2), 0),
        },
        PadShape::Custom {
            polygons: vec![Polygon::simple(Contour::rect(p(-1.0, -1.0), p(1.0, 0.5)))],
        },
    ] {
        b.pads.push(Pad {
            position: p(10.0, 10.0),
            rotation: 30.0,
            mask_margin: Some(mm(0.05)),
            shape,
            size,
            ..Pad::default()
        });
    }
    for shape in every_shape() {
        for (layer, filled) in [
            (Layer::TOP_COPPER, true),
            (Layer::Silkscreen(Side::Top), false),
        ] {
            b.graphics.push(Graphic {
                layer,
                shape: shape.clone(),
                stroke: stroke(),
                filled,
                component: None,
                net: None,
                clear: false,
                keepout: None,
                id: None,
            });
        }
        if let Shape::Arc { .. } = shape {
            b.tracks.push(Track {
                layer: Layer::TOP_COPPER,
                width: mm(0.2),
                shape,
                net: Some(0),
                component: None,
                id: None,
            });
        }
    }
    b.texts.push(BoardText {
        layer: Layer::TOP_COPPER,
        text: Text {
            text: "Label text".into(),
            position: p(5.0, 12.0),
            rotation: 90.0,
            style: TextStyle {
                height: mm(1.0),
                ..TextStyle::default()
            },
            visible: true,
        },
        role: TextRole::Plain,
        component: None,
        knockout: true,
        frame: Some(TextFrame {
            size: Size::new(mm(6.0), mm(2.0)),
            border: mm(0.2),
            horizontal: HAlign::Left,
            vertical: VAlign::Bottom,
        }),
        id: None,
    });
    for pad in &mut b.pads {
        pad.component = pad.component.filter(|&c| c < b.components.len());
    }
    for z in &mut b.zones {
        z.component = None;
    }
    b.cutouts.push(Contour::rect(p(15.0, 15.0), p(17.0, 17.0)));
    b
}

fn small_schematic(mut s: Schematic) -> Schematic {
    s.sheets.truncate(1);
    for sheet in &mut s.sheets {
        sheet.symbols.truncate(3);
        sheet.wires.truncate(2);
        sheet.labels.truncate(3);
        sheet.texts.truncate(2);
        for shape in every_shape() {
            sheet.graphics.push(SchGraphic {
                shape,
                stroke: stroke(),
                fill: Fill::Background,
            });
        }
    }
    s
}

/// One path per kind of number: list positions do not matter, the variant of a shape does.
fn numbers(v: &Value, path: &str, kind: &str, out: &mut BTreeMap<String, String>) {
    match v {
        Value::Object(m) => {
            let tag = m.get("kind").or(m.get("type")).and_then(Value::as_str);
            let keys: Vec<&str> = match tag {
                Some(t) => vec![t],
                None => m.keys().map(String::as_str).collect(),
            };
            // The names of the fields tell variants apart where there is no tag.
            let tag = keys.join(",");
            for (k, v) in m {
                numbers(v, &format!("{path}/{k}"), &format!("{kind}/{tag}/{k}"), out);
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                numbers(v, &format!("{path}/{i}"), &format!("{kind}/*"), out);
            }
        }
        Value::Number(_) => {
            out.entry(kind.to_owned())
                .or_insert_with(|| path.to_owned());
        }
        _ => {}
    }
}

fn finite<const N: usize>(what: &str, points: &[[f32; N]]) {
    let bad = points.iter().position(|p| !p.iter().all(|v| v.is_finite()));
    assert_eq!(bad, None, "{what}: a vertex is not finite");
}

fn draw(d: &Design, sides: &[Side]) {
    for sheet in d.schematic.iter().flat_map(|s| &s.sheets) {
        for theme in [SheetTheme::kicad(), SheetTheme::altium()] {
            let drawing = sheet_drawing(sheet, &theme);
            for l in &drawing.layers {
                let mut mesh = Mesh2::default();
                for item in &l.items {
                    mesh.add(&item.prim, l.color);
                }
                finite("sheet", &mesh.positions);
            }
            let svg = ecad_svg::render_drawing(&drawing, &|_| true);
            assert!(
                !svg.contains("NaN") && !svg.contains("inf"),
                "SVG of the sheet"
            );
        }
    }
    if let Some(b) = &d.board {
        for &side in sides {
            let options = BoardOptions {
                side,
                ..BoardOptions::default()
            };
            let drawing = board_drawing(b, &options);
            for l in &drawing.layers {
                finite("board", &Mesh2::board_layer(l).positions);
            }
            let svg = ecad_svg::render_drawing(&drawing, &|_| true);
            assert!(!svg.contains("NaN"), "SVG of the board");
        }
        // Coarse, for speed: the arithmetic is the same.
        let options = SceneOptions {
            tolerance: 0.05,
            ..SceneOptions::default()
        };
        let scene = build_scene(b, &options);
        for m in &scene.meshes {
            finite(&m.name, &m.positions);
            finite(&m.name, &m.normals);
        }
    }
}

fn check(design: &Design) {
    draw(design, &BOTH);
    let json = serde_json::to_value(design).unwrap();
    let mut paths = BTreeMap::new();
    numbers(&json, "", "", &mut paths);
    assert!(paths.len() > 40, "{}", paths.len());
    let paths: Vec<&String> = paths.values().collect();
    let part = |paths: &[&String]| {
        let mut bad = Vec::new();
        let mut read = 0;
        for path in paths {
            for (v, side) in [(i64::MIN, Side::Top), (i64::MAX, Side::Bottom)] {
                let mut changed = json.clone();
                *changed.pointer_mut(path).unwrap() = v.into();
                let Ok(d) = serde_json::from_value::<Design>(changed) else {
                    continue;
                };
                read += 1;
                if catch_unwind(AssertUnwindSafe(|| draw(&d, &[side]))).is_err() {
                    bad.push(format!("{path} = {v}"));
                }
            }
        }
        (read, bad)
    };
    let (mut read, mut bad) = (0, Vec::new());
    std::thread::scope(|s| {
        let chunks = paths.chunks(paths.len().div_ceil(4));
        let runs: Vec<_> = chunks.map(|c| s.spawn(|| part(c))).collect();
        for run in runs {
            let (n, failed) = run.join().unwrap();
            read += n;
            bad.extend(failed);
        }
    });
    assert!(read > 80, "{read}");
    assert!(bad.is_empty(), "{} of {read} designs: {bad:#?}", bad.len());
}

#[test]
fn a_board_with_any_coordinate_draws() {
    let demo = pcb_viewer_examples::design();
    check(&Design {
        board: demo.board.map(small_board),
        ..Design::default()
    });
}

#[test]
fn a_sheet_with_any_coordinate_draws() {
    let demo = pcb_viewer_examples::design();
    check(&Design {
        schematic: demo.schematic.map(small_schematic),
        ..Design::default()
    });
}

/// An arc of 3.5e38 degrees in a filled outline takes no more time than a full circle.
#[test]
fn an_arc_with_a_huge_sweep_draws_fast() {
    let mut b = small_board(pcb_viewer_examples::board());
    for sweep in [3.5e38, -3.5e38] {
        for g in &mut b.graphics {
            if let Shape::Polygon(p) = &mut g.shape
                && let Some(PathSegment::Arc { sweep: s, .. }) = p.outline.segments.get_mut(1)
            {
                *s = sweep;
            }
        }
        let design = Design {
            board: Some(b.clone()),
            ..Design::default()
        };
        let start = std::time::Instant::now();
        draw(&design, &BOTH);
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }
}
