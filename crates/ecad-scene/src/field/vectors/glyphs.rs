//! What the views draw and pick of arrows, lines and marks.

use std::ops::Range;
use std::sync::OnceLock;

use ecad_field::arrows::Arrow;
use ecad_field::geometry::{add, length, scaled, sub, unit};
use ecad_field::trace::FieldLine;
use ecad_field::{Arrows, Reading, Stats, StreamLines, V3, Validity, blend};

use super::{LineStyle, VectorLayer};

/// Most arrowheads on the lines of a layer. They stand farther apart when there would be more.
const MOST_HEADS: f64 = 50_000.0;

/// A place on a line that gets an arrowhead.
#[derive(Debug, Clone, Copy)]
pub struct Head {
    /// Its place in the scene.
    pub at: V3,
    /// The direction it points in, of length 1.
    pub along: V3,
    /// The value there.
    pub reading: Reading,
    /// The piece it stands on, and how far along.
    pub on: (Segment, f64),
}

/// A piece of a line between two of its points.
#[derive(Debug, Clone, Copy)]
pub struct Segment {
    /// The line it is a piece of.
    pub line: usize,
    /// Index of its first point.
    pub first: usize,
    /// Its two points.
    pub ends: [V3; 2],
    /// The magnitudes at them.
    pub readings: [Reading; 2],
}

/// A dot with a value: a vector of 0, or the mark of a sample.
#[derive(Debug, Clone, Copy)]
pub struct Dot {
    /// Its place in the scene.
    pub at: V3,
    /// The value there.
    pub reading: Reading,
    /// Which sample it is of.
    pub sample: usize,
    /// What the mark of a sample lies on. `None` for a vector of 0.
    pub on: Option<Ground>,
}

/// The surface under the mark of a sample.
#[derive(Debug, Clone, Copy)]
pub struct Ground {
    /// Across the surface, of length 1.
    pub normal: V3,
    /// About how far one mark lies from the next, millimetres.
    pub apart: f64,
}

/// Half the width of the dot of a vector of 0, points.
pub const DOT: f32 = 2.0;

impl Dot {
    /// Half its width in points where a point is this many millimetres. Marks stay apart from each
    /// other. `line.vert` does the same.
    pub fn half(&self, point: f64) -> f32 {
        self.on.map_or(DOT, |on| {
            ((on.apart / point) as f32 * 0.38).clamp(0.8, LARGEST_MARK)
        })
    }
}

/// Half the width of the largest mark, points.
pub const LARGEST_MARK: f32 = 3.0;

/// What a layer is made of.
#[derive(Debug)]
pub enum Shape {
    /// Arrows, with a dot for each vector of 0.
    Arrows(Arrows),
    /// The marks of samples, with no vectors to them.
    Dots(Vec<Dot>),
    /// Lines with their arrowheads.
    Lines {
        /// The points and magnitudes.
        made: StreamLines,
        /// Width and distance of the heads.
        style: LineStyle,
        /// Where the heads stand.
        heads: Vec<Head>,
    },
}

/// A shape and what follows from it, worked out when it is first asked for.
#[derive(Debug)]
pub struct Glyphs {
    /// The arrows, dots or lines.
    pub shape: Shape,
    /// Its glyphs in groups that lie together.
    pub runs: OnceLock<Vec<Run>>,
    /// Counts of the magnitudes.
    pub stats: OnceLock<Stats>,
}

/// A layer to draw or to pick from.
#[derive(Debug, Clone, Copy)]
pub struct Drawn<'a> {
    /// The layer.
    pub layer: &'a VectorLayer,
    /// The dots that count, in order. `None` for all.
    pub only: Option<&'a [Range<usize>]>,
}

impl<'a> From<&'a VectorLayer> for Drawn<'a> {
    fn from(layer: &'a VectorLayer) -> Self {
        Self { layer, only: None }
    }
}

/// A kind of glyph, with an instance for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    /// [`Segment`]s of lines.
    Pieces,
    /// [`Dot`]s.
    Dots,
    /// Arrows.
    Arrows,
    /// Arrowheads on lines.
    Heads,
}

