//! Reads glyph outlines, advances and line metrics from a static TrueType font: the tables
//! `head`, `hhea`, `maxp`, `hmtx`, `OS/2`, `post`, `cmap` (formats 4 and 12), `loca` and `glyf`.
//!
//! The bundled faces need nothing else, so this stands in place of a font crate. It has no
//! hinting, no variations, no CFF outlines and no collections: a font that needs one of them
//! gives `None` or glyphs without ink.
//!
//! # Source
//!
//! Written after the crate `ttf-parser` 0.25.1 (MIT OR Apache-2.0, see THIRD-PARTY.md), which
//! this module replaced, so that every glyph keeps its points. Where a function follows that
//! crate, its comment names the file and lines. The table layouts are those of the OpenType
//! specification 1.9.1, <https://learn.microsoft.com/typography/opentype/spec/>.

/// Receives the segments of a glyph outline, in font units with Y up. A contour starts with
/// `move_to` and is closed back to that point.
pub(crate) trait Outline {
    /// Starts a contour.
    fn move_to(&mut self, x: f32, y: f32);
    /// A straight segment to `(x, y)`.
    fn line_to(&mut self, x: f32, y: f32);
    /// A quadratic curve to `(x, y)` with control point `(x1, y1)`.
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32);
}

/// Big-endian numbers of a table. `None` past its end.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn u8(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    fn u16(self, at: usize) -> Option<u16> {
        Some(u16::from_be_bytes(*self.0.get(at..)?.first_chunk()?))
    }

    fn i16(self, at: usize) -> Option<i16> {
        Some(i16::from_be_bytes(*self.0.get(at..)?.first_chunk()?))
    }

    fn u32(self, at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(*self.0.get(at..)?.first_chunk()?))
    }

    /// A 2.14 fixed-point number.
    fn f2dot14(self, at: usize) -> Option<f32> {
        Some(f32::from(self.i16(at)?) / 16384.0)
    }

    fn slice(self, from: usize, len: usize) -> Option<Bytes<'a>> {
        self.0.get(from..from.checked_add(len)?).map(Bytes)
    }

    fn from(self, from: usize) -> Option<Bytes<'a>> {
        self.0.get(from..).map(Bytes)
    }
}

/// A character map the face is asked through: one Unicode subtable of `cmap`.
#[derive(Clone, Copy)]
enum CharMap<'a> {
    /// Format 4, segments of the basic plane.
    Segments(Bytes<'a>),
    /// Format 12, groups of any code point.
    Groups(Bytes<'a>),
}

/// The `a b c d e f` of an affine map: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy)]
struct Affine([f32; 6]);

impl Affine {
    const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `self` after `inner` (ttf-parser `src/lib.rs`, lines 469 to 478).
    fn after(self, inner: Affine) -> Affine {
        let ([a1, b1, c1, d1, e1, f1], [a2, b2, c2, d2, e2, f2]) = (self.0, inner.0);
        Affine([
            a1 * a2 + c1 * b2,
            b1 * a2 + d1 * b2,
            a1 * c2 + c1 * d2,
            b1 * c2 + d1 * d2,
            a1 * e2 + c1 * f2 + e1,
            b1 * e2 + d1 * f2 + f1,
        ])
    }

    fn apply(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }
}

/// Components a glyph may nest: the format sets no limit, a loop in a damaged font needs one.
const MAX_DEPTH: u8 = 32;

/// A parsed font.
pub(crate) struct Face<'a> {
    units_per_em: u16,
    ascender: i16,
    descender: i16,
    underline_thickness: Option<i16>,
    /// Glyphs with an advance of their own or of the last record.
    metrics: u16,
    /// Advance records at the start of `hmtx`.
    advances: u16,
    hmtx: Bytes<'a>,
    maps: Vec<CharMap<'a>>,
    /// Offsets in `loca`, and whether they are 32 bits wide.
    offsets: u16,
    long_offsets: bool,
    loca: Bytes<'a>,
    glyf: Bytes<'a>,
}

