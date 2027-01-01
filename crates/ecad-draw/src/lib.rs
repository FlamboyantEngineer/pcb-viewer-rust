//! Renderer-neutral display lists for [`ecad_model`] boards and schematic sheets.
//!
//! A [`Drawing`] is what a viewer paints: named layers of flattened primitives in millimetres
//! (Y up, as in the model), each tagged with the board or schematic object it came from. The
//! same drawing feeds any renderer (egui, wgpu, a canvas on the web) and answers pointer
//! queries with [`Drawing::hit`] and [`Drawing::owner_bounds`].
//!
//! - [`board::board_drawing`] turns a board into copper, mask, silkscreen, fabrication,
//!   courtyard, outline and drill layers, in the order they stack when seen from one side.
//! - [`sheet::sheet_drawing`] turns a schematic sheet into one layer with symbols, wires,
//!   labels, ports, sheet symbols and the page frame.
//! - [`tess`] turns primitives into triangles for GPU renderers.
//! - [`emphasis`] has the triangles that show a selection and highlighted nets.
//!
//! ```
//! use ecad_model::board::Board;
//! use ecad_model::geometry::{Contour, Point};
//!
//! use ecad_draw::board::{BoardOptions, board_drawing};
//!
//! let board = Board {
//!     outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
//!     ..Board::default()
//! };
//! let drawing = board_drawing(&board, &BoardOptions::default());
//! assert!(drawing.substrate.is_some());
//! ```
//!
//! Specifications: [display lists](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/DRAWING.md), [fonts](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/FONTS.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod board;
#[cfg(feature = "images")]
mod embedded;
pub mod emphasis;
mod endings;
pub mod font;
pub mod lettering;
pub mod measure;
#[cfg(feature = "serde")]
mod saved;
pub mod sheet;
pub mod stackup;
pub mod tess;
mod truetype;

pub use ecad_model::owner::{Owner, OwnerKind, OwnerKinds};
#[cfg(feature = "images")]
pub use embedded::Pixels;
pub use endings::{body_prims, ending_prims, graphic_prims};

use std::collections::HashMap;

use ecad_model::base64;
use ecad_model::geometry::{
    BBox, Color, Contour, Coord, HAlign, PathSegment, Point, Polygon, Shape, Text, TextMetrics,
    VAlign, arc_steps, finite_angle,
};
use ecad_model::layer::Layer;
use ecad_model::outline::{arc_points, bezier_steps};

/// A 2D point in millimetres, Y up.
pub type Pt = [f32; 2];

/// Converts a model point to millimetres.
pub fn pt(p: Point) -> Pt {
    [(p.x as f64 / 1e6) as f32, (p.y as f64 / 1e6) as f32]
}

/// Converts a model length to millimetres.
pub fn len(v: i64) -> f32 {
    (v as f64 / 1e6) as f32
}

/// An sRGBA colour, not premultiplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    /// Opaque colour from a `#rrggbb` value.
    pub const fn hex(v: u32) -> Self {
        Rgba([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
    }

    /// The same colour at `alpha` (0–255).
    #[must_use]
    pub const fn with_alpha(self, alpha: u8) -> Self {
        let [r, g, b, _] = self.0;
        Rgba([r, g, b, alpha])
    }

    /// This colour moved `part` of the way towards `other`, from 0 to 1, at its own opacity.
    #[must_use]
    pub fn toward(self, other: Rgba, part: f32) -> Self {
        let ([r, g, b, a], [to_r, to_g, to_b, _]) = (self.0, other.0);
        let mix = |v: u8, to: u8| {
            let (v, to) = (f32::from(v), f32::from(to));
            (v + (to - v) * part).round() as u8
        };
        Rgba([mix(r, to_r), mix(g, to_g), mix(b, to_b), a])
    }

    /// The same colour with `by` of 255 of its opacity, as ink on a layer that is see-through itself.
    #[must_use]
    pub const fn faded(self, by: u8) -> Self {
        let alpha = self.0[3] as u16 * by as u16;
        self.with_alpha(((alpha + 127) / 255) as u8)
    }
}

impl From<Color> for Rgba {
    fn from(c: Color) -> Self {
        Rgba([c.r, c.g, c.b, c.a])
    }
}

/// An axis-aligned box in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Bounds {
    /// Lower-left corner.
    pub min: Pt,
    /// Upper-right corner.
    pub max: Pt,
}

impl Bounds {
    /// A box containing nothing.
    pub const EMPTY: Bounds = Bounds {
        min: [f32::INFINITY, f32::INFINITY],
        max: [f32::NEG_INFINITY, f32::NEG_INFINITY],
    };

    /// The box around `points`, empty without any.
    pub fn of(points: impl IntoIterator<Item = Pt>) -> Bounds {
        let mut b = Bounds::EMPTY;
        points.into_iter().for_each(|p| b.include(p));
        b
    }

    /// The box around `boxes`. Empty ones add nothing.
    pub fn around_all(boxes: impl IntoIterator<Item = Bounds>) -> Bounds {
        let mut all = Bounds::EMPTY;
        boxes.into_iter().for_each(|b| all.union(&b));
        all
    }

    /// Its corners: lower left, lower right, upper right, upper left.
    pub fn corners(&self) -> [Pt; 4] {
        let Bounds {
            min: [x0, y0],
            max: [x1, y1],
        } = *self;
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    /// Whether the box contains nothing.
    pub fn is_empty(&self) -> bool {
        self.min[0] > self.max[0] || self.min[1] > self.max[1]
    }

    /// Grows the box to contain `p`.
    pub fn include(&mut self, p: Pt) {
        self.min[0] = self.min[0].min(p[0]);
        self.min[1] = self.min[1].min(p[1]);
        self.max[0] = self.max[0].max(p[0]);
        self.max[1] = self.max[1].max(p[1]);
    }

    /// Grows the box to contain `other`.
    pub fn union(&mut self, other: &Bounds) {
        if !other.is_empty() {
            self.include(other.min);
            self.include(other.max);
        }
    }

    /// Grows the box by `d` on every side.
    #[must_use]
    pub fn expand(&self, d: f32) -> Bounds {
        Bounds {
            min: [self.min[0] - d, self.min[1] - d],
            max: [self.max[0] + d, self.max[1] + d],
        }
    }

    /// Whether `p` is inside.
    pub fn contains(&self, p: Pt) -> bool {
        p[0] >= self.min[0] && p[0] <= self.max[0] && p[1] >= self.min[1] && p[1] <= self.max[1]
    }

    /// Whether the boxes overlap.
    pub fn intersects(&self, o: &Bounds) -> bool {
        !(o.min[0] > self.max[0]
            || o.max[0] < self.min[0]
            || o.min[1] > self.max[1]
            || o.max[1] < self.min[1])
    }

    /// Centre point.
    pub fn center(&self) -> Pt {
        [
            f32::midpoint(self.min[0], self.max[0]),
            f32::midpoint(self.min[1], self.max[1]),
        ]
    }

    /// Width and height.
    pub fn size(&self) -> Pt {
        [self.max[0] - self.min[0], self.max[1] - self.min[1]]
    }

    /// Area.
    pub fn area(&self) -> f32 {
        let s = self.size();
        s[0].max(0.0) * s[1].max(0.0)
    }
}

impl Bounds {
    /// The box around `owners`, for framing them, from the bounds of
    /// [`Drawing::owner_bounds`](Drawing::owner_bounds). `None` when none of them is
    /// drawn.
    pub fn around(
        bounds: &HashMap<Owner, Bounds>,
        owners: impl IntoIterator<Item = Owner>,
    ) -> Option<Bounds> {
        let owned = owners.into_iter().filter_map(|o| bounds.get(&o));
        let all = Bounds::around_all(owned.copied());
        (!all.is_empty()).then_some(all)
    }
}

impl From<BBox> for Bounds {
    /// The box in millimetres, [`Bounds::EMPTY`] for an empty one.
    fn from(b: BBox) -> Self {
        if b.is_empty() {
            return Bounds::EMPTY;
        }
        Bounds {
            min: pt(b.min),
            max: pt(b.max),
        }
    }
}

/// The point `[x, y]` in axes that are turned about their origin `at`.
pub(crate) fn turned(at: Pt, [x, y]: Pt, (sin, cos): (f32, f32)) -> Pt {
    [at[0] + x * cos - y * sin, at[1] + x * sin + y * cos]
}

/// Horizontal and vertical text anchoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Anchor {
    /// Horizontal.
    pub h: HAlign,
    /// Vertical.
    pub v: VAlign,
}

