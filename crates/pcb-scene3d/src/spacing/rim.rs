//! Ways from one height of the board to another: down the wall of a hole or an edge, or through the air
//! beside it. Such a way has a leg to a rim, a run between two places of the rims that also goes from one
//! height to the other, and a leg away from there.

use crate::edges::SAME_LINE;
use crate::mesh::Xy;
use crate::nearest::Soup;

use super::plan::{Field, From, edges, far, flat};

/// Distance between the places of a rim that are tried first, millimetres.
const STEP: f64 = 0.1;
/// Where a place on a rim is moved no further, millimetres.
const FINEST: f64 = 1e-7;
/// What a limit has over a way that is known, millimetres.
const SLACK: f64 = 1e-9;

/// The ring where a face of the board ends.
pub(super) struct Rim {
    ring: Vec<Xy>,
    /// How far each corner is along the ring, and the length of all of it.
    along: Vec<f64>,
    pub edges: Soup,
}

/// A place on one of several rims.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stop {
    pub rim: usize,
    pub along: f64,
    pub at: Xy,
}

impl Rim {
    pub fn new(ring: Vec<Xy>) -> Self {
        let mut along = vec![0.0];
        let mut sum = 0.0;
        for [a, b] in crate::edges::segments(&ring) {
            sum += far(a, b);
            along.push(sum);
        }
        Self {
            edges: edges([&ring]),
            ring,
            along,
        }
    }

    pub fn length(&self) -> f64 {
        self.along.last().copied().unwrap_or(0.0)
    }

    pub fn at(&self, along: f64) -> Xy {
        let s = along.rem_euclid(self.length());
        let next = self.along.partition_point(|&v| v <= s);
        let i = next.clamp(1, self.ring.len()) - 1;
        let (a, b) = (self.ring[i], self.ring[(i + 1) % self.ring.len()]);
        let (from, to) = (self.along[i], self.along[i + 1]);
        let t = if to > from {
            (s - from) / (to - from)
        } else {
            0.0
        };
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }

    /// About the least of a straight way from one of `ends` by the rim to the other, for the order to look in.
    pub fn least_by(&self, ends: [&Soup; 2]) -> f64 {
        let some = self.ring.iter().step_by(4).map(|&p| {
            let to = ends.map(|e| e.nearest_to(flat(p), f64::INFINITY));
            to.iter().flatten().map(|n| n.distance).sum()
        });
        some.fold(f64::INFINITY, f64::min)
    }

    /// The shorter way around between two places, less than 0 against the direction of the ring.
    pub fn between(&self, from: f64, to: f64) -> f64 {
        let whole = self.length();
        let ahead = (to - from).rem_euclid(whole);
        if ahead > whole / 2.0 {
            ahead - whole
        } else {
            ahead
        }
    }

    /// The corners passed on the shorter way, each with the part of the way that is behind it.
    pub fn corners(&self, from: f64, to: f64) -> Vec<(Xy, f64)> {
        let run = self.between(from, to);
        let n = self.ring.len();
        let mut passed: Vec<(Xy, f64)> = (0..n)
            .filter_map(|i| {
                let ahead = (self.along[i] - from).rem_euclid(self.length());
                let done = if run < 0.0 {
                    ahead - self.length()
                } else {
                    ahead
                };
                let part = done / run;
                (part > 0.0 && part < 1.0).then(|| (self.ring[i], part))
            })
            .collect();
        passed.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        passed
    }

    /// Its corners and places between them, and those that are nearest to `others`.
    fn stops(&self, rim: usize, others: &[&Soup]) -> Vec<Stop> {
        let mut places = Vec::new();
        for pair in self.along.array_windows::<2>() {
            let count = ((pair[1] - pair[0]) / STEP).ceil().max(1.0);
            let step = (pair[1] - pair[0]) / count;
            places.extend((0..count as usize).map(|i| pair[0] + step * i as f64));
        }
        for other in others {
            let nearest = crate::nearest::nearest(
                &self.edges,
                &crate::math::IDENTITY,
                other,
                &crate::math::IDENTITY,
            );
            if let Some(n) = nearest {
                let i = n.triangle_a;
                places.push(self.along[i] + far(self.ring[i], [n.a[0], n.a[1]]));
            }
        }
        let stop = |along| Stop {
            rim,
            along,
            at: self.at(along),
        };
        places.into_iter().map(stop).collect()
    }
}

