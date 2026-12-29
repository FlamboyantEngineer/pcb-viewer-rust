//! A board with a slot between two nets, and the ways between them in both views.

use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::{DrawingView, Route, Scene3dData, Scene3dView};
use ecad_model::Board;
use ecad_model::board::{Net, Pad, PadKind, PadShape, Track};
use ecad_model::geometry::{Contour, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};
use egui::Color32;
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::spacing::{SpacingFinder, SpacingOptions};

const CLEARANCE: Color32 = Color32::from_rgb(70, 200, 255);
const CREEPAGE: Color32 = Color32::from_rgb(255, 150, 40);

/// Two nets on the top with a slot between them.
fn board() -> Board {
    let at = Point::from_mm;
    let mut board = Board::new(2);
    board.outlines = vec![Contour::rect(Point::ZERO, at(36.0, 22.0))];
    board.nets = ["L", "N"].map(Net::new).into();
    board.cutouts = vec![Contour::rect(at(17.2, 5.0), at(18.8, 22.0))];
    for (net, x, end) in [(0, 6.0, 14.5), (1, 30.0, 21.5)] {
        for y in [6.0, 16.0] {
            board.pads.push(Pad {
                position: at(x, y),
                kind: PadKind::Smd,
                shape: PadShape::RoundRect {
                    corner_radius: mm(0.6),
                },
                size: Size::new(mm(5.0), mm(4.0)),
                copper: Some(LayerSpan {
                    from: Layer::TOP_COPPER,
                    to: Layer::TOP_COPPER,
                }),
                mask: [true, false],
                net: Some(net),
                ..Pad::default()
            });
        }
        for (start, end) in [
            (at(x, 6.0), at(x, 16.0)),
            (at(x, 16.0), at(end, 16.0)),
            (at(end, 16.0), at(end, 11.0)),
        ] {
            board.tracks.push(Track {
                net: Some(net),
                ..Track::new(Layer::TOP_COPPER, mm(2.0), Shape::Line { start, end })
            });
        }
    }
    board
}

/// The board in both views, with its shortest clearance and creepage.
pub fn views() -> Option<(DrawingView, Scene3dView)> {
    let board = board();
    let spacing = SpacingFinder::new(&board, &SpacingOptions::default()).between(0, 1)?;
    let ways = [
        ("Creepage", spacing.creepage, CREEPAGE),
        ("Clearance", spacing.clearance, CLEARANCE),
    ];
    let routes: Vec<Route> = (ways.into_iter())
        .filter_map(|(name, way, color)| {
            let way = way?;
            Some(Route::new(&way, color).labelled(format!("{name} {:.2} mm", way.length)))
        })
        .collect();
    let mut flat = DrawingView::new(Arc::new(board_drawing(&board, &BoardOptions::default())));
    flat.routes.clone_from(&routes);
    let scene = Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels);
    let mut solid = Scene3dView::new(Arc::new(scene));
    solid.camera.yaw = -62.0;
    solid.camera.pitch = 48.0;
    solid.routes = routes;
    Some((flat, solid))
}
