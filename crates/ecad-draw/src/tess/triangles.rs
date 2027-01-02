//! Triangles of an area that is one outline with holes, however many it has.

use ecad_model::plane2d::{Xy, bounds, ring_contains};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

/// Most holes triangulated in one piece. Earcut joins each hole to the outline built so far,
/// so one face costs about holes × vertices: a solder mask with 20,000 openings took seconds.
/// A face with more holes is cut in two, recursively, before triangulation.
const MAX_HOLES: usize = 512;
/// Deepest such cut, a bound for degenerate input: 2^24 pieces is far past any board.
const MAX_SPLITS: usize = 24;

/// Gives the corners of a shape, its outline and then its holes, with the triangles between them: three indices
/// into those corners each, wound either way. A shape with many holes comes in several parts, as `visit` is called
/// with each, and has more corners where it was divided. The rings are finite and do not cross.
pub fn triangulated(rings: &[Vec<Xy>], visit: &mut dyn FnMut(&[Xy], &[u32])) {
    triangulated_to(rings, 0, visit);
}

fn triangulated_to(rings: &[Vec<Xy>], depth: usize, visit: &mut dyn FnMut(&[Xy], &[u32])) {
    if rings.first().is_none_or(|ring| ring.len() < 3) {
        return;
    }
    // Most pads and tracks have no holes. Their outline is already contiguous.
    if let [outline] = rings {
        face(outline, &[], visit);
        return;
    }
    let rings: Vec<&Vec<Xy>> = rings.iter().filter(|r| r.len() >= 3).collect();
    if rings.len() > MAX_HOLES + 1
        && depth < MAX_SPLITS
        && let Some(pieces) = split(&rings)
    {
        for piece in pieces {
            triangulated_to(&piece, depth + 1, visit);
        }
        return;
    }
    let mut data = Vec::with_capacity(rings.iter().map(|r| r.len()).sum());
    let mut holes = Vec::with_capacity(rings.len() - 1);
    for (i, r) in rings.iter().enumerate() {
        if i > 0 {
            holes.push(data.len() as u32);
        }
        data.extend_from_slice(r);
    }
    face(&data, &holes, visit);
}

fn face(data: &[Xy], holes: &[u32], visit: &mut dyn FnMut(&[Xy], &[u32])) {
    if data.len() == 3 {
        visit(data, &[0, 1, 2]);
        return;
    }
    let mut tris = Vec::new();
    earcut::Earcut::new().earcut_slice(data, holes, &mut tris);
    visit(data, &tris);
}

/// The face `rings` (outline first) cut in two across the longer side of its outline, at the
/// median hole, so that each part has about half the holes. Only the outline and the holes
/// the cut crosses go through the boolean intersection; every other hole is handed to the
/// part that contains it, so a cut costs about linear time. `None` for an outline with no
/// extent or non-finite coordinates.
fn split(rings: &[&Vec<Xy>]) -> Option<Vec<Vec<Vec<Xy>>>> {
    let [lo, hi] = bounds(rings[0].iter().copied());
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    if !(size[0].is_finite() && size[1].is_finite()) || size[0].max(size[1]) <= 0.0 {
        return None;
    }
    let axis = usize::from(size[1] > size[0]);
    let extent = |r: &Vec<Xy>| {
        let [lo, hi] = bounds(r.iter().copied());
        (lo[axis], hi[axis])
    };
    let holes: Vec<(&Vec<Xy>, (f64, f64))> = rings[1..].iter().map(|r| (*r, extent(r))).collect();
    let mut at: Vec<f64> = holes
        .iter()
        .map(|(_, (a, b))| f64::midpoint(*a, *b))
        .collect();
    let middle = at.len() / 2;
    let (_, &mut cut, _) = at.select_nth_unstable_by(middle, f64::total_cmp);
    // Keep the cut strictly inside, so that both parts hold part of the face.
    let cut = if cut > lo[axis] && cut < hi[axis] {
        cut
    } else {
        f64::midpoint(lo[axis], hi[axis])
    };
    // Reach past the outline so that no rectangle edge runs along it.
    let margin = size[0].max(size[1]);
    let rect = |a: f64, b: f64| {
        let (x0, x1, y0, y1) = if axis == 0 {
            (a, b, lo[1] - margin, hi[1] + margin)
        } else {
            (lo[0] - margin, hi[0] + margin, a, b)
        };
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    };
    let mut boundary: Vec<Vec<Xy>> = vec![rings[0].clone()];
    let mut sides: [Vec<&Vec<Xy>>; 2] = [Vec::new(), Vec::new()];
    for (ring, (a, b)) in &holes {
        // A hole that touches the cut goes through the intersection too: earcut does not
        // take a hole that touches the outline.
        if *b < cut {
            sides[0].push(ring);
        } else if *a > cut {
            sides[1].push(ring);
        } else {
            boundary.push((*ring).clone());
        }
    }
    let mut out = Vec::new();
    for (half, inside) in [rect(lo[axis] - margin, cut), rect(cut, hi[axis] + margin)]
        .into_iter()
        .zip(sides)
    {
        let mut pieces = boundary.overlay(&half, OverlayRule::Intersect, FillRule::EvenOdd);
        if let [piece] = &mut pieces[..] {
            piece.extend(inside.into_iter().cloned());
        } else if !pieces.is_empty() {
            for hole in inside {
                // A vertex off the cut lies strictly inside one part.
                let Some(p) = hole
                    .iter()
                    .max_by(|p, q| (p[axis] - cut).abs().total_cmp(&(q[axis] - cut).abs()))
                else {
                    continue;
                };
                if let Some(piece) = pieces.iter_mut().find(|s| ring_contains(&s[0], *p)) {
                    piece.push(hole.clone());
                }
            }
        }
        out.extend(pieces);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::plane2d::ring_area;

    /// PV-DRAW-5.6
    #[test]
    fn a_face_with_many_holes_is_divided_and_covers_the_same() {
        const CORNERS: usize = 8;
        let at = |i: usize| [i % 50, i / 50].map(|v| v as f64 * 2.0 + 1.0);
        let hole = |i: usize| -> Vec<Xy> {
            let corner = |k: usize| {
                let (s, c) = (k as f64 / CORNERS as f64 * std::f64::consts::TAU).sin_cos();
                [at(i)[0] + 0.5 * c, at(i)[1] + 0.5 * s]
            };
            (0..CORNERS).map(corner).collect()
        };
        let mut rings = vec![vec![[0.0, 0.0], [100.0, 0.0], [100.0, 80.0], [0.0, 80.0]]];
        rings.extend((0..2000).map(hole));
        let (mut parts, mut area) = (0, 0.0);
        triangulated(&rings, &mut |corners, triangles| {
            parts += 1;
            let triangles = triangles.as_chunks::<3>().0;
            // One outline with holes has two triangles more than corners for each hole, less two.
            let holes = (triangles.len() + 2 - corners.len()) / 2;
            assert!(holes <= MAX_HOLES, "{holes}");
            for t in triangles {
                let t = t.map(|i| corners[i as usize]);
                area += ring_area(&t).abs();
                let middle = [0, 1].map(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0);
                let cell = middle.map(|v| (v / 2.0) as usize);
                assert!(!ring_contains(&rings[1 + cell[1] * 50 + cell[0]], middle));
            }
        });
        assert!(parts >= 4, "{parts}");
        let holes: f64 = rings[1..].iter().map(|r| ring_area(r).abs()).sum();
        let want = 8000.0 - holes;
        assert!((area - want).abs() < 1e-3, "{area} {want}");
    }
}
