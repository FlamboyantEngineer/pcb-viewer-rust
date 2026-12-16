//! A 2D camera: world millimetres (Y up) to screen points.

use ecad_draw::{Bounds, Pt};
use egui::{Pos2, Rect, Vec2, pos2};

/// Pan and zoom of a 2D view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera2d {
    /// World point at the centre of the view.
    pub center: Pt,
    /// Screen points per millimetre.
    pub scale: f32,
    /// Mirror left to right (bottom view).
    pub mirrored: bool,
}

impl Default for Camera2d {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0],
            scale: 4.0,
            mirrored: false,
        }
    }
}

impl Camera2d {
    /// Screen position of a world point inside `rect`.
    pub fn to_screen(&self, rect: Rect, p: Pt) -> Pos2 {
        let dx = (p[0] - self.center[0]) * self.scale;
        let dy = (p[1] - self.center[1]) * self.scale;
        let c = rect.center();
        pos2(c.x + if self.mirrored { -dx } else { dx }, c.y - dy)
    }

    /// World point under a screen position inside `rect`.
    pub fn to_world(&self, rect: Rect, s: Pos2) -> Pt {
        let c = rect.center();
        let dx = (s.x - c.x) / self.scale;
        let dy = (c.y - s.y) / self.scale;
        [
            self.center[0] + if self.mirrored { -dx } else { dx },
            self.center[1] + dy,
        ]
    }

    /// Frames `b` in `rect` with a small border.
    pub fn fit(&mut self, rect: Rect, b: &Bounds) {
        if b.is_empty() {
            return;
        }
        let s = b.size();
        let sx = rect.width() / s[0].max(1e-3);
        let sy = rect.height() / s[1].max(1e-3);
        self.scale = (sx.min(sy) * 0.94).clamp(1e-3, 1e6);
        self.center = b.center();
    }

    /// Zooms by `factor` keeping the world point under `anchor` fixed.
    pub fn zoom_at(&mut self, rect: Rect, anchor: Pos2, factor: f32) {
        let before = self.to_world(rect, anchor);
        self.scale = (self.scale * factor).clamp(0.05, 50_000.0);
        let after = self.to_world(rect, anchor);
        self.center[0] += before[0] - after[0];
        self.center[1] += before[1] - after[1];
    }

    /// Pans by a screen delta.
    pub fn pan(&mut self, delta: Vec2) {
        let dx = delta.x / self.scale;
        self.center[0] -= if self.mirrored { -dx } else { dx };
        self.center[1] += delta.y / self.scale;
    }

    /// World rectangle visible in `rect`.
    pub fn visible(&self, rect: Rect) -> Bounds {
        let mut b = Bounds::EMPTY;
        b.include(self.to_world(rect, rect.min));
        b.include(self.to_world(rect, rect.max));
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_mirror() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), egui::vec2(400.0, 300.0));
        for mirrored in [false, true] {
            let cam = Camera2d {
                center: [5.0, -3.0],
                scale: 7.0,
                mirrored,
            };
            let w = [12.5, 4.0];
            let s = cam.to_screen(rect, w);
            let back = cam.to_world(rect, s);
            assert!((back[0] - w[0]).abs() < 1e-4 && (back[1] - w[1]).abs() < 1e-4);
        }
        let cam = Camera2d {
            center: [0.0, 0.0],
            scale: 1.0,
            mirrored: false,
        };
        // Y up in the world is up on screen.
        assert!(cam.to_screen(rect, [0.0, 10.0]).y < cam.to_screen(rect, [0.0, 0.0]).y);
    }

    #[test]
    fn zoom_keeps_anchor() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        let mut cam = Camera2d::default();
        let anchor = pos2(150.0, 40.0);
        let w = cam.to_world(rect, anchor);
        cam.zoom_at(rect, anchor, 2.5);
        let w2 = cam.to_world(rect, anchor);
        assert!((w[0] - w2[0]).abs() < 1e-4 && (w[1] - w2[1]).abs() < 1e-4);
    }
}
