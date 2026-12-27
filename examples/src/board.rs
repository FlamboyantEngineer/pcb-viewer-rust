//! The demo board: parts, pads, silkscreen, simple 3D bodies, routing and pours.

use ecad_model::board::{
    Board, BoardText, Component, Drill, Graphic, Hole, Model3d, ModelFormat, ModelSource,
    NetInterner, Pad, PadKind, PadShape, TextRole, Track, Via, ViaMask, ViaProtection, Zone,
};
use ecad_model::geometry::{
    Color, Contour, HAlign, Point, Polygon, Shape, Size, Stroke, Text, TextStyle, VAlign, mm,
};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};

use crate::{pour, routes};

/// Board size, millimetres.
const WIDTH: f64 = 52.0;
const HEIGHT: f64 = 34.0;

const BLACK: Color = Color::rgb(0x2b, 0x2b, 0x2e);
const TIN: Color = Color::rgb(0xc9, 0xca, 0xc8);
const GOLD: Color = Color::rgb(0xd9, 0xb0, 0x4c);
const CERAMIC: Color = Color::rgb(0xb8, 0x9a, 0x72);
const WHITE: Color = Color::rgb(0xe9, 0xe9, 0xe4);
const GREEN: Color = Color::rgb(0x2e, 0x7d, 0x4f);

/// One box or cylinder of a part's body, in the part's own frame, millimetres.
struct Body {
    outline: Contour,
    from: f64,
    to: f64,
    color: Color,
}

fn block(x: f64, y: f64, w: f64, h: f64, z: [f64; 2], color: Color) -> Body {
    Body {
        outline: Contour::rect(
            Point::from_mm(x - w / 2.0, y - h / 2.0),
            Point::from_mm(x + w / 2.0, y + h / 2.0),
        ),
        from: z[0],
        to: z[1],
        color,
    }
}

/// What a footprint draws, in its own frame.
#[derive(Default)]
struct Footprint {
    name: &'static str,
    /// Number, x, y, width, height, drill (0 for none).
    pads: Vec<(String, [f64; 5])>,
    silk: Vec<Shape>,
    /// Half width and height of the courtyard.
    courtyard: [f64; 2],
    bodies: Vec<Body>,
    /// Where the designator goes.
    label: [f64; 2],
}

fn line(a: [f64; 2], b: [f64; 2]) -> Shape {
    Shape::Line {
        start: Point::from_mm(a[0], a[1]),
        end: Point::from_mm(b[0], b[1]),
    }
}

fn dot(x: f64, y: f64) -> Shape {
    Shape::Circle {
        center: Point::from_mm(x, y),
        radius: mm(0.15),
    }
}

/// The two horizontal edges of a box, for parts with pads left and right.
fn bars(w: f64, h: f64) -> Vec<Shape> {
    [h, -h].map(|y| line([-w, y], [w, y])).into_iter().collect()
}

fn chip(name: &'static str, body: Color, height: f64) -> Footprint {
    Footprint {
        name,
        pads: vec![
            ("1".into(), [-0.8, 0.0, 0.8, 0.95, 0.0]),
            ("2".into(), [0.8, 0.0, 0.8, 0.95, 0.0]),
        ],
        silk: bars(0.25, 0.6),
        courtyard: [1.45, 0.75],
        bodies: vec![
            block(-0.65, 0.0, 0.3, 0.8, [0.0, height], TIN),
            block(0.0, 0.0, 1.0, 0.8, [0.0, height], body),
            block(0.65, 0.0, 0.3, 0.8, [0.0, height], TIN),
        ],
        label: [0.0, 1.35],
    }
}

fn led(name: &'static str, lens: Color) -> Footprint {
    let mut f = chip(name, WHITE, 0.35);
    f.bodies.push(block(0.0, 0.0, 0.9, 0.7, [0.35, 0.65], lens));
    f.silk.push(line([-1.5, 0.6], [-1.5, -0.6]));
    f
}

fn sot223() -> Footprint {
    let pin = |x: f64| block(x, -2.6, 0.7, 1.8, [0.0, 0.3], TIN);
    Footprint {
        name: "SOT-223",
        pads: vec![
            ("1".into(), [-2.3, -3.15, 1.5, 2.0, 0.0]),
            ("2".into(), [0.0, -3.15, 1.5, 2.0, 0.0]),
            ("3".into(), [2.3, -3.15, 1.5, 2.0, 0.0]),
            ("4".into(), [0.0, 3.15, 3.8, 2.0, 0.0]),
        ],
        silk: vec![
            line([-3.4, -1.85], [-3.4, 1.85]),
            line([3.4, -1.85], [3.4, 1.85]),
            dot(-3.9, -1.5),
        ],
        courtyard: [3.7, 4.4],
        bodies: vec![
            pin(-2.3),
            pin(0.0),
            pin(2.3),
            block(0.0, 2.6, 3.0, 1.8, [0.0, 0.3], TIN),
            block(0.0, 0.0, 6.5, 3.5, [0.1, 1.7], BLACK),
        ],
        label: [0.0, 0.0],
    }
}

