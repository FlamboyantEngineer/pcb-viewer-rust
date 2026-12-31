//! The demo schematic: one A4 sheet with the parts and nets of the board.

use std::collections::BTreeMap;

use ecad_model::geometry::{
    Contour, Fill, HAlign, Point, Polygon, Shape, Size, Stroke, Text, TextStyle, VAlign, mm,
};
use ecad_model::schematic::{
    Field, FieldRole, Junction, LabelKind, LabelShape, NetLabel, PageFrame, Pin, PinElectrical,
    SchGraphic, SchSymbol, Schematic, Sheet, Wire,
};

/// A position in steps of the 1.27 mm drawing grid.
type Grid = (i32, i32);

fn at((x, y): Grid) -> Point {
    Point::from_mm(f64::from(x) * 1.27, f64::from(y) * 1.27)
}

fn text(content: &str, position: Grid, height: f64, h_align: HAlign, v_align: VAlign) -> Text {
    Text {
        text: content.into(),
        position: at(position),
        style: TextStyle {
            height: mm(height),
            h_align,
            v_align,
            ..TextStyle::default()
        },
        visible: true,
        rotation: 0.0,
    }
}

fn field(name: &str, role: FieldRole, content: &str, position: Grid, h_align: HAlign) -> Field {
    Field {
        name: name.into(),
        text: text(content, position, 1.27, h_align, VAlign::Middle),
        role,
        show_name: false,
    }
}

fn graphic(shape: Shape, width: f64, fill: Fill) -> SchGraphic {
    SchGraphic {
        shape,
        stroke: Stroke {
            width: mm(width),
            ..Stroke::default()
        },
        fill,
    }
}

fn poly(points: &[(f64, f64)]) -> Shape {
    Shape::Polyline {
        points: points.iter().map(|p| Point::from_mm(p.0, p.1)).collect(),
    }
}

/// A pin whose connection point is `position` and whose body lies in `direction`.
fn pin(number: &str, name: &str, position: Grid, direction: f64, length: f64) -> Pin {
    Pin {
        number: number.into(),
        name: name.into(),
        position: at(position),
        direction,
        length: mm(length),
        electrical: match name {
            "VIN" | "VCC" | "GND" => PinElectrical::PowerIn,
            "VOUT" => PinElectrical::PowerOut,
            _ => PinElectrical::Passive,
        },
        show_name: !name.is_empty(),
        show_number: true,
        name_offset: mm(0.6),
        name_size: mm(1.27),
        number_size: mm(1.0),
        ..Pin::default()
    }
}

fn symbol(designator: &str, value: &str, footprint: &str, position: Grid) -> SchSymbol {
    SchSymbol {
        designator: designator.into(),
        value: value.into(),
        lib_id: value.into(),
        footprint: Some(footprint.into()),
        position: at(position),
        unit: 1,
        unit_count: 1,
        ..SchSymbol::default()
    }
}

/// A box with pins on its left and right sides: number and name, top to bottom, `None` for a
/// gap. The top left corner is `corner`; `width` is in grid steps.
fn block(
    mut s: SchSymbol,
    corner: Grid,
    width: i32,
    left: &[Option<(&str, &str)>],
    right: &[Option<(&str, &str)>],
) -> SchSymbol {
    let height = 2 * left.len().max(right.len()) as i32 + 2;
    s.graphics.push(graphic(
        Shape::Rect {
            min: at((corner.0, corner.1 - height)),
            max: at((corner.0 + width, corner.1)),
            corner_radius: 0,
        },
        0.25,
        Fill::Background,
    ));
    for (pins, x, direction) in [
        (left, corner.0 - 2, 0.0),
        (right, corner.0 + width + 2, 180.0),
    ] {
        for (row, (number, name)) in pins
            .iter()
            .enumerate()
            .filter_map(|(i, p)| Some((i, (*p)?)))
        {
            let y = corner.1 - 2 - 2 * row as i32;
            s.pins.push(pin(number, name, (x, y), direction, 2.54));
        }
    }
    let designator = s.designator.clone();
    let value = s.value.clone();
    s.fields = vec![
        field(
            "Reference",
            FieldRole::Reference,
            &designator,
            (corner.0, corner.1 + 1),
            HAlign::Left,
        ),
        field(
            "Value",
            FieldRole::Value,
            &value,
            (corner.0 + width, corner.1 + 1),
            HAlign::Right,
        ),
    ];
    s
}

