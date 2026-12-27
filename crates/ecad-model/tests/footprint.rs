//! Parts taken off a board and put on one (`PV-BOARD-12`).

use ecad_model::board::{
    Board, BoardText, Component, Drill, Graphic, Hole, Islands, Jumper, Model3d, ModelFormat,
    ModelSource, Pad, PadCopper, PadJoin, PadShape, Thermal, Track, Via, ViaMask, ViaProtection,
    Zone, ZoneSettings,
};
use ecad_model::geometry::{
    Contour, Point3, Polygon, Shape, Size, Stroke, Text, mm, normalize_degrees,
};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::{Coord, Point};

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

/// A footprint with a thing of every kind, none of them symmetric.
fn footprint() -> Board {
    let wedge = Contour::from_points(&[at(0.0, 0.0), at(2.0, 0.0), at(0.0, 1.0)]);
    let pad = |number: &str, position, shape| Pad {
        component: Some(0),
        number: number.into(),
        position,
        rotation: 30.0,
        shape,
        size: Size::new(mm(2.0), mm(1.0)),
        ..Pad::default()
    };
    let chamfered = PadShape::Chamfered {
        corner_radius: mm(0.1),
        chamfer: mm(0.2),
        corners: [true, false, false, false],
    };
    let custom = PadShape::Custom {
        polygons: vec![Polygon::simple(wedge.clone())],
    };
    let taper = PadShape::Trapezoid {
        delta: Size::new(0, mm(0.4)),
    };
    let top = LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::TOP_COPPER,
    };
    let body = Model3d {
        source: ModelSource::Extruded {
            outline: wedge.clone(),
            standoff: 0,
            height: mm(1.0),
            color: None,
        },
        format: ModelFormat::Extruded,
        offset: Point3::default(),
        ..Model3d::from_path("")
    };
    let component = Component {
        footprint: "THING".into(),
        library: Some("parts".into()),
        models: vec![body],
        height: Some(mm(1.0)),
        exclude_from_position: true,
        net_ties: vec![vec!["1".into(), "2".into()]],
        ..Component::default()
    };
    let slot = Drill {
        diameter: mm(0.5),
        slot_length: Some(mm(0.8)),
        slot_rotation: 20.0,
        offset: at(0.1, 0.2),
        plated: true,
    };
    let half = Shape::Arc {
        center: at(1.0, 1.0),
        radius: mm(1.0),
        start_angle: 10.0,
        sweep: 120.0,
    };
    let mut text = Text::new("A", at(1.0, 3.0));
    text.rotation = 15.0;
    let part = Some(0);
    Board {
        components: vec![component],
        pads: vec![
            Pad {
                copper: Some(top),
                mask: [true, false],
                paste: [true, false],
                ..pad("1", at(1.0, 2.0), chamfered)
            },
            Pad {
                layer_overrides: vec![(
                    Layer::Copper(1),
                    PadCopper {
                        shape: PadShape::Rect,
                        size: Size::new(mm(1.0), mm(1.0)),
                        offset: at(0.1, 0.3),
                    },
                )],
                drill: Some(slot),
                ..pad("2", at(-3.0, 1.0), taper)
            },
            pad("3", at(4.0, -1.0), custom),
        ],
        tracks: vec![Track {
            component: part,
            ..Track::new(Layer::TOP_COPPER, mm(0.2), half.clone())
        }],
        vias: vec![Via {
            span: LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::Copper(2),
            },
            mask: [ViaMask::Open { diameter: mm(0.7) }, ViaMask::Covered],
            layer_diameters: vec![(Layer::Copper(2), mm(0.5))],
            protection: ViaProtection {
                plugged: [true, false],
                ..ViaProtection::default()
            },
            component: part,
            ..Via::new(at(0.5, 0.7), mm(0.6), mm(0.3))
        }],
        zones: vec![Zone {
            component: part,
            ..Zone::new(Layer::Copper(1), wedge)
        }],
        graphics: vec![
            Graphic {
                component: part,
                ..Graphic::new(Layer::Silkscreen(Side::Top), half, Stroke::default())
            },
            Graphic {
                component: part,
                ..Graphic::new(
                    Layer::Mechanical(13),
                    Shape::Line {
                        start: at(0.0, 0.0),
                        end: at(1.0, 2.0),
                    },
                    Stroke::default(),
                )
            },
        ],
        texts: vec![BoardText {
            component: part,
            ..BoardText::new(Layer::Silkscreen(Side::Top), text)
        }],
        holes: vec![Hole {
            position: at(5.0, 5.0),
            drill: slot,
            component: part,
            ..Hole::default()
        }],
        jumpers: vec![Jumper {
            pads: vec![0, 2],
            drawn: true,
        }],
        ..Board::new(6)
    }
}

