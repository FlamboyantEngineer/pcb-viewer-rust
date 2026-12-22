//! Round-6 drawing fixes.

use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Anchor, text_prim};
use ecad_draw::{Bounds, Item, Owner, Prim};
use ecad_model::geometry::{Coord, HAlign, Point, Size, Text, TextStyle, VAlign, mm};
use ecad_model::schematic::{Pin, SchSymbol, Sheet};

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

/// Two Altium pins one 100 mil pitch apart, both with `name_offset` as the reader stores
/// a custom name margin.
fn two_pins(name_offset: Coord) -> Sheet {
    let pin = |k: usize, y: f64| Pin {
        number: format!("{}", k + 1),
        name: ["A", "B"][k].into(),
        position: p(0.0, y),
        direction: 0.0,
        length: mm(7.62),
        show_name: true,
        show_number: true,
        name_offset,
        name_size: mm(1.778),
        number_size: mm(1.778),
        ..Pin::default()
    };
    Sheet {
        symbols: vec![SchSymbol {
            designator: "U1".into(),
            pins: vec![pin(0, 0.0), pin(1, -2.54)],
            ..SchSymbol::default()
        }],
        ..Sheet::default()
    }
}

/// The bounds of the text `s` of pin `k`.
fn pin_text(items: &[Item], k: usize, s: &str) -> Bounds {
    let mut found = items.iter().filter(|i| {
        i.owner == Some(Owner::Pin { symbol: 0, pin: k })
            && matches!(&i.prim, Prim::Text { text, .. } if text == s)
    });
    let b = found.next().map(Item::bounds).expect("pin text");
    assert!(found.next().is_none(), "one {s}");
    b
}

/// D6-1: an Altium pin with a zero or negative custom name margin keeps its number above
/// the pin, clear of the next pin's name, and its name along the pin.
#[test]
fn altium_pins_with_a_negative_name_margin_keep_their_numbers_above_the_pin() {
    for offset in [mm(-0.254), 0, mm(1.27)] {
        let d = sheet_drawing(&two_pins(offset), &SheetTheme::altium());
        let items = &d.layers[0].items;
        for (k, y) in [(0, 0.0), (1, -2.54)] {
            let number = pin_text(items, k, &format!("{}", k + 1));
            let name = pin_text(items, k, ["A", "B"][k]);
            assert!(number.min[1] >= y - 0.01, "{offset}: number {k} {number:?}");
            // The name sits on the pin's line, starting at the signed margin from the body end.
            assert!(
                name.min[1] < y && name.max[1] > y,
                "{offset}: name {k} {name:?}"
            );
            let start = 7.62 + offset as f32 / 1e6;
            assert!(
                (name.min[0] - start).abs() < 0.3,
                "{offset}: name {k} {name:?}"
            );
            let other = pin_text(items, 1 - k, ["A", "B"][1 - k]);
            assert!(
                !number.intersects(&other),
                "{offset}: {number:?} meets {other:?}"
            );
        }
    }
}

/// D6-1: KiCad's layout for names outside (`name_offset` 0) is unchanged: the name above
/// the pin and the number below it.
#[test]
fn kicad_pins_with_names_outside_keep_the_number_below() {
    let d = sheet_drawing(&two_pins(0), &SheetTheme::kicad());
    let items = &d.layers[0].items;
    let number = pin_text(items, 0, "1");
    let name = pin_text(items, 0, "A");
    let mid = |b: Bounds| f32::midpoint(b.min[1], b.max[1]);
    assert!(mid(number) < 0.0, "{number:?}");
    assert!(mid(name) > 0.0, "{name:?}");
}

/// PV-DRAW-3.10. Stroke centre lines measured on a 50 mil pin label in a KiCad 11 SVG.
#[test]
fn kicad_pin_labels_clear_the_stem_on_both_sides() {
    for offset in [mm(1.27), 0] {
        let mut sheet = two_pins(offset);
        let pin = &mut sheet.symbols[0].pins[0];
        pin.name = "N03".into();
        pin.number = "P03".into();
        pin.name_size = mm(1.27);
        pin.number_size = mm(1.27);
        let drawing = sheet_drawing(&sheet, &SheetTheme::kicad());
        let top = |label: &str| {
            let item = drawing.layers[0]
                .items
                .iter()
                .find(|i| matches!(&i.prim, Prim::Text { text, .. } if text == label))
                .unwrap();
            item.prim
                .stroke_text()
                .unwrap()
                .strokes
                .iter()
                .flatten()
                .map(|p| p[1])
                .fold(f32::NEG_INFINITY, f32::max)
        };
        if offset == 0 {
            assert!((top("N03") - 1.7891).abs() < 0.005);
            assert!((top("P03") + 0.408).abs() < 0.005);
        } else {
            assert!((top("P03") - 1.7891).abs() < 0.005);
        }
    }
}

