//! Finds the arcs in a closed line of points.
//!
//! Areas are cut as polygons, whose corners lie on the arcs that they stand for. Runs of corners on one circle
//! become that arc again, so that a hole is a cylinder in CAD and not a prism. What stays a run of lines can be
//! made of fewer ones.

use std::collections::{BTreeMap, BTreeSet};

use crate::mesh::Xy;

/// How far a corner may be off the circle through its run, millimetres.
const OFF_CIRCLE: f64 = 5e-4;
/// How far a chord may be from its arc where nothing else is asked for, millimetres. A polygon with longer sides is
/// meant as one.
const OFF_CHORD: f64 = 6e-3;
/// The widest angle of a chord. An octagon keeps its corners.
const WIDEST_CHORD: f64 = 25.0 / 180.0 * std::f64::consts::PI;
/// The widest arc that is not a whole circle, so that its ends stay apart.
const WIDEST_ARC: f64 = 350.0 / 180.0 * std::f64::consts::PI;
/// The narrowest arc. Less of a circle is as good as straight.
const NARROWEST_ARC: f64 = 5.0 / 180.0 * std::f64::consts::PI;
/// Corners closer together than this are one, millimetres.
const SAME_CORNER: f64 = 1e-5;
/// Beyond this radius a run is as good as straight, millimetres.
const LARGEST_RADIUS: f64 = 1e4;
/// Chords that an arc has at least. Any two lie on some circle.
const LEAST_CHORDS: usize = 3;
/// How much longer than its neighbours a chord of one arc may be. Those at the ends can be cut short.
const LONGER_CHORD: f64 = 1.05;
/// Where a point of an outline goes back beside itself, it ends where it is this wide, millimetres.
const NARROWEST_TIP: f64 = 2e-3;
/// A corner that turns back by more than this is such a point, as the sine of what is left.
const SHARPEST: f64 = 0.03;
/// A longer line keeps its ends, so that it does not turn, millimetres. Short lines beside it would else take it along.
const EXACT_LINE: f64 = 0.2;
/// Sides of a polygon that can be a whole circle: more than the widest chord leaves.
const LEAST_SIDES: usize = 15;

/// What joins a corner to the next one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Side {
    Line,
    Arc {
        center: Xy,
        radius: f64,
        is_left: bool,
    },
}

/// A closed line. The side at an index starts at the corner there. A circle has one corner.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Outline {
    pub corners: Vec<Xy>,
    pub sides: Vec<Side>,
    /// The corners along each side that its arc stands for.
    replaced: Vec<Vec<Xy>>,
}

