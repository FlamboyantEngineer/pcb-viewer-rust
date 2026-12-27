//! Stroke-font text layout.
//!
//! KiCad draws board text, and by default schematic text, with a single-stroke plotter font;
//! Altium draws its stroke-font board text the same way. [`layout`] turns a run of text into
//! polylines in millimetres so every renderer draws the same glyphs, at the same place, with
//! the same pen width as the source tool.
//!
//! The glyphs are those of the Newstroke font by Vladimir Uryvaev, released under CC0 1.0
//! (public domain dedication); see `NOTICE.md` next to this file. The layout code is written for
//! this crate.
//!
//! Glyph format: each glyph is a string of character pairs. Every character is a coordinate
//! offset from `'R'`. The first pair holds the left and right side bearings; the rest are
//! pen positions, with `" R"` lifting the pen. The cap height spans 21 units (Y from -12 at
//! the top of capitals to 9 on the baseline, Y down).

use std::collections::HashMap;
use std::sync::OnceLock;

use ecad_model::geometry::{HAlign, VAlign};

use crate::{Anchor, Bounds, Pt};

const GLYPHS: &str = include_str!("newstroke.txt");

/// Font units per cap height.
const UNITS: f32 = 21.0;
/// Y of the baseline in font units (Y down).
const BASELINE: f32 = 9.0;
/// The largest text thickness, in nanometres, that stands for "automatic": KiCad files write
/// 1 nm for it.
pub(crate) const AUTOMATIC_THICKNESS: i64 = 1;
/// Slant of italic text: horizontal shift per unit of height.
const ITALIC_TILT: f32 = 1.0 / 8.0;

struct Glyph {
    left: f32,
    right: f32,
    strokes: Vec<Vec<[f32; 2]>>,
}

/// The stroke font: glyphs for Latin, Greek, Cyrillic and common symbols.
pub struct StrokeFont {
    glyphs: HashMap<char, Glyph>,
}

impl std::fmt::Debug for StrokeFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StrokeFont")
            .field("glyphs", &self.glyphs.len())
            .finish()
    }
}

fn parse_glyph(data: &str) -> Option<Glyph> {
    let b = data.as_bytes();
    if b.len() < 2 {
        return None;
    }
    let c = |v: u8| f32::from(v) - f32::from(b'R');
    let mut strokes = Vec::new();
    let mut cur: Vec<[f32; 2]> = Vec::new();
    let (pairs, _) = b[2..].as_chunks::<2>();
    for pair in pairs {
        if pair == b" R" {
            if cur.len() > 1 {
                strokes.push(std::mem::take(&mut cur));
            }
            cur.clear();
        } else {
            cur.push([c(pair[0]), c(pair[1])]);
        }
    }
    if !cur.is_empty() {
        strokes.push(cur);
    }
    Some(Glyph {
        left: c(b[0]),
        right: c(b[1]),
        strokes,
    })
}

impl StrokeFont {
    /// The built-in Newstroke font.
    pub fn get() -> &'static StrokeFont {
        static FONT: OnceLock<StrokeFont> = OnceLock::new();
        FONT.get_or_init(|| {
            let glyphs = GLYPHS
                .lines()
                .filter_map(|l| {
                    let (cp, data) = l.split_once(' ')?;
                    let ch = char::from_u32(u32::from_str_radix(cp, 16).ok()?)?;
                    Some((ch, parse_glyph(data)?))
                })
                .collect();
            StrokeFont { glyphs }
        })
    }

    fn glyph(&self, c: char) -> &Glyph {
        self.glyphs
            .get(&c)
            .or_else(|| self.glyphs.get(&'?'))
            .expect("the font has '?'")
    }

    /// Whether the font has a glyph for `c`. Another character is drawn as a question mark.
    pub fn has(&self, c: char) -> bool {
        self.glyphs.contains_key(&c)
    }

    /// Advance of `c` in cap heights, at a glyph width equal to the cap height.
    pub fn advance(&self, c: char) -> f32 {
        let g = self.glyph(c);
        (g.right - g.left) / UNITS
    }
}

pub use ecad_model::geometry::TextMetrics as Metrics;

