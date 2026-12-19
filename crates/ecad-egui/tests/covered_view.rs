//! D4-9: a window over the view takes the zoom and the hover; the view behind it does not.

mod fixture;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::{DrawingView, Highlight};
use fixture::{Harness, arc, board};

#[test]
fn a_window_over_the_view_keeps_the_zoom_and_hover() {
    let mut h = Harness::new();
    let mut view = DrawingView::new(arc(board_drawing(&board(4, 3), &BoardOptions::default())));
    let none = Highlight::default();
    let frame = |h: &mut Harness, view: &mut DrawingView| {
        let mut ev = None;
        h.frame_only(|ui| {
            ev = Some(view.show(ui, &none, &[]));
            egui::Window::new("over the view")
                .fixed_pos((300.0, 200.0))
                .show(ui.ctx(), |ui| ui.label("covering the view"));
        });
        ev.unwrap()
    };
    for _ in 0..3 {
        frame(&mut h, &mut view);
    }
    let fitted = view.zoom_factor();
    // Inside the window.
    h.hover(330.0, 230.0);
    frame(&mut h, &mut view);
    assert!(
        h.ctx
            .layer_id_at(egui::pos2(330.0, 230.0))
            .is_some_and(|l| l.order != egui::Order::Background),
        "the window covers the pointer"
    );
    h.zoom(2.0);
    let ev = frame(&mut h, &mut view);
    assert_eq!(
        view.zoom_factor().to_bits(),
        fitted.to_bits(),
        "zoomed through the window"
    );
    assert!(ev.pointer.is_none() && ev.hovered.is_none(), "{ev:?}");
    // Beside it the view zooms.
    h.hover(100.0, 100.0);
    frame(&mut h, &mut view);
    h.zoom(2.0);
    frame(&mut h, &mut view);
    assert!(view.zoom_factor() > fitted * 1.5, "{}", view.zoom_factor());
}
