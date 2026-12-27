//! Outline text: the line under hyperlinks and control characters.

use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Prim, line_width};
use ecad_model::geometry::{HAlign, Point, Text, TextMetrics, TextStyle, mm};
use ecad_model::schematic::{SchHyperlink, Sheet};

/// DS8-5: the line under a link is as long as its text and lies under it, at any angle.
#[test]
fn the_line_under_a_link_is_as_long_as_its_text() {
    let place = |text: &str, h_align: HAlign, rotation: f64| {
        let link = SchHyperlink {
            text: Text {
                text: text.into(),
                position: Point::from_mm(50.0, 40.0),
                rotation,
                style: TextStyle {
                    height: mm(2.0),
                    metrics: TextMetrics::Altium,
                    h_align,
                    ..TextStyle::default()
                },
                visible: true,
            },
            url: "u".into(),
        };
        let s = Sheet {
            hyperlinks: vec![link],
            ..Sheet::default()
        };
        let items = sheet_drawing(&s, &SheetTheme::altium()).layers[0]
            .items
            .clone();
        let Prim::Text {
            position,
            rotation,
            anchor,
            ..
        } = &items[0].prim
        else {
            panic!("{items:?}");
        };
        let Some(Prim::Stroke { points, .. }) = items.get(1).map(|i| &i.prim) else {
            panic!("no line at {rotation}: {items:?}");
        };
        // Along the text and up from it, relative to its anchor.
        let (sin, cos) = rotation.to_radians().sin_cos();
        let ends = [points[0], points[1]].map(|p| {
            let (x, y) = (p[0] - position[0], p[1] - position[1]);
            [x * cos + y * sin, y * cos - x * sin]
        });
        let width = text
            .split('\n')
            .filter_map(|l| line_width(&items[0].prim, l))
            .fold(0.0, f32::max);
        (ends, width, anchor.h)
    };
    for text in [
        "illicit://file.lil/ill",
        "WWWWWWWWWW",
        "https://example.com",
        "WWW\niiiiiiii",
    ] {
        let drop = place(text, HAlign::Left, 0.0).0[0][1];
        assert!(drop < 0.0, "{text}: {drop}");
        for h_align in [HAlign::Left, HAlign::Center, HAlign::Right] {
            for rotation in [0.0, 30.0, 90.0, 300.0] {
                let ([a, b], width, anchor) = place(text, h_align, rotation);
                let start = match anchor {
                    HAlign::Left => 0.0,
                    HAlign::Center => -width / 2.0,
                    HAlign::Right => -width,
                };
                let at = format!("{text} {h_align:?} {rotation}: {a:?} {b:?}, text {width}");
                assert!((a[0] - start).abs() < 0.1, "{at}");
                assert!((b[0] - a[0] - width).abs() < 0.1, "{at}");
                assert!(
                    (a[1] - drop).abs() < 0.01 && (b[1] - drop).abs() < 0.01,
                    "{at}"
                );
            }
        }
    }
}

/// DS8-9: a tab is a space and other control characters are nothing, in board text and in
/// widths as in sheet text.
#[cfg(feature = "liberation-fonts")]
#[test]
fn control_characters_are_no_question_marks() {
    use ecad_draw::TextFont;
    use ecad_draw::lettering::{ink, line_width};
    use ecad_model::board::{BoardText, TextRole};
    use ecad_model::layer::{Layer, Side};

    let shapes = |text: &str| {
        ink(&BoardText {
            layer: Layer::Silkscreen(Side::Top),
            text: Text {
                text: text.into(),
                position: Point::ZERO,
                rotation: 0.0,
                style: TextStyle {
                    height: mm(1.0),
                    metrics: TextMetrics::Altium,
                    font: Some("Arial".into()),
                    ..TextStyle::default()
                },
                visible: true,
            },
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        })
    };
    for (written, drawn) in [("A\tB", "A B"), ("A\u{7}B\r", "AB")] {
        assert_eq!(shapes(written), shapes(drawn), "{written:?}");
        for font in [TextFont::Sans, TextFont::Serif] {
            assert_eq!(
                line_width(written, font, 1.0),
                line_width(drawn, font, 1.0),
                "{written:?}"
            );
        }
    }
}
