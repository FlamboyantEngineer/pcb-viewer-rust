//! What a hand holds and drags in the 3D view: along a line or about an axis, by the place of the
//! pointer on the screen.
//!
//! The way of measuring is chosen when the hand takes hold and stays, so nothing jumps when the pointer
//! comes to a place where another way would be better. All of it is plain numbers: millimetres in the
//! scene, points on the screen.

use std::f64::consts::{FRAC_PI_3, PI, TAU};

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};

/// A place on the screen, in points to the right and down.
pub(super) type Spot = [f64; 2];

/// The square of the sine below which a line is seen from its end: about 10 degrees.
const END_ON: f64 = 0.03;
/// The same for the ray of a pointer that already moves something along the line: about 5 degrees. Nearer
/// to the line a point on the screen stands for too much of it.
const TOO_STEEP: f64 = 0.0076;
/// Below this cosine between the axis and the line of sight a circle is seen from its edge.
const EDGE_ON: f64 = 0.17;
/// Below this sine a line shows no way of its own on the screen.
const NO_WAY: f64 = 0.05;
/// How far behind the eye the rays of a parallel view begin, which sees what is there too.
const BACK: f64 = 1e6;

/// Where a camera shows the points of the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Lens {
    pub eye: V3,
    /// The directions ahead, to the right and up, of length 1.
    pub ahead: V3,
    pub right: V3,
    pub up: V3,
    /// The middle of the view.
    pub middle: Spot,
    /// Points on the screen for a millimetre, times its depth.
    pub focus: f64,
    /// The depth that all has in a parallel view.
    pub depth: Option<f64>,
}

impl Lens {
    /// The ray of a point of the screen, of length 1.
    fn ray(&self, at: Spot) -> (V3, V3) {
        let [x, y] = [0, 1].map(|k| (at[k] - self.middle[k]) / self.focus);
        let aside = add(scaled(self.right, x), scaled(self.up, -y));
        if let Some(depth) = self.depth {
            let from = add(self.eye, scaled(aside, depth));
            return (sub(from, scaled(self.ahead, BACK)), self.ahead);
        }
        let way = add(self.ahead, aside);
        (self.eye, scaled(way, 1.0 / length(way)))
    }

    fn depth_of(&self, p: V3) -> Option<f64> {
        let ahead = || dot(sub(p, self.eye), self.ahead);
        Some(self.depth.unwrap_or_else(ahead)).filter(|d| *d > 1e-6)
    }

    /// Where a point is on the screen. `None` behind the eye.
    pub fn seen(&self, p: V3) -> Option<Spot> {
        let (to, near) = (sub(p, self.eye), self.focus / self.depth_of(p)?);
        let [x, y] = self.middle;
        Some([x + dot(to, self.right) * near, y - dot(to, self.up) * near])
    }

    /// Millimetres that a point of the screen covers at a place. `None` behind the eye.
    pub fn grain(&self, p: V3) -> Option<f64> {
        Some(self.depth_of(p)? / self.focus)
    }

    /// The direction in which a place is seen.
    pub fn sight(&self, p: V3) -> V3 {
        match self.depth {
            Some(_) => self.ahead,
            None => unit(sub(p, self.eye)).unwrap_or(self.ahead),
        }
    }

    /// The direction on the screen in which a line through `p` is seen, when it shows one: a line that
    /// points at the eye is a dot.
    fn way(&self, p: V3, axis: V3) -> Option<Spot> {
        // A short piece, so that it stays before the eye.
        let step = self.grain(p)?;
        let (from, to) = (self.seen(p)?, self.seen(add(p, scaled(axis, step)))?);
        let way = [to[0] - from[0], to[1] - from[1]];
        let size = way[0].hypot(way[1]);
        (size >= NO_WAY).then(|| way.map(|v| v / size))
    }

    /// The direction on the screen in which the hand moves something along a line: that of the line, or up
    /// to bring what points at the eye nearer.
    pub fn pull(&self, p: V3, axis: V3) -> Spot {
        let toward = -dot(axis, self.sight(p)).signum();
        self.way(p, axis).unwrap_or([0.0, -toward])
    }
}

fn along(way: Spot, from: Spot, to: Spot) -> f64 {
    (to[0] - from[0]) * way[0] + (to[1] - from[1]) * way[1]
}