/// What a two-pin part looks like.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Resistor,
    Capacitor,
    Led,
}

/// A vertical two-pin part: `first` is the pad at the top, the pins are six steps apart.
fn two_pin(kind: Part, mut s: SchSymbol, top: Grid, first: &str) -> SchSymbol {
    let (x, y) = (f64::from(top.0) * 1.27, f64::from(top.1 - 3) * 1.27);
    let draw = |points: &[(f64, f64)], width: f64, fill: Fill| {
        let placed: Vec<_> = points.iter().map(|p| (x + p.0, y + p.1)).collect();
        graphic(poly(&placed), width, fill)
    };
    let body = match kind {
        Part::Resistor => {
            s.graphics.push(graphic(
                Shape::Rect {
                    min: Point::from_mm(x - 1.0, y - 2.54),
                    max: Point::from_mm(x + 1.0, y + 2.54),
                    corner_radius: 0,
                },
                0.25,
                Fill::Background,
            ));
            2.54
        }
        Part::Capacitor => {
            for side in [-0.5, 0.5] {
                s.graphics
                    .push(draw(&[(-1.8, side), (1.8, side)], 0.4, Fill::None));
            }
            0.5
        }
        Part::Led => {
            // Pad 1 is the cathode; the anode is at the top.
            let triangle = [(-1.3, 1.0), (1.3, 1.0), (0.0, -1.0)];
            s.graphics.push(graphic(
                Shape::Polygon(Polygon::simple(Contour::from_points(
                    &triangle.map(|p| Point::from_mm(x + p.0, y + p.1)),
                ))),
                0.25,
                Fill::Background,
            ));
            s.graphics
                .push(draw(&[(-1.3, -1.0), (1.3, -1.0)], 0.3, Fill::None));
            for step in [0.0, 0.9] {
                let (a, b) = ((-1.7, -0.1 - step), (-3.0, -1.2 - step));
                s.graphics.push(draw(&[a, b], 0.15, Fill::None));
                s.graphics.push(draw(
                    &[(b.0 + 0.7, b.1 + 0.2), b, (b.0 + 0.2, b.1 + 0.7)],
                    0.15,
                    Fill::None,
                ));
            }
            1.0
        }
    };
    let other = if first == "1" { "2" } else { "1" };
    for (number, y, direction) in [(first, top.1, 270.0), (other, top.1 - 6, 90.0)] {
        let mut p = pin(number, "", (top.0, y), direction, 3.81 - body);
        p.show_number = false;
        s.pins.push(p);
    }
    s.fields = vec![
        field(
            "Reference",
            FieldRole::Reference,
            &s.designator,
            (top.0 + 2, top.1 - 2),
            HAlign::Left,
        ),
        field(
            "Value",
            FieldRole::Value,
            &s.value,
            (top.0 + 2, top.1 - 4),
            HAlign::Left,
        ),
    ];
    s
}

fn wire(sheet: &mut Sheet, points: &[Grid]) {
    sheet.wires.push(Wire {
        points: points.iter().map(|p| at(*p)).collect(),
        ..Wire::default()
    });
}

fn junction(sheet: &mut Sheet, position: Grid) {
    sheet.junctions.push(Junction {
        position: at(position),
        diameter: 0,
        color: None,
    });
}

/// A net label whose text starts at `position` and reads to the right.
fn label(sheet: &mut Sheet, name: &str, position: Grid) {
    sheet.labels.push(NetLabel {
        kind: LabelKind::Local,
        shape: LabelShape::None,
        text: text(name, position, 1.27, HAlign::Left, VAlign::Bottom),
        graphics: Vec::new(),
        length: None,
        parameters: BTreeMap::new(),
        uid: None,
        custom: BTreeMap::new(),
    });
}

