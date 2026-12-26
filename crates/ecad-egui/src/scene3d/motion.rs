//! Moves the 3D camera by the gestures and keys of [`crate::navigation`].

use egui::{Rect, Response, Vec2};

use super::{OrbitCamera, Scene3dView};
use crate::navigation::{self, Motion, ViewKind};

impl OrbitCamera {
    /// Turns about the target by a drag of `delta` points. The pitch stays within ±89.9°.
    pub fn orbit(&mut self, delta: Vec2) {
        let (sin, cos) = self.roll.to_radians().sin_cos();
        // The drag as an upright camera would see it.
        let (x, y) = (delta.x * cos + delta.y * sin, delta.y * cos - delta.x * sin);
        self.yaw -= x * 0.4;
        self.pitch = (self.pitch + y * 0.4).clamp(-89.9, 89.9);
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
    /// Pans the camera, as long as the scene stays within reach: its target goes no farther from the
    /// scene's box than the size of that and half of what the view shows. One that is farther already,
    /// where a host has put it, can only come back.
    fn pan(&mut self, delta: Vec2, rect: Rect) {
        let before = self.camera.target;
        self.camera.pan(delta, rect.height());
        let (low, high) = self.data.bounds;
        let size = (0..3).fold(0.0, |size: f32, i| size.max(high[i] - low[i]));
        let half = self.camera.distance * (self.camera.fov.to_radians() / 2.0).tan();
        let margin = size + half * rect.aspect_ratio().max(1.0);
        for (i, at) in self.camera.target.iter_mut().enumerate() {
            let least = before[i].min(low[i] - margin);
            let most = before[i].max(high[i] + margin);
            *at = at.max(least).min(most);
        }
    }

    /// Moves the camera by this frame's drag, wheel, pinch and keys.
    pub(super) fn navigate(&mut self, rect: Rect, response: &Response) {
        match navigation::dragged(response, self.navigation, ViewKind::Scene) {
            Some((Motion::Orbit, d)) => self.camera.orbit(d),
            Some((Motion::Pan, d)) => self.pan(d, rect),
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
                self.pan(scroll.pan, rect);
            }
        }
        if let Some(keys) = navigation::keys(response) {
            if keys.fit {
                self.frame(rect.aspect_ratio());
            }
            if keys.pan != Vec2::ZERO {
                self.pan(keys.pan, rect);
            }
            if keys.zoom.to_bits() != 1.0_f32.to_bits() {
                self.camera.zoom_by(keys.zoom);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::{Scene3dData, ViewPreset};
    use egui::{pos2, vec2};
    use std::sync::Arc;

    /// PV-V3D-3.7
    #[test]
    fn a_pan_ends_beside_the_scene_and_comes_back_from_anywhere() {
        let data = Scene3dData {
            bounds: ([-50.0, -40.0, -1.0], [50.0, 40.0, 3.0]),
            ..Scene3dData::default()
        };
        let mut view = Scene3dView::new(Arc::new(data));
        view.camera.preset(ViewPreset::Top);
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        // Zoomed in on an edge, a pan is what the camera makes of it.
        (view.camera.distance, view.camera.target) = (10.0, [49.0, 0.0, 1.0]);
        let mut free = view.camera;
        free.pan(vec2(-300.0, 200.0), 600.0);
        view.pan(vec2(-300.0, 200.0), rect);
        assert_eq!(view.camera, free);
        for _ in 0..1000 {
            view.pan(vec2(-300.0, 0.0), rect);
        }
        let end = view.camera.target[0];
        assert!((150.0..160.0).contains(&end), "{end}");
        view.pan(vec2(300.0, 0.0), rect);
        assert!(view.camera.target[0] < end);
        // What a host has set stays, and the next pan starts there.
        view.camera.target = [900.0, 0.0, 0.0];
        view.pan(vec2(-300.0, 0.0), rect);
        assert!((view.camera.target[0] - 900.0).abs() < 1e-3);
        view.pan(vec2(300.0, 0.0), rect);
        assert!((890.0..900.0).contains(&view.camera.target[0]));
        // From far off the whole scene can be put at the edge of the view.
        (view.camera.distance, view.camera.target) = (5000.0, [0.0; 3]);
        view.pan(vec2(-390.0, 0.0), rect);
        assert!(view.camera.target[0] > 2000.0);
    }
}