/// The typeface of a [`Prim::Text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum TextFont {
    /// The single-stroke plotter font ([`font::layout`]).
    Stroke,
    /// A sans-serif outline font (Arial and the like).
    Sans,
    /// A serif outline font (Times New Roman and the like).
    Serif,
    /// A monospaced outline font.
    Mono,
}

impl TextFont {
    /// The typeface for a model text style: the stroke font unless the source names a
    /// TrueType family ([`ecad_model::geometry::FontFamily::of`]).
    pub fn of(style: &ecad_model::geometry::TextStyle) -> Self {
        ecad_model::geometry::FontFamily::of(style).into()
    }

    /// The outline typeface closest to a font family name
    /// ([`ecad_model::geometry::FontFamily::from_name`]).
    pub fn family(name: &str) -> Self {
        ecad_model::geometry::FontFamily::from_name(name).into()
    }

    /// Cap height as a fraction of the em size, for outline fonts (1 for the stroke font):
    /// the model's one table, [`ecad_model::geometry::FontFamily::cap_ratio`], which the
    /// readers use too.
    pub fn cap_ratio(self) -> f32 {
        self.model().cap_ratio() as f32
    }

    /// Average advance per character as a fraction of the em size, for outline fonts.
    fn advance_ratio(self) -> f32 {
        self.model().advance_ratio() as f32
    }

    /// The model's family for this typeface.
    fn model(self) -> ecad_model::geometry::FontFamily {
        use ecad_model::geometry::FontFamily;
        match self {
            TextFont::Stroke => FontFamily::Stroke,
            TextFont::Sans => FontFamily::Sans,
            TextFont::Serif => FontFamily::Serif,
            TextFont::Mono => FontFamily::Mono,
        }
    }
}

impl From<ecad_model::geometry::FontFamily> for TextFont {
    fn from(f: ecad_model::geometry::FontFamily) -> Self {
        use ecad_model::geometry::FontFamily;
        match f {
            FontFamily::Stroke => TextFont::Stroke,
            FontFamily::Sans => TextFont::Sans,
            FontFamily::Serif => TextFont::Serif,
            FontFamily::Mono => TextFont::Mono,
        }
    }
}

#[cfg(test)]
mod font_tests {
    use super::TextFont;

    /// DR26 (a): the ratios come from the model's table and keep their exact f32 values.
    #[test]
    fn cap_ratios_are_the_models() {
        assert_eq!(TextFont::Sans.cap_ratio().to_bits(), 0.716f32.to_bits());
        assert_eq!(TextFont::Serif.cap_ratio().to_bits(), 0.662f32.to_bits());
        assert_eq!(TextFont::Mono.cap_ratio().to_bits(), 0.66f32.to_bits());
        assert_eq!(TextFont::Stroke.cap_ratio().to_bits(), 1.0f32.to_bits());
        assert_eq!(TextFont::Sans.advance_ratio().to_bits(), 0.55f32.to_bits());
        assert_eq!(TextFont::Serif.advance_ratio().to_bits(), 0.5f32.to_bits());
        assert_eq!(TextFont::Mono.advance_ratio().to_bits(), 0.6f32.to_bits());
        assert_eq!(TextFont::family("Courier New"), TextFont::Mono);
    }

    /// D5-7: the model's line spacing reaches the outline pitch; a bad value draws as 1.
    #[test]
    fn line_spacing_scales_the_outline_pitch() {
        use ecad_model::geometry::{Point, Text, TextStyle};
        let text = |line_spacing: f64| Text {
            style: TextStyle {
                font: Some("Arial".into()),
                line_spacing,
                ..TextStyle::default()
            },
            ..Text::new("A\nB", Point::ZERO)
        };
        let pitch = |s: f64| {
            let anchor = super::Anchor {
                h: ecad_model::geometry::HAlign::Left,
                v: ecad_model::geometry::VAlign::Bottom,
            };
            let prim = super::text_prim(&text(s), 0.0, anchor, false);
            let l = prim.outline_layout(false).unwrap();
            l.line_pitch / l.em
        };
        // The default metrics are KiCad's (D5-11: 1.2 em).
        let one = super::KICAD_OUTLINE_LINE_PITCH;
        assert!((pitch(1.0) - one).abs() < 1e-6);
        assert!((pitch(2.0) - 2.0 * one).abs() < 1e-6);
        assert!((pitch(f64::NAN) - one).abs() < 1e-6);
    }

    /// D5-11: KiCad outline text is 1.4 sizes to the em in every face, lines 1.2 em apart;
    /// Altium keeps the face's cap ratio and 1.15 em.
    #[test]
    fn kicad_outline_em_is_a_fixed_multiple_of_the_size() {
        use ecad_model::geometry::{Point, Text, TextMetrics, TextStyle, mm};
        for face in ["Arial", "Times New Roman", "Courier New"] {
            for metrics in [TextMetrics::KiCad, TextMetrics::Altium] {
                let t = Text {
                    style: TextStyle {
                        font: Some(face.into()),
                        height: mm(2.0),
                        metrics,
                        ..TextStyle::default()
                    },
                    ..Text::new("A", Point::ZERO)
                };
                let anchor = super::Anchor {
                    h: ecad_model::geometry::HAlign::Left,
                    v: ecad_model::geometry::VAlign::Bottom,
                };
                let prim = super::text_prim(&t, 0.0, anchor, false);
                let l = prim.outline_layout(false).unwrap();
                let (em, pitch) = if metrics == TextMetrics::KiCad {
                    (2.8, 1.2)
                } else {
                    (2.0 / TextFont::family(face).cap_ratio(), 1.15)
                };
                assert!((l.em - em).abs() < 1e-5, "{face} {metrics:?}: {l:?}");
                assert!(
                    (l.line_pitch - em * pitch).abs() < 1e-5,
                    "{face} {metrics:?}"
                );
            }
        }
    }
}

/// A text primitive for a model text, already turned to `rotation` and anchored at `anchor`.
/// A non-finite rotation is drawn as 0 (CONTRACT D9: consumers never panic on one).
pub fn text_prim(t: &Text, rotation: f32, anchor: Anchor, mirrored: bool) -> Prim {
    let rotation = if rotation.is_finite() { rotation } else { 0.0 };
    let s = &t.style;
    Prim::Text {
        text: t.text.clone(),
        position: pt(t.position),
        height: len(s.height),
        rotation,
        anchor,
        mirrored,
        bold: s.bold,
        italic: s.italic,
        font: TextFont::of(s),
        metrics: s.metrics,
        width: len(s.width),
        thickness: len(s.thickness),
        fit: len(s.fit_width),
        net_bars: false,
        line_spacing: s.effective_line_spacing() as f32,
        kicad_em: s.metrics == TextMetrics::KiCad,
    }
}

/// The corners of an image primitive as drawn, turned `rotation` degrees counter-clockwise
/// about the centre of `min`..`max`: lower-left, lower-right, upper-right, upper-left of the
/// unturned picture (so the picture's top row runs from the fourth corner to the third).
pub fn image_corners(min: Pt, max: Pt, rotation: f32) -> [Pt; 4] {
    let frame = Bounds { min, max };
    if rotation == 0.0 || !rotation.is_finite() {
        return frame.corners();
    }
    let (c, turn) = (frame.center(), rotation.to_radians().sin_cos());
    let turn_corner = |[x, y]: Pt| turned(c, [x - c[0], y - c[1]], turn);
    frame.corners().map(turn_corner)
}

