//! The list of places without a value.

use ecad_field::Validity;
use egui::{Sense, Ui, vec2};

use super::LayerGaps;
use super::legend::Sign;
use crate::assembly::LengthUnit;
use crate::scene3d::SceneWord;
use crate::words::{FieldWord, decimals, say};

/// Lists regions without a value: the sign of the reason, how many samples and where. Gives the one
/// clicked, by its place in the list, so that a host can look there. Places are written in `unit`.
pub fn gap_list(ui: &mut Ui, gaps: &LayerGaps, unit: LengthUnit) -> Option<usize> {
    let mut clicked = None;
    if gaps.regions.is_empty() {
        ui.label(say(ui.ctx(), FieldWord::NoGap));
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
                let digits = decimals(unit, 2);
                let place = gap
                    .region
                    .at
                    .map(|mm| format!("{:.digits$}", unit.from_mm(mm)));
                let rest = FieldWord::Gap {
                    samples: gap.region.samples,
                    on: &gap.on,
                    at: &format!("{} {}", place.join(", "), unit.symbol()),
                };
                let why = say(ui.ctx(), SceneWord::NoValue(gap.region.why));
                let text = format!("{why}, {}", say(ui.ctx(), rest));
                if ui.link(text).clicked() {
                    clicked = Some(i);
                }
            });
        });
    }
    if gaps.left_out > 0 {
        ui.label(say(ui.ctx(), FieldWord::SmallerGaps(gaps.left_out)));
    }
    clicked
}
