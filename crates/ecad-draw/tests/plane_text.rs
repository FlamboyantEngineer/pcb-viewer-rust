//! PV-CONV-7.4: text on a negative plane takes away the copper that it would have on another layer.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::tess::Mesh2;
use ecad_model::Board;
use ecad_model::board::{BoardText, TextFrame};
use ecad_model::geometry::{
    Contour, HAlign, Point, Size, Text, TextMetrics, TextStyle, VAlign, mm,
};
use ecad_model::layer::Layer;

const INNER: Layer = Layer::Copper(1);

fn text(font: Option<&str>, metrics: TextMetrics, knockout: bool) -> BoardText {
    BoardText {
        knockout,
        ..BoardText::new(
            INNER,
            Text {
                style: TextStyle {
                    height: mm(4.0),
                    font: font.map(str::to_owned),
                    metrics,
                    h_align: HAlign::Left,
                    v_align: VAlign::Bottom,
                    ..TextStyle::default()
                },
                ..Text::new("HELLO", Point::from_mm(5.0, 5.0))
            },
        )
    }
}

/// The copper of the inner layer in square millimetres, as the view has it.
fn copper(text: Option<&BoardText>, is_plane: bool) -> f64 {
    let board = Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(40.0, 20.0))],
        copper_layer_count: 4,
        negative_planes: if is_plane { vec![INNER] } else { Vec::new() },
        texts: text.into_iter().cloned().collect(),
        ..Board::default()
    };
    let drawing = board_drawing(&board, &BoardOptions::default());
    let mesh = Mesh2::board_layer(drawing.layer_of(INNER).expect("the layer"));
    let triangles = mesh.indices.as_chunks::<3>().0.iter();
    let area = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
        ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
    };
    triangles.map(area).sum()
}

fn taken(text: &BoardText) -> f64 {
    let whole = copper(None, true);
    assert!((whole - 800.0).abs() < 1e-3, "{whole}");
    whole - copper(Some(text), true)
}

fn is_the_same_as_elsewhere(text: &BoardText) -> f64 {
    let (taken, drawn) = (taken(text), copper(Some(text), false));
    assert!((taken - drawn).abs() < 0.01, "{taken} of {drawn}: {text:?}");
    taken
}

fn framed(text: BoardText) -> BoardText {
    BoardText {
        frame: Some(TextFrame {
            size: Size::new(mm(25.0), mm(8.0)),
            border: mm(0.5),
            horizontal: HAlign::Center,
            vertical: VAlign::Middle,
        }),
        ..text
    }
}

#[test]
fn stroke_text_and_its_knockout_are_cut_out_of_a_plane() {
    let plain = is_the_same_as_elsewhere(&text(None, TextMetrics::KiCad, false));
    assert!(plain > 10.0, "{plain}");
    let knockout = text(None, TextMetrics::KiCad, true);
    let plate = is_the_same_as_elsewhere(&knockout);
    assert!(plate > 2.0 * plain, "{plate}");
    let frame = is_the_same_as_elsewhere(&framed(knockout));
    assert!((frame - (200.0 - plain)).abs() < 0.1, "{frame}");
}

#[cfg(feature = "liberation-fonts")]
#[test]
fn outline_text_and_its_knockout_are_cut_out_of_a_plane() {
    let plain = is_the_same_as_elsewhere(&text(Some("Arial"), TextMetrics::Altium, false));
    assert!(plain > 10.0, "{plain}");
    let knockout = text(Some("Arial"), TextMetrics::Altium, true);
    let plate = is_the_same_as_elsewhere(&knockout);
    assert!(plate > 2.0 * plain, "{plate}");
    let frame = is_the_same_as_elsewhere(&framed(knockout));
    assert!((frame - (200.0 - plain)).abs() < 0.1, "{frame}");
    // On other layers the renderer sets this text in its own font.
    let kicad = text(Some("Arial"), TextMetrics::KiCad, false);
    assert!(taken(&kicad) > 10.0);
}

/// The letters that no face can set are cut out in strokes, or as the face stands in for them.
#[test]
fn outline_text_is_cut_out_of_a_plane_with_and_without_a_face() {
    for metrics in [TextMetrics::KiCad, TextMetrics::Altium] {
        let plain = text(Some("Arial"), metrics, false);
        let letters = taken(&plain);
        assert!((10.0..60.0).contains(&letters), "{metrics:?}: {letters}");
        let knockout = text(Some("Arial"), metrics, true);
        let plate = is_the_same_as_elsewhere(&knockout);
        assert!(plate > 1.5 * letters, "{metrics:?}: {plate}");
        let frame = is_the_same_as_elsewhere(&framed(knockout));
        assert!((140.0..190.0).contains(&frame), "{metrics:?}: {frame}");
        let mut missing = plain;
        missing.text.text = "\u{2713}\u{2713}".into();
        assert!(taken(&missing) > 1.0, "{metrics:?}");
    }
}