/// A drawable primitive, in millimetres.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum Prim {
    /// A filled area: the first ring is the outline, the rest are holes. The area is where
    /// the outline winds a non-zero number of times, less the inside of every hole; in the
    /// drawings of this crate's board functions the rings never cross or overlap, so that
    /// the even-odd rule gives the same picture. [`tess::resolve_fill`] does this for others.
    Fill {
        /// Rings.
        rings: Vec<Vec<Pt>>,
    },
    /// A stroked polyline with round caps and joins.
    Stroke {
        /// Vertices.
        points: Vec<Pt>,
        /// Line width.
        width: f32,
        /// Whether the last point joins the first.
        closed: bool,
    },
    /// A circle, filled or outlined.
    Circle {
        /// Centre.
        center: Pt,
        /// Radius.
        radius: f32,
        /// Outline width; zero fills.
        width: f32,
    },
    /// Text.
    Text {
        /// The string.
        text: String,
        /// Anchor point.
        position: Pt,
        /// Cap height.
        height: f32,
        /// Counter-clockwise rotation, degrees, already turned to read left-to-right or upward.
        rotation: f32,
        /// Anchoring.
        anchor: Anchor,
        /// Mirrored (bottom-side board text).
        mirrored: bool,
        /// Bold.
        bold: bool,
        /// Italic.
        italic: bool,
        /// Typeface.
        font: TextFont,
        /// Whose rules place the text around its anchor. For outline fonts, Altium puts the
        /// baseline on a bottom anchor and KiCad the bottom of the descenders.
        metrics: TextMetrics,
        /// Glyph width of stroke text; zero uses the height.
        width: f32,
        /// Pen width of stroke text; zero picks the default for the height.
        thickness: f32,
        /// Width the ink of stroke text must span, when the source fixes it; else zero.
        fit: f32,
        /// Altium's net-identifier overbars apply: a backslash after a character puts a
        /// bar over it. Set only for pin names, net labels, ports and sheet entries; KiCad's
        /// `~{…}` markup applies to every text.
        net_bars: bool,
        /// Multiplier of the distance between baselines (the model's
        /// [`ecad_model::geometry::TextStyle::line_spacing`]); `1.0` is the font's own pitch.
        /// A value that is not finite or not positive is drawn as `1.0`.
        line_spacing: f32,
        /// An outline face is sized as KiCad sizes it: an em of [`KICAD_OUTLINE_EM`] text
        /// heights and lines [`KICAD_OUTLINE_LINE_PITCH`] ems apart, whatever the face.
        /// Otherwise the height is the face's cap height ([`TextFont::cap_ratio`])
        /// and lines are [`OUTLINE_LINE_PITCH`] ems apart. [`text_prim`] sets it for KiCad
        /// metrics. Stroke text ignores it.
        kicad_em: bool,
    },
    /// An embedded image.
    Image {
        /// Lower-left corner.
        min: Pt,
        /// Upper-right corner.
        max: Pt,
        /// Index into [`Drawing::images`].
        image: usize,
        /// Rotation about the centre of `min`..`max`, degrees counter-clockwise; `min`/`max`
        /// are the corners before the turn (the model's [`ecad_model::schematic::SchImage`]).
        rotation: f32,
        /// Opacity in `[0, 1]`.
        opacity: f32,
    },
}

impl Prim {
    /// Level text in the stroke font with KiCad's metrics and the usual pen for its height, and nothing
    /// else set. A drawer changes the fields that differ.
    pub fn text(text: impl Into<String>, position: Pt, height: f32, anchor: Anchor) -> Prim {
        Prim::Text {
            text: text.into(),
            position,
            height,
            rotation: 0.0,
            anchor,
            mirrored: false,
            bold: false,
            italic: false,
            font: TextFont::Stroke,
            metrics: TextMetrics::KiCad,
            width: 0.0,
            thickness: 0.0,
            fit: 0.0,
            net_bars: false,
            line_spacing: 1.0,
            kicad_em: false,
        }
    }

    /// Stroke text laid out as polylines; `None` for other primitives and outline-font text.
    pub fn stroke_text(&self) -> Option<font::StrokeText> {
        let Prim::Text { text, position, .. } = self else {
            return None;
        };
        Some(font::layout(text, *position, &self.stroke_style()?))
    }

    /// The box stroke text covers, without laying out its strokes; `None` for other
    /// primitives and outline-font text.
    pub fn stroke_bounds(&self) -> Option<Bounds> {
        let Prim::Text { text, position, .. } = self else {
            return None;
        };
        Some(font::bounds(text, *position, &self.stroke_style()?))
    }

    /// The pen width of stroke text, millimetres; zero for anything else.
    pub fn pen(&self) -> f32 {
        self.stroke_style().map_or(0.0, |s| s.pen())
    }

    fn stroke_style(&self) -> Option<font::StrokeStyle> {
        let Prim::Text {
            height,
            rotation,
            anchor,
            mirrored,
            bold,
            italic,
            font: TextFont::Stroke,
            metrics,
            width,
            thickness,
            fit,
            line_spacing,
            ..
        } = self
        else {
            return None;
        };
        Some(font::StrokeStyle {
            height: *height,
            width: *width,
            thickness: *thickness,
            bold: *bold,
            italic: *italic,
            mirrored: *mirrored,
            rotation: *rotation,
            anchor: *anchor,
            metrics: *metrics,
            fit: *fit,
            line_spacing: spacing(*line_spacing),
        })
    }

    /// How an outline-font text is placed, shared by every renderer and by
    /// [`Prim::outline_text_box`] so they cannot drift apart; `None` for other primitives and
    /// stroke-font text. `view_mirrored` is whether the whole view is mirrored (a board seen
    /// from below).
    pub fn outline_layout(&self, view_mirrored: bool) -> Option<OutlineLayout> {
        let Prim::Text {
            text,
            height,
            rotation,
            anchor,
            font,
            mirrored,
            net_bars,
            metrics,
            line_spacing,
            kicad_em,
            ..
        } = self
        else {
            return None;
        };
        if *font == TextFont::Stroke {
            return None;
        }
        // KiCad sizes every outline face at an em of 1.4 × the text size and spaces lines
        // 1.2 em apart (D5-11); Altium's size is
        // the cap height of the face.
        let (em, pitch) = if *kicad_em {
            (height * KICAD_OUTLINE_EM, KICAD_OUTLINE_LINE_PITCH)
        } else {
            (height / font.cap_ratio(), OUTLINE_LINE_PITCH)
        };
        let line_pitch = em * pitch * spacing(*line_spacing);
        let lines = text.split('\n').count();
        // KiCad puts the first baseline one size below the top of a block that is
        // 1.17 sizes tall for the first line plus one pitch per further line, for stroke and
        // outline fonts alike.
        let first_baseline = kicad_em.then(|| {
            let block = KICAD_FIRST_LINE * height + (lines - 1) as f32 * line_pitch;
            match anchor.v {
                VAlign::Top => *height,
                VAlign::Middle => height - block / 2.0,
                VAlign::Bottom => height - block,
            }
        });
        // Reflected text runs the other way from its anchor.
        let reflected = *mirrored != view_mirrored;
        let h = if reflected {
            anchor.h.flipped()
        } else {
            anchor.h
        };
        Some(OutlineLayout {
            em,
            h,
            reflected,
            v: anchor.v,
            angle: if view_mirrored { *rotation } else { -*rotation },
            line_pitch,
            lines,
            first_baseline,
            baseline_on_anchor: *metrics == TextMetrics::Altium,
            net_bars: *net_bars,
        })
    }