fn soic8() -> Footprint {
    let mut f = Footprint {
        name: "SOIC-8",
        silk: bars(1.95, 2.6),
        courtyard: [3.7, 2.75],
        bodies: vec![block(0.0, 0.0, 3.9, 4.9, [0.1, 1.6], BLACK)],
        label: [0.0, 0.0],
        ..Footprint::default()
    };
    f.silk.push(dot(-3.85, 1.905));
    for i in 0..8 {
        let (side, row) = if i < 4 { (-1.0, i) } else { (1.0, 7 - i) };
        let y = 1.905 - 1.27 * f64::from(row);
        f.pads
            .push(((i + 1).to_string(), [side * 2.475, y, 1.95, 0.6, 0.0]));
        f.bodies
            .push(block(side * 2.45, y, 1.1, 0.42, [0.0, 0.45], TIN));
    }
    f
}

fn tqfp32() -> Footprint {
    let mut f = Footprint {
        name: "TQFP-32",
        courtyard: [5.2, 5.2],
        bodies: vec![block(0.0, 0.0, 7.0, 7.0, [0.1, 1.1], BLACK)],
        label: [0.0, 0.0],
        ..Footprint::default()
    };
    f.bodies
        .push(block(-2.7, 2.7, 0.6, 0.6, [1.1, 1.11], WHITE));
    for sx in [-1.0, 1.0] {
        for sy in [-1.0, 1.0] {
            f.silk
                .push(line([3.6 * sx, 3.6 * sy], [3.6 * sx, 3.25 * sy]));
            f.silk
                .push(line([3.6 * sx, 3.6 * sy], [3.25 * sx, 3.6 * sy]));
        }
    }
    f.silk.push(dot(-4.3, 3.6));
    for i in 0..32 {
        let t = 2.8 - 0.8 * f64::from(i % 8);
        let (x, y, flat) = match i / 8 {
            0 => (-4.25, t, true),
            1 => (-t, -4.25, false),
            2 => (4.25, -t, true),
            _ => (t, 4.25, false),
        };
        let (w, h) = if flat { (1.5, 0.5) } else { (0.5, 1.5) };
        f.pads.push(((i + 1).to_string(), [x, y, w, h, 0.0]));
        let (w, h) = if flat { (1.0, 0.35) } else { (0.35, 1.0) };
        let k = 4.0 / 4.25;
        f.bodies.push(block(x * k, y * k, w, h, [0.0, 0.3], TIN));
    }
    f
}

fn crystal() -> Footprint {
    Footprint {
        name: "Crystal_5032",
        pads: vec![
            ("1".into(), [-1.85, 0.0, 1.7, 2.4, 0.0]),
            ("2".into(), [1.85, 0.0, 1.7, 2.4, 0.0]),
        ],
        silk: bars(2.5, 1.75),
        courtyard: [2.95, 1.95],
        bodies: vec![
            block(0.0, 0.0, 5.0, 3.2, [0.0, 0.5], WHITE),
            block(0.0, 0.0, 4.5, 2.7, [0.5, 1.1], TIN),
        ],
        label: [0.0, 2.6],
    }
}

fn header(pins: u8) -> Footprint {
    let half = 1.27 * f64::from(pins);
    let mut f = Footprint {
        name: "PinHeader_2.54",
        silk: vec![Shape::Rect {
            min: Point::from_mm(-1.33, -half - 0.06),
            max: Point::from_mm(1.33, half + 0.06),
            corner_radius: 0,
        }],
        courtyard: [1.8, half + 0.5],
        bodies: vec![block(0.0, 0.0, 2.5, 2.0 * half, [0.0, 2.5], BLACK)],
        label: [0.0, half + 0.95],
        ..Footprint::default()
    };
    f.silk.push(line([-1.33, half - 2.54], [1.33, half - 2.54]));
    for i in 0..pins {
        let y = half - 1.27 - 2.54 * f64::from(i);
        f.pads.push(((i + 1).to_string(), [0.0, y, 1.7, 1.7, 1.0]));
        f.bodies.push(block(0.0, y, 0.64, 0.64, [2.5, 8.5], GOLD));
    }
    f
}