/// To the nanometre that boards are drawn in.
fn rounded(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

fn distance(a: Xy, b: Xy) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The circle through three points.
fn circle(a: Xy, b: Xy, c: Xy) -> Option<(Xy, f64)> {
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
    let double = 2.0 * (u[0] * v[1] - u[1] * v[0]);
    let (uu, vv) = (u[0] * u[0] + u[1] * u[1], v[0] * v[0] + v[1] * v[1]);
    let x = (v[1] * uu - u[1] * vv) / double;
    let y = (u[0] * vv - v[0] * uu) / double;
    let radius = x.hypot(y);
    (radius < LARGEST_RADIUS).then_some(([a[0] + x, a[1] + y], radius))
}

/// The arc along `count` chords of a closed line from the corner `from`.
fn arc(corners: &[Xy], from: usize, count: usize, slack: f64) -> Option<Side> {
    let at = |i: usize| corners[(from + i) % corners.len()];
    let is_whole = count == corners.len();
    let (center, radius) = if is_whole {
        circle(at(0), at(count / 3), at(count * 2 / 3))?
    } else {
        circle(at(0), at(count / 2), at(count))?
    };
    let angle = |p: Xy| (p[1] - center[1]).atan2(p[0] - center[0]);
    let chord = |i: usize| distance(at(i), at(i + 1));
    let inner = if is_whole { 0..count } else { 1..count - 1 };
    let shortest = inner.map(chord).fold(f64::MAX, f64::min);
    let mut turned = 0.0_f64;
    for i in 0..count {
        if chord(i) > shortest * LONGER_CHORD {
            return None;
        }
        let (a, b) = (at(i), at(i + 1));
        if (distance(b, center) - radius).abs() > OFF_CIRCLE {
            return None;
        }
        let mut turn = angle(b) - angle(a);
        if turn > std::f64::consts::PI {
            turn -= std::f64::consts::TAU;
        } else if turn < -std::f64::consts::PI {
            turn += std::f64::consts::TAU;
        }
        let is_back = turn * turned < 0.0 || turn == 0.0;
        let gap = radius * (1.0 - (turn / 2.0).cos());
        if is_back || turn.abs() > WIDEST_CHORD || gap > OFF_CHORD.max(slack) {
            return None;
        }
        turned += turn;
    }
    (is_whole || (NARROWEST_ARC..=WIDEST_ARC).contains(&turned.abs())).then_some(Side::Arc {
        center: center.map(rounded),
        radius: rounded(radius),
        is_left: turned > 0.0,
    })
}

/// The longest arc from a corner within `most` chords, and how many it has.
fn longest(corners: &[Xy], from: usize, most: usize, slack: f64) -> Option<(usize, Side)> {
    if most < LEAST_CHORDS {
        return None;
    }
    let mut count = LEAST_CHORDS;
    let mut best = arc(corners, from, count, slack)?;
    let mut step = 1;
    while step > 0 {
        let next = (count + step).min(most);
        match arc(corners, from, next, slack).filter(|_| next > count) {
            Some(longer) => {
                (count, best) = (next, longer);
                step *= 2;
            }
            None => step /= 2,
        }
    }
    Some((count, best))
}

/// Whether the middle one of three points is on the line between the others.
fn is_between(a: Xy, b: Xy, c: Xy) -> bool {
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
    let off = (u[0] * v[1] - u[1] * v[0]).abs();
    let is_onward = u[0] * v[0] + u[1] * v[1] > 0.0;
    is_onward && off <= 1e-6 * distance(a, c)
}

/// Whether a corner turns back beside the line that comes to it.
fn is_tip(a: Xy, b: Xy, c: Xy) -> bool {
    let (u, v) = ([a[0] - b[0], a[1] - b[1]], [c[0] - b[0], c[1] - b[1]]);
    let is_back = u[0] * v[0] + u[1] * v[1] > 0.0;
    is_back && (u[0] * v[1] - u[1] * v[0]).abs() < SHARPEST * distance(a, b) * distance(b, c)
}

/// The corners of a closed line to the nanometre, without the points where it has no width.
fn corners_of(ring: &[Xy]) -> Vec<Xy> {
    let mut corners: Vec<Xy> = ring.iter().map(|p| p.map(rounded)).collect();
    corners.dedup_by(|b, a| distance(*a, *b) < SAME_CORNER);
    while corners.len() > 1 && distance(corners[0], corners[corners.len() - 1]) < SAME_CORNER {
        corners.pop();
    }
    let mut at = 0;
    let mut since = 0;
    while corners.len() > 2 && since < corners.len() {
        let n = corners.len();
        let i = at % n;
        let (before, after) = ((i + n - 1) % n, (i + 1) % n);
        let [a, b, c] = [before, i, after].map(|k| corners[k]);
        if distance(a, b) > 0.0 && distance(b, c) > 0.0 && !is_tip(a, b, c) {
            at = i + 1;
            since += 1;
            continue;
        }
        since = 0;
        // As far back as the shorter side goes, or to where the other side is far enough.
        let (long, short) = (
            distance(a, b).max(distance(b, c)),
            distance(a, b).min(distance(b, c)),
        );
        let cross = (a[0] - b[0]) * (c[1] - b[1]) - (a[1] - b[1]) * (c[0] - b[0]);
        let width = cross.abs() / (long * short);
        if short * width > NARROWEST_TIP {
            let back = NARROWEST_TIP / width;
            let toward = |p: Xy| {
                let part = back / distance(p, b);
                [0, 1].map(|k| rounded(b[k] + (p[k] - b[k]) * part))
            };
            corners[i] = toward(a);
            corners.insert(i + 1, toward(c));
            at = i + 2;
        } else {
            corners.remove(i);
            at = i + n - 2;
        }
    }
    corners
}

/// How far the middle of an arc is from the line between its ends.
fn rise(corners: &[Xy], from: usize, count: usize) -> f64 {
    let at = |i: usize| corners[(from + i) % corners.len()];
    let middle = at(count / 2);
    off_line(middle, at(0), at(count))
}

/// How far a point is from the line between two others.
fn off_line(p: Xy, a: Xy, b: Xy) -> f64 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let length = along[0].hypot(along[1]);
    if length == 0.0 {
        return distance(p, a);
    }
    let from = [p[0] - a[0], p[1] - a[1]];
    let part = (from[0] * along[0] + from[1] * along[1]) / (length * length);
    let part = part.clamp(0.0, 1.0);
    distance(p, [a[0] + along[0] * part, a[1] + along[1] * part])
}

