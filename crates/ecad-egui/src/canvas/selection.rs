//! Screen-space feedback kept separate from cached document artwork.

use super::{
    Bounds, Color32, DrawingView, Highlight, Mesh2, Owner, Prim, Rect, Rgba, Shape, Stroke,
    StrokeKind, c32, vec2,
};
use std::hash::{Hash, Hasher};

const GOLD: Rgba = Rgba::hex(0xff_ce58);
const LABEL: Rgba = Rgba::hex(0x8c_e4ff);
const FIELD: Rgba = Rgba::hex(0xba_68ff);
const DETAIL: Rgba = Rgba::hex(0xff_8b24);
const HOVER: Rgba = Rgba::hex(0x00_c2ff);

fn box_owner(owner: Owner) -> bool {
    matches!(
        owner,
        Owner::Component(_)
            | Owner::Symbol(_)
            | Owner::Field { .. }
            | Owner::SheetSymbol(_)
            | Owner::Label(_)
            | Owner::SheetPin { .. }
    )
}

fn marked_box(shapes: &mut Vec<Shape>, bounds: Rect, owner: Owner, hover: bool) {
    if matches!(owner, Owner::Field { .. }) {
        let ink = if hover { HOVER } else { FIELD };
        shapes.push(Shape::Rect(egui::epaint::RectShape::new(
            bounds.expand(2.5),
            0.0,
            c32(ink.with_alpha(0x47)),
            Stroke::new(if hover { 1.5 } else { 2.5 }, c32(ink)),
            StrokeKind::Middle,
        )));
        return;
    }
    if hover && matches!(owner, Owner::SheetSymbol(_)) {
        shapes.push(Shape::rect_stroke(
            bounds.expand(2.0),
            0.0,
            Stroke::new(2.0, Color32::from_rgb(50, 133, 195)),
            StrokeKind::Outside,
        ));
        return;
    }
    let label = matches!(owner, Owner::Label(_) | Owner::SheetPin { .. });
    let size = if label || hover {
        (bounds.size() + vec2(6.0, 6.0)).max(vec2(10.0, 8.0))
    } else {
        (bounds.size() + vec2(8.0, 8.0)).max(vec2(20.0, 20.0))
    };
    let rect = Rect::from_center_size(bounds.center(), size);
    let (ink, alpha, width) = if hover {
        (HOVER, 0x24, 1.5)
    } else if label {
        (LABEL, 0x55, 2.0)
    } else {
        (
            GOLD,
            if matches!(owner, Owner::Component(_)) {
                0
            } else {
                0x33
            },
            2.0,
        )
    };
    if !hover {
        shapes.push(Shape::rect_stroke(
            rect,
            3.0,
            Stroke::new(2.0, Color32::from_rgb(16, 24, 32)),
            StrokeKind::Outside,
        ));
    }
    if alpha > 0 {
        shapes.push(Shape::rect_filled(rect, 3.0, c32(ink.with_alpha(alpha))));
    }
    shapes.push(Shape::rect_stroke(
        rect,
        3.0,
        Stroke::new(width, c32(ink)),
        StrokeKind::Inside,
    ));
}

fn add_detail(mesh: &mut Mesh2, prim: &Prim, scale: f32, hover: bool) {
    let pen = (if hover { 1.5 } else { 2.5 }) / scale;
    let ink = if hover { HOVER } else { DETAIL };
    let fill = ink.with_alpha(0x47);
    match prim {
        Prim::Fill { rings } => {
            mesh.fill(rings, fill);
            for ring in rings {
                mesh.polyline(ring, pen, true, ink);
            }
        }
        Prim::Stroke {
            points,
            width,
            closed,
        } => mesh.polyline(points, width + 4.0 / scale, *closed, ink),
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            if *width == 0.0 {
                mesh.disc(*center, *radius, fill);
            }
            let half = f32::midpoint(*width, pen);
            mesh.ring(*center, (radius - half).max(0.0), radius + half, ink);
        }
        Prim::Image { .. } | Prim::Text { .. } => {}
    }
}

impl DrawingView {
    fn mark_bounds(&mut self, owner: Owner) -> Option<Bounds> {
        if self.drawing.targets.opposite.contains(&owner) {
            return None;
        }
        let body = self.owner_bounds().get(&owner).copied()?;
        Some(
            self.drawing
                .targets
                .outlines
                .get(&owner)
                .copied()
                .unwrap_or(body),
        )
    }

