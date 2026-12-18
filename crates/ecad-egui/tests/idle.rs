//! DR-3: an idle view stops asking for repaints, with or without the bundled fonts.

mod fixture;

use ecad_egui::{DrawingView, Highlight};
use fixture::arc;

#[test]
fn an_idle_view_stops_requesting_repaints() {
    let ctx = egui::Context::default();
    let mut view = DrawingView::new(arc(fixture::kicad_sheet()));
    let mut delays = Vec::new();
    for _ in 0..5 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            view.show(ui, &Highlight::default(), &[]);
        });
        out.textures_delta.clear();
        delays.push(out.viewport_output.values().next().unwrap().repaint_delay);
    }
    // Installing the fonts may take a pass or two; after that the view is idle.
    assert!(
        delays[2..].iter().all(|d| *d == std::time::Duration::MAX),
        "idle frames keep requesting repaints: {delays:?}"
    );
}
