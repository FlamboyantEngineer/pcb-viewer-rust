//! The line of a profile and the scale bar over the 3D view.

use std::sync::Arc;

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};

use super::{Filter, Projection, Scene3dView};
use crate::section::paint_bar;

/// Most places of a profile that are looked at for its line on the screen.
const MOST_PLACES: usize = 4096;

impl Scene3dView {
    /// Points of the screen for each millimetre, the same at any depth. `None` in perspective and
    /// before the first frame.
    pub fn points_per_mm(&self) -> Option<f32> {
        let (rect, _) = self.picture.last;
        let tall = 2.0 * (self.camera.fov.to_radians() / 2.0).tan() * self.camera.distance;
        let parallel = self.camera.projection == Projection::Parallel && rect.is_positive();
        parallel.then(|| rect.height() / tall)
    }

    pub(super) fn paint_scale_bar(&self, painter: &Painter, rect: Rect) {
        if let Some(scale) = self.points_per_mm().filter(|_| self.scale_bar) {
            paint_bar(painter, rect, scale);
        }
    }

    /// Draws the line over everything: solid where it has values, dotted where it has none.
    pub(super) fn paint_profile(&mut self, painter: &Painter, shown: &Filter) {
        let Some(mark) = self.profile.clone().filter(|_| !self.shows_materials()) else {
            return;
        };
        let points = &mark.profile.points;
        let step = points.len().div_ceil(MOST_PLACES).max(1);
        let last = points.len().saturating_sub(1);
        let places = points.iter().enumerate();
        let places = places.filter(|(i, _)| i.is_multiple_of(step) || *i == last);
        let mut runs: Vec<(bool, Vec<Pos2>)> = Vec::new();
        let mut before: Option<Pos2> = None;
        for (_, p) in places {
            let Some(at) = self.project(p.point.map(|v| v as f32)) else {
                before = None;
                continue;
            };
            let known = p.reading().value().is_some();
            match (runs.last_mut(), before) {
                (Some((k, run)), Some(_)) if *k == known => run.push(at),
                (_, start) => runs.push((known, start.into_iter().chain([at]).collect())),
            }
            before = Some(at);
        }
        for (known, run) in runs {
            if known {
                let dark = Stroke::new(4.0, Color32::from_black_alpha(170));
                painter.add(Shape::line(run.clone(), dark));
                painter.add(Shape::line(run, Stroke::new(2.0, Color32::WHITE)));
            } else {
                painter.extend(Shape::dotted_line(&run, Color32::WHITE, 5.0, 1.2));
            }
        }
        for end in [points.first(), points.last()].into_iter().flatten() {
            if let Some(at) = self.project(end.point.map(|v| v as f32)) {
                painter.circle(at, 3.0, Color32::WHITE, Stroke::new(1.0, Color32::BLACK));
            }
        }
        let Some(point) = mark.at.and_then(|i| points.get(i)) else {
            return;
        };
        let Some(at) = self.project(point.point.map(|v| v as f32)) else {
            return;
        };
        let key = (self.pick_key(Rect::ZERO, shown, Pos2::ZERO), point.point);
        let known = self.values.fields.on_profile.get(&key);
        let seen = known.unwrap_or_else(|| {
            let (frame, data) = (self.field_frame(1.0), Arc::clone(&self.data));
            let seen = self.sees(&frame.candidates(&data, shown), point.point, 0.05);
            self.values.fields.on_profile.put(key, seen)
        });
        let fill = if seen {
            Color32::from_rgb(255, 214, 64)
        } else {
            Color32::TRANSPARENT
        };
        painter.circle(at, 6.0, fill, Stroke::new(3.5, Color32::BLACK));
        let ring = Stroke::new(1.5, Color32::from_rgb(255, 214, 64));
        painter.circle_stroke(at, 6.0, ring);
    }
}
