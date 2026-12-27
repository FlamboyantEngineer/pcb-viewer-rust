//! The list of places without a value.

use ecad_field::Validity;
use egui::{Sense, Ui, vec2};

use super::LayerGaps;
use super::legend::Sign;
use super::pins::reason;

/// Lists regions without a value: the sign of the reason, how many samples and where. Gives the one
/// clicked, by its place in the list, so that a host can look there.
pub fn gap_list(ui: &mut Ui, gaps: &LayerGaps) -> Option<usize> {
    let mut clicked = None;
    if gaps.regions.is_empty() {
        ui.label("Every sample has a value.");
    }
    for (i, gap) in gaps.regions.iter().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 12.0), Sense::hover());
                let sign = match gap.region.why {
                    Validity::Masked => Sign::Masked,
                    Validity::NotFinite => Sign::NotFinite,
                    Validity::Missing | Validity::Valid => Sign::Missing,
                };
                sign.paint(&ui.painter().with_clip_rect(rect), rect);
                let [x, y, z] = gap.region.at;
                let text = format!(
                    "{}, {} samples on {} at {x:.2}, {y:.2}, {z:.2} mm",
                    reason(gap.region.why),
                    gap.region.samples,
                    gap.on,
                );
                if ui.link(text).clicked() {
                    clicked = Some(i);
                }
            });
        });
    }
    if gaps.left_out > 0 {
        ui.label(format!("and {} smaller ones", gaps.left_out));
    }
    clicked
}