/// A board with other things on it.
fn board() -> Board {
    let mut board = Board::new(6);
    board.layer_pairs = vec![[Layer::Mechanical(13), Layer::Mechanical(14)]];
    board.components.push(Component {
        designator: "C9".into(),
        ..Component::default()
    });
    board.pads.push(Pad {
        component: Some(0),
        ..Pad::default()
    });
    board.holes.push(Hole::default());
    board
}

fn near(a: Point, b: Point) -> bool {
    a.distance(b) < 3.0
}

#[test]
fn a_placed_footprint_comes_off_the_board_as_it_was() {
    // PV-BOARD-12.1, PV-BOARD-12.2
    let library = footprint();
    for side in [Side::Top, Side::Bottom] {
        for turn in [0.0, 90.0, 270.0] {
            let mut board = board();
            let part = board.place_footprint(&library, at(20.0, 10.0), turn, side);
            assert_eq!((part, board.components[part].side), (1, side));
            assert_eq!(board.jumpers[0].pads, [1, 3]);
            assert_library(board.footprint_of(part).unwrap());
        }
    }
    assert!(board().footprint_of(7).is_none());
}

/// Compares a footprint with [`footprint`]. Angles of arcs are worked out from their ends.
fn assert_library(mut back: Board) {
    let library = footprint();
    // PV-BOARD-4.11
    assert_eq!(back.components[0].net_ties, [["1", "2"]]);
    for (new, old) in back.tracks.iter_mut().zip(&library.tracks) {
        same_arc(&mut new.shape, &old.shape);
    }
    for (new, old) in back.graphics.iter_mut().zip(&library.graphics) {
        same_arc(&mut new.shape, &old.shape);
    }
    assert_eq!(back, library);
}

fn same_arc(new: &mut Shape, old: &Shape) {
    if let (Shape::Arc { start_angle: a, .. }, Shape::Arc { start_angle: b, .. }) = (new, old) {
        assert!((*a - b).abs() < 1e-4, "{a} {b}");
        *a = *b;
    }
}

#[test]
fn copper_and_openings_of_a_bottom_part_are_where_its_frame_has_them() {
    // PV-BOARD-12.2
    let library = footprint();
    let mut board = board();
    let part = board.place_footprint(&library, at(20.0, 10.0), 37.0, Side::Bottom);
    let part = board.components[part].clone();
    let corners = |pad: &Pad, layer| -> Vec<Point> {
        let copper = pad.copper_on(layer).unwrap();
        let polygons = pad.placed_polygons(&copper, 0);
        polygons[0].outline.flatten(1.0)
    };
    let pairs = [
        (0, Layer::TOP_COPPER, Layer::BOTTOM_COPPER),
        (1, Layer::Copper(1), Layer::Copper(4)),
        (1, Layer::Copper(3), Layer::Copper(3)),
        (2, Layer::TOP_COPPER, Layer::BOTTOM_COPPER),
    ];
    for (i, before, after) in pairs {
        let placed = corners(&board.pads[i + 1], after);
        for corner in corners(&library.pads[i], before) {
            let expected = part.local_to_board(corner);
            let gap = placed.iter().map(|p| p.distance(expected));
            assert!(gap.fold(f64::MAX, f64::min) < 3.0, "pad {i} {after:?}");
        }
    }
    let first = &board.pads[1];
    assert_eq!((first.mask, first.paste), ([false, true], [false, true]));
    let drill = |pad: &Pad| {
        let drill = pad.drill.unwrap();
        let outline = drill.contour(pad.position, pad.rotation);
        outline.bbox().center()
    };
    let hole = part.local_to_board(drill(&library.pads[1]));
    assert!(near(drill(&board.pads[2]), hole));

    let via = &board.vias[0];
    assert_eq!(via.span.from, Layer::Copper(3));
    assert_eq!(via.span.to, Layer::BOTTOM_COPPER);
    assert_eq!(via.layer_diameters, [(Layer::Copper(3), mm(0.5))]);
    assert!(via.tented(Side::Top) && !via.tented(Side::Bottom));
    assert_eq!(via.protection.plugged, [false, true]);
    assert_eq!(board.zones[0].layer, Layer::Copper(4));
    assert_eq!(board.graphics[0].layer, Layer::Silkscreen(Side::Bottom));
    assert_eq!(board.graphics[1].layer, Layer::Mechanical(14));
    let text = &board.texts[0].text;
    assert!(text.style.mirrored);
    // A mirrored text runs against its angle.
    let along = Point::new(-mm(1.0), 0).rotated(Point::ZERO, text.rotation);
    let was = Point::new(mm(1.0), 0).rotated(Point::ZERO, library.texts[0].text.rotation);
    let along_local = part.board_to_local(part.position + along);
    assert!(near(along_local, was), "{along_local:?} {was:?}");
    let slot = &board.holes[1];
    let direction = |angle: f64| normalize_degrees(angle) % 180.0;
    let turned = direction(slot.drill.slot_rotation);
    assert!((turned - direction(37.0 - 20.0)).abs() < 1e-9);
    let center = part.local_to_board(at(5.1, 5.2));
    assert!(near(slot.drill.center(slot.position, 0.0), center));
}