/// The arcs and lines of a closed line of points, with sides within `slack` of the points. `None` when it encloses
/// nothing.
fn fit(ring: &[Xy], slack: f64) -> Option<Outline> {
    let mut corners = corners_of(ring);
    let n = corners.len();
    if n < 3 {
        return None;
    }
    if n >= LEAST_SIDES
        && let Some(side) = arc(&corners, 0, n, slack)
    {
        return Some(Outline {
            corners: vec![corners[0]],
            sides: vec![side],
            replaced: vec![corners[1..].to_vec()],
        });
    }
    // An arc must not be cut where the list happens to start: begin where none goes on.
    let goes_on = |i: usize| {
        n > LEAST_CHORDS
            && [1, 2].into_iter().any(|before| {
                let from = (i + n - before) % n;
                arc(&corners, from, LEAST_CHORDS, slack).is_some()
            })
    };
    let start = (0..n).find(|i| !goes_on(*i)).unwrap_or(0);
    corners.rotate_left(start);
    let mut out = Outline {
        corners: Vec::new(),
        sides: Vec::new(),
        replaced: Vec::new(),
    };
    let mut i = 0;
    while i < n {
        out.corners.push(corners[i]);
        let arc = longest(&corners, i, n - i, slack);
        // A flat arc is worth no face of its own: its chords go into the lines beside it.
        if let Some((count, side)) = arc.filter(|(count, _)| rise(&corners, i, *count) > slack) {
            out.sides.push(side);
            out.replaced.push(corners[i + 1..i + count].to_vec());
            i += count;
        } else {
            out.sides.push(Side::Line);
            out.replaced.push(Vec::new());
            i += 1;
        }
    }
    straighten(&mut out);
    if slack > 0.0 {
        join_lines(&mut out, slack);
    }
    (out.sides.len() > 2 || out.sides.iter().any(|s| *s != Side::Line)).then_some(out)
}

/// Takes out the corners between two lines in one direction.
fn straighten(outline: &mut Outline) {
    let n = outline.corners.len();
    let is_line = |i: usize| outline.sides[i % n] == Side::Line;
    let mut kept: Vec<usize> = Vec::with_capacity(n);
    for i in 0..n {
        let before = kept.last().copied().unwrap_or(n - 1);
        let [a, b, c] = [before, i, (i + 1) % n].map(|k| outline.corners[k]);
        let is_flat = is_line(i + n - 1) && is_line(i) && is_between(a, b, c);
        if !is_flat {
            kept.push(i);
        }
    }
    outline.corners = kept.iter().map(|i| outline.corners[*i]).collect();
    outline.sides = kept.iter().map(|i| outline.sides[*i]).collect();
    outline.replaced = (kept.iter())
        .map(|i| std::mem::take(&mut outline.replaced[*i]))
        .collect();
}