impl<'a> Face<'a> {
    /// The font in `data`: a single TrueType face with outlines in `glyf`.
    pub(crate) fn parse(data: &'a [u8]) -> Option<Face<'a>> {
        let file = Bytes(data);
        // 0x00010000 is the tag of a font with TrueType outlines.
        if file.u32(0)? != 0x0001_0000 {
            return None;
        }
        let tables = file.u16(4)?;
        let table = |tag: &[u8; 4]| -> Option<Bytes<'a>> {
            // Records of 16 bytes after the 12 of the header: tag, checksum, offset, length.
            (0..usize::from(tables))
                .map(|i| 12 + 16 * i)
                .find(|&at| file.0.get(at..at + 4) == Some(tag.as_slice()))
                .and_then(|at| {
                    file.slice(
                        usize::try_from(file.u32(at + 8)?).ok()?,
                        usize::try_from(file.u32(at + 12)?).ok()?,
                    )
                })
        };
        // ttf-parser `src/tables/head.rs`, lines 32 to 77.
        let head = table(b"head")?;
        let units_per_em = head.u16(18)?;
        let long_offsets = match head.u16(50)? {
            0 => false,
            1 => true,
            _ => return None,
        };
        if !(16..=16384).contains(&units_per_em) {
            return None;
        }
        // `src/tables/hhea.rs`, lines 21 to 42, and `src/tables/maxp.rs`, lines 17 to 27.
        let hhea = table(b"hhea")?;
        let advances = hhea.u16(34)?;
        let glyphs = table(b"maxp")?.u16(4)?;
        if glyphs == 0 || advances == 0 {
            return None;
        }
        let hmtx = table(b"hmtx")?;
        hmtx.slice(0, usize::from(advances) * 4)?;
        let os2 = table(b"OS/2");
        let (ascender, descender) = line_metrics(hhea, os2)?;
        // `src/tables/post.rs`, lines 334 to 356: the thickness is the i16 at byte 10.
        let underline_thickness = table(b"post")
            .filter(|post| {
                let versions = [
                    0x0001_0000,
                    0x0002_0000,
                    0x0002_5000,
                    0x0003_0000,
                    0x0004_0000,
                ];
                post.0.len() >= 32 && post.u32(0).is_some_and(|v| versions.contains(&v))
            })
            .and_then(|post| post.i16(10));
        let loca = table(b"loca")?;
        // `src/tables/loca.rs`, lines 25 to 58: one offset more than glyphs, as far as the
        // table goes.
        let held = loca.0.len() / if long_offsets { 4 } else { 2 };
        let offsets = glyphs
            .saturating_add(1)
            .min(u16::try_from(held).unwrap_or(u16::MAX));
        Some(Face {
            units_per_em,
            ascender,
            descender,
            underline_thickness,
            metrics: glyphs.max(advances),
            advances,
            hmtx,
            maps: char_maps(table(b"cmap")?),
            offsets,
            long_offsets,
            loca,
            glyf: table(b"glyf")?,
        })
    }

    /// Font units per em, 16 to 16384.
    pub(crate) fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    /// Height of the line above the baseline, font units.
    pub(crate) fn ascender(&self) -> i16 {
        self.ascender
    }

    /// Depth of the line below the baseline, font units, negative.
    pub(crate) fn descender(&self) -> i16 {
        self.descender
    }

    /// Thickness of the underline, font units, when the font says.
    pub(crate) fn underline_thickness(&self) -> Option<i16> {
        self.underline_thickness
    }

    /// The glyph of `ch`: the first Unicode character map that has it answers (ttf-parser
    /// `src/lib.rs`, lines 1839 to 1851).
    pub(crate) fn glyph_index(&self, ch: char) -> Option<u16> {
        let code = u32::from(ch);
        self.maps.iter().find_map(|map| match *map {
            CharMap::Segments(t) => segment_glyph(t, code),
            CharMap::Groups(t) => group_glyph(t, code),
        })
    }

