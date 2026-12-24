//! TrueType outlines shared by the drawing and the board surface meshes.
/// Liberation Sans, distributed with its license in fonts/OFL.txt.
pub static SANS: &[u8] = include_bytes!("../fonts/LiberationSans-Regular.ttf");
/// Liberation Serif, distributed with its license in fonts/OFL.txt.
pub static SERIF: &[u8] = include_bytes!("../fonts/LiberationSerif-Regular.ttf");

use crate::truetype::{Face, Outline};
use crate::{Prim, Pt, TextFont, font, len, pt};
use ecad_model::{
    board::BoardText,
    geometry::{HAlign, TextMetrics, VAlign},
};
use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::{simplify::SimplifyShape, single::SingleFloatOverlay},
    mesh::float::{outline::offset::OutlineOffset, style::OutlineStyle},
};
use std::sync::OnceLock;

/// Shift of italic ink per unit of height: the bundled faces are upright.
const ITALIC_SLANT: f32 = 0.21;
/// Growth of bold ink on each side, in cap heights: the bundled faces are regular.
const BOLD_GROWTH: f32 = 0.028;

/// A font whose outlines can stand in for a family that is not bundled: monospace.
pub struct Typeface<'a>(Face<'a>);

impl<'a> Typeface<'a> {
    /// The font in `data`: a single static TrueType face with `glyf` outlines. `None` for
    /// anything else, such as a collection or a font with CFF outlines.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        Face::parse(data).map(Self)
    }
}

impl std::fmt::Debug for Typeface<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typeface")
            .field("units_per_em", &self.0.units_per_em())
            .finish_non_exhaustive()
    }
}

/// The bundled face that stands in for `font`: serif, or else sans.
fn face(font: TextFont) -> Option<&'static Face<'static>> {
    static SANS_FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    static SERIF_FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    if font == TextFont::Serif {
        SERIF_FACE.get_or_init(|| Face::parse(SERIF)).as_ref()
    } else {
        SANS_FACE.get_or_init(|| Face::parse(SANS)).as_ref()
    }
}

/// The font of [`set_mono`] and its bytes.
static MONO: OnceLock<(&'static [u8], Typeface<'static>)> = OnceLock::new();

/// Sets monospace text in `font` from now on, in every picture this process makes: one static
/// TrueType face with `glyf` outlines, since none is bundled. The first font given stays. `false`
/// when `font` cannot be read or another one was given before.
pub fn set_mono(font: &'static [u8]) -> bool {
    let Some(face) = Typeface::parse(font) else {
        return false;
    };
    std::ptr::eq(MONO.get_or_init(|| (font, face)).0, font)
}

/// The font given to [`set_mono`], for a renderer that reads fonts itself.
pub fn mono() -> Option<&'static [u8]> {
    MONO.get().map(|m| m.0)
}

/// The character outline text shows for `ch`: a tab is a space, and other control characters
/// have no glyph and no width.
fn drawn_char(ch: char) -> Option<char> {
    match ch {
        '\t' => Some(' '),
        c if c.is_control() => None,
        c => Some(c),
    }
}

