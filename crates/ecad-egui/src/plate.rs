//! A text on a dark plate over a picture.

use std::sync::Arc;

use egui::{Align2, Color32, FontId, Galley, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, vec2};

/// The plate around the text, and the radius of its corners.
const SMALL: (Vec2, f32) = (vec2(5.0, 3.0), 3.0);
const LARGE: (Vec2, f32) = (vec2(6.0, 4.0), 4.0);
/// Between two plates.
const GAP: f32 = 2.0;

/// A text laid out with its place. It lies within the picture as far as it fits.
pub(crate) struct Plate {
    text: Arc<Galley>,
    ink: Color32,
    ground: Color32,
    edge: Stroke,
    around: (Vec2, f32),
    pub rect: Rect,
}

impl Plate {
    /// A plate whose `anchor` is at `at`, or as near as the picture allows. The colours are those of the
    /// text and of the plate.
    pub fn new(
        painter: &Painter,
        text: (String, f32),
        colors: [Color32; 2],
        anchor: Align2,
        at: Pos2,
    ) -> Self {
        Self::with_room(painter, text, colors, (anchor, at), SMALL)
    }

    /// The same with more room around the text, for one that stands alone.
    pub fn large(
        painter: &Painter,
        text: (String, f32),
        colors: [Color32; 2],
        anchor: Align2,
        at: Pos2,
    ) -> Self {
        Self::with_room(painter, text, colors, (anchor, at), LARGE)
    }

    fn with_room(
        painter: &Painter,
        (text, size): (String, f32),
        [ink, ground]: [Color32; 2],
        (anchor, at): (Align2, Pos2),
        around: (Vec2, f32),
    ) -> Self {
        let text = painter.layout_no_wrap(text, FontId::proportional(size), ink);
        let rect = anchor.anchor_size(at, text.size() + 2.0 * around.0);
        let mut plate = Self {
            text,
            ink,
            ground,
            edge: Stroke::NONE,
            around,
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

    /// Moves it above the plates `taken` where it would lie on one, or below them where the picture has
    /// no room above, and adds its place to them.
    pub fn clear_of(mut self, taken: &mut Vec<Rect>, picture: Rect) -> Self {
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
                break;
            }
        }
        taken.push(self.rect);
        self
    }

    pub fn paint(self, painter: &Painter) {
        let (room, corner) = self.around;
        painter.rect(
            self.rect,
            corner,
            self.ground,
            self.edge,
            StrokeKind::Inside,
        );
        painter.galley(self.rect.min + room, self.text, self.ink);
    }
}

/// The texts beside lines. They are drawn after the last line, which would strike through them.
#[derive(Default)]
pub(crate) struct Labels {
    plates: Vec<Plate>,
    /// Where they are.
    taken: Vec<Rect>,
}

impl Labels {
    /// Adds a plate, moved clear of those before it.
    pub fn add(&mut self, painter: &Painter, plate: Plate) {
        let plate = plate.clear_of(&mut self.taken, painter.clip_rect());
        self.plates.push(plate);
    }

    pub fn paint(self, painter: &Painter) {
        for plate in self.plates {
            plate.paint(painter);
        }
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
                let colors = [Color32::WHITE, Color32::BLACK];
                Plate::new(&painter, text, colors, Align2::LEFT_BOTTOM, at)
            };
            assert_eq!(
                plate(pos2(150.0, 100.0)).rect.left_bottom(),
                pos2(150.0, 100.0)
            );
            let mut taken = Vec::new();
            for at in [pos2(290.0, 55.0), pos2(290.0, 55.0), pos2(99.0, 190.0)] {
                let before = taken.clone();
                let next = plate(at).clear_of(&mut taken, picture);
                assert!(picture.contains_rect(next.rect), "{:?}", next.rect);
                assert!(before.iter().all(|r: &Rect| !r.intersects(next.rect)));
                assert_eq!(taken.last(), Some(&next.rect));
            }
        });
        output.textures_delta.clear();
    }
}
