//! Texts as graphics, and the areas they add to the statistics of a board.

use ecad_draw::lettering::{into_drawn_text, text_graphics, with_drawn_text};
use ecad_model::board::{Board, BoardText, TextFrame};
use ecad_model::geometry::{
    Contour, HAlign, Point, Shape, Size, Text, TextMetrics, TextStyle, VAlign, mm,
};
use ecad_model::layer::{Layer, Side};
use ecad_model::statistics::{BoardStatistics, DetailedStatistics};

const SILK: Layer = Layer::Silkscreen(Side::Top);

fn text(words: &str) -> BoardText {
    let mut text = Text::new(words, Point::from_mm(5.0, 5.0));
    text.style = TextStyle {
        height: mm(2.0),
        width: mm(2.0),
        thickness: mm(0.2),
        ..TextStyle::default()
    };
    BoardText::new(SILK, text)
}

fn board(texts: Vec<BoardText>) -> Board {
    Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(30.0, 20.0))],
        texts,
        ..Board::new(2)
    }
}

fn ink(board: &Board) -> f64 {
    let statistics = BoardStatistics::of(&with_drawn_text(board));
    assert!(statistics.notes.is_empty(), "{:?}", statistics.notes);
    statistics.silkscreen[0].expect("a silkscreen").covered_mm2
}

/// PV-FONT-1.9, PV-STAT-1.6: a dash is one stroke of the pen, and its area that of the stroke.
#[test]
fn stroke_text_has_the_area_of_its_pen() {
    let dash = text("-");
    let graphics = text_graphics(&dash);
    let [only] = graphics.as_slice() else {
        panic!("{graphics:?}")
    };
    let Shape::Polyline { points } = &only.shape else {
        panic!("{only:?}")
    };
    let length = points[0].distance(points[points.len() - 1]) / 1e6;
    let expected = length * 0.2 + std::f64::consts::PI * 0.01;
    let area = ink(&board(vec![dash]));
    assert!((area - expected).abs() < 5e-4, "{area} is not {expected}");
}

/// PV-FONT-1.9: a knockout is its plate without the letters.
#[test]
fn a_knockout_covers_its_plate_less_the_letters() {
    let plain = ink(&board(vec![text("-")]));
    let mut knockout = text("-");
    knockout.knockout = true;
    knockout.frame = Some(TextFrame {
        size: Size::new(mm(10.0), mm(5.0)),
        border: 0,
        horizontal: HAlign::Center,
        vertical: VAlign::Middle,
    });
    assert!((ink(&board(vec![knockout])) - (50.0 - plain)).abs() < 1e-3);
}

/// PV-FONT-1.9: text that is hidden has no graphics, and nothing else on the board changes.
#[test]
fn hidden_text_has_no_graphics() {
    let mut hidden = text("R1");
    hidden.text.visible = false;
    let board = with_drawn_text(&board(vec![hidden]));
    assert!(board.graphics.is_empty() && board.texts.is_empty());
    assert_eq!(board.outlines.len(), 1);
}

/// PV-FONT-1.9: letters of an outline font are areas, with the inside of an O left open.
#[cfg(feature = "liberation-fonts")]
#[test]
fn outline_text_is_filled_areas() {
    let mut letter = text("O");
    letter.text.style.font = Some("Arial".into());
    letter.text.style.metrics = TextMetrics::Altium;
    let graphics = text_graphics(&letter);
    let [only] = graphics.as_slice() else {
        panic!("{graphics:?}")
    };
    let Shape::Polygon(area) = &only.shape else {
        panic!("{only:?}")
    };
    assert!(only.filled && area.holes.len() == 1);
    let expected = (area.outline.signed_area().abs() - area.holes[0].signed_area().abs()) / 1e12;
    assert!((ink(&board(vec![letter])) - expected).abs() < 1e-4);
}

/// Without a bundled face the stroke font stands in, so the text still has an area.
#[test]
fn monospaced_text_has_letters_without_a_font() {
    let mut mono = text("0");
    mono.text.style.font = Some("Courier New".into());
    mono.text.style.metrics = TextMetrics::Altium;
    assert!(ink(&board(vec![mono])) > 0.1);
}

/// PV-FONT-1.9, PV-STAT-18.5: strokes and texts come from one board, which keeps how many texts it had and their height.
#[test]
fn drawn_text_keeps_its_number_and_height() {
    let mut small = text("R1");
    small.text.style.height = mm(0.8);
    let mut hidden = text("R2");
    hidden.text.visible = false;
    hidden.text.style.height = mm(0.5);
    let source = board(vec![text("U1"), small, hidden, text("  ")]);
    let board = with_drawn_text(&source);
    assert_eq!(source.texts.len(), 4);
    assert_eq!(board, into_drawn_text(source));
    let legend = DetailedStatistics::of(&board).legend;
    let side = legend.sides[0].as_ref().expect("a silkscreen");
    assert_eq!(side.text_count, Some(2));
    let height = side.min_text_height_mm.as_ref().expect("a height");
    assert!((height.value - 0.8).abs() < 1e-9);
    assert_eq!(height.from, Point::from_mm(5.0, 5.0));
    assert!(side.min_stroke_um.is_some(), "{side:?}");
    assert!(legend.notes.iter().all(|n| !n.code.ends_with("drawn-text")));
}