/// A supply symbol: a bar and the name above `position`, or the ground symbol below it.
fn supply(sheet: &mut Sheet, name: &str, position: Grid) {
    let ground = name == "GND";
    let (x, y) = (f64::from(position.0) * 1.27, f64::from(position.1) * 1.27);
    let up = if ground { -1.0 } else { 1.0 };
    let mut lines = vec![[(x, y), (x, y + 1.27 * up)]];
    let widths: &[f64] = if ground { &[1.3, 0.8, 0.3] } else { &[1.0] };
    for (i, half) in widths.iter().enumerate() {
        let y = y + (1.27 + 0.5 * i as f64) * up;
        lines.push([(x - half, y), (x + half, y)]);
    }
    let mut text = text(name, position, 1.27, HAlign::Left, VAlign::Middle);
    text.rotation = if ground { 270.0 } else { 90.0 };
    text.visible = !ground;
    sheet.labels.push(NetLabel {
        kind: LabelKind::Power,
        shape: if ground {
            LabelShape::Ground
        } else {
            LabelShape::PowerBar
        },
        text,
        graphics: lines
            .iter()
            .map(|line| graphic(poly(line), 0.25, Fill::None))
            .collect(),
        length: Some(mm(1.8)),
        parameters: BTreeMap::new(),
        uid: None,
        custom: BTreeMap::new(),
    });
}

fn decoupling(sheet: &mut Sheet, designator: &str, value: &str, top: Grid, net: &str) {
    let cap = symbol(designator, value, "C_0603", (top.0, top.1 - 3));
    sheet.symbols.push(two_pin(Part::Capacitor, cap, top, "1"));
    if !net.is_empty() {
        supply(sheet, net, top);
    }
    supply(sheet, "GND", (top.0, top.1 - 6));
}

fn power(sheet: &mut Sheet) {
    let j2 = symbol("J2", "5V", "Terminal_5.08", (20, 134));
    let j2 = block(
        j2,
        (14, 136),
        10,
        &[],
        &[Some(("1", "+")), Some(("2", "-"))],
    );
    sheet.symbols.push(j2);
    wire(sheet, &[(26, 134), (50, 134)]);
    wire(sheet, &[(26, 132), (28, 132), (28, 128)]);
    supply(sheet, "GND", (28, 128));
    supply(sheet, "+5V", (32, 134));
    junction(sheet, (32, 134));
    junction(sheet, (38, 134));
    decoupling(sheet, "C1", "10u", (38, 134), "");
    let u2 = symbol("U2", "3.3V LDO", "SOT-223", (60, 131));
    sheet.symbols.push(block(
        u2,
        (52, 136),
        16,
        &[Some(("3", "VIN")), None, Some(("1", "GND"))],
        &[Some(("2", "VOUT")), Some(("4", "VOUT"))],
    ));
    wire(sheet, &[(50, 130), (50, 128)]);
    supply(sheet, "GND", (50, 128));
    wire(sheet, &[(70, 134), (80, 134)]);
    wire(sheet, &[(70, 132), (74, 132), (74, 134)]);
    junction(sheet, (74, 134));
    junction(sheet, (80, 134));
    supply(sheet, "+3V3", (80, 136));
    wire(sheet, &[(80, 136), (80, 134)]);
    decoupling(sheet, "C2", "10u", (80, 134), "");
    for (i, name) in ["C3", "C4", "C5"].into_iter().enumerate() {
        decoupling(sheet, name, "100n", (91 + 11 * i as i32, 134), "+3V3");
    }
}

