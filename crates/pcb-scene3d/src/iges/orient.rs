//! Turns the loops of a face so that the face lies to their left, seen against its normal.
//!
//! The standard asks for that and programs do not all keep to it. The parameters of the points of a loop
//! tell which way it runs around the face, except where a surface closes on itself and either side
//! of the loop could be the face: there the file is believed.

use super::curve::Curve;
use super::entities::Face;
use super::surface::{Finder, Surface, Uv};

/// How a loop runs through the parameters of its surface.
struct Course {
    /// What it goes around, to the left when positive.
    area: f64,
    /// How often it goes around each direction of the surface.
    turns: [f64; 2],
    /// Its mean second parameter.
    height: f64,
    /// Whether a step was so wide that it could have gone the other way around.
    is_open: bool,
}

/// Puts the outer loop of a face first and turns all of them the right way.
pub(super) fn orient(face: &mut Face) {
    let surface = &face.surface.surface;
    let finder = Finder::new(surface);
    let mut all: Vec<(Course, Vec<Curve>)> = (face.loops.drain(..))
        .map(|curves| (course(&finder, surface, &curves), curves))
        .collect();
    let is_around = |c: &Course| c.turns[0].abs() > 0.5 || c.turns[1].abs() > 0.5;
    let around = all.iter().filter(|(c, _)| is_around(c)).count();
    if around == 0 {
        all.sort_by(|a, b| b.0.area.abs().total_cmp(&a.0.area.abs()));
    } else {
        // Loops around the surface first, from below.
        all.sort_by(|(a, _), (b, _)| {
            (is_around(b).cmp(&is_around(a))).then(a.height.total_cmp(&b.height))
        });
    }
    let is_opposed = face.surface.is_opposed;
    let has_tip = matches!(surface, Surface::Cone { .. });
    let is_band = around == 2
        && all[..2].iter().all(|(c, _)| c.turns[0].abs() > 0.5)
        && !matches!(surface, Surface::Torus { .. });
    for (i, (course, curves)) in all.iter_mut().enumerate() {
        let is_wrong = if i < around {
            if is_band {
                (course.turns[0] > 0.0) != (i == 0)
            } else if around == 1 && has_tip {
                // The tip is below.
                course.turns[0] > 0.0
            } else {
                is_opposed
            }
        } else if course.is_open || course.area == 0.0 {
            is_opposed
        } else {
            (course.area > 0.0) != (i == 0)
        };
        if is_wrong {
            *curves = curves.iter().rev().map(Curve::reversed).collect();
        }
    }
    face.loops = all.into_iter().map(|(_, curves)| curves).collect();
}

fn course(finder: &Finder, surface: &Surface, curves: &[Curve]) -> Course {
    let periods = surface.periods();
    let mut path: Vec<Uv> = Vec::new();
    let mut is_open = false;
    let mut near = None;
    let mut step = |p: [f64; 3], path: &mut Vec<Uv>| {
        let mut uv = finder.find(p, near);
        if surface.is_pole(p, uv) {
            return;
        }
        near = Some(uv);
        if let Some(last) = path.last() {
            for k in 0..2 {
                if let Some(period) = periods[k] {
                    let turns = ((last[k] - uv[k]) / period).round();
                    uv[k] += turns * period;
                    is_open |= (uv[k] - last[k]).abs() > 0.45 * period;
                }
            }
        }
        path.push(uv);
    };
    for curve in curves {
        let steps = curve.steps();
        for t in &steps[..steps.len() - 1] {
            step(curve.at(*t), &mut path);
        }
    }
    if let Some(first) = curves.first() {
        step(first.ends()[0], &mut path);
    }
    let (Some(first), Some(last)) = (path.first().copied(), path.last().copied()) else {
        return Course {
            area: 0.0,
            turns: [0.0; 2],
            height: 0.0,
            is_open: true,
        };
    };
    let twice: f64 = (path.windows(2))
        .map(|w| {
            let [a, b] = [w[0], w[1]].map(|p| [p[0] - first[0], p[1] - first[1]]);
            a[0] * b[1] - a[1] * b[0]
        })
        .sum();
    Course {
        area: twice / 2.0,
        turns: [0, 1].map(|k| periods[k].map_or(0.0, |p| (last[k] - first[k]) / p)),
        height: path.iter().map(|p| p[1]).sum::<f64>() / path.len() as f64,
        is_open,
    }
}