/// Makes runs of lines from fewer ones that pass every corner within `slack`. The same corners give the same lines
/// whichever way they run, so that two areas that share a border still do.
fn join_lines(outline: &mut Outline, slack: f64) {
    let n = outline.corners.len();
    let is_line = |i: usize| outline.sides[i % n] == Side::Line;
    let mut kept: BTreeSet<usize> = BTreeSet::new();
    let is_long =
        |i: usize| distance(outline.corners[i], outline.corners[(i + 1) % n]) > EXACT_LINE;
    for i in (0..n).filter(|i| !is_line(*i) || is_long(*i)) {
        kept.extend([i, (i + 1) % n]);
    }
    if kept.is_empty() {
        let first = |a: &usize, b: &usize| {
            let (p, q) = (outline.corners[*a], outline.corners[*b]);
            p[0].total_cmp(&q[0]).then(p[1].total_cmp(&q[1]))
        };
        kept.extend((0..n).min_by(first));
        kept.extend((0..n).max_by(first));
    }
    let ends: Vec<usize> = kept.iter().copied().collect();
    let next = ends.iter().skip(1).copied();
    let next = next.chain(ends.first().map(|first| first + n));
    let mut runs: Vec<(usize, usize)> = ends.iter().copied().zip(next).collect();
    while let Some((from, to)) = runs.pop() {
        if to - from < 2 {
            continue;
        }
        let at = |i: usize| outline.corners[i % n];
        let off = |i: usize| off_line(at(i), at(from), at(to));
        let farthest = (from + 1..to).max_by(|a, b| {
            let (p, q) = (at(*a), at(*b));
            let place = p[0].total_cmp(&q[0]).then(p[1].total_cmp(&q[1]));
            off(*a).total_cmp(&off(*b)).then(place)
        });
        if let Some(i) = farthest.filter(|i| off(*i) > slack) {
            kept.insert(i % n);
            runs.extend([(from, i), (i, to)]);
        }
    }
    let kept: Vec<usize> = kept.into_iter().collect();
    let after = kept.iter().skip(1).copied();
    let after = after.chain(kept.first().map(|first| first + n));
    let replaced = kept.iter().zip(after).map(|(i, next)| {
        if is_line(*i) {
            (i + 1..next).map(|k| outline.corners[k % n]).collect()
        } else {
            outline.replaced[*i].clone()
        }
    });
    let replaced: Vec<Vec<Xy>> = replaced.collect();
    outline.sides = kept.iter().map(|i| outline.sides[*i]).collect();
    outline.corners = kept.iter().map(|i| outline.corners[*i]).collect();
    outline.replaced = replaced;
}

/// The arcs and lines of the outlines of one area, with lines within `slack` of the corners. An arc is as far from
/// its chords as they were cut, and a line as far as the slack, so that they can meet a side that passes close by:
/// there the corners stay.
pub(super) fn fit_all(rings: &[Vec<Xy>], slack: f64) -> Vec<Outline> {
    let Some((outer, holes)) = rings.split_first() else {
        return Vec::new();
    };
    let Some(outer) = fit(outer, slack) else {
        return Vec::new();
    };
    let mut outlines = vec![outer];
    outlines.extend(holes.iter().filter_map(|ring| fit(ring, slack)));
    loop {
        let crossed = crossed(&outlines, slack);
        if crossed.is_empty() {
            return outlines;
        }
        for (outline, sides) in crossed {
            outlines[outline].restore(&sides);
        }
    }
}

impl Outline {
    /// Gives some sides the corners back that they stand for.
    fn restore(&mut self, which: &BTreeSet<usize>) {
        let old = std::mem::replace(
            self,
            Self {
                corners: Vec::new(),
                sides: Vec::new(),
                replaced: Vec::new(),
            },
        );
        let sides = old.corners.into_iter().zip(old.sides).zip(old.replaced);
        for (i, ((corner, side), replaced)) in sides.enumerate() {
            if which.contains(&i) {
                for corner in std::iter::once(corner).chain(replaced) {
                    self.corners.push(corner);
                    self.sides.push(Side::Line);
                    self.replaced.push(Vec::new());
                }
            } else {
                self.corners.push(corner);
                self.sides.push(side);
                self.replaced.push(replaced);
            }
        }
    }
}

/// A side with its ends and the box around it.
struct Placed {
    of: (usize, usize),
    ends: [Xy; 2],
    side: Side,
    /// Whether it stands for other corners than its ends.
    is_fitted: bool,
    low: Xy,
    high: Xy,
}