    /// Corners of the box an outline-font text fills, estimated from average glyph widths.
    pub fn outline_text_box(&self) -> Option<[Pt; 4]> {
        let layout = self.outline_layout(false)?;
        let Prim::Text {
            text,
            position,
            rotation,
            font,
            ..
        } = self
        else {
            return None;
        };
        let chars = text
            .split('\n')
            .map(|l| font::overbars(l, layout.net_bars).0.chars().count())
            .max()
            .unwrap_or(0) as f32;
        let em = layout.em;
        let (w, h) = (
            chars * em * font.advance_ratio(),
            layout.lines as f32 * layout.line_pitch,
        );
        // In an unmirrored view, screen x runs along model x: the effective alignment already
        // puts mirrored text on the side it is drawn.
        let x0 = match layout.h {
            HAlign::Left => 0.0,
            HAlign::Center => -w / 2.0,
            HAlign::Right => -w,
        };
        let y0 = match (layout.v, layout.first_baseline) {
            // KiCad: the first line's ascent above its baseline, further lines below.
            (_, Some(first)) => -first + OUTLINE_ASCENT * em - h,
            // Altium's bottom anchor is the first line's baseline: that line's descenders
            // hang below it and further lines stack below (DR26 c), as the renderers draw.
            (VAlign::Bottom, None) if layout.baseline_on_anchor => {
                -(h - layout.line_pitch) - (layout.line_pitch - OUTLINE_ASCENT * em)
            }
            (VAlign::Bottom, None) => 0.0,
            (VAlign::Middle, None) => -h / 2.0,
            (VAlign::Top, None) => -h,
        };
        let frame = Bounds {
            min: [x0, y0],
            max: [x0 + w, y0 + h],
        };
        let turn = rotation.to_radians().sin_cos();
        Some(frame.corners().map(|p| turned(*position, p, turn)))
    }
}

/// Width of one line of a text primitive as drawn, millimetres (markup and overbar marks
/// removed): stroke text from the stroke font's advances, outline text from the bundled
/// face's advances (with the `liberation-fonts` feature) or else from the typeface's average
/// advance. `None` for other primitives.
pub fn line_width(prim: &Prim, line: &str) -> Option<f32> {
    if let Some(style) = prim.stroke_style() {
        return Some(font::line_width(line, &style));
    }
    let layout = prim.outline_layout(false)?;
    let Prim::Text { font, .. } = prim else {
        return None;
    };
    let plain = font::overbars(line, layout.net_bars).0;
    if let Some(w) = lettering::line_width(&plain, *font, layout.em) {
        return Some(w);
    }
    Some(plain.chars().count() as f32 * layout.em * font.advance_ratio())
}

/// Breaks `text` into lines that fit a text box `column` wide, written with `pen`, filling each
/// line before the next is begun. Lines break only at gaps between words, and the gap at a
/// break is dropped; the line breaks of `text` stay. Spaces inside text markup (`~{A B}`) hold
/// a word together. A word wider than the box is left whole. `width` measures a string as
/// drawn.
pub fn wrap_words(text: &str, column: f32, pen: f32, width: impl Fn(&str) -> f32) -> String {
    let room = column - pen;
    let space = width(" ");
    let wrap = |paragraph: &str| -> String {
        let mut used = 0.0;
        gaps_and_words(paragraph)
            .map(|(gap, word)| {
                let own = width(word);
                let joined = used + gap.len() as f32 * space + own;
                if gap.is_empty() || joined <= room {
                    used = joined;
                    format!("{gap}{word}")
                } else {
                    used = own;
                    format!("\n{word}")
                }
            })
            .collect()
    };
    text.split('\n').map(wrap).collect::<Vec<_>>().join("\n")
}

/// A line of text as pairs of a word and the spaces before it. Spaces that end the line belong
/// to no word and are left out.
fn gaps_and_words(line: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = line;
    std::iter::from_fn(move || {
        let word_and_rest = rest.trim_start_matches(' ');
        let gap = &rest[..rest.len() - word_and_rest.len()];
        let (word, after) = word_and_rest.split_at(word_length(word_and_rest));
        rest = after;
        (!word.is_empty()).then_some((gap, word))
    })
}

/// Length in bytes of the word `text` starts with: up to the first space outside markup.
fn word_length(text: &str) -> usize {
    let mut open_groups = 0_usize;
    for (at, mark) in text.match_indices([' ', '{', '}']) {
        match mark {
            " " if open_groups == 0 => return at,
            "{" if text[..at].ends_with(['~', '_', '^']) => open_groups += 1,
            "}" => open_groups = open_groups.saturating_sub(1),
            _ => {}
        }
    }
    text.len()
}

/// Line pitch of outline-font text, in ems, at a line spacing of 1.
pub const OUTLINE_LINE_PITCH: f32 = 1.15;

/// KiCad's outline-font em in text sizes, for every face.
pub const KICAD_OUTLINE_EM: f32 = 1.4;

/// KiCad's outline-font line pitch in ems.
pub const KICAD_OUTLINE_LINE_PITCH: f32 = 1.2;

/// Height of the first line of a KiCad text block in text sizes, for its vertical
/// alignment.
pub const KICAD_FIRST_LINE: f32 = 1.17;

/// A text's line spacing as drawn: the value when finite and positive, else 1.
fn spacing(line_spacing: f32) -> f32 {
    if line_spacing.is_finite() && line_spacing > 0.0 {
        line_spacing
    } else {
        1.0
    }
}

/// Height of an outline-font line above its baseline, in ems (Liberation's ascent, 0.905,
/// rounded); the rest of [`OUTLINE_LINE_PITCH`] lies below the baseline.
pub const OUTLINE_ASCENT: f32 = 0.9;

/// Depth of an outline-font line below its baseline, in ems (Liberation's descent: 0.212 sans,
/// 0.216 serif). Altium sheets put the bottom of a text's character cell, this descent included,
/// on a bottom anchor; the sheet drawer lifts such texts by it.
pub const OUTLINE_DESCENT: f32 = 0.212;

/// The placement of an outline-font text, from [`Prim::outline_layout`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutlineLayout {
    /// Font size (em) in millimetres: the cap height over the typeface's cap ratio
    /// (Altium), or [`KICAD_OUTLINE_EM`] text sizes (KiCad).
    pub em: f32,
    /// Horizontal alignment on screen, after mirroring.
    pub h: HAlign,
    /// The glyphs are reflected left to right on screen, in the text's own frame: exactly one
    /// of text and view is mirrored.
    pub reflected: bool,
    /// Vertical alignment.
    pub v: VAlign,
    /// Screen angle in degrees, clockwise on a Y-down screen (SVG, egui).
    pub angle: f32,
    /// Distance between baselines, millimetres ([`OUTLINE_LINE_PITCH`] ems, or
    /// [`KICAD_OUTLINE_LINE_PITCH`] for KiCad text, times the text's
    /// line spacing).
    pub line_pitch: f32,
    /// Number of lines.
    pub lines: usize,
    /// KiCad text: how far the first line's baseline lies below the anchor, in millimetres
    /// along the text's own downward direction (negative above it), by KiCad's rule for
    /// the vertical alignment. Renderers put the baseline there. `None` for other text,
    /// which is aligned by the em box of its lines (and [`Self::baseline_on_anchor`]).
    pub first_baseline: Option<f32>,
    /// A bottom anchor is the first line's baseline (Altium); otherwise it is the bottom of
    /// the descenders of the last line (KiCad).
    pub baseline_on_anchor: bool,
    /// Altium's backslash overbars apply.
    pub net_bars: bool,
}

impl Prim {
    /// Bounding box, with the width of a stroke.
    pub fn bounds(&self) -> Bounds {
        match self {
            Prim::Fill { rings } => Bounds::of(rings.iter().flatten().copied()),
            Prim::Stroke { points, width, .. } => {
                Bounds::of(points.iter().copied()).expand(width / 2.0)
            }
            Prim::Circle {
                center,
                radius,
                width,
            } => {
                let r = radius + width / 2.0;
                Bounds::of([-r, r].map(|r| center.map(|c| c + r)))
            }
            Prim::Text { .. } => (self.stroke_bounds())
                .or_else(|| self.outline_text_box().map(Bounds::of))
                .unwrap_or(Bounds::EMPTY),
            Prim::Image {
                min, max, rotation, ..
            } => Bounds::of(image_corners(*min, *max, *rotation)),
        }
    }
}