fn terminal() -> Footprint {
    let mut f = Footprint {
        name: "Terminal_5.08",
        silk: vec![Shape::Rect {
            min: Point::from_mm(-3.9, -5.2),
            max: Point::from_mm(3.9, 5.2),
            corner_radius: 0,
        }],
        courtyard: [4.2, 5.5],
        bodies: vec![
            block(0.0, 0.0, 7.6, 10.2, [0.0, 6.5], GREEN),
            block(0.6, 0.0, 5.2, 10.2, [6.5, 9.5], GREEN),
        ],
        label: [0.0, 6.0],
        ..Footprint::default()
    };
    for (n, y) in [("1", 2.54), ("2", -2.54)] {
        f.pads.push((n.into(), [0.0, y, 2.6, 2.6, 1.3]));
        f.bodies.push(Body {
            outline: Contour::circle(Point::from_mm(0.6, y), mm(1.7)),
            from: 9.5,
            to: 9.55,
            color: TIN,
        });
        f.bodies.push(block(0.6, y, 2.6, 0.5, [9.55, 9.57], BLACK));
    }
    f
}

/// Designator, value, footprint, `[x, y, rotation]`, side, and the net of each pad in order.
/// Pads past the end of the list, and `-`, have no net.
type Part = (
    &'static str,
    &'static str,
    Footprint,
    [f64; 3],
    Side,
    &'static str,
);

fn parts() -> Vec<Part> {
    use Side::{Bottom, Top};
    let cap = || chip("C_0603", CERAMIC, 0.8);
    let res = || chip("R_0603", BLACK, 0.45);
    vec![
        ("J2", "5V", terminal(), [5.5, 17.0, 0.0], Top, "+5V GND"),
        (
            "U2",
            "3.3V LDO",
            sot223(),
            [17.5, 25.0, 0.0],
            Top,
            "GND +3V3 +5V +3V3",
        ),
        ("C1", "10u", cap(), [23.2, 21.8, 90.0], Top, "+5V GND"),
        ("C2", "10u", cap(), [17.5, 30.9, 0.0], Top, "+3V3 GND"),
        (
            "U1",
            "MCU",
            tqfp32(),
            [28.0, 14.0, 0.0],
            Top,
            "- - GND +3V3 GND +3V3 XIN XOUT - - - LED_A LED_B - - - - +3V3 - - GND - - - - - \
             SDA SCL RESET RXD TXD -",
        ),
        ("Y1", "16M", crystal(), [16.4, 11.6, 0.0], Top, "XIN XOUT"),
        ("C6", "18p", cap(), [14.55, 7.9, 270.0], Top, "XIN GND"),
        ("C7", "18p", cap(), [18.25, 7.9, 270.0], Top, "XOUT GND"),
        ("C3", "100n", cap(), [21.4, 17.2, 90.0], Top, "+3V3 GND"),
        ("C4", "100n", cap(), [34.9, 14.0, 90.0], Top, "+3V3 GND"),
        ("C5", "100n", cap(), [28.0, 14.0, 0.0], Bottom, "+3V3 GND"),
        (
            "U3",
            "EEPROM",
            soic8(),
            [38.6, 26.4, 0.0],
            Top,
            "GND GND GND GND SDA SCL GND +3V3",
        ),
        ("R1", "4k7", res(), [33.4, 28.2, 90.0], Top, "SDA +3V3"),
        ("R2", "4k7", res(), [30.0, 28.2, 90.0], Top, "SCL +3V3"),
        ("R5", "10k", res(), [26.6, 28.2, 90.0], Top, "RESET +3V3"),
        ("R3", "1k", res(), [28.4, 5.6, 270.0], Top, "LED_A LED_AK"),
        ("R4", "1k", res(), [32.4, 5.6, 270.0], Top, "LED_B LED_BK"),
        (
            "D1",
            "green",
            led("LED_0603", Color::rgb(0x57, 0xc7, 0x5e)),
            [25.6, 3.1, 0.0],
            Top,
            "GND LED_AK",
        ),
        (
            "D2",
            "amber",
            led("LED_0603", Color::rgb(0xf0, 0xa0, 0x30)),
            [35.2, 3.1, 180.0],
            Top,
            "GND LED_BK",
        ),
        (
            "J1",
            "I2C UART",
            header(6),
            [47.8, 17.0, 0.0],
            Top,
            "GND +3V3 SDA SCL TXD RXD",
        ),
    ]
}