/// Where a line through `anchor` comes nearest to a ray: how far along the line and along the ray, and
/// the square of the sine between the two. Both directions have length 1.
fn nearest(anchor: V3, line: V3, (origin, dir): (V3, V3)) -> (f64, f64, f64) {
    let slant = dot(line, dir);
    let apart = 1.0 - slant * slant;
    let w = sub(anchor, origin);
    let on_line = (slant * dot(w, dir) - dot(w, line)) / apart;
    (on_line, dot(w, dir) + on_line * slant, apart)
}

/// The angle from the middle of a circle seen from its edge, for a place on the line that it is seen as.
/// The radius is 1. Toward the ends, where the circle turns away, it goes on evenly and past them.
fn bent(x: f64) -> f64 {
    let (last, slope) = (FRAC_PI_3.sin(), 1.0 / FRAC_PI_3.cos());
    if x.abs() <= last {
        x.asin()
    } else {
        (FRAC_PI_3 + (x.abs() - last) * slope).copysign(x)
    }
}

/// A hand on a line or on a circle.
#[derive(Debug, Clone, Copy)]
pub(super) enum Hold {
    /// On a line, where the pointer is over it.
    Along { pivot: V3, axis: V3, start: f64 },
    /// On a line that is seen from its end, by the way of the pointer on the screen.
    Screen { from: Spot, way: Spot, scale: f64 },
    /// On a circle, by the angle of the pointer about the axis: at the start, now, and whole turns
    /// between.
    Around {
        pivot: V3,
        axis: V3,
        /// Where the angles begin.
        zero: V3,
        start: f64,
        last: f64,
        turns: f64,
    },
    /// On a circle that is seen from its edge, by the place of the pointer along it.
    Edge {
        middle: Spot,
        way: Spot,
        /// Points on the screen.
        radius: f64,
        /// 1 on the half that is nearer to the eye, and -1 behind.
        side: f64,
        start: f64,
    },
}

impl Hold {
    /// Takes hold of a line through `pivot` at a point of the screen. `axis` has length 1. `None` when it
    /// is behind the eye.
    pub fn along(lens: &Lens, pivot: V3, axis: V3, at: Spot) -> Option<Self> {
        let grain = lens.grain(pivot)?;
        let slant = dot(axis, lens.sight(pivot));
        let (start, away, apart) = nearest(pivot, axis, lens.ray(at));
        if 1.0 - slant * slant >= END_ON && apart >= TOO_STEEP && away > 0.0 {
            return Some(Self::Along { pivot, axis, start });
        }
        Some(Self::Screen {
            from: at,
            way: lens.pull(pivot, axis),
            scale: grain,
        })
    }

    /// Takes hold of a circle about an axis through `pivot`, at the point `on` of it, which is seen at
    /// `at`. `axis` has length 1. `None` when it is behind the eye or has no size.
    pub fn around(lens: &Lens, pivot: V3, axis: V3, on: V3, at: Spot) -> Option<Self> {
        let arm = sub(on, pivot);
        let arm = sub(arm, scaled(axis, dot(arm, axis)));
        let (zero, radius) = (unit(arm)?, length(arm));
        let sight = lens.sight(pivot);
        let slant = dot(sight, axis);
        if slant.abs() > EDGE_ON
            && let Some(start) = angle((pivot, axis, zero), lens.ray(at))
        {
            return Some(Self::Around {
                pivot,
                axis,
                zero,
                start,
                last: start,
                turns: 0.0,
            });
        }
        // The point of the circle nearest to the eye, and the way on from there.
        let near = unit(sub(scaled(axis, slant), sight))?;
        let middle = lens.seen(pivot)?;
        let way = lens.way(pivot, cross(axis, near))?;
        let radius = radius / lens.grain(pivot)?;
        Some(Self::Edge {
            middle,
            way,
            radius,
            side: if dot(zero, near) < 0.0 { -1.0 } else { 1.0 },
            start: bent(along(way, middle, at) / radius),
        })
    }

