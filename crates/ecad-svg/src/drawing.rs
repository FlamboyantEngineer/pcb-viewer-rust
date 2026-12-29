//! Writes an [`ecad_draw::Drawing`] as SVG.
//!
//! Drawings are in Y-up millimetres; SVG user units here are millimetres, Y-down, and a
//! mirrored drawing (a board seen from below) is flipped left to right.

use std::fmt::Write as _;

use ecad_draw::lettering::{Fonts, text_ink_with};
use ecad_draw::tess::resolve_fill;
use ecad_draw::{Bounds, DrawLayer, Drawing, Item, Prim, Pt, Rgba, TextFont};
use ecad_model::geometry::{HAlign, VAlign};

/// Writes a number compactly at the end of `out`: at most four decimals, no trailing zeros
/// and no minus on zero.
fn num(out: &mut String, v: f32) {
    // In ten-thousandths, which is exact in f64 for every f32; much faster than formatting
    // the float, and the same digits.
    let scaled = (f64::from(v) * 1e4).round_ties_even();
    if scaled.is_nan() || scaled.abs() >= 1e15 {
        // Not a number, or so large that it has no decimals.
        let _ = write!(out, "{v:.0}");
        return;
    }
    if scaled < 0.0 {
        out.push('-');
    }
    let scaled = scaled.abs() as u64;
    let _ = write!(out, "{}", scaled / 10_000);
    let mut decimals = scaled % 10_000;
    if decimals > 0 {
        out.push('.');
        while decimals > 0 {
            out.push(char::from(b'0' + (decimals / 1000) as u8));
            decimals = decimals % 1000 * 10;
        }
    }
}

/// [`num`] as a string of its own, for the places that write few numbers.
fn n(v: f32) -> String {
    let mut s = String::new();
    num(&mut s, v);
    s
}

/// Escapes text for XML, dropping the characters XML 1.0 does not allow (control
/// characters other than tab, line feed and carriage return, U+FFFE and U+FFFF), which
/// would make the whole document unreadable.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// The `fill="…"` (or `stroke`) attribute pair of a colour, with its opacity when not opaque.
fn paint(out: &mut String, attr: &str, c: Rgba) {
    let [r, g, b, a] = c.0;
    let _ = write!(out, r##"{attr}="#{r:02x}{g:02x}{b:02x}""##);
    if a < 255 {
        let _ = write!(out, r#" {attr}-opacity="{}""#, n(f32::from(a) / 255.0));
    }
}

/// Whether a primitive has finite coordinates and, for a line, a pen: anything else draws
/// nothing in the other views and has no valid attributes here.
fn drawable(prim: &Prim) -> bool {
    let finite = |p: &Pt| p.iter().all(|v| v.is_finite());
    match prim {
        Prim::Fill { rings } => rings.iter().flatten().all(finite),
        Prim::Stroke { points, width, .. } => {
            width.is_finite() && *width > 0.0 && points.iter().all(finite)
        }
        Prim::Circle {
            center,
            radius,
            width,
        } => finite(center) && radius.is_finite() && width.is_finite(),
        Prim::Text {
            position, height, ..
        } => finite(position) && height.is_finite(),
        Prim::Image { min, max, .. } => finite(min) && finite(max),
    }
}

/// The corners of the drawing's frame, with a size a `viewBox` can have.
fn frame(d: &Drawing) -> (Pt, Pt) {
    let b = d.picture_frame();
    (b.min, b.max)
}

/// Part of a layer: items to draw, then the clear items that follow them, both written.
struct Run {
    dark: String,
    clear: String,
}

/// What the strokes of a layer inherit from its group; everything filled names its fill.
const STROKES: &str = r#"fill="none" stroke-linecap="round" stroke-linejoin="round""#;

/// Stands for the document's id in mask ids until the document is complete. [`esc`] keeps
/// it out of any text.
const DOC: &str = "\u{1}";

/// How a drawing is written.
#[derive(Debug, Clone, Copy, Default)]
pub struct SvgOptions<'a> {
    /// Writes outline text as filled paths with the string in `aria-label`, so that it looks the
    /// same in every reader. Otherwise it is `<text>` in the fonts of the reader. The letters are
    /// those of [`fonts`](Self::fonts) and of the bundled faces, which need the feature
    /// `liberation-fonts`: without either, text stays `<text>`.
    pub text_as_paths: bool,
    /// Fonts of the host. A stroke text with a character that only these have is written in their
    /// letters whether [`text_as_paths`](Self::text_as_paths) is set or not.
    pub fonts: Fonts<'a>,
    /// Says on each element what it belongs to: `data-owner`, the text of an
    /// [`Owner`](ecad_draw::Owner) such as `pad-12`, and `data-net`, the index of its net.
    pub owners: bool,
}

struct W<'a> {
    out: String,
    mirrored: bool,
    drawing: &'a Drawing,
    options: &'a SvgOptions<'a>,
    /// Attributes of the elements of the item being written, each after a space.
    marks: String,
}

