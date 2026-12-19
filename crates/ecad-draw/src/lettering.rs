//! TrueType outlines shared by the drawing and the board surface meshes.
/// Liberation Sans, distributed with its license in fonts/OFL.txt.
pub static SANS: &[u8] = include_bytes!("../fonts/LiberationSans-Regular.ttf");
/// Liberation Serif, distributed with its license in fonts/OFL.txt.
pub static SERIF: &[u8] = include_bytes!("../fonts/LiberationSerif-Regular.ttf");

use crate::{Pt, TextFont, len, pt};
use ecad_model::{
    board::BoardText,
    geometry::{HAlign, TextMetrics, VAlign},
};
use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::{simplify::SimplifyShape, single::SingleFloatOverlay},
    mesh::float::{outline::offset::OutlineOffset, style::OutlineStyle},
};
use ttf_parser::{Face, OutlineBuilder};

#[derive(Default)]
struct Glyphs {
    rings: Vec<Vec<Pt>>,
    scale: f32,
    cursor: f32,
    slant: f32,
}

impl Glyphs {
    fn point(&self, x: f32, y: f32) -> Pt {
        [
            self.cursor + self.scale * (x + self.slant * y),
            self.scale * y,
        ]
    }

    fn curve(&mut self, mut sample: impl FnMut(Pt, f32, f32) -> Pt) {
        let Some(ring) = self.rings.last_mut() else {
            return;
        };
        let Some(&p) = ring.last() else { return };
        for i in 1..=8 {
            let t = i as f32 / 8.;
            ring.push(sample(p, 1. - t, t));
        }
    }
}

