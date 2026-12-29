//! Straight edges, circles and arcs in the lines around faces.

use std::collections::BTreeMap;

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};

use super::Shape;

/// Below this angle, in degrees, a line runs straight on: far less than the chords of any circle.
pub(super) const STRAIGHT: f64 = 0.2;
/// The sharpest turn between two chords of a circle. One of eight sides turns by 45 degrees.
pub(super) const ROUND: f64 = 46.0;
/// Above this turn a polygon may just as well be meant.
pub(super) const CLEAR: f64 = 30.0;
/// The fewest chords that tell an arc from a few corners.
pub(super) const CHORDS: usize = 4;
/// How far a corner may be beside a straight line or a plane, in millimetres.
pub(super) const FLAT: f64 = 2e-3;
/// From this many short pieces in a row on they are taken for a curve of another kind.
pub(super) const PIECES: usize = 6;

/// How far corners may be beside a circle.
pub(super) fn off_round(radius: f64) -> f64 {
    FLAT + 1e-3 * radius
}

/// The angle between two directions, degrees.
pub(super) fn angle(a: V3, b: V3) -> f64 {
    length(cross(a, b)).atan2(dot(a, b)).to_degrees()
}

/// A direction without what single precision leaves beside an axis.
pub(super) fn tidy(v: V3) -> Option<V3> {
    let v = unit(v)?;
    unit(v.map(|c| if c.abs() < 2e-5 { 0.0 } else { c }))
}

/// One of the two directions of a line, the same for a line and its reverse: the one whose largest
/// coordinate is positive.
pub(super) fn canonical(v: V3) -> V3 {
    let largest = (0..3).fold(0, |m, i| if v[i].abs() > v[m].abs() + 1e-9 { i } else { m });
    if v[largest] < 0.0 { scaled(v, -1.0) } else { v }
}

/// Two directions square to `axis` and to each other.
pub(super) fn across(axis: V3) -> Option<(V3, V3)> {
    let least = (0..3).fold(0, |m, i| if axis[i].abs() < axis[m].abs() { i } else { m });
    let mut other = [0.0; 3];
    other[least] = 1.0;
    let u = unit(cross(axis, other))?;
    Some((u, cross(axis, u)))
}

/// The circle nearest to points of a plane, by least squares: its middle and radius.
pub(super) fn fit_circle(points: &[[f64; 2]]) -> Option<([f64; 2], f64)> {
    let n = points.len() as f64;
    let mean = [0, 1].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let (mut uu, mut uv, mut vv, mut ur, mut vr, mut rr) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for p in points {
        let (u, v) = (p[0] - mean[0], p[1] - mean[1]);
        let r = u * u + v * v;
        uu += u * u;
        uv += u * v;
        vv += v * v;
        ur += u * r;
        vr += v * r;
        rr += r;
    }
    let det = uu * vv - uv * uv;
    if points.len() < 3 || det <= 1e-12 * (uu + vv) * (uu + vv) {
        return None;
    }
    let a = (ur * vv - vr * uv) / (2.0 * det);
    let b = (vr * uu - ur * uv) / (2.0 * det);
    let radius = (a * a + b * b + rr / n).sqrt();
    let found = radius.is_finite() && radius < 1e5;
    found.then_some(([a + mean[0], b + mean[1]], radius))
}

/// The circle that all the points lie on, as its middle, axis and radius.
fn circle_of(points: &[V3]) -> Option<(V3, V3, f64)> {
    let first = *points.first()?;
    let turned = points.windows(2).fold([0.0; 3], |sum, pair| {
        add(sum, cross(sub(pair[0], first), sub(pair[1], first)))
    });
    let axis = tidy(turned)?;
    let (u, v) = across(axis)?;
    let flat: Vec<[f64; 2]> = (points.iter())
        .map(|p| sub(*p, first))
        .map(|p| [dot(p, u), dot(p, v)])
        .collect();
    let ([a, b], radius) = fit_circle(&flat)?;
    let slack = off_round(radius);
    let fits = (points.iter().zip(&flat)).all(|(p, [x, y])| {
        let beside = (x - a).hypot(y - b) - radius;
        beside.abs() <= slack && dot(sub(*p, first), axis).abs() <= slack
    });
    let center = add(first, add(scaled(u, a), scaled(v, b)));
    fits.then_some((center, axis, radius))
}

/// A piece of the line between two faces.
#[derive(Debug, Clone)]
pub struct Edge {
    pub shape: Shape,
    /// The corners along it. A closed one ends where it begins.
    pub points: Vec<V3>,
    /// The faces on its sides, the same one twice at a rim without a second.
    pub faces: [u32; 2],
}

/// Joins corner to corner lines into chains, which end where more or fewer than two meet.
fn chains(lines: &[[u32; 2]]) -> Vec<Vec<u32>> {
    let mut at: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        for corner in line {
            at.entry(*corner).or_default().push(i);
        }
    }
    let mut used = vec![false; lines.len()];
    let mut out = Vec::new();
    let mut walk = |start: u32, first: usize| {
        let mut chain = vec![start];
        let (mut corner, mut line) = (start, first);
        while !used[line] {
            used[line] = true;
            let [a, b] = lines[line];
            corner = if a == corner { b } else { a };
            chain.push(corner);
            let Some([one, two]) = at.get(&corner).map(Vec::as_slice) else {
                break;
            };
            line = if *one == line { *two } else { *one };
        }
        if chain.len() > 1 {
            out.push(chain);
        }
    };
    // Those with ends first; what is left runs round.
    for (corner, meeting) in &at {
        if meeting.len() != 2 {
            for line in meeting {
                walk(*corner, *line);
            }
        }
    }
    for (i, line) in lines.iter().enumerate() {
        walk(line[0], i);
    }
    out
}