    /// How far the pointer has taken it since the start, in millimetres or in degrees counter-clockwise
    /// about the axis. `None` where the pointer says nothing, such as past the horizon.
    pub fn travel(&mut self, lens: &Lens, at: Spot) -> Option<f64> {
        let travel = match self {
            Self::Along { pivot, axis, start } => {
                let (now, away, apart) = nearest(*pivot, *axis, lens.ray(at));
                if away <= 0.0 || apart < TOO_STEEP {
                    return None;
                }
                now - *start
            }
            Self::Screen { from, way, scale } => along(*way, *from, at) * *scale,
            Self::Around {
                pivot,
                axis,
                zero,
                start,
                last,
                turns,
            } => {
                let now = angle((*pivot, *axis, *zero), lens.ray(at))?;
                if now - *last > PI {
                    *turns -= 1.0;
                } else if now - *last < -PI {
                    *turns += 1.0;
                }
                *last = now;
                (now - *start + *turns * TAU).to_degrees()
            }
            Self::Edge {
                middle,
                way,
                radius,
                side,
                start,
            } => {
                let now = bent(along(*way, *middle, at) / *radius);
                ((now - *start) * *side).to_degrees()
            }
        };
        travel.is_finite().then_some(travel)
    }
}

/// What a hold is on. The directions have length 1.
#[derive(Debug, Clone, Copy)]
enum Path {
    Line {
        pivot: V3,
        axis: V3,
    },
    Circle {
        pivot: V3,
        axis: V3,
        /// The point of it that was taken.
        on: V3,
    },
}

/// Something in the hand, also while the camera changes: it stays where it is then, and goes on from there
/// with the pointer.
#[derive(Debug, Clone, Copy)]
pub(super) struct Held {
    path: Path,
    hold: Hold,
    /// The camera of `hold`.
    lens: Lens,
    /// How far it was when `hold` was taken, and how far it is.
    before: f64,
    travel: f64,
    /// Where the pointer was last.
    at: Spot,
}

impl Held {
    fn new(lens: &Lens, path: Path, at: Spot) -> Option<Self> {
        let hold = match path {
            Path::Line { pivot, axis } => Hold::along(lens, pivot, axis, at),
            Path::Circle { pivot, axis, on } => Hold::around(lens, pivot, axis, on, at),
        };
        Some(Self {
            path,
            hold: hold?,
            lens: *lens,
            before: 0.0,
            travel: 0.0,
            at,
        })
    }

    /// [`Hold::along`].
    pub fn along(lens: &Lens, pivot: V3, axis: V3, at: Spot) -> Option<Self> {
        Self::new(lens, Path::Line { pivot, axis }, at)
    }

    /// [`Hold::around`].
    pub fn around(lens: &Lens, pivot: V3, axis: V3, on: V3, at: Spot) -> Option<Self> {
        Self::new(lens, Path::Circle { pivot, axis, on }, at)
    }

    /// [`Hold::travel`]. `None` too while another camera shows nothing of what is held.
    pub fn travel(&mut self, lens: &Lens, at: Spot) -> Option<f64> {
        if *lens != self.lens
            && let Some(again) = self.again(lens)
        {
            *self = again;
        }
        self.at = at;
        if *lens != self.lens {
            return None;
        }
        self.travel = self.before + self.hold.travel(lens, at)?;
        Some(self.travel)
    }

    /// The same taken anew by another camera, where the pointer was last.
    fn again(&self, lens: &Lens) -> Option<Self> {
        let path = match self.path {
            Path::Line { .. } => self.path,
            Path::Circle { pivot, axis, on } => {
                // Handles have the same size on the screen by every camera.
                let size = lens.grain(pivot)? / self.lens.grain(pivot)?;
                let arm = turned(sub(on, pivot), axis, self.travel - self.before);
                let on = add(pivot, scaled(arm, size));
                Path::Circle { pivot, axis, on }
            }
        };
        Some(Self {
            before: self.travel,
            travel: self.travel,
            ..Self::new(lens, path, self.at)?
        })
    }
}

/// A direction turned about an axis of length 1.
pub(super) fn turned(v: V3, axis: V3, degrees: f64) -> V3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let along = scaled(axis, dot(v, axis) * (1.0 - cos));
    add(along, add(scaled(v, cos), scaled(cross(axis, v), sin)))
}