impl W<'_> {
    fn x(&self, x: f32) -> f32 {
        if self.mirrored { -x } else { x }
    }

    fn pt(&mut self, p: Pt) {
        let x = self.x(p[0]);
        num(&mut self.out, x);
        self.out.push(' ');
        num(&mut self.out, -p[1]);
    }

    /// The `d="…"` attribute of every ring (or polyline) with a point. A line of one point
    /// repeats it: a path without a segment is not drawn, one without length is a dot.
    fn path(&mut self, rings: &[Vec<Pt>], close: bool) {
        self.out.push_str("d=\"");
        for r in rings.iter().filter(|r| !r.is_empty()) {
            for (i, p) in r.iter().enumerate() {
                self.out.push(if i == 0 { 'M' } else { 'L' });
                self.pt(*p);
            }
            if close {
                self.out.push('Z');
            } else if let [p] = r[..] {
                self.out.push('L');
                self.pt(p);
            }
        }
        self.out.push('"');
    }

    /// The colour and width of a stroke, closing its element. That it has no fill and round
    /// caps and joins is written once, on the layer's group ([`STROKES`]).
    fn stroke(&mut self, color: Rgba, width: f32) {
        self.out.push(' ');
        paint(&mut self.out, "stroke", color);
        self.out.push_str(" stroke-width=\"");
        num(&mut self.out, width);
        self.out.push_str("\"/>");
    }

    /// Opens the element `name` of the item being written.
    fn open(&mut self, name: &str) {
        self.out.push('<');
        self.out.push_str(name);
        self.out.push_str(&self.marks);
        self.out.push(' ');
    }

    /// An area filled by the even-odd rule.
    fn area(&mut self, rings: &[Vec<Pt>], color: Rgba) {
        self.open("path");
        self.filled(rings, color);
    }

    /// The rest of the open `<path` of an area.
    fn filled(&mut self, rings: &[Vec<Pt>], color: Rgba) {
        self.path(rings, true);
        self.out.push(' ');
        paint(&mut self.out, "fill", color);
        self.out.push_str(r#" fill-rule="evenodd"/>"#);
    }

    fn item(&mut self, it: &Item, layer_color: Rgba) {
        if self.options.owners {
            if let Some(owner) = it.owner {
                let _ = write!(self.marks, r#" data-owner="{owner}""#);
            }
            if let Some(net) = it.net {
                let _ = write!(self.marks, r#" data-net="{net}""#);
            }
        }
        self.prim(&it.prim, it.color.unwrap_or(layer_color));
        self.marks.clear();
    }

    /// The items of a clear run as they go into a mask.
    fn clears(&mut self, run: &[&Item]) -> String {
        let body = std::mem::take(&mut self.out);
        for it in run {
            self.prim(&it.prim, Rgba::hex(0));
        }
        std::mem::replace(&mut self.out, body)
    }

    /// Opens a group that loses what the clear items of `runs` cover, never painting over
    /// the layers beneath: the mask and `<g mask>`. `known` is a mask of the same items
    /// already in the document. Returns the mask used.
    fn open_masked(&mut self, runs: &[Run], known: Option<usize>, masks: &mut usize) -> usize {
        if let Some(id) = known {
            let _ = write!(self.out, r#"<g mask="url(#clear{DOC}-{id})">"#);
            return id;
        }
        let id = *masks;
        *masks += 1;
        let (min, max) = frame(self.drawing);
        let (w, h) = (max[0] - min[0], max[1] - min[1]);
        let (x0, x1) = (self.x(min[0]), self.x(max[0]));
        let _ = write!(
            self.out,
            r##"<mask id="clear{DOC}-{id}" maskUnits="userSpaceOnUse" x="{x}" y="{y}" width="{mw}" height="{mh}"><rect x="{x}" y="{y}" width="{mw}" height="{mh}" fill="#ffffff"/>"##,
            x = n(x0.min(x1) - w),
            y = n(-max[1] - h),
            mw = n(3.0 * w),
            mh = n(3.0 * h),
        );
        for run in runs {
            self.out.push_str(&run.clear);
        }
        let _ = write!(self.out, r#"</mask><g mask="url(#clear{DOC}-{id})">"#);
        id
    }

    /// Writes the runs of a layer so that every clear item erases what the layer drew before
    /// it and nothing after it (CONTRACT D7). The first half loses what the second half
    /// clears, then each half does the same within itself. So the groups nest only as deep
    /// as the runs can be halved, where one group per run around all before it would nest
    /// as deep as there are runs, and readers of XML refuse a deep document. `known` is a
    /// mask in the document with the clear items of all `runs`.
    fn runs(&mut self, runs: &[Run], known: Option<usize>, masks: &mut usize) {
        match runs {
            [] => {}
            [run] if run.clear.is_empty() => self.out.push_str(&run.dark),
            [run] => {
                self.open_masked(runs, known, masks);
                self.out.push_str(&run.dark);
                self.out.push_str("</g>");
            }
            _ => {
                let (first, second) = runs.split_at(runs.len() / 2);
                // The run after the last clear items clears nothing: then the first half has
                // all of them, else a mask of the second half serves within that half, too.
                if second.iter().all(|r| r.clear.is_empty()) {
                    self.runs(first, known, masks);
                    self.runs(second, None, masks);
                    return;
                }
                let mask = self.open_masked(second, None, masks);
                self.runs(first, None, masks);
                self.out.push_str("</g>");
                self.runs(second, Some(mask), masks);
            }
        }
    }

    fn prim(&mut self, prim: &Prim, color: Rgba) {
        if !drawable(prim) {
            return;
        }
        match prim {
            // Rings that cross or overlap as the simple shapes they cover, which do not
            // overlap: the even-odd rule then gives what every other view draws.
            Prim::Fill { rings } => match resolve_fill(rings) {
                None => self.area(rings, color),
                Some(shapes) => self.area(&shapes.concat(), color),
            },
            Prim::Stroke {
                points,
                width,
                closed,
            } => {
                self.open("path");
                self.path(std::slice::from_ref(points), *closed);
                self.stroke(color, *width);
            }
            Prim::Circle {
                center,
                radius,
                width,
            } => {
                // An outlined circle no larger than its pen's centre is the pen's dot; the
                // format does not draw a circle of radius 0, nor read a negative one.
                let (radius, width) = if *width > 0.0 && *radius <= 0.0 {
                    (radius + width / 2.0, 0.0)
                } else {
                    (*radius, *width)
                };
                if radius <= 0.0 {
                    return;
                }
                let x = self.x(center[0]);
                self.open("circle");
                for (name, v) in [("cx=\"", x), ("\" cy=\"", -center[1]), ("\" r=\"", radius)] {
                    self.out.push_str(name);
                    num(&mut self.out, v);
                }
                self.out.push('"');
                if width > 0.0 {
                    self.stroke(color, width);
                } else {
                    self.out.push(' ');
                    paint(&mut self.out, "fill", color);
                    self.out.push_str("/>");
                }
            }
            Prim::Text { .. } => self.text(prim, color),
            Prim::Image {
                min,
                max,
                image,
                rotation,
                opacity,
            } => {
                let Some(img) = self.drawing.images.get(*image) else {
                    return;
                };
                let x0 = self.x(min[0]).min(self.x(max[0]));
                // S5-7: a turn about the box centre (counter-clockwise in the model, so
                // clockwise-negative in Y-down SVG unless the view is mirrored too) and the
                // image's opacity; neither is written at its default.
                let mut extra = String::new();
                if *rotation != 0.0 && rotation.is_finite() {
                    let c = [f32::midpoint(min[0], max[0]), f32::midpoint(min[1], max[1])];
                    let a = if self.mirrored { *rotation } else { -*rotation };
                    let _ = write!(
                        extra,
                        r#" transform="rotate({} {} {})""#,
                        n(a),
                        n(self.x(c[0])),
                        n(-c[1])
                    );
                }
                if *opacity < 1.0 {
                    let _ = write!(extra, r#" opacity="{}""#, n(opacity.max(0.0)));
                }
                self.open("image");
                let _ = write!(
                    self.out,
                    r#"x="{}" y="{}" width="{}" height="{}"{extra} href="data:{};base64,"#,
                    n(x0),
                    n(-max[1]),
                    n(max[0] - min[0]),
                    n(max[1] - min[1]),
                    esc(&img.mime)
                );
                img.write_base64(&mut self.out);
                self.out.push_str(r#"" preserveAspectRatio="none"/>"#);
            }
        }
    }

    fn text(&mut self, prim: &Prim, color: Rgba) {
        let Prim::Text {
            text,
            position,
            bold,
            italic,
            font,
            ..
        } = prim
        else {
            return;
        };
        // Text drawn as ink keeps its string findable.
        if (self.options.text_as_paths || *font == TextFont::Stroke)
            && let Some(shapes) = text_ink_with(prim, &self.options.fonts)
        {
            self.open("path");
            let _ = write!(self.out, r#"aria-label="{}" "#, esc(text));
            self.filled(&shapes.concat(), color);
            return;
        }
        if let Some(t) = prim.stroke_text() {
            if t.strokes.iter().any(|s| !s.is_empty()) {
                self.open("path");
                let _ = write!(self.out, r#"aria-label="{}" "#, esc(text));
                self.path(&t.strokes, false);
                self.stroke(color, t.pen);
            }
            return;
        }
        // Outline text, placed as the viewer places it (one shared layout).
        let Some(layout) = prim.outline_layout(self.mirrored) else {
            return;
        };
        let em = layout.em;
        // Reflected text is laid out from its anchor the other way, then turned over.
        let h = match (layout.h, layout.reflected) {
            (HAlign::Left, false) | (HAlign::Right, true) => "start",
            (HAlign::Center, _) => "middle",
            (HAlign::Right, false) | (HAlign::Left, true) => "end",
        };
        // KiCad text is placed by its first baseline; other text by the em box of its lines.
        let baseline = match layout.v {
            _ if layout.first_baseline.is_some() => "alphabetic",
            VAlign::Top => "text-before-edge",
            VAlign::Middle => "central",
            VAlign::Bottom if layout.baseline_on_anchor => "alphabetic",
            VAlign::Bottom => "text-after-edge",
        };
        let family = match font {
            TextFont::Serif => "Liberation Serif, Times New Roman, serif",
            TextFont::Mono => "monospace",
            _ => "Liberation Sans, Arial, sans-serif",
        };
        let angle = layout.angle;
        let mut transform = format!("translate({} {})", n(self.x(position[0])), n(-position[1]));
        if angle.is_finite() && angle.abs() > 1e-6 {
            let _ = write!(transform, " rotate({})", n(angle));
        }
        if layout.reflected {
            transform.push_str(" scale(-1 1)");
        }
        let weight = if *bold { r#" font-weight="bold""# } else { "" };
        let style = if *italic {
            r#" font-style="italic""#
        } else {
            ""
        };
        self.open("text");
        let _ = write!(
            self.out,
            r#"xml:space="preserve" transform="{transform}" font-family="{family}" font-size="{}" text-anchor="{h}" dominant-baseline="{baseline}" "#,
            n(em)
        );
        paint(&mut self.out, "fill", color);
        let _ = write!(self.out, "{weight}{style}>");
        let lines: Vec<&str> = text.split('\n').collect();
        let line_h = layout.line_pitch;
        let first = layout.first_baseline.unwrap_or(match layout.v {
            VAlign::Top => 0.0,
            VAlign::Middle => -line_h * (lines.len() - 1) as f32 / 2.0,
            VAlign::Bottom if layout.baseline_on_anchor => 0.0,
            VAlign::Bottom => -line_h * (lines.len() - 1) as f32,
        });
        for (i, line) in lines.iter().enumerate() {
            let _ = write!(
                self.out,
                r#"<tspan x="0" y="{}">"#,
                n(first + line_h * i as f32)
            );
            let (plain, bars) = ecad_draw::font::overbars(line, layout.net_bars);
            let mut run = String::new();
            let mut barred = false;
            for (c, bar) in plain
                .chars()
                .zip(bars.iter().copied().chain(std::iter::repeat(false)))
            {
                if bar != barred && !run.is_empty() {
                    self.run(&run, barred);
                    run.clear();
                }
                barred = bar;
                run.push(c);
            }
            self.run(&run, barred);
            self.out.push_str("</tspan>");
        }
        self.out.push_str("</text>");
    }

    fn run(&mut self, s: &str, overbar: bool) {
        if s.is_empty() {
        } else if overbar {
            let _ = write!(
                self.out,
                r#"<tspan text-decoration="overline">{}</tspan>"#,
                esc(s)
            );
        } else {
            self.out.push_str(&esc(s));
        }
    }
}

/// Renders the layers of `drawing` for which `visible` holds, back to front, over its
/// background and substrate, framed by [`Drawing::frame`]. A background or substrate with alpha 0
/// is left out.
pub fn render_drawing(drawing: &Drawing, visible: &dyn Fn(&DrawLayer) -> bool) -> String {
    render_drawing_with(drawing, visible, &SvgOptions::default())
}

/// [`render_drawing`] as `options` say.
pub fn render_drawing_with(
    drawing: &Drawing,
    visible: &dyn Fn(&DrawLayer) -> bool,
    options: &SvgOptions<'_>,
) -> String {
    let mut w = W {
        out: String::new(),
        mirrored: drawing.mirrored,
        drawing,
        options,
        marks: String::new(),
    };
    let (min, max) = frame(drawing);
    let (x0, x1) = (w.x(min[0]), w.x(max[0]));
    let (x, y) = (x0.min(x1), -max[1]);
    let (width, height) = (max[0] - min[0], max[1] - min[1]);
    let _ = write!(
        w.out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{} {} {} {}" width="{}mm" height="{}mm">"#,
        n(x),
        n(y),
        n(width),
        n(height),
        n(width),
        n(height)
    );
    if drawing.background.0[3] > 0 {
        let _ = write!(
            w.out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" "#,
            n(x),
            n(y),
            n(width),
            n(height)
        );
        paint(&mut w.out, "fill", drawing.background);
        w.out.push_str("/>");
    }
    let under = drawing.substrate.iter().chain(&drawing.substrate_regions);
    for (rings, color) in under.filter(|(_, color)| color.0[3] > 0) {
        w.area(rings, *color);
    }
    let mut masks = 0;
    for l in drawing.layers.iter().filter(|l| visible(l)) {
        // Composite a whole layer at its opacity, so joins and overlapping lands
        // have the same tint as a single uninterrupted trace.
        let alpha = l.color.0[3];
        let opacity = if alpha < 255 {
            format!(r#" opacity="{}""#, n(f32::from(alpha) / 255.0))
        } else {
            String::new()
        };
        let before = std::mem::take(&mut w.out);
        // Each clear run masks everything the layer drew before it ([`W::runs`]). Clear items
        // are held back while the dark items after them stay clear of their bounds, so that
        // separate knockout texts share one mask; holding back is exact because a mask changes
        // nothing outside its items. At most `MAX_HELD` items wait, which keeps the checks
        // linear.
        let mut runs: Vec<Run> = Vec::new();
        let mut run: Vec<&Item> = Vec::new();
        let mut held: Vec<Bounds> = Vec::new();
        let mut flush = |w: &mut W<'_>, run: &mut Vec<&Item>, held: &mut Vec<Bounds>| {
            let clear = w.clears(run);
            let dark = std::mem::take(&mut w.out);
            runs.push(Run { dark, clear });
            run.clear();
            held.clear();
        };
        for it in &l.items {
            if it.clear {
                run.push(it);
                held.push(it.bounds().expand(1e-3));
                continue;
            }
            if !held.is_empty() {
                let b = it.bounds();
                if held.len() > MAX_HELD || held.iter().any(|h| h.intersects(&b)) {
                    flush(&mut w, &mut run, &mut held);
                }
            }
            w.item(it, l.color.with_alpha(255));
        }
        flush(&mut w, &mut run, &mut held);
        w.out = before;
        let _ = write!(
            w.out,
            r#"<g data-layer="{}"{opacity} {STROKES}>"#,
            esc(&l.key)
        );
        w.runs(&runs, None, &mut masks);
        w.out.push_str("</g>");
    }
    w.out.push_str("</svg>");
    if masks > 0 {
        // Element ids are global to an HTML page that inlines several SVGs: name the masks
        // after this document's content, so another preview's masks never stand in for
        // these (an identical document's masks are identical).
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in w.out.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        w.out = w.out.replace(DOC, &format!("{h:016x}"));
    }
    w.out
}

/// Most clear items held back for one shared mask.
const MAX_HELD: usize = 256;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_compactly() {
        for (v, want) in [
            (0.0, "0"),
            (-0.0, "0"),
            (-0.000_01, "0"),
            (1.5, "1.5"),
            (-20.0, "-20"),
            (100.0, "100"),
            (0.000_1, "0.0001"),
            (12_345.679, "12345.6787"),
        ] {
            let mut out = "x0.".to_owned();
            num(&mut out, v);
            assert_eq!(out, format!("x0.{want}"));
        }
        // The digits are those of the standard formatting, ties and huge values included.
        let mut bits = 1u32;
        let ties = (1..200u16).map(|i| f32::from(i) / 32.0);
        let any = std::iter::repeat_with(|| {
            bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f32::from_bits(bits)
        });
        for v in ties.chain(any.take(20_000)) {
            let full = format!("{v:.4}");
            let want = full.trim_end_matches('0').trim_end_matches('.');
            assert_eq!(n(v), if want == "-0" { "0" } else { want }, "{v:e}");
        }
    }
}
