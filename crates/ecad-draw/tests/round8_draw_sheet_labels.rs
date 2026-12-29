//! KiCad labels: their overbars, the pen of their text and where the text sits.

use ecad_draw::font::StrokeStyle;
use ecad_draw::sheet::{SheetTheme, label_outline, sheet_drawing};
use ecad_draw::{Anchor, Bounds, Item, Prim, line_width};
use ecad_model::geometry::{HAlign, Point, Text, TextMetrics, TextStyle, VAlign, mm};
use ecad_model::schematic::{LabelKind, LabelShape, NetLabel, Pin, SchSymbol, Sheet};

fn label(kind: LabelKind, text: &str, height: f64) -> NetLabel {
    NetLabel {
        shape: LabelShape::Passive,
        ..NetLabel::new(
            kind,
            Text {
                style: TextStyle {
                    height: mm(height),
                    width: mm(height),
                    ..TextStyle::default()
                },
                ..Text::new(text, Point::from_mm(10.0, 10.0))
            },
        )
    }
}

fn draw(label: &NetLabel, theme: &SheetTheme) -> Vec<Item> {
    let s = Sheet {
        labels: vec![label.clone()],
        ..Sheet::default()
    };
    sheet_drawing(&s, theme).layers[0].items.clone()
}

fn text_prim(items: &[Item]) -> &Prim {
    items
        .iter()
        .map(|i| &i.prim)
        .find(|p| matches!(p, Prim::Text { .. }))
        .expect("a text")
}

fn has_net_bars(items: &[Item]) -> bool {
    matches!(text_prim(items), Prim::Text { net_bars: true, .. })
}

/// DS8-3: a backslash bars a letter in Altium's net names only.
#[test]
fn a_backslash_in_a_kicad_label_is_a_character() {
    for font in [None, Some("Arial".to_owned())] {
        for kind in [LabelKind::Local, LabelKind::Global, LabelKind::Hierarchical] {
            let mut l = label(kind, "A\\B", 1.27);
            l.text.style.font.clone_from(&font);
            assert!(!has_net_bars(&draw(&l, &SheetTheme::kicad())), "{kind:?}");
            l.text.style.metrics = TextMetrics::Altium;
            assert!(has_net_bars(&draw(&l, &SheetTheme::altium())), "{kind:?}");
        }
    }
    let pin = Pin {
        name: "A\\B".into(),
        show_name: true,
        length: mm(2.54),
        name_offset: mm(0.5),
        name_size: mm(1.27),
        ..Pin::default()
    };
    let s = Sheet {
        symbols: vec![SchSymbol {
            pins: vec![pin],
            ..SchSymbol::default()
        }],
        ..Sheet::default()
    };
    let items = &sheet_drawing(&s, &SheetTheme::altium()).layers[0].items;
    assert!(has_net_bars(items));
}

/// DS8-6, PV-DRAW-3.9: the flag of a global label is measured with the pen that draws its text.
#[test]
fn a_global_label_flag_follows_the_pen_of_its_text() {
    for theme in [SheetTheme::kicad(), SheetTheme::altium()] {
        for height in [0.5, 1.27, 2.54, 5.08] {
            for (bold, thickness) in [(false, 0), (true, 0), (false, 1), (false, mm(0.3))] {
                let mut l = label(LabelKind::Global, "GND", height);
                l.text.style.bold = bold;
                l.text.style.thickness = thickness;
                let items = draw(&l, &theme);
                let text = text_prim(&items);
                let (pen, h) = (text.pen(), height as f32);
                let length = line_width(text, "GND").unwrap() - h / 5.0 + 0.75 * h + 4.0 * pen;
                let half = h / 2.0 + 0.375 * h + pen;
                let mut flag = Bounds::EMPTY;
                for i in &items {
                    if let Prim::Stroke { points, .. } = &i.prim {
                        for p in points {
                            flag.include(*p);
                        }
                    }
                }
                let at = format!("{height} bold {bold} pen {thickness}: {flag:?}");
                assert!((flag.size()[0] - length).abs() < 0.001, "{at} {length}");
                assert!((flag.size()[1] - 2.0 * half).abs() < 0.001, "{at} {half}");
            }
        }
    }
}

