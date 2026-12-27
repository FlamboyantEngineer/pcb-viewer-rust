//! Round 5 model fields in drawings: line endings (D5-9, S5-7), image rotation and opacity
//! (S5-7) and translucent fills (AS5-6).

use ecad_draw::Prim;
use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_model::Board;
use ecad_model::board::Graphic;
use ecad_model::geometry::{Dash, LineEnding, LineEndingStyle, Point, Shape, Stroke, mm};
use ecad_model::layer::{Layer, Side};
use ecad_model::schematic::{SchGraphic, SchImage, Sheet};

fn arrowed(dash: Dash) -> Stroke {
    Stroke {
        width: mm(0.2),
        dash,
        end_ending: Some(LineEnding::new(LineEndingStyle::Arrow)),
        ..Stroke::default()
    }
}

fn line() -> Shape {
    Shape::Line {
        start: Point::from_mm(0.0, 0.0),
        end: Point::from_mm(10.0, 0.0),
    }
}

fn reaches(points: &[[f32; 2]]) -> f32 {
    points.iter().map(|p| p[0]).fold(f32::MIN, f32::max)
}

#[test]
fn board_graphics_draw_their_arrowheads() {
    let mut b = Board::default();
    b.graphics.push(Graphic {
        layer: Layer::Silkscreen(Side::Top),
        shape: line(),
        stroke: arrowed(Dash::Solid),
        filled: false,
        component: None,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    });
    let d = board_drawing(&b, &BoardOptions::default());
    let items: Vec<&Prim> = d
        .layers
        .iter()
        .flat_map(|l| &l.items)
        .map(|i| &i.prim)
        .collect();
    let body = items
        .iter()
        .find_map(|p| match p {
            Prim::Stroke { points, .. } => Some(reaches(points)),
            _ => None,
        })
        .unwrap();
    assert!((body - 9.0).abs() < 1e-4, "{body}");
    assert!(
        items
            .iter()
            .any(|p| matches!(p, Prim::Fill { rings } if (reaches(&rings[0]) - 10.0).abs() < 1e-4))
    );
}

#[test]
fn dashed_sheet_lines_keep_a_solid_arrowhead() {
    let mut sheet = Sheet::default();
    sheet.graphics.push(SchGraphic {
        shape: line(),
        stroke: arrowed(Dash::Dash),
        fill: ecad_model::geometry::Fill::None,
    });
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let prims: Vec<&Prim> = d.layers[0].items.iter().map(|i| &i.prim).collect();
    let dashes = prims
        .iter()
        .filter(|p| matches!(p, Prim::Stroke { .. }))
        .count();
    assert!(dashes > 1, "the body is dashed: {prims:?}");
    let longest = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Stroke { points, .. } => Some(reaches(points)),
            _ => None,
        })
        .fold(f32::MIN, f32::max);
    assert!(longest <= 9.0 + 1e-4, "{longest}");
    assert_eq!(
        prims
            .iter()
            .filter(|p| matches!(p, Prim::Fill { .. }))
            .count(),
        1
    );
}

#[test]
fn sheet_and_symbols_share_picture_data_but_keep_each_placement() {
    use ecad_model::schematic::SchSymbol;
    let picture = SchImage {
        min: Point::ZERO,
        max: Point::from_mm(4.0, 2.0),
        mime: "image/png".into(),
        data: vec![1, 2, 3],
        ..SchImage::default()
    };
    let mut sheet = Sheet::default();
    sheet.images.push(picture.clone());
    sheet.symbols.push(SchSymbol {
        images: vec![
            SchImage {
                rotation: 30.0,
                opacity: 0.5,
                ..picture.clone()
            },
            SchImage {
                data: vec![3, 2, 1],
                ..picture.clone()
            },
            SchImage {
                mime: "image/bmp".into(),
                ..picture
            },
        ],
        ..SchSymbol::default()
    });
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    assert_eq!(d.images.len(), 3);
    let placements: Vec<_> = d.layers[0]
        .items
        .iter()
        .filter_map(|it| match it.prim {
            Prim::Image {
                image,
                rotation,
                opacity,
                ..
            } => Some((image, rotation, opacity)),
            _ => None,
        })
        .collect();
    assert_eq!(
        placements,
        [(0, 0.0, 1.0), (0, 30.0, 0.5), (1, 0.0, 1.0), (2, 0.0, 1.0)]
    );
}

#[test]
fn sheet_images_keep_rotation_and_opacity() {
    let mut sheet = Sheet::default();
    sheet.images.push(SchImage {
        min: Point::from_mm(-2.0, -1.0),
        max: Point::from_mm(2.0, 1.0),
        mime: "image/png".into(),
        rotation: 90.0,
        opacity: 0.25,
        ..SchImage::default()
    });
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let item = d.layers[0]
        .items
        .iter()
        .find(|i| matches!(i.prim, Prim::Image { .. }))
        .unwrap();
    let Prim::Image {
        rotation, opacity, ..
    } = item.prim
    else {
        unreachable!()
    };
    assert!((rotation - 90.0).abs() < 1e-6 && (opacity - 0.25).abs() < 1e-6);
    // The bounds cover the turned picture: 2 mm wide, 4 mm tall.
    let b = item.bounds();
    assert!((b.max[0] - b.min[0] - 2.0).abs() < 1e-4, "{b:?}");
    assert!((b.max[1] - b.min[1] - 4.0).abs() < 1e-4, "{b:?}");
}

/// AS5-6: a fill colour's alpha (Altium `TRANSPARENT`, read as alpha 128) reaches the drawing.
#[test]
fn translucent_fills_keep_their_alpha() {
    use ecad_model::geometry::{Color, Fill};
    let mut sheet = Sheet::default();
    sheet.graphics.push(SchGraphic {
        shape: Shape::Rect {
            min: Point::from_mm(0.0, 0.0),
            max: Point::from_mm(5.0, 5.0),
            corner_radius: 0,
        },
        stroke: Stroke::default(),
        fill: Fill::Color(Color::rgba(200, 10, 10, 128)),
    });
    let d = sheet_drawing(&sheet, &SheetTheme::altium());
    let fill = d.layers[0]
        .items
        .iter()
        .find(|i| matches!(i.prim, Prim::Fill { .. }))
        .unwrap();
    assert_eq!(fill.color.map(|c| c.0[3]), Some(128));
}
