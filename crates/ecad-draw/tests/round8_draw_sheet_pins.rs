//! Pin names and numbers on sheets, whatever the pin's mark, name or angle.

use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Bounds, Item, Owner, Prim};
use ecad_model::geometry::{Coord, Point, mm};
use ecad_model::schematic::{Pin, PinDecoration, SchSymbol, Sheet};

const DECORATIONS: [PinDecoration; 9] = [
    PinDecoration::Line,
    PinDecoration::Inverted,
    PinDecoration::Clock,
    PinDecoration::InvertedClock,
    PinDecoration::InputLow,
    PinDecoration::OutputLow,
    PinDecoration::FallingEdgeClock,
    PinDecoration::ClockLow,
    PinDecoration::NonLogic,
];

fn pin(k: usize, decoration: PinDecoration, name_offset: Coord, length: Coord) -> Pin {
    Pin {
        number: format!("{}", k + 101),
        name: ["A", "B"][k].into(),
        position: Point::new(0, mm(-2.54) * k as Coord),
        direction: 0.0,
        length,
        show_name: true,
        show_number: true,
        name_offset,
        name_size: mm(1.778),
        number_size: mm(1.778),
        decoration,
        ..Pin::default()
    }
}

fn sheet(pins: Vec<Pin>) -> Sheet {
    Sheet {
        symbols: vec![SchSymbol {
            designator: "U1".into(),
            pins,
            ..SchSymbol::default()
        }],
        ..Sheet::default()
    }
}

fn text_box(items: &[Item], wanted: &str) -> Bounds {
    items
        .iter()
        .find(|i| matches!(&i.prim, Prim::Text { text, .. } if text == wanted))
        .map_or_else(|| panic!("no text {wanted}"), Item::bounds)
}

/// DS8-1: every mark an Altium pin can carry leaves its texts where a plain pin has them: the
/// name along the pin from the body end, the number above the stem.
#[test]
fn altium_pins_with_any_mark_keep_the_name_along_and_the_number_above() {
    for length in [mm(7.62), 0] {
        for offset in [mm(1.27), 0, mm(-0.254)] {
            let place = |decoration| {
                let pins = vec![
                    pin(0, decoration, offset, length),
                    pin(1, decoration, offset, length),
                ];
                sheet_drawing(&sheet(pins), &SheetTheme::altium()).layers[0]
                    .items
                    .clone()
            };
            let plain = text_box(&place(PinDecoration::Line), "101");
            for decoration in DECORATIONS {
                let items = place(decoration);
                let at = format!("{decoration:?}, margin {offset}, length {length}");
                let number = text_box(&items, "101");
                let name = text_box(&items, "A");
                assert_eq!(number, plain, "{at}");
                assert!(number.min[1] >= -0.01, "{at}: {number:?}");
                assert!(name.min[1] < 0.0 && name.max[1] > 0.0, "{at}: {name:?}");
                let start = (length + offset) as f32 / 1e6;
                assert!((name.min[0] - start).abs() < 0.01, "{at}: {name:?}");
                assert!(!number.intersects(&text_box(&items, "B")), "{at}");
            }
        }
    }
}

/// DS8-8: `~` is a name like any other; a reader empties the placeholder of older files.
#[test]
fn a_pin_named_tilde_shows_its_name() {
    for theme in [SheetTheme::kicad(), SheetTheme::altium()] {
        let mut p = pin(0, PinDecoration::Line, mm(0.508), mm(2.54));
        p.name = "~".into();
        let d = sheet_drawing(&sheet(vec![p]), &theme);
        assert!(!text_box(&d.layers[0].items, "~").is_empty());
    }
}

/// DS8-13: a pin angle that is not finite counts as 0, for the picture and for the outline that
/// highlights the symbol.
#[test]
fn a_pin_with_a_bad_angle_is_drawn_as_a_level_pin() {
    let draw = |direction: f64| {
        let mut p = pin(0, PinDecoration::Clock, mm(0.508), mm(2.54));
        p.position = Point::new(mm(100.0), mm(50.0));
        p.direction = direction;
        let mut s = sheet(vec![p]);
        s.symbols[0].position = Point::new(mm(110.0), mm(50.0));
        sheet_drawing(&s, &SheetTheme::kicad())
    };
    let level = draw(0.0);
    let outline = |d: &ecad_draw::Drawing| d.targets.outlines[&Owner::Symbol(0)];
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let d = draw(bad);
        assert_eq!(
            format!("{:?}", d.layers[0].items),
            format!("{:?}", level.layers[0].items)
        );
        assert_eq!(outline(&d), outline(&level));
    }
}