impl OutlineBuilder for Glyphs {
    fn move_to(&mut self, x: f32, y: f32) {
        self.rings.push(vec![self.point(x, y)]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.point(x, y);
        if let Some(ring) = self.rings.last_mut() {
            ring.push(p);
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let a = self.point(x1, y1);
        let b = self.point(x, y);
        self.curve(|p, u, t| {
            std::array::from_fn(|i| u * u * p[i] + 2. * u * t * a[i] + t * t * b[i])
        });
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let a = self.point(x1, y1);
        let b = self.point(x2, y2);
        let c = self.point(x, y);
        self.curve(|p, u, t| {
            std::array::from_fn(|i| {
                u * u * u * p[i] + 3. * u * u * t * a[i] + 3. * u * t * t * b[i] + t * t * t * c[i]
            })
        });
    }
    fn close(&mut self) {}
}

/// Advance width of one line of outline text in the bundled face for `font` at `em`
/// millimetres per em; `None` for a face that is not bundled (monospace).
pub fn line_width(line: &str, font: TextFont, em: f32) -> Option<f32> {
    let data = match font {
        TextFont::Sans => SANS,
        TextFont::Serif => SERIF,
        TextFont::Mono | TextFont::Stroke => return None,
    };
    let face = Face::parse(data, 0).ok()?;
    let scale = em / f32::from(face.units_per_em());
    let mut w = 0.0;
    for ch in line.chars() {
        let glyph = face.glyph_index(ch).or_else(|| face.glyph_index('?'))?;
        w += f32::from(face.glyph_hor_advance(glyph)?) * scale;
    }
    Some(w)
}

/// Polygonal ink on a PCB. Each shape starts with an exterior followed by holes.
/// Board coordinates are applied last, so reflecting a label reflects its frame,
/// letter counters and rotation together. Stroke fonts use the regular text path.
pub fn ink(t: &BoardText) -> Option<Vec<Vec<Vec<Pt>>>> {
    let text = &t.text;
    let style = &text.style;
    if style.metrics != TextMetrics::Altium || style.font.is_none() || style.height <= 0 {
        return None;
    }
    let font = TextFont::of(style);
    let face = Face::parse(if font == TextFont::Serif { SERIF } else { SANS }, 0).ok()?;
    let cap = len(style.height);
    let em = cap / font.cap_ratio();
    let pitch = em * crate::OUTLINE_LINE_PITCH * style.effective_line_spacing() as f32;
    let mut pen = Glyphs {
        scale: em / f32::from(face.units_per_em()),
        slant: if style.italic { 0.21 } else { 0. },
        ..Glyphs::default()
    };
    let mut width = 0.0_f32;
    let mut lines = 0;
    for line in text.text.split('\n') {
        let first = pen.rings.len();
        pen.cursor = 0.;
        for ch in line.chars() {
            let glyph = face.glyph_index(ch).or_else(|| face.glyph_index('?'))?;
            face.outline_glyph(glyph, &mut pen);
            pen.cursor += f32::from(face.glyph_hor_advance(glyph)?) * pen.scale;
        }
        for p in pen.rings[first..].iter_mut().flatten() {
            p[1] -= lines as f32 * pitch;
        }
        width = width.max(pen.cursor);
        lines += 1;
    }
    if pen.rings.is_empty() {
        return None;
    }
    let mut ink = pen.rings.simplify_shape(FillRule::NonZero);
    // Preserve counters when thickening the bundled regular face.
    if style.bold {
        ink = ink.outline(&OutlineStyle::new(cap * 0.028));
    }
    let descent = (lines - 1) as f32 * pitch;
    let (dx, dy, background) = if let Some(frame) = t.frame {
        let (w, h) = (len(frame.size.width), len(frame.size.height));
        let margin = len(frame.border);
        let x = match frame.horizontal {
            HAlign::Left => margin,
            HAlign::Center => (w - width) / 2.,
            HAlign::Right => w - width - margin,
        };
        let y = match frame.vertical {
            VAlign::Bottom => margin + descent,
            VAlign::Middle => f32::midpoint(h - cap, descent),
            VAlign::Top => h - cap - margin,
        };
        (x, y, [[0., 0.], [w, 0.], [w, h], [0., h]])
    } else {
        let border = cap * 0.18;
        let lo = -descent - border;
        let hi = cap + border;
        (
            0.,
            0.,
            [
                [-border, lo],
                [width + border, lo],
                [width + border, hi],
                [-border, hi],
            ],
        )
    };
    for p in ink.iter_mut().flatten().flatten() {
        p[0] += dx;
        p[1] += dy;
    }
    if t.knockout {
        ink = background.overlay(&ink, OverlayRule::Difference, FillRule::NonZero);
    }
    let [ox, oy] = pt(text.position);
    let rotation = if text.rotation.is_finite() {
        text.rotation
    } else {
        0.
    };
    let (sin, cos) = (rotation.rem_euclid(360.) as f32).to_radians().sin_cos();
    for p in ink.iter_mut().flatten().flatten() {
        let x = if style.mirrored { -p[0] } else { p[0] };
        let y = p[1];
        *p = [ox + cos * x - sin * y, oy + sin * x + cos * y];
    }
    Some(ink)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::{
        board::{TextFrame, TextRole},
        geometry::{Point, Size, Text, TextStyle, mm},
        layer::{Layer, Side},
    };
    fn label() -> BoardText {
        BoardText {
            layer: Layer::Silkscreen(Side::Bottom),
            text: Text {
                text: "O".into(),
                position: Point::from_mm(20., 5.),
                rotation: 360.,
                visible: true,
                style: TextStyle {
                    height: mm(1.),
                    metrics: TextMetrics::Altium,
                    font: Some("Arial".into()),
                    mirrored: true,
                    bold: true,
                    ..TextStyle::default()
                },
            },
            role: TextRole::Plain,
            component: None,
            knockout: true,
            frame: Some(TextFrame {
                size: Size::new(mm(6.), mm(2.)),
                border: mm(0.2),
                horizontal: HAlign::Center,
                vertical: VAlign::Middle,
            }),
        }
    }
    #[test]
    fn reflected_knockout_preserves_frame_and_enclosed_letter_island() {
        let shapes = ink(&label()).unwrap();
        assert_eq!(shapes.len(), 2);
        let outer = shapes.iter().find(|s| s.len() == 2).unwrap();
        for corner in [[14., 5.], [20., 5.], [14., 7.], [20., 7.]] {
            assert!(
                outer[0]
                    .iter()
                    .any(|p| (p[0] - corner[0]).hypot(p[1] - corner[1]) < 0.001)
            );
        }
        assert!(outer[1].iter().all(|p| p[0] > 16. && p[0] < 18.));
    }
    #[test]
    fn ordinary_text_rotates_around_the_authored_baseline() {
        let mut t = label();
        t.frame = None;
        t.knockout = false;
        t.text.rotation = 90.;
        let shapes = ink(&t).unwrap();
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].len(), 2);
        assert!(
            shapes
                .iter()
                .flatten()
                .flatten()
                .all(|p| p[1] < 5.01 && p[0] < 20.1)
        );
    }
}
