//! What a host can choose of an SVG document.

#[path = "../../ecad-draw/tests/support/mod.rs"]
mod support;

use ecad_draw::{DrawLayer, Drawing, Item, LayerKind, Prim};
use ecad_model::Board;
use ecad_model::board::{Component, NetId, Pad, PadShape};
use ecad_model::geometry::{Contour, Point, Size, Text, TextStyle, mm};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::schematic::{SchSymbol, Sheet};
use ecad_svg::{
    BoardColors, BoardOptions, Fonts, PadLabels, PcbOptions, Rgba, SheetTheme, SvgOptions,
    Typeface, View, render_board, render_drawing, render_sheet, render_sheet_with, render_symbol,
};

fn board() -> (Board, NetId) {
    let mut board = Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
        copper_layer_count: 2,
        ..Board::default()
    };
    let net = board.intern_net("GND");
    board.components.push(Component::default());
    board.pads.push(Pad {
        component: Some(0),
        number: "1".into(),
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(2.0)),
        position: Point::from_mm(5.0, 5.0),
        copper: Some(LayerSpan::THROUGH),
        net: Some(net),
        ..Pad::default()
    });
    (board, net)
}

fn text(string: &str, font: Option<&str>) -> Text {
    Text {
        text: string.into(),
        position: Point::from_mm(30.0, 40.0),
        rotation: 0.0,
        style: TextStyle {
            height: mm(2.0),
            font: font.map(str::to_owned),
            ..TextStyle::default()
        },
        visible: true,
    }
}

/// PV-SVG-3.3: fonts of the host set what the reader's or the bundled fonts may lack: outline
/// text on request, stroke text whenever a character is missing.
#[test]
fn fonts_of_the_host_set_missing_characters() {
    let data = support::box_font('\u{7535}');
    let face = [Typeface::parse(&data).unwrap()];
    let options = |text_as_paths| SvgOptions {
        text_as_paths,
        fonts: Fonts {
            fallback: &face,
            ..Fonts::default()
        },
        ..SvgOptions::default()
    };
    for (font, text_as_paths) in [(None, false), (Some("Arial"), true)] {
        let mut sheet = Sheet::default();
        sheet.texts.push(text("\u{7535}", font));
        let svg = |o: &SvgOptions<'_>| render_sheet_with(&sheet, "", &SheetTheme::kicad(), o);
        let with = svg(&options(text_as_paths));
        assert!(with.contains("aria-label=\"\u{7535}\""), "{with}");
        // One box: a contour of four corners.
        let tag = with.split_once("aria-label").unwrap().1;
        let d = tag
            .split_once(r#"d=""#)
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0;
        assert_eq!((d.matches('M').count(), d.matches('L').count()), (1, 3));
        assert_ne!(with, svg(&SvgOptions::default()));
    }
}

/// PV-SVG-2.9: on request an element says which object and net it is.
#[test]
fn elements_name_their_owner_and_net_on_request() {
    let (board, net) = board();
    let svg = |owners| {
        let options = PcbOptions {
            svg: SvgOptions {
                owners,
                ..SvgOptions::default()
            },
            ..PcbOptions::default()
        };
        render_board(&board, &options)
    };
    let named = svg(true);
    let marks = format!(r#"<path data-owner="pad-0" data-net="{net}" d=""#);
    assert_eq!(named.matches(&marks).count(), 2, "{named}");
    let plain = named.replace(&format!(r#" data-owner="pad-0" data-net="{net}""#), "");
    assert_eq!(plain, svg(false));
    assert_eq!(svg(false), render_board(&board, &PcbOptions::default()));
}

/// PV-SVG-1.2: all options of a board drawing reach the document: labels on pads, the margin in
/// millimetres and the side.
#[test]
fn a_board_document_takes_every_option_of_the_drawing() {
    let (board, _) = board();
    let options = PcbOptions {
        board: BoardOptions {
            side: View::Bottom,
            margin: 5.0,
            pad_labels: PadLabels::Numbers,
            ..BoardOptions::default()
        },
        ..PcbOptions::default()
    };
    let svg = render_board(&board, &options);
    assert!(svg.contains(r#"viewBox="-25 -15 30 20""#), "{svg}");
    let labels = svg.split_once(r#"data-layer="pad_labels""#).unwrap().1;
    assert!(labels.contains(r#"aria-label="1""#));
}

/// PV-SVG-2.10: a layer alone, in one colour, on a transparent page.
#[test]
fn a_layer_is_written_in_one_colour_without_a_page() {
    let (board, _) = board();
    let nothing = Rgba::hex(0).with_alpha(0);
    let options = PcbOptions {
        board: BoardOptions {
            colors: BoardColors {
                background: nothing,
                substrate: nothing,
                layers: [(Layer::TOP_COPPER, Rgba::hex(0))].into(),
                ..BoardColors::kicad()
            },
            ..BoardOptions::default()
        },
        layers: Some(vec![Layer::TOP_COPPER]),
        holes: false,
        ..PcbOptions::default()
    };
    let svg = render_board(&board, &options);
    let fills = svg.matches("fill=\"#").count();
    assert_eq!(
        (fills, svg.matches("fill=\"#000000\"").count()),
        (1, 1),
        "{svg}"
    );
    assert!(!svg.contains("<rect"));
}

/// PV-SVG-1.6: a unit of a library symbol is a document of its own.
#[test]
fn a_library_symbol_is_drawn_by_unit() {
    let symbol = SchSymbol {
        unit: 1,
        ..SchSymbol::default()
    };
    let theme = SheetTheme::kicad();
    let sheet = Sheet {
        symbols: vec![symbol.clone()],
        ..Sheet::default()
    };
    let svg = render_symbol(&symbol, 1, &theme);
    assert_eq!(svg, Some(render_sheet(&sheet, &theme)));
    assert_eq!(render_symbol(&symbol, 2, &theme), None);
}

/// PV-DRAW-1.13: a drawing of the host is made from its layers and framed by their items.
#[test]
fn a_drawing_made_from_layers_is_framed_by_them() {
    let mut art = DrawLayer::new("art", "Art", LayerKind::Other, Rgba::hex(0xff), true);
    art.items.push(Item::new(Prim::Circle {
        center: [5.0, 5.0],
        radius: 2.0,
        width: 0.0,
    }));
    let drawing = Drawing::new(vec![art], Rgba::hex(0xff_ffff));
    let svg = render_drawing(&drawing, &|_| true);
    assert!(svg.contains(r#"viewBox="3 -7 4 4""#), "{svg}");
    assert!(svg.contains(r##"<circle cx="5" cy="-5" r="2" fill="#0000ff"/>"##));
}
