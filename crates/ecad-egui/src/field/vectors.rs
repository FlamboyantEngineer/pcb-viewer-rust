//! Arrows and lines beside the fields on surfaces.
//!
//! [`ecad_field::arrows`] turns vectors at points into arrows and [`ecad_field::trace`] follows a
//! field; both may run on another thread ([`TraceWork`]). A [`VectorLayer`] says what the result
//! is and how it looks. The host gives it to a view with the [`SnapshotKey`] of what it shows now,
//! and a layer made for another field, frame or phase is not drawn.
//!
//! ```
//! use ecad_egui::field::vectors::{LineStyle, VectorLayer, VectorPaint};
//! use ecad_egui::{Scene3dView, scene3d::Scene3dData};
//! use ecad_field::{FieldInfo, Reading, SnapshotKey, Tracing, trace};
//! # use std::sync::Arc;
//! # let scene = Arc::new(Scene3dData::default());
//!
//! let turning = trace::from_fn(([-9.0; 3], [9.0; 3]), 0.5, |p| {
//!     Reading::Value([-p[1] as f32, p[0] as f32, 0.0])
//! });
//! let now = SnapshotKey { field: 1, ..SnapshotKey::default() };
//! let seeds = trace::line_seeds([1.0, 0.0, 2.0], [6.0, 0.0, 2.0], 6)?;
//! let lines = trace::trace(&turning, &seeds, &Tracing::default(), now, &|| true)?;
//! let info = FieldInfo { name: "H".into(), unit: "A/m".into(), ..FieldInfo::default() };
//! let paint = VectorPaint::Flat([90, 200, 255]);
//! let layer = VectorLayer::lines(&scene, info, lines, LineStyle::default(), paint)?;
//! let mut view = Scene3dView::new(Arc::clone(&scene));
//! view.set_vectors(vec![(Arc::new(layer), now)]);
//! # Ok::<(), ecad_field::FieldError>(())
//! ```

pub(crate) mod gpu;
mod legend;
pub(crate) mod pick;
mod work;

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use ecad_field::arrows::Arrow;
use ecad_field::geometry::{add, length, scaled, sub, unit};
use ecad_field::trace::{FieldLine, Origin};
use ecad_field::{
    Arrows, ColorScale, FieldError, FieldInfo, Reading, Samples, SnapshotKey, Stats, StreamLines,
    V3, Validity, blend,
};

use crate::scene3d::{MeshId, Scene3dData};

pub use legend::vector_legend;
pub use pick::{VectorItem, VectorProbe};
pub use work::TraceWork;

/// What kind of quantity vectors are. The host knows it; it only names them in the legend and in
/// probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Quantity {
    /// Any vector field, such as E, H or a heat flux.
    #[default]
    Field,
    /// A current along a surface.
    SurfaceCurrent,
    /// Power for each area, such as a Poynting vector.
    PowerFlow,
}

/// What a layer shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VectorKind {
    /// Arrows at points.
    Arrows(Quantity),
    /// Lines traced along a field. Neither a line nor how close lines lie shows a path that energy
    /// or current takes.
    Lines(Quantity),
    /// Paths the host gave, whatever they mean to it.
    SuppliedPaths,
}

impl VectorKind {
    /// Its name in the legend.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Arrows(Quantity::Field) => "Field vectors",
            Self::Arrows(Quantity::SurfaceCurrent) => "Surface current",
            Self::Arrows(Quantity::PowerFlow) => "Power flow",
            Self::Lines(Quantity::Field) => "Field lines",
            Self::Lines(Quantity::SurfaceCurrent) => "Surface current lines",
            Self::Lines(Quantity::PowerFlow) => "Power flow lines",
            Self::SuppliedPaths => "Supplied paths",
        }
    }
}

/// The colour of arrows and lines.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum VectorPaint {
    /// One sRGB colour for all.
    Flat([u8; 3]),
    /// The colour of the magnitude, as the legend shows it. A place without one is gray.
    Magnitude(ColorScale),
}

impl VectorPaint {
    /// The scale of the magnitudes, if they give the colour.
    pub fn scale(&self) -> Option<&ColorScale> {
        match self {
            Self::Flat(_) => None,
            Self::Magnitude(scale) => Some(scale),
        }
    }
}

