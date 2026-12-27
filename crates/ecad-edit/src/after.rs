//! What happened to a board while a tool checked a burst.

use std::collections::{BTreeSet, HashMap};

use ecad_model::geometry::{Coord, Point, Shape};

use crate::change::{Lookup, Made};
use crate::snapshot::Except;
use crate::{Area, Change, Snapshot};

/// How far a file or a tool may round what it was given, in nanometres.
const ROUNDING: Coord = 100;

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
                let id = expected.ids.components.get(i).and_then(Option::as_deref);
                let found = id.and_then(|id| lookup.component(id).ok());
                let there = found.map(|i| &after.board.components[i]);
                theirs.parts.extend(found);
                if there.is_none_or(|c| {
                    let turned =
                        ecad_model::geometry::normalize_degrees(c.rotation - part.rotation);
                    let turned = turned.min(360.0 - turned) > 0.001;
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
    let ours = expected.content_except(&ours);
    let others = after.content_except(&theirs).differences(&ours);
    changed.extend(others.iter().map(|d| d.area));
    changed.into_iter().collect()
}
