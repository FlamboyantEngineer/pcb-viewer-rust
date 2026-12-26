//! Markers over a drawing: their two looks, where they are on the screen, and which one the
//! pointer is on.

use ecad_draw::{Bounds, Pt};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, vec2};

use super::DrawingView;

/// A marker drawn over the drawing, such as a review finding.
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay {
    /// Where it is.
    pub kind: OverlayKind,
    /// Colour.
    pub color: Color32,
    /// Short label, such as a finding number.
    pub label: Option<String>,
    /// Drawn emphasised.
    pub active: bool,
}

/// The shape of an [`Overlay`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum OverlayKind {
    /// A pin at a world point.
    Point(Pt),
    /// A rectangle in world coordinates.
    Zone(Bounds),
}

/// How a view draws its [`Overlay`]s ([`DrawingView::overlay_look`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum OverlayLook {
    /// A pin stands on its point and a zone has a tag over its left corner.
    #[default]
    Pin,
    /// The label is in a round head beside the place, on a leader that starts at the point or at
    /// the upper right corner of a zone.
    Callout {
        /// Fill of an active callout, for all colours the same, so that it stands out among
        /// severities. The outline keeps the overlay's own colour.
        active: Color32,
    },
}

const FOOT_RADIUS: f32 = 2.5;
/// From the place of a callout to the middle of its head, in screen points.
const LEADER: Vec2 = vec2(20.0, -20.0);
/// How near the pointer has to be, in screen points.
const TOLERANCE: f32 = 3.0;

/// An [`Overlay`] on the screen.
struct Projected {
    /// Where the leader starts.
    anchor: Pos2,
    /// The round head: its middle and radius.
    head: Option<(Pos2, f32)>,
    zone: Option<Rect>,
    /// The tag of a zone in the pin look.
    tag: Option<Rect>,
}

fn width(o: &Overlay) -> f32 {
    if o.active { 2.5 } else { 1.5 }
}

impl Projected {
    fn contains(&self, p: Pos2, width: f32) -> bool {
        let edge = TOLERANCE + width / 2.0;
        let on_head = self.head.is_some_and(|(head, radius)| {
            let stem = head - self.anchor;
            let t = ((p - self.anchor).dot(stem) / stem.length_sq()).clamp(0.0, 1.0);
            p.distance(head) <= radius + TOLERANCE
                || p.distance(self.anchor) <= FOOT_RADIUS + TOLERANCE
                || p.distance(self.anchor + t * stem) <= edge
        });
        on_head
            || self.zone.is_some_and(|r| r.distance_to_pos(p) <= edge)
            || self.tag.is_some_and(|r| r.distance_to_pos(p) <= TOLERANCE)
    }
}

impl DrawingView {
    /// `None` for a marker without a place: an empty zone or a point that is not finite.
    fn project_overlay(&self, rect: Rect, o: &Overlay) -> Option<Projected> {
        let finite = |p: Pt| p.iter().all(|v| v.is_finite());
        let callout = matches!(self.overlay_look, OverlayLook::Callout { .. });
        let radius = match (callout, o.active) {
            (true, true) => 10.0,
            (true, false) | (false, true) => 9.0,
            (false, false) => 7.5,
        };
        match o.kind {
            OverlayKind::Point(point) if finite(point) => {
                let anchor = self.camera.to_screen(rect, point);
                let stem = if callout { LEADER } else { vec2(0.0, -18.0) };
                Some(Projected {
                    anchor,
                    head: Some((anchor + stem, radius)),
                    zone: None,
                    tag: None,
                })
            }
            OverlayKind::Zone(b) if !b.is_empty() && finite(b.min) && finite(b.max) => {
                let body = self.screen_rect(rect, &b);
                let anchor = body.right_top();
                let tag = o.label.as_ref().filter(|_| !callout).map(|label| {
                    Rect::from_min_size(
                        body.left_top() - vec2(0.0, 18.0),
                        vec2(8.0 + 7.0 * label.chars().count() as f32, 16.0),
                    )
                });
                Some(Projected {
                    anchor,
                    head: callout.then_some((anchor + LEADER, radius)),
                    zone: Some(body),
                    tag,
                })
            }
            OverlayKind::Point(_) | OverlayKind::Zone(_) => None,
        }
    }

    /// Test a world-space pointer against a marker in the most recent viewport. The head, leader
    /// and tag retain their screen size at any zoom. [`ViewEvents::overlay`] already names the
    /// overlay under the pointer.
    ///
    /// [`ViewEvents::overlay`]: super::ViewEvents::overlay
    pub fn hit_overlay(&self, overlay: &Overlay, point: Pt) -> bool {
        let rect = self.last_rect;
        rect.is_positive() && self.on_overlay(rect, overlay, self.camera.to_screen(rect, point))
    }

    fn on_overlay(&self, rect: Rect, o: &Overlay, p: Pos2) -> bool {
        rect.contains(p)
            && self
                .project_overlay(rect, o)
                .is_some_and(|m| m.contains(p, width(o)))
    }

    /// The overlay at a screen point; of several the one drawn last, which lies on top.
    pub(super) fn overlay_at(&self, rect: Rect, overlays: &[Overlay], p: Pos2) -> Option<usize> {
        overlays.iter().rposition(|o| self.on_overlay(rect, o, p))
    }

    pub(super) fn paint_overlay(&self, painter: &Painter, rect: Rect, o: &Overlay) {
        let Some(at) = self.project_overlay(rect, o) else {
            return;
        };
        let stroke = Stroke::new(width(o), o.color);
        let (fill, tint) = match self.overlay_look {
            OverlayLook::Callout { active } if o.active => (active, 0.28),
            OverlayLook::Callout { .. } | OverlayLook::Pin => (o.color, 0.12),
        };
        let write = |at: Pos2, size: f32| {
            if let Some(label) = &o.label {
                let font = FontId::proportional(size);
                painter.text(at, Align2::CENTER_CENTER, label, font, Color32::WHITE);
            }
        };
        if let Some(body) = at.zone {
            painter.rect(
                body,
                3.0,
                fill.gamma_multiply(tint),
                stroke,
                StrokeKind::Middle,
            );
        }
        if let Some((head, radius)) = at.head {
            painter.line_segment([at.anchor, head], stroke);
            painter.circle(head, radius, fill, Stroke::new(1.5, Color32::WHITE));
            painter.circle_filled(at.anchor, FOOT_RADIUS, o.color);
            // A long number shrinks to stay inside the head of a callout.
            let digits = o.label.as_ref().map_or(1, |l| l.chars().count().max(1));
            write(
                head,
                match self.overlay_look {
                    OverlayLook::Callout { .. } => (27.0 / digits as f32).min(10.0),
                    OverlayLook::Pin => 10.0,
                },
            );
        }
        if let Some(tag) = at.tag {
            painter.rect_filled(tag, 3.0, o.color);
            write(tag.center(), 10.0);
        }
    }
}