    /// How far the pen moves after `glyph`, font units (ttf-parser `src/tables/hmtx.rs`,
    /// lines 86 to 99).
    pub(crate) fn advance(&self, glyph: u16) -> Option<u16> {
        if glyph >= self.metrics {
            return None;
        }
        // Glyphs past the last record share its advance. A record is the advance and a
        // bearing, two bytes each.
        let record = glyph.min(self.advances - 1);
        self.hmtx.u16(usize::from(record) * 4)
    }

    /// Sends the outline of `glyph` to `sink`. A glyph without ink, such as a space, sends
    /// nothing.
    pub(crate) fn outline(&self, glyph: u16, sink: &mut dyn Outline) {
        if let Some(data) = self.glyph_data(glyph) {
            // A damaged glyph keeps what was drawn before the damage, as it did with the
            // crate this follows.
            let _ = self.outline_in(data, Affine::IDENTITY, 0, sink);
        }
    }

    /// The bytes of `glyph` in `glyf` (ttf-parser `src/tables/loca.rs`, lines 76 to 103).
    fn glyph_data(&self, glyph: u16) -> Option<Bytes<'a>> {
        if glyph.checked_add(1)? >= self.offsets {
            return None;
        }
        let at = |i: u16| -> Option<usize> {
            if self.long_offsets {
                usize::try_from(self.loca.u32(usize::from(i) * 4)?).ok()
            } else {
                // Short offsets hold half the byte offset.
                Some(usize::from(self.loca.u16(usize::from(i) * 2)?) * 2)
            }
        };
        let (start, end) = (at(glyph)?, at(glyph + 1)?);
        // A glyph without ink has two equal offsets.
        (start < end).then(|| self.glyf.slice(start, end - start))?
    }

    /// One glyph, or the glyphs it is composed of, through `to` (ttf-parser
    /// `src/tables/glyf.rs`, lines 432 to 481 and, for the components, 162 to 206).
    fn outline_in(
        &self,
        data: Bytes<'a>,
        to: Affine,
        depth: u8,
        sink: &mut dyn Outline,
    ) -> Option<()> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let contours = data.i16(0)?;
        // The contour count and a bounding box of four numbers come first.
        let body = data.from(10)?;
        if let Ok(contours) = u16::try_from(contours) {
            if contours > 0 {
                simple_outline(body, contours, to, sink)?;
            }
            return Some(());
        }
        let mut at = 0;
        loop {
            let flags = body.u16(at)?;
            let glyph = body.u16(at + 2)?;
            at += 4;
            let mut m = Affine::IDENTITY.0;
            // Bit 1: the arguments are an offset (the only kind read here; a pair of points to
            // match leaves the component where it is). Bit 0: they are 16 bits wide.
            if flags & 0x0002 != 0 {
                if flags & 0x0001 != 0 {
                    m[4] = f32::from(body.i16(at)?);
                    m[5] = f32::from(body.i16(at + 2)?);
                } else {
                    m[4] = f32::from(body.u8(at)?.cast_signed());
                    m[5] = f32::from(body.u8(at + 1)?.cast_signed());
                }
            }
            at += if flags & 0x0001 != 0 { 4 } else { 2 };
            // Bits 7, 6 and 3: a two by two matrix, a scale per axis, or one scale.
            if flags & 0x0080 != 0 {
                for (i, slot) in m.iter_mut().take(4).enumerate() {
                    *slot = body.f2dot14(at + 2 * i)?;
                }
                at += 8;
            } else if flags & 0x0040 != 0 {
                m[0] = body.f2dot14(at)?;
                m[3] = body.f2dot14(at + 2)?;
                at += 4;
            } else if flags & 0x0008 != 0 {
                m[0] = body.f2dot14(at)?;
                m[3] = m[0];
                at += 2;
            }
            if let Some(part) = self.glyph_data(glyph) {
                self.outline_in(part, to.after(Affine(m)), depth + 1, sink)?;
            }
            // Bit 5: another component follows.
            if flags & 0x0020 == 0 {
                return Some(());
            }
        }
    }
}

