//! The colours of what a 2D view draws over the document.

use ecad_draw::Rgba;
use egui::Color32;

/// The colours of the selection, the pointer and the marks of a [`DrawingView`](super::DrawingView), at first
/// for a dark background. [`SelectionLook::KiCad`](super::SelectionLook::KiCad) and
/// [`SelectionLook::Altium`](super::SelectionLook::Altium) select in the colours of those tools whatever is
/// here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DrawingLook {
    /// The box around a selected component or symbol, and the line of
    /// [`SelectionLook::Outline`](super::SelectionLook::Outline).
    pub selected: Color32,
    /// The box around a selected label or an entry of a link to another sheet.
    pub label: Color32,
    /// The box around a selected field.
    pub field: Color32,
    /// Selected artwork of any other kind: pads, tracks, zones, pins and wires.
    pub detail: Color32,
    /// What is under the pointer.
    pub hover: Color32,
    /// A link to another sheet under the pointer.
    pub hover_link: Color32,
    /// The selection box while it is drawn. It is filled with less than a fifth of the opacity.
    pub marquee: Color32,
    /// The cross at [`DrawingView::origin`](super::DrawingView::origin).
    pub origin: Color32,
    /// The dimensions that were measured.
    pub dimension: Color32,
    /// What a click would pick while measuring, and the dimension it would make.
    pub measuring: Color32,
    /// What was picked first while measuring.
    pub picked: Color32,
}

impl Default for DrawingLook {
    fn default() -> Self {
        Self {
            selected: Color32::from_rgb(0xff, 0xce, 0x58),
            label: Color32::from_rgb(0x8c, 0xe4, 0xff),
            field: Color32::from_rgb(0xba, 0x68, 0xff),
            detail: Color32::from_rgb(0xff, 0x8b, 0x24),
            hover: Color32::from_rgb(0x00, 0xc2, 0xff),
            hover_link: Color32::from_rgb(50, 133, 195),
            marquee: Color32::from_rgb(86, 166, 223),
            // That of KiCad's anchors.
            origin: Color32::from_rgb(255, 38, 226),
            // As in the 3D view.
            dimension: Color32::from_rgb(0xff, 0xd1, 0x66),
            measuring: Color32::from_rgb(0xff, 0xf0, 0x8a),
            picked: Color32::from_rgb(0x36, 0xd6, 0xe7),
        }
    }
}

/// `color` as the ink of a mesh.
pub(super) fn ink(color: Color32) -> Rgba {
    Rgba(color.to_srgba_unmultiplied())
}

/// `color` with `alpha` of 255 of its opacity.
pub(super) fn veil(color: Color32, alpha: u8) -> Rgba {
    let color = ink(color);
    let alpha = (u16::from(color.0[3]) * u16::from(alpha) + 127) / 255;
    color.with_alpha(alpha as u8)
}

#[cfg(test)]
mod tests {
    use super::super::fixture::{Harness, arc, board_view_drawing};
    use super::super::{DrawingView, Highlight, SelectionLook};
    use super::*;
    use ecad_draw::Owner;
    use ecad_model::layer::Side;
    use egui::Shape;

    fn flat(shape: Shape, out: &mut Vec<Shape>) {
        match shape {
            Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flat(s, out)),
            other => out.push(other),
        }
    }

    /// What the view draws, once the fonts are there.
    fn shapes(h: &mut Harness, view: &mut DrawingView, highlight: &Highlight) -> Vec<Shape> {
        let mut out = Vec::new();
        for _ in 0..3 {
            out.clear();
            for clipped in h.shapes(|ui| {
                view.show(ui, highlight, &[]);
            }) {
                flat(clipped.shape, &mut out);
            }
        }
        out
    }

    fn colored(shapes: &[Shape], color: Color32) -> usize {
        let has = |s: &&Shape| match s {
            Shape::Rect(r) => r.stroke.color == color,
            Shape::Mesh(m) => m.vertices.iter().any(|v| v.color == color),
            Shape::LineSegment { stroke, .. } => stroke.color == color,
            _ => false,
        };
        shapes.iter().filter(has).count()
    }

    /// PV-V2D-3.8: each mark has the colour of the look, also when the look changes under a selection.
    #[test]
    fn the_marks_have_the_colours_of_the_look() {
        let mut h = Harness::new();
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        view.origin = Some([1.0, 1.0]);
        let highlight = Highlight {
            selected: [Owner::Component(1), Owner::Track(0)].into(),
            ..Highlight::default()
        };
        shapes(&mut h, &mut view, &highlight);
        let pad = view.owner_bounds()[&Owner::Pad(4)].center();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let at = view.camera.to_screen(window, pad);
        h.hover(at.x, at.y);
        let first = view.look;
        let before = shapes(&mut h, &mut view, &highlight);
        let red = |v| Color32::from_rgb(v, 0, 0);
        view.look.selected = red(201);
        view.look.detail = red(202);
        view.look.hover = red(203);
        view.look.origin = red(204);
        let after = shapes(&mut h, &mut view, &highlight);
        for (old, new) in [
            (first.selected, red(201)),
            (first.detail, red(202)),
            (first.hover, red(203)),
            (first.origin, red(204)),
        ] {
            assert!(colored(&before, old) > 0 && colored(&before, new) == 0);
            assert!(
                colored(&after, new) > 0 && colored(&after, old) == 0,
                "{new:?}"
            );
        }
    }

    /// PV-V2D-3.2: an outline around an object of any kind leaves its artwork to be seen.
    #[test]
    fn an_outline_is_one_line_around_each_selected_object() {
        let mut h = Harness::new();
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        view.selection_look = SelectionLook::Outline;
        let plain = shapes(&mut h, &mut view, &Highlight::default());
        for owner in [Owner::Component(1), Owner::Track(0), Owner::Pad(4)] {
            let highlight = Highlight {
                selected: [owner].into(),
                ..Highlight::default()
            };
            let mut lit = shapes(&mut h, &mut view, &highlight);
            lit.retain(|s| !plain.contains(s));
            let [Shape::Rect(line)] = lit.as_slice() else {
                panic!("one line expected: {lit:?}")
            };
            assert_eq!(line.fill, Color32::TRANSPARENT);
            assert_eq!(line.stroke.color, view.look.selected);
        }
    }

    #[test]
    fn a_translucent_colour_stays_so_in_a_fill() {
        assert_eq!(
            veil(Color32::from_rgb(1, 2, 3), 0x47),
            Rgba([1, 2, 3, 0x47])
        );
        let half = Color32::from_rgba_unmultiplied(200, 100, 0, 128);
        assert_eq!(veil(half, 128).0[3], 64);
    }
}