/// Leaves out the corners at which the line runs straight on.
fn knots(points: &[V3]) -> Vec<V3> {
    let mut out: Vec<V3> = Vec::new();
    for (i, p) in points.iter().enumerate() {
        if let [.., before, last] = out.as_slice()
            && angle(sub(*last, *before), sub(*p, *last)) < STRAIGHT
        {
            out.pop();
        }
        if i == 0 || out.last().is_none_or(|q| length(sub(*p, *q)) > 1e-9) {
            out.push(*p);
        }
    }
    out
}

/// A straight edge that runs the way of [`canonical`], whichever end comes first.
pub(super) fn straight(from: V3, to: V3) -> Shape {
    let along = sub(to, from);
    if dot(canonical(along), along) < 0.0 {
        Shape::Line { from: to, to: from }
    } else {
        Shape::Line { from, to }
    }
}

fn line(points: &[V3]) -> Shape {
    match points {
        [from, .., to] => straight(*from, *to),
        _ => Shape::Freeform,
    }
}

/// The turn at each inner corner.
fn turns(points: &[V3]) -> Vec<f64> {
    (points.windows(3))
        .map(|p| angle(sub(p[1], p[0]), sub(p[2], p[1])))
        .collect()
}

/// Cuts one chain into straight pieces, arcs and what is neither.
fn pieces(mut points: Vec<V3>, round_beside: bool) -> Vec<(Shape, Vec<V3>)> {
    let rounded = |points: &[V3], turns: &[f64]| {
        let sharpest = turns.iter().copied().fold(0.0, f64::max);
        if turns.len() + 1 < CHORDS || sharpest > ROUND {
            return None;
        }
        let (center, axis, radius) = circle_of(points)?;
        Some(if sharpest > CLEAR && !round_beside {
            Shape::Ambiguous
        } else {
            Shape::Circle {
                center,
                axis: canonical(axis),
                radius,
            }
        })
    };
    let is_closed = points.len() > 3 && points.first() == points.last();
    if is_closed {
        points.pop();
        // Begin at the sharpest corner, so that no straight piece or arc is cut in two.
        let n = points.len();
        let turn = |i: usize| {
            let [before, here, after] = [points[(i + n - 1) % n], points[i], points[(i + 1) % n]];
            angle(sub(here, before), sub(after, here))
        };
        let sharpest = (0..n).fold(0, |m, i| if turn(i) > turn(m) + 1e-6 { i } else { m });
        points.rotate_left(sharpest);
        points.push(points[0]);
    }
    let points = knots(&points);
    let turns = turns(&points);
    if is_closed && points.len() > 2 {
        let n = points.len();
        let seam = angle(sub(points[n - 1], points[n - 2]), sub(points[1], points[0]));
        let mut all = turns.clone();
        all.push(seam);
        if let Some(circle) = rounded(&points, &all) {
            return vec![(circle, points)];
        }
    }
    let mut out: Vec<(Shape, Vec<V3>)> = Vec::new();
    // The straight pieces since the last arc or corner.
    let mut short: Vec<V3> = Vec::new();
    let flush = |short: &mut Vec<V3>, out: &mut Vec<(Shape, Vec<V3>)>| {
        if short.len() > PIECES {
            out.push((Shape::Freeform, std::mem::take(short)));
        } else {
            out.extend(short.windows(2).map(|p| (line(p), p.to_vec())));
            short.clear();
        }
    };
    let mut i = 0;
    while i + 1 < points.len() {
        let arc = |end: usize| rounded(points.get(i..=end)?, turns.get(i..end - 1)?);
        let mut end = i + CHORDS;
        if let Some(mut shape) = arc(end) {
            while let Some(longer) = arc(end + 1) {
                shape = longer;
                end += 1;
            }
            flush(&mut short, &mut out);
            out.push((shape, points[i..=end].to_vec()));
            i = end;
            continue;
        }
        if i > 0 && turns[i - 1] > CLEAR {
            flush(&mut short, &mut out);
        }
        if short.is_empty() {
            short.push(points[i]);
        }
        short.push(points[i + 1]);
        i += 1;
    }
    flush(&mut short, &mut out);
    out
}

/// The edges along `lines`, each a pair of corners with the faces on its sides. `is_round` tells
/// whether a face is a cylinder.
pub(super) fn edges(
    corners: &[V3],
    lines: &BTreeMap<[u32; 2], Vec<[u32; 2]>>,
    is_round: impl Fn(u32) -> bool,
) -> Vec<Edge> {
    let mut out = Vec::new();
    for (faces, lines) in lines {
        let round = faces.iter().any(|f| is_round(*f));
        for chain in chains(lines) {
            let points = chain.iter().map(|i| corners[*i as usize]).collect();
            out.extend(
                (pieces(points, round).into_iter()).map(|(shape, points)| Edge {
                    shape,
                    points,
                    faces: *faces,
                }),
            );
        }
    }
    out
}
