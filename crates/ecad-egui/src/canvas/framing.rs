//! Camera requests of a host: centre on a place, on owners or on nets.

use std::collections::{BTreeSet, HashMap};

use ecad_draw::{Bounds, LayerKind, Owner};
use egui::Rect;

use super::{DrawingView, Highlight, Pending};
use crate::camera::Camera2d;

/// The room around [`FitArea::Visible`], as a share of its longer side. It keeps
/// the drawing clear of the controls along the edges of the view.
const ROOM: f32 = 0.1;

/// What [`DrawingView::fit`] and the fit key show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FitArea {
    /// The frame of the drawing: the paper, or the board with a margin.
    #[default]
    Frame,
    /// What the visible layers draw, for a part whose hidden layers reach further than the rest. A
    /// view that shows nothing has the frame.
    Visible,
}

impl DrawingView {
    /// What a fit shows.
    pub(super) fn fit_frame(&self) -> Bounds {
        if self.fit_area == FitArea::Frame {
            return self.drawing.frame;
        }
        let mut shown = Bounds::EMPTY;
        let layers = self.drawing.layers.iter().zip(&self.item_bounds.0);
        for (layer, bounds) in layers {
            // The ratsnest runs between copper that is drawn, so it adds nothing.
            if self.is_visible(&layer.key) && layer.kind != LayerKind::Ratsnest {
                for b in bounds {
                    shown.union(b);
                }
            }
        }
        if shown.is_empty() {
            return self.drawing.frame;
        }
        let [width, height] = shown.size();
        shown.expand(width.max(height) * ROOM)
    }

    /// Fits the drawing in `rect`, as [`Self::fit`] asks for.
    pub(super) fn fit_in(&mut self, rect: Rect) {
        self.camera.fit(rect, &self.fit_frame());
        self.fitted = Some((Pending::Fit, self.camera));
    }

    /// Fits `area` in the view, with a small border: a panel of parts, a region. The view does so when it
    /// is shown next, as with [`Self::fit`], so its size need not be known. An empty area does nothing.
    pub fn fit_to(&mut self, area: &Bounds) {
        if !area.is_empty() {
            self.pending = Pending::Area(*area);
        }
    }

    /// With [`Self::keep_fit`], asks for the last fit again, unless the camera was moved since.
    pub(super) fn fit_again(&mut self) {
        let place = |c: &Camera2d| [c.center[0], c.center[1], c.scale].map(f32::to_bits);
        if self.keep_fit
            && self.pending == Pending::Nothing
            && let Some((request, camera)) = &self.fitted
            && place(camera) == place(&self.camera)
        {
            self.pending = *request;
        }
    }

    /// Centres on `b` and zooms so it fills about a third of the view. Before the first frame
    /// the view does so when it is shown.
    pub fn focus(&mut self, b: &Bounds) {
        if b.is_empty() {
            return;
        }
        if self.last_rect == Rect::NOTHING {
            self.pending = Pending::Focus(*b);
            return;
        }
        self.settle(self.last_rect);
        self.pending = Pending::Nothing;
        self.focus_in(self.last_rect, b);
        self.screen = None;
    }

    pub(super) fn focus_in(&mut self, rect: Rect, b: &Bounds) {
        let mut cam = self.camera;
        cam.fit(rect, &b.expand(b.size()[0].max(b.size()[1]).max(2.0)));
        self.camera.center = cam.center;
        self.camera.scale = cam.scale.min(self.camera.scale.max(cam.scale * 0.5));
        self.screen = None;
    }

    /// Bounds of each owner over the visible layers.
    pub fn owner_bounds(&mut self) -> &HashMap<Owner, Bounds> {
        self.prepare_picking();
        self.pick_owners()
    }

    /// Bounds of what the visible layers draw for the given board nets: tracks, vias, zones and
    /// pads. Empty when they draw nothing, and on a sheet, whose items carry no board net.
    pub fn net_bounds(&self, nets: &BTreeSet<usize>) -> Bounds {
        let mut out = Bounds::EMPTY;
        for (layer, bounds) in self.drawing.layers.iter().zip(&self.item_bounds.0) {
            if !self.is_visible(&layer.key) {
                continue;
            }
            for (item, b) in layer.items.iter().zip(bounds) {
                if item.net.is_some_and(|n| nets.contains(&n)) {
                    out.union(b);
                }
            }
        }
        out
    }

    /// Centres on `owners` with `margin` millimetres around them, as [`Self::focus`] does.
    /// Returns whether there was something to centre on; the camera stays when none of them is
    /// drawn on a visible layer.
    pub fn focus_owners<'a>(
        &mut self,
        owners: impl IntoIterator<Item = &'a Owner>,
        margin: f32,
    ) -> bool {
        let b = self.union_of(owners);
        self.focus_with(b, margin)
    }

    /// [`Self::focus_owners`] for everything a highlight selects: its owners and its nets, so
    /// that a net without a pad (Gerber copper, a net of zones and vias) is found too.
    pub fn focus_highlight(&mut self, highlight: &Highlight, margin: f32) -> bool {
        let mut b = self.union_of(&highlight.selected);
        b.union(&self.net_bounds(&highlight.nets));
        self.focus_with(b, margin)
    }

    fn focus_with(&mut self, b: Bounds, margin: f32) -> bool {
        if b.is_empty() {
            return false;
        }
        self.focus(&b.expand(margin));
        true
    }

    fn union_of<'a>(&mut self, owners: impl IntoIterator<Item = &'a Owner>) -> Bounds {
        let owners = owners.into_iter().copied();
        Bounds::around(self.owner_bounds(), owners).unwrap_or(Bounds::EMPTY)
    }

    /// Fits the whole drawing when one of `owners` lies partly outside the view, and leaves the
    /// camera alone otherwise. Returns whether it moves. A view that has not been shown yet fits
    /// the drawing anyway.
    pub fn reveal_owners<'a>(&mut self, owners: impl IntoIterator<Item = &'a Owner>) -> bool {
        let rect = self.last_rect;
        if rect == Rect::NOTHING || self.pending != Pending::Nothing {
            return false;
        }
        let seen = self.camera.visible(rect);
        let b = self.union_of(owners);
        let inside = seen.contains(b.min) && seen.contains(b.max);
        let outside = !inside && !b.is_empty();
        if outside {
            self.fit();
        }
        outside
    }

    /// Looks at the same place at the same zoom as `other`, for the two sides of a board. This
    /// view keeps its own direction, so the bottom stays mirrored.
    pub fn follow_camera(&mut self, other: &DrawingView) {
        if other.pending != Pending::Nothing {
            self.pending = other.pending;
            return;
        }
        let mut camera = other.camera;
        camera.mirrored = self.drawing.mirrored;
        self.restore_camera(camera);
    }
}
