//! The controls that move a section.

use ecad_field::geometry::V3;
use egui::{ComboBox, DragValue, Ui};

use super::{Facing, SectionPlane, layer_heights};
use crate::assembly::LengthUnit;
use crate::scene3d::Scene3dData;
use crate::words::{SectionWord as Word, decimals, say};

/// Controls for a section of `scene`: which way it lies, its place, the layers it can snap to, the
/// side it is seen from and the way back. Lengths are written and read in `unit`, which for a section of a
/// 3D view is its [`unit`](crate::Scene3dView::unit). Returns whether something changed.
pub fn section_controls(
    ui: &mut Ui,
    section: &mut SectionPlane,
    scene: &Scene3dData,
    unit: LengthUnit,
) -> bool {
    let before = *section;
    let ctx = ui.ctx().clone();
    let word = |word: Word<'_>| say(&ctx, word);
    // The lists of two rows in one place are apart.
    let row = ui.next_auto_id();
    ui.horizontal_wrapped(|ui| {
        let name = |facing: Facing| match facing {
            Facing::Xy => "XY".into(),
            Facing::Xz => "XZ".into(),
            Facing::Yz => "YZ".into(),
            Facing::Tilted { .. } => word(Word::Tilted),
        };
        let tilted = match section.facing {
            Facing::Xy | Facing::Xz | Facing::Yz => Facing::Tilted {
                tilt: 45.0,
                turn: 0.0,
            },
            facing @ Facing::Tilted { .. } => facing,
        };
        ComboBox::from_id_salt((row, "facing"))
            .selected_text(name(section.facing))
            .width(60.0)
            .show_ui(ui, |ui| {
                for facing in [Facing::Xy, Facing::Xz, Facing::Yz, tilted] {
                    ui.selectable_value(&mut section.facing, facing, name(facing));
                }
            });
        if let Facing::Tilted { tilt, turn } = &mut section.facing {
            for (value, range, hint) in [
                (tilt, 0.0..=180.0, Word::Tilt),
                (turn, -180.0..=180.0, Word::Turn),
            ] {
                let drag = DragValue::new(value).range(range).speed(0.5).suffix("°");
                ui.add(drag).on_hover_text(word(hint));
            }
        }
        let [low, high] = reach(scene, section.axis());
        let (axis, speed) = match section.facing {
            Facing::Xy => ("Z ", 0.005),
            Facing::Xz => ("Y ", 0.02),
            Facing::Yz => ("X ", 0.02),
            Facing::Tilted { .. } => ("", 0.02),
        };
        // A micrometre, or less than two.
        let decimals = decimals(unit, 3);
        let mut offset = unit.from_mm(section.offset);
        let drag = DragValue::new(&mut offset)
            .range(unit.from_mm(low)..=unit.from_mm(high))
            .clamp_existing_to_range(false)
            .speed(unit.from_mm(speed))
            .max_decimals(decimals)
            .prefix(axis)
            .suffix(format!(" {}", unit.symbol()));
        let drag = ui.add(drag);
        // Else it stays exactly where it is, whatever the unit rounds.
        if drag.changed() {
            section.offset = unit.to_mm(offset);
        }
        drag.on_hover_text(word(Word::AboutPlace));
        let heights = if section.facing == Facing::Xy {
            layer_heights(scene)
        } else {
            Vec::new()
        };
        if !heights.is_empty() {
            ui.menu_button(word(Word::Layer), |ui| {
                for height in heights {
                    let z = unit.from_mm(height.z);
                    let name = word(Word::Height(&height));
                    let text = format!("{name}  {z:.decimals$} {}", unit.symbol());
                    if ui.button(text).clicked() {
                        section.offset = height.z;
                    }
                }
            });
        }
        if ui
            .button(word(Word::Flip))
            .on_hover_text(word(Word::AboutFlip))
            .clicked()
        {
            section.reversed = !section.reversed;
        }
        if ui.button(word(Word::Reset)).clicked() {
            section.reset();
        }
    });
    *section != before
}

/// From where to where a scene reaches along an axis, with a little room.
fn reach(scene: &Scene3dData, axis: V3) -> [f64; 2] {
    let (low, high) = scene.bounds;
    if low[0] > high[0] {
        return [-1e3, 1e3];
    }
    let end = |far: bool| {
        (0..3).fold(0.0, |sum, k| {
            let v = if (axis[k] > 0.0) == far {
                high[k]
            } else {
                low[k]
            };
            sum + axis[k] * f64::from(v)
        })
    };
    let (from, to) = (end(false), end(true));
    let more = (to - from) * 0.1 + 0.1;
    [from - more, to + more]
}
