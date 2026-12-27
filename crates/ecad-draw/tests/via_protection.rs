//! The colour of a hole says what closes it and whether it is plated (PV-DRAW-2.13).

use ecad_draw::Rgba;
use ecad_draw::board::{BoardOptions, board_drawing, hole_color};
use ecad_model::board::{Board, Drill, Hole, Ipc4761, Pad, PadKind, Via, ViaMask, ViaProtection};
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
        component: None,
        id: None,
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
        component: None,
        id: None,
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

/// WCAG contrast of two opaque colours.
fn contrast(a: Rgba, b: Rgba) -> f64 {
    let luminance = |c: Rgba| {
        let linear = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let [r, g, b, _] = c.0;
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn open_holes_without_plating_stand_out_from_the_board() {
    let drill = |plated| Drill {
        diameter: mm(0.65),
        plated,
        ..Drill::default()
    };
    let pad = |kind, plated| Pad {
        kind,
        drill: Some(drill(plated)),
        ..Pad::default()
    };
    let hole = |plated, protection| Hole {
        position: Point::ZERO,
        drill: drill(plated),
        span: None,
        protection,
        component: None,
        id: None,
    };
    let filled = ViaProtection::from_ipc4761(Ipc4761::V, Side::Top);
    let mut board = Board::default();
    board.pads.push(pad(PadKind::ThroughHole, true));
    board.pads.push(pad(PadKind::NonPlated, false));
    board.pads.push(pad(PadKind::ThroughHole, false));
    board.holes.push(hole(true, ViaProtection::default()));
    board.holes.push(hole(false, ViaProtection::default()));
    board.holes.push(hole(false, filled));

    let options = BoardOptions::default();
    let drawing = board_drawing(&board, &options);
    let colors: Vec<_> = drawing
        .layer("holes")
        .unwrap()
        .items
        .iter()
        .map(|item| item.color)
        .collect();
    let bright = colors[1].unwrap();
    assert_eq!(
        colors,
        [
            None,
            Some(bright),
            Some(bright),
            None,
            Some(bright),
            hole_color(&filled)
        ]
    );
    for behind in [options.colors.background, options.colors.substrate] {
        assert!(contrast(bright, behind) > 4.5, "{behind:?}");
    }
}
