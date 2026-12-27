//! Text in the fonts of the host.

mod support;

use ecad_draw::lettering::{Fonts, Typeface, text_ink, text_ink_with};
use ecad_draw::{Anchor, Bounds, Prim, Pt, font, text_prim};
use ecad_model::geometry::{HAlign, Point, Text, TextMetrics, TextStyle, VAlign, mm};

/// A character that neither the stroke font nor a bundled face has.
const MISSING: char = '\u{7535}';

fn prim(text: &str, font: Option<&str>, edit: impl FnOnce(&mut TextStyle)) -> Prim {
    let mut style = TextStyle {
        height: mm(2.0),
        font: font.map(str::to_owned),
        ..TextStyle::default()
    };
    edit(&mut style);
    let text = Text {
        text: text.into(),
        position: Point::from_mm(10.0, 20.0),
        rotation: 0.0,
        style,
        visible: true,
    };
    let anchor = Anchor {
        h: HAlign::Left,
        v: VAlign::Bottom,
    };
    text_prim(&text, 0.0, anchor, false)
}

fn bounds(shapes: &[Vec<Vec<Pt>>]) -> Bounds {
    let mut b = Bounds::EMPTY;
    for p in shapes.iter().flatten().flatten() {
        b.include(*p);
    }
    b
}

/// PV-FONT-2.11: a character that the face of a text lacks is taken from the first font of the
/// host that has it; the others stay as they are.
#[test]
fn a_missing_character_comes_from_a_font_of_the_host() {
    let data = support::box_font(MISSING);
    let face = [Typeface::parse(&data).unwrap()];
    assert!(face[0].has(MISSING) && !face[0].has('A'));
    assert_eq!(face[0].data(), data);
    let fonts = Fonts {
        fallback: &face,
        ..Fonts::default()
    };
    let text = prim(&MISSING.to_string(), Some("Arial"), |_| ());
    let ink = text_ink_with(&text, &fonts).unwrap();
    assert_eq!((ink.len(), ink[0].len(), ink[0][0].len()), (1, 1, 4));
    let em = text.outline_layout(false).unwrap().em;
    let size = bounds(&ink).size();
    assert!((size[0] - 0.8 * em).abs() < 1e-3 && (size[1] - 0.7 * em).abs() < 1e-3);
    // Without such a font it is a question mark, which is no box.
    let mark = text_ink(&prim("?", Some("Arial"), |_| ()));
    assert_eq!(text_ink(&text), mark);
    #[cfg(feature = "liberation-fonts")]
    {
        assert!(mark.is_some_and(|m| m != ink));
        let plain = prim("AB", Some("Arial"), |_| ());
        assert_eq!(text_ink_with(&plain, &fonts), text_ink(&plain));
        let mixed = prim(&format!("A{MISSING}"), Some("Arial"), |_| ());
        let a = text_ink(&prim("A", Some("Arial"), |_| ())).unwrap();
        assert_eq!(text_ink_with(&mixed, &fonts).unwrap().len(), a.len() + 1);
    }
}

/// PV-FONT-2.12: stroke text has ink only when it needs a font of the host, as high as its
/// strokes, on their baseline and as wide as its style asks.
#[test]
fn stroke_text_takes_a_missing_character_from_a_font_of_the_host() {
    assert!(font::StrokeFont::get().has('A') && !font::StrokeFont::get().has(MISSING));
    let data = support::box_font(MISSING);
    let face = [Typeface::parse(&data).unwrap()];
    let fonts = Fonts {
        fallback: &face,
        ..Fonts::default()
    };
    assert_eq!(text_ink_with(&prim("AB", None, |_| ()), &fonts), None);
    for metrics in [TextMetrics::KiCad, TextMetrics::Altium] {
        let text = |t: &str, width| {
            prim(t, None, |s| {
                (s.metrics, s.width) = (metrics, width);
            })
        };
        let missing = text(&MISSING.to_string(), 0);
        assert_eq!(text_ink(&missing), None, "strokes without a font for it");
        let ink = bounds(&text_ink_with(&missing, &fonts).unwrap());
        // An E stands on the baseline of the strokes.
        let strokes = text("E", 0).stroke_text().unwrap();
        let base = strokes.bounds.min[1] + strokes.pen / 2.0;
        assert!(
            (ink.min[1] - base).abs() < 0.05,
            "{metrics:?} {ink:?} {base}"
        );
        assert!((ink.size()[1] - 2.0).abs() < 0.1, "{metrics:?} {ink:?}");
        let narrow = text(&MISSING.to_string(), mm(1.0));
        let half = bounds(&text_ink_with(&narrow, &fonts).unwrap());
        assert!((2.0 * half.size()[0] - ink.size()[0]).abs() < 1e-3);
    }
}

/// PV-FONT-2.11: text of an Altium board that needs a font of the host stays text in the
/// drawing, so that a renderer can set it in that font. Other text is ink.
#[cfg(feature = "liberation-fonts")]
#[test]
fn board_text_with_a_missing_character_stays_text() {
    use ecad_draw::board::{BoardOptions, board_drawing};
    use ecad_model::Board;
    use ecad_model::board::{BoardText, TextRole};
    use ecad_model::layer::{Layer, Side};
    let layer = Layer::Silkscreen(Side::Top);
    let drawn = |text: &str, knockout| {
        let mut board = Board::default();
        board.texts.push(BoardText {
            layer,
            text: Text {
                text: text.into(),
                position: Point::ZERO,
                rotation: 0.0,
                style: TextStyle {
                    height: mm(2.0),
                    font: Some("Arial".into()),
                    metrics: TextMetrics::Altium,
                    ..TextStyle::default()
                },
                visible: true,
            },
            role: TextRole::Plain,
            component: None,
            knockout,
            frame: None,
            id: None,
        });
        let drawing = board_drawing(&board, &BoardOptions::default());
        drawing.layer_of(layer).unwrap().items[0].prim.clone()
    };
    let missing = MISSING.to_string();
    assert!(matches!(drawn(&missing, false), Prim::Text { text, .. } if text == missing));
    assert!(matches!(drawn("A", false), Prim::Fill { .. }));
    assert!(matches!(drawn(&missing, true), Prim::Fill { .. }));
}