/// A primitive with its colour and owner.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Item {
    /// Geometry.
    pub prim: Prim,
    /// Colour; `None` uses the layer colour.
    pub color: Option<Rgba>,
    /// The object it belongs to.
    pub owner: Option<Owner>,
    /// Board net, for net highlighting.
    pub net: Option<usize>,
    /// Gerber clear polarity: erases what the layer drew before it.
    pub clear: bool,
    /// Part of a text's lettering that is not a [`Prim::Text`]: filled TrueType ink, a
    /// knockout plate and its glyphs. Like text, it never widens a component's pick body.
    pub lettering: bool,
    /// Drawn in the keep-out style: a dashed outline that marks an area which holds no
    /// copper (a keep-out, a rule area, a zone saved unfilled). It is part of the picture
    /// but never copper, even on a copper layer. `false` from [`Item::new`].
    pub keepout: bool,
    /// The stroke around a filled board graphic, which belongs to its area: it is no line of
    /// its own. `false` from [`Item::new`].
    pub rim: bool,
}

impl Item {
    /// An item in the layer colour.
    pub fn new(prim: Prim) -> Self {
        Self {
            prim,
            color: None,
            owner: None,
            net: None,
            clear: false,
            lettering: false,
            keepout: false,
            rim: false,
        }
    }

    /// Sets the owner.
    #[must_use]
    pub fn owner(mut self, owner: Option<Owner>) -> Self {
        self.owner = owner;
        self
    }

    /// Sets the colour.
    #[must_use]
    pub fn color(mut self, color: Option<Rgba>) -> Self {
        self.color = color;
        self
    }

    /// Sets the net.
    #[must_use]
    pub fn net(mut self, net: Option<usize>) -> Self {
        self.net = net;
        self
    }

    /// Bounding box of the primitive.
    pub fn bounds(&self) -> Bounds {
        self.prim.bounds()
    }
}

/// What kind of content a layer holds, for default visibility and grouping in a legend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LayerKind {
    /// Copper.
    Copper,
    /// Silkscreen.
    Silkscreen,
    /// Solder mask openings.
    SolderMask,
    /// Solder paste.
    SolderPaste,
    /// Fabrication drawing.
    Fabrication,
    /// Courtyard.
    Courtyard,
    /// Board outline.
    Outline,
    /// Drill holes.
    Drill,
    /// Lines between copper that is not joined, or joined by a jumper.
    Ratsnest,
    /// Other mechanical or user layers.
    Other,
    /// A schematic sheet.
    Schematic,
}

/// The lines behind a layer, inside the frame of the drawing. Every tenth is stronger.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Grid {
    /// From one line to the next, in millimetres.
    pub pitch: f32,
    /// A point where two of the strong lines cross, such as the origin of a footprint. `None` for the top
    /// left corner of the [frame](Drawing::frame), as on paper.
    pub origin: Option<Pt>,
    /// Colour of the strong lines. The others have less than half of its opacity. `None` for a faint grey made
    /// for white paper.
    pub color: Option<Rgba>,
}

impl Grid {
    /// A grid from the corner of the frame, in grey.
    pub fn new(pitch: f32) -> Self {
        Self {
            pitch,
            origin: None,
            color: None,
        }
    }
}

/// One named layer of a drawing.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct DrawLayer {
    /// Stable key, such as `top_copper` or `holes`.
    pub key: String,
    /// The board layer it shows. `None` for the drill holes, the ratsnest, pad labels and sheets.
    pub layer: Option<Layer>,
    /// Display name, from the source when it has one.
    pub name: String,
    /// What the layer holds.
    pub kind: LayerKind,
    /// Default colour of its items.
    pub color: Rgba,
    /// Shown when the drawing opens.
    pub visible: bool,
    /// The grid behind it.
    pub grid: Option<Grid>,
    /// Items in drawing order.
    pub items: Vec<Item>,
}

impl DrawLayer {
    /// An empty layer.
    pub fn new(
        key: impl Into<String>,
        name: impl Into<String>,
        kind: LayerKind,
        color: Rgba,
        visible: bool,
    ) -> Self {
        Self {
            key: key.into(),
            layer: None,
            name: name.into(),
            kind,
            color,
            visible,
            grid: None,
            items: Vec::new(),
        }
    }

    /// A layer without items that is otherwise as this one.
    #[must_use]
    pub fn emptied(&self) -> Self {
        Self {
            key: self.key.clone(),
            layer: self.layer,
            name: self.name.clone(),
            kind: self.kind,
            color: self.color,
            visible: self.visible,
            grid: self.grid,
            items: Vec::new(),
        }
    }

    /// Whether a picture of `layers` shows this layer: one of them, or without a choice those
    /// that are [visible](Self::visible) when a drawing opens. The drill holes follow `holes`
    /// alone, plated edges go with the outline, and pad labels are shown whenever the drawing has them.
    pub fn is_chosen(&self, layers: Option<&[Layer]>, holes: bool) -> bool {
        match (self.key.as_str(), layers, self.layer) {
            (board::HOLES_KEY, ..) => holes,
            (board::EDGE_PLATING_KEY, Some(chosen), _) => chosen.contains(&Layer::BoardOutline),
            (board::PAD_LABELS_KEY, ..) | (_, None, _) => self.visible,
            (_, Some(chosen), Some(layer)) => chosen.contains(&layer),
            (_, Some(_), None) => false,
        }
    }

    /// Bounding box of every item.
    pub fn bounds(&self) -> Bounds {
        Bounds::around_all(self.items.iter().map(Item::bounds))
    }
}

/// An embedded image.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// MIME type such as `image/png`.
    pub mime: String,
    /// Encoded bytes.
    pub data: Vec<u8>,
}

impl Image {
    /// Writes the encoded bytes as base64 text at the end of `out`.
    pub fn write_base64(&self, out: &mut String) {
        base64::encode_into(&self.data, out);
    }
}

/// Body geometry used by the viewer independently of layer text and paint.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SelectionTargets {
    /// Pickable rectangles, including the empty interior of a schematic sheet link.
    #[cfg_attr(feature = "serde", serde(serialize_with = "saved::in_order"))]
    pub bodies: HashMap<Owner, Bounds>,
    /// Painted outline overrides, e.g. a symbol with extended pins.
    #[cfg_attr(feature = "serde", serde(serialize_with = "saved::in_order"))]
    pub outlines: HashMap<Owner, Bounds>,
    /// Objects on the reverse side of the board: the components mounted there, and their pads that do not reach
    /// the side in view.
    #[cfg_attr(feature = "serde", serde(serialize_with = "saved::set_in_order"))]
    pub opposite: std::collections::HashSet<Owner>,
    /// The component each part of a component belongs to (its pads). A component body is a
    /// pick target only while the component or one of its parts is drawn on a visible layer.
    #[cfg_attr(feature = "serde", serde(serialize_with = "saved::in_order"))]
    pub members: HashMap<Owner, Owner>,
}

/// A complete display list.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Drawing {
    /// Geometry and mounting-side information for pointer and selection feedback.
    pub targets: SelectionTargets,
    /// Layers, back to front.
    pub layers: Vec<DrawLayer>,
    /// Area to frame when fitting the view (the paper, or the board with a margin).
    pub frame: Bounds,
    /// Background colour.
    pub background: Rgba,
    /// Fill drawn under every layer (the board substrate), as even-odd rings of
    /// non-overlapping shapes ([`board::board_area`]); several outlines and islands inside
    /// cut-outs are allowed, so fill it with [`tess::Mesh2::fill_even_odd`].
    pub substrate: Option<(Vec<Vec<Pt>>, Rgba)>,
    /// Regional laminate fills above the base substrate and below all artwork.
    pub substrate_regions: Vec<(Vec<Vec<Pt>>, Rgba)>,
    /// Mirrored left to right (a board seen from below).
    pub mirrored: bool,
    /// Images referenced by [`Prim::Image`].
    pub images: Vec<Image>,
}

/// Smallest side of a picture, millimetres: a picture needs a positive size.
const MIN_PICTURE_SIDE: f32 = 0.001;

