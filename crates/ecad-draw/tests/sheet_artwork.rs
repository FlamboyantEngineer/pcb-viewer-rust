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
fn altium_saved_port_keeps_one_outline_after_hierarchy_resolution() {
    let mut name = text("Signal", 35.0, 24.0);
    name.rotation = 180.0;
    name.style.height = mm(1.5);
    let label = NetLabel {
        kind: LabelKind::Hierarchical,
        shape: LabelShape::Output,
        text: name,
        graphics: vec![SchGraphic {
            shape: Shape::Rect {
                min: Point::new(mm(25.0), mm(23.0)),
                max: Point::new(mm(35.0), mm(25.0)),
                corner_radius: 0,
            },
            stroke: Stroke::default(),
            fill: Fill::Color(Color::rgb(255, 255, 128)),
        }],
        length: Some(mm(10.0)),
        parameters: [("HarnessType".into(), "Bus".into())].into(),
    };
    let sheet = Sheet {
        labels: vec![label],
        ..Sheet::default()
    };
    let drawing = sheet_drawing(&sheet, &SheetTheme::altium());
    let port = drawing.layers[0]
        .items
        .iter()
        .filter(|item| item.owner == Some(Owner::Label(0)))
        .collect::<Vec<_>>();
    assert_eq!(
        port.iter()
            .filter(|item| matches!(item.prim, Prim::Stroke { .. }))
            .count(),
        1
    );
    assert_eq!(port.len(), 3, "only fill, border and caption");
    let Prim::Text {
        position,
        anchor,
        rotation,
        ref text,
        ..
    } = port[2].prim
    else {
        panic!("missing label")
    };
    assert_eq!(text, "Signal");
    assert_eq!(
        position.map(f32::to_bits),
        [30.0f32, 24.0].map(f32::to_bits)
    );
    assert_eq!(rotation.to_bits(), 0.0f32.to_bits());
    assert_eq!((anchor.h, anchor.v), (HAlign::Center, VAlign::Middle));
}