/// The ascender and descender a line of text uses (ttf-parser `src/lib.rs`, lines 1499 to
/// 1546, without variations): the typographic pair of `OS/2` when the font asks for it, or
/// else the pair of `hhea`, and for a zero there the typographic or Windows value.
fn line_metrics(hhea: Bytes<'_>, os2: Option<Bytes<'_>>) -> Option<(i16, i16)> {
    // `OS/2` exists in versions 0 to 5; another one is not read (`src/tables/os2.rs`, lines
    // 372 to 395).
    let os2 = os2.filter(|t| {
        let needs = match t.u16(0) {
            Some(0) => 78,
            Some(1) => 86,
            Some(2..=4) => 96,
            Some(5) => 100,
            _ => usize::MAX,
        };
        t.0.len() >= needs
    });
    let typographic = |t: Bytes<'_>| Some((t.i16(68)?, t.i16(70)?));
    if let Some(t) = os2
        // Bit 7 of the selection flags, from version 4: use the typographic metrics.
        && t.u16(0)? >= 4
        && t.u16(62)? & 0x0080 != 0
    {
        return typographic(t);
    }
    let (mut ascender, mut descender) = (hhea.i16(4)?, hhea.i16(6)?);
    if let Some(t) = os2 {
        let (typo_ascender, typo_descender) = typographic(t)?;
        if ascender == 0 {
            ascender = if typo_ascender == 0 {
                t.i16(74)?
            } else {
                typo_ascender
            };
        }
        if descender == 0 {
            descender = if typo_descender == 0 {
                // The Windows descent is stored positive.
                t.i16(76)?.checked_neg()?
            } else {
                typo_descender
            };
        }
    }
    Some((ascender, descender))
}