#[test]
fn a_selected_footprint_is_framed_by_all_its_copper() {
    // PV-BOARD-2.6
    use ecad_model::board::KeepOut;
    use ecad_model::geometry::BBox;
    use std::collections::BTreeSet;

    let mut library = footprint();
    // Each edge comes from a different object, all without nets.
    library.vias[0].position = at(9.0, 0.0);
    library.tracks[0].shape = Shape::Line {
        start: at(-9.0, 0.0),
        end: Point::ZERO,
    };
    library.zones[0].outline = Contour::rect(at(0.0, -9.0), at(1.0, -8.0));
    let graphic = &mut library.graphics[0];
    graphic.layer = Layer::TOP_COPPER;
    graphic.shape = Shape::Circle {
        center: at(0.0, 9.0),
        radius: mm(1.0),
    };
    graphic.stroke.width = mm(0.2);

    let far = at(100.0, 100.0);
    library.graphics[1].shape = Shape::Line {
        start: Point::ZERO,
        end: far,
    };
    library.graphics.push(Graphic {
        layer: Layer::TOP_COPPER,
        clear: true,
        ..library.graphics[1].clone()
    });
    library.zones.push(Zone {
        keepout: Some(KeepOut::ALL),
        ..Zone::new(Layer::TOP_COPPER, Contour::rect(Point::ZERO, far))
    });
    library.pads[0].copper = None;
    library.pads[0].position = far;

    let mut board = board();
    let part = board.place_footprint(&library, at(20.0, 20.0), 90.0, Side::Bottom);
    // The bottom placement exchanges X and Y.
    let bounds = board.bbox_of(&[part].into(), &BTreeSet::new());
    assert_eq!(
        bounds,
        BBox {
            min: at(11.0, 10.9),
            max: at(30.1, 29.3),
        }
    );
}

#[test]
fn a_footprint_has_nothing_of_the_placed_part() {
    // PV-BOARD-12.1
    let mut board = board();
    let part = board.place_footprint(&footprint(), Point::ZERO, 0.0, Side::Top);
    let net = board.intern_net("GND");
    let component = &mut board.components[part];
    component.designator = "U1".into();
    component.uid = Some("u".into());
    component.id = Some("i".into());
    component.properties.insert("MPN".into(), "X".into());
    let pad = &mut board.pads[1];
    pad.net = Some(net);
    pad.id = Some("p".into());
    pad.function = Some("VCC".into());
    board.tracks[0].id = Some("t".into());
    assert_library(board.footprint_of(part).unwrap());
}

#[test]
fn layers_have_their_other_side_on_the_board() {
    // PV-BOARD-12.3
    let board = board();
    for (layer, other) in [
        (Layer::TOP_COPPER, Layer::BOTTOM_COPPER),
        (Layer::Copper(1), Layer::Copper(4)),
        (Layer::Mechanical(13), Layer::Mechanical(14)),
        (
            Layer::SolderMask(Side::Top),
            Layer::SolderMask(Side::Bottom),
        ),
    ] {
        assert_eq!(board.flipped_layer(layer), other);
        assert_eq!(board.flipped_layer(other), layer);
    }
    // Neither has one here.
    for layer in [Layer::Copper(9), Layer::Copper(5), Layer::Mechanical(1)] {
        assert_eq!(board.flipped_layer(layer), layer);
    }
}

