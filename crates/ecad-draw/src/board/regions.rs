//! Regional layer membership and flexible laminate fills in board coordinates.

use ecad_model::{
    Board,
    layer::{Layer, Side},
};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::{clip::FloatClip, single::SingleFloatOverlay};
use i_overlay::string::clip::ClipRule;

use crate::{DrawLayer, Prim, Pt, Rgba, polygon_rings, pt};

pub(super) fn order(board: &Board, front: Side, order: &mut [Layer]) {
    if board.stack_regions.is_empty() {
        return;
    }
    let mut physical = Vec::new();
    for layer in board.stackup.iter().filter_map(|entry| entry.layer) {
        if order.contains(&layer) && !physical.contains(&layer) {
            physical.push(layer);
        }
    }
    if front == Side::Top {
        physical.reverse();
    }
    let mut source = physical.iter();
    for layer in order {
        if physical.contains(layer)
            && let Some(next) = source.next()
        {
            *layer = *next;
        }
    }
}

pub(super) fn laminates(board: &Board, area: &[Vec<Vec<Pt>>]) -> Vec<(Vec<Vec<Pt>>, Rgba)> {
    if !board.stack_regions.iter().any(|r| r.is_flex) {
        return Vec::new();
    }
    let perimeter: Vec<_> = area.iter().flatten().cloned().collect();
    let mut fills = Vec::new();
    for area in board.stack_regions.iter().filter(|r| r.is_flex) {
        let region = polygon_rings(&area.polygon);
        for shape in region.overlay(&perimeter, OverlayRule::Intersect, FillRule::EvenOdd) {
            fills.push((shape, Rgba::hex(0xd8_b4_72).with_alpha(150)));
        }
    }
    fills
}

/// Clip tracks and filled artwork at absent layers. Point objects such as
/// annotation anchors and drill lands belong to the stack at their centre.
pub(super) fn clip(board: &Board, layer: Layer, dl: &mut DrawLayer) {
    // A board may describe only its flex tail. A foil missing from every
    // explicit region still exists on the rest of the primary stack.
    if dl.items.is_empty()
        || (!layer.is_copper() && !board.stack_regions.iter().any(|r| r.contains_layer(layer)))
    {
        return;
    }
    for region in board.stack_regions.iter().filter(|r| {
        r.top > r.bottom
            && !r.contains_layer(layer)
            && r.layers
                .iter()
                .any(|entry| entry.layer.is_some_and(Layer::is_copper))
    }) {
        let mut flat = None;
        let outline = polygon_rings(&region.polygon);
        let bounds = region.polygon.outline.bbox();
        let [x0, y0] = pt(bounds.min);
        let [x1, y1] = pt(bounds.max);
        let mut items = Vec::with_capacity(dl.items.len());
        for item in std::mem::take(&mut dl.items) {
            let b = item.bounds();
            if b.min[0] > x1 || b.min[1] > y1 || b.max[0] < x0 || b.max[1] < y0 {
                items.push(item);
                continue;
            }
            let mut append = |prim| {
                items.push(crate::Item {
                    prim,
                    owner: item.owner,
                    net: item.net,
                    color: item.color,
                    clear: item.clear,
                    lettering: item.lettering,
                    keepout: item.keepout,
                });
            };
            match &item.prim {
                Prim::Fill { rings } => {
                    for rings in rings.overlay(&outline, OverlayRule::Difference, FillRule::EvenOdd)
                    {
                        append(Prim::Fill { rings });
                    }
                }
                Prim::Stroke {
                    points,
                    width,
                    closed,
                } => {
                    let mut path = points.clone();
                    if *closed && let Some(point) = path.first().copied() {
                        path.push(point);
                    }
                    let rule = ClipRule {
                        invert: true,
                        boundary_included: false,
                    };
                    for points in path.clip_by(&outline, FillRule::EvenOdd, rule) {
                        append(Prim::Stroke {
                            points,
                            width: *width,
                            closed: false,
                        });
                    }
                }
                Prim::Circle { center, .. }
                | Prim::Text {
                    position: center, ..
                } => {
                    let p = ecad_model::geometry::Point::from_mm(
                        f64::from(center[0]),
                        f64::from(center[1]),
                    );
                    if !flat
                        .get_or_insert_with(|| region.flattened())
                        .contains_point(p)
                    {
                        items.push(item);
                    }
                }
                Prim::Image { .. } => items.push(item),
            }
        }
        dl.items = items;
    }
}
