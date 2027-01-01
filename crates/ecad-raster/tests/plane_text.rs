//! PV-CONV-7.4: text on a negative plane in a picture takes away what the drawing says, with and without a font.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::tess::Mesh2;
use ecad_model::Board;
use ecad_model::board::BoardText;
use ecad_model::geometry::{Contour, Point, Text, TextMetrics, TextStyle, mm};
use ecad_model::layer::{Layer, Side};
use ecad_raster::{Image, PictureSpec, render_board};

const INNER: Layer = Layer::Copper(1);

fn board(text: Option<BoardText>) -> Board {
    Board {
        copper_layer_count: 4,
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(40.0, 20.0))],
        negative_planes: vec![INNER],
        texts: text.into_iter().collect(),
        ..Board::default()
    }
}

fn picture(board: &Board) -> Image {
    let spec = PictureSpec {
        max_px: 880,
        ..PictureSpec::default()
    };
    render_board(board, Side::Top, Some(&[INNER]), &spec).unwrap()
}

/// The copper in square millimetres: that of the picture, and that of the drawing.
fn copper(board: &Board) -> [f64; 2] {
    let image = picture(board);
    let bare = picture(&Board {
        negative_planes: Vec::new(),
        texts: Vec::new(),
        ..board.clone()
    });
    // A place of the board below the text, where there is copper, and the same without it.
    let [width, height] = [image.width, image.height].map(|n| n as usize);
    let at = (height - 60) * width + width / 2;
    let pixels = image.rgba.as_chunks::<4>().0;
    let bare = bare.rgba.as_chunks::<4>().0;
    let way = |k: usize| f64::from(pixels[at][k]) - f64::from(bare[at][k]);
    let k = (0..3)
        .max_by(|a, b| way(*a).abs().total_cmp(&way(*b).abs()))
        .unwrap();
    let share = |(p, bare): (&[u8; 4], &[u8; 4])| (f64::from(p[k]) - f64::from(bare[k])) / way(k);
    let scale = f64::from(image.width) / 44.0;
    let seen = pixels.iter().zip(bare).map(share).sum::<f64>() / (scale * scale);

    let drawing = board_drawing(board, &BoardOptions::default());
    let mesh = Mesh2::board_layer(drawing.layer_of(INNER).unwrap());
    let area = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
        ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
    };
    [seen, mesh.indices.as_chunks::<3>().0.iter().map(area).sum()]
}

#[test]
fn a_picture_cuts_text_out_of_a_plane_as_the_drawing_does() {
    let [whole, drawn] = copper(&board(None));
    assert!(
        (drawn - 800.0).abs() < 1e-3 && (whole - 800.0).abs() < 8.0,
        "{whole} {drawn}"
    );
    for font in [None, Some("Arial"), Some("Times New Roman")] {
        for metrics in [TextMetrics::KiCad, TextMetrics::Altium] {
            for knockout in [false, true] {
                let style = TextStyle {
                    height: mm(4.0),
                    font: font.map(str::to_owned),
                    metrics,
                    ..TextStyle::default()
                };
                let text = Text {
                    style,
                    ..Text::new("HELLO", Point::from_mm(20.0, 12.0))
                };
                let text = BoardText {
                    knockout,
                    ..BoardText::new(INNER, text)
                };
                let [seen, left] = copper(&board(Some(text)));
                let [seen, taken] = [whole - seen, drawn - left];
                let what = format!("{font:?} {metrics:?} {knockout}: {seen} {taken}");
                assert!(taken > 10.0, "{what}");
                assert!((seen - taken).abs() < 0.05 * taken, "{what}");
            }
        }
    }
}