/// The Unicode subtables of `cmap` in the formats read here, in file order (ttf-parser
/// `src/tables/cmap/mod.rs`, lines 61 to 85, for which of them are Unicode).
fn char_maps(cmap: Bytes<'_>) -> Vec<CharMap<'_>> {
    let count = cmap.u16(2).unwrap_or(0);
    (0..usize::from(count))
        .filter_map(|i| {
            // Records of 8 bytes after the 4 of the header: platform, encoding, offset.
            let at = 4 + 8 * i;
            let (platform, encoding) = (cmap.u16(at)?, cmap.u16(at + 2)?);
            let table = cmap.from(usize::try_from(cmap.u32(at + 4)?).ok()?)?;
            let format = table.u16(0)?;
            // Platform 0 is Unicode. Platform 3 is Windows: its encoding 1 is the basic
            // plane, and 10 all of Unicode, which needs format 12.
            let unicode = match (platform, encoding) {
                (0, _) | (3, 1) => true,
                (3, 10) => format == 12,
                _ => false,
            };
            match format {
                4 if unicode => Some(CharMap::Segments(table)),
                12 if unicode => Some(CharMap::Groups(table)),
                _ => None,
            }
        })
        .collect()
}

/// The glyph of `code` in a format 4 subtable (ttf-parser `src/tables/cmap/format4.rs`, lines
/// 21 to 102).
fn segment_glyph(t: Bytes<'_>, code: u32) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    let segments = usize::from(t.u16(6)? / 2);
    // Four arrays of one number per segment follow the 14 bytes of the header: last codes, a
    // pad, first codes, deltas and offsets into the glyph array.
    let ends = 14;
    let starts = ends + 2 * segments + 2;
    let deltas = starts + 2 * segments;
    let ranges = deltas + 2 * segments;
    let (mut low, mut high) = (0, segments);
    while high > low {
        let i = usize::midpoint(low, high);
        if t.u16(ends + 2 * i)? < code {
            low = i + 1;
            continue;
        }
        let start = t.u16(starts + 2 * i)?;
        if start > code {
            high = i;
            continue;
        }
        let delta = t.u16(deltas + 2 * i)?;
        let range = t.u16(ranges + 2 * i)?;
        if range == 0 {
            return Some(code.wrapping_add(delta));
        }
        // Some fonts end the offsets with 0xFFFF, which points nowhere.
        if range == 0xFFFF {
            return None;
        }
        // The offset counts from its own place in the array.
        let at = ranges + 2 * i + usize::from(range) + 2 * usize::from(code - start);
        let glyph = t.u16(at)?;
        if glyph == 0 {
            return None;
        }
        // The sum counts as a signed number, and a negative one is no glyph.
        return u16::try_from(glyph.cast_signed().wrapping_add(delta.cast_signed())).ok();
    }
    None
}

/// The glyph of `code` in a format 12 subtable (ttf-parser `src/tables/cmap/format12.rs`,
/// lines 36 to 68).
fn group_glyph(t: Bytes<'_>, code: u32) -> Option<u16> {
    let groups = usize::try_from(t.u32(12)?).ok()?;
    let (mut low, mut high) = (0, groups);
    while high > low {
        let i = usize::midpoint(low, high);
        // Groups of 12 bytes after the 16 of the header: first code, last code, first glyph.
        let at = i.checked_mul(12)?.checked_add(16)?;
        let (start, end) = (t.u32(at)?, t.u32(at + 4)?);
        if start > code {
            high = i;
        } else if end < code {
            low = i + 1;
        } else {
            let glyph = t.u32(at + 8)?.checked_add(code - start)?;
            return u16::try_from(glyph).ok();
        }
    }
    None
}

/// The contours of a simple glyph through `to` (ttf-parser `src/tables/glyf.rs`, lines 484 to
/// 571 for the layout of the points and 239 to 381 for reading them).
fn simple_outline(
    body: Bytes<'_>,
    contours: u16,
    to: Affine,
    sink: &mut dyn Outline,
) -> Option<()> {
    let contours = usize::from(contours);
    // The last point of each contour, then the hinting program, which is skipped.
    let points = usize::from(body.u16(2 * (contours - 1))?) + 1;
    // A lone point is an anchor for hinting, not ink.
    if points == 1 {
        return Some(());
    }
    let program = usize::from(body.u16(2 * contours)?);
    let mut at = 2 * contours + 2 + program;
    // One flag per point: bit 3 repeats the flag as often as the next byte says.
    let mut flags = Vec::with_capacity(points);
    while flags.len() < points {
        let flag = body.u8(at)?;
        at += 1;
        let mut times = 1;
        if flag & 0x08 != 0 {
            times += usize::from(body.u8(at)?);
            at += 1;
        }
        if times > points - flags.len() {
            return None;
        }
        flags.extend(std::iter::repeat_n(flag, times));
    }
    // Then every X, then every Y, each a step from the point before. `short` marks a step of
    // one byte, whose sign is the bit `same`; without `short`, `same` repeats the coordinate
    // and its absence means a step of two bytes.
    let mut steps = |short: u8, same: u8| -> Option<Vec<i16>> {
        let mut value = 0_i16;
        flags
            .iter()
            .map(|flag| {
                let step = if flag & short != 0 {
                    let step = i16::from(body.u8(at)?);
                    at += 1;
                    if flag & same != 0 { step } else { -step }
                } else if flag & same != 0 {
                    0
                } else {
                    at += 2;
                    body.i16(at - 2)?
                };
                value = value.wrapping_add(step);
                Some(value)
            })
            .collect()
    };
    let xs = steps(0x02, 0x10)?;
    let ys = steps(0x04, 0x20)?;
    let mut pen = Contour::new(to, sink);
    let mut first = 0;
    for contour in 0..contours {
        let last = usize::from(body.u16(2 * contour)?);
        for i in first..=last.min(points - 1) {
            // Bit 0: the point is on the curve; else it is a control point.
            let on_curve = flags.get(i)? & 0x01 != 0;
            pen.point([f32::from(*xs.get(i)?), f32::from(*ys.get(i)?)], on_curve);
        }
        // A contour whose last point is not past the one before has no points.
        if last >= first {
            pen.finish();
            first = last + 1;
        }
    }
    Some(())
}

/// Turns the points of one contour into segments: two control points in a row have a point
/// on the curve half way between them, and a contour may start with a control point
/// (ttf-parser `src/tables/glyf.rs`, lines 75 to 137).
struct Contour<'s> {
    to: Affine,
    sink: &'s mut dyn Outline,
    first_on: Option<[f32; 2]>,
    first_off: Option<[f32; 2]>,
    last_off: Option<[f32; 2]>,
}

