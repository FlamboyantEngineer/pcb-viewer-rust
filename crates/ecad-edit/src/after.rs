//! What happened to a board while a tool checked a burst.

use std::collections::{BTreeSet, HashMap};

use ecad_model::board::{Board, Graphic};
use ecad_model::geometry::{Coord, Point, Shape, degrees_apart};
use ecad_model::layer::Layer;
use ecad_model::outline::{DEFAULT_TOLERANCE, assemble};

use crate::change::{Lookup, Made};
use crate::snapshot::{Except, id_at};
use crate::{Area, Change, Snapshot};

/// How far a file or a tool may round what it was given, in nanometres.
const ROUNDING: Coord = 100;

/// How far the lines that two curves are compared by may lie from them, in nanometres.
const CHORD: f64 = 1_000.0;

fn near(a: Point, b: Point) -> bool {
    a.distance(b) <= ROUNDING as f64
}

fn same_size(a: Coord, b: Coord) -> bool {
    a.abs_diff(b) <= ROUNDING.unsigned_abs()
}

fn same_line(a: &Shape, b: &Shape) -> bool {
    let (Some(a), Some([start, mid, end])) = (a.start_mid_end(), b.start_mid_end()) else {
        return a == b;
    };
    let along = |b: [Point; 3]| std::iter::zip(a, b).all(|(a, b)| near(a, b));
    along([start, mid, end]) || along([end, mid, start])
}

/// Takes the first index out of a list that meets a condition.
fn take(list: Option<&mut Vec<usize>>, is: impl Fn(usize) -> bool) -> Option<usize> {
    let list = list?;
    let at = list.iter().position(|&i| is(i))?;
    Some(list.swap_remove(at))
}

/// The nets of a board that something is on.
fn used_nets(on: &Snapshot) -> BTreeSet<&str> {
    let b = &on.board;
    let copper = b.tracks.iter().map(|t| t.net);
    let copper = copper.chain(b.vias.iter().map(|v| v.net));
    let copper = copper.chain(b.pads.iter().map(|p| p.net));
    let areas = b.zones.iter().map(|z| z.net);
    let areas = areas.chain(b.graphics.iter().map(|g| g.net));
    copper.chain(areas).filter_map(|net| on.net(net)).collect()
}

/// The drawings on the edge of a board.
fn edges(board: &Board) -> impl Iterator<Item = &Graphic> {
    let graphics = board.graphics.iter();
    graphics.filter(|g| g.layer == Layer::BoardOutline && !g.clear)
}

/// Whether the outline of a board is what its drawings on the edge make. In some sources it is an item of its own.
/// Drawings that leave a gap are completed by each reader in its own way, such as with the box around them.
fn is_drawn(board: &Board) -> bool {
    let shapes: Vec<Shape> = edges(board).map(|g| g.shape.clone()).collect();
    let found = assemble(&shapes, DEFAULT_TOLERANCE);
    found.open_segments > 0
        || (&found.outlines, &found.cutouts) == (&board.outlines, &board.cutouts)
}

/// Whether two boards have the same drawings on the edge, apart from rounding.
fn same_edges(a: &Board, b: &Board) -> bool {
    let mut left: Vec<&Shape> = edges(b).map(|g| &g.shape).collect();
    // Most edges stay in drawing order. Take them from the back without shifting the rest.
    left.reverse();
    let mut take = |is: &dyn Fn(&Shape) -> bool| {
        let found = left.iter().rposition(|shape| is(shape));
        found.map(|i| left.remove(i)).is_some()
    };
    // Those that are equal go first, so that none of them is taken for its neighbour.
    let moved: Vec<&Shape> = edges(a)
        .map(|g| &g.shape)
        .filter(|shape| !take(&|other| other == *shape))
        .collect();
    let all_found = moved
        .into_iter()
        .all(|shape| take(&|other| same_shape(shape, other)));
    all_found && left.is_empty()
}

fn same_shape(a: &Shape, b: &Shape) -> bool {
    match (a, b) {
        (Shape::Line { .. } | Shape::Arc { .. }, _)
        | (_, Shape::Line { .. } | Shape::Arc { .. }) => {
            return same_line(a, b);
        }
        (
            Shape::Circle { center, radius },
            Shape::Circle {
                center: other,
                radius: wide,
            },
        ) => return near(*center, *other) && same_size(*radius, *wide),
        _ => {}
    }
    let [a, b] = [a, b].map(|shape| shape.lines(CHORD));
    let same = |a: &Vec<Point>, b: &Vec<Point>| {
        a.len() == b.len() && std::iter::zip(a, b).all(|(a, b)| near(*a, *b))
    };
    a.len() == b.len() && std::iter::zip(&a, &b).all(|(a, b)| same(a, b))
}

