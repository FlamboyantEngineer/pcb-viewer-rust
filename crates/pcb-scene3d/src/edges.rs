//! Copper plated on the routed edges of a board ([`ecad_model::board::PlatedEdge`]): where a
//! part of a contour lies on the real edge, and the area its plating takes.

use ecad_model::board::{EdgeContour, NetId, PlatedEdge};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::outline::DEFAULT_TOLERANCE;

use crate::Builder;
use crate::analysis::EdgeProblem;
use crate::mesh::{Xy, circle};
use crate::surface::{Region, clipped};

/// Thickness of plated copper where neither the board nor the caller gives one, mm. KiCad
/// takes the same value for the walls of holes.
pub(crate) const DEFAULT_PLATING: f64 = 0.02;

/// Largest distance between two lines that count as the same line, mm. The polygon operations
/// move points by less than a tenth of it on a board of one metre.
pub(crate) const SAME_LINE: f64 = 1e-5;

/// The area of one plated edge, inside the board.
pub(crate) struct Band {
    /// Index in `Board::plated_edges`.
    pub edge: usize,
    pub net: Option<NetId>,
    pub span: LayerSpan,
    pub region: Region,
    /// Thickness of the copper, mm.
    pub thickness: f64,
    /// Whether the board gives no thickness.
    pub is_assumed: bool,
}

/// The part of the segment `a` that `b` runs along, as distances from the start of `a`, and
/// whether `b` runs the other way. `None` when they share no length.
pub(crate) fn shared(a: [Xy; 2], b: [Xy; 2]) -> Option<(f64, f64, bool)> {
    let (dx, dy) = (a[1][0] - a[0][0], a[1][1] - a[0][1]);
    let len = dx.hypot(dy);
    if len <= SAME_LINE {
        return None;
    }
    let (ux, uy) = (dx / len, dy / len);
    let [from, to] = b.map(|p| {
        let (x, y) = (p[0] - a[0][0], p[1] - a[0][1]);
        (x * ux + y * uy, y * ux - x * uy)
    });
    let (lo, hi) = (from.0.min(to.0).max(0.0), from.0.max(to.0).min(len));
    if hi - lo <= SAME_LINE {
        return None;
    }
    let away = |s: f64| from.1 + (to.1 - from.1) * (s - from.0) / (to.0 - from.0);
    (away(lo).abs() <= SAME_LINE && away(hi).abs() <= SAME_LINE).then_some((lo, hi, to.0 < from.0))
}

/// The segments of closed rings.
pub(crate) fn segments(ring: &[Xy]) -> impl Iterator<Item = [Xy; 2]> {
    (ring.iter().zip(ring.iter().cycle().skip(1))).map(|(a, b)| [*a, *b])
}

/// A place on a ring: the segment, the distance along it, and the distance to the ring.
#[derive(Clone, Copy)]
struct Place {
    segment: usize,
    along: f64,
    point: Xy,
    away: f64,
}

fn place_on(p: Xy, segment: usize, [a, b]: [Xy; 2]) -> Place {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    let along = if len > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, len)
    } else {
        0.0
    };
    let t = if len > 0.0 { along / len } else { 0.0 };
    let point = [a[0] + dx * t, a[1] + dy * t];
    Place {
        segment,
        along,
        point,
        away: (p[0] - point[0]).hypot(p[1] - point[1]),
    }
}

/// The place of `p` on a ring. Two places far apart that are both within `tolerance` make it
/// ambiguous: the contour passes the point twice.
fn locate(ring: &[Xy], p: Xy, tolerance: f64) -> Result<Place, EdgeProblem> {
    let places = || (segments(ring).enumerate()).map(|(i, s)| place_on(p, i, s));
    let near = places()
        .min_by(|a, b| a.away.total_cmp(&b.away))
        .ok_or(EdgeProblem::NoContour)?;
    if near.away > tolerance {
        return Err(EdgeProblem::OffContour {
            distance: near.away,
        });
    }
    // Neighbours of the nearest place are within reach too. They follow it without a gap.
    let mut reached: Vec<usize> = (places().filter(|q| q.away <= tolerance))
        .map(|q| q.segment)
        .collect();
    reached.sort_unstable();
    let breaks = reached
        .array_windows::<2>()
        .filter(|[a, b]| b - a > 1)
        .count();
    let wraps = reached.first() == Some(&0) && reached.last() == Some(&(ring.len() - 1));
    if breaks > usize::from(wraps) {
        return Err(EdgeProblem::Ambiguous);
    }
    Ok(near)
}

/// The part of a ring from one point to another, in its direction.
fn part_of(ring: &[Xy], ends: [Xy; 2], tolerance: f64) -> Result<Vec<Xy>, EdgeProblem> {
    let [from, to] = [
        locate(ring, ends[0], tolerance)?,
        locate(ring, ends[1], tolerance)?,
    ];
    if (from.point[0] - to.point[0]).hypot(from.point[1] - to.point[1]) <= tolerance {
        return Err(EdgeProblem::Empty);
    }
    let n = ring.len();
    let ahead = from.segment == to.segment && to.along > from.along;
    let steps = if ahead {
        0
    } else {
        // Behind the start on the same segment, the way leads once around.
        match (to.segment + n - from.segment) % n {
            0 => n,
            steps => steps,
        }
    };
    let mut path = vec![from.point];
    path.extend((1..=steps).map(|k| ring[(from.segment + k) % n]));
    path.push(to.point);
    path.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) <= SAME_LINE);
    Ok(path)
}

