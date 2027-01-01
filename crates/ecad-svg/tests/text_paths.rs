//! Outline text as shapes, in the bundled faces.
#![cfg(feature = "liberation-fonts")]

#[path = "../../ecad-draw/tests/support/mod.rs"]
mod support;

use ecad_draw::Bounds;
use ecad_draw::lettering::text_ink;
use ecad_draw::sheet::sheet_drawing;
use ecad_model::geometry::{Point, Text, TextMetrics, TextStyle, mm};
use ecad_model::schematic::Sheet;
use ecad_svg::{
    Fonts, SheetTheme, SvgOptions, render_drawing_with, render_sheet, render_sheet_with,
};

const PATHS: SvgOptions<'static> = SvgOptions {
    text_as_paths: true,
    owners: false,
    fonts: Fonts {
        mono: None,
        fallback: &[],
    },
};

/// The `d` of the path with the label `label`, as the box around its points.
fn path_box(svg: &str, label: &str) -> Bounds {
    let tag = svg
        .split_once(&format!(r#"aria-label="{label}""#))
        .unwrap()
        .1;
    let d = tag
        .split_once(r#"d=""#)
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0;
    let numbers = d.replace(['M', 'L', 'Z'], " ");
    let numbers: Vec<f32> = numbers.split(' ').filter_map(|n| n.parse().ok()).collect();
    let mut b = Bounds::EMPTY;
    for p in numbers.as_chunks::<2>().0 {
        b.include([p[0], -p[1]]);
    }
    b
}

/// PV-SVG-3.2: outline text can be written as shapes, at the place of the shared ink, from both
/// sides, and keeps its string.
#[test]
fn outline_text_is_written_as_shapes_on_request() {
    let mut sheet = Sheet::default();
    sheet.texts.push(Text {
        text: "Mains".into(),
        position: Point::from_mm(30.0, 40.0),
        rotation: 30.0,
        style: TextStyle {
            height: mm(2.0),
            font: Some("Times New Roman".into()),
            metrics: TextMetrics::Altium,
            ..TextStyle::default()
        },
        visible: true,
    });
    let theme = SheetTheme::altium();
    assert!(render_sheet(&sheet, &theme).contains("<text "));
    let svg = render_sheet_with(&sheet, "", &theme, &PATHS);
    assert!(!svg.contains("<text "), "{svg}");
    let mut drawing = sheet_drawing(&sheet, &theme);
    let prim = &drawing.layers[0].items[0].prim;
    let mut ink = Bounds::EMPTY;
    for p in text_ink(prim).unwrap().iter().flatten().flatten() {
        ink.include(*p);
    }
    let near = |a: Bounds, b: Bounds| {
        let pairs = a
            .min
            .into_iter()
            .chain(a.max)
            .zip(b.min.into_iter().chain(b.max));
        pairs.into_iter().all(|(a, b)| (a - b).abs() < 1e-3)
    };
    assert!(near(path_box(&svg, "Mains"), ink));
    drawing.mirrored = true;
    let below = render_drawing_with(&drawing, &|_| true, &PATHS);
    let seen = Bounds {
        min: [-ink.max[0], ink.min[1]],
        max: [-ink.min[0], ink.max[1]],
    };
    assert!(near(path_box(&below, "Mains"), seen));
}

/// PV-FONT-2.10: the font of one picture sets the text of a board that is drawn as areas too.
#[test]
fn monospaced_board_text_has_the_font_of_the_picture() {
    use ecad_draw::lettering::{SERIF, Typeface};
    use ecad_model::board::BoardText;
    use ecad_model::{Board, Layer};
    use ecad_svg::{PcbOptions, View, render_board};
    let text = Text {
        style: TextStyle {
            height: mm(2.0),
            font: Some("Courier New".into()),
            metrics: TextMetrics::Altium,
            ..TextStyle::default()
        },
        ..Text::new("WiWi", Point::from_mm(5.0, 5.0))
    };
    let board = Board {
        texts: vec![BoardText::new(Layer::Silkscreen(View::Top), text)],
        ..Board::default()
    };
    let serif = Typeface::parse(SERIF).unwrap();
    let svg = |mono| {
        let options = PcbOptions {
            svg: SvgOptions {
                fonts: Fonts {
                    mono,
                    ..Fonts::default()
                },
                ..SvgOptions::default()
            },
            ..PcbOptions::default()
        };
        render_board(&board, &options)
    };
    assert_ne!(svg(None), svg(Some(&serif)));
}

/// PV-CONV-7.4, PV-FONT-2.11: text on a negative plane is set in the fonts of the host, and where none has a
/// character, by the reader of the document.
#[test]
fn text_on_a_plane_has_the_characters_of_the_fonts_of_the_host() {
    use ecad_draw::lettering::Typeface;
    use ecad_model::board::BoardText;
    use ecad_model::geometry::Contour;
    use ecad_model::{Board, Layer};
    use ecad_svg::{PcbOptions, render_board};
    const MISSING: &str = "\u{2713}";
    let inner = Layer::Copper(1);
    let data = support::box_font('\u{2713}');
    let host = [Typeface::parse(&data).unwrap()];
    let svg = |letters: &str, metrics, knockout, text_as_paths, fallback| {
        let style = TextStyle {
            height: mm(4.0),
            font: Some("Arial".into()),
            metrics,
            ..TextStyle::default()
        };
        let text = Text {
            style,
            ..Text::new(letters, Point::from_mm(10.0, 5.0))
        };
        let board = Board {
            copper_layer_count: 4,
            outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(40.0, 20.0))],
            negative_planes: vec![inner],
            texts: vec![BoardText {
                knockout,
                ..BoardText::new(inner, text)
            }],
            ..Board::default()
        };
        let options = PcbOptions {
            layers: Some(vec![inner]),
            svg: SvgOptions {
                text_as_paths,
                fonts: Fonts {
                    fallback,
                    ..Fonts::default()
                },
                ..SvgOptions::default()
            },
            ..PcbOptions::default()
        };
        render_board(&board, &options)
    };
    for metrics in [TextMetrics::KiCad, TextMetrics::Altium] {
        for as_paths in [false, true] {
            let own = svg(MISSING, metrics, false, as_paths, &host);
            assert_ne!(own, svg("?", metrics, false, as_paths, &host));
            assert!(!own.contains("<text"), "{metrics:?}: {own}");
        }
        let left = svg(MISSING, metrics, false, false, &[]);
        let (_, mask) = left.split_once("<mask").expect("a mask");
        let (mask, _) = mask.split_once("</mask>").expect("its end");
        assert!(mask.contains("<text") && mask.contains(MISSING), "{mask}");
    }
    let plate = |letters| svg(letters, TextMetrics::Altium, true, false, &host);
    assert_ne!(plate(MISSING), plate("?"));
}