#[test]
fn altium_saved_directive_draws_the_caption_without_hidden_parameters() {
    let mut name = text("Group", 32.0, 19.0);
    name.rotation = 270.0;
    name.style.height = mm(1.5);
    name.style.color = Some(Color::rgb(220, 120, 0));
    let sheet = Sheet {
        labels: vec![NetLabel {
            kind: LabelKind::Directive,
            shape: LabelShape::None,
            text: name,
            graphics: vec![SchGraphic {
                shape: Shape::Circle {
                    center: Point::new(mm(32.0), mm(17.0)),
                    radius: mm(1.0),
                },
                stroke: Stroke::default(),
                fill: Fill::None,
            }],
            length: Some(mm(3.5)),
            parameters: [("ClassName".into(), "Group".into())].into(),
        }],
        ..Sheet::default()
    };
    let drawing = sheet_drawing(&sheet, &SheetTheme::altium());
    let names: Vec<_> = drawing.layers[0]
        .items
        .iter()
        .filter_map(|item| {
            if let Prim::Text {
                text,
                position,
                anchor,
                rotation,
                ..
            } = &item.prim
            {
                Some((
                    text.as_str(),
                    *position,
                    anchor.h,
                    anchor.v,
                    *rotation,
                    item.color,
                ))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        names,
        [(
            "Group",
            [32.0, 15.5],
            HAlign::Center,
            VAlign::Top,
            0.0,
            Some(Rgba::hex(0xdc_7800))
        )]
    );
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
            parameters: std::collections::BTreeMap::new(),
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
    // A translucent 50 mil band over the 20 mil line, then the marks.
    let band = Rgba::hex(0xcd_dafe).with_alpha(128);
    let ink = Rgba::hex(0xae_bbe7).with_alpha(128);
    let Prim::Stroke { width, .. } = layer.items[0].prim else {
        panic!("missing band")
    };
    assert_eq!(layer.items[0].color, Some(band));
    assert!((width - (0.508 + 40.0 * 0.0254)).abs() < 1e-4);
    assert_eq!(layer.items[1].color, Some(ink));
    // Marks every 100 mil from 40 mil, none closer than 40 mil to the end: 8 on the
    // 20 mm (787 mil) run, 5 on the 14 mm (551 mil) one.
    let (mut horizontal, mut vertical) = (0, 0);
    for item in &layer.items[2..] {
        let Prim::Fill { rings } = &item.prim else {
            panic!("missing mark")
        };
        assert_eq!(item.color, Some(ink));
        let ring = &rings[0];
        assert_eq!(ring.len(), 4);
        // A 45 degree band across the trunk.
        let (dx, dy) = (ring[2][0] - ring[1][0], ring[2][1] - ring[1][1]);
        assert!((dx.abs() - dy.abs()).abs() < 1e-4 && dx.abs() > 1.0);
        if ring.iter().all(|p| p[1].abs() < 1.0) {
            horizontal += 1;
        } else if ring.iter().all(|p| (p[0] - 20.0).abs() < 1.0) {
            vertical += 1;
        }
    }
    assert_eq!((horizontal, vertical), (8, 5));
}

#[test]
fn altium_paper_lies_on_a_grey_workspace() {
    let sheet = Sheet {
        paper: Some(Size::default()),
        background: None,
        ..Default::default()
    };
    let altium = sheet_drawing(&sheet, &SheetTheme::altium());
    assert_eq!(altium.background, Rgba::hex(0xde_dede));
    let (rings, paper) = altium.substrate.as_ref().expect("paper");
    assert_eq!(*paper, Rgba::hex(0xff_fcf8));
    assert_eq!(altium.fade_color(), *paper);
    let page = altium.frame;
    assert!(rings[0].contains(&page.min) && rings[0].contains(&page.max));
    let kicad = sheet_drawing(&sheet, &SheetTheme::kicad());
    assert!(kicad.substrate.is_none());
    assert_eq!(kicad.fade_color(), kicad.background);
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

fn graphic(shape: Shape, width: i64, fill: Fill) -> SchGraphic {
    SchGraphic {
        shape,
        stroke: Stroke {
            width,
            ..Default::default()
        },
        fill,
    }
}

fn kinds(sheet: &Sheet) -> Vec<&'static str> {
    sheet_drawing(sheet, &SheetTheme::kicad()).layers[0]
        .items
        .iter()
        .map(|i| match &i.prim {
            Prim::Fill { .. } => "fill",
            Prim::Stroke { .. } => "stroke",
            Prim::Circle { .. } => "circle",
            Prim::Text { .. } => "text",
            Prim::Image { .. } => "image",
        })
        .collect()
}

/// DR6, KS12: open polylines, Béziers and arcs with a fill are filled (chord or pie).
#[test]
fn fills_on_open_shapes_are_drawn() {
    let p = |x: f64, y: f64| Point::new(mm(x), mm(y));
    let polyline = graphic(
        Shape::Polyline {
            points: vec![p(0.0, 0.0), p(1.0, 1.0), p(2.0, 0.0)],
        },
        0,
        Fill::Outline,
    );
    let sheet = Sheet {
        graphics: vec![polyline],
        ..Sheet::default()
    };
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let items = &d.layers[0].items;
    assert_eq!(kinds(&sheet), ["fill", "stroke"]);
    let Prim::Fill { rings } = &items[0].prim else {
        unreachable!()
    };
    assert_eq!(rings[0], vec![[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]]);

    let arc = |fill| {
        graphic(
            Shape::Arc {
                center: p(0.0, 0.0),
                radius: mm(1.0),
                start_angle: 0.0,
                sweep: 180.0,
            },
            0,
            fill,
        )
    };
    let bezier = graphic(
        Shape::Bezier {
            points: [p(0.0, 0.0), p(0.0, 1.0), p(1.0, 1.0), p(1.0, 0.0)],
        },
        0,
        Fill::Background,
    );
    for (g, want) in [
        (arc(Fill::Outline), &["fill", "stroke"][..]),
        (arc(Fill::Color(Color::rgb(1, 2, 3))), &["fill", "stroke"]),
        (arc(Fill::Background), &["stroke"]),
        (bezier, &["fill", "stroke"]),
    ] {
        let sheet = Sheet {
            graphics: vec![g.clone()],
            ..Sheet::default()
        };
        assert_eq!(kinds(&sheet), want, "{g:?}");
    }
}

/// KS11, CONTRACT D8: a negative stroke width is not stroked.
#[test]
fn a_negative_stroke_width_draws_no_outline() {
    let p = |x: f64, y: f64| Point::new(mm(x), mm(y));
    let square = graphic(
        Shape::Rect {
            min: p(0.0, 0.0),
            max: p(1.0, 1.0),
            corner_radius: 0,
        },
        -100,
        Fill::Outline,
    );
    let mut sheet = Sheet {
        graphics: vec![square],
        ..Sheet::default()
    };
    assert_eq!(kinds(&sheet), ["fill"]);
    sheet.wires.push(Wire {
        points: vec![p(0.0, 0.0), p(5.0, 0.0)],
        stroke: Stroke {
            width: -1,
            ..Default::default()
        },
    });
    assert_eq!(kinds(&sheet), ["fill"]);
}

/// DR14: an explicit bus width is drawn as stored; KiCad's default bus is 12 mil.
#[test]
fn buses_use_their_own_width_or_twice_the_default_line() {
    let p = |x: f64, y: f64| Point::new(mm(x), mm(y));
    let bus = |width| Wire {
        points: vec![p(0.0, 0.0), p(10.0, 0.0)],
        stroke: Stroke {
            width,
            ..Default::default()
        },
    };
    let sheet = Sheet {
        buses: vec![bus(0), bus(mm(0.5))],
        ..Sheet::default()
    };
    let widths: Vec<f32> = sheet_drawing(&sheet, &SheetTheme::kicad()).layers[0]
        .items
        .iter()
        .filter_map(|i| match i.prim {
            Prim::Stroke { width, .. } => Some(width),
            _ => None,
        })
        .collect();
    assert_eq!(widths.len(), 2);
    assert!(
        (widths[0] - 0.3048).abs() < 1e-6 && (widths[1] - 0.5).abs() < 1e-6,
        "{widths:?}"
    );
}

/// DR15: KiCad sheet text without a thickness uses the default pen, clamped to size / 4.
#[test]
fn kicad_sheet_text_without_thickness_uses_the_default_pen() {
    let pen = |height: f64| {
        let mut t = text("A", 0.0, 0.0);
        t.style.metrics = TextMetrics::KiCad;
        t.style.font = None;
        t.style.height = mm(height);
        let sheet = Sheet {
            texts: vec![t],
            ..Sheet::default()
        };
        let d = sheet_drawing(&sheet, &SheetTheme::kicad());
        d.layers[0].items[0].prim.stroke_text().unwrap().pen
    };
    assert!((pen(2.54) - 0.1524).abs() < 1e-6, "{}", pen(2.54));
    assert!((pen(0.4) - 0.1).abs() < 1e-6, "{}", pen(0.4));
}

/// DR16: every pin decoration adds its own mark to the plain pin.
#[test]
fn pin_decorations_add_their_marks() {
    use ecad_model::schematic::{Pin, PinDecoration, SchSymbol};
    let strokes = |decoration| {
        let sheet = Sheet {
            symbols: vec![SchSymbol {
                pins: vec![Pin {
                    position: Point::new(0, 0),
                    length: mm(2.54),
                    decoration,
                    ..Pin::default()
                }],
                ..SchSymbol::default()
            }],
            ..Sheet::default()
        };
        sheet_drawing(&sheet, &SheetTheme::kicad()).layers[0]
            .items
            .iter()
            .filter(|i| matches!(i.prim, Prim::Stroke { .. } | Prim::Circle { .. }))
            .count()
    };
    let plain = strokes(PinDecoration::Line);
    for d in [
        PinDecoration::InputLow,
        PinDecoration::OutputLow,
        PinDecoration::NonLogic,
        PinDecoration::FallingEdgeClock,
    ] {
        assert!(strokes(d) > plain, "{d:?}");
    }
    assert!(strokes(PinDecoration::ClockLow) > strokes(PinDecoration::Clock));
}

/// KS24: `ClockLow` is the clock wedge inside the body plus the active-low triangle outside;
/// `FallingEdgeClock` is a wedge outside the body on the pin, its tip where the pin line
/// starts, with nothing inside the body (KiCad `clock_low` and `edge_clock_high`).
#[test]
fn falling_edge_and_low_clocks_have_their_own_shapes() {
    use ecad_model::schematic::{Pin, PinDecoration, SchSymbol};
    // A pin from (0, 0) to its body end at x = 2.54 mm, the body beyond.
    let points = |decoration| -> Vec<[f32; 2]> {
        let sheet = Sheet {
            symbols: vec![SchSymbol {
                pins: vec![Pin {
                    position: Point::new(0, 0),
                    length: mm(2.54),
                    decoration,
                    ..Pin::default()
                }],
                ..SchSymbol::default()
            }],
            ..Sheet::default()
        };
        sheet_drawing(&sheet, &SheetTheme::kicad()).layers[0]
            .items
            .iter()
            .filter_map(|i| match &i.prim {
                Prim::Stroke { points, .. } => Some(points.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    let has = |pts: &[[f32; 2]], x: f32, y: f32| {
        pts.iter()
            .any(|p| (p[0] - x).abs() < 1e-3 && (p[1] - y).abs() < 1e-3)
    };
    let inside = |pts: &[[f32; 2]]| pts.iter().any(|p| p[0] > 2.54 + 1e-3);

    let falling = points(PinDecoration::FallingEdgeClock);
    assert!(!inside(&falling), "{falling:?}");
    assert!(has(&falling, 1.905, 0.0), "tip outside the body");
    assert!(has(&falling, 2.54, 0.635) && has(&falling, 2.54, -0.635));
    // The pin line stops at the tip instead of running through the wedge.
    assert!(!has(&falling, 2.54, 0.0), "{falling:?}");

    let low = points(PinDecoration::ClockLow);
    assert!(has(&low, 3.175, 0.0), "clock wedge inside the body");
    assert!(has(&low, 1.27, 1.27), "active-low triangle outside");

    let clock = points(PinDecoration::Clock);
    assert!(has(&clock, 3.175, 0.0) && !has(&clock, 1.27, 1.27));
    assert!(!has(&clock, 1.905, 0.0));
}

/// KS7, R7: words wrap the way KiCad wraps text boxes.
#[test]
fn words_wrap_like_kicad() {
    use ecad_draw::wrap_words;
    let chars = |s: &str| s.chars().count() as f32;
    // A break drops the spaces it happens at.
    assert_eq!(wrap_words("aa bb cc", 5.5, 0.0, chars), "aa bb\ncc");
    // The pen narrows the column.
    assert_eq!(wrap_words("aa bb cc", 5.5, 1.0, chars), "aa\nbb\ncc");
    // A word longer than the column stays whole, on its own line.
    assert_eq!(wrap_words("abcdefgh ij", 4.0, 0.0, chars), "abcdefgh\nij");
    // Explicit newlines stay; inner runs of spaces too.
    assert_eq!(wrap_words("a  b\nc", 10.0, 0.0, chars), "a  b\nc");
    // A space inside markup does not separate words.
    assert_eq!(wrap_words("~{A B} C", 6.5, 0.0, chars), "~{A B}\nC");
    assert_eq!(wrap_words("", 3.0, 0.0, chars), "");
}

/// KS7, R7: a text box's text is wrapped to its inner width, in the typeface it is drawn
/// in, for KiCad stroke text and Altium outline text alike.
#[test]
fn text_box_text_wraps_to_the_inner_width() {
    use ecad_model::schematic::{BoxMargins, SchTextBox};
    for metrics in [TextMetrics::KiCad, TextMetrics::Altium] {
        let mut t = text("The quick brown fox jumps over the lazy dog", 11.0, 49.0);
        t.style.metrics = metrics;
        t.style.height = mm(1.27);
        t.style.v_align = VAlign::Top;
        if metrics == TextMetrics::KiCad {
            t.style.font = None;
        }
        let tb = SchTextBox {
            min: Point::new(mm(10.0), mm(30.0)),
            max: Point::new(mm(30.0), mm(50.0)),
            margins: BoxMargins::uniform(mm(1.0)),
            text: t,
            stroke: Stroke::default(),
            fill: Fill::None,
        };
        let sheet = Sheet {
            text_boxes: vec![tb.clone()],
            ..Sheet::default()
        };
        let d = sheet_drawing(&sheet, &SheetTheme::kicad());
        let prim = d.layers[0]
            .items
            .iter()
            .map(|i| &i.prim)
            .find(|p| matches!(p, Prim::Text { .. }))
            .unwrap();
        let Prim::Text { text, .. } = prim else {
            unreachable!()
        };
        let lines: Vec<&str> = text.split('\n').collect();
        assert!(lines.len() >= 3, "{metrics:?}: {text:?}");
        assert_eq!(lines.join(" "), tb.text.text, "{metrics:?}");
        let column = 18.0 - prim.pen();
        for l in &lines {
            let w = ecad_draw::line_width(prim, l).unwrap();
            assert!(w <= column, "{metrics:?}: {l:?} is {w} mm");
        }
        // Each line but the last would overflow with the next word.
        for pair in lines.windows(2) {
            let next = pair[1].split(' ').next().unwrap();
            let joined = format!("{} {next}", pair[0]);
            assert!(
                ecad_draw::line_width(prim, &joined).unwrap() > column,
                "{joined:?}"
            );
        }
    }
}

/// AS11, R12: compile masks and blankets shade their region translucently, blankets and rule
/// areas have a dashed outline, a collapsed compile mask shows only its corner triangle.
#[test]
fn sheet_areas_have_their_own_styles() {
    use ecad_model::geometry::{Contour, Polygon};
    use ecad_model::schematic::{SchArea, SchAreaKind};
    let rect = Shape::Rect {
        min: Point::new(mm(10.0), mm(10.0)),
        max: Point::new(mm(30.0), mm(20.0)),
        corner_radius: 0,
    };
    let region = Polygon::simple(Contour::rect(
        Point::new(mm(10.0), mm(10.0)),
        Point::new(mm(30.0), mm(20.0)),
    ));
    let draw = |kind, collapsed| {
        let sheet = Sheet {
            areas: vec![SchArea {
                kind,
                graphic: SchGraphic {
                    shape: rect.clone(),
                    stroke: Stroke::default(),
                    fill: Fill::Color(Color::rgb(200, 200, 200)),
                },
                region: region.clone(),
                parameters: std::collections::BTreeMap::new(),
                collapsed,
            }],
            ..Sheet::default()
        };
        sheet_drawing(&sheet, &SheetTheme::altium()).layers[0]
            .items
            .clone()
    };
    let tinted = |items: &[ecad_draw::Item]| {
        items
            .iter()
            .any(|i| matches!(i.prim, Prim::Fill { .. }) && i.color.is_some_and(|c| c.0[3] < 255))
    };
    let dashes = |items: &[ecad_draw::Item]| {
        items
            .iter()
            .filter(|i| matches!(i.prim, Prim::Stroke { .. }))
            .count()
    };
    let mask = draw(SchAreaKind::CompileMask, false);
    assert!(tinted(&mask));
    assert!(
        !mask
            .iter()
            .any(|i| matches!(i.prim, Prim::Fill { .. }) && i.color.is_some_and(|c| c.0[3] == 255))
    );
    let blanket = draw(SchAreaKind::Blanket, false);
    assert!(tinted(&blanket));
    assert!(dashes(&blanket) > dashes(&mask), "dashed outline");
    let rule = draw(SchAreaKind::RuleArea, false);
    assert!(dashes(&rule) > 1);
    let collapsed = draw(SchAreaKind::CompileMask, true);
    assert_eq!(collapsed.len(), 1);
    let Prim::Fill { rings } = &collapsed[0].prim else {
        panic!("{collapsed:?}")
    };
    assert_eq!(rings[0], [[10.0, 20.0], [12.54, 20.0], [10.0, 17.46]]);
}

/// AS11, R12: hyperlinks are underlined text; directive parameters are listed under their
/// label (a specific No-ERC's kinds are not).
#[test]
fn hyperlinks_are_underlined_and_directive_parameters_listed() {
    use ecad_model::schematic::SchHyperlink;
    let mut t = text("Datasheet", 10.0, 10.0);
    t.style.height = mm(1.27);
    let mut label = text("Rules", 40.0, 40.0);
    label.style.height = mm(1.27);
    let sheet = Sheet {
        hyperlinks: vec![SchHyperlink {
            text: t,
            url: "https://example.com/ds.pdf".into(),
        }],
        labels: vec![NetLabel {
            kind: LabelKind::Directive,
            text: label,
            shape: LabelShape::default(),
            graphics: Vec::new(),
            length: None,
            parameters: [
                ("Net Class".to_owned(), "Power".to_owned()),
                ("NoErc".to_owned(), "Unconnected".to_owned()),
            ]
            .into_iter()
            .collect(),
        }],
        ..Sheet::default()
    };
    let items = sheet_drawing(&sheet, &SheetTheme::altium()).layers[0]
        .items
        .clone();
    let text_item = items
        .iter()
        .find(|i| matches!(&i.prim, Prim::Text { text, .. } if text == "Datasheet"))
        .unwrap();
    let b = text_item.bounds();
    let width = ecad_draw::line_width(&text_item.prim, "Datasheet").unwrap();
    let underline = items.iter().any(|i| match &i.prim {
        Prim::Stroke { points, .. } => {
            points.len() == 2
                && points.iter().all(|p| (p[1] - b.min[1]).abs() < 1e-4)
                && (points[1][0] - points[0][0] - width).abs() < 1e-4
        }
        _ => false,
    });
    assert!(underline, "{items:?}");
    let params: Vec<&str> = items
        .iter()
        .filter(|i| i.owner == Some(Owner::Label(0)))
        .filter_map(|i| match &i.prim {
            Prim::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(params.contains(&"Net Class: Power"), "{params:?}");
    assert!(params.iter().all(|t| !t.contains("NoErc")));
}
