//! TrueType outlines shared by the drawing and the board surface meshes.
/// Liberation Sans, distributed with its license in fonts/OFL.txt.
#[cfg(feature = "liberation-fonts")]
pub static SANS: &[u8] = include_bytes!("../fonts/LiberationSans-Regular.ttf");
/// Liberation Serif, distributed with its license in fonts/OFL.txt.
#[cfg(feature = "liberation-fonts")]
pub static SERIF: &[u8] = include_bytes!("../fonts/LiberationSerif-Regular.ttf");

use crate::board::{board_text_prim, text_plate};
use crate::truetype::{Face, Outline};
use crate::{Prim, Pt, TextFont, font, len, pt, turned};
use ecad_model::{
    Board,
    board::{BoardText, Graphic},
    fabrication::DrawnText,
    geometry::{Contour, HAlign, Point, Polygon, Shape, Stroke, TextMetrics, VAlign, finite_angle},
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

/// A font of the host, for text that the bundled faces cannot set.
pub struct Typeface<'a> {
    face: Face<'a>,
    data: &'a [u8],
}

impl<'a> Typeface<'a> {
    /// The font in `data`: a single static TrueType face with `glyf` outlines. `None` for
    /// anything else, such as a collection or a font with CFF outlines.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        Face::parse(data).map(|face| Self { face, data })
    }

    /// The bytes it was read from, for a renderer that reads fonts itself.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    /// Whether the font has a glyph for `ch`.
    pub fn has(&self, ch: char) -> bool {
        self.face.glyph_index(ch).is_some()
    }
}

/// The fonts a host gives for the text of a picture. By default there are none.
///
/// ```no_run
/// # fn main() -> std::io::Result<()> {
/// use ecad_draw::lettering::{Fonts, Typeface};
///
/// let data = std::fs::read("simhei.ttf")?;
/// let chinese: Vec<Typeface> = Typeface::parse(&data).into_iter().collect();
/// let fonts = Fonts {
///     fallback: &chinese,
///     ..Fonts::default()
/// };
/// # let _ = fonts;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct Fonts<'a> {
    /// Sets monospaced text, which has no bundled face. `None` takes the font of [`set_mono`].
    pub mono: Option<&'a Typeface<'a>>,
    /// Set each character that the face of a text does not have: the first font with a glyph for
    /// it. A character in none of them is a question mark.
    pub fallback: &'a [Typeface<'a>],
}

impl<'a> Fonts<'a> {
    /// The face text in `font` is set in: the font of the host for monospaced text, or a bundled
    /// one, or without those the first other font.
    fn face(&self, font: TextFont) -> Option<&'a Face<'a>> {
        let mono = || self.mono.or(MONO.get().map(|m| &m.1));
        let given = if font == TextFont::Mono { mono() } else { None };
        given
            .map(|t| &t.face)
            .or_else(|| bundled(font))
            .or_else(|| self.fallback.first().map(|t| &t.face))
    }

    /// Whether every character of a text is in its face or in one of the other fonts.
    pub(crate) fn can_set(&self, prim: &Prim) -> bool {
        let Prim::Text { text, font, .. } = prim else {
            return false;
        };
        self.face(*font).is_some_and(|face| {
            let mut letters = text.chars().filter_map(drawn_char);
            letters.all(|ch| face.glyph_index(ch).is_some() || self.other(ch).is_some())
        })
    }

    /// The first other font with a glyph for `ch`.
    fn other(&self, ch: char) -> Option<&'a Face<'a>> {
        self.fallback.iter().find(|t| t.has(ch)).map(|t| &t.face)
    }
}

impl std::fmt::Debug for Typeface<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typeface")
            .field("units_per_em", &self.face.units_per_em())
            .finish_non_exhaustive()
    }
}