impl Drawing {
    /// A drawing of `layers` over `background`, framed by all of their items. The other fields
    /// are empty.
    ///
    /// ```
    /// use ecad_draw::{DrawLayer, Drawing, Item, LayerKind, Prim, Rgba};
    ///
    /// let mut art = DrawLayer::new("art", "Art", LayerKind::Other, Rgba::hex(0), true);
    /// art.items.push(Item::new(Prim::Circle {
    ///     center: [5.0, 5.0],
    ///     radius: 2.0,
    ///     width: 0.0,
    /// }));
    /// let drawing = Drawing::new(vec![art], Rgba::hex(0xff_ffff));
    /// assert_eq!(drawing.frame.max, [7.0, 7.0]);
    /// ```
    pub fn new(layers: Vec<DrawLayer>, background: Rgba) -> Self {
        let frame = Bounds::around_all(layers.iter().map(DrawLayer::bounds));
        Self {
            targets: SelectionTargets::default(),
            layers,
            frame,
            background,
            substrate: None,
            substrate_regions: Vec::new(),
            mirrored: false,
            images: Vec::new(),
        }
    }

    /// [`Drawing::frame`] with sides a picture can have: a side that is not positive (a margin
    /// that eats the board, a board that is one hairline) becomes a thousandth of a millimetre
    /// about its middle, one that is not finite 10 mm.
    pub fn picture_frame(&self) -> Bounds {
        let (mut min, mut max) = (self.frame.min, self.frame.max);
        for (a, b) in min.iter_mut().zip(&mut max) {
            if !(a.is_finite() && b.is_finite()) {
                (*a, *b) = (0.0, 10.0);
            } else if *b - *a < MIN_PICTURE_SIDE {
                let c = f32::midpoint(*a, *b);
                (*a, *b) = (c - MIN_PICTURE_SIDE / 2.0, c + MIN_PICTURE_SIDE / 2.0);
            }
        }
        Bounds { min, max }
    }

    /// The colour faded items blend towards: the paper of a schematic laid on a workspace
    /// ([`sheet::SheetTheme::workspace`]), otherwise the background.
    pub fn fade_color(&self) -> Rgba {
        match &self.substrate {
            Some((_, paper)) if self.layers.iter().all(|l| l.kind == LayerKind::Schematic) => {
                *paper
            }
            _ => self.background,
        }
    }

    /// The layer with `key`.
    pub fn layer(&self, key: &str) -> Option<&DrawLayer> {
        self.layers.iter().find(|l| l.key == key)
    }

    /// The layer that shows board layer `layer`.
    pub fn layer_of(&self, layer: Layer) -> Option<&DrawLayer> {
        self.layers.iter().find(|l| l.layer == Some(layer))
    }

    /// Bounds of every item, computed once for repeated pointer queries.
    pub fn item_bounds(&self) -> ItemBounds {
        ItemBounds(
            self.layers
                .iter()
                .map(|l| l.items.iter().map(Item::bounds).collect())
                .collect(),
        )
    }

    /// Owner bounds over visible layers, using body boxes for symbols and components.
    pub fn owner_bounds(&self, visible: impl Fn(&DrawLayer) -> bool) -> HashMap<Owner, Bounds> {
        self.owner_bounds_in(&self.item_bounds(), &visible)
    }

    /// [`Drawing::owner_bounds`] from bounds computed by [`Drawing::item_bounds`].
    pub fn owner_bounds_in(
        &self,
        bounds: &ItemBounds,
        visible: &dyn Fn(&DrawLayer) -> bool,
    ) -> HashMap<Owner, Bounds> {
        let mut out: HashMap<Owner, Bounds> = HashMap::new();
        for (l, lb) in self.layers.iter().zip(&bounds.0) {
            if !visible(l) {
                continue;
            }
            for (i, b) in l.items.iter().zip(lb) {
                if let Some(o) = i.owner {
                    out.entry(o).or_insert(Bounds::EMPTY).union(b);
                }
            }
        }
        if self.layers.iter().any(visible) {
            // A component whose every layer is hidden is not pickable (D4-7). Other bodies
            // (symbols, sheet links whose interior has no paint) always are.
            let shown: std::collections::HashSet<Owner> = out
                .keys()
                .map(|o| self.targets.members.get(o).copied().unwrap_or(*o))
                .collect();
            out.extend(
                self.targets
                    .bodies
                    .iter()
                    .filter(|(o, _)| !matches!(o, Owner::Component(_)) || shown.contains(o))
                    .map(|(&o, &b)| (o, b)),
            );
        }
        out
    }

    /// Owners whose primitives lie under `p` within `tolerance` millimetres, over visible
    /// layers, the most specific (smallest) first. Pads, pins, fields and labels precede the
    /// components and symbols that contain them.
    pub fn hit(&self, p: Pt, tolerance: f32, visible: impl Fn(&DrawLayer) -> bool) -> Vec<Owner> {
        let bounds = self.item_bounds();
        let owners = self.owner_bounds_in(&bounds, &visible);
        self.hit_in(&bounds, &owners, p, tolerance, &visible)
    }

    /// [`Drawing::hit`] from bounds computed by [`Drawing::item_bounds`] and
    /// [`Drawing::owner_bounds_in`] over the same visible layers.
    pub fn hit_in(
        &self,
        bounds: &ItemBounds,
        owners: &HashMap<Owner, Bounds>,
        p: Pt,
        tolerance: f32,
        visible: &dyn Fn(&DrawLayer) -> bool,
    ) -> Vec<Owner> {
        let mut found: HashMap<Owner, f32> = HashMap::new();
        for (l, lb) in self.layers.iter().zip(&bounds.0).rev() {
            if !visible(l) {
                continue;
            }
            // Walk front to back. A knockout hides earlier paint on this
            // layer only. Later copper and the layers below remain pickable.
            for (i, b) in l.items.iter().zip(lb).rev() {
                // The cheap box test first: most items are far from the pointer.
                if !b.expand(tolerance).contains(p) {
                    continue;
                }
                if let Some(o) = i.owner
                    && !self.targets.opposite.contains(&o)
                    && !matches!(o, Owner::SheetSymbol(_))
                {
                    let tol = if matches!(o, Owner::Field { .. } | Owner::Pad(_)) {
                        0.0
                    } else {
                        tolerance
                    };
                    if b.expand(tol).contains(p) && item_hit(i, p, tol) {
                        let area = b.area();
                        found
                            .entry(o)
                            .and_modify(|a| *a = a.min(area))
                            .or_insert(area);
                    }
                }
                if i.clear && b.contains(p) && item_hit(i, p, 0.0) {
                    break;
                }
            }
        }
        // Only the body rectangle is a sheet link. Its text can extend beyond
        // the target. The owner cache already accounts for layer visibility.
        for (&o, b) in &self.targets.bodies {
            if b.contains(p) && owners.contains_key(&o) && !self.targets.opposite.contains(&o) {
                found.entry(o).or_insert(b.area());
            }
        }
        let mut v: Vec<(Owner, f32)> = found.into_iter().collect();
        v.sort_by(|a, b| {
            rank(a.0)
                .cmp(&rank(b.0))
                .then(a.1.total_cmp(&b.1))
                .then(a.0.cmp(&b.0))
        });
        v.into_iter().map(|(o, _)| o).collect()
    }

    /// Pickable owners overlapping a marquee, including partial intersections.
    pub fn intersecting(&self, area: &Bounds, visible: impl Fn(&DrawLayer) -> bool) -> Vec<Owner> {
        self.intersecting_in(&self.owner_bounds(visible), area)
    }

    /// Pickable owners overlapping a marquee, from cached visible owner bounds.
    pub fn intersecting_in(&self, owners: &HashMap<Owner, Bounds>, area: &Bounds) -> Vec<Owner> {
        let mut hits: Vec<_> = owners
            .iter()
            .filter(|(o, b)| !self.targets.opposite.contains(o) && area.intersects(b))
            .map(|(o, _)| *o)
            .collect();
        hits.sort();
        hits
    }