/// Glyphs of one kind that follow each other, and a ball that holds their places.
#[derive(Debug, Clone)]
pub struct Run {
    /// The kind of the glyphs.
    pub part: Part,
    /// The line, for pieces.
    pub line: usize,
    /// Which of the glyphs of that kind.
    pub from: Range<usize>,
    /// The middle of the ball.
    pub centre: V3,
    /// Its radius, millimetres.
    pub radius: f64,
}

impl Run {
    /// `size` is how far a glyph reaches from its places, millimetres. `None` without places.
    fn new(
        (part, line): (Part, usize),
        from: Range<usize>,
        places: impl Iterator<Item = V3>,
        size: f64,
    ) -> Option<Self> {
        let none = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        let (low, high) = places.fold(none, |(low, high), p| {
            (
                std::array::from_fn(|k| low[k].min(p[k])),
                std::array::from_fn(|k| high[k].max(p[k])),
            )
        });
        (low[0] <= high[0]).then(|| Self {
            part,
            line,
            from,
            centre: scaled(add(low, high), 0.5),
            radius: length(sub(high, low)) / 2.0 + size,
        })
    }
}

/// Pieces of a line in a run, and other glyphs in one.
const PIECES: usize = 64;
const RUN: usize = 8;

/// The radius of an arrow's head as a part of its length, as in `arrow.vert`.
pub const HEAD: f64 = 0.11;

pub(super) fn runs(shape: &Shape) -> Vec<Run> {
    let few = |count: usize, most: usize| {
        let starts = (0..count).step_by(most);
        starts.map(move |s| s..(s + most).min(count))
    };
    let lines = shape.lines().iter().enumerate();
    let pieces = lines.flat_map(|(line, l)| {
        few(l.points.len(), PIECES).filter_map(move |from| {
            let places = shape.pieces(line, from.clone()).flat_map(|s| s.ends);
            Run::new((Part::Pieces, line), from, places, 0.0)
        })
    });
    let arrows = few(shape.count(Part::Arrows), RUN).filter_map(|from| {
        let all = || from.clone().filter_map(|i| shape.arrow(i));
        let size = all().map(|a| length(a.vector)).fold(0.0, f64::max) * HEAD;
        let places = all().flat_map(|a| [a.from, a.tip()]);
        Run::new((Part::Arrows, 0), from.clone(), places, size)
    });
    let dots = few(shape.count(Part::Dots), RUN).filter_map(|from| {
        let places = from.clone().filter_map(|i| Some(shape.dot(i)?.at));
        Run::new((Part::Dots, 0), from, places, 0.0)
    });
    let heads = few(shape.count(Part::Heads), RUN).filter_map(|from| {
        let places = shape.heads().get(from.clone())?.iter().map(|h| h.at);
        Run::new((Part::Heads, 0), from, places, 0.0)
    });
    pieces.chain(dots).chain(arrows).chain(heads).collect()
}

/// Whether a place can be drawn.
pub fn usable(p: V3) -> bool {
    p.iter().all(|v| (*v as f32).is_finite())
}