fn controller(sheet: &mut Sheet) {
    let left: Vec<_> = [
        ("4", "VCC"),
        ("6", "VCC"),
        ("18", "VCC"),
        ("", ""),
        ("29", "RESET"),
        ("", ""),
        ("", ""),
        ("7", "XIN"),
        ("", ""),
        ("", ""),
        ("", ""),
        ("8", "XOUT"),
        ("", ""),
        ("", ""),
        ("3", "GND"),
        ("5", "GND"),
        ("21", "GND"),
    ]
    .into_iter()
    .map(|p| (!p.0.is_empty()).then_some(p))
    .collect();
    let signals = [
        ("27", "SDA"),
        ("28", "SCL"),
        ("30", "RXD"),
        ("31", "TXD"),
        ("12", "LED_A"),
        ("13", "LED_B"),
    ];
    let spare = [
        ("32", "IO1"),
        ("1", "IO2"),
        ("2", "IO3"),
        ("9", "IO4"),
        ("10", "IO5"),
        ("11", "IO6"),
        ("14", "IO7"),
        ("15", "IO8"),
        ("16", "IO9"),
        ("17", "IO10"),
        ("19", "IO11"),
        ("20", "IO12"),
        ("22", "IO13"),
        ("23", "IO14"),
        ("24", "IO15"),
        ("25", "IO16"),
        ("26", "IO17"),
    ];
    let right: Vec<_> = signals.iter().chain(&spare).copied().map(Some).collect();
    let u1 = symbol("U1", "MCU", "TQFP-32", (84, 78));
    sheet.symbols.push(block(u1, (72, 108), 24, &left, &right));
    // Supplies.
    wire(sheet, &[(70, 106), (66, 106), (66, 102), (70, 102)]);
    wire(sheet, &[(70, 104), (66, 104)]);
    junction(sheet, (66, 104));
    wire(sheet, &[(66, 108), (66, 106)]);
    junction(sheet, (66, 106));
    supply(sheet, "+3V3", (66, 108));
    wire(sheet, &[(70, 78), (66, 78), (66, 72)]);
    wire(sheet, &[(70, 76), (66, 76)]);
    wire(sheet, &[(70, 74), (66, 74)]);
    junction(sheet, (66, 76));
    junction(sheet, (66, 74));
    supply(sheet, "GND", (66, 72));
    // Reset.
    let r5 = symbol("R5", "10k", "R_0603", (56, 101));
    sheet
        .symbols
        .push(two_pin(Part::Resistor, r5, (56, 104), "2"));
    supply(sheet, "+3V3", (56, 104));
    wire(sheet, &[(56, 98), (70, 98)]);
    label(sheet, "RESET", (62, 98));
    // Crystal.
    let mut y1 = symbol("Y1", "16M", "Crystal_5032", (54, 88));
    for (number, y, direction) in [("1", 92, 270.0), ("2", 84, 90.0)] {
        let mut p = pin(number, "", (54, y), direction, 2.54 + 1.0);
        p.show_number = false;
        y1.pins.push(p);
    }
    let (x, y) = (54.0 * 1.27, 88.0 * 1.27);
    y1.graphics.push(graphic(
        Shape::Rect {
            min: Point::from_mm(x - 1.6, y - 0.85),
            max: Point::from_mm(x + 1.6, y + 0.85),
            corner_radius: 0,
        },
        0.25,
        Fill::Background,
    ));
    for s in [-1.54, 1.54] {
        y1.graphics.push(graphic(
            poly(&[(x - 1.3, y + s), (x + 1.3, y + s)]),
            0.3,
            Fill::None,
        ));
    }
    y1.fields = vec![
        field(
            "Reference",
            FieldRole::Reference,
            "Y1",
            (57, 89),
            HAlign::Left,
        ),
        field("Value", FieldRole::Value, "16M", (57, 87), HAlign::Left),
    ];
    sheet.symbols.push(y1);
    wire(sheet, &[(70, 92), (28, 92)]);
    wire(sheet, &[(70, 84), (40, 84)]);
    junction(sheet, (54, 92));
    junction(sheet, (54, 84));
    label(sheet, "XIN", (62, 92));
    label(sheet, "XOUT", (62, 84));
    wire(sheet, &[(28, 92), (28, 84)]);
    decoupling(sheet, "C6", "18p", (28, 84), "");
    decoupling(sheet, "C7", "18p", (40, 84), "");
    // Signals.
    for (row, (_, name)) in signals.iter().enumerate() {
        let y = 106 - 2 * row as i32;
        let end = if name.starts_with("LED") { 106 } else { 112 };
        wire(sheet, &[(98, y), (end, y)]);
        label(sheet, name, (100, y));
    }
    for row in 0..spare.len() as i32 {
        sheet.no_connects.push(at((98, 94 - 2 * row)));
    }
}

