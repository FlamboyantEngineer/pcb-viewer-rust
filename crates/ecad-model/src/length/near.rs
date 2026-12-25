//! A spatial index over the copper of one net.

use std::collections::HashMap;

use super::graph::SNAP;
use crate::geometry::{BBox, Coord, Point};
use crate::layer::Layer;

/// Indexes with fewer items than this test every item, with no hash table.
const SMALL: usize = 32;

/// Side of the smallest grid cell.
const MIN_CELL: f64 = 10.0 * SNAP;

/// Each class of extents reaches this many times further than the one below.
const CELL_STEP: f64 = 4.0;

/// Margin around an item beyond its half width: the snap distance of the end test, the
/// flattening tolerance of an arc's box and rounding, with room to spare.
const SLACK: f64 = 4.0 * SNAP;

#[cfg(test)]
thread_local! {
    /// Items handed to a caller's test on this thread, to check how the graph build scales.
    pub(super) static TESTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A centre line, a centre or an outline, with the copper around it.
struct Item {
    layer: Layer,
    min: (f64, f64),
    max: (f64, f64),
    /// How far copper reaches around the box, half a track's width.
    half: f64,
}

/// Items of similar size on one layer. A cell is at least as large as the largest of them, so
/// each item lies in at most four cells.
struct Class {
    layer: Layer,
    cell: f64,
    half: f64,
    min: (f64, f64),
    max: (f64, f64),
    items: Vec<usize>,
    cells: HashMap<(i64, i64), Vec<usize>>,
}

/// Finds the items near a point without testing all of them. Items are filed by layer, extent
/// and width, so a few long or wide tracks do not slow the lookup of the short ones.
pub(super) struct Near {
    items: Vec<Item>,
    classes: Vec<Class>,
    /// The last lookup that met each item, since an item can lie in several cells.
    met: Vec<usize>,
    lookup: usize,
}

impl Near {
    /// `items`: layer, bounding box of the centre line, half width.
    pub(super) fn new(items: impl Iterator<Item = (Layer, BBox, f64)>) -> Self {
        let items: Vec<Item> = items
            .map(|(layer, b, half)| Item {
                layer,
                min: (b.min.x as f64, b.min.y as f64),
                max: (b.max.x as f64, b.max.y as f64),
                half: half.max(0.0),
            })
            .collect();
        let mut classes: Vec<Class> = Vec::new();
        if items.len() >= SMALL {
            let mut places: HashMap<(Layer, i32, i32), usize> = HashMap::new();
            for (k, item) in items.iter().enumerate() {
                let extent = (item.max.0 - item.min.0).max(item.max.1 - item.min.1);
                let size = (extent.max(MIN_CELL) / MIN_CELL).log(CELL_STEP).ceil() as i32;
                let width = item.half.max(SNAP).log2().ceil() as i32;
                let c = *places.entry((item.layer, size, width)).or_insert_with(|| {
                    classes.push(Class {
                        layer: item.layer,
                        cell: MIN_CELL * CELL_STEP.powi(size),
                        half: 0.0,
                        min: item.min,
                        max: item.max,
                        items: Vec::new(),
                        cells: HashMap::new(),
                    });
                    classes.len() - 1
                });
                classes[c].add(k, item);
            }
            for class in &mut classes {
                class.fill(&items);
            }
        }
        Self {
            met: vec![0; items.len()],
            items,
            classes,
            lookup: 0,
        }
    }

    /// The items on `layer` for which `test` gives a value, with that value, in the order they
    /// were added. Only items whose copper can come within `reach` of `p` are tested.
    ///
    /// No more than `limit` items of one size are returned, those in the cells nearest to `p`.
    /// The flag tells that there were more.
    pub(super) fn find<T>(
        &mut self,
        layer: Layer,
        p: Point,
        reach: f64,
        limit: usize,
        mut test: impl FnMut(usize) -> Option<T>,
    ) -> (Vec<(usize, T)>, bool) {
        self.lookup += 1;
        let (lookup, items, met) = (self.lookup, &self.items, &mut self.met);
        let p = (p.x as f64, p.y as f64);
        let mut found = Vec::new();
        let mut visit = |k: usize, keep: bool| {
            let item = &items[k];
            if std::mem::replace(&mut met[k], lookup) == lookup
                || item.layer != layer
                || outside(p, item.min, item.max, reach + item.half + SLACK)
            {
                return false;
            }
            #[cfg(test)]
            TESTED.with(|n| n.set(n.get() + 1));
            let value = test(k);
            let hit = value.is_some();
            found.extend(value.filter(|_| keep).map(|v| (k, v)));
            hit
        };
        if self.classes.is_empty() {
            for k in 0..items.len() {
                visit(k, true);
            }
            return (found, false);
        }
        let mut limited = false;
        for class in &self.classes {
            if class.layer != layer || outside(p, class.min, class.max, reach + class.half + SLACK)
            {
                continue;
            }
            let mut hits = 0;
            let full = class.walk(p, reach + class.half + SLACK, |k| {
                hits += usize::from(visit(k, hits < limit));
                hits > limit
            });
            limited |= full;
        }
        found.sort_unstable_by_key(|(k, _)| *k);
        (found, limited)
    }
}

fn outside(p: (f64, f64), min: (f64, f64), max: (f64, f64), margin: f64) -> bool {
    p.0 < min.0 - margin || p.0 > max.0 + margin || p.1 < min.1 - margin || p.1 > max.1 + margin
}

impl Class {
    fn index(&self, v: f64) -> i64 {
        (v / self.cell).floor() as i64
    }

    fn add(&mut self, k: usize, item: &Item) {
        self.half = self.half.max(item.half);
        self.min = (self.min.0.min(item.min.0), self.min.1.min(item.min.1));
        self.max = (self.max.0.max(item.max.0), self.max.1.max(item.max.1));
        self.items.push(k);
    }

    /// Files the items by cell. Among items wider than they are long, a cell grows to the space
    /// between them, up to half their width, so that a lookup does not cross many empty ones.
    fn fill(&mut self, items: &[Item]) {
        let (w, h) = (self.max.0 - self.min.0, self.max.1 - self.min.1);
        let count = self.items.len() as f64;
        let apart = (w * h / count).sqrt().max(w.max(h) / count);
        self.cell = self.cell.max(apart.min(self.half));
        for &k in &self.items {
            let item = &items[k];
            for i in self.index(item.min.0)..=self.index(item.max.0) {
                for j in self.index(item.min.1)..=self.index(item.max.1) {
                    self.cells.entry((i, j)).or_default().push(k);
                }
            }
        }
    }

    /// Visits the items of the cells within `reach` of `p`, nearest cells first, until `visit`
    /// says to stop. Returns whether it did.
    fn walk(&self, p: (f64, f64), reach: f64, mut visit: impl FnMut(usize) -> bool) -> bool {
        let (x, y) = (self.index(p.0), self.index(p.1));
        let mut cell = |i: i64, j: i64| {
            self.cells
                .get(&(x.saturating_add(i), y.saturating_add(j)))
                .is_some_and(|items| items.iter().any(|&k| visit(k)))
        };
        // Past this many lookups it is cheaper to go through the items themselves.
        let mut lookups = self.cells.len().max(SMALL) as i64;
        let mut ring = 0;
        while ring as f64 <= (reach / self.cell).ceil() {
            lookups -= (8 * ring).max(1);
            if lookups < 0 {
                return self.items.iter().any(|&k| visit(k));
            }
            for j in -ring..=ring {
                let step = if j.abs() == ring { 1 } else { 2 * ring };
                let mut i = -ring;
                while i <= ring {
                    if cell(i, j) {
                        return true;
                    }
                    i += step.max(1);
                }
            }
            ring += 1;
        }
        false
    }
}

/// Half of a width, zero for a negative one.
pub(crate) fn half(width: Coord) -> f64 {
    width.max(0) as f64 / 2.0
}
