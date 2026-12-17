//! Sheet artwork must preserve electrical contact positions and source styling.

use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Owner, Prim, Rgba, TextFont};
use ecad_model::geometry::{
    Color, Fill, HAlign, Point, Shape, Size, Stroke, Text, TextMetrics, TextStyle, VAlign, mm,
};
use ecad_model::schematic::{
    LabelKind, LabelShape, NetLabel, SchGraphic, Sheet, SheetSymbol, Wire,
};

fn text(value: &str, x: f64, y: f64) -> Text {
    Text {
        text: value.to_owned(),
        position: Point::new(mm(x), mm(y)),
        rotation: 0.0,
        style: TextStyle {
            metrics: TextMetrics::Altium,
            font: Some("Times New Roman".into()),
            ..TextStyle::default()
        },
        visible: true,
    }
}

#[test]
fn sheet_pin_keeps_its_own_artwork_and_right_aligned_name() {
    let mut pin_name = text("Input", 50.0, 30.0);
    pin_name.rotation = 180.0;
    let mut name = text("Channel", 10.0, 42.54);
    name.style.bold = true;
    let terminal = SchGraphic {
        shape: Shape::Rect {
            min: Point::new(mm(46.19), mm(29.0)),
            max: Point::new(mm(50.0), mm(31.0)),
            corner_radius: 0,
        },
        stroke: Stroke {
            width: mm(0.127),
            color: Some(Color::rgb(0, 0, 0)),
            ..Default::default()
        },
        fill: Fill::Color(Color::rgb(255, 255, 128)),
    };
    let symbol = SheetSymbol {
        name_text: Some(name),
        file_text: Some(text("channel.SchDoc", 10.0, 40.0)),
        position: Point::new(mm(10.0), mm(40.0)),
        size: Size::new(mm(40.0), mm(20.0)),
        fill: Fill::Color(Color::rgb(0, 245, 128)),
        pins: vec![NetLabel {
            kind: LabelKind::SheetPin,
            shape: LabelShape::Passive,
            text: pin_name,
            graphics: vec![terminal],
            length: Some(mm(3.81)),
        }],
        ..Default::default()
    };
    let sheet = Sheet {
        sheet_symbols: vec![symbol],
        visible_grid: Some(mm(2.54)),
        ..Default::default()
    };
    let drawing = sheet_drawing(&sheet, &SheetTheme::altium());
    let layer = drawing.layer("sheet").unwrap();
    assert!((layer.grid_pitch.unwrap() - 2.54).abs() < 0.001);
    let owner = Some(Owner::SheetPin { sheet: 0, pin: 0 });
    let entries = layer
        .items
        .iter()
        .filter(|item| item.owner == owner)
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 3, "one fill, one border, one label");
    assert_eq!(entries[0].color, Some(Rgba::hex(0xff_ff80)));
    let Prim::Text {
        position,
        anchor,
        rotation,
        ..
    } = entries[2].prim
    else {
        panic!("missing text")
    };
    assert!(rotation.abs() < 0.001);
    assert!(position[0] < 46.19 && (position[1] - 30.0).abs() < 0.001);
    assert_eq!(anchor.h, HAlign::Right);
    assert_eq!(anchor.v, VAlign::Middle);
    assert!(layer.items.iter().any(|item|matches!(&item.prim, Prim::Text {text, bold: true, font: TextFont::Serif,position,..} if text=="Channel" && position[1]>40.0)));
    assert!(layer.items.iter().any(|item|matches!(&item.prim, Prim::Text {text, bold: false, position,..} if text=="channel.SchDoc" && position[1]>=40.0)));
}

#[test]
fn harness_draws_a_rail_with_diagonal_marks_on_each_segment() {
    let wire = Wire {
        points: vec![
            Point::new(0, 0),
            Point::new(mm(20.0), 0),
            Point::new(mm(20.0), 0),
            Point::new(mm(20.0), mm(14.0)),
        ],
        stroke: Stroke {
            width: mm(0.508),
            ..Default::default()
        },
    };
    let sheet = Sheet {
        harnesses: vec![wire],
        ..Default::default()
    };
    let drawing = sheet_drawing(&sheet, &SheetTheme::altium());
    let layer = drawing.layer("sheet").unwrap();
    assert_eq!(layer.grid_pitch, None);
    assert_eq!(layer.items[1].color, Some(Rgba::hex(0xe3_ebfa)));
    let mut horizontal = false;
    let mut vertical = false;
    for item in &layer.items[2..] {
        let Prim::Stroke { points, .. } = &item.prim else {
            panic!("missing slash")
        };
        assert_eq!(points.len(), 2);
        assert!((points[0][0] - points[1][0]).abs() > 0.1);
        assert!((points[0][1] - points[1][1]).abs() > 0.1);
        horizontal |= (points[0][1] + points[1][1]).abs() < 0.01;
        vertical |= (points[0][0] + points[1][0] - 40.0).abs() < 0.01;
    }
    assert!(horizontal && vertical);
}

#[test]
fn only_device_sheet_symbols_get_a_scaled_reuse_mark() {
    let symbol = SheetSymbol {
        position: Point::new(mm(10.0), mm(30.0)),
        size: Size::new(mm(40.0), mm(20.0)),
        ..Default::default()
    };
    let device = SheetSymbol {
        device_sheet: true,
        ..symbol.clone()
    };
    let sheet = Sheet {
        sheet_symbols: vec![symbol, device],
        ..Default::default()
    };
    let drawing = sheet_drawing(&sheet, &SheetTheme::altium());
    let mut faces = 0;
    let mut bounds = ecad_draw::Bounds::EMPTY;
    for item in &drawing.layer("sheet").unwrap().items {
        if let Prim::Fill { .. } = item.prim {
            assert_eq!(item.owner, Some(Owner::SheetSymbol(1)));
            bounds.union(&item.bounds());
            faces += 1;
        }
    }
    assert_eq!(faces, 6);
    assert!((bounds.center()[0] - 30.0).abs() < 0.3);
    assert!((bounds.center()[1] - 20.0).abs() < 0.6);
    assert!((bounds.size()[1] - 12.0).abs() < 0.5);
}