    /// Pickable owners that lie wholly inside a marquee, from cached visible owner bounds.
    pub fn enclosed_in(&self, owners: &HashMap<Owner, Bounds>, area: &Bounds) -> Vec<Owner> {
        let mut inside = self.intersecting_in(owners, area);
        inside.retain(|o| {
            let b = owners.get(o);
            b.is_some_and(|b| area.contains(b.min) && area.contains(b.max))
        });
        inside
    }
}

/// The bounds of every item of a [`Drawing`], by layer, from [`Drawing::item_bounds`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemBounds(pub Vec<Vec<Bounds>>);

fn rank(o: Owner) -> u8 {
    match o {
        Owner::Pin { .. } | Owner::Pad(_) | Owner::SheetPin { .. } | Owner::Field { .. } => 0,
        Owner::Label(_) | Owner::Via(_) | Owner::Hole(_) | Owner::Probe(_) => 1,
        Owner::Track(_) | Owner::Wire(_) => 2,
        Owner::Component(_) | Owner::Symbol(_) => 3,
        Owner::Zone(_) => 4,
        Owner::Graphic(_) | Owner::Text(_) => 5,
        // Sheet symbols, and layers of a stack-up.
        _ => 6,
    }
}

fn item_hit(i: &Item, p: Pt, tol: f32) -> bool {
    match &i.prim {
        Prim::Fill { rings } => {
            let inside = rings.split_first().is_some_and(|(outline, holes)| {
                winds(outline, p) && !holes.iter().any(|h| winds(h, p))
            });
            inside || rings.iter().any(|r| dist_to_polyline(r, true, p) <= tol)
        }
        Prim::Stroke {
            points,
            width,
            closed,
        } => dist_to_polyline(points, *closed, p) <= width / 2.0 + tol,
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            let d = ((p[0] - center[0]).powi(2) + (p[1] - center[1]).powi(2)).sqrt();
            if *width > 0.0 {
                (d - radius).abs() <= width / 2.0 + tol
            } else {
                d <= radius + tol
            }
        }
        Prim::Text { .. } => {
            if i.clear
                && let Some(glyphs) = i.prim.stroke_text()
            {
                return glyphs
                    .strokes
                    .iter()
                    .any(|line| dist_to_polyline(line, false, p) <= glyphs.pen / 2.0 + tol);
            }
            // Normal labels, including pin text, own their full layout box.
            true
        }
        Prim::Image {
            min,
            max,
            rotation,
            opacity,
            ..
        } => {
            let ring = image_corners(*min, *max, *rotation);
            *opacity > 0.0 && (point_in_ring(&ring, p) || dist_to_polyline(&ring, true, p) <= tol)
        }
    }
}

/// Whether the edge from `a` to `b` crosses the ray that runs from `p` in the direction of X:
/// [`ecad_model::plane2d::crosses_right_of`] in the precision of a drawing.
fn crosses_right_of(a: Pt, b: Pt, p: Pt) -> bool {
    (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
}

/// Whether the closed ring winds around `p` a non-zero number of times.
fn winds(ring: &[Pt], p: Pt) -> bool {
    let mut turns = 0i64;
    for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        if crosses_right_of(a, b, p) {
            turns += if b[1] > a[1] { 1 } else { -1 };
        }
    }
    turns != 0
}

/// Whether `p` is inside the closed ring (even-odd).
pub fn point_in_ring(ring: &[Pt], p: Pt) -> bool {
    let mut inside = false;
    let n = ring.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if crosses_right_of(a, b, p) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Distance from `p` to a polyline.
pub fn dist_to_polyline(points: &[Pt], closed: bool, p: Pt) -> f32 {
    let mut best = f32::INFINITY;
    if points.len() == 1 {
        return ((p[0] - points[0][0]).powi(2) + (p[1] - points[0][1]).powi(2)).sqrt();
    }
    let n = points.len();
    let segs = if closed { n } else { n.saturating_sub(1) };
    for i in 0..segs {
        let a = points[i];
        let b = points[(i + 1) % n];
        best = best.min(dist_to_segment(a, b, p));
    }
    best
}

fn dist_to_segment(a: Pt, b: Pt, p: Pt) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (x, y) = (a[0] + t * dx, a[1] + t * dy);
    ((p[0] - x).powi(2) + (p[1] - y).powi(2)).sqrt()
}

/// Chord tolerance used when flattening arcs, in nanometres.
pub const TOLERANCE: f64 = 5_000.0;

/// The chord tolerance of an arc of `radius` nanometres: [`TOLERANCE`], or a fiftieth of a small radius, which
/// is at least 16 chords a turn. So a 0.1 mm drill does not collapse into a few chords, and no chord turns as
/// far into the next one as a corner does ([`measure`]).
fn arc_tolerance(radius: f64) -> f64 {
    if radius > 0.0 {
        TOLERANCE.min(radius / 50.0)
    } else {
        TOLERANCE
    }
}

/// Flattens a contour into millimetre points. An arc with a non-finite sweep is drawn as its
/// chord (CONTRACT D9: consumers never panic or loop on one).
pub fn contour_pts(c: &Contour) -> Vec<Pt> {
    let mut tolerance = TOLERANCE;
    let mut from = c.start;
    for s in &c.segments {
        if let PathSegment::Arc { center, .. } = s {
            tolerance = tolerance.min(arc_tolerance(from.distance(*center)));
        }
        from = s.end();
    }
    c.flatten(tolerance.max(1.0)).into_iter().map(pt).collect()
}

/// Flattens a polygon into rings (outline first).
pub fn polygon_rings(p: &Polygon) -> Vec<Vec<Pt>> {
    p.rings().map(contour_pts).collect()
}

/// A flattened shape: its points and whether they form a closed loop.
#[derive(Debug, Clone, PartialEq)]
pub struct Flat {
    /// Rings; open shapes have one.
    pub rings: Vec<Vec<Pt>>,
    /// Closed (fillable).
    pub closed: bool,
}

/// Flattens any model shape.
pub fn flatten_shape(s: &Shape) -> Flat {
    match s {
        Shape::Line { start, end } => Flat {
            rings: vec![vec![pt(*start), pt(*end)]],
            closed: false,
        },
        Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => {
            // Angles that are not finite count as 0, so such an arc is a point.
            let (start, sweep) = (finite_angle(*start_angle), finite_angle(*sweep));
            let tolerance = arc_tolerance(radius.unsigned_abs() as f64);
            let v = arc_points(*center, *radius, start, sweep, tolerance);
            Flat {
                rings: vec![v.into_iter().map(pt).collect()],
                closed: false,
            }
        }
        Shape::Circle { center, radius } => Flat {
            rings: vec![contour_pts(&Contour::circle(*center, *radius))],
            closed: true,
        },
        Shape::Ellipse {
            center,
            radius_x,
            radius_y,
            rotation,
        } => {
            // The chords of a circle around the ellipse. Never fewer than 48, so that small
            // ellipses look round when enlarged.
            let radius = radius_x.unsigned_abs().max(radius_y.unsigned_abs()) as f64;
            let n = arc_steps(radius, 360.0, TOLERANCE)
                .max(48)
                .next_multiple_of(4);
            let (s, c) = finite_angle(*rotation).to_radians().sin_cos();
            let ring = (0..n)
                .map(|i| {
                    let t = i as f64 / n as f64 * std::f64::consts::TAU;
                    let (x, y) = (*radius_x as f64 * t.cos(), *radius_y as f64 * t.sin());
                    pt(Point::from_f64(
                        center.x as f64 + x * c - y * s,
                        center.y as f64 + x * s + y * c,
                    ))
                })
                .collect();
            Flat {
                rings: vec![ring],
                closed: true,
            }
        }
        Shape::Rect {
            min,
            max,
            corner_radius,
        } => {
            let b = BBox::from_iter([*min, *max]);
            let c = Contour::rounded_rect(b.min, b.max, *corner_radius);
            Flat {
                rings: vec![contour_pts(&c)],
                closed: true,
            }
        }
        Shape::Polyline { points } => Flat {
            rings: vec![points.iter().map(|p| pt(*p)).collect()],
            closed: false,
        },
        Shape::Polygon(p) => Flat {
            rings: polygon_rings(p),
            closed: true,
        },
        Shape::Bezier { points } => {
            let [p0, p1, p2, p3] = points.map(|p| [p.x as f64 / 1e6, p.y as f64 / 1e6]);
            // Never fewer than 24, so that small curves look smooth when enlarged.
            let n = bezier_steps(points, TOLERANCE).max(24);
            let v = (0..=n)
                .map(|i| {
                    let t = i as f64 / n as f64;
                    let u = 1.0 - t;
                    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    [0, 1]
                        .map(|k| (w[0] * p0[k] + w[1] * p1[k] + w[2] * p2[k] + w[3] * p3[k]) as f32)
                })
                .collect();
            Flat {
                rings: vec![v],
                closed: false,
            }
        }
    }
}