/// The runs of `path` along the edge of `area`, and how much of its length they leave out.
fn on_edge(path: &[Xy], area: &Region) -> (Vec<Vec<Xy>>, f64) {
    let mut runs: Vec<Vec<Xy>> = Vec::new();
    let mut hidden = 0.0;
    for &[a, b] in path.array_windows::<2>() {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let mut found: Vec<(f64, f64)> = area
            .iter()
            .flatten()
            .flat_map(|ring| segments(ring))
            .filter_map(|s| shared([a, b], s).map(|(lo, hi, _)| (lo, hi)))
            .collect();
        found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let at = |s: f64| {
            let t = s / len;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        };
        let mut reached = 0.0;
        for (lo, hi) in found {
            if hi <= reached + SAME_LINE {
                continue;
            }
            hidden += (lo - reached).max(0.0);
            let (start, end) = (at(lo.max(reached)), at(hi));
            match runs.last_mut() {
                Some(run)
                    if run.last().is_some_and(|p| {
                        (p[0] - start[0]).hypot(p[1] - start[1]) <= 2.0 * SAME_LINE
                    }) =>
                {
                    run.push(end);
                }
                _ => runs.push(vec![start, end]),
            }
            reached = hi;
        }
        hidden += (len - reached).max(0.0);
    }
    (runs, hidden)
}

/// Everything within `t` of a path, on both sides of it, with straight ends.
fn along(path: &[Xy], t: f64) -> Region {
    let is_closed = path.len() > 2
        && path
            .first()
            .zip(path.last())
            .is_some_and(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]) <= 2.0 * SAME_LINE);
    let normals: Vec<Xy> = path
        .array_windows::<2>()
        .map(|[a, b]| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy);
            [-dy / len, dx / len]
        })
        .collect();
    let count = normals.len();
    let mut out = Region::new();
    // The offset at the corner after segment `i`, for a turn that is not sharp.
    let corner = |i: usize| -> Option<Xy> {
        let next = if i + 1 < count {
            i + 1
        } else if is_closed {
            0
        } else {
            return None;
        };
        let (m, n) = (normals[i], normals[next]);
        let cos = m[0] * n[0] + m[1] * n[1];
        (cos > 0.5).then(|| [(m[0] + n[0]) / (1.0 + cos), (m[1] + n[1]) / (1.0 + cos)])
    };
    for (i, [a, b]) in path.array_windows::<2>().enumerate() {
        let before = if i > 0 {
            corner(i - 1)
        } else if is_closed {
            corner(count - 1)
        } else {
            None
        };
        let after = corner(i);
        let own = normals[i];
        let (m, n) = (before.unwrap_or(own), after.unwrap_or(own));
        out.push(vec![vec![
            [a[0] - m[0] * t, a[1] - m[1] * t],
            [b[0] - n[0] * t, b[1] - n[1] * t],
            [b[0] + n[0] * t, b[1] + n[1] * t],
            [a[0] + m[0] * t, a[1] + m[1] * t],
        ]]);
        // At a sharp corner the two strips leave a wedge open on the outer side.
        if after.is_none() && (i + 1 < count || is_closed) {
            out.push(vec![circle(*b, t, 24)]);
        }
    }
    out
}

impl Builder<'_> {
    /// The plated edges of the board, `area` being all of it, and what is wrong with them.
    pub(crate) fn bands(&self, area: &Region) -> (Vec<Band>, Vec<(usize, EdgeProblem)>) {
        let mut bands = Vec::new();
        let mut problems = Vec::new();
        for (edge, plated) in self.board.plated_edges.iter().enumerate() {
            if !self.on_net(plated.net) {
                continue;
            }
            match self.band(edge, plated, area) {
                Ok((band, hidden)) => {
                    if hidden > self.tol_nm / 1e6 {
                        problems.push((edge, EdgeProblem::NotOnEdge { length: hidden }));
                    }
                    if !band.region.is_empty() {
                        bands.push(band);
                    }
                }
                Err(problem) => problems.push((edge, problem)),
            }
        }
        (bands, problems)
    }

    fn band(
        &self,
        edge: usize,
        plated: &PlatedEdge,
        area: &Region,
    ) -> Result<(Band, f64), EdgeProblem> {
        let contour = match plated.contour {
            EdgeContour::Outline(i) => self.board.outlines.get(i),
            EdgeContour::Cutout(i) => self.board.cutouts.get(i),
        };
        let ring = contour.map(|c| self.ring(c)).unwrap_or_default();
        if ring.len() < 3 {
            return Err(EdgeProblem::NoContour);
        }
        let layers = self.board.copper_layers();
        let LayerSpan { from, to } = plated.span;
        let is_through =
            [from, to].contains(&Layer::TOP_COPPER) && [from, to].contains(&Layer::BOTTOM_COPPER);
        if !is_through && (from == to || !layers.contains(&from) || !layers.contains(&to)) {
            return Err(EdgeProblem::Span);
        }
        let path = match plated.part {
            None => ring.iter().chain(ring.first()).copied().collect(),
            Some(ends) => {
                let tolerance = (DEFAULT_TOLERANCE as f64 + self.tol_nm) / 1e6;
                part_of(&ring, ends.map(|p| self.xy(p)), tolerance)?
            }
        };
        let given = (plated.thickness.or(self.board.plating.edge)).filter(|t| *t > 0);
        let thickness = given.map_or(self.plating.edge, |t| t as f64 / 1e6);
        let (runs, hidden) = on_edge(&path, area);
        let strips = runs.iter().flat_map(|run| along(run, thickness)).collect();
        let band = Band {
            edge,
            net: plated.net,
            span: plated.span,
            region: clipped(strips, area, &Region::new()),
            thickness,
            is_assumed: given.is_none(),
        };
        Ok((band, hidden))
    }
}
