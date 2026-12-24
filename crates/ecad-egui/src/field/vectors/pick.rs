//! What arrow or line is at a point of the screen.

use std::collections::HashMap;

use ecad_field::geometry::{add, dot, length, scaled, sub, unit};
use ecad_field::{FieldInfo, Reading, SnapshotKey, V3, Validity};
use egui::{Pos2, Rect, pos2};

use super::{Run, Segment, Shown, VectorKind, VectorLayer};

/// Which arrow or line of a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VectorItem {
    /// An arrow, or the dot of a vector of 0.
    Arrow {
        /// Index of the sample its vector comes from.
        sample: usize,
    },
    /// A line.
    Line {
        /// Its index among the lines given. Traced lines have the order of their seeds.
        line: usize,
        /// The point of the line before the place.
        point: usize,
        /// How far the place is towards the next point, from 0 to 1.
        part: f64,
    },
}

/// The arrow or line seen at a point of a view.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorProbe {
    /// The place of its layer in the list given to the view.
    pub layer: usize,
    /// What the layer shows.
    pub kind: VectorKind,
    /// The field with its unit and its frame.
    pub field: FieldInfo,
    /// The field, frame and phase the arrow or line was made of.
    pub snapshot: SnapshotKey,
    /// Which one.
    pub item: VectorItem,
    /// The place the vector holds for, scene millimetres: the sample of an arrow, the point of a
    /// line nearest to the pointer.
    pub world: V3,
    /// The vector there along the axes of the scene, in the unit of the field. On a traced line it
    /// has the direction of the line. `None` on a path of the host, whose direction means what the
    /// host says, and where there is no magnitude.
    pub vector: Option<V3>,
    /// Its magnitude, as the colour has it.
    pub magnitude: Reading,
    /// Whether the magnitude is mixed from two points of a line.
    pub interpolated: bool,
}

/// How far from a glyph a pointer still finds it, in points.
const REACH: f32 = 3.0;
/// Most glyphs under one point that are asked whether they are hidden.
const MOST_ASKED: usize = 64;

/// How a view shows the scene, for drawing and for picking alike.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sight {
    /// From the scene to normalised device coordinates.
    pub vp: [f32; 16],
    pub rect: Rect,
    /// The eye with a 1, or the direction towards it with a 0.
    pub eye: [f32; 4],
    /// Millimetres by which glyphs are drawn nearer to the eye than they are.
    pub lift: f32,
    /// Half-spaces that hold what is shown: `x, y, z, w` with `x·px + y·py + z·pz + w >= 0`.
    pub clip: [[f32; 4]; 2],
}

/// A half-space with everything in it.
pub(crate) const ALL: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Millimetres by which an arrowhead lies nearer to the eye than the line it stands on.
pub(crate) const ABOVE: f32 = 0.02;

/// Points an arrowhead is long on a line of this half width.
pub(crate) fn head_length(half: f32) -> f32 {
    half * 2.5 + 4.8
}

/// What is drawn over a pointer or beside it.
struct Candidate {
    layer: usize,
    glyph: Glyph,
    /// Points between it and the pointer.
    beside: f32,
    /// Points between its axis and the pointer.
    away: f32,
    /// How far from the eye its front is, for a parallel view from any plane across.
    depth: f64,
    /// The place seen.
    at: V3,
    /// Millimetres by which its front is nearer to the eye than that place.
    front: f64,
}

enum Glyph {
    Arrow(usize, V3, V3, f32),
    Dot(usize, V3),
    Piece(Segment, f64),
}

/// A place on the screen and the depth that perspective divides by.
type Spot = (Pos2, f64);

impl Sight {
    fn project(&self, p: V3) -> [f64; 4] {
        let m = self.vp.map(f64::from);
        std::array::from_fn(|k| m[k] * p[0] + m[4 + k] * p[1] + m[8 + k] * p[2] + m[12 + k])
    }

    fn spot(&self, [x, y, _, w]: [f64; 4]) -> Spot {
        let (c, half) = (self.rect.center(), self.rect.size() / 2.0);
        let at = pos2(c.x + (x / w) as f32 * half.x, c.y - (y / w) as f32 * half.y);
        (at, w)
    }

    /// Whether a point is in every half-space shown. `kept` of vector.glsl is the same.
    pub fn keeps(&self, p: V3) -> bool {
        let inside = |c: &[f32; 4]| {
            let [x, y, z, w] = c.map(f64::from);
            dot([x, y, z], p) + w >= 0.0
        };
        self.clip.iter().all(inside)
    }

    /// Millimetres of a point of the screen, or of a pixel of `height` of them, where the depth
    /// is 1.
    pub fn pixel(&self, height: f32) -> f32 {
        let row = [self.vp[1], self.vp[5], self.vp[9]].map(f64::from);
        (2.0 / (f64::from(height) * length(row))) as f32
    }

