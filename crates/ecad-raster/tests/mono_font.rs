//! The monospaced font of the process. In a file of its own, since it stays set.
#![cfg(feature = "liberation-fonts")]

use ecad_draw::lettering::{SANS, SERIF, mono, set_mono};
use ecad_model::Board;
use ecad_model::board::BoardText;
use ecad_model::geometry::{Contour, Point, Text, TextMetrics, TextStyle, mm};
use ecad_model::layer::Side;
use ecad_model::schematic::Sheet;
use ecad_raster::{
    BoardRenderer, CaptureRequest, Image, ImageSpec, PictureSpec, capture, render_board,
    render_sheet,
};

fn text(font: &str, metrics: TextMetrics) -> Text {
    Text {
        style: TextStyle {
            height: mm(3.0),
            font: Some(font.into()),
            metrics,
            ..TextStyle::default()
        },
        ..Text::new("WiWi", Point::from_mm(3.0, 5.0))
    }
}

fn board(text: Text) -> Board {
    Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(40.0, 10.0))],
        texts: vec![BoardText::new(
            ecad_model::Layer::Silkscreen(Side::Top),
            text,
        )],
        ..Board::default()
    }
}

/// The text as a capture, a board view and a sheet draw it.
fn pictures(font: &str, metrics: TextMetrics) -> [Image; 3] {
    let text = || text(font, metrics);
    let board = board(text());
    let request = CaptureRequest {
        images: vec![ImageSpec::default()],
        ..CaptureRequest::default()
    };
    let sheet = Sheet {
        texts: vec![text()],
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

fn in_serif(board: &Board) -> Image {
    let spec = PictureSpec {
        mono_font: Some(SERIF),
        ..PictureSpec::default()
    };
    let shared = BoardRenderer::new(board)
        .view(Side::Top, None, &spec)
        .unwrap();
    let alone = render_board(board, Side::Top, None, &spec).unwrap();
    assert_eq!(shared, alone);
    alone
}

/// PV-FONT-2.10 and PV-RAST-6.3: one font, given once, sets the monospace text of every picture.
#[test]
fn every_picture_sets_monospace_text_in_the_font_of_the_process() {
    let all = [TextMetrics::default(), TextMetrics::Altium];
    let before = all.map(|m| pictures("Courier New", m));
    let arial = all.map(|m| pictures("Arial", m));
    assert_eq!(mono(), None);
    // A picture that names a font has it whatever the metrics.
    let given = all.map(|m| in_serif(&board(text("Courier New", m))));
    for (given, before) in given.iter().zip(&before) {
        assert_ne!(*given, before[1]);
    }
    assert!(!set_mono(b"no font"));
    assert!(set_mono(SERIF));
    assert!(set_mono(SERIF), "the same font again");
    assert!(!set_mono(SANS), "the first font stays");
    assert_eq!(mono(), Some(SERIF));
    assert!(
        all.map(|m| pictures("Arial", m)) == arial,
        "text in other faces stays as it was"
    );
    let now = all.map(|m| pictures("Courier New", m));
    for (now, before) in now.iter().flatten().zip(before.iter().flatten()) {
        assert!(now != before, "the monospace text changed");
    }
    for (given, now) in given.iter().zip(&now) {
        assert!(
            *given == now[1],
            "the same font, for one picture or for all"
        );
    }
}