/// Font and placement of a run of stroke text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeStyle {
    /// Cap height, millimetres.
    pub height: f32,
    /// Glyph width (the width a glyph as wide as it is tall would take), millimetres; zero
    /// uses the height.
    pub width: f32,
    /// Pen width, millimetres; zero, or a nanometre as KiCad files write it, picks the tool's
    /// default for the height.
    pub thickness: f32,
    /// Bold (a heavier default pen).
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// Mirrored left to right about the anchor.
    pub mirrored: bool,
    /// Counter-clockwise rotation about the anchor, degrees.
    pub rotation: f32,
    /// Anchoring.
    pub anchor: Anchor,
    /// Placement rules.
    pub metrics: Metrics,
    /// Width the ink of a single line must span (Altium's autosized box less its pen and
    /// border), or zero.
    pub fit: f32,
    /// Multiplier of the line pitch (KiCad's `line_spacing`); `1.0` is the font's own.
    pub line_spacing: f32,
}

impl StrokeStyle {
    /// The pen width used: the given thickness, or the tool's default for the height.
    pub fn pen(&self) -> f32 {
        if self.thickness > crate::len(AUTOMATIC_THICKNESS) {
            self.thickness
        } else if self.bold {
            self.height / 5.0
        } else {
            self.height / 8.0
        }
    }

    fn glyph_width(&self) -> f32 {
        if self.width > 0.0 {
            self.width
        } else {
            self.height
        }
    }
}

/// Stroke text laid out in drawing coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeText {
    /// Polylines to stroke with round caps and joins.
    pub strokes: Vec<Vec<Pt>>,
    /// Pen width.
    pub pen: f32,
    /// Bounds of the ink, pen included.
    pub bounds: Bounds,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Normal,
    Sub,
    Super,
}

struct Run {
    text: String,
    overbar: bool,
    script: Script,
}

/// Splits KiCad text markup (`~{overbar}`, `_{subscript}`, `^{superscript}`) into runs.
fn runs(line: &str) -> Vec<Run> {
    let mut out = vec![Run {
        text: String::new(),
        overbar: false,
        script: Script::Normal,
    }];
    let mut stack: Vec<(bool, Script)> = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let state = |stack: &[(bool, Script)]| stack.last().copied().unwrap_or((false, Script::Normal));
    while i < chars.len() {
        let c = chars[i];
        let opens = matches!(c, '~' | '_' | '^') && chars.get(i + 1) == Some(&'{');
        if opens {
            let (ob, sc) = state(&stack);
            let next = match c {
                '~' => (true, sc),
                '_' => (ob, Script::Sub),
                _ => (ob, Script::Super),
            };
            stack.push(next);
            out.push(Run {
                text: String::new(),
                overbar: next.0,
                script: next.1,
            });
            i += 2;
            continue;
        }
        if c == '}' && !stack.is_empty() {
            stack.pop();
            let (ob, sc) = state(&stack);
            out.push(Run {
                text: String::new(),
                overbar: ob,
                script: sc,
            });
            i += 1;
            continue;
        }
        out.last_mut().expect("never empty").text.push(c);
        i += 1;
    }
    out.retain(|r| !r.text.is_empty());
    out
}