/// Lengths of the marks and gaps of a dash style drawn `width` wide (KiCad's proportions:
/// dashes 11 widths long, dots a fifth of a width, gaps 4 widths), or `None` for solid.
pub fn dash_pattern(dash: ecad_model::geometry::Dash, width: f32) -> Option<Vec<f32>> {
    use ecad_model::geometry::Dash;
    let w = width.max(0.1);
    let (d, o, g) = (11.0 * w, 0.2 * w, 4.0 * w);
    match dash {
        Dash::Solid => None,
        Dash::Dash => Some(vec![d, g]),
        Dash::Dot => Some(vec![o, g]),
        Dash::DashDot => Some(vec![d, g, o, g]),
        Dash::DashDotDot => Some(vec![d, g, o, g, o, g]),
    }
}

/// A stroked primitive split into the marks of `dash` ([`dash_pattern`], [`dashed`]): an
/// outlined circle becomes chords within [`TOLERANCE`] first. Fills, filled circles, text and
/// solid strokes come back unchanged.
pub fn dash_prim(p: Prim, dash: ecad_model::geometry::Dash) -> Vec<Prim> {
    let pattern = match &p {
        Prim::Stroke { width, .. } => dash_pattern(dash, *width),
        Prim::Circle { width, .. } if *width > 0.0 => dash_pattern(dash, *width),
        _ => None,
    };
    let Some(pattern) = pattern else {
        return vec![p];
    };
    let (points, width, closed) = match p {
        Prim::Stroke {
            points,
            width,
            closed,
        } => (points, width, closed),
        Prim::Circle {
            center,
            radius,
            width,
        } => (tess::circle_path(center, radius), width, true),
        other => return vec![other],
    };
    dashed(&points, closed, &pattern)
        .into_iter()
        .map(|points| Prim::Stroke {
            points,
            width,
            closed: false,
        })
        .collect()
}

/// Most dash marks one line is split into; a longer line is drawn solid.
pub const MAX_DASH_MARKS: usize = 20_000;

/// Splits a polyline into the marks of a dash `pattern` (mark, gap, mark, gap…). A line
/// that would need more than [`MAX_DASH_MARKS`] marks comes back whole (solid).
pub fn dashed(points: &[Pt], closed: bool, pattern: &[f32]) -> Vec<Vec<Pt>> {
    let mut out = Vec::new();
    let period = pattern.iter().sum::<f32>();
    if points.len() < 2 || period <= 0.0 {
        return vec![points.to_vec()];
    }
    let mut pts = points.to_vec();
    if closed {
        pts.push(points[0]);
    }
    let total: f64 = pts
        .windows(2)
        .map(|w| f64::from((w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])))
        .sum();
    let marks = total / f64::from(period) * pattern.len() as f64 / 2.0;
    if marks.is_nan() || marks > MAX_DASH_MARKS as f64 {
        return vec![pts];
    }
    let (mut idx, mut left, mut on) = (0usize, pattern[0], true);
    let mut cur: Vec<Pt> = vec![pts[0]];
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        let mut t = 0.0;
        while seg - t > left {
            t += left;
            let p = [
                a[0] + (b[0] - a[0]) * t / seg,
                a[1] + (b[1] - a[1]) * t / seg,
            ];
            if on {
                cur.push(p);
                out.push(std::mem::take(&mut cur));
            } else {
                cur = vec![p];
            }
            on = !on;
            idx = (idx + 1) % pattern.len();
            left = pattern[idx];
        }
        left -= seg - t;
        if on {
            cur.push(b);
        }
    }
    if on && cur.len() >= 2 {
        out.push(cur);
    }
    out
}

/// The thinnest line a viewer draws, millimetres: what a zero stroke width
/// ([`ecad_model::geometry::Stroke`], "hairline") is drawn as on a board, and the width of
/// the outlines of unfilled zones and keep-outs.
pub const HAIRLINE: f32 = 0.05;

/// The width to draw a model stroke width (nanometres) at, as [`shape_prims`] takes it: the
/// width itself when positive, `0` (a hairline) for zero, and `-1` (not stroked) for a
/// negative width ([`ecad_model::geometry::Stroke::is_none`]).
pub fn stroke_width(width: Coord) -> f32 {
    match width.cmp(&0) {
        std::cmp::Ordering::Greater => len(width),
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Less => -1.0,
    }
}

/// Primitives for a shape drawn with a stroke `width` (millimetres) and optionally filled.
/// A negative (or NaN) width draws no stroke; a zero width draws a [`HAIRLINE`] wherever a
/// stroke is needed (open shapes and unfilled closed shapes), and nothing around a filled
/// closed shape. A filled circle with a stroke is one disc out to the outer edge of the
/// stroke.
pub fn shape_prims(s: &Shape, width: f32, filled: bool) -> Vec<Prim> {
    let stroked = width >= 0.0;
    let line = if width > 0.0 { width } else { HAIRLINE };
    if let Shape::Circle { center, radius } = s {
        return if filled {
            vec![Prim::Circle {
                center: pt(*center),
                radius: len(*radius) + width.max(0.0) / 2.0,
                width: 0.0,
            }]
        } else if stroked {
            vec![Prim::Circle {
                center: pt(*center),
                radius: len(*radius),
                width: line,
            }]
        } else {
            Vec::new()
        };
    }
    let f = flatten_shape(s);
    let mut out = Vec::new();
    if filled && f.closed {
        out.extend(tess::fill_prims(f.rings.clone()));
    }
    if stroked && (width > 0.0 || !filled || !f.closed) {
        for r in f.rings {
            out.push(Prim::Stroke {
                points: r,
                width: line,
                closed: f.closed,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_made_from_points_boxes_and_the_box_of_the_model() {
        let a = Bounds::of([[3.0, 1.0], [-1.0, 2.0]]);
        assert_eq!((a.min, a.max), ([-1.0, 1.0], [3.0, 2.0]));
        assert_eq!(
            a.corners(),
            [[-1.0, 1.0], [3.0, 1.0], [3.0, 2.0], [-1.0, 2.0]]
        );
        assert_eq!(Bounds::of([]), Bounds::EMPTY);
        let b = Bounds::of([[5.0, 5.0]]);
        let both = Bounds::around_all([a, Bounds::EMPTY, b]);
        assert_eq!((both.min, both.max), ([-1.0, 1.0], [5.0, 5.0]));
        let model = BBox::from_iter([Point::from_mm(1.0, 2.0), Point::from_mm(3.0, 4.0)]);
        let model = Bounds::from(model);
        assert_eq!((model.min, model.max), ([1.0, 2.0], [3.0, 4.0]));
        assert_eq!(Bounds::from(BBox::EMPTY), Bounds::EMPTY);
    }

    #[test]
    fn a_colour_moves_towards_another_and_keeps_its_opacity() {
        let (c, to) = (Rgba([0, 100, 255, 40]), Rgba([200, 100, 0, 255]));
        assert_eq!(c.toward(to, 0.25), Rgba([50, 100, 191, 40]));
        assert_eq!(c.toward(to, 1.0), to.with_alpha(40));
    }
}