/// The bundled face that stands in for `font`: serif, or else sans. `None` without the feature
/// `liberation-fonts`.
#[cfg(feature = "liberation-fonts")]
fn bundled(font: TextFont) -> Option<&'static Face<'static>> {
    static SANS_FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    static SERIF_FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    if font == TextFont::Serif {
        SERIF_FACE.get_or_init(|| Face::parse(SERIF)).as_ref()
    } else {
        SANS_FACE.get_or_init(|| Face::parse(SANS)).as_ref()
    }
}

/// No face is bundled without the feature `liberation-fonts`.
#[cfg(not(feature = "liberation-fonts"))]
fn bundled(_: TextFont) -> Option<&'static Face<'static>> {
    None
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

    /// Sets `ch` in `face` at `em` millimetres per em and moves the cursor on by its advance.
    /// A character that `face` lacks is set in one of the other `fonts`, or is a question mark.
    fn set(&mut self, face: &Face<'_>, em: f32, ch: char, fonts: &Fonts<'_>) -> Option<()> {
        let own = |ch| face.glyph_index(ch).map(|glyph| (face, glyph));
        let other = || fonts.other(ch).and_then(|f| Some((f, f.glyph_index(ch)?)));
        let (face, glyph) = own(ch).or_else(other).or_else(|| own('?'))?;
        self.scale = em / f32::from(face.units_per_em());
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
/// millimetres per em; `None` for a face that is not bundled, which monospace never is.
pub fn line_width(line: &str, font: TextFont, em: f32) -> Option<f32> {
    if matches!(font, TextFont::Mono | TextFont::Stroke) {
        return None;
    }
    let face = bundled(font)?;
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
/// letter counters and rotation together. Stroke fonts use the regular text path, and so does
/// a text with a character that the bundled face lacks: [`text_ink_with`] can take it from a font
/// of the host. A knockout is cut out here and keeps its question mark. Monospaced text is set in the font of
/// [`set_mono`].
pub fn ink(t: &BoardText) -> Option<Vec<Vec<Vec<Pt>>>> {
    ink_with(t, &Fonts::default())
}

/// [`ink`] with monospaced text, and the characters of a knockout that its face lacks, in the `fonts` of the host.
pub fn ink_with(t: &BoardText, fonts: &Fonts<'_>) -> Option<Vec<Vec<Vec<Pt>>>> {
    let text = &t.text;
    let style = &text.style;
    if style.metrics != TextMetrics::Altium || style.font.is_none() || style.height <= 0 {
        return None;
    }
    let font = TextFont::of(style);
    let face = fonts.face(font)?;
    let has = |ch| face.glyph_index(ch).is_some();
    if !t.knockout && !text.text.chars().filter_map(drawn_char).all(has) {
        return None;
    }
    let cap = len(style.height);
    let em = cap / font.cap_ratio();
    let pitch = em * crate::OUTLINE_LINE_PITCH * style.effective_line_spacing() as f32;
    let mut pen = Glyphs {
        slant: if style.italic { ITALIC_SLANT } else { 0. },
        ..Glyphs::default()
    };
    let mut width = 0.0_f32;
    let mut lines = 0;
    for line in text.text.split('\n') {
        let first = pen.rings.len();
        pen.cursor = 0.;
        for ch in line.chars().filter_map(drawn_char) {
            pen.set(face, em, ch, fonts)?;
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
    let position = pt(text.position);
    let turn = (finite_angle(text.rotation).rem_euclid(360.) as f32)
        .to_radians()
        .sin_cos();
    for p in ink.iter_mut().flatten().flatten() {
        let x = if style.mirrored { -p[0] } else { p[0] };
        *p = turned(position, [x, p[1]], turn);
    }
    Some(ink)
}

/// The letters of a board text as graphics on its layer, in the order they are drawn: areas for outline fonts, lines
/// for the stroke font. Knockout text is a filled plate, then its letters in clear polarity. It is for a program that
/// has no font, such as one that measures areas or writes fabrication files. Text that is not visible has none.
///
/// Monospaced text without a font of [`set_mono`] has the letters of the bundled sans face. Outline text that has no face at
/// all, as without the feature `liberation-fonts`, has those of the stroke font.
pub fn text_graphics(t: &BoardText) -> Vec<Graphic> {
    if !t.text.visible {
        return Vec::new();
    }
    let graphic = |shape, width| Graphic {
        component: t.component,
        ..Graphic::new(
            t.layer,
            shape,
            Stroke {
                width,
                ..Stroke::default()
            },
        )
    };
    let point = |p: &Pt| Point::from_mm(f64::from(p[0]), f64::from(p[1]));
    let contour = |ring: &Vec<Pt>| {
        let points: Vec<Point> = ring.iter().map(point).collect();
        Contour::from_points(&points)
    };
    let area = |rings: &[Vec<Pt>]| {
        let mut rings = rings.iter().map(contour);
        let polygon = Polygon {
            outline: rings.next().unwrap_or_default(),
            holes: rings.collect(),
        };
        Graphic {
            filled: true,
            ..graphic(Shape::Polygon(polygon), -1)
        }
    };
    let mut prim = board_text_prim(t);
    let outlines = ink(t).or_else(|| (!t.knockout).then(|| text_ink(&prim)).flatten());
    if let Some(ink) = outlines {
        return ink.iter().map(|rings| area(rings)).collect();
    }
    if let Prim::Text { font, .. } = &mut prim {
        *font = TextFont::Stroke;
    }
    let Some(laid) = prim.stroke_text() else {
        return Vec::new();
    };
    let plate = text_plate(t, &prim).map(|rings| area(&rings));
    let clear = plate.is_some();
    let pen = Point::from_mm(f64::from(laid.pen), 0.0).x;
    let letters = laid.strokes.iter().map(|stroke| {
        let points = stroke.iter().map(point).collect();
        Graphic {
            clear,
            ..graphic(Shape::Polyline { points }, pen)
        }
    });
    plate.into_iter().chain(letters).collect()
}

/// The board with its texts turned into graphics by [`text_graphics`], such as for the areas of
/// `ecad_model::statistics`. They come after the graphics of the board, as they are drawn. The board keeps the layer, the
/// place and the height of each visible text in `FabricationData::drawn_texts`.
#[must_use]
pub fn with_drawn_text(board: &Board) -> Board {
    into_drawn_text(board.clone())
}

/// Like [`with_drawn_text`], reusing the board's storage when the caller owns it.
#[must_use]
pub fn into_drawn_text(mut board: Board) -> Board {
    let texts = std::mem::take(&mut board.texts);
    board.graphics.extend(texts.iter().flat_map(text_graphics));
    let is_drawn = |t: &&BoardText| t.text.visible && !t.text.text.trim().is_empty();
    let drawn = texts.iter().filter(is_drawn).map(|t| DrawnText {
        layer: t.layer,
        position: t.text.position,
        height: t.text.style.height,
    });
    board.fabrication.drawn_texts.extend(drawn);
    board
}

/// Polygonal ink of an outline-font [`Prim::Text`], placed by [`Prim::outline_layout`] and
/// drawn with the bundled faces; each shape starts with an exterior followed by holes.
/// Overbars are part of the ink and mirrored text is mirrored. `None` for stroke-font text,
/// other primitives and text without ink.
pub fn text_ink(prim: &Prim) -> Option<Vec<Vec<Vec<Pt>>>> {
    text_ink_with(prim, &Fonts::default())
}

/// [`text_ink`] with the `fonts` of the host: monospaced text is set in theirs, or in the font of
/// [`set_mono`], and characters that the face of the text lacks in the first other font that has
/// them.
///
/// Stroke text has ink too when one of `fonts` has a character that the stroke font lacks: it is
/// then set in sans letters as high and as wide as its own, on the same baseline.
pub fn text_ink_with(prim: &Prim, fonts: &Fonts<'_>) -> Option<Vec<Vec<Vec<Pt>>>> {
    let strokes = stroke_as_sans(prim, fonts);
    let prim = strokes.as_ref().map_or(prim, |s| &s.sans);
    let mut layout = prim.outline_layout(false)?;
    let mut stretch = 1.0;
    if let Some(strokes) = &strokes {
        (layout.line_pitch, layout.first_baseline) = (strokes.pitch, Some(strokes.first));
        stretch = strokes.stretch;
    }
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
    let face = fonts.face(*font)?;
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
            pen.set(face, em, ch, fonts)?;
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
    let turn = rotation.to_radians().sin_cos();
    for p in ink.iter_mut().flatten().flatten() {
        let x = if *mirrored { -p[0] } else { p[0] } * stretch;
        *p = turned(*position, [x, p[1]], turn);
    }
    Some(ink)
}

/// Stroke text to be set in sans letters.
struct StrokesAsSans {
    /// The text in the sans face, with capitals as high as those of the strokes.
    sans: Prim,
    /// Distance between the baselines of the strokes, and how far the first lies below the anchor.
    pitch: f32,
    first: f32,
    /// Width of a stroke glyph over its height.
    stretch: f32,
}

/// Stroke text as sans text, when `fonts` have a character that the stroke font lacks.
fn stroke_as_sans(prim: &Prim, fonts: &Fonts<'_>) -> Option<StrokesAsSans> {
    let Prim::Text { text, .. } = prim else {
        return None;
    };
    let style = prim.stroke_style()?;
    let strokes = font::StrokeFont::get();
    let lacks = |c: char| !c.is_control() && !strokes.has(c) && fonts.other(c).is_some();
    if fonts.fallback.is_empty() || !text.chars().any(lacks) {
        return None;
    }
    let (pitch, first) = font::baselines(&style, text.split('\n').count() as f32);
    let mut sans = prim.clone();
    if let Prim::Text { font, kicad_em, .. } = &mut sans {
        (*font, *kicad_em) = (TextFont::Sans, false);
    }
    let stretch = if style.width > 0.0 && style.height > 0.0 {
        style.width / style.height
    } else {
        1.0
    };
    Some(StrokesAsSans {
        sans,
        pitch,
        first: -first,
        stretch,
    })
}

#[cfg(all(test, feature = "liberation-fonts"))]
mod tests {
    use super::*;
    use crate::{Anchor, Bounds, text_prim};
    use ecad_model::{
        board::TextFrame,
        geometry::{Point, Size, Text, TextStyle, mm},
        layer::{Layer, Side},
    };
    fn label() -> BoardText {
        BoardText {
            knockout: true,
            frame: Some(TextFrame {
                size: Size::new(mm(6.), mm(2.)),
                border: mm(0.2),
                horizontal: HAlign::Center,
                vertical: VAlign::Middle,
            }),
            ..BoardText::new(
                Layer::Silkscreen(Side::Bottom),
                Text {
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
            )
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
            style: TextStyle {
                height: mm(2.),
                font: Some("Arial".into()),
                h_align: HAlign::Left,
                v_align: VAlign::Middle,
                ..TextStyle::default()
            },
            ..Text::new(text, Point::from_mm(10., 20.))
        };
        edit(&mut t.style);
        let anchor = Anchor {
            h: t.style.h_align,
            v: t.style.v_align,
        };
        text_prim(&t, rotation, anchor, t.style.mirrored)
    }

    fn bounds(shapes: &[Vec<Vec<Pt>>]) -> Bounds {
        Bounds::of(shapes.iter().flatten().flatten().copied())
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
        let mut pen = Glyphs::default();
        let sans = bundled(TextFont::Sans).unwrap();
        pen.set(sans, 2.048, 'l', &Fonts::default()).unwrap();
        pen.overbar(0., 0.5, 0.2);
        let joined = merged(&pen.rings, None);
        assert!(joined.len() == 1 && joined[0].len() == 1, "{joined:?}");
        assert!(text_ink(&prim(" \t ", |_| (), 0.)).is_none());
        assert!(text_ink(&prim("A", |s| s.font = None, 0.)).is_none());
    }
}