/// The sides that stand for others and that another side crosses, by their outline.
fn crossed(outlines: &[Outline], slack: f64) -> BTreeMap<usize, BTreeSet<usize>> {
    let mut sides = Vec::new();
    for (i, outline) in outlines.iter().enumerate() {
        let n = outline.corners.len();
        for (k, side) in outline.sides.iter().enumerate() {
            let ends = [outline.corners[k], outline.corners[(k + 1) % n]];
            let points = || ends.iter().chain(&outline.replaced[k]);
            // The chords are inside of the arc by no more than this.
            let margin = if *side == Side::Line {
                0.0
            } else {
                OFF_CHORD.max(slack)
            };
            let low = [0, 1].map(|a| points().map(|p| p[a]).fold(f64::MAX, f64::min) - margin);
            let high = [0, 1].map(|a| points().map(|p| p[a]).fold(f64::MIN, f64::max) + margin);
            sides.push(Placed {
                of: (i, k),
                ends,
                side: *side,
                is_fitted: !outline.replaced[k].is_empty(),
                low,
                high,
            });
        }
    }
    sides.sort_by(|a, b| a.low[0].total_cmp(&b.low[0]));
    let mut found: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (i, a) in sides.iter().enumerate() {
        for b in sides[i + 1..].iter().take_while(|b| b.low[0] <= a.high[0]) {
            let is_near = b.low[1] <= a.high[1] && a.low[1] <= b.high[1];
            if !is_near || !(a.is_fitted || b.is_fitted) || !crosses(a, b) {
                continue;
            }
            for one in [a, b].into_iter().filter(|one| one.is_fitted) {
                found.entry(one.of.0).or_default().insert(one.of.1);
            }
        }
    }
    found
}

/// Whether two corners are one.
fn is_same(a: Xy, b: Xy) -> bool {
    distance(a, b) < SAME_CORNER
}

/// Whether two lines meet elsewhere than at an end that they share.
fn lines_cross([a, b]: [Xy; 2], [c, d]: [Xy; 2]) -> bool {
    let shared = [(a, b, c, d), (a, b, d, c), (b, a, c, d), (b, a, d, c)];
    if let Some((_, from, _, to)) = shared.into_iter().find(|(p, _, q, _)| is_same(*p, *q)) {
        let corner = if is_same(from, b) { a } else { b };
        return is_same(from, to) || is_tip(from, corner, to);
    }
    let side = |p: Xy, q: Xy, r: Xy| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let is_through = side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0;
    let ends = [(a, c, d), (b, c, d), (c, a, b), (d, a, b)];
    is_through
        || ends
            .iter()
            .any(|(p, q, r)| off_line(*p, *q, *r) < SAME_CORNER)
}

/// Whether two sides meet elsewhere than at an end that they share.
fn crosses(a: &Placed, b: &Placed) -> bool {
    let (points, radius) = match (a.side, b.side) {
        (Side::Line, Side::Line) => return lines_cross(a.ends, b.ends),
        (Side::Arc { center, radius, .. }, Side::Line) => (on_line(center, radius, b.ends), radius),
        (Side::Line, Side::Arc { center, radius, .. }) => (on_line(center, radius, a.ends), radius),
        (
            Side::Arc { center, radius, .. },
            Side::Arc {
                center: other,
                radius: by,
                ..
            },
        ) => (on_circle(center, radius, other, by), radius.max(by)),
    };
    // Sides that go on into each other are one within rounding for a little way.
    let near = 1e-5 + 2e-3 * radius;
    let is_shared = |p: Xy| {
        let mut shared = a.ends.iter().filter(|end| b.ends.contains(end));
        shared.any(|end| distance(*end, p) < near)
    };
    (points.into_iter().flatten()).any(|p| a.reaches(p) && b.reaches(p) && !is_shared(p))
}

impl Placed {
    /// Whether a point of the line or the circle of this side is on the side.
    fn reaches(&self, p: Xy) -> bool {
        let [from, to] = self.ends;
        match self.side {
            Side::Line => {
                let along = |q: Xy| {
                    (q[0] - from[0]) * (to[0] - from[0]) + (q[1] - from[1]) * (to[1] - from[1])
                };
                (0.0..=along(to)).contains(&along(p))
            }
            Side::Arc {
                center, is_left, ..
            } => {
                let angle = |q: Xy| (q[1] - center[1]).atan2(q[0] - center[0]);
                let turn = |q: Xy| {
                    let turn = angle(q) - angle(from);
                    let turn = if is_left { turn } else { -turn };
                    turn.rem_euclid(std::f64::consts::TAU)
                };
                distance(from, to) == 0.0 || turn(p) <= turn(to)
            }
        }
    }
}