fn stackup() -> Vec<StackEntry> {
    let entry = |layer, material, thickness: f64, name: &str| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        name: name.into(),
        dielectric_constant: (material == StackMaterial::Dielectric).then_some(4.4),
        ..StackEntry::default()
    };
    let (copper, dielectric) = (StackMaterial::Copper, StackMaterial::Dielectric);
    vec![
        entry(
            Some(Layer::SolderMask(Side::Top)),
            StackMaterial::SolderMask,
            0.02,
            "Top mask",
        ),
        entry(Some(Layer::TOP_COPPER), copper, 0.035, "Top"),
        entry(None, dielectric, 0.2, "Prepreg"),
        entry(Some(Layer::Copper(1)), copper, 0.035, "Ground"),
        entry(None, dielectric, 1.02, "Core"),
        entry(Some(Layer::Copper(2)), copper, 0.035, "Power"),
        entry(None, dielectric, 0.2, "Prepreg"),
        entry(Some(Layer::BOTTOM_COPPER), copper, 0.035, "Bottom"),
        entry(
            Some(Layer::SolderMask(Side::Bottom)),
            StackMaterial::SolderMask,
            0.02,
            "Bottom mask",
        ),
    ]
}

/// The demo board, routed and with its copper poured.
#[must_use]
pub fn board() -> Board {
    let stackup = stackup();
    let mut board = Board {
        thickness: stackup.iter().map(|e| e.thickness).sum(),
        layers: stackup
            .iter()
            .filter_map(|e| Some(LayerInfo::new(e.layer?, &e.name)))
            .collect(),
        stackup,
        copper_layer_count: 4,
        outlines: vec![Contour::rounded_rect(
            Point::ZERO,
            Point::from_mm(WIDTH, HEIGHT),
            mm(3.0),
        )],
        finish: Some("ENIG".into()),
        ..Board::default()
    };
    // Readers keep the drawn edge as graphics too: it is what the outline layer shows.
    let edge = Shape::Polygon(Polygon::simple(board.outlines[0].clone()));
    board.graphics.push(Graphic {
        layer: Layer::BoardOutline,
        shape: edge,
        stroke: Stroke {
            width: mm(0.1),
            ..Stroke::default()
        },
        filled: false,
        component: None,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    });
    let mut nets = NetInterner::new(&board);
    for part in parts() {
        place(&mut board, &mut nets, part);
    }
    for (x, y) in [(3.5, 3.5), (3.5, 30.5), (48.5, 3.5), (48.5, 30.5)] {
        board.holes.push(Hole {
            position: Point::from_mm(x, y),
            drill: Drill {
                diameter: mm(3.2),
                ..Drill::default()
            },
            span: None,
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
    }
    silk_text(&mut board, "SENSOR NODE", [14.4, 3.0], 1.5, None);
    silk_text(&mut board, "5V", [11.0, 19.5], 1.0, None);
    silk_text(&mut board, "GND", [11.4, 14.5], 1.0, None);
    for (i, name) in ["GND", "3V3", "SDA", "SCL", "TX", "RX"].iter().enumerate() {
        silk_text(&mut board, name, [44.6, 23.35 - 2.54 * i as f64], 0.9, None);
    }
    for &(net, layer, width, points) in routes::TRACKS {
        let net = nets.get(net);
        for pair in points.windows(2) {
            board.tracks.push(Track {
                layer: if layer == 0 {
                    Layer::TOP_COPPER
                } else {
                    Layer::BOTTOM_COPPER
                },
                width: mm(width),
                shape: line(pair[0], pair[1]),
                net,
                component: None,
                id: None,
            });
        }
    }
    for &(net, at) in routes::VIAS {
        board.vias.push(Via {
            position: Point::from_mm(at[0], at[1]),
            diameter: mm(0.7),
            drill: mm(0.35),
            net: nets.get(net),
            span: LayerSpan::THROUGH,
            mask: [ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
    }
    for (layer, net) in [
        (Layer::TOP_COPPER, "GND"),
        (Layer::Copper(1), "GND"),
        (Layer::Copper(2), "+3V3"),
        (Layer::BOTTOM_COPPER, "GND"),
    ] {
        let outline = Contour::rounded_rect(
            Point::from_mm(0.5, 0.5),
            Point::from_mm(WIDTH - 0.5, HEIGHT - 0.5),
            mm(2.5),
        );
        let net = nets.get(net);
        board.zones.push(Zone {
            layer,
            net,
            fill: pour::fill(&board, layer, net, &outline),
            outline,
            holes: Vec::new(),
            priority: 0,
            keepout: None,
            component: None,
            name: None,
            id: None,
            settings: None,
        });
    }
    board.update_lengths();
    board
}

fn silk_text(board: &mut Board, text: &str, at: [f64; 2], height: f64, component: Option<usize>) {
    let side = component.map_or(Side::Top, |c| board.components[c].side);
    board.texts.push(BoardText {
        layer: Layer::Silkscreen(side),
        text: Text {
            text: text.into(),
            position: Point::from_mm(at[0], at[1]),
            style: TextStyle {
                height: mm(height),
                thickness: mm(height * 0.15),
                h_align: HAlign::Center,
                v_align: VAlign::Middle,
                mirrored: side == Side::Bottom,
                ..TextStyle::default()
            },
            visible: true,
            rotation: 0.0,
        },
        role: if component.is_some() {
            TextRole::Designator
        } else {
            TextRole::Plain
        },
        component,
        knockout: false,
        frame: None,
        id: None,
    });
}

/// Adds a component with its pads, drawings, designator and bodies in board coordinates.
fn place(board: &mut Board, nets: &mut NetInterner, part: Part) {
    let (designator, value, footprint, [x, y, rotation], side, pad_nets) = part;
    let id = board.components.len();
    let mut component = Component {
        designator: designator.into(),
        value: value.into(),
        footprint: footprint.name.into(),
        position: Point::from_mm(x, y),
        rotation,
        side,
        ..Component::default()
    };
    let bottom = side == Side::Bottom;
    let face = if bottom {
        Layer::BOTTOM_COPPER
    } else {
        Layer::TOP_COPPER
    };
    let outer = LayerSpan {
        from: face,
        to: face,
    };
    let place = |p: Point| component.local_to_board(p);
    let models = footprint
        .bodies
        .iter()
        .map(|body| Model3d {
            source: ModelSource::Extruded {
                outline: body.outline.mapped(place, bottom),
                standoff: mm(body.from),
                height: mm(body.to),
                color: Some(body.color),
            },
            format: ModelFormat::Extruded,
            ..Model3d::from_path("")
        })
        .collect();
    let mut pad_nets = pad_nets.split_whitespace();
    for (number, [px, py, w, h, drill]) in footprint.pads {
        let through = drill > 0.0;
        let faces = [through || !bottom, through || bottom];
        let net = pad_nets
            .next()
            .filter(|n| *n != "-")
            .and_then(|n| nets.intern(board, n));
        board.pads.push(Pad {
            component: Some(id),
            shape: if through && number == "1" {
                PadShape::Rect
            } else if through {
                PadShape::Circle
            } else {
                PadShape::RoundRect {
                    corner_radius: mm(w.min(h) * 0.2),
                }
            },
            number,
            kind: if through {
                PadKind::ThroughHole
            } else {
                PadKind::Smd
            },
            position: place(Point::from_mm(px, py)),
            rotation,
            size: Size::new(mm(w), mm(h)),
            copper: Some(if through { LayerSpan::THROUGH } else { outer }),
            mask: faces,
            paste: faces.map(|f| f && !through),
            mask_margin: Some(mm(0.05)),
            drill: through.then(|| Drill {
                diameter: mm(drill),
                plated: true,
                ..Drill::default()
            }),
            net,
            ..Pad::default()
        });
    }
    let [w, h] = footprint.courtyard;
    let courtyard = Shape::Rect {
        min: Point::from_mm(-w, -h),
        max: Point::from_mm(w, h),
        corner_radius: 0,
    };
    let drawings = footprint
        .silk
        .into_iter()
        .map(|s| (Layer::Silkscreen(side), s, 0.15))
        .chain([(Layer::Courtyard(side), courtyard, 0.05)]);
    for (layer, shape, width) in drawings {
        board.graphics.push(Graphic {
            layer,
            filled: matches!(shape, Shape::Circle { .. }),
            shape: shape.mapped(place, rotation, bottom),
            stroke: Stroke {
                width: mm(width),
                ..Stroke::default()
            },
            component: Some(id),
            net: None,
            clear: false,
            keepout: None,
            id: None,
        });
    }
    // Designators read upright: the label is moved with the part, never turned.
    // Beside a part that is turned by a quarter there is more text than above it.
    let [dx, dy] = footprint.label;
    let reach = if rotation % 180.0 == 0.0 {
        dy
    } else {
        dy * 1.45
    };
    let label = place(Point::from_mm(dx, reach));
    component.models = models;
    board.components.push(component);
    silk_text(
        board,
        designator,
        [label.x as f64 / 1e6, label.y as f64 / 1e6],
        1.0,
        Some(id),
    );
}
