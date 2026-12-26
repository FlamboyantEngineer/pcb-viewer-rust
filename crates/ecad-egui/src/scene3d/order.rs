//! In which order see-through meshes are blended: what lies behind comes first, seen from the eye.
//!
//! The layers of a board are flat and nearly touch, so their order is that of their heights, up or down by
//! the side that the eye is on. Boards, and what is before, between and behind them, are told apart by the
//! planes that separate them, and by distance where none does.

use std::collections::{BTreeMap, HashMap};

use ecad_field::V3;
use ecad_field::geometry::{dot, scaled, sub};

use super::draw::{Boxes, Draw, Pass, Sides};
use super::instance::join;
use super::{CpuMesh, EMPTY_BOX};

type Box3 = ([f32; 3], [f32; 3]);

/// One drawing of a draw, by its place in the list given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Step {
    pub draw: usize,
    pub sides: Sides,
}

/// Comparing every two of more meshes than this would take longer than drawing them. They are ordered by
/// distance alone.
const MANY: usize = 200;

/// Boxes that touch overlap by no more than this, in millimetres.
const TOUCHES: f32 = 1e-3;

/// Whether a mesh is a layer of a board, and not a body.
fn is_layer(mesh: &CpuMesh) -> bool {
    mesh.id.component.is_none() && !mesh.is_model()
}

/// Whether the eye is on the open side of a cut face. All that is left of the part is behind the face then,
/// and before it otherwise. The third axis of a cut face points to the open side.
fn is_facing(cap: &CpuMesh, eye: V3) -> bool {
    let m = cap.transform.map(f64::from);
    dot([m[8], m[9], m[10]], sub(eye, [m[12], m[13], m[14]])) > 0.0
}

/// The see-through layers of one board.
struct Board {
    /// Upward from it in the scene, one unit long.
    up: V3,
    /// Its middle along that.
    middle: f64,
    is_seen_from_above: bool,
    bounds: Box3,
}

/// How high the lower and the upper end of a layer are along `up` in the scene.
fn heights(mesh: &CpuMesh, up: V3, boxes: &mut Boxes) -> (f64, f64) {
    let m = mesh.transform.map(f64::from);
    let base = dot(up, [m[12], m[13], m[14]]);
    let step = dot(up, [m[8], m[9], m[10]]);
    let (low, high) = boxes.of(mesh);
    (
        base + step * f64::from(low[2]),
        base + step * f64::from(high[2]),
    )
}