/// Where a line meets a circle.
fn on_line(center: Xy, radius: f64, [a, b]: [Xy; 2]) -> [Option<Xy>; 2] {
    let length = distance(a, b);
    let u = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
    let along = (center[0] - a[0]) * u[0] + (center[1] - a[1]) * u[1];
    let foot = [a[0] + u[0] * along, a[1] + u[1] * along];
    let half = radius * radius - distance(foot, center).powi(2);
    [-1.0, 1.0]
        .map(|sign: f64| (half >= 0.0).then(|| [0, 1].map(|k| foot[k] + sign * half.sqrt() * u[k])))
}

/// Where two circles meet. Two arcs on one circle do not cross.
fn on_circle(a: Xy, ra: f64, b: Xy, rb: f64) -> [Option<Xy>; 2] {
    let apart = distance(a, b);
    if apart < 1e-9 {
        return [None; 2];
    }
    let u = [(b[0] - a[0]) / apart, (b[1] - a[1]) / apart];
    let along = (apart * apart + ra * ra - rb * rb) / (2.0 * apart);
    let half = ra * ra - along * along;
    [-1.0, 1.0].map(|sign: f64| {
        (half >= 0.0).then(|| {
            let off = sign * half.sqrt();
            [
                a[0] + u[0] * along - u[1] * off,
                a[1] + u[1] * along + u[0] * off,
            ]
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh;

    fn arcs(outline: &Outline) -> Vec<(Xy, f64, bool)> {
        let arc = |s: &Side| match *s {
            Side::Arc {
                center,
                radius,
                is_left,
            } => Some((center, radius, is_left)),
            Side::Line => None,
        };
        outline.sides.iter().filter_map(arc).collect()
    }

    /// PV-EXPORT-2.4
    #[test]
    fn a_circle_is_one_arc_whichever_way_it_runs() {
        let mut ring = mesh::circle([3.0, -4.0], 1.6, 60);
        let fitted = fit(&ring, 0.0).expect("a circle");
        assert_eq!(fitted.corners.len(), 1);
        assert_eq!(arcs(&fitted), [([3.0, -4.0], 1.6, true)]);
        ring.reverse();
        assert_eq!(
            arcs(&fit(&ring, 0.0).expect("a circle")),
            [([3.0, -4.0], 1.6, false)]
        );
    }

    /// PV-EXPORT-2.4
    #[test]
    fn a_slot_has_two_arcs_and_two_lines_wherever_its_list_starts() {
        let ring = mesh::stadium([0.0, 0.0], [5.0, 0.0], 2.0, 30);
        for start in 0..ring.len() {
            let mut ring = ring.clone();
            ring.rotate_left(start);
            let fitted = fit(&ring, 0.0).expect("a slot");
            assert_eq!(fitted.sides.len(), 4, "from {start}: {fitted:?}");
            let mut found = arcs(&fitted);
            found.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
            assert_eq!(found, [([0.0, 0.0], 1.0, true), ([5.0, 0.0], 1.0, true)]);
        }
    }

    /// PV-EXPORT-2.4
    #[test]
    fn a_polygon_keeps_its_corners() {
        for sides in [6, 8, 12] {
            let fitted = fit(&mesh::circle([0.0; 2], 1.0, sides), 0.0).expect("a polygon");
            assert_eq!(fitted.sides, vec![Side::Line; sides]);
        }
        // A corner on a straight side is none.
        let ring = [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]];
        assert_eq!(fit(&ring, 0.0).expect("a rectangle").corners.len(), 4);
        assert_eq!(fit(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], 0.0), None);
    }

    /// PV-EXPORT-2.6
    #[test]
    fn an_arc_that_a_side_passes_close_by_keeps_its_chords() {
        let round = mesh::circle([0.0; 2], 1.0, 90);
        // The chords are 0.6 um inside of the arc in their middle.
        let near = (std::f64::consts::PI / 90.0).cos() + 2e-4;
        let turned = |x: f64, y: f64| {
            let (sin, cos) = (std::f64::consts::PI / 90.0).sin_cos();
            [x * cos - y * sin, x * sin + y * cos]
        };
        let ring = |x: f64| -> Vec<Xy> {
            let frame = [
                turned(-3.0, -3.0),
                turned(x, -3.0),
                turned(x, 3.0),
                turned(-3.0, 3.0),
            ];
            frame.to_vec()
        };
        let mut hole = round;
        hole.reverse();
        let far = fit_all(&[ring(1.1), hole.clone()], 0.0);
        assert_eq!(far[1].sides.len(), 1);
        let close = fit_all(&[ring(near), hole], 0.0);
        assert_eq!(close[1].sides, vec![Side::Line; 90]);
    }

    /// PV-EXPORT-2.6
    #[test]
    fn a_point_without_width_is_cut_off() {
        let ring = [
            [0.0, 0.0],
            [4.0, 0.0],
            [4.0, 1.0],
            [9.0, 1.0005],
            [4.0, 1.001],
            [4.0, 2.0],
            [0.0, 2.0],
        ];
        let corners = fit(&ring, 0.0).expect("a rectangle").corners;
        assert!(corners.iter().all(|p| p[0] <= 4.0), "{corners:?}");
        // A wide one loses its end.
        let ring = [[0.0, 0.0], [10.0, 0.0], [0.0, 0.1]];
        let corners = fit(&ring, 0.0).expect("a wedge").corners;
        assert_eq!(corners.len(), 4);
        assert!(corners.iter().all(|p| p[0] < 9.9), "{corners:?}");
    }

    /// A square with a wave of `height` along its upper side.
    fn wavy(height: f64) -> Vec<Xy> {
        let wave = (1..40).map(|i| {
            let x = f64::from(40 - i) / 10.0;
            [x, 4.0 + if i % 2 == 0 { height } else { -height }]
        });
        let mut ring = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0]];
        ring.extend(wave);
        ring.push([0.0, 4.0]);
        ring
    }

    /// PV-EXPORT-2.7
    #[test]
    fn lines_within_the_slack_are_one_whichever_way_they_run() {
        let ring = wavy(0.004);
        assert_eq!(fit(&ring, 0.0).expect("an area").sides.len(), 43);
        for start in 0..ring.len() {
            let mut ring = ring.clone();
            ring.rotate_left(start);
            assert_eq!(fit(&ring, 0.01).expect("an area").sides.len(), 4);
            ring.reverse();
            assert_eq!(fit(&ring, 0.01).expect("an area").sides.len(), 4);
        }
        assert_eq!(fit(&wavy(0.04), 0.01).expect("an area").sides.len(), 43);
    }

    /// PV-EXPORT-2.7
    #[test]
    fn a_joined_line_that_would_meet_another_outline_keeps_its_corners() {
        let hole = |top: f64| vec![[1.97, 1.0], [1.97, top], [2.03, top], [2.03, 1.0]];
        // One line stands for a bay of 0.008 mm, and the hole reaches into the bay.
        let mut ring = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0]];
        ring.extend([
            [2.1, 4.0],
            [2.05, 4.008],
            [1.95, 4.008],
            [1.9, 4.0],
            [0.0, 4.0],
        ]);
        let far = fit_all(&[ring.clone(), hole(3.9)], 0.01);
        assert_eq!(far[0].sides.len(), 6);
        let close = fit_all(&[ring, hole(4.004)], 0.01);
        assert_eq!(close[0].sides.len(), 8);
        assert_eq!(close[1].sides.len(), 4);
    }

    /// PV-EXPORT-2.7
    #[test]
    fn a_coarse_circle_is_an_arc_within_the_slack() {
        let ring = mesh::circle([0.0; 2], 0.45, 16);
        assert_eq!(fit(&ring, 0.0).expect("a polygon").sides.len(), 16);
        assert_eq!(arcs(&fit(&ring, 0.01).expect("a circle")).len(), 1);
    }

    /// PV-EXPORT-2.7
    #[test]
    fn a_long_line_does_not_turn_with_the_short_ones_beside_it() {
        let end = [[3.05, 0.002], [3.1, 0.005], [3.15, 0.009]];
        let mut ring = vec![[0.0, 0.0], [3.0, 0.0]];
        ring.extend(end);
        ring.extend([[3.15, 2.0], [0.0, 2.0]]);
        let corners = fit(&ring, 0.01).expect("an area").corners;
        assert!(corners.contains(&[3.0, 0.0]), "{corners:?}");
        assert_eq!(corners.len(), 5);
    }
}