fn halfway(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + 0.5 * (b[0] - a[0]), a[1] + 0.5 * (b[1] - a[1])]
}

impl<'s> Contour<'s> {
    fn new(to: Affine, sink: &'s mut dyn Outline) -> Self {
        Self {
            to,
            sink,
            first_on: None,
            first_off: None,
            last_off: None,
        }
    }

    fn move_to(&mut self, p: [f32; 2]) {
        let [x, y] = self.to.apply(p);
        self.sink.move_to(x, y);
    }

    fn line_to(&mut self, p: [f32; 2]) {
        let [x, y] = self.to.apply(p);
        self.sink.line_to(x, y);
    }

    fn quad_to(&mut self, control: [f32; 2], p: [f32; 2]) {
        let [x1, y1] = self.to.apply(control);
        let [x, y] = self.to.apply(p);
        self.sink.quad_to(x1, y1, x, y);
    }

    fn point(&mut self, p: [f32; 2], on_curve: bool) {
        if self.first_on.is_none() {
            if on_curve {
                self.first_on = Some(p);
                self.move_to(p);
            } else if let Some(off) = self.first_off {
                let mid = halfway(off, p);
                self.first_on = Some(mid);
                self.last_off = Some(p);
                self.move_to(mid);
            } else {
                self.first_off = Some(p);
            }
            return;
        }
        match (self.last_off, on_curve) {
            (Some(off), true) => {
                self.last_off = None;
                self.quad_to(off, p);
            }
            (Some(off), false) => {
                self.last_off = Some(p);
                self.quad_to(off, halfway(off, p));
            }
            (None, true) => self.line_to(p),
            (None, false) => self.last_off = Some(p),
        }
    }

    /// Closes the contour back to its first point.
    fn finish(&mut self) {
        if let (Some(first), Some(last)) = (self.first_off, self.last_off) {
            self.last_off = None;
            self.quad_to(last, halfway(last, first));
        }
        match (self.first_on, self.first_off, self.last_off) {
            (Some(p), Some(off), _) | (Some(p), None, Some(off)) => self.quad_to(off, p),
            (Some(p), None, None) => self.line_to(p),
            (None, _, _) => {}
        }
        self.first_on = None;
        self.first_off = None;
        self.last_off = None;
    }
}

#[cfg(all(test, feature = "liberation-fonts"))]
mod tests {
    use super::*;
    use crate::lettering::{SANS, SERIF};

    /// The segments of an outline as bytes: a kind and the bits of its coordinates.
    #[derive(Default)]
    struct Record(Vec<u8>);

    impl Record {
        fn push(&mut self, kind: u8, values: &[f32]) {
            self.0.push(kind);
            for v in values {
                self.0.extend(v.to_bits().to_be_bytes());
            }
            // A move and a line hold two numbers; the digest counts four for each segment.
            self.0
                .extend(std::iter::repeat_n(0, 4 * (4 - values.len())));
        }
    }