impl Board {
    /// `layers` are the draws of one board.
    fn new(layers: &[&Draw<'_>], eye: V3, boxes: &mut Boxes) -> Option<Self> {
        let m = layers.first()?.mesh.transform.map(f64::from);
        let axis = [m[8], m[9], m[10]];
        let up = scaled(axis, 1.0 / dot(axis, axis).sqrt().max(1e-9));
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut bounds = EMPTY_BOX;
        for layer in layers {
            let ends = heights(layer.mesh, up, boxes);
            low = low.min(ends.0);
            high = high.max(ends.1);
            join(&mut bounds, &layer.mesh.bounds);
        }
        let middle = f64::midpoint(low, high);
        Some(Self {
            up,
            middle,
            is_seen_from_above: dot(up, eye) > middle,
            bounds,
        })
    }

    /// Whether a point is on the side of the board that the eye is on.
    fn is_before(&self, p: V3) -> bool {
        (dot(self.up, p) > self.middle) == self.is_seen_from_above
    }

    /// Whether a box is wholly before or wholly behind the board. `None` when it is on both sides.
    fn has_before(&self, (low, high): &Box3) -> Option<bool> {
        let reach = |far: bool| {
            let along = (0..3).map(|k| {
                let v = if (self.up[k] > 0.0) == far { high } else { low };
                self.up[k] * f64::from(v[k])
            });
            along.sum::<f64>()
        };
        if reach(false) >= self.middle {
            Some(self.is_seen_from_above)
        } else if reach(true) <= self.middle {
            Some(!self.is_seen_from_above)
        } else {
            None
        }
    }

    /// Whether this one has to be drawn before `other`. `None` when neither lies on one side of the other.
    fn is_behind(&self, other: &Self) -> Option<bool> {
        let by_other = || other.has_before(&self.bounds).map(|before| !before);
        self.has_before(&other.bounds).or_else(by_other)
    }
}

/// Whether box `a` has to be drawn before `b`, by a plane between them. `None` when there is none along an
/// axis of the scene.
fn is_behind(a: &Box3, b: &Box3, eye: V3) -> Option<bool> {
    (0..3).find_map(|k| {
        let at = |v: f32| f64::from(v);
        if a.1[k] <= b.0[k] + TOUCHES {
            // Of two that are seen from between them neither covers the other.
            (eye[k] >= at(b.0[k]) || eye[k] <= at(a.1[k])).then_some(eye[k] >= at(b.0[k]))
        } else if b.1[k] <= a.0[k] + TOUCHES {
            (eye[k] >= at(a.0[k]) || eye[k] <= at(b.1[k])).then_some(eye[k] <= at(b.1[k]))
        } else {
            None
        }
    })
}

/// How far the middle of a box is from the eye, squared.
fn distance((low, high): &Box3, eye: V3) -> f64 {
    let middle = [0, 1, 2].map(|k| f64::midpoint(low[k].into(), high[k].into()));
    let to = sub(middle, eye);
    dot(to, to)
}

/// Sorts from far to near, then takes back what is behind something that would come before it.
fn from_behind<T>(
    items: impl Iterator<Item = (f64, T)>,
    is_behind: impl Fn(&T, &T) -> Option<bool>,
) -> Vec<T> {
    let mut items: Vec<(f64, T)> = items.collect();
    items.sort_by(|a, b| b.0.total_cmp(&a.0));
    let items = items.into_iter().map(|(_, item)| item);
    if items.len() > MANY {
        return items.collect();
    }
    let mut out: Vec<T> = Vec::with_capacity(items.len());
    for item in items {
        let hides = |other: &T| is_behind(&item, other) == Some(true);
        let place = out.iter().position(hides).unwrap_or(out.len());
        out.insert(place, item);
    }
    out
}

/// Where a draw comes: by the board it is of or the space between two boards, then by a number in there.
type Place = (usize, f64);

/// The draws that something is seen through, from far to near. Of a body the far faces come before the near
/// ones: what is blended last is on top, and its triangles have no order of their own.
pub(super) fn see_through(draws: &[Draw<'_>], eye: [f32; 3], boxes: &mut Boxes) -> Vec<Step> {
    let eye = eye.map(f64::from);
    let mut layers: BTreeMap<u32, Vec<&Draw<'_>>> = BTreeMap::new();
    // Those of one body together, which are its mesh, or parts of it, and the faces of the cut.
    let mut bodies: Vec<(&CpuMesh, Vec<usize>)> = Vec::new();
    let mut known: HashMap<*const CpuMesh, usize> = HashMap::new();
    let mut of_boards = Vec::new();
    for (i, draw) in draws.iter().enumerate() {
        if draw.pass == Pass::Opaque {
            continue;
        }
        if is_layer(draw.body) {
            of_boards.push(i);
            if !draw.is_cap {
                layers.entry(draw.mesh.id.instance).or_default().push(draw);
            }
        } else {
            let place = *known.entry(draw.body).or_insert(bodies.len());
            match bodies.get_mut(place) {
                Some((_, list)) => list.push(i),
                None => bodies.push((draw.body, vec![i])),
            }
        }
    }
    let boards = layers.iter().filter_map(|(instance, layers)| {
        let board = Board::new(layers, eye, boxes)?;
        Some((distance(&board.bounds, eye), (*instance, board)))
    });
    let boards = from_behind(boards, |(_, a), (_, b)| a.is_behind(b));
    let mut steps: Vec<(Place, Step)> = Vec::new();
    let mut add = |place: usize, at: f64, draw: usize, sides: Sides| {
        steps.push(((place, at), Step { draw, sides }));
    };
    // The spaces have even places and the boards odd ones.
    for i in of_boards {
        let draw = &draws[i];
        let found = boards.iter().position(|(n, _)| *n == draw.mesh.id.instance);
        let Some((place, (_, board))) = found.and_then(|k| Some((2 * k + 1, boards.get(k)?)))
        else {
            // The cut face of a board that is not see-through itself.
            add(2 * boards.len(), f64::INFINITY, i, Sides::Both);
            continue;
        };
        if draw.is_cap {
            let covers = is_facing(draw.mesh, eye);
            let at = if covers {
                f64::INFINITY
            } else {
                f64::NEG_INFINITY
            };
            add(place, at, i, Sides::Both);
            continue;
        }
        let (low, high) = heights(draw.mesh, board.up, boxes);
        let (far, near) = if board.is_seen_from_above {
            (low, high)
        } else {
            (-high, -low)
        };
        if draw.pass == Pass::Film {
            add(place, near, i, Sides::Near);
        } else {
            add(place, far, i, Sides::Far);
            add(place, near, i, Sides::Near);
        }
    }
    let mut spaces: BTreeMap<usize, Vec<(f64, usize)>> = BTreeMap::new();
    for (i, (body, _)) in bodies.iter().enumerate() {
        let (low, high) = body.bounds;
        let middle = [0, 1, 2].map(|k| f64::midpoint(low[k].into(), high[k].into()));
        let last = boards.iter().rposition(|(_, b)| b.is_before(middle));
        let space = spaces.entry(last.map_or(0, |k| 2 * k + 2)).or_default();
        space.push((distance(&body.bounds, eye), i));
    }
    for (place, space) in spaces {
        let ordered = from_behind(space.into_iter(), |a, b| {
            is_behind(&bodies[*a].0.bounds, &bodies[*b].0.bounds, eye)
        });
        for (at, body) in ordered.into_iter().enumerate() {
            let is_covered = |i: &&usize| draws[**i].is_cap && !is_facing(draws[**i].mesh, eye);
            let list = &bodies[body].1;
            for i in list.iter().filter(is_covered) {
                add(place, at as f64, *i, Sides::Both);
            }
            for i in list.iter().filter(|i| !is_covered(i)) {
                if draws[*i].is_cap {
                    add(place, at as f64, *i, Sides::Both);
                } else {
                    add(place, at as f64, *i, Sides::Far);
                    add(place, at as f64, *i, Sides::Near);
                }
            }
        }
    }
    // Those at one place keep the order of the scene.
    steps.sort_by(|((a, x), _), ((b, y), _)| a.cmp(b).then(x.total_cmp(y)));
    steps.into_iter().map(|(_, step)| step).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(middle: [f32; 3], half: f32) -> Box3 {
        (middle.map(|v| v - half), middle.map(|v| v + half))
    }

    fn sorted(boxes: &[Box3], eye: V3) -> Vec<usize> {
        let items = (0..).zip(boxes).map(|(i, b)| (distance(b, eye), i));
        from_behind(items, |a: &usize, b| is_behind(&boxes[*a], &boxes[*b], eye))
    }

    /// PV-V3D-4.12
    #[test]
    fn a_plane_between_two_boxes_tells_which_one_covers_the_other() {
        let plate = ([-50.0, -50.0, 0.0], [50.0, 50.0, 2.0]);
        let part = cube([0.0, 42.0, 7.0], 5.0);
        let far = cube([0.0, 200.0, 0.0], 5.0);
        // Seen from above, where the middle of the plate is nearer than the part on it.
        let above = [0.0, -100.0, 60.0];
        assert!(distance(&part, above) > distance(&plate, above));
        assert_eq!(sorted(&[part, plate, far], above), [2, 1, 0]);
        // From below the plate covers it.
        assert_eq!(sorted(&[part, plate, far], [0.0, -100.0, -60.0]), [2, 0, 1]);
        // Neither covers the other from between them.
        assert_eq!(
            is_behind(
                &cube([0.0; 3], 1.0),
                &cube([9.0, 0.0, 0.0], 1.0),
                [5.0, 0.0, 0.0]
            ),
            None
        );
    }

    /// PV-V3D-4.12
    #[test]
    fn many_meshes_are_ordered_by_distance() {
        let boxes: Vec<Box3> = (0..=MANY)
            .map(|i| cube([i as f32, 0.0, 0.0], 0.4))
            .collect();
        let order = sorted(&boxes, [-5.0, 0.0, 0.0]);
        assert!(order.is_sorted_by(|a, b| a > b));
    }
}
