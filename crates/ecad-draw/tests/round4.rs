//! Negative planes, pick bodies, unit letters, layers that were left
//! out, clear runs, text frames and frame zone limits.

use ecad_draw::board::{BoardOptions, board_drawing, board_text_prim, negative_plane};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::tess::Mesh2;
use ecad_draw::{Drawing, Owner, Prim, Pt};
use ecad_model::Board;
use ecad_model::board::{
    BoardText, Component, Drill, Graphic, Hole, KeepOut, Pad, PadShape, TextFrame, TextRole, Track,
    ViaProtection, Zone,
};
use ecad_model::geometry::{
    Contour, HAlign, Point, Polygon, Shape, Size, Stroke, Text, TextStyle, VAlign, mm,
};
use ecad_model::layer::{Layer, LayerSpan, Side};

/// Painted triangles of `mesh` under `at`, away from edges.
fn coats(mesh: &Mesh2, at: Pt) -> usize {
    let cross = |a: Pt, b: Pt| (b[0] - a[0]) * (at[1] - a[1]) - (at[0] - a[0]) * (b[1] - a[1]);
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            let sides = [cross(a, b), cross(b, c), cross(c, a)];
            sides.iter().all(|d| *d > 0.0) || sides.iter().all(|d| *d < 0.0)
        })
        .count()
}

fn copper_at(d: &Drawing, layer: Layer, at: Pt) -> bool {
    let mesh = Mesh2::board_layer(d.layer(&layer.key()).expect("layer drawn"));
    coats(&mesh, at) > 0
}

const PLANE: Layer = Layer::Copper(1);

/// A 4-layer 20 x 20 mm board whose first inner layer is a negative plane.
fn plane_board() -> Board {
    let mut b = Board {
        copper_layer_count: 4,
        negative_planes: vec![PLANE],
        ..Board::default()
    };
    b.outlines
        .push(Contour::rect(Point::ZERO, Point::from_mm(20.0, 20.0)));
    b
}

fn graphic(layer: Layer, shape: Shape, clear: bool) -> Graphic {
    Graphic {
        layer,
        shape,
        stroke: Stroke {
            width: -1,
            ..Stroke::default()
        },
        filled: true,
        component: None,
        net: None,
        clear,
        keepout: None,
        id: None,
    }
}

fn zone(layer: Layer, net: Option<usize>, a: Point, b: Point, priority: i32) -> Zone {
    Zone {
        layer,
        net,
        outline: Contour::rect(a, b),
        fill: vec![Polygon::simple(Contour::rect(a, b))],
        priority,
        holes: Vec::new(),
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    }
}