    fn depth(&self, p: V3) -> f64 {
        let [x, y, z, w] = self.eye.map(f64::from);
        if w == 0.0 {
            -dot(p, [x, y, z])
        } else {
            length(sub(p, [x, y, z]))
        }
    }

    /// The part of the way from `a` to `b` that is nearest to a screen point, and how many points
    /// it is away. `None` when all of it is behind the eye.
    fn nearest(&self, at: Pos2, a: V3, b: V3) -> Option<(f64, f32)> {
        let (pa, pb) = (self.project(a), self.project(b));
        let near = [pa, pb].map(|p| p[2] + p[3]);
        let cut = |from: f64, to: f64| (from / (from - to) + 1e-4).min(1.0);
        let (from, to) = match near.map(|v| v > 0.0) {
            [false, false] => return None,
            [true, true] => (0.0, 1.0),
            [false, true] => (cut(near[0], near[1]), 1.0),
            [true, false] => (0.0, 1.0 - cut(near[1], near[0])),
        };
        let on = |t: f64| std::array::from_fn(|k| pa[k] * (1.0 - t) + pb[k] * t);
        let ((sa, wa), (sb, wb)) = (self.spot(on(from)), self.spot(on(to)));
        let way = sb - sa;
        let size = way.length_sq();
        let t = if size > 1e-8 {
            ((at - sa).dot(way) / size).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let distance = at.distance(sa + way * t);
        // Even steps on the screen are not even steps along the line.
        let t = f64::from(t);
        let part = t * wa / (t * wa + (1.0 - t) * wb);
        Some((from + (to - from) * part, distance))
    }

    /// Whether a ball comes within `reach` points of a screen point, or may.
    fn may_touch(&self, at: Pos2, centre: V3, radius: f64, reach: f32) -> bool {
        let row = [self.vp[3], self.vp[7], self.vp[11]].map(f64::from);
        let nearer = radius * length(row);
        let p = self.project(centre);
        let depth = p[3] - nearer;
        if depth <= 0.0 {
            return true;
        }
        let point = f64::from(self.pixel(self.rect.height()));
        let (place, _) = self.spot(p);
        let aside = f64::from(place.distance(self.rect.center())) * point;
        // Moving by the radius shifts it across, and what is off the axis by its depth too.
        let size = (radius + aside * nearer) / (point * depth);
        f64::from(place.distance(at) - reach) <= size
    }

    fn candidates(&self, layer: usize, of: &VectorLayer, at: Pos2, out: &mut Vec<Candidate>) {
        let point = f64::from(self.pixel(self.rect.height()));
        // `thick` is how far something round reaches from its axis, which is that much farther.
        let mut put = |glyph, place, away: f32, half: f32, thick: f32| {
            let beside = away - half;
            if beside <= REACH && self.keeps(place) {
                let front = (thick * thick - away * away).max(0.0).sqrt();
                let front = f64::from(front) * point * self.project(place)[3];
                out.push(Candidate {
                    layer,
                    glyph,
                    // Within half a point it is still drawn over the pixel there.
                    beside: if beside < 0.5 { 0.0 } else { beside },
                    away,
                    depth: self.depth(place) - front,
                    at: place,
                    front,
                });
            }
        };
        let head = of.shape().head();
        for a in of.shape().arrows() {
            let Some((t, far)) = self.nearest(at, a.from, a.tip()) else {
                continue;
            };
            let place = add(a.from, scaled(a.vector, t));
            // As wide as arrow.vert makes it.
            let points = |mm: f64| (mm / (point * self.project(place)[3])) as f32;
            let (size, left) = (length(a.vector), 1.0 - t as f32);
            let half = if left < head {
                points(0.11 * size).max(2.2) * left / head
            } else {
                points(0.035 * size).max(0.7)
            };
            let glyph = Glyph::Arrow(a.sample, a.at, a.vector, a.magnitude);
            put(glyph, place, far, half, half);
        }
        for s in of.shape().dots() {
            if let Some((_, far)) = self.nearest(at, s.at, s.at) {
                put(Glyph::Dot(s.sample, s.at), s.at, far, DOT, 0.0);
            }
        }
        let half = of.shape().width() / 2.0;
        let size = head_length(half);
        for h in of.shape().heads() {
            let reach = f64::from(size) / 2.0 * point * self.project(h.at)[3];
            let ends = [-reach, reach].map(|by| add(h.at, scaled(h.along, by)));
            if self.may_touch(at, h.at, reach, size)
                && let Some((t, far)) = self.nearest(at, ends[0], ends[1])
            {
                let half = 0.35 * size * (1.0 - t as f32);
                put(Glyph::Piece(h.on.0, h.on.1), h.at, far, half, half);
            }
        }
        // After the heads, so that a piece is preferred to the head on it.
        let close = |r: &&Run| self.may_touch(at, r.centre, r.radius, half + REACH);
        let runs = of.shape().runs().iter().filter(close);
        for s in runs.flat_map(|r| of.shape().pieces(r.line, r.from.clone())) {
            if let Some((t, far)) = self.nearest(at, s.ends[0], s.ends[1]) {
                put(Glyph::Piece(s, t), s.at(t).0, far, half, 0.0);
            }
        }
    }
}

/// Of the pieces of one line that follow each other under the pointer the one nearest to it. The
/// widths of neighbours overlap, so the one nearest to the eye is not where the pointer is.
fn nearest_piece<'a>(
    found: &'a [Candidate],
    hit: &'a Candidate,
    mut seen: impl FnMut(&Candidate) -> bool,
) -> &'a Candidate {
    let Glyph::Piece(start, _) = &hit.glyph else {
        return hit;
    };
    let pieces: HashMap<usize, &Candidate> = (found.iter())
        .filter(|c| c.layer == hit.layer)
        .filter_map(|c| match &c.glyph {
            Glyph::Piece(s, _) if s.line == start.line => Some((s.first, c)),
            _ => None,
        })
        .collect();
    let mut best = hit;
    let before = (0..start.first).rev().map_while(|i| pieces.get(&i));
    let after = (start.first + 1..).map_while(|i| pieces.get(&i));
    for c in before.chain(after).take(MOST_ASKED) {
        if c.away < best.away && seen(c) {
            best = c;
        }
    }
    best
}

