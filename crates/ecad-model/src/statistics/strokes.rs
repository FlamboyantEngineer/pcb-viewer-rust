//! Which lines on the copper layers are conductors, and how long they are.

use std::collections::{BTreeMap, BTreeSet};

use super::measure::{Measurements, note};
use crate::board::{Graphic, NetId, Track};
use crate::geometry::{Contour, Coord, PathSegment, Point, Shape};
use crate::layer::Layer;
use crate::length::track_length;
use crate::{Diagnostic, Owner, plane};

/// A line that carries current: a track, or a stroke of a fabrication file.
pub(super) struct Conductor {
    pub owner: Owner,
    pub layer: Layer,
    pub width: Coord,
    pub straight: usize,
    pub curved: usize,
    pub length_mm: f64,
    /// Both ends of its centre line.
    pub ends: [Point; 2],
}

/// The conductors of a board and the strokes that are none.
#[derive(Default)]
pub(super) struct Conductors {
    pub found: Vec<Conductor>,
    /// Strokes without a net on a board that names the net of its other lines, such as text.
    pub unnamed: BTreeMap<Layer, usize>,
    /// Strokes that lie side by side and paint an area.
    pub painting: BTreeMap<Layer, usize>,
    /// Whether the conductors are strokes that no net tells from other artwork.
    pub is_guess: bool,
    /// Whether copper is drawn, and all of it as areas, so that no conductor can be told.
    pub is_unknown: bool,
}

impl Conductors {
    pub fn of(measured: &Measurements<'_>) -> Self {
        let source = measured.source;
        let layers = measured.copper_layers().into_iter();
        let layers: BTreeSet<Layer> = layers
            .filter(|&l| !plane::is_negative_plane(source, l))
            .collect();
        let mut out = Self::default();
        let tracks = source.tracks.iter().enumerate();
        for (i, track) in tracks.filter(|(_, t)| layers.contains(&t.layer)) {
            out.found.extend(conductor(Owner::Track(i), track));
        }
        let lands = source.fabrication.lands.iter();
        let in_lands: BTreeSet<usize> = lands
            .flat_map(|r| {
                let first = match r.owner {
                    Owner::Graphic(i) => Some(i),
                    _ => None,
                };
                r.more.iter().copied().chain(first)
            })
            .collect();
        let copper: Vec<(usize, &Graphic)> = source
            .graphics
            .iter()
            .enumerate()
            .filter(|(_, g)| layers.contains(&g.layer) && !g.clear && g.keepout.is_none())
            .collect();
        let is_stroke =
            |(i, g): &&(usize, &Graphic)| !g.filled && g.stroke.width > 0 && !in_lands.contains(i);
        let strokes: Vec<(usize, &Graphic)> = copper.iter().filter(is_stroke).copied().collect();
        let names_nets = strokes.iter().any(|(_, g)| g.net.is_some());
        let has_tracks = !source.tracks.is_empty();
        let painting = painting(&strokes);
        for (i, graphic) in strokes {
            if (names_nets || has_tracks) && graphic.net.is_none() {
                *out.unnamed.entry(graphic.layer).or_default() += 1;
            } else if painting.contains(&i) {
                *out.painting.entry(graphic.layer).or_default() += 1;
            } else {
                let shape = graphic.shape.clone();
                let track = Track::new(graphic.layer, graphic.stroke.width, shape);
                let line = conductor(Owner::Graphic(i), &track);
                out.is_guess |= line.is_some() && graphic.net.is_none();
                out.found.extend(line);
            }
        }
        out.is_unknown = out.found.is_empty() && !has_tracks && !copper.is_empty();
        out
    }

    /// What limits the knowledge of the conductors of a board.
    pub fn notes(&self) -> Vec<Diagnostic> {
        let mut notes = Vec::new();
        if self.is_unknown {
            let message =
                "The source draws all copper as areas, so no conductor can be told from it.";
            notes.push(note("conductors-unknown", message));
        }
        if self.is_guess {
            let message = "Every line on the copper layers counts as a conductor, because no line has a net that tells \
                           conductors from text and hatching.";
            notes.push(note("conductors-guessed", message));
        }
        let count = |strokes: &BTreeMap<Layer, usize>| {
            u32::try_from(strokes.values().sum::<usize>()).unwrap_or(u32::MAX)
        };
        let unnamed = count(&self.unnamed);
        if unnamed > 0 {
            let message =
                "A line without a net does not count as a conductor, because other lines have one.";
            notes.push(note("line-without-net", message).times(unnamed));
        }
        let painting = count(&self.painting);
        if painting > 0 {
            let message =
                "Lines that lie side by side paint an area and do not count as conductors.";
            notes.push(note("painted-area", message).times(painting));
        }
        notes
    }
}