/// Copper at one height, as a way to a rim sees it.
pub(super) struct Level<'a, 'f> {
    /// Its place among the levels of its net.
    pub key: usize,
    pub z: f64,
    /// The side of the board, for copper on a face.
    pub face: Option<usize>,
    pub copper: &'a Soup,
    pub leg: Leg<'a, 'f>,
}

/// How a rim is reached from copper.
pub(super) enum Leg<'a, 'f> {
    /// Straight, whatever is below.
    Air,
    /// Over the face of the board.
    Face(&'a Field<'f>),
    /// Not at all: the copper itself has to show in the wall.
    Wall,
}

impl Level<'_, '_> {
    fn cost(&self, p: Xy, limit: f64) -> Option<f64> {
        match &self.leg {
            Leg::Air => self.least(p, limit),
            Leg::Face(field) => field.reach(p, limit).map(|(cost, _)| cost),
            Leg::Wall => self.copper.is_within(flat(p), SAME_LINE).then_some(0.0),
        }
    }

    /// The least that a way to `p` can cost, also one that comes along a wall.
    fn least(&self, p: Xy, limit: f64) -> Option<f64> {
        self.copper.nearest_to(flat(p), limit).map(|n| n.distance)
    }

    /// The points of the way to `p` over a plane, without `p`.
    pub fn way(&self, p: Xy) -> Vec<Xy> {
        match &self.leg {
            Leg::Air => {
                let nearest = self.copper.nearest_to(flat(p), f64::INFINITY);
                nearest.map(|n| [n.b[0], n.b[1]]).into_iter().collect()
            }
            Leg::Face(field) => {
                let reached = field.reach(p, f64::INFINITY);
                reached.map_or_else(Vec::new, |(_, from): (f64, From)| field.way(from))
            }
            Leg::Wall => Vec::new(),
        }
    }

    /// Whether ways between the two go from one height to another, or along a wall that both show in. Copper
    /// on one face has shorter ones over that face.
    fn is_across(&self, other: &Level<'_, '_>) -> bool {
        self.face.is_none() || self.face != other.face
    }
}

/// A way by the rims.
#[derive(Debug, Clone, Copy)]
pub(super) struct Crossing {
    pub cost: f64,
    /// The levels it joins, by their places in the lists given.
    pub levels: [usize; 2],
    pub stops: [Stop; 2],
}

/// A place that a level reaches, and at what cost.
struct Landing {
    level: usize,
    stop: Stop,
    cost: f64,
}

/// The least height between levels of the two nets.
pub(super) fn drop_of(from: &[Level<'_, '_>], to: &[Level<'_, '_>]) -> f64 {
    let pairs = from.iter().flat_map(|a| to.iter().map(move |b| (a, b)));
    let across = pairs.filter(|(a, b)| a.is_across(b));
    across
        .map(|(a, b)| (a.z - b.z).abs())
        .fold(f64::INFINITY, f64::min)
}

/// The shortest way by some rims, no longer than `limit`. `run` gives the length of the way between two of their
/// places as seen from above, which is no less than the distance.
pub(super) fn crossing<'c, 'f>(
    rims: &[(usize, &Rim)],
    from: &[Level<'c, 'f>],
    to: &[Level<'c, 'f>],
    limit: f64,
    run: &dyn Fn(&Stop, &Stop, f64) -> Option<f64>,
) -> Option<Crossing> {
    let drop = drop_of(from, to);
    let copper: Vec<&Soup> = from.iter().chain(to).map(|l| l.copper).collect();
    let mut stops = Vec::new();
    for &(index, rim) in rims {
        for stop in rim.stops(index, &copper) {
            let least = |levels: &[Level<'c, 'f>]| -> Option<f64> {
                let costs = levels.iter().filter_map(|l| l.least(stop.at, limit));
                costs.reduce(f64::min)
            };
            if let Some((a, b)) = least(from).zip(least(to)) {
                stops.push((stop, [a, b]));
            }
        }
    }
    // The least of a way that comes here from one net and goes on from here to the other.
    let whole = |[a, b]: [f64; 2]| (a + b.hypot(drop)).min(b + a.hypot(drop));
    stops.sort_by(|a, b| whole(a.1).total_cmp(&whole(b.1)));
    let mut landings: [Vec<Landing>; 2] = [Vec::new(), Vec::new()];
    // Ways straight down at one place give a limit early on, and few places have less than that before them.
    let mut limit = limit;
    for (stop, [a, b]) in stops {
        if whole([a, b]) >= limit {
            break;
        }
        let before = landings.each_ref().map(Vec::len);
        for (side, (own, other)) in [(from, b), (to, a)].into_iter().enumerate() {
            let most = limit - other.hypot(drop);
            for (level, own) in own.iter().enumerate() {
                let is_near = own.least(stop.at, most).is_some();
                if let Some(cost) = is_near.then(|| own.cost(stop.at, most)).flatten() {
                    landings[side].push(Landing { level, stop, cost });
                }
            }
        }
        for a in &landings[0][before[0]..] {
            for b in &landings[1][before[1]..] {
                let (from, to) = (&from[a.level], &to[b.level]);
                if from.is_across(to) {
                    // The search below has to find it again, whatever rounding does.
                    limit = limit.min(a.cost + b.cost + (from.z - to.z).abs() + SLACK);
                }
            }
        }
    }
    let [starts, ends] = &mut landings;
    for list in [&mut *starts, &mut *ends] {
        list.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    }
    let nearest = ends.first()?.cost;
    let mut best: Option<Crossing> = None;
    let mut least = limit;
    for a in &*starts {
        if a.cost + drop + nearest >= least {
            break;
        }
        for b in &*ends {
            if a.cost + drop + b.cost >= least {
                break;
            }
            let (from, to) = (&from[a.level], &to[b.level]);
            let (height, legs) = ((from.z - to.z).abs(), a.cost + b.cost);
            if !from.is_across(to) || legs + far(a.stop.at, b.stop.at).hypot(height) >= least {
                continue;
            }
            let Some(run) = run(&a.stop, &b.stop, least) else {
                continue;
            };
            let cost = legs + run.hypot(height);
            if cost < least {
                least = cost;
                best = Some(Crossing {
                    cost,
                    levels: [a.level, b.level],
                    stops: [a.stop, b.stop],
                });
            }
        }
    }
    best.map(|found| settled(found, rims, from, to, run))
}