/// D6-3: the KiCad frame's zone marks are bounded however large the paper is.
#[test]
fn kicad_frame_zones_are_bounded_on_a_huge_page() {
    let sheet = Sheet {
        paper: Some(Size::new(mm(2_000_000.0), mm(2_000_000.0))),
        ..Sheet::default()
    };
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let items: usize = d.layers.iter().map(|l| l.items.len()).sum();
    assert!(items < 8 * 512 + 64, "{items} items");
    let a4 = Sheet {
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        ..Sheet::default()
    };
    let d = sheet_drawing(&a4, &SheetTheme::kicad());
    let items: usize = d.layers.iter().map(|l| l.items.len()).sum();
    assert!(items > 40, "{items} items on A4");
}

/// PV-DRAW-3.4: a last, partial zone has a label only when it is 5 mm long, and a size without a name fits its cell of the title block.
#[test]
fn kicad_frame_of_a_custom_size_keeps_its_labels_inside() {
    let labels = |w: f64, h: f64| -> Vec<String> {
        let sheet = Sheet {
            paper: Some(Size::new(mm(w), mm(h))),
            ..Sheet::default()
        };
        sheet_drawing(&sheet, &SheetTheme::kicad())
            .layers
            .iter()
            .flat_map(|l| &l.items)
            .filter_map(|it| match &it.prim {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let has = |l: &[String], s: &str| l.iter().any(|t| t == s);
    // The fifth column starts at 210 mm, the third row at 110 mm: 4 mm are left of each.
    let odd = labels(224.0, 124.0);
    assert!(has(&odd, "4") && !has(&odd, "5"), "{odd:?}");
    assert!(has(&odd, "B") && !has(&odd, "C"), "{odd:?}");
    assert!(has(&odd, "Size") && has(&odd, "User"), "{odd:?}");
    // Two millimetres more and both have one.
    let wider = labels(226.0, 126.0);
    assert!(has(&wider, "5") && has(&wider, "C"), "{wider:?}");
}

/// D6-2: KiCad places the first baseline of TrueType text as it does for its stroke font:
/// one size below the top of a block 1.17 sizes tall for the first line plus one line pitch
/// per further line, so top-justified capitals hang from the
/// anchor.
#[test]
fn kicad_outline_text_puts_its_first_baseline_where_kicad_does() {
    let size = 2.0_f32;
    for lines in ["A", "A\nB"] {
        for v in [VAlign::Top, VAlign::Middle, VAlign::Bottom] {
            let t = Text {
                text: lines.into(),
                position: Point::ZERO,
                rotation: 0.0,
                style: TextStyle {
                    font: Some("Arial".into()),
                    height: mm(f64::from(size)),
                    ..TextStyle::default()
                },
                visible: true,
            };
            let anchor = Anchor { h: HAlign::Left, v };
            let prim = text_prim(&t, 0.0, anchor, false);
            let layout = prim.outline_layout(false).unwrap();
            let pitch = size * 1.4 * 1.2;
            let block = 1.17 * size + (layout.lines - 1) as f32 * pitch;
            let expected = match v {
                VAlign::Top => size,
                VAlign::Middle => size - block / 2.0,
                VAlign::Bottom => size - block,
            };
            let first = layout.first_baseline.expect("KiCad text");
            assert!((first - expected).abs() < 1e-5, "{lines:?} {v:?}: {first}");
            // The hit box holds the first line's ascent above that baseline and the last
            // line's descent below its own.
            let b = Item::new(prim.clone()).bounds();
            let ascent = ecad_draw::OUTLINE_ASCENT * layout.em;
            assert!((b.max[1] - (ascent - first)).abs() < 1e-4, "{v:?} {b:?}");
            let last = -first - (layout.lines - 1) as f32 * pitch;
            assert!(
                b.min[1] < last && b.min[1] > last - 0.4 * layout.em,
                "{v:?} {b:?}"
            );
        }
    }
    // Altium text keeps its own rule.
    let t = Text {
        text: "A".into(),
        position: Point::ZERO,
        rotation: 0.0,
        style: TextStyle {
            font: Some("Arial".into()),
            metrics: ecad_model::geometry::TextMetrics::Altium,
            ..TextStyle::default()
        },
        visible: true,
    };
    let anchor = Anchor {
        h: HAlign::Left,
        v: VAlign::Top,
    };
    let layout = text_prim(&t, 0.0, anchor, false)
        .outline_layout(false)
        .unwrap();
    assert_eq!(layout.first_baseline, None);
}