/// Simple shapes (an exterior, then its holes) of overlapping glyph outlines, thickened by
/// `grow` for bold text once merged, so that letters keep their counters.
fn merged(rings: &[Vec<Pt>], grow: Option<f32>) -> Vec<Vec<Vec<Pt>>> {
    let ink = rings.simplify_shape(FillRule::NonZero);
    match grow {
        Some(by) => ink.outline(&OutlineStyle::new(by)),
        None => ink,
    }
}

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

    /// Sets `ch` (or a question mark, when the face lacks it) at the cursor and moves on by
    /// its advance.
    fn set(&mut self, face: &Face<'_>, ch: char) -> Option<()> {
        let glyph = face.glyph_index(ch).or_else(|| face.glyph_index('?'))?;
        face.outline(glyph, self);
        self.cursor += f32::from(face.advance(glyph)?) * self.scale;
        Some(())
    }

    /// A bar `thickness` high centred on `y`, from `start` to the cursor. It winds as the
    /// glyphs do, so that ink it crosses is merged and not cut out.
    fn overbar(&mut self, start: f32, y: f32, thickness: f32) {
        let (lo, hi) = (y - thickness / 2.0, y + thickness / 2.0);
        let end = self.cursor;
        self.rings.push(
            [[start, lo], [start, hi], [end, hi], [end, lo]]
                .map(|[x, y]| [x + self.slant * y, y])
                .to_vec(),
        );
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

impl Outline for Glyphs {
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
}

/// Advance width of one line of outline text in the bundled face for `font` at `em`
/// millimetres per em; `None` for a face that is not bundled (monospace).
pub fn line_width(line: &str, font: TextFont, em: f32) -> Option<f32> {
    if matches!(font, TextFont::Mono | TextFont::Stroke) {
        return None;
    }
    let face = face(font)?;
    let scale = em / f32::from(face.units_per_em());
    let mut w = 0.0;
    for ch in line.chars().filter_map(drawn_char) {
        let glyph = face.glyph_index(ch).or_else(|| face.glyph_index('?'))?;
        w += f32::from(face.advance(glyph)?) * scale;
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
    let face = face(font)?;
    let cap = len(style.height);
    let em = cap / font.cap_ratio();
    let pitch = em * crate::OUTLINE_LINE_PITCH * style.effective_line_spacing() as f32;
    let mut pen = Glyphs {
        scale: em / f32::from(face.units_per_em()),
        slant: if style.italic { ITALIC_SLANT } else { 0. },
        ..Glyphs::default()
    };
    let mut width = 0.0_f32;
    let mut lines = 0;
    for line in text.text.split('\n') {
        let first = pen.rings.len();
        pen.cursor = 0.;
        for ch in line.chars().filter_map(drawn_char) {
            pen.set(face, ch)?;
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
    let mut ink = merged(&pen.rings, style.bold.then_some(cap * BOLD_GROWTH));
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

/// Polygonal ink of an outline-font [`Prim::Text`], placed by [`Prim::outline_layout`] and
/// drawn with the bundled faces; each shape starts with an exterior followed by holes.
/// Overbars are part of the ink and mirrored text is mirrored. `None` for stroke-font text,
/// other primitives and text without ink.
pub fn text_ink(prim: &Prim) -> Option<Vec<Vec<Vec<Pt>>>> {
    text_ink_in(prim, None)
}

/// [`text_ink`] with monospace text set in `mono`, or without one in the font of [`set_mono`].
/// Without either, such text is set in the bundled sans face, which is not of one width.
pub fn text_ink_in(prim: &Prim, mono: Option<&Typeface<'_>>) -> Option<Vec<Vec<Vec<Pt>>>> {
    let layout = prim.outline_layout(false)?;
    let Prim::Text {
        text,
        position,
        rotation,
        anchor,
        mirrored,
        bold,
        italic,
        font,
        ..
    } = prim
    else {
        return None;
    };
    let em = layout.em;
    if !(em.is_finite() && em > 0.0) {
        return None;
    }
    let face = match mono.or(MONO.get().map(|m| &m.1)) {
        Some(mono) if *font == TextFont::Mono => &mono.0,
        _ => face(*font)?,
    };
    let scale = em / f32::from(face.units_per_em());
    let ascent = f32::from(face.ascender()) * scale;
    let descent = f32::from(face.descender()) * scale;
    let bar = face
        .underline_thickness()
        .map_or(em / 14.0, |t| f32::from(t) * scale);
    // How far the first baseline lies below the anchor: KiCad's rule, or the em box of the
    // lines as the SVG writer places it.
    let block = layout.line_pitch * (layout.lines - 1) as f32;
    let first = layout.first_baseline.unwrap_or(match layout.v {
        VAlign::Top => ascent,
        VAlign::Middle => f32::midpoint(ascent, descent) - block / 2.0,
        VAlign::Bottom if layout.baseline_on_anchor => 0.0,
        VAlign::Bottom => descent - block,
    });
    let mut pen = Glyphs {
        scale,
        slant: if *italic { ITALIC_SLANT } else { 0.0 },
        ..Glyphs::default()
    };
    for (i, line) in text.split('\n').enumerate() {
        let from = pen.rings.len();
        pen.cursor = 0.0;
        let (plain, bars) = font::overbars(line, layout.net_bars);
        let mut barred: Option<f32> = None;
        for (ch, over) in plain.chars().zip(bars) {
            let Some(ch) = drawn_char(ch) else { continue };
            if over {
                barred.get_or_insert(pen.cursor);
            } else if let Some(start) = barred.take() {
                pen.overbar(start, ascent, bar);
            }
            pen.set(face, ch)?;
        }
        if let Some(start) = barred {
            pen.overbar(start, ascent, bar);
        }
        let x = match anchor.h {
            HAlign::Left => 0.0,
            HAlign::Center => -pen.cursor / 2.0,
            HAlign::Right => -pen.cursor,
        };
        let y = first + i as f32 * layout.line_pitch;
        for p in pen.rings[from..].iter_mut().flatten() {
            p[0] += x;
            p[1] -= y;
        }
    }
    if pen.rings.is_empty() {
        return None;
    }
    let grow = bold.then_some(em * font.cap_ratio() * BOLD_GROWTH);
    let mut ink = merged(&pen.rings, grow);
    let (sin, cos) = rotation.to_radians().sin_cos();
    for p in ink.iter_mut().flatten().flatten() {
        let (x, y) = (if *mirrored { -p[0] } else { p[0] }, p[1]);
        *p = [
            position[0] + cos * x - sin * y,
            position[1] + sin * x + cos * y,
        ];
    }
    Some(ink)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Anchor, Bounds, text_prim};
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

    /// Outline text at (10, 20): 2 mm, KiCad metrics.
    fn prim(text: &str, edit: impl FnOnce(&mut TextStyle), rotation: f32) -> Prim {
        let mut t = Text {
            text: text.into(),
            position: Point::from_mm(10., 20.),
            rotation: 0.,
            visible: true,
            style: TextStyle {
                height: mm(2.),
                font: Some("Arial".into()),
                h_align: HAlign::Left,
                v_align: VAlign::Middle,
                ..TextStyle::default()
            },
        };
        edit(&mut t.style);
        let anchor = Anchor {
            h: t.style.h_align,
            v: t.style.v_align,
        };
        text_prim(&t, rotation, anchor, t.style.mirrored)
    }

    fn bounds(shapes: &[Vec<Vec<Pt>>]) -> Bounds {
        let mut b = Bounds::EMPTY;
        for p in shapes.iter().flatten().flatten() {
            b.include(*p);
        }
        b
    }

    #[test]
    fn outline_text_ink_follows_the_shared_layout() {
        let p = prim("HH", |_| (), 0.);
        let layout = p.outline_layout(false).unwrap();
        let b = bounds(&text_ink(&p).unwrap());
        // Capitals stand on KiCad's first baseline and reach the face's cap height.
        let base = 20. - layout.first_baseline.unwrap();
        assert!((b.min[1] - base).abs() < 0.01, "{b:?} {base}");
        let cap = b.max[1] - b.min[1];
        // Liberation Sans capitals are 1409 of 2048 units tall.
        assert!((cap - layout.em * 0.688).abs() < 0.01, "{cap}");
        let width = line_width("HH", TextFont::Sans, layout.em).unwrap();
        assert!(b.min[0] > 10. && b.max[0] < 10. + width, "{b:?}");
        // Other lines hang one pitch below; the anchor side follows the alignment.
        let two = prim("H\nH", |s| s.h_align = HAlign::Right, 0.);
        let b2 = bounds(&text_ink(&two).unwrap());
        assert!(b2.max[0] < 10.);
        assert!((b2.max[1] - b2.min[1] - cap - layout.line_pitch).abs() < 0.01);
        // Mirrored text runs the other way, and a quarter turn swaps the axes.
        let m = bounds(&text_ink(&prim("HH", |s| s.mirrored = true, 0.)).unwrap());
        assert!((m.min[0] + b.max[0] - 20.).abs() < 1e-3, "{m:?}");
        let turned = bounds(&text_ink(&prim("HH", |_| (), 90.)).unwrap());
        assert!((turned.min[1] - 20. - (b.min[0] - 10.)).abs() < 1e-3);
    }

    #[test]
    fn outline_text_ink_has_bold_italic_and_overbars() {
        let area = |p: &Prim| -> f32 {
            text_ink(p)
                .unwrap()
                .iter()
                .flatten()
                .map(|r| {
                    let next = r.iter().cycle().skip(1);
                    r.iter()
                        .zip(next)
                        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
                        .sum::<f32>()
                        / 2.
                })
                .sum()
        };
        let plain = prim("O", |_| (), 0.);
        let shapes = text_ink(&plain).unwrap();
        assert!(shapes.len() == 1 && shapes[0].len() == 2, "a counter");
        assert!(area(&prim("O", |s| s.bold = true, 0.)).abs() > 1.1 * area(&plain).abs());
        let slanted = bounds(&text_ink(&prim("l", |s| s.italic = true, 0.)).unwrap());
        let upright = bounds(&text_ink(&prim("l", |_| (), 0.)).unwrap());
        assert!(slanted.max[0] > upright.max[0] + 0.3);
        // The bar is a shape of its own above the barred letters only, and not markup text.
        let barred = text_ink(&prim("n~{H}", |_| (), 0.)).unwrap();
        assert_eq!(barred.len(), 3);
        let top = bounds(&barred).max[1];
        assert!(top > bounds(&shapes).max[1] + 0.2);
        // A bar crossing a letter (a tall accent) joins it instead of cutting it.
        let mut pen = Glyphs {
            scale: 0.001,
            ..Glyphs::default()
        };
        pen.set(face(TextFont::Sans).unwrap(), 'l').unwrap();
        pen.overbar(0., 0.5, 0.2);
        let joined = merged(&pen.rings, None);
        assert!(joined.len() == 1 && joined[0].len() == 1, "{joined:?}");
        assert!(text_ink(&prim(" \t ", |_| (), 0.)).is_none());
        assert!(text_ink(&prim("A", |s| s.font = None, 0.)).is_none());
    }
}