    fn detail_shape(&self, rect: Rect, h: &Highlight, hovered: Option<Owner>) -> Option<Shape> {
        let mut mesh = Mesh2::default();
        let mut pads = std::collections::HashMap::new();
        for index in self.layer_order().into_iter().rev() {
            let layer = &self.drawing.layers[index];
            if !self.is_visible(&layer.key) {
                continue;
            }
            for item in &layer.items {
                if item.clear {
                    continue;
                }
                let selected = if let Some(owner) = hovered {
                    item.owner == Some(owner)
                } else {
                    item.owner.is_some_and(|o| {
                        !box_owner(o)
                            && h.selected.contains(&o)
                            && !self.drawing.targets.opposite.contains(&o)
                    })
                };
                if !selected {
                    continue;
                }
                // Through pads may occur on many layers. Keep all polygons on
                // the foremost visible copy without multiplying its opacity.
                if let Some(Owner::Pad(i)) = item.owner
                    && (layer.kind == ecad_draw::LayerKind::Drill
                        || *pads.entry(i).or_insert(index) != index)
                {
                    continue;
                }
                add_detail(&mut mesh, &item.prim, self.camera.scale, hovered.is_some());
            }
        }
        self.mesh_shape(rect, &mesh.into(), 1.0)
    }

    fn selection_shapes(&mut self, rect: Rect, h: &Highlight) -> Vec<Shape> {
        let mut shapes = Vec::new();
        if h.selected.iter().any(|&o| !box_owner(o)) {
            shapes.extend(self.detail_shape(rect, h, None));
        }
        for &owner in &h.selected {
            if box_owner(owner)
                && let Some(b) = self.mark_bounds(owner)
            {
                marked_box(&mut shapes, self.screen_rect(rect, &b), owner, false);
            }
        }
        shapes
    }

    pub(super) fn paint_feedback(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        key: u64,
        h: &Highlight,
        hovered: Option<Owner>,
    ) {
        if h.selected.is_empty() {
            self.highlight_cache = None;
        } else {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            key.hash(&mut hasher);
            h.selected.hash(&mut hasher);
            let hash = hasher.finish();
            if self
                .highlight_cache
                .as_ref()
                .is_none_or(|(k, _)| *k != hash)
            {
                self.highlight_cache = Some((hash, self.selection_shapes(rect, h)));
            }
            if let Some((_, shapes)) = &self.highlight_cache {
                painter.extend(shapes.iter().cloned());
            }
        }
        if let Some(owner) = hovered.filter(|o| !h.selected.contains(o)) {
            if matches!(owner, Owner::Pin { .. } | Owner::Pad(_)) {
                if self
                    .hover_cache
                    .as_ref()
                    .is_none_or(|(k, o, _)| *k != key || *o != owner)
                {
                    self.hover_cache = Some((key, owner, self.detail_shape(rect, h, Some(owner))));
                }
                if let Some((_, _, Some(shape))) = &self.hover_cache {
                    painter.add(shape.clone());
                }
            } else if box_owner(owner)
                && let Some(b) = self.mark_bounds(owner)
            {
                let mut shapes = Vec::new();
                marked_box(&mut shapes, self.screen_rect(rect, &b), owner, true);
                painter.extend(shapes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Vec2, pos2};
    #[test]
    fn selecting_and_clearing_reuses_document_artwork() {
        use ecad_draw::sheet::{SheetTheme, sheet_drawing};
        use ecad_model::schematic::{Sheet, SheetSymbol};
        let sheet = Sheet {
            sheet_symbols: vec![SheetSymbol::default()],
            ..Sheet::default()
        };
        let mut view = DrawingView::new(std::sync::Arc::new(sheet_drawing(
            &sheet,
            &SheetTheme::kicad(),
        )));
        egui::__run_test_ui(|ui| {
            let rect = ui.max_rect();
            let mut h = Highlight::default();
            let key = view.view_key(ui, rect, &h);
            h.selected.insert(Owner::SheetSymbol(0));
            assert_eq!(key, view.view_key(ui, rect, &h));
            view.paint_feedback(ui.painter(), rect, key, &h, None);
            assert!(
                view.highlight_cache
                    .as_ref()
                    .is_some_and(|(_, s)| !s.is_empty())
            );
            h.selected.clear();
            view.paint_feedback(ui.painter(), rect, key, &h, None);
            assert!(view.highlight_cache.is_none());
            h.dim_others = true;
            assert_eq!(key, view.view_key(ui, rect, &h));
            h.selected.insert(Owner::SheetSymbol(0));
            assert_ne!(key, view.view_key(ui, rect, &h));
            // A highlighted net is drawn into the artwork itself.
            h.selected.clear();
            h.nets.insert(5);
            assert_ne!(key, view.view_key(ui, rect, &h));
        });
    }

    #[test]
    fn component_highlights_keep_board_artwork_visible() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), Vec2::splat(5.0));
        for (owner, count) in [(Owner::Component(0), 2), (Owner::Symbol(0), 3)] {
            let mut shapes = Vec::new();
            marked_box(&mut shapes, rect, owner, false);
            assert_eq!(shapes.len(), count);
            let Some(Shape::Rect(border)) = shapes.last() else {
                panic!("missing highlight")
            };
            assert_eq!(border.rect.size(), Vec2::splat(20.0));
            assert_eq!(border.stroke.color, c32(GOLD));
            assert_eq!(border.fill, Color32::TRANSPARENT);
        }
    }