#[cfg(feature = "serde")]
#[test]
fn what_only_a_source_knows_of_an_item_is_kept_as_json() {
    // PV-BOARD-4.9, PV-BOARD-4.10, PV-BOARD-5.11, PV-BOARD-1.9
    let mut board = footprint();
    let plain = serde_json::to_value(Board::new(2)).unwrap();
    assert!(plain.get("layer_pairs").is_none());
    let id = || Some("7".to_owned());
    board.tracks[0].id = id();
    board.vias[0].id = id();
    board.zones[0].id = id();
    board.graphics[0].id = id();
    board.texts[0].id = id();
    board.holes[0].id = id();
    board.pads[0].function = Some("VCC".into());
    board.layer_pairs = vec![[Layer::Mechanical(1), Layer::Mechanical(2)]];
    let mut rout = ecad_model::layer::LayerInfo::new(Layer::User(4), "rout");
    rout.function = Some("ROUT".into());
    board.layers.push(rout);
    let json = serde_json::to_string(&board).unwrap();
    assert_eq!(serde_json::from_str::<Board>(&json).unwrap(), board);
    let width: Coord = 5;
    let line = Shape::Line {
        start: Point::ZERO,
        end: Point::ZERO,
    };
    let track = serde_json::to_value(Track::new(Layer::TOP_COPPER, width, line)).unwrap();
    assert!(track.get("id").is_none());
}

/// How a power area with large pads is filled.
fn own_settings() -> ZoneSettings {
    let relief = Thermal {
        gap: mm(0.5),
        spoke: mm(0.3),
    };
    ZoneSettings {
        clearance: Some(mm(3.0)),
        pads: Some(PadJoin::ThermalHoles(relief)),
        islands: Some(Islands::RemoveBelow {
            area: 10_000_000_000_000,
        }),
        ..ZoneSettings::default()
    }
}

#[test]
fn an_area_keeps_how_it_is_filled_off_the_board() {
    // PV-BOARD-8.4
    let mut board = footprint();
    board.zones[0].settings = Some(own_settings());
    let off = board.footprint_of(0).unwrap();
    assert_eq!(off.zones[0].settings, Some(own_settings()));
}

#[cfg(feature = "serde")]
#[test]
fn an_area_keeps_how_it_is_filled_as_json() {
    // PV-BOARD-8.4
    let mut zone = footprint().zones.remove(0);
    let plain = serde_json::to_value(&zone).unwrap();
    assert!(plain.get("settings").is_none());
    zone.settings = Some(own_settings());
    let json = serde_json::to_value(&zone).unwrap();
    let settings = serde_json::json!({
        "clearance": 3_000_000,
        "pads": {"kind": "thermal_holes", "gap": 500_000, "spoke": 300_000},
        "islands": {"kind": "remove_below", "area": 10_000_000_000_000_i64},
    });
    assert_eq!(json["settings"], settings);
    assert_eq!(serde_json::from_value::<Zone>(json).unwrap(), zone);
}

#[test]
fn a_shape_is_drawn_along_its_lines() {
    // PV-BOARD-9.5
    let ends = |shape: &Shape| {
        let lines = shape.lines(1000.0);
        let [line] = &lines[..] else {
            panic!("{shape:?}")
        };
        (line[0], line[line.len() - 1], line.len())
    };
    let (min, max) = (at(0.0, 0.0), at(2.0, 1.0));
    let rect = Shape::Rect {
        min,
        max,
        corner_radius: 0,
    };
    assert_eq!(ends(&rect), (min, min, 5));
    let line = Shape::Line {
        start: min,
        end: max,
    };
    assert_eq!(ends(&line), (min, max, 2));
    let ellipse = Shape::Ellipse {
        center: at(1.0, 1.0),
        radius_x: mm(2.0),
        radius_y: mm(1.0),
        rotation: 90.0,
    };
    let (start, end, count) = ends(&ellipse);
    assert!(near(start, at(1.0, 3.0)) && start == end && count > 8);
    let curve = Shape::Bezier {
        points: [min, at(0.0, 1.0), at(2.0, 0.0), max],
    };
    let (start, end, count) = ends(&curve);
    assert!((start, end) == (min, max) && count > 4);
    let ring = Shape::Polygon(Polygon {
        outline: Contour::circle(min, mm(2.0)),
        holes: vec![Contour::circle(min, mm(1.0))],
    });
    let radii = ring.lines(1000.0);
    let radii: Vec<_> = radii.iter().map(|l| l[0].distance(min) as Coord).collect();
    assert_eq!(radii, [mm(2.0), mm(1.0)]);
}