fn peripherals(sheet: &mut Sheet) {
    // I2C pull-ups.
    for (name, x, net, y) in [("R1", 126, "SDA", 118), ("R2", 138, "SCL", 116)] {
        let r = symbol(name, "4k7", "R_0603", (x, 121));
        sheet
            .symbols
            .push(two_pin(Part::Resistor, r, (x, 128), "2"));
        supply(sheet, "+3V3", (x, 128));
        wire(sheet, &[(x, 122), (x, y)]);
        junction(sheet, (x, y));
        wire(sheet, &[(118, y), (164, y)]);
        label(sheet, net, (118, y));
    }
    let u3 = symbol("U3", "EEPROM", "SOIC-8", (174, 113));
    sheet.symbols.push(block(
        u3,
        (166, 120),
        16,
        &[
            Some(("5", "SDA")),
            Some(("6", "SCL")),
            Some(("7", "WP")),
            Some(("1", "A0")),
            Some(("2", "A1")),
            Some(("3", "A2")),
        ],
        &[
            Some(("8", "VCC")),
            None,
            None,
            None,
            None,
            Some(("4", "GND")),
        ],
    ));
    supply(sheet, "+3V3", (186, 122));
    wire(sheet, &[(184, 118), (186, 118), (186, 122)]);
    wire(sheet, &[(184, 108), (186, 108), (186, 106)]);
    supply(sheet, "GND", (186, 106));
    wire(sheet, &[(164, 114), (160, 114), (160, 106)]);
    for y in [112, 110, 108] {
        wire(sheet, &[(164, y), (160, y)]);
        junction(sheet, (160, y));
    }
    supply(sheet, "GND", (160, 106));
    // The header.
    let j1 = symbol("J1", "I2C UART", "PinHeader_2.54", (174, 83));
    let names = ["GND", "+3V3", "SDA", "SCL", "TXD", "RXD"];
    let numbers = ["1", "2", "3", "4", "5", "6"];
    let pins: Vec<_> = numbers.iter().map(|n| Some((*n, ""))).collect();
    sheet.symbols.push(block(j1, (170, 92), 14, &pins, &[]));
    for (row, name) in names.into_iter().enumerate() {
        let y = 90 - 2 * row as i32;
        match name {
            "GND" => {
                wire(sheet, &[(168, y), (152, y), (152, y - 2)]);
                supply(sheet, "GND", (152, y - 2));
            }
            "+3V3" => {
                wire(sheet, &[(168, y), (164, y), (164, y + 6)]);
                supply(sheet, "+3V3", (164, y + 6));
            }
            _ => {
                wire(sheet, &[(168, y), (158, y)]);
                label(sheet, name, (159, y));
            }
        }
    }
    // LEDs.
    for (x, r, d, color, net) in [
        (122, "R3", "D1", "green", "LED_A"),
        (138, "R4", "D2", "amber", "LED_B"),
    ] {
        let resistor = symbol(r, "1k", "R_0603", (x, 77));
        sheet
            .symbols
            .push(two_pin(Part::Resistor, resistor, (x, 80), "1"));
        let diode = symbol(d, color, "LED_0603", (x, 69));
        sheet.symbols.push(two_pin(Part::Led, diode, (x, 72), "2"));
        wire(sheet, &[(x, 74), (x, 72)]);
        wire(sheet, &[(x, 80), (x, 84), (x - 8, 84)]);
        label(sheet, net, (x - 8, 84));
        label(sheet, &format!("{net}K"), (x, 73));
        supply(sheet, "GND", (x, 66));
    }
}

/// The demo schematic, one A4 sheet.
#[must_use]
pub fn schematic() -> Schematic {
    let mut sheet = Sheet {
        name: "sensor-node".into(),
        file_name: "sensor-node".into(),
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        paper_origin: Point::from_mm(-19.0, -7.0),
        title_block: BTreeMap::from(
            [
                ("title", "Sensor node"),
                ("revision", "A"),
                ("date", "2026-12-22"),
                ("company", "Demo design"),
                ("sheet_number", "1"),
                ("sheet_count", "1"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        ),
        frame: None::<PageFrame>,
        ..Sheet::default()
    };
    power(&mut sheet);
    controller(&mut sheet);
    peripherals(&mut sheet);
    for (note, position) in [
        ("Power supply", (14, 146)),
        ("Microcontroller", (28, 114)),
        ("I2C memory", (116, 140)),
        ("Status LEDs", (112, 90)),
        ("Expansion header", (150, 100)),
    ] {
        sheet
            .texts
            .push(text(note, position, 2.0, HAlign::Left, VAlign::Middle));
    }
    let mut schematic = Schematic {
        sheets: vec![sheet],
        ..Schematic::default()
    };
    schematic.build_instances();
    schematic
}