    #[test]
    fn field_marker_retains_its_own_colour_and_screen_padding() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), Vec2::splat(5.0));
        for (hover, ink) in [(true, HOVER), (false, FIELD)] {
            let mut shapes = Vec::new();
            marked_box(
                &mut shapes,
                rect,
                Owner::Field {
                    symbol: 0,
                    field: 2,
                },
                hover,
            );
            let [Shape::Rect(marker)] = shapes.as_slice() else {
                panic!("one field marker expected")
            };
            assert_eq!(marker.rect, rect.expand(2.5));
            assert_eq!(marker.fill, c32(ink.with_alpha(0x47)));
            assert_eq!(marker.stroke.color, c32(ink));
        }
    }

    #[test]
    fn component_and_pad_selection_never_infer_a_net() {
        use crate::canvas::fixture::{arc, board_view_drawing};
        use ecad_model::layer::Side;
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(500.0));
        let mut h = Highlight::default();
        h.selected.insert(Owner::Component(1));
        let shapes = view.selection_shapes(rect, &h);
        assert!(shapes.iter().any(|s| matches!(s, Shape::Rect(_))));
        assert!(shapes.iter().all(|s| !matches!(s, Shape::Mesh(_))));
        h.selected.clear();
        h.selected.insert(Owner::Pad(2));
        let Some(Shape::Mesh(pad)) = view.detail_shape(rect, &h, None) else {
            panic!("expected selected pad")
        };
        assert_ne!(pad.vertices.len(), 0);
        // A net is shown by dimming the rest of the board, without an overlay.
        h.selected.clear();
        h.nets.insert(0);
        assert!(view.detail_shape(rect, &h, None).is_none());
        assert_eq!(view.selection_shapes(rect, &h), Vec::<Shape>::new());
        h.nets.clear();
        assert!(view.detail_shape(rect, &h, None).is_none());
    }

    #[test]
    fn through_pad_feedback_uses_one_visible_copy_when_copper_layers_overlap() {
        use ecad_draw::board::{BoardOptions, board_drawing};
        use ecad_model::{
            Board,
            board::{Pad, PadShape},
            geometry::{Size, mm},
            layer::LayerSpan,
        };
        let board = Board {
            copper_layer_count: 2,
            pads: vec![Pad {
                shape: PadShape::Rect,
                size: Size::new(mm(1.0), mm(1.0)),
                copper: Some(LayerSpan::THROUGH),
                ..Pad::default()
            }],
            ..Board::default()
        };
        let mut view = DrawingView::new(std::sync::Arc::new(board_drawing(
            &board,
            &BoardOptions::default(),
        )));
        let mut h = Highlight::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(100.0));
        h.selected.insert(Owner::Pad(0));
        view.visible.insert("top_copper".into(), true);
        view.visible.insert("bottom_copper".into(), true);
        let both = view.detail_shape(rect, &h, None).unwrap();
        view.visible.insert("bottom_copper".into(), false);
        assert_eq!(Some(both), view.detail_shape(rect, &h, None));
        let Some(Shape::Mesh(hover)) = view.detail_shape(rect, &h, Some(Owner::Pad(0))) else {
            panic!("hover mesh expected")
        };
        assert!(hover.vertices.iter().any(|v| v.color == c32(HOVER)));
    }
    #[test]
    fn selected_pad_keeps_translucent_fill_and_contrasting_edge() {
        let mut mesh = Mesh2::default();
        add_detail(
            &mut mesh,
            &Prim::Fill {
                rings: vec![vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]]],
            },
            4.0,
            false,
        );
        assert!(mesh.colors.contains(&DETAIL));
        assert!(mesh.colors.contains(&DETAIL.with_alpha(0x47)));
        assert!(mesh.colors.iter().all(|c| c.0[0..3] == DETAIL.0[0..3]));
    }
}