/// The angle about an axis, from `zero`, of the point where a ray meets the plane of the circle. `None`
/// when that is behind the eye.
fn angle((pivot, axis, zero): (V3, V3, V3), (origin, dir): (V3, V3)) -> Option<f64> {
    let far = dot(sub(pivot, origin), axis) / dot(dir, axis);
    let out = sub(add(origin, scaled(dir, far)), pivot);
    (far.is_finite() && far > 0.0).then(|| dot(out, cross(axis, zero)).atan2(dot(out, zero)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers between 0 and 1 that are the same in every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1_u64 << 53) as f64
        }

        fn between(&mut self, low: f64, high: f64) -> f64 {
            low + (high - low) * self.roll()
        }

        fn way(&mut self) -> V3 {
            loop {
                let v = [0; 3].map(|_| self.between(-1.0, 1.0));
                if (0.1..1.0).contains(&length(v)) {
                    return scaled(v, 1.0 / length(v));
                }
            }
        }

        fn off(&mut self, by: f64) -> Spot {
            [0; 2].map(|_| self.between(-by, by))
        }

        /// A camera that sees the pivot somewhere in the middle of the view, rolled in any way.
        fn lens(&mut self, pivot: V3) -> Lens {
            let ahead = self.way();
            let right = unit(cross(ahead, self.way())).unwrap();
            let up = cross(right, ahead);
            let depth = 10.0_f64.powf(self.between(0.0, 4.0));
            let focus = self.between(500.0, 1200.0);
            let [x, y] = self.off(200.0).map(|v| v / focus * depth);
            let to = add(scaled(ahead, depth), add(scaled(right, x), scaled(up, y)));
            Lens {
                eye: sub(pivot, to),
                ahead,
                right,
                up,
                middle: [400.0, 300.0],
                focus,
                depth: (self.roll() < 0.5).then_some(depth),
            }
        }
    }

    fn off(a: Spot, b: Spot) -> f64 {
        (a[0] - b[0]).hypot(a[1] - b[1])
    }

    /// A line that is seen: the point that was taken stays under the pointer as near as the line allows,
    /// from the first point of the way to the last.
    #[test]
    fn what_is_held_on_a_line_stays_under_the_pointer() {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
        let mut held = 0;
        for _ in 0..4000 {
            let pivot = scaled(dice.way(), dice.between(0.0, 200.0));
            let (lens, axis) = (dice.lens(pivot), dice.way());
            let at = lens.seen(pivot).unwrap();
            let mut hold = Hold::along(&lens, pivot, axis, at).unwrap();
            let Hold::Along { .. } = hold else {
                assert!(dot(axis, lens.sight(pivot)).abs() > 0.98);
                continue;
            };
            held += 1;
            let way = lens.way(pivot, axis).unwrap();
            for k in 1..=10 {
                // Beside the line too: what counts is the place along it.
                let to = f64::from(k) * dice.between(-10.0, 10.0);
                let on = [0, 1].map(|k| at[k] + way[k] * to);
                let Some(travel) = hold.travel(&lens, on) else {
                    continue;
                };
                let now = lens.seen(add(pivot, scaled(axis, travel))).unwrap();
                assert!(off(now, on) < 1e-3, "{now:?} is not {on:?}: {lens:?}");
            }
        }
        assert!(held > 3000, "{held}");
    }

    /// A circle that is seen open: the point that was taken stays on the line from the middle through the
    /// pointer, over whole turns.
    #[test]
    fn what_is_held_on_a_circle_goes_round_with_the_pointer() {
        let mut dice = Dice(0x2545_f491_4f6c_dd1d);
        let mut held = 0;
        for _ in 0..4000 {
            let pivot = scaled(dice.way(), dice.between(0.0, 200.0));
            let (lens, axis) = (dice.lens(pivot), dice.way());
            let radius = 62.0 * lens.grain(pivot).unwrap();
            let arm = scaled(unit(cross(axis, dice.way())).unwrap(), radius);
            let on = |degrees| lens.seen(add(pivot, turned(arm, axis, degrees))).unwrap();
            let mut hold = Hold::around(&lens, pivot, axis, add(pivot, arm), on(0.0)).unwrap();
            let Hold::Around { .. } = hold else {
                continue;
            };
            held += 1;
            let step = if dice.roll() < 0.5 { 20.0 } else { -20.0 };
            for k in 1..=40 {
                let wanted = step * f64::from(k);
                let travel = hold.travel(&lens, on(wanted)).unwrap();
                assert!((travel - wanted).abs() < 1e-6, "{travel} is not {wanted}");
            }
        }
        assert!(held > 3000, "{held}");
    }

    /// A circle seen from its edge is a line. What was taken stays near the pointer on it, turns the way the
    /// pointer goes, and never jumps.
    #[test]
    fn a_circle_seen_from_its_edge_follows_along_its_line() {
        let mut dice = Dice(0x1234_5678_9abc_def1);
        for _ in 0..4000 {
            let pivot = scaled(dice.way(), dice.between(0.0, 200.0));
            let lens = dice.lens(pivot);
            // Across the line of sight, or up to 9 degrees from that.
            let sight = lens.sight(pivot);
            let axis = unit(cross(sight, dice.way())).unwrap();
            let lean = turned(axis, cross(axis, sight), dice.between(-9.0, 9.0));
            let axis = unit(lean).unwrap();
            let radius = 62.0 * lens.grain(pivot).unwrap();
            let near = unit(cross(axis, cross(sight, axis))).unwrap();
            let near = scaled(near, -1.0);
            let first = dice.between(-70.0, 70.0) + if dice.roll() < 0.5 { 180.0 } else { 0.0 };
            let on = |degrees| {
                let arm = turned(scaled(near, radius), axis, first + degrees);
                (add(pivot, arm), lens.seen(add(pivot, arm)).unwrap())
            };
            let (taken, at) = on(0.0);
            let mut hold = Hold::around(&lens, pivot, axis, taken, at).unwrap();
            assert!(matches!(hold, Hold::Edge { .. }), "{hold:?}");
            for by in [-25.0, 25.0] {
                let (_, to) = on(by);
                let travel = hold.travel(&lens, to).unwrap();
                let (_, now) = on(travel);
                assert!(off(now, to) < 12.0, "{by}: {travel}, {now:?} {to:?}");
            }
            // As even as a hand is, wherever it goes.
            let way = lens.way(pivot, cross(axis, near)).unwrap();
            let mut before = None;
            for k in -40..=40 {
                let to = [0, 1].map(|i| at[i] + way[i] * 10.0 * f64::from(k));
                let now = hold.travel(&lens, to).unwrap();
                if let Some(before) = before {
                    let step: f64 = now - before;
                    assert!((9.0..19.0).contains(&step.abs()), "{step}");
                }
                before = Some(now);
            }
        }
    }

    /// A line that points at the eye has one speed: up brings it nearer, in both directions of the axis.
    #[test]
    fn what_points_at_the_eye_comes_nearer_by_a_pull_up() {
        let mut dice = Dice(0x0f0f_1234_dead_beef);
        for _ in 0..500 {
            let pivot = scaled(dice.way(), dice.between(0.0, 200.0));
            let lens = dice.lens(pivot);
            for side in [1.0, -1.0] {
                let axis = scaled(lens.sight(pivot), side);
                let at = lens.seen(pivot).unwrap();
                let mut hold = Hold::along(&lens, pivot, axis, at).unwrap();
                for up in [-300.0, -1.0, 40.0, 299.0] {
                    let to = [at[0] + 17.0, at[1] - up];
                    let travel = hold.travel(&lens, to).unwrap();
                    let wanted = -side * up * lens.grain(pivot).unwrap();
                    assert!((travel - wanted).abs() < 1e-6 * wanted.abs());
                }
            }
        }
    }

    /// Behind the eye there is nothing to take hold of, and a pointer there moves nothing.
    #[test]
    fn nothing_is_held_behind_the_eye() {
        let lens = Lens {
            eye: [0.0; 3],
            ahead: [0.0, 1.0, 0.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            middle: [400.0, 300.0],
            focus: 700.0,
            depth: None,
        };
        let behind = [0.0, -10.0, 0.0];
        let z = [0.0, 0.0, 1.0];
        assert!(Hold::along(&lens, behind, z, [400.0, 300.0]).is_none());
        let on = [1.0, -10.0, 0.0];
        assert!(Hold::around(&lens, behind, [0.0, 1.0, 0.0], on, [400.0, 300.0]).is_none());
        // A level circle below the eye: above the horizon is no place of its plane.
        let floor = [0.0, 50.0, -20.0];
        let on = [10.0, 50.0, -20.0];
        let at = lens.seen(on).unwrap();
        let mut hold = Hold::around(&lens, floor, z, on, at).unwrap();
        assert!(matches!(hold, Hold::Around { .. }));
        assert_eq!(hold.travel(&lens, [400.0, 200.0]), None);
        assert!(hold.travel(&lens, at).unwrap().abs() < 1e-9);
    }
}