    impl Outline for Record {
        fn move_to(&mut self, x: f32, y: f32) {
            self.push(0, &[x, y]);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.push(1, &[x, y]);
        }
        fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
            self.push(2, &[x1, y1, x, y]);
        }
    }

    /// FNV-1a over the number, advance and outline of every glyph of the font.
    fn digest(face: &Face<'_>, glyphs: u16) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut add = |bytes: &[u8]| {
            for b in bytes {
                h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for g in 0..glyphs {
            add(&g.to_be_bytes());
            add(&face.advance(g).unwrap_or(u16::MAX).to_be_bytes());
            let mut record = Record::default();
            face.outline(g, &mut record);
            add(&record.0);
        }
        h
    }

    /// PV-FONT-2.8: the digests are those of the outlines and advances that `ttf-parser`
    /// 0.25.1 gives for the same files, so text stays where that crate set it.
    #[test]
    fn bundled_faces_keep_every_glyph_of_the_crate_they_were_read_with() {
        let sans = Face::parse(SANS).unwrap();
        assert_eq!(
            (sans.units_per_em(), sans.ascender(), sans.descender()),
            (2048, 1854, -434)
        );
        assert_eq!(sans.underline_thickness(), Some(150));
        assert_eq!(digest(&sans, 2620), 0xbbc5_7a78_dc55_a697);
        let serif = Face::parse(SERIF).unwrap();
        assert_eq!(
            (serif.units_per_em(), serif.ascender(), serif.descender()),
            (2048, 1825, -443)
        );
        assert_eq!(serif.underline_thickness(), Some(100));
        assert_eq!(digest(&serif, 2602), 0x756f_3a29_00a5_d9e2);
    }

    #[test]
    fn characters_map_to_glyphs_with_advances_and_contours() {
        let sans = Face::parse(SANS).unwrap();
        // Liberation Sans has the widths of Arial: 1479 units for H, 569 for a space.
        let h = sans.glyph_index('H').unwrap();
        assert_eq!(sans.advance(h), Some(1479));
        let mut record = Record::default();
        sans.outline(h, &mut record);
        // One contour of twelve corners, closed by a line back to the first.
        assert_eq!(record.0.iter().step_by(17).filter(|k| **k == 0).count(), 1);
        assert_eq!(record.0.len(), 17 * 13);
        let space = sans.glyph_index(' ').unwrap();
        assert_eq!(sans.advance(space), Some(569));
        let mut blank = Record::default();
        sans.outline(space, &mut blank);
        assert!(blank.0.is_empty(), "a space has no ink");
        // A composite glyph: the outline of its base letter and of the accent.
        let mut accented = Record::default();
        sans.outline(sans.glyph_index('É').unwrap(), &mut accented);
        let mut base = Record::default();
        sans.outline(sans.glyph_index('E').unwrap(), &mut base);
        assert!(accented.0.starts_with(&base.0) && accented.0.len() > base.0.len());
        // Not in the font, and a glyph number past its last.
        assert_eq!(sans.glyph_index('\u{4e2d}'), None);
        assert_eq!(sans.advance(u16::MAX), None);
    }

    #[test]
    fn what_is_not_a_single_truetype_font_is_refused() {
        assert!(Face::parse(b"").is_none());
        assert!(Face::parse(b"ttcf\0\x01\0\0").is_none(), "a collection");
        assert!(Face::parse(b"OTTO\0\x01\0\0").is_none(), "CFF outlines");
        // A font cut short loses a table and with it the face.
        assert!(Face::parse(&SANS[..SANS.len() / 2]).is_none());
        let mut damaged = SANS.to_vec();
        // The table directory names tables past the end of the file.
        damaged.truncate(400);
        assert!(Face::parse(&damaged).is_none());
    }
}
