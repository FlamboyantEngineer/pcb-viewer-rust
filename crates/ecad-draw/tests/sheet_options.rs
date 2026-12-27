//! What a host can ask of a sheet beside its colours.

use ecad_draw::sheet::{SheetTheme, sheet_drawing, symbol_drawing};
use ecad_draw::{Bounds, Owner, Prim, Rgba};
use ecad_model::geometry::{Color, Fill, Point, Shape, Size, Stroke, mm};
use ecad_model::schematic::{PageFrame, Pin, SchGraphic, SchSymbol, Sheet, UnitBody};

const PAGE: Bounds = Bounds {
    min: [0.0, 0.0],
    max: [297.0, 210.0],
};

fn page(frame: Option<PageFrame>) -> Sheet {
    Sheet {
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        frame,
        ..Sheet::default()
    }
}

fn settings(border: bool, title_block: bool) -> PageFrame {
    PageFrame {
        border,
        title_block,
        zones_x: 4,
        zones_y: 4,
        margin: mm(5.0),
        color: None,
        text_height: 0,
        text_font: None,
    }
}

/// PV-DRAW-3.4: the frame settings of a sheet hold in the KiCad style too, and a theme can leave
/// the frame out. The paper is the area to frame in any case.
#[test]
fn a_sheet_or_a_theme_can_leave_the_frame_out() {
    let kicad = SheetTheme::kicad();
    let count = |frame, theme: &SheetTheme| {
        let d = sheet_drawing(&page(frame), theme);
        assert_eq!(d.frame, PAGE);
        d.layers[0].items.len()
    };
    let whole = count(None, &kicad);
    let (border, title) = (
        count(Some(settings(true, false)), &kicad),
        count(Some(settings(false, true)), &kicad),
    );
    assert!(border > 0 && title > 0);
    assert_eq!(border + title, whole);
    assert_eq!(count(Some(settings(true, true)), &kicad), whole);
    assert_eq!(count(Some(settings(false, false)), &kicad), 0);
    for preset in [SheetTheme::kicad(), SheetTheme::altium()] {
        assert!(count(None, &preset) > 0);
        let bare = SheetTheme {
            page_frame: false,
            ..preset
        };
        assert_eq!(count(Some(settings(true, true)), &bare), 0);
    }
    let green = Color {
        r: 0,
        g: 128,
        b: 0,
        a: 255,
    };
    let colored = PageFrame {
        color: Some(green),
        ..settings(true, true)
    };
    let d = sheet_drawing(&page(Some(colored)), &kicad);
    let all = |i: &ecad_draw::Item| i.color == Some(Rgba::from(green));
    assert!(d.layers[0].items.iter().all(all));
}

fn body(width: f64) -> Vec<SchGraphic> {
    vec![SchGraphic {
        shape: Shape::Rect {
            min: Point::ZERO,
            max: Point::from_mm(width, 5.0),
            corner_radius: 0,
        },
        stroke: Stroke::default(),
        fill: Fill::None,
    }]
}

/// PV-DRAW-3.6: whether parts that are not populated are crossed out is a setting of the theme,
/// on in the KiCad look and off in the Altium look.
#[test]
fn unfitted_parts_are_crossed_out_when_the_theme_says_so() {
    let mut sheet = page(None);
    sheet.symbols.push(SchSymbol {
        do_not_populate: true,
        graphics: body(5.0),
        ..SchSymbol::default()
    });
    let red = Some(Rgba::hex(0xff_0000));
    let crossed = |theme: &SheetTheme| {
        let d = sheet_drawing(&sheet, theme);
        let lines = d.layers[0].items.iter().filter(|i| {
            i.color == red
                && i.owner == Some(Owner::Symbol(0))
                && matches!(i.prim, Prim::Stroke { .. })
        });
        lines.count()
    };
    for preset in [SheetTheme::kicad(), SheetTheme::altium()] {
        let with = |mark_unfitted| SheetTheme {
            mark_unfitted,
            ..preset.clone()
        };
        assert_eq!((crossed(&with(true)), crossed(&with(false))), (2, 0));
    }
    assert_eq!(crossed(&SheetTheme::kicad()), 2);
    assert_eq!(crossed(&SheetTheme::altium()), 0);
}

/// PV-DRAW-3.13: one unit of a library symbol is drawn as on a sheet without paper.
#[test]
fn a_unit_of_a_library_symbol_is_drawn_without_a_sheet() {
    let pin = |x| Pin {
        position: Point::from_mm(x, 0.0),
        length: mm(2.54),
        ..Pin::default()
    };
    let symbol = SchSymbol {
        unit: 1,
        unit_count: 2,
        graphics: body(5.0),
        pins: vec![pin(0.0)],
        other_units: vec![UnitBody {
            unit: 2,
            graphics: body(9.0),
            pins: vec![pin(1.0), pin(2.0)],
        }],
        ..SchSymbol::default()
    };
    let theme = SheetTheme::kicad();
    let second = Sheet {
        symbols: vec![symbol.units().nth(1).unwrap()],
        ..Sheet::default()
    };
    let drawn = symbol_drawing(&symbol, 2, &theme).unwrap();
    assert_eq!(drawn, sheet_drawing(&second, &theme));
    let pin = Some(Owner::Pin { symbol: 0, pin: 1 });
    assert!(drawn.layers[0].items.iter().any(|i| i.owner == pin));
    assert_ne!(symbol_drawing(&symbol, 1, &theme), Some(drawn));
    assert_eq!(symbol_drawing(&symbol, 3, &theme), None);
}