/// How lines look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineStyle {
    /// Width on the screen in points, the same near and far.
    pub width: f32,
    /// Distance between arrowheads along a line, millimetres. 0 gives none.
    pub heads_mm: f64,
}

impl Default for LineStyle {
    /// 2 points wide, without heads.
    fn default() -> Self {
        Self {
            width: 2.0,
            heads_mm: 0.0,
        }
    }
}

/// Most arrowheads on the lines of a layer. They stand farther apart when there would be more.
const MOST_HEADS: f64 = 50_000.0;

/// A place on a line that gets an arrowhead.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Head {
    pub at: V3,
    pub along: V3,
    pub reading: Reading,
    /// The piece it stands on, and how far along.
    pub on: (Segment, f64),
}

/// A piece of a line between two of its points.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Segment {
    pub line: usize,
    /// Index of its first point.
    pub first: usize,
    pub ends: [V3; 2],
    pub readings: [Reading; 2],
}

/// A dot with a value: a vector of 0, or the mark of a sample.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Dot {
    pub at: V3,
    pub reading: Reading,
    pub sample: usize,
    /// What the mark of a sample lies on. `None` for a vector of 0.
    pub on: Option<Ground>,
}

/// The surface under the mark of a sample.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ground {
    /// Across the surface, of length 1.
    pub normal: V3,
    /// About how far one mark lies from the next, millimetres.
    pub apart: f64,
}

/// Half the width of the dot of a vector of 0, points.
const DOT: f32 = 2.0;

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
pub(crate) const LARGEST_MARK: f32 = 3.0;

#[derive(Debug)]
pub(crate) enum Shape {
    Arrows(Arrows),
    /// The marks of samples, with no vectors to them.
    Dots(Vec<Dot>),
    Lines {
        made: StreamLines,
        style: LineStyle,
        heads: Vec<Head>,
    },
}

/// A shape and what follows from it, worked out when it is first asked for.
#[derive(Debug)]
pub(crate) struct Glyphs {
    shape: Shape,
    runs: OnceLock<Vec<Run>>,
    stats: OnceLock<Stats>,
}

/// A layer to draw or to pick from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Drawn<'a> {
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
pub(crate) enum Part {
    Pieces,
    Dots,
    Arrows,
    Heads,
}

/// Glyphs of one kind that follow each other, and a ball that holds their places.
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub part: Part,
    /// The line, for pieces.
    pub line: usize,
    pub from: Range<usize>,
    pub centre: V3,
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
pub(crate) const HEAD: f64 = 0.11;