/// Moves the two places along their rims to where the way is shortest.
fn settled(
    mut best: Crossing,
    rims: &[(usize, &Rim)],
    from: &[Level<'_, '_>],
    to: &[Level<'_, '_>],
    run: &dyn Fn(&Stop, &Stop, f64) -> Option<f64>,
) -> Crossing {
    let (a, b) = (&from[best.levels[0]], &to[best.levels[1]]);
    let height = (a.z - b.z).abs();
    let moved = |stop: &Stop, by: f64| {
        let rim = rims.iter().find(|(i, _)| *i == stop.rim)?.1;
        let along = (stop.along + by).rem_euclid(rim.length());
        Some(Stop {
            along,
            at: rim.at(along),
            ..*stop
        })
    };
    let mut step = STEP;
    while step > FINEST {
        let moves = [
            (1.0, 0.0),
            (-1.0, 0.0),
            (0.0, 1.0),
            (0.0, -1.0),
            (1.0, 1.0),
            (-1.0, -1.0),
            (1.0, -1.0),
            (-1.0, 1.0),
        ];
        let better = moves.into_iter().find_map(|(x, y)| {
            let stops = [
                moved(&best.stops[0], x * step)?,
                moved(&best.stops[1], y * step)?,
            ];
            let legs = a.cost(stops[0].at, best.cost)? + b.cost(stops[1].at, best.cost)?;
            let cost = legs + run(&stops[0], &stops[1], best.cost)?.hypot(height);
            // Less than rounding is no gain and could go on for ever.
            (cost < best.cost - 1e-12).then_some(Crossing {
                cost,
                stops,
                ..best
            })
        });
        match better {
            Some(better) => best = better,
            None => step /= 2.0,
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::rectangle;

    #[test]
    fn a_rim_is_walked_the_shorter_way_around() {
        let rim = Rim::new(rectangle([0.0, 0.0], [4.0, 2.0]));
        assert!((rim.length() - 12.0).abs() < 1e-12);
        assert_eq!(rim.at(5.0), [4.0, 1.0]);
        assert_eq!(rim.at(-1.0), [0.0, 1.0]);
        assert!((rim.between(11.0, 1.0) - 2.0).abs() < 1e-12);
        assert!((rim.between(1.0, 11.0) + 2.0).abs() < 1e-12);
        assert_eq!(rim.corners(11.0, 1.0), [([0.0, 0.0], 0.5)]);
        assert_eq!(rim.corners(1.0, 11.0), [([0.0, 0.0], 0.5)]);
        let passed: Vec<Xy> = rim.corners(3.0, 7.0).iter().map(|c| c.0).collect();
        assert_eq!(passed, [[4.0, 0.0], [4.0, 2.0]]);
        assert_eq!(rim.corners(1.0, 1.0), []);
    }
}
