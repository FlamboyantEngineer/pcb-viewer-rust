//! What arrow or line is at a point of the screen.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;

use ecad_field::geometry::{add, dot, length, scaled, sub, unit};
use ecad_field::{FieldInfo, Reading, SnapshotKey, V3, Validity};
use egui::{Pos2, Rect, pos2};

use super::{Dot, Drawn, HEAD, LARGEST_MARK, Part, Run, Segment, VectorKind};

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
#[non_exhaustive]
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
/// The least radius of an arrow's head in points, as in `arrow.vert`.
const LEAST_HEAD: f32 = 2.2;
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
    /// Whether what is drawn last covers the rest, as without a depth test.
    pub flat: bool,
}

/// Millimetres by which an arrowhead lies nearer to the eye than the line it stands on.
pub(crate) const ABOVE: f32 = 0.02;

/// Points an arrowhead is long on a line of this half width.
pub(crate) fn head_length(half: f32) -> f32 {
    half * 2.5 + 4.8
}

#[cfg(test)]
thread_local! {
    /// How many glyphs were looked at one by one.
    pub(crate) static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What is drawn over a pointer or beside it.
struct Candidate {
    layer: usize,
    /// Its place in what the layer draws: the kind, the line, and which of them.
    order: (Part, usize, usize),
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
    Dot(Dot),
    Piece(Segment, f64),
}

/// Where a pointer meets a glyph.
struct Touch {
    at: V3,
    /// Points from the axis or the middle to the pointer.
    away: f32,
    /// Of those how many lie in the glyph.
    half: f32,
    /// How far something round reaches from its axis, in points.
    thick: f32,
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
        #[cfg(test)]
        ASKED.set(ASKED.get() + 1);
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
        } else if self.depth(a) <= self.depth(b) {
            // Seen from its end, that end is what is seen.
            0.0
        } else {
            1.0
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

    /// A cone at a screen point, by the disc that is its foot: along its axis nothing else of it is
    /// seen. `radius` is in points.
    fn foot(&self, at: Pos2, foot: V3, tip: V3, radius: f32) -> Option<Touch> {
        let (p, along) = (self.project(foot), sub(tip, foot));
        let axis = unit(along)?;
        if p[2] + p[3] <= 0.0 {
            return None;
        }
        let [x, y, z, w] = self.eye.map(f64::from);
        let toward = if w == 0.0 {
            [x, y, z]
        } else {
            unit(sub([x, y, z], foot))?
        };
        let facing = dot(axis, toward);
        let middle = self.spot(p).0;
        let to = at - middle;
        // A little of the way, as the tip may be behind the eye.
        let ahead = add(foot, scaled(along, 1e-3));
        let drawn = (self.spot(self.project(ahead)).0 - middle).normalized();
        // The disc is an ellipse that is narrow along the axis drawn.
        let (long, wide) = (to.dot(drawn), to.dot(drawn.rot90()));
        let narrow = (facing.abs() as f32).max(1e-3);
        let part = if drawn.length_sq() > 0.5 {
            (long / narrow).hypot(wide) / radius
        } else {
            to.length() / radius
        };
        // The cone stands on it when it points to the eye.
        let up = if facing > 0.0 {
            f64::from(1.0 - part.min(1.0))
        } else {
            0.0
        };
        let away = to.length();
        Some(Touch {
            at: add(foot, scaled(along, up)),
            away,
            half: if part <= 1.0 { away } else { away / part },
            thick: 0.0,
        })
    }

    fn candidates(&self, place: usize, drawn: Drawn<'_>, at: Pos2, out: &mut Vec<Candidate>) {
        let point = f64::from(self.pixel(self.rect.height()));
        let (layer, shape) = (drawn.layer, drawn.layer.shape());
        let mut put = |order, glyph, touch: Touch| {
            let Touch {
                at,
                away,
                half,
                thick,
            } = touch;
            let beside = away - half;
            if beside <= REACH && self.keeps(at) {
                let front = (thick * thick - away * away).max(0.0).sqrt();
                let front = f64::from(front) * point * self.project(at)[3];
                out.push(Candidate {
                    layer: place,
                    order,
                    glyph,
                    // Within half a point it is still drawn over the pixel there.
                    beside: if beside < 0.5 { 0.0 } else { beside },
                    away,
                    depth: self.depth(at) - front,
                    at,
                    front,
                });
            }
        };
        let head = shape.head();
        // As wide as arrow.vert makes them.
        let mut arrow = |i: usize| {
            let a = shape.arrow(i)?;
            let (size, order) = (length(a.vector), (Part::Arrows, 0, i));
            let glyph = || Glyph::Arrow(a.sample, a.at, a.vector, a.magnitude);
            let points = |mm: f64, p: V3| (mm / (point * self.project(p)[3])) as f32;
            let neck = add(a.from, scaled(a.vector, f64::from(1.0 - head)));
            let radius = |p| points(HEAD * size, p).max(LEAST_HEAD);
            if head > 0.0
                && let Some(touch) = self.foot(at, neck, a.tip(), radius(neck))
            {
                put(order, glyph(), touch);
            }
            let (t, away) = self.nearest(at, a.from, a.tip())?;
            let (place, left) = (add(a.from, scaled(a.vector, t)), 1.0 - t as f32);
            let half = if left < head {
                radius(place) * left / head
            } else {
                points(0.035 * size, place).max(0.7)
            };
            let touch = Touch {
                at: place,
                away,
                half,
                thick: half,
            };
            put(order, glyph(), touch);
            Some(())
        };
        let half = shape.width() / 2.0;
        let long = head_length(half);
        let close = |r: &&Run| {
            let reach = match r.part {
                Part::Pieces => half,
                Part::Dots => LARGEST_MARK,
                Part::Arrows => LEAST_HEAD,
                // Both its ends and its foot.
                Part::Heads => 1.5 * long,
            };
            self.may_touch(at, r.centre, r.radius, reach + REACH)
        };
        let runs: Vec<&Run> = layer.runs().iter().filter(close).collect();
        for r in runs.iter().filter(|r| r.part == Part::Arrows) {
            for i in r.from.clone() {
                arrow(i);
            }
        }
        let of = |part| runs.iter().filter(move |r| r.part == part);
        for i in of(Part::Dots).flat_map(|r| r.from.clone()) {
            let is_in = |ranges: &[Range<usize>]| {
                let after = ranges.partition_point(|r| r.end <= i);
                ranges.get(after).is_some_and(|r| r.contains(&i))
            };
            if drawn.only.is_none_or(is_in)
                && let Some(dot) = shape.dot(i)
                && let Some((_, away)) = self.nearest(at, dot.at, dot.at)
            {
                let touch = Touch {
                    at: dot.at,
                    away,
                    half: dot.half(point * self.project(dot.at)[3]),
                    thick: 0.0,
                };
                put((Part::Dots, 0, i), Glyph::Dot(dot), touch);
            }
        }
        for i in of(Part::Heads).flat_map(|r| r.from.clone()) {
            let Some(h) = shape.heads().get(i) else {
                continue;
            };
            let by = f64::from(long) / 2.0 * point * self.project(h.at)[3];
            let [foot, tip] = [-by, by].map(|by| add(h.at, scaled(h.along, by)));
            let radius = 0.35 * long;
            let side = self.nearest(at, foot, tip).map(|(t, away)| Touch {
                at: h.at,
                away,
                half: radius * (1.0 - t as f32),
                thick: radius * (1.0 - t as f32),
            });
            let foot = self.foot(at, foot, tip, radius);
            let foot = foot.map(|touch| Touch { at: h.at, ..touch });
            for touch in [side, foot].into_iter().flatten() {
                put((Part::Heads, 0, i), Glyph::Piece(h.on.0, h.on.1), touch);
            }
        }
        for s in of(Part::Pieces).flat_map(|r| shape.pieces(r.line, r.from.clone())) {
            if let Some((t, away)) = self.nearest(at, s.ends[0], s.ends[1]) {
                let touch = Touch {
                    at: s.at(t).0,
                    away,
                    half,
                    thick: 0.0,
                };
                put((Part::Pieces, s.line, s.first), Glyph::Piece(s, t), touch);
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
        .filter(|c| c.layer == hit.layer && c.order.0 == Part::Pieces)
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

/// The glyph seen at `at`: of those under the pointer the one that covers the others, else the one
/// least beside it, and how far from the eye it is. `seen` says whether nothing hides a
/// place, or what is these millimetres nearer to the eye.
pub(crate) fn pick<'a>(
    sight: &Sight,
    layers: impl IntoIterator<Item = (usize, Drawn<'a>)>,
    at: Pos2,
    mut seen: impl FnMut(V3, f64) -> bool,
) -> Option<(VectorProbe, f64)> {
    let layers: Vec<_> = layers.into_iter().collect();
    let mut found = Vec::new();
    for (i, layer) in &layers {
        sight.candidates(*i, *layer, at, &mut found);
    }
    let of = |i: usize| layers.iter().find(|(k, _)| *k == i).map(|(_, l)| l.layer);
    let on_top = |c: &Candidate| of(c.layer).is_some_and(|l| l.on_top);
    found.sort_by(|a, b| {
        let beside = a.beside.total_cmp(&b.beside);
        let nearer = if sight.flat {
            Ordering::Equal
        } else {
            let front = on_top(b).cmp(&on_top(a));
            front.then(a.depth.total_cmp(&b.depth))
        };
        // At one place the last drawn is on top.
        let last = (b.layer, b.order).cmp(&(a.layer, a.order));
        beside.then(nearer).then(last)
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
        Glyph::Dot(dot) => {
            let item = VectorItem::Arrow { sample: dot.sample };
            (item, dot.at, Some([0.0; 3]), dot.reading, false)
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
    let probe = VectorProbe {
        layer: hit.layer,
        kind: layer.kind(),
        field: layer.info().clone(),
        snapshot: layer.snapshot(),
        item,
        world,
        vector,
        magnitude,
        interpolated,
    };
    Some((probe, hit.depth))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::vectors::{VectorLayer, VectorPaint};
    use crate::scene3d::Scene3dData;
    use ecad_field::arrows::{ArrowLength, ArrowStyle, at_points};
    use ecad_field::{Basis, Samples};

    /// 200 x 100 arrows, seen from above.
    #[test]
    fn a_pick_looks_at_few_of_many_arrows() {
        let place = |i: usize| [(i % 200) as f64, (i / 200) as f64, 0.0];
        let points: Vec<V3> = (0..20_000).map(place).collect();
        let vectors = Samples::new(vec![[1.0_f32, 0.0, 0.0]; points.len()]);
        let style = ArrowStyle::new(ArrowLength::Direction, 0.8, 0.0);
        let made = at_points(&points, &vectors, &Basis::World, &style, None).unwrap();
        let (info, now) = (FieldInfo::default(), SnapshotKey::default());
        let paint = VectorPaint::Flat([0; 3]);
        let layer = VectorLayer::arrows(&Scene3dData::default(), info, now, made, paint);
        let mut vp = [0.0; 16];
        (vp[0], vp[5], vp[10], vp[15]) = (0.01, 0.01, -0.001, 1.0);
        (vp[12], vp[13]) = (-1.0, -0.5);
        let sight = Sight {
            vp,
            rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 800.0)),
            eye: [0.0, 0.0, 1.0, 0.0],
            lift: 0.0,
            clip: [[0.0; 4]; 2],
            flat: false,
        };
        let at = sight.spot(sight.project([120.4, 37.0, 0.0])).0;
        ASKED.set(0);
        let (probe, _) = pick(&sight, [(0, (&layer).into())], at, |_, _| true).unwrap();
        let sample = 37 * 200 + 120;
        assert_eq!(probe.item, VectorItem::Arrow { sample });
        let asked = ASKED.get();
        assert!((1..1000).contains(&asked), "{asked} of 20000");
    }
}