/// D4-1: a free hole (Gerber drill file) gets no synthesised antipad on a negative plane;
/// the plane image holds its own.
#[test]
fn free_holes_get_no_antipad_on_a_negative_plane() {
    let mut b = plane_board();
    b.holes.push(Hole {
        position: Point::from_mm(5.0, 5.0),
        drill: Drill {
            diameter: mm(0.5),
            ..Drill::default()
        },
        span: None,
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    let plane = negative_plane(&b, PLANE).unwrap();
    assert!(plane.antipads.is_empty(), "{:?}", plane.antipads);
    let d = board_drawing(&b, &BoardOptions::default());
    // 0.3 mm beyond the edge of the hole.
    assert!(copper_at(&d, PLANE, [5.55, 5.02]));
}

/// D4-2: on a negative plane a clear graphic restores the copper earlier graphics removed,
/// and only on the plane.
#[test]
fn clear_graphics_restore_plane_copper() {
    let mut b = plane_board();
    b.graphics.push(graphic(
        PLANE,
        Shape::Circle {
            center: Point::from_mm(10.0, 10.0),
            radius: mm(3.0),
        },
        false,
    ));
    // A spoke across the void, reaching past the board edge.
    b.graphics.push(graphic(
        PLANE,
        Shape::Rect {
            min: Point::from_mm(6.0, 9.5),
            max: Point::from_mm(24.0, 10.5),
            corner_radius: 0,
        },
        true,
    ));
    let d = board_drawing(&b, &BoardOptions::default());
    assert!(copper_at(&d, PLANE, [9.03, 10.02]), "spoke in the void");
    assert!(
        !copper_at(&d, PLANE, [10.03, 11.52]),
        "void beside the spoke"
    );
    assert!(copper_at(&d, PLANE, [15.03, 15.02]), "plane");
    assert!(
        !copper_at(&d, PLANE, [22.03, 10.02]),
        "nothing off the board"
    );
}

/// D4-10: an island zone of another net, winning by priority, is not part of the outer
/// zone's copper, so the outer net's highlight does not light it.
#[test]
fn an_island_zone_is_cut_out_of_the_outer_zone() {
    let mut b = plane_board();
    let gnd = b.intern_net("GND");
    let vcc = b.intern_net("VCC");
    b.zones.push(zone(
        PLANE,
        Some(gnd),
        Point::ZERO,
        Point::from_mm(20.0, 20.0),
        0,
    ));
    b.zones.push(zone(
        PLANE,
        Some(vcc),
        Point::from_mm(5.0, 5.0),
        Point::from_mm(15.0, 15.0),
        1,
    ));
    let d = board_drawing(&b, &BoardOptions::default());
    let layer = d.layer(&PLANE.key()).unwrap();
    for (net, inside, outside) in [(gnd, false, true), (vcc, true, false)] {
        let [_, picked] = Mesh2::board_layer_split(layer, |i| i.net == Some(net));
        assert_eq!(
            coats(&picked, [10.03, 10.02]) > 0,
            inside,
            "net {net} island"
        );
        assert_eq!(coats(&picked, [2.03, 2.02]) > 0, outside, "net {net} ring");
    }
}

/// D4-10. Two Altium boards stored a split island and its surrounding plane
/// without POURINDEX, in opposite orders. Reproduce the topology with plain
/// rectangles and a through via on the island's net.
#[test]
fn equal_priority_plane_islands_own_their_vias_in_both_orders() {
    let mut b = plane_board();
    let host = b.intern_net("HOST");
    let island = b.intern_net("ISLAND");
    let p = Point::from_mm;
    b.zones.extend([
        zone(PLANE, Some(island), p(5.0, 5.0), p(12.0, 12.0), 0),
        zone(PLANE, Some(host), Point::ZERO, p(20.0, 20.0), 0),
    ]);
    for z in &mut b.zones {
        z.fill.clear();
    }
    b.vias.push(ecad_model::board::Via {
        position: p(7.0, 7.0),
        drill: mm(0.4),
        diameter: mm(0.8),
        span: LayerSpan::THROUGH,
        net: Some(island),
        mask: [ecad_model::board::ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    for _ in 0..2 {
        let plane = negative_plane(&b, PLANE).unwrap();
        assert!(plane.antipads.is_empty(), "{:?}", plane.antipads);
        let d = board_drawing(&b, &BoardOptions::default());
        let layer = d.layer(&PLANE.key()).unwrap();
        for (net, inside) in [(host, false), (island, true)] {
            let [_, picked] = Mesh2::board_layer_split(layer, |i| i.net == Some(net));
            assert_eq!(
                coats(&picked, [9.03, 9.02]) > 0,
                inside,
                "island, net {net}"
            );
            assert_eq!(coats(&picked, [2.03, 2.02]) > 0, !inside, "host, net {net}");
        }
        b.zones.reverse();
    }
}

#[test]
fn equal_priority_plane_partial_overlaps_keep_the_existing_order() {
    use ecad_draw::board::plane_zone_beats;
    let mut b = plane_board();
    let p = Point::from_mm;
    b.zones.extend([
        zone(PLANE, Some(0), p(2.0, 2.0), p(8.0, 6.0), 0),
        zone(PLANE, Some(1), p(4.0, 1.0), p(19.0, 19.0), 0),
    ]);
    assert!(plane_zone_beats(&b, 1, 0));
    // Even with every corner inside, crossing a hole is only a partial overlap.
    b.zones[1].outline = Contour::rect(Point::ZERO, p(19.0, 19.0));
    b.zones[1]
        .holes
        .push(Contour::rect(p(3.0, 3.0), p(4.0, 4.0)));
    assert!(plane_zone_beats(&b, 1, 0));
    assert!(!plane_zone_beats(&b, 0, 1));
}

fn knockout_designator(b: &mut Board) {
    b.texts.push(BoardText {
        layer: Layer::Silkscreen(Side::Top),
        text: Text {
            text: "R1".into(),
            position: Point::from_mm(20.0, 15.0),
            rotation: 0.0,
            style: TextStyle {
                height: mm(1.0),
                ..TextStyle::default()
            },
            visible: true,
        },
        role: TextRole::Designator,
        component: Some(0),
        knockout: true,
        frame: None,
        id: None,
    });
}

fn part() -> Board {
    let mut b = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    b.components.push(Component {
        designator: "R1".into(),
        position: Point::from_mm(10.0, 10.0),
        ..Component::default()
    });
    let mut outline = graphic(
        Layer::Silkscreen(Side::Top),
        Shape::Rect {
            min: Point::from_mm(9.0, 9.5),
            max: Point::from_mm(11.0, 10.5),
            corner_radius: 0,
        },
        false,
    );
    outline.filled = false;
    outline.stroke.width = mm(0.1);
    outline.component = Some(0);
    b.graphics.push(outline);
    b
}

/// D4-3: lettering drawn as fills (a knockout plate) does not widen the component's body.
#[test]
fn knockout_lettering_is_not_part_of_the_pick_body() {
    let mut b = part();
    knockout_designator(&mut b);
    let d = board_drawing(&b, &BoardOptions::default());
    let body = d.targets.bodies[&Owner::Component(0)];
    assert!(body.max[0] < 11.2 && body.max[1] < 10.7, "{body:?}");
    let hits = d.hit([15.0, 12.5], 0.0, |_| true);
    assert!(hits.is_empty(), "{hits:?}");
}

/// D4-3: Altium TrueType lettering, drawn as filled ink, does not widen the body either.
#[cfg(feature = "liberation-fonts")]
#[test]
fn truetype_lettering_is_not_part_of_the_pick_body() {
    let mut b = part();
    knockout_designator(&mut b);
    let t = b.texts.last_mut().unwrap();
    t.knockout = false;
    t.text.style.metrics = ecad_model::geometry::TextMetrics::Altium;
    t.text.style.font = Some("Arial".into());
    let d = board_drawing(&b, &BoardOptions::default());
    let silk = d.layer(&Layer::Silkscreen(Side::Top).key()).unwrap();
    assert!(silk.items.iter().any(|i| i.lettering), "drawn as ink");
    let body = d.targets.bodies[&Owner::Component(0)];
    assert!(body.max[0] < 11.2 && body.max[1] < 10.7, "{body:?}");
}

/// D4-7: a component whose every layer is hidden cannot be hovered or box-selected.
#[test]
fn a_component_on_hidden_layers_is_not_pickable() {
    let mut b = part();
    b.pads.push(Pad {
        component: Some(0),
        position: Point::from_mm(10.0, 10.0),
        shape: PadShape::Rect,
        size: Size::new(mm(0.5), mm(0.5)),
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
        ..Pad::default()
    });
    let d = board_drawing(&b, &BoardOptions::default());
    let area = ecad_draw::Bounds {
        min: [9.6, 9.6],
        max: [10.4, 10.4],
    };
    let only = |key: String| move |l: &ecad_draw::DrawLayer| l.key == key;
    let bottom = only(Layer::BOTTOM_COPPER.key());
    let hits = d.hit([9.2, 10.0], 0.0, &bottom);
    assert!(hits.is_empty(), "{hits:?}");
    let boxed = d.intersecting(&area, &bottom);
    assert!(boxed.is_empty(), "{boxed:?}");
    // Its pad's layer alone still makes the part pickable.
    let top = only(Layer::TOP_COPPER.key());
    assert!(d.hit([9.2, 10.0], 0.0, &top).contains(&Owner::Component(0)));
    assert!(d.intersecting(&area, &top).contains(&Owner::Component(0)));
}

/// D4-4: symbols that only share a designator get no unit letter.
#[test]
fn shared_designators_get_no_unit_letter() {
    use ecad_model::schematic::{Field, FieldRole, SchSymbol, Sheet};
    let symbol = |x: f64| SchSymbol {
        designator: "R?".into(),
        unit: 1,
        unit_count: 1,
        position: Point::from_mm(x, 0.0),
        fields: vec![Field {
            name: "Reference".into(),
            text: Text {
                text: "R?".into(),
                position: Point::from_mm(x, 2.0),
                rotation: 0.0,
                style: TextStyle::default(),
                visible: true,
            },
            role: FieldRole::Reference,
            show_name: false,
        }],
        ..SchSymbol::default()
    };
    let sheet = Sheet {
        symbols: vec![symbol(0.0), symbol(20.0)],
        ..Sheet::default()
    };
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let texts: Vec<&str> = d
        .layers
        .iter()
        .flat_map(|l| &l.items)
        .filter_map(|i| match &i.prim {
            Prim::Text { text, .. } if text.starts_with('R') => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["R?", "R?"]);
}

/// D4-5: copper outside the layer count, zone- or track-only layers and keep-out zones are
/// drawn.
#[test]
fn every_layer_with_objects_is_drawn() {
    let track = |layer| Track {
        layer,
        width: mm(0.2),
        shape: Shape::Line {
            start: Point::ZERO,
            end: Point::from_mm(5.0, 0.0),
        },
        net: None,
        component: None,
        id: None,
    };
    let mut b = Board {
        copper_layer_count: 1,
        ..Board::default()
    };
    b.tracks.push(track(Layer::BOTTOM_COPPER));
    b.tracks.push(track(Layer::Copper(3)));
    b.tracks.push(track(Layer::Mechanical(3)));
    b.zones.push(zone(
        Layer::User(1),
        None,
        Point::ZERO,
        Point::from_mm(1.0, 1.0),
        0,
    ));
    let mut keepout = zone(
        Layer::KeepOut,
        None,
        Point::ZERO,
        Point::from_mm(2.0, 2.0),
        0,
    );
    keepout.keepout = Some(KeepOut::default());
    b.zones.push(keepout);
    let d = board_drawing(&b, &BoardOptions::default());
    let keys: Vec<&str> = d.layers.iter().map(|l| l.key.as_str()).collect();
    for layer in [
        Layer::BOTTOM_COPPER,
        Layer::Copper(3),
        Layer::Mechanical(3),
        Layer::User(1),
        Layer::KeepOut,
    ] {
        let l = d
            .layer(&layer.key())
            .unwrap_or_else(|| panic!("{layer:?} in {keys:?}"));
        assert!(!l.items.is_empty(), "{layer:?}");
    }
    // Copper in stack order, seen from the top: bottom first, top last.
    let copper: Vec<&str> = keys
        .iter()
        .copied()
        .filter(|k| k.ends_with("_copper"))
        .collect();
    assert_eq!(copper, ["bottom_copper", "inner3_copper", "top_copper"]);
}

/// D4-5 (e): a keep-out zone on a negative plane is drawn in the keep-out style.
#[test]
fn keepout_zones_on_a_negative_plane_are_drawn() {
    let mut b = plane_board();
    let mut keepout = zone(
        PLANE,
        None,
        Point::from_mm(2.0, 2.0),
        Point::from_mm(4.0, 4.0),
        0,
    );
    keepout.keepout = Some(KeepOut::default());
    b.zones.push(keepout);
    let d = board_drawing(&b, &BoardOptions::default());
    let l = d.layer(&PLANE.key()).unwrap();
    assert!(
        l.items
            .iter()
            .any(|i| i.owner == Some(Owner::Zone(0)) && matches!(i.prim, Prim::Stroke { .. })),
        "{:?}",
        l.items
    );
    // It removes no copper.
    assert!(copper_at(&d, PLANE, [3.03, 3.02]));
}

/// D4-6: hundreds of separate clear runs (knockout texts) tessellate quickly and correctly.
#[test]
fn many_clear_runs_stay_local() {
    let mut b = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    // Plenty of other copper first, which a clear run elsewhere must not rework.
    for i in 0..3000u32 {
        let (x, y) = (f64::from(i % 60), 70.0 + f64::from(i / 60));
        b.tracks.push(Track {
            layer: Layer::TOP_COPPER,
            width: mm(0.3),
            shape: Shape::Line {
                start: Point::from_mm(x, y),
                end: Point::from_mm(x + 0.6, y + 0.4),
            },
            net: None,
            component: None,
            id: None,
        });
    }
    for i in 0..400u32 {
        let (x, y) = (f64::from(i % 20) * 3.0, f64::from(i / 20) * 3.0);
        let square = |d: f64| Shape::Rect {
            min: Point::from_mm(x + d, y + d),
            max: Point::from_mm(x + 2.0 - d, y + 2.0 - d),
            corner_radius: 0,
        };
        b.graphics
            .push(graphic(Layer::TOP_COPPER, square(0.0), false));
        b.graphics
            .push(graphic(Layer::TOP_COPPER, square(0.5), true));
    }
    let d = board_drawing(&b, &BoardOptions::default());
    let started = std::time::Instant::now();
    let mesh = Mesh2::board_layer(d.layer(&Layer::TOP_COPPER.key()).unwrap());
    let took = started.elapsed();
    eprintln!("D4-6: {took:?}");
    assert!(took.as_secs_f32() < 20.0, "{took:?}");
    for (x, y) in [(0.0, 0.0), (57.0, 57.0), (30.0, 21.0)] {
        assert!(coats(&mesh, [x + 0.23, y + 0.21]) > 0, "frame at {x},{y}");
        assert_eq!(coats(&mesh, [x + 1.03, y + 1.02]), 0, "cleared at {x},{y}");
    }
}

/// D4-8: text with a frame sits inside the frame at the frame's alignment, turned with the
/// text; a framed knockout uses the frame as its plate.
#[test]
fn framed_text_is_placed_inside_its_frame() {
    let framed = |rotation: f64, knockout: bool| BoardText {
        layer: Layer::Silkscreen(Side::Top),
        text: Text {
            text: "AB".into(),
            position: Point::from_mm(10.0, 10.0),
            rotation,
            style: TextStyle {
                height: mm(2.0),
                ..TextStyle::default()
            },
            visible: true,
        },
        role: TextRole::Plain,
        component: None,
        knockout,
        frame: Some(TextFrame {
            size: Size::new(mm(20.0), mm(10.0)),
            border: mm(1.0),
            horizontal: HAlign::Right,
            vertical: VAlign::Top,
        }),
        id: None,
    };
    let close = |a: Pt, b: Pt| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
    for (rotation, at) in [(0.0, [29.0, 19.0]), (90.0, [1.0, 29.0])] {
        let Prim::Text {
            position, anchor, ..
        } = board_text_prim(&framed(rotation, false))
        else {
            panic!("text expected");
        };
        assert!(close(position, at), "{rotation}: {position:?}");
        assert_eq!((anchor.h, anchor.v), (HAlign::Right, VAlign::Top));
    }
    let mut b = Board::default();
    b.texts.push(framed(0.0, true));
    let d = board_drawing(&b, &BoardOptions::default());
    let silk = d.layer(&Layer::Silkscreen(Side::Top).key()).unwrap();
    let plate = silk.items.iter().find(|i| !i.clear).unwrap().bounds();
    assert!(
        close(plate.min, [10.0, 10.0]) && close(plate.max, [30.0, 20.0]),
        "{plate:?}"
    );
}

/// D4-13: a corrupt zone count draws a bounded frame.
#[test]
fn frame_zone_counts_are_bounded() {
    use ecad_model::schematic::{PageFrame, Sheet};
    let sheet = Sheet {
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        frame: Some(PageFrame {
            border: true,
            title_block: false,
            zones_x: u32::MAX,
            zones_y: u32::MAX,
            margin: mm(5.08),
            color: None,
            text_height: 0,
            text_font: None,
        }),
        ..Sheet::default()
    };
    let d = sheet_drawing(&sheet, &SheetTheme::altium());
    let items: usize = d.layers.iter().map(|l| l.items.len()).sum();
    assert!(items < 10_000, "{items}");
}

/// D4-13: a very long dashed line is drawn solid instead of as millions of marks.
#[test]
fn very_long_dashed_lines_are_bounded() {
    let pattern = [1.0, 0.5];
    let short = ecad_draw::dashed(&[[0.0, 0.0], [30.0, 0.0]], false, &pattern);
    assert_eq!(short.len(), 20);
    let long = ecad_draw::dashed(&[[0.0, 0.0], [2_000_000.0, 0.0]], false, &pattern);
    assert_eq!(long.len(), 1);
}