/// Half the width of the dot of a vector of 0, points.
pub(crate) const DOT: f32 = 2.0;

/// The glyph seen at `at`: of those under the pointer the nearest to the eye, else the one least
/// beside it. `seen` says whether nothing hides a
/// place, or what is these millimetres nearer to the eye.
pub(crate) fn pick<'a>(
    sight: &Sight,
    layers: impl IntoIterator<Item = (usize, &'a Shown)>,
    at: Pos2,
    mut seen: impl FnMut(V3, f64) -> bool,
) -> Option<VectorProbe> {
    let layers: Vec<_> = layers.into_iter().collect();
    let mut found = Vec::new();
    for (i, (layer, _)) in &layers {
        sight.candidates(*i, layer, at, &mut found);
    }
    let of = |i: usize| layers.iter().find(|(k, _)| *k == i).map(|(_, l)| &l.0);
    let on_top = |c: &Candidate| of(c.layer).is_some_and(|l| l.on_top);
    found.sort_by(|a, b| {
        let front = on_top(b).cmp(&on_top(a));
        let beside = a.beside.total_cmp(&b.beside);
        beside.then(front).then(a.depth.total_cmp(&b.depth))
    });
    let hit = (found.iter().take(MOST_ASKED)).find(|c| on_top(c) || seen(c.at, c.front))?;
    let hit = nearest_piece(&found, hit, |c| on_top(c) || seen(c.at, c.front));
    let layer = of(hit.layer)?;
    let (item, world, vector, magnitude, interpolated) = match &hit.glyph {
        Glyph::Arrow(sample, at, vector, size) => {
            let value = if size.is_finite() {
                Reading::Value(*size)
            } else {
                Reading::None(Validity::NotFinite)
            };
            let vector = unit(*vector).map(|d| scaled(d, f64::from(*size)));
            (
                VectorItem::Arrow { sample: *sample },
                *at,
                vector,
                value,
                false,
            )
        }
        Glyph::Dot(sample, at) => {
            let item = VectorItem::Arrow { sample: *sample };
            (item, *at, Some([0.0; 3]), Reading::Value(0.0), false)
        }
        Glyph::Piece(s, part) => {
            let (world, value) = s.at(*part);
            let item = VectorItem::Line {
                line: s.line,
                point: s.first,
                part: *part,
            };
            let along = unit(sub(s.ends[1], s.ends[0]));
            let along = along.filter(|_| layer.kind() != VectorKind::SuppliedPaths);
            let vector = along.zip(value.value());
            let vector = vector.map(|(d, v)| scaled(d, f64::from(v)));
            let mixed = value.value().is_some() && *part > 0.0 && *part < 1.0;
            (item, world, vector, value, mixed)
        }
    };
    Some(VectorProbe {
        layer: hit.layer,
        kind: layer.kind(),
        field: layer.info().clone(),
        snapshot: layer.snapshot(),
        item,
        world,
        vector,
        magnitude,
        interpolated,
    })
}