/// The areas in which `after` is not the board that `changes` make of `before`, apart from rounding.
pub(crate) fn changed_after(before: &Snapshot, changes: &[Change], after: &Snapshot) -> Vec<Area> {
    let Ok(expected) = before.made(changes) else {
        return Vec::new();
    };
    let (expected, made) = (expected.board, expected.made);
    let lookup = Lookup::new(after);
    let mut tracks: HashMap<_, Vec<usize>> = HashMap::new();
    for (i, t) in after.board.tracks.iter().enumerate() {
        let of = tracks.entry((t.layer, after.net(t.net))).or_default();
        of.push(i);
    }
    let mut vias: HashMap<_, Vec<usize>> = HashMap::new();
    for (i, v) in after.board.vias.iter().enumerate() {
        vias.entry(after.net(v.net)).or_default().push(i);
    }
    let mut changed = BTreeSet::new();
    let (mut ours, mut theirs) = (Except::default(), Except::default());
    for made in made {
        match made {
            Made::Nothing => {}
            Made::Track(i) => {
                let new = &expected.board.tracks[i];
                ours.tracks.insert(i);
                let same = |i: usize| {
                    let t = &after.board.tracks[i];
                    same_size(t.width, new.width) && same_line(&t.shape, &new.shape)
                };
                let list = tracks.get_mut(&(new.layer, expected.net(new.net)));
                match take(list, same) {
                    Some(i) => drop(theirs.tracks.insert(i)),
                    None => drop(changed.insert(Area::Tracks)),
                }
            }
            Made::Via(i) => {
                let new = &expected.board.vias[i];
                ours.vias.insert(i);
                let same = |i: usize| {
                    let v = &after.board.vias[i];
                    let sizes =
                        same_size(v.diameter, new.diameter) && same_size(v.drill, new.drill);
                    near(v.position, new.position) && sizes && v.span == new.span
                };
                match take(vias.get_mut(&expected.net(new.net)), same) {
                    Some(i) => drop(theirs.vias.insert(i)),
                    None => drop(changed.insert(Area::Vias)),
                }
            }
            Made::Component(i) => {
                let part = &expected.board.components[i];
                ours.parts.insert(i);
                let id = id_at(&expected.ids.components, i);
                let found = id.and_then(|id| lookup.component(id).ok());
                let there = found.map(|i| &after.board.components[i]);
                theirs.parts.extend(found);
                if there.is_none_or(|c| {
                    let turned = degrees_apart(c.rotation, part.rotation) > 0.001;
                    turned || c.side != part.side || !near(c.position, part.position)
                }) {
                    changed.extend([Area::Components, Area::Pads]);
                }
            }
        }
    }
    // A tool can drop a net together with the last item on it.
    let (had, has) = (used_nets(before), used_nets(&expected));
    let dropped = |name: &str| {
        had.contains(name) && !has.contains(name) && after.board.net_by_name(name).is_none()
    };
    let nets = expected.board.nets.iter().enumerate();
    let nets = nets.filter(|(_, net)| dropped(&net.name));
    ours.nets = nets.map(|(i, _)| i).collect();
    // The outline of `expected` is the one from before, and that of a tool follows the drawings that came with a part. So
    // the drawings tell whether someone else changed it.
    let moved = |g: &Graphic| g.component.is_some_and(|part| ours.parts.contains(&part));
    let (old, new) = (&before.board, &after.board);
    if (&old.outlines, &old.cutouts) != (&new.outlines, &new.cutouts)
        && edges(&expected.board).any(moved)
        && is_drawn(old)
        && is_drawn(new)
    {
        ours.redraw(&mut theirs, old, new);
        if !same_edges(&expected.board, new) {
            changed.insert(Area::Board);
        }
    }
    let ours = expected.content_except(&ours);
    let others = after.content_except(&theirs).differences(&ours);
    changed.extend(others.iter().map(|d| d.area));
    changed.into_iter().collect()
}
