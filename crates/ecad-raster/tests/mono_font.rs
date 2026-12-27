//! The monospaced font of the process. In a file of its own, since it stays set.
#![cfg(feature = "liberation-fonts")]

use ecad_draw::lettering::{SANS, SERIF, mono, set_mono};
use ecad_model::Board;
use ecad_model::board::{BoardText, TextRole};
use ecad_model::geometry::{Contour, Point, Text, TextStyle, mm};
use ecad_model::layer::Side;
use ecad_model::schematic::Sheet;
use ecad_raster::{
    CaptureRequest, Image, ImageSpec, PictureSpec, capture, render_board, render_sheet,
};

fn text(font: &str) -> Text {
    Text {
        text: "WiWi".into(),
        position: Point::from_mm(3.0, 5.0),
        rotation: 0.0,
        visible: true,
        style: TextStyle {
            height: mm(3.0),
            font: Some(font.into()),
            ..TextStyle::default()
        },
    }
}

/// The text as a capture, a board view and a sheet draw it.
fn pictures(font: &str) -> [Image; 3] {
    let board = Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(40.0, 10.0))],
        texts: vec![BoardText {
            layer: ecad_model::Layer::Silkscreen(Side::Top),
            text: text(font),
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        }],
        ..Board::default()
    };
    let request = CaptureRequest {
        images: vec![ImageSpec::default()],
        ..CaptureRequest::default()
    };
    let sheet = Sheet {
        texts: vec![text(font)],
        ..Sheet::default()
    };
    let spec = PictureSpec::default();
    let theme = ecad_draw::sheet::SheetTheme::kicad();
    [
        capture(&board, &request).unwrap().images.remove(0),
        render_board(&board, Side::Top, None, &spec).unwrap(),
        render_sheet(&sheet, None, &theme, &spec).unwrap(),
    ]
}

/// PV-FONT-2.10 and PV-RAST-6.3: one font, given once, sets the monospace text of every picture.
#[test]
fn every_picture_sets_monospace_text_in_the_font_of_the_process() {
    let before = pictures("Courier New");
    let arial = pictures("Arial");
    assert_eq!(mono(), None);
    assert!(!set_mono(b"no font"));
    assert!(set_mono(SERIF));
    assert!(set_mono(SERIF), "the same font again");
    assert!(!set_mono(SANS), "the first font stays");
    assert_eq!(mono(), Some(SERIF));
    assert!(
        pictures("Arial") == arial,
        "text in other faces stays as it was"
    );
    for (now, before) in pictures("Courier New").iter().zip(&before) {
        assert!(now != before, "the monospace text changed");
    }
}
