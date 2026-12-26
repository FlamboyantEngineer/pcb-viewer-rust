//! A text on a dark plate over a picture.

use std::sync::Arc;

use egui::{Align2, Color32, FontId, Galley, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, vec2};

/// The plate around the text.
const AROUND: Vec2 = vec2(5.0, 3.0);
/// Between two plates.
const GAP: f32 = 2.0;

/// A text laid out with its place. It lies within the picture as far as it fits.
pub(crate) struct Plate {
    text: Arc<Galley>,
    ink: Color32,
    edge: Stroke,
    pub rect: Rect,
}

impl Plate {
    /// A plate whose `anchor` is at `at`, or as near as the picture allows.
    pub fn new(
        painter: &Painter,
        (text, size): (String, f32),
        ink: Color32,
        anchor: Align2,
        at: Pos2,
    ) -> Self {
        let text = painter.layout_no_wrap(text, FontId::proportional(size), ink);
        let rect = anchor.anchor_size(at, text.size() + 2.0 * AROUND);
        let mut plate = Self {
            text,
            ink,
            edge: Stroke::NONE,
            rect,
        };
        plate.rect = plate.within(painter.clip_rect());
        plate
    }

    /// With a line around it.
    pub fn edged(self, color: Color32) -> Self {
        Self {
            edge: Stroke::new(1.0, color),
            ..self
        }
    }

    fn within(&self, picture: Rect) -> Rect {
        let room = (picture.size() - self.rect.size()).max(Vec2::ZERO);
        let corner = self.rect.min.clamp(picture.min, picture.min + room);
        Rect::from_min_size(corner, self.rect.size())
    }

    /// Moves it above the plates that are there already where it would lie on one, or below them where
    /// the picture has no room above.
    pub fn clear_of(&mut self, taken: &[Rect], picture: Rect) {
        for is_up in [true, false] {
            let mut rect = self.rect;
            while let Some(other) = taken.iter().find(|r| r.intersects(rect)) {
                let by = if is_up {
                    other.top() - GAP - rect.bottom()
                } else {
                    other.bottom() + GAP - rect.top()
                };
                rect = rect.translate(vec2(0.0, by));
            }
            if rect.top() >= picture.top() && rect.bottom() <= picture.bottom() {
                self.rect = rect;
                return;
            }
        }
    }

    pub fn paint(self, painter: &Painter) {
        let ground = Color32::from_black_alpha(190);
        painter.rect(self.rect, 3.0, ground, self.edge, StrokeKind::Inside);
        painter.galley(self.rect.min + AROUND, self.text, self.ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, LayerId, pos2};

    #[test]
    fn plates_stay_in_the_picture_and_off_each_other() {
        let picture = Rect::from_min_size(pos2(100.0, 50.0), vec2(200.0, 120.0));
        let ctx = Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = Painter::new(ui.ctx().clone(), LayerId::background(), picture);
            let plate = |at: Pos2| {
                let text = ("12.5 mm".to_owned(), 13.0);
                Plate::new(&painter, text, Color32::WHITE, Align2::LEFT_BOTTOM, at)
            };
            assert_eq!(
                plate(pos2(150.0, 100.0)).rect.left_bottom(),
                pos2(150.0, 100.0)
            );
            let mut taken = Vec::new();
            for at in [pos2(290.0, 55.0), pos2(290.0, 55.0), pos2(99.0, 190.0)] {
                let mut next = plate(at);
                next.clear_of(&taken, picture);
                assert!(picture.contains_rect(next.rect), "{:?}", next.rect);
                assert!(taken.iter().all(|r: &Rect| !r.intersects(next.rect)));
                taken.push(next.rect);
            }
        });
        output.textures_delta.clear();
    }
}