/// DS8-14: a pen of 1 nm stands for "automatic" in KiCad files: the default pen, not an
/// invisible one.
#[test]
fn a_pen_of_one_nanometre_is_the_default_pen() {
    for bold in [false, true] {
        let pen = |thickness| {
            let mut l = label(LabelKind::Local, "A", 1.27);
            l.text.style.thickness = thickness;
            l.text.style.bold = bold;
            text_prim(&draw(&l, &SheetTheme::kicad())).pen()
        };
        assert!(pen(0) > 0.1, "{}", pen(0));
        assert_eq!(pen(1).to_bits(), pen(0).to_bits());
        let style = |thickness: f32| StrokeStyle {
            height: 1.0,
            width: 1.0,
            thickness,
            bold,
            italic: false,
            mirrored: false,
            rotation: 0.0,
            anchor: Anchor {
                h: HAlign::Left,
                v: VAlign::Bottom,
            },
            metrics: TextMetrics::KiCad,
            fit: 0.0,
            line_spacing: 1.0,
        };
        assert_eq!(style(1e-6).pen().to_bits(), style(0.0).pen().to_bits());
        assert_eq!(style(0.01).pen().to_bits(), 0.01f32.to_bits());
    }
}

/// DS8-7: whatever text offset a project asks for, the label stays by its wire.
#[test]
fn an_absurd_text_offset_ratio_keeps_labels_near_their_anchor() {
    for ratio in [f64::NAN, f64::INFINITY, 1e300, -1e300, f64::NEG_INFINITY] {
        for kind in [
            LabelKind::Local,
            LabelKind::Hierarchical,
            LabelKind::SheetPin,
        ] {
            for rotation in [0.0, 90.0, 180.0, 270.0] {
                let mut l = label(kind, "A", 1.27);
                l.text.rotation = rotation;
                let sheet = Sheet {
                    labels: vec![l],
                    label_offset_ratio: Some(ratio),
                    ..Sheet::default()
                };
                let drawing = sheet_drawing(&sheet, &SheetTheme::kicad());
                let Prim::Text { position, .. } = text_prim(&drawing.layers[0].items) else {
                    unreachable!("only texts are looked for");
                };
                let away = position.map(|v| v - 10.0);
                assert!(
                    away.iter().all(|d| d.abs() <= 1.27 * 12.0),
                    "{ratio} {kind:?} {rotation}: {away:?}"
                );
            }
        }
        let s = Sheet {
            labels: vec![label(LabelKind::Local, "A", 1.27)],
            label_offset_ratio: Some(ratio),
            ..Sheet::default()
        };
        let d = sheet_drawing(&s, &SheetTheme::kicad());
        assert!(d.frame.size()[1] < 60.0, "{ratio}: {:?}", d.frame);
    }
    // A label at the edge of the coordinate range does not overflow either.
    let mut l = label(LabelKind::Local, "A", 1.27);
    l.text.position = Point::new(i64::MAX, i64::MAX);
    assert!(matches!(
        text_prim(&draw(&l, &SheetTheme::kicad())),
        Prim::Text { .. }
    ));
}

/// DS8-13: a port whose angle is not finite is drawn level, at its own place.
#[test]
fn a_port_with_a_bad_angle_is_drawn_level() {
    let mut l = label(LabelKind::Global, "ABC", 1.27);
    l.text.style.metrics = TextMetrics::Altium;
    let level = label_outline(&l).expect("a port");
    for bad in [f64::NAN, f64::INFINITY] {
        l.text.rotation = bad;
        assert_eq!(label_outline(&l).expect("a port"), level);
    }
}