impl Shape {
    /// The kinds of glyphs it can have, in the order in which they are drawn.
    pub fn parts(&self) -> &'static [Part] {
        match self {
            Self::Arrows(_) => &[Part::Dots, Part::Arrows],
            Self::Dots(_) => &[Part::Dots],
            Self::Lines { .. } => &[Part::Pieces, Part::Heads],
        }
    }

    /// How many arrows, dots or heads it has, with those that cannot be drawn.
    fn count(&self, part: Part) -> usize {
        match (self, part) {
            (Self::Arrows(a), Part::Arrows) => a.items.len(),
            (Self::Arrows(a), Part::Dots) => a.zero.len(),
            (Self::Dots(dots), Part::Dots) => dots.len(),
            (Self::Lines { heads, .. }, Part::Heads) => heads.len(),
            _ => 0,
        }
    }

    /// An arrow, if it can be drawn.
    pub fn arrow(&self, i: usize) -> Option<&Arrow> {
        let Self::Arrows(a) = self else {
            return None;
        };
        a.items.get(i).filter(|a| {
            usable(a.from)
                && usable(a.vector)
                && length(a.vector.map(|v| f64::from(v as f32))) > 0.0
        })
    }

    /// The arrows that can be drawn.
    pub fn arrows(&self) -> impl Iterator<Item = &Arrow> {
        (0..self.count(Part::Arrows)).filter_map(|i| self.arrow(i))
    }

    /// A dot, among them the vectors of 0, if it can be drawn.
    pub fn dot(&self, i: usize) -> Option<Dot> {
        let dot = match self {
            Self::Arrows(a) => a.zero.get(i).map(|s| Dot {
                at: s.at,
                reading: Reading::Value(0.0),
                sample: s.sample,
                on: None,
            }),
            Self::Dots(dots) => dots.get(i).copied(),
            Self::Lines { .. } => None,
        };
        dot.filter(|d| usable(d.at))
    }

    /// The dots that can be drawn.
    pub fn dots(&self) -> impl Iterator<Item = Dot> {
        (0..self.count(Part::Dots)).filter_map(|i| self.dot(i))
    }

    /// The pieces of all lines.
    pub fn segments(&self) -> impl Iterator<Item = Segment> {
        let lines = self.lines().iter().enumerate();
        lines.flat_map(|(line, l)| self.pieces(line, 0..l.points.len()))
    }

    fn lines(&self) -> &[FieldLine] {
        match self {
            Self::Arrows(_) | Self::Dots(_) => &[],
            Self::Lines { made, .. } => &made.lines,
        }
    }

    /// The pieces of a line from these of its points on.
    pub fn pieces(&self, line: usize, from: Range<usize>) -> impl Iterator<Item = Segment> {
        let of = self.lines().get(line);
        let read = move |i| {
            let none = Reading::None(Validity::Missing);
            let sizes = of.and_then(|l| l.magnitudes.as_ref());
            sizes.map_or(none, |m| m.get(i))
        };
        from.filter_map(move |first| {
            let points = &of?.points;
            let ends = [*points.get(first)?, *points.get(first + 1)?];
            ends.into_iter().all(usable).then(|| Segment {
                line,
                first,
                ends,
                readings: [read(first), read(first + 1)],
            })
        })
    }

    /// The arrowheads on the lines.
    pub fn heads(&self) -> &[Head] {
        match self {
            Self::Arrows(_) | Self::Dots(_) => &[],
            Self::Lines { heads, .. } => heads,
        }
    }

    /// The head's part of an arrow.
    pub fn head(&self) -> f32 {
        match self {
            Self::Arrows(a) => (a.head as f32).clamp(0.0, 1.0),
            Self::Dots(_) | Self::Lines { .. } => 1.0,
        }
    }

    /// The width of lines in points.
    pub fn width(&self) -> f32 {
        match self {
            Self::Arrows(_) | Self::Dots(_) => 0.0,
            Self::Lines { style, .. } => style.width,
        }
    }
}

impl Segment {
    /// The place and the magnitude at `t` from 0 to 1.
    pub fn at(&self, t: f64) -> (V3, Reading) {
        let [a, b] = self.ends;
        let place = add(scaled(a, 1.0 - t), scaled(b, t));
        let t = t as f32;
        (
            place,
            blend(&[(self.readings[0], 1.0 - t), (self.readings[1], t)]),
        )
    }
}

/// Places every `apart` millimetres along each line, from half of that on.
pub(super) fn heads(shape: &Shape, apart: f64) -> Vec<Head> {
    if apart <= 0.0 {
        return Vec::new();
    }
    let far = |s: &Segment| length(sub(s.ends[1], s.ends[0]));
    let total: f64 = shape.segments().map(|s| far(&s)).sum();
    let apart = apart.max(total / MOST_HEADS);
    let mut out = Vec::new();
    let (mut line, mut next) = (usize::MAX, 0.0);
    if !apart.is_finite() {
        return out;
    }
    for s in shape.segments() {
        if s.line != line {
            line = s.line;
            next = apart / 2.0;
        }
        let size = far(&s);
        let Some(along) = unit(sub(s.ends[1], s.ends[0])) else {
            continue;
        };
        while next <= size {
            let part = next / size;
            let (at, reading) = s.at(part);
            let on = (s, part);
            out.push(Head {
                at,
                along,
                reading,
                on,
            });
            next += apart;
        }
        next -= size;
    }
    out
}