/// `None` for a line without a length, which is a dot.
fn conductor(owner: Owner, track: &Track) -> Option<Conductor> {
    let mut line = Conductor {
        owner,
        layer: track.layer,
        width: track.width,
        straight: 0,
        curved: 0,
        length_mm: 0.0,
        ends: [Point::ZERO; 2],
    };
    let points = track.shape.lines(1_000.0);
    let long = |points: &[Point]| -> f64 {
        let moves = points.array_windows::<2>();
        moves.map(|[a, b]| a.distance(*b)).sum()
    };
    let drawn: f64 = points.iter().map(|p| long(p)).sum();
    line.length_mm = drawn / 1e6;
    match &track.shape {
        Shape::Line { .. } => line.straight = 1,
        Shape::Arc { .. } => {
            line.curved = 1;
            line.length_mm = track_length(track) / 1e6;
        }
        Shape::Circle { radius, .. } => {
            line.curved = 1;
            line.length_mm = *radius as f64 / 1e6 * std::f64::consts::TAU;
        }
        Shape::Ellipse { .. } | Shape::Bezier { .. } => line.curved = 1,
        Shape::Polyline { points } => {
            line.straight = points.array_windows::<2>().filter(|[a, b]| a != b).count();
        }
        Shape::Rect { corner_radius, .. } => {
            line.straight = 4;
            line.curved = if *corner_radius > 0 { 4 } else { 0 };
        }
        Shape::Polygon(polygon) => {
            for contour in std::iter::once(&polygon.outline).chain(&polygon.holes) {
                let [straight, curved] = parts(contour);
                line.straight += straight;
                line.curved += curved;
            }
        }
    }
    let first = points.first().and_then(|p| p.first());
    let last = points.last().and_then(|p| p.last());
    line.ends = [*first?, *last?];
    (track.width > 0 && line.length_mm.is_finite() && line.length_mm > 0.0).then_some(line)
}

/// The straight and the curved parts of a closed contour.
fn parts(contour: &Contour) -> [usize; 2] {
    let mut at = contour.start;
    let mut parts = [0; 2];
    for segment in &contour.segments {
        match segment {
            PathSegment::Arc { .. } => parts[1] += 1,
            _ if segment.end() != at => parts[0] += 1,
            PathSegment::Line { .. } => {}
        }
        at = segment.end();
    }
    parts[0] += usize::from(at != contour.start);
    parts
}

/// A straight stroke by its line: how far that is from the origin, and from where to where it goes along it.
struct Ruled {
    graphic: usize,
    offset: f64,
    along: [f64; 2],
}

/// The strokes of at least three that lie side by side, each over the next by some of its width: they paint an area. Of
/// two neighbours the shorter one has half its length beside the other.
fn painting(strokes: &[(usize, &Graphic)]) -> BTreeSet<usize> {
    /// Directions in one half turn, close enough to keep those of rounded ends together.
    const DIRECTIONS: f64 = 31_416.0;
    let mut pens: BTreeMap<(Layer, Option<NetId>, Coord, i64), Vec<Ruled>> = BTreeMap::new();
    for &(graphic, g) in strokes {
        let Shape::Line { start, end } = g.shape else {
            continue;
        };
        if start == end {
            continue;
        }
        let [dx, dy] = [end.x as f64 - start.x as f64, end.y as f64 - start.y as f64];
        let turn = dy.atan2(dx).rem_euclid(std::f64::consts::PI) / std::f64::consts::PI;
        let direction = (turn * DIRECTIONS).round() % DIRECTIONS;
        let (sin, cos) = (direction / DIRECTIONS * std::f64::consts::PI).sin_cos();
        let along = [start, end].map(|p| p.x as f64 * cos + p.y as f64 * sin);
        let offsets = [start, end].map(|p| p.y as f64 * cos - p.x as f64 * sin);
        let key = (g.layer, g.net, g.stroke.width, direction as i64);
        pens.entry(key).or_default().push(Ruled {
            graphic,
            offset: f64::midpoint(offsets[0], offsets[1]),
            along: [along[0].min(along[1]), along[0].max(along[1])],
        });
    }
    let mut out = BTreeSet::new();
    for ((_, _, width, _), mut lines) in pens {
        lines.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        let width = width as f64;
        let is_beside = |a: &Ruled, b: &Ruled| {
            let shared = a.along[1].min(b.along[1]) - a.along[0].max(b.along[0]);
            let shorter = (a.along[1] - a.along[0]).min(b.along[1] - b.along[0]);
            let apart = (b.offset - a.offset).abs();
            apart > width / 100.0 && apart < width && shared * 2.0 >= shorter
        };
        for (i, line) in lines.iter().enumerate() {
            let below = lines[..i].iter().rev();
            let below = below
                .take_while(|l| line.offset - l.offset < width)
                .find(|l| is_beside(l, line));
            let mut above = lines[i + 1..].iter();
            let above = above
                .by_ref()
                .take_while(|l| l.offset - line.offset < width)
                .find(|l| is_beside(line, l));
            if let (Some(below), Some(above)) = (below, above) {
                out.extend([below.graphic, line.graphic, above.graphic]);
            }
        }
    }
    out
}