/// Text with KiCad markup removed, as it reads.
#[cfg(test)]
fn plain(text: &str) -> String {
    text.lines()
        .map(|l| runs(l).into_iter().map(|r| r.text).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn script_scale(s: Script) -> f32 {
    if s == Script::Normal { 1.0 } else { 0.8 }
}

/// Characters between two tab stops.
const TAB_COLUMNS: usize = 4;
/// More stops than any line reaches; keeps a line of extreme width finite.
const MAX_TAB_STOP: f32 = 1e6;

/// The stop a tab moves to, as `(position, column)`, from `x` with `typed` characters before
/// the tab on the line. Stops are at every fourth column, and the stop of column `c` lies
/// `c - 1` glyph widths and a space from the start of the line. The tab takes the first one
/// whose column is past the characters and which lies past `x`.
fn tab_stop(font: &StrokeFont, x: f32, typed: usize, glyph_w: f32) -> (f32, usize) {
    let offset = font.advance(' ') - 1.0;
    let columns_drawn = (x / glyph_w - offset).clamp(0.0, MAX_TAB_STOP);
    let column = (typed.max(columns_drawn as usize) / TAB_COLUMNS + 1) * TAB_COLUMNS;
    (glyph_w * (column as f32 + offset), column)
}

/// Width of one line's advances, in millimetres.
fn line_advance(font: &StrokeFont, line: &str, glyph_w: f32) -> f32 {
    let (mut x, mut count) = (0.0, 0);
    for r in runs(line) {
        let k = glyph_w * script_scale(r.script);
        for c in r.text.chars() {
            if c == '\t' {
                (x, count) = tab_stop(font, x, count, glyph_w);
                continue;
            }
            count += 1;
            if !c.is_control() {
                x += font.advance(c) * k;
            }
        }
    }
    x
}

/// Advance width of one line of stroke text (markup removed, tabs to their stops), in
/// millimetres, without the pen.
pub fn line_width(line: &str, style: &StrokeStyle) -> f32 {
    line_advance(StrokeFont::get(), line, style.glyph_width())
}

/// Lays out `text` (lines split on `\n`) anchored at `position`.
pub fn layout(text: &str, position: Pt, style: &StrokeStyle) -> StrokeText {
    let font = StrokeFont::get();
    let h = style.height;
    let gw = style.glyph_width();
    let pen = style.pen();
    let lines: Vec<&str> = text.split('\n').collect();
    let n = lines.len() as f32;
    let (pitch, first_baseline) = baselines(style, n);
    let pad = match style.metrics {
        Metrics::KiCad => pen,
        Metrics::Altium => 0.0,
    };
    let (sin, cos) = style.rotation.to_radians().sin_cos();
    let mirror = if style.mirrored { -1.0 } else { 1.0 };
    let place = |x: f32, y: f32| -> Pt {
        let x = x * mirror;
        [
            position[0] + x * cos - y * sin,
            position[1] + x * sin + y * cos,
        ]
    };
    let mut out = StrokeText {
        strokes: Vec::new(),
        pen,
        bounds: Bounds::EMPTY,
    };
    let tilt = if style.italic { ITALIC_TILT } else { 0.0 };
    let single = lines.len() == 1;
    for (li, line) in lines.iter().enumerate() {
        let baseline = first_baseline - li as f32 * pitch;
        let mut local: Vec<Vec<[f32; 2]>> = Vec::new();
        let mut x = 0.0;
        let mut count = 0;
        for r in runs(line) {
            let k = script_scale(r.script);
            let (sx, sy) = (gw * k / UNITS, h * k / UNITS);
            // KiCad moves a script run's baseline by 0.15 (down) or 0.35 (up) of its 0.8×
            // size (D5-5).
            let shift = match r.script {
                Script::Normal => 0.0,
                Script::Sub => -0.12 * h,
                Script::Super => 0.28 * h,
            };
            let start = x;
            for c in r.text.chars() {
                if c == '\t' {
                    (x, count) = tab_stop(font, x, count, gw);
                    continue;
                }
                count += 1;
                if c.is_control() {
                    continue;
                }
                let g = font.glyph(c);
                for s in &g.strokes {
                    local.push(
                        s.iter()
                            .map(|p| {
                                let up = (BASELINE - p[1]) * sy;
                                [x + (p[0] - g.left) * sx + up * tilt, shift + up]
                            })
                            .collect(),
                    );
                }
                x += (g.right - g.left) * sx;
            }
            if r.overbar {
                // The bar sits at the line's full-size height whatever script the run is in
                // (D5-5).
                let y = h * 1.2 + pen / 2.0;
                let tl = h * 1.2 * tilt;
                local.push(vec![[start + pen / 2.0 + tl, y], [x - pen / 2.0 + tl, y]]);
            }
        }
        // Width of the anchor box and where the glyph origins start inside it.
        let (mut w, mut x0) = (x + pad, pad / 2.0);
        if style.fit > 0.0 && single && !line.starts_with(' ') && !line.ends_with(' ') {
            let xs = local.iter().flatten().map(|p| p[0]);
            let lo = xs.clone().fold(f32::INFINITY, f32::min);
            let hi = xs.fold(f32::NEG_INFINITY, f32::max);
            if hi > lo {
                let k = style.fit / (hi - lo);
                for p in local.iter_mut().flatten() {
                    p[0] = (p[0] - lo) * k;
                }
                (w, x0) = (style.fit, 0.0);
            }
        }
        let left = match style.anchor.h {
            HAlign::Left => 0.0,
            HAlign::Center => -w / 2.0,
            HAlign::Right => -w,
        } + x0;
        out.strokes.extend(local.into_iter().map(|s| {
            s.into_iter()
                .map(|p| place(left + p[0], baseline + p[1]))
                .collect()
        }));
    }
    for s in &out.strokes {
        for p in s {
            out.bounds.include(*p);
        }
    }
    if !out.bounds.is_empty() {
        out.bounds = out.bounds.expand(pen / 2.0);
    }
    out
}

/// The box stroke text covers, from its advances rather than its strokes: cheap enough
/// for hit-testing every frame. Descenders and the pen are included.
pub fn bounds(text: &str, position: Pt, style: &StrokeStyle) -> Bounds {
    let font = StrokeFont::get();
    let h = style.height;
    let pen = style.pen();
    let lines: Vec<&str> = text.split('\n').collect();
    let n = lines.len() as f32;
    let (pitch, first) = baselines(style, n);
    let pad = if style.metrics == Metrics::KiCad {
        pen
    } else {
        0.0
    };
    let w = if style.fit > 0.0 && lines.len() == 1 {
        style.fit
    } else {
        lines
            .iter()
            .map(|l| line_advance(font, l, style.glyph_width()))
            .fold(0.0, f32::max)
            + pad
    };
    let left = match style.anchor.h {
        HAlign::Left => 0.0,
        HAlign::Center => -w / 2.0,
        HAlign::Right => -w,
    };
    let top = first + h * 1.25;
    let bottom = first - (n - 1.0) * pitch - h * 0.35;
    let slant = if style.italic { h * ITALIC_TILT } else { 0.0 };
    let (sin, cos) = style.rotation.to_radians().sin_cos();
    let mirror = if style.mirrored { -1.0 } else { 1.0 };
    let mut b = Bounds::EMPTY;
    for (x, y) in [
        (left, bottom),
        (left + w + slant, bottom),
        (left + w + slant, top),
        (left, top),
    ] {
        let x = x * mirror;
        b.include([
            position[0] + x * cos - y * sin,
            position[1] + x * sin + y * cos,
        ]);
    }
    b.expand(pen / 2.0)
}

/// Line pitch and the first line's baseline offset from the anchor (Y up).
pub(crate) fn baselines(style: &StrokeStyle, n: f32) -> (f32, f32) {
    let h = style.height;
    let pen = style.pen();
    let pitch = 1.61 * h * style.line_spacing;
    let first = match style.metrics {
        Metrics::KiCad => {
            // Measured on KiCad's plotted output.
            let top = -(1.046 * h - 0.04 * pen);
            let bottom = 0.125 * h + 0.04 * pen;
            match style.anchor.v {
                VAlign::Top => top,
                VAlign::Bottom => bottom + (n - 1.0) * pitch,
                VAlign::Middle => f32::midpoint(top, bottom) + (n - 1.0) * pitch / 2.0,
            }
        }
        Metrics::Altium => match style.anchor.v {
            VAlign::Top => -h,
            // Altium stacks further lines below the first, which sits on the anchor.
            VAlign::Bottom => 0.0,
            VAlign::Middle => -h / 2.0 + (n - 1.0) * pitch / 2.0,
        },
    };
    (pitch, first)
}

/// Splits text with overbar markup into plain text and a flag per character: KiCad's
/// `~{…}`, or Altium's backslash after each barred character when `backslash` is set (net
/// identifiers only; elsewhere a backslash is a character, as in a Windows path).
pub fn overbars(text: &str, backslash: bool) -> (String, Vec<bool>) {
    let mut out = String::new();
    let mut flags = Vec::new();
    if text.contains("~{") || text.contains("_{") || text.contains("^{") {
        for r in runs(text) {
            for c in r.text.chars() {
                out.push(c);
                flags.push(r.overbar);
            }
        }
    } else if backslash && text.contains('\\') {
        for c in text.chars() {
            if c == '\\' {
                if let Some(f) = flags.last_mut() {
                    *f = true;
                }
            } else {
                out.push(c);
                flags.push(false);
            }
        }
    } else {
        out = text.to_owned();
        flags = vec![false; text.chars().count()];
    }
    (out, flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(h: HAlign, v: VAlign) -> StrokeStyle {
        StrokeStyle {
            height: 1.0,
            width: 1.0,
            thickness: 0.1,
            bold: false,
            italic: false,
            mirrored: false,
            rotation: 0.0,
            anchor: Anchor { h, v },
            metrics: Metrics::KiCad,
            fit: 0.0,
            line_spacing: 1.0,
        }
    }

    /// D5-7: the line pitch is the font pitch times the line spacing; a bottom anchor
    /// keeps the last line in place and pushes the first one up.
    #[test]
    fn line_spacing_multiplies_the_pitch() {
        let one = style(HAlign::Left, VAlign::Bottom);
        let two = StrokeStyle {
            line_spacing: 2.0,
            ..one
        };
        let (p1, f1) = baselines(&one, 2.0);
        let (p2, f2) = baselines(&two, 2.0);
        assert!(
            (p1 - 1.61).abs() < 1e-6 && (p2 - 3.22).abs() < 1e-6,
            "{p1} {p2}"
        );
        assert!((f2 - p2 - (f1 - p1)).abs() < 1e-6, "last baseline stays");
        let b1 = bounds("L1\nL2", [0.0, 0.0], &one);
        let b2 = bounds("L1\nL2", [0.0, 0.0], &two);
        let (h1, h2) = (b1.max[1] - b1.min[1], b2.max[1] - b2.min[1]);
        assert!((h2 - h1 - 1.61).abs() < 1e-4, "{h1} {h2}");
    }

    /// D5-5: a script run is 0.8 high with its baseline 0.12 h below (sub) or 0.28 h above
    /// (super) the line's; an overbar over a script sits where it sits over normal text.
    #[test]
    fn scripts_sit_where_kicad_puts_them() {
        let st = style(HAlign::Left, VAlign::Bottom);
        let base = layout("X", [0.0, 0.0], &st);
        let lo = |t: &StrokeText, from: usize| {
            t.strokes[from..]
                .iter()
                .flatten()
                .map(|p| p[1])
                .fold(f32::INFINITY, f32::min)
        };
        let n = base.strokes.len();
        let baseline = lo(&base, 0);
        let sub = layout("X_{I}", [0.0, 0.0], &st);
        let sup = layout("X^{I}", [0.0, 0.0], &st);
        assert!(
            (lo(&sub, n) - baseline + 0.12).abs() < 1e-4,
            "{}",
            lo(&sub, n)
        );
        assert!(
            (lo(&sup, n) - baseline - 0.28).abs() < 1e-4,
            "{}",
            lo(&sup, n)
        );
        let bar_y = |t: &StrokeText| t.strokes.last().unwrap()[0][1];
        let plain_bar = bar_y(&layout("~{X}", [0.0, 0.0], &st));
        let script_bar = bar_y(&layout("X_{~{I}}", [0.0, 0.0], &st));
        assert!(
            (plain_bar - script_bar).abs() < 1e-4,
            "{plain_bar} {script_bar}"
        );
    }

    fn ink_x(t: &StrokeText) -> (f32, f32) {
        let xs = t.strokes.iter().flatten().map(|p| p[0]);
        (
            xs.clone().fold(f32::INFINITY, f32::min),
            xs.fold(f32::NEG_INFINITY, f32::max),
        )
    }

    /// DR17: a tab draws nothing and moves to KiCad's next tab column.
    #[test]
    fn tabs_advance_to_the_next_column_and_draw_nothing() {
        let st = style(HAlign::Left, VAlign::Bottom);
        let tab = layout("A\tB", [0.0, 0.0], &st);
        let plain = layout("AB", [0.0, 0.0], &st);
        assert_eq!(tab.strokes.len(), plain.strokes.len());
        let spaced = layout("A B", [0.0, 0.0], &st);
        assert!(
            ink_x(&tab).1 > ink_x(&spaced).1 + 0.5,
            "{:?} {:?}",
            ink_x(&tab),
            ink_x(&spaced)
        );
        // B starts at column 3 plus a space: 3 glyph widths plus the space advance.
        let font = StrokeFont::get();
        let b_left = ink_x(&tab).1 - (ink_x(&plain).1 - ink_x(&layout("A", [0.0, 0.0], &st)).1);
        let want = 3.0 + font.advance(' ') + st.pen() / 2.0;
        assert!(
            b_left > want - 0.5 && b_left < want + 0.5,
            "{b_left} {want}"
        );
        // Bounds and layout agree on the width.
        let b = bounds("A\tB", [0.0, 0.0], &st);
        assert!(b.max[0] >= ink_x(&tab).1);
        // Other control characters are zero-width and draw nothing.
        assert_eq!(layout("A\u{7}B", [0.0, 0.0], &st), plain);
    }

    fn baseline(t: &StrokeText) -> f32 {
        t.strokes
            .iter()
            .flatten()
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn has_basic_glyphs() {
        let f = StrokeFont::get();
        for c in "AZaz09-+_.,µΩ°±".chars() {
            assert!(f.glyphs.contains_key(&c), "missing {c}");
        }
        assert!((f.advance('H') - 22.0 / 21.0).abs() < 1e-6);
    }

    /// PV-FONT-1.8: the readers' advances are those of the glyphs.
    #[test]
    fn the_model_knows_the_advances_of_the_glyphs() {
        let font = StrokeFont::get();
        for c in (' '..='~').chain('\u{a0}'..='ÿ') {
            let model = ecad_model::lettering::stroke_advance(c);
            let glyph = f64::from(font.advance(c));
            assert!((model - glyph).abs() < 1e-6, "{c:?}: {model} {glyph}");
        }
    }

    // Reference values come from KiCad 7's SVG plotter for an "H" 1 mm tall with a 0.1 mm pen
    // at (20, 20); the plotter's Y points down.
    #[test]
    fn matches_kicad_placement() {
        let t = layout("H", [20.0, 0.0], &style(HAlign::Center, VAlign::Middle));
        let (a, b) = ink_x(&t);
        assert!((a - 19.7143).abs() < 1e-3 && (b - 20.2857).abs() < 1e-3);
        assert!((baseline(&t) + 0.4574).abs() < 2e-3, "{}", baseline(&t));
        let t = layout("H", [20.0, 0.0], &style(HAlign::Right, VAlign::Top));
        assert!((ink_x(&t).1 - 19.6961).abs() < 0.02);
        assert!((baseline(&t) + 1.0424).abs() < 2e-3);
        let t = layout("H", [20.0, 0.0], &style(HAlign::Left, VAlign::Bottom));
        assert!((ink_x(&t).0 - 20.3039).abs() < 0.02);
        assert!((baseline(&t) - 0.1276).abs() < 2e-3);
        let t = layout(
            "HH\nHH",
            [40.0, 0.0],
            &style(HAlign::Center, VAlign::Middle),
        );
        let (a, b) = ink_x(&t);
        assert!((a - 39.1905).abs() < 1e-3 && (b - 40.8095).abs() < 1e-3);
        assert!((baseline(&t) + 1.2624).abs() < 3e-3, "{}", baseline(&t));
    }

    #[test]
    fn overbar_markup() {
        assert_eq!(
            overbars("R\\S\\T", true),
            ("RST".to_owned(), vec![true, true, false])
        );
        assert_eq!(
            overbars("~{CS}x", true),
            ("CSx".to_owned(), vec![true, true, false])
        );
    }

    #[test]
    fn bounds_cover_the_ink() {
        let mut s = style(HAlign::Center, VAlign::Middle);
        for r in [0.0, 30.0, 90.0] {
            s.rotation = r;
            let ink = layout("Rg_{1}", [3.0, 4.0], &s).bounds;
            let b = bounds("Rg_{1}", [3.0, 4.0], &s);
            assert!(
                b.contains(ink.min) && b.contains(ink.max),
                "{r}: {b:?} {ink:?}"
            );
        }
    }

    #[test]
    fn markup_is_not_drawn() {
        assert_eq!(plain("~{RESET}"), "RESET");
        assert_eq!(plain("V_{CC}"), "VCC");
        let bar = layout("~{R}", [0.0, 0.0], &style(HAlign::Left, VAlign::Bottom));
        let plain_r = layout("R", [0.0, 0.0], &style(HAlign::Left, VAlign::Bottom));
        assert_eq!(bar.strokes.len(), plain_r.strokes.len() + 1);
    }

    #[test]
    fn rotation_and_mirror() {
        let mut s = style(HAlign::Left, VAlign::Bottom);
        s.rotation = 90.0;
        let t = layout("HHH", [0.0, 0.0], &s);
        assert!(t.bounds.size()[1] > t.bounds.size()[0]);
        assert!(t.bounds.min[1] > -0.1);
        s.rotation = 0.0;
        s.mirrored = true;
        let t = layout("HHH", [0.0, 0.0], &s);
        assert!(t.bounds.max[0] < 0.1);
    }
}
