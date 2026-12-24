//! Moves the 3D camera by the gestures and keys of [`crate::navigation`].

use egui::{Rect, Response, Vec2};

use super::{OrbitCamera, Scene3dView};
use crate::navigation::{self, Motion, ViewKind};

impl OrbitCamera {
    /// Turns about the target by a drag of `delta` points. The pitch stays within ±89.9°.
    pub fn orbit(&mut self, delta: Vec2) {
        self.yaw -= delta.x * 0.4;
        self.pitch = (self.pitch + delta.y * 0.4).clamp(-89.9, 89.9);
    }

    /// Moves the target so that the picture follows a drag of `delta` points in a view
    /// `height` points high.
    pub fn pan(&mut self, delta: Vec2, height: f32) {
        let (_, _, right, up) = self.basis();
        let k = self.distance * (self.fov.to_radians() / 2.0).tan() * 2.0 / height.max(1.0);
        for i in 0..3 {
            self.target[i] += (-right[i] * delta.x + up[i] * delta.y) * k;
        }
    }

    /// Comes closer by `factor`, or goes away when it is below 1. One that is not a positive
    /// number does nothing.
    pub fn zoom_by(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.distance = (self.distance / factor).clamp(0.5, 1e5);
        }
    }
}

impl Scene3dView {
    /// Moves the camera by this frame's drag, wheel, pinch and keys.
    pub(super) fn navigate(&mut self, rect: Rect, response: &Response) {
        match navigation::dragged(response, self.navigation, ViewKind::Scene) {
            Some((Motion::Orbit, d)) => self.camera.orbit(d),
            Some((Motion::Pan, d)) => self.camera.pan(d, rect.height()),
            Some((Motion::Zoom, d)) => self.camera.zoom_by(navigation::drag_zoom(d)),
            Some((Motion::Select, _)) | None => {}
        }
        if response.hovered() {
            let ctx = &response.ctx;
            let speed = ctx.options(|o| o.input_options.scroll_zoom_speed);
            let scroll =
                ctx.input(|i| navigation::scroll(i, speed, self.navigation, ViewKind::Scene));
            let factor = scroll.zoom * (-scroll.zoom_points / 300.0).exp();
            if (factor - 1.0).abs() > 1e-4 {
                self.camera.zoom_by(factor);
            }
            if scroll.pan != Vec2::ZERO {
                self.camera.pan(scroll.pan, rect.height());
            }
        }
        if let Some(keys) = navigation::keys(response) {
            if keys.fit {
                self.frame(rect.aspect_ratio());
            }
            if keys.pan != Vec2::ZERO {
                self.camera.pan(keys.pan, rect.height());
            }
            if keys.zoom.to_bits() != 1.0_f32.to_bits() {
                self.camera.zoom_by(keys.zoom);
            }
        }
    }
}
