//! The colour of a hole says what closes it (PV-DRAW-2.13).

use ecad_draw::Rgba;
use ecad_draw::board::{BoardOptions, board_drawing, hole_color};
use ecad_model::board::{Board, Drill, Hole, Ipc4761, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Point, mm};
use ecad_model::layer::{LayerSpan, Side};

fn colors(protection: ViaProtection) -> Vec<Option<Rgba>> {
    let mut board = Board::default();
    board.vias.push(Via {
        position: Point::ZERO,
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection,
    });
    board.holes.push(Hole {
        position: Point::from_mm(2.0, 0.0),
        drill: Drill {
            diameter: mm(0.3),
            plated: true,
            ..Drill::default()
        },
        span: None,
        protection,
    });
    let drawing = board_drawing(&board, &BoardOptions::default());
    let holes = drawing.layer("holes").unwrap();
    holes.items.iter().map(|item| item.color).collect()
}

#[test]
fn closed_holes_differ_from_open_ones_and_from_each_other() {
    let of = |kind| ViaProtection::from_ipc4761(kind, Side::Top);
    // Open, and mask only: the colour of the layer.
    for open in [Ipc4761::Ib, Ipc4761::IIb].map(of) {
        assert_eq!(colors(open), [None, None]);
    }
    let mut seen = Vec::new();
    for closed in [Ipc4761::IIIa, Ipc4761::V, Ipc4761::VII].map(of) {
        let color = hole_color(&closed);
        assert!(color.is_some(), "{closed:?}");
        assert!(!seen.contains(&color), "{closed:?}");
        assert_eq!(colors(closed), [color, color]);
        seen.push(color);
    }
}
