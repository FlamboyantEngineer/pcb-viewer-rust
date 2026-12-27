//! Boards in the colours of the host.

use ecad_draw::board::{
    BoardColors, BoardOptions, HOLES_KEY, PAD_LABELS_KEY, PadLabels, board_drawing, layer_color,
};
use ecad_draw::{Drawing, Owner, Rgba};
use ecad_model::Board;
use ecad_model::board::{Drill, Hole, Pad, PadShape, StackRegion, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Color, Contour, Point, Polygon, Size, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side};

const BLACK: Rgba = Rgba::hex(0);
const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn board() -> Board {
    let outline = Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0));
    let mut board = Board {
        outlines: vec![outline.clone()],
        copper_layer_count: 2,
        ..Board::default()
    };
    board.stack_regions.push(StackRegion {
        polygon: Polygon {
            outline,
            holes: Vec::new(),
        },
        is_flex: true,
        name: "Tail".into(),
        stack_name: String::new(),
        layers: Vec::new(),
        materials: Vec::new(),
        top: 0,
        bottom: 0,
    });
    board.layers.push(LayerInfo {
        layer: BOTTOM,
        color: Some(Color {
            r: 1,
            g: 2,
            b: 3,
            a: 255,
        }),
        name: "Back".into(),
        function: None,
    });
    board.pads.push(Pad {
        number: "1".into(),
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(2.0)),
        position: Point::from_mm(5.0, 5.0),
        copper: Some(LayerSpan::THROUGH),
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    board.vias.push(Via {
        position: Point::from_mm(10.0, 5.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection {
            filled: true,
            ..ViaProtection::default()
        },
        component: None,
        id: None,
    });
    board.holes.push(Hole {
        position: Point::from_mm(15.0, 5.0),
        drill: Drill {
            diameter: mm(3.0),
            ..Drill::default()
        },
        ..Hole::default()
    });
    board
}

fn options(side: Side, colors: BoardColors) -> BoardOptions {
    BoardOptions {
        side,
        colors,
        pad_labels: PadLabels::Numbers,
        ..BoardOptions::default()
    }
}

fn color(d: &Drawing, layer: Layer) -> Rgba {
    d.layer_of(layer).unwrap().color
}

/// PV-DRAW-2.17: every colour is one of the options, and a turned drawing has the colours of the
/// options it is turned with, as a new drawing would.
#[test]
fn a_board_keeps_the_colours_of_the_host_when_it_is_turned() {
    let board = board();
    let host = BoardColors {
        background: Rgba::hex(0xff_ffff),
        substrate: Rgba::hex(0xee_eeee),
        flex: Rgba::hex(0xdd_dddd),
        layers: [(TOP, BLACK), (BOTTOM, Rgba::hex(0x44_4444))].into(),
        rear_copper_alpha: 255,
        hole: Rgba::hex(1),
        hole_unplated: Rgba::hex(2),
        hole_filled: Rgba::hex(3),
        label: Rgba::hex(4),
        label_rim: Rgba::hex(5),
        ..BoardColors::kicad()
    };
    let [top, bottom] =
        [Side::Top, Side::Bottom].map(|side| board_drawing(&board, &options(side, host.clone())));
    assert_eq!(color(&top, TOP), BLACK);
    assert_eq!(color(&top, BOTTOM), Rgba::hex(0x44_4444));
    assert_eq!(top.background, host.background);
    assert_eq!(top.substrate.as_ref().unwrap().1, host.substrate);
    assert_eq!(top.substrate_regions[0].1, host.flex);
    let holes = top.layer(HOLES_KEY).unwrap();
    assert_eq!(holes.color, host.hole);
    let own: Vec<_> = holes.items.iter().map(|i| (i.owner, i.color)).collect();
    let expected = [
        (Some(Owner::Pad(0)), None),
        (Some(Owner::Via(0)), Some(host.hole_filled)),
        (Some(Owner::Hole(0)), Some(host.hole_unplated)),
    ];
    assert_eq!(own, expected);
    let labels = top.layer(PAD_LABELS_KEY).unwrap();
    assert_eq!(labels.color, host.label);
    assert_eq!(labels.items[0].color, Some(host.label_rim));
    let turned = |d: &Drawing, side, colors: &BoardColors| {
        d.clone().seen_from(&board, &options(side, colors.clone()))
    };
    assert_eq!(turned(&top, Side::Bottom, &host), bottom);
    assert_eq!(turned(&bottom, Side::Top, &host), top);
    let kicad = BoardColors::kicad();
    let plain = board_drawing(&board, &options(Side::Top, kicad.clone()));
    assert_eq!(turned(&bottom, Side::Top, &kicad), plain);
}

/// PV-DRAW-2.7: a colour of the file comes after one of the options and before the palette, and
/// can be switched off.
#[test]
fn a_colour_of_the_file_can_be_ignored() {
    let board = board();
    let bottom = |colors| {
        color(
            &board_drawing(&board, &options(Side::Bottom, colors)),
            BOTTOM,
        )
    };
    assert_eq!(bottom(BoardColors::kicad()), Rgba([1, 2, 3, 255]));
    let palette = BoardColors {
        source_layers: false,
        ..BoardColors::kicad()
    };
    assert_eq!(bottom(palette), layer_color(BOTTOM));
}