fn runs(shape: &Shape) -> Vec<Run> {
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
pub(crate) fn usable(p: V3) -> bool {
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
fn heads(shape: &Shape, apart: f64) -> Vec<Head> {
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

/// Arrows or lines of one snapshot of one field, for one scene.
#[derive(Debug, Clone)]
pub struct VectorLayer {
    info: FieldInfo,
    snapshot: SnapshotKey,
    revision: u64,
    /// Where the instances of that scene were: arrows and lines stay in place when one moves.
    arrangement: u64,
    quantity: Quantity,
    paint: VectorPaint,
    on: Arc<[MeshId]>,
    glyphs: Arc<Glyphs>,
    /// Names the shape for the buffers made of it.
    pub(crate) version: u64,
    /// Whether it is drawn and probed.
    pub visible: bool,
    /// Drawn over everything and probed through everything, to look for what is hidden.
    pub on_top: bool,
}

impl VectorLayer {
    fn new(
        scene: &Scene3dData,
        info: FieldInfo,
        snapshot: SnapshotKey,
        shape: Shape,
        paint: VectorPaint,
    ) -> Self {
        static VERSIONS: AtomicU64 = AtomicU64::new(1);
        Self {
            info: FieldInfo {
                frame: snapshot.frame,
                ..info
            },
            snapshot,
            revision: scene.revision(),
            arrangement: scene.arrangement(),
            quantity: Quantity::Field,
            paint,
            on: Arc::default(),
            glyphs: Arc::new(Glyphs {
                shape,
                runs: OnceLock::new(),
                stats: OnceLock::new(),
            }),
            version: VERSIONS.fetch_add(1, Ordering::Relaxed),
            visible: true,
            on_top: false,
        }
    }

    /// Arrows made of the field, frame and phase that `snapshot` names. The frame of `info` is set
    /// to that of the snapshot. A vector of 0 is a dot.
    pub fn arrows(
        scene: &Scene3dData,
        info: FieldInfo,
        snapshot: SnapshotKey,
        arrows: Arrows,
        paint: VectorPaint,
    ) -> Self {
        Self::new(scene, info, snapshot, Shape::Arrows(arrows), paint)
    }

    /// Traced lines or paths of the host. They carry their own snapshot, and the frame of `info` is
    /// set to its frame.
    ///
    /// # Errors
    /// [`FieldError::Range`] when the width is not from 0.5 to 20 points or the distance of the
    /// heads is not usable, [`FieldError::Length`] when a line has not one magnitude for each
    /// point.
    pub fn lines(
        scene: &Scene3dData,
        info: FieldInfo,
        lines: StreamLines,
        style: LineStyle,
        paint: VectorPaint,
    ) -> Result<Self, FieldError> {
        let apart = style.heads_mm.is_finite() && style.heads_mm >= 0.0;
        if !apart || !(0.5..=20.0).contains(&style.width) {
            return Err(FieldError::Range);
        }
        for line in &lines.lines {
            let expected = line.points.len();
            if let Some(got) = line.magnitudes.as_ref().map(Samples::len)
                && got != expected
            {
                return Err(FieldError::Length { expected, got });
            }
        }
        let snapshot = lines.snapshot;
        let mut shape = Shape::Lines {
            made: lines,
            style,
            heads: Vec::new(),
        };
        let made = heads(&shape, style.heads_mm);
        if let Shape::Lines { heads, .. } = &mut shape {
            *heads = made;
        }
        Ok(Self::new(scene, info, snapshot, shape, paint))
    }

    /// The marks of samples, for [`super::SampleMarks`].
    pub(crate) fn dots(
        scene: &Scene3dData,
        info: FieldInfo,
        dots: Vec<Dot>,
        scale: ColorScale,
    ) -> Self {
        let snapshot = SnapshotKey {
            frame: info.frame,
            ..SnapshotKey::default()
        };
        let paint = VectorPaint::Magnitude(scale);
        Self::new(scene, info, snapshot, Shape::Dots(dots), paint)
    }

    /// The same, named as this kind of quantity. Supplied paths stay supplied paths.
    #[must_use]
    pub fn with_quantity(mut self, quantity: Quantity) -> Self {
        self.quantity = quantity;
        self
    }

    /// The same in other colours. Nothing is uploaded again.
    #[must_use]
    pub fn with_paint(mut self, paint: VectorPaint) -> Self {
        self.paint = paint;
        self
    }

    /// The same, shown only while one of these meshes is, as for a current on a layer of copper.
    /// Without meshes it is always shown.
    #[must_use]
    pub fn on_meshes(mut self, meshes: impl Into<Arc<[MeshId]>>) -> Self {
        self.on = meshes.into();
        self
    }

    /// The meshes it belongs to.
    pub fn meshes(&self) -> &[MeshId] {
        &self.on
    }

    /// What the field is.
    pub fn info(&self) -> &FieldInfo {
        &self.info
    }

    /// The field, frame and phase it was made of.
    pub fn snapshot(&self) -> SnapshotKey {
        self.snapshot
    }

    /// The scene it was made for.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Its colours.
    pub fn paint(&self) -> &VectorPaint {
        &self.paint
    }

    /// What it shows.
    pub fn kind(&self) -> VectorKind {
        match self.shape() {
            Shape::Arrows(_) | Shape::Dots(_) => VectorKind::Arrows(self.quantity),
            Shape::Lines { made, .. } => match made.origin {
                Origin::Traced => VectorKind::Lines(self.quantity),
                Origin::Supplied => VectorKind::SuppliedPaths,
            },
        }
    }

    /// Counts and bounds of the magnitudes, for an automatic scale and the legend.
    pub fn stats(&self) -> Stats {
        *self.glyphs.stats.get_or_init(|| match self.shape() {
            Shape::Arrows(a) => {
                let zero = a.zero.iter().map(|_| 0.0);
                let all = a.items.iter().map(|a| a.magnitude).chain(zero);
                Stats::of(all.map(Reading::Value))
            }
            Shape::Dots(dots) => Stats::of(dots.iter().map(|d| d.reading)),
            Shape::Lines { made, .. } => {
                let lines = made.lines.iter().filter_map(|l| l.magnitudes.as_ref());
                Stats::of(lines.flat_map(Samples::iter))
            }
        })
    }

    pub(crate) fn shape(&self) -> &Shape {
        &self.glyphs.shape
    }

    /// Its glyphs in runs with a ball around each, to pass over most of them at once.
    pub(crate) fn runs(&self) -> &[Run] {
        self.glyphs.runs.get_or_init(|| runs(self.shape()))
    }

    /// Tells whether any layer with this shape is left.
    pub(crate) fn held(&self) -> Weak<Glyphs> {
        Arc::downgrade(&self.glyphs)
    }

    /// Whether it may be shown in this scene while `now` is what the host shows.
    pub(crate) fn is_current(&self, now: &SnapshotKey, scene: &Scene3dData) -> bool {
        let made_for = (self.revision, self.arrangement);
        self.snapshot == *now && made_for == (scene.revision(), scene.arrangement())
    }
}

/// The layers of a view, each with the snapshot that its field shows now.
pub(crate) type Shown = (Arc<VectorLayer>, SnapshotKey);

/// Whether two lists would give the same picture and the same probes.
pub(crate) fn same(a: &[Shown], b: &[Shown]) -> bool {
    let pairs = a.iter().zip(b);
    a.len() == b.len() && pairs.fold(true, |s, (a, b)| s && Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(points: Vec<V3>, heads_mm: f64) -> VectorLayer {
        let sizes = Samples::new(points.iter().map(|p| p[0] as f32).collect::<Vec<_>>());
        let made = StreamLines::supplied(vec![(points, Some(sizes))], SnapshotKey::default());
        let style = LineStyle {
            heads_mm,
            ..LineStyle::default()
        };
        let paint = VectorPaint::Flat([0; 3]);
        let info = FieldInfo::default();
        VectorLayer::lines(&Scene3dData::default(), info, made.unwrap(), style, paint).unwrap()
    }

    #[test]
    fn heads_stand_evenly_along_a_line_and_across_its_points() {
        let l = lines(
            vec![[0.0; 3], [1.5, 0.0, 0.0], [1.5; 3], [5.5, 1.5, 1.5]],
            1.0,
        );
        let heads = l.shape().heads();
        // 1.5 + 1.5√2 + 4 millimetres long, the first head at half a millimetre.
        assert_eq!(heads.len(), 8);
        assert_eq!(heads[0].at, [0.5, 0.0, 0.0]);
        assert_eq!(heads[0].reading, Reading::Value(0.5));
        assert_eq!(heads[1].at, [1.5, 0.0, 0.0]);
        assert_eq!(heads[7].along, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn many_heads_stand_farther_apart_instead() {
        let l = lines(vec![[0.0; 3], [1e6, 0.0, 0.0]], 1e-6);
        let n = l.shape().heads().len();
        assert!((49_000..=50_001).contains(&n), "{n}");
    }

    #[test]
    fn magnitudes_are_counted_once_for_a_layer_and_its_copies() {
        let made = lines(vec![[1.0; 3], [2.0; 3]], 0.0);
        let copy = made.clone().with_paint(VectorPaint::Flat([9; 3]));
        let stats = made.stats();
        assert_eq!(stats.bounds, Some((1.0, 2.0)));
        assert_eq!(copy.glyphs.stats.get(), Some(&stats));
    }

    #[test]
    fn numbers_that_cannot_be_drawn_are_left_out() {
        let l = lines(
            vec![[0.0; 3], [1.0; 3], [1e300; 3], [2.0; 3], [3.0; 3]],
            0.0,
        );
        let drawn: Vec<_> = l.shape().segments().map(|s| s.first).collect();
        assert_eq!(drawn, [0, 3]);
        let arrow = |vector| Arrow {
            from: [0.0; 3],
            vector,
            magnitude: 1.0,
            sample: 0,
            at: [0.0; 3],
            shortened: false,
        };
        let arrows = Arrows {
            items: [[0.0; 3], [f64::NAN; 3], [1e-300; 3], [1.0; 3]]
                .map(arrow)
                .to_vec(),
            ..Arrows::default()
        };
        assert_eq!(Shape::Arrows(arrows).arrows().count(), 1);
    }
}
