//! Boxes filed by place, to find what comes near something without asking everything.

use super::area::Xy;
use crate::plane2d::length;

/// `[min x, min y, max x, max y]` of some places. The minimum is above the maximum without one.
pub(super) fn bounds_of(places: impl IntoIterator<Item = Xy>) -> [f64; 4] {
    let none = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    places.into_iter().fold(none, |b, [x, y]| {
        [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
    })
}

/// The box around some boxes, as [`bounds_of`].
pub(super) fn around<'a>(boxes: impl IntoIterator<Item = &'a [f64; 4]>) -> [f64; 4] {
    boxes.into_iter().fold(bounds_of([]), |a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// How far two boxes are apart.
pub(super) fn box_gap(a: [f64; 4], b: [f64; 4]) -> f64 {
    let apart = |k: usize| (b[k] - a[k + 2]).max(a[k] - b[k + 2]).max(0.0);
    length([apart(0), apart(1)])
}

/// Whether two boxes meet, or come within `margin` of each other along both axes.
pub(super) fn is_near(a: [f64; 4], b: [f64; 4], margin: f64) -> bool {
    (0..2).all(|k| a[k] <= b[k + 2] + margin && a[k + 2] >= b[k] - margin)
}

/// How many boxes a node of the tree holds.
const FAN: usize = 8;

/// Boxes with their numbers in a tree by place. A row of boxes in one line, or a large one among small ones, does not
/// slow down the search.
pub(super) struct Boxes {
    /// The boxes themselves, then those around each [`FAN`] of the list before, up to one around all.
    levels: Vec<Vec<[f64; 4]>>,
    /// The numbers of the boxes in the first list.
    tags: Vec<usize>,
}

impl Boxes {
    /// Files boxes `[min x, min y, max x, max y]` with their numbers. Empty ones are left out.
    pub fn new(boxes: impl IntoIterator<Item = (usize, [f64; 4])>) -> Self {
        let filled = boxes
            .into_iter()
            .filter(|(_, b)| b[0] <= b[2] && b[1] <= b[3]);
        let mut sorted: Vec<(usize, [f64; 4])> = filled.collect();
        let middle = |b: &[f64; 4], k: usize| f64::midpoint(b[k], b[k + 2]);
        let by = |first: usize, second: usize| {
            move |(_, a): &(usize, [f64; 4]), (_, b): &(usize, [f64; 4])| {
                let order = middle(a, first).total_cmp(&middle(b, first));
                order.then(middle(a, second).total_cmp(&middle(b, second)))
            }
        };
        // Upright strips with about as many nodes in each as there are strips.
        sorted.sort_by(by(0, 1));
        let nodes = sorted.len().div_ceil(FAN);
        let strip = ((nodes as f64).sqrt().ceil() as usize).max(1) * FAN;
        for strip in sorted.chunks_mut(strip) {
            strip.sort_by(by(1, 0));
        }
        let (tags, mut last): (Vec<usize>, Vec<[f64; 4]>) = sorted.into_iter().unzip();
        let mut levels = Vec::new();
        while last.len() > 1 {
            let next = last.chunks(FAN).map(around).collect();
            levels.push(std::mem::replace(&mut last, next));
        }
        levels.push(last);
        Self { levels, tags }
    }

    /// The boxes of a level that a node one level above holds, with their places.
    fn within(&self, level: usize, node: usize) -> impl Iterator<Item = (usize, &[f64; 4])> {
        let all = self.levels.get(level).map_or(&[][..], Vec::as_slice);
        let boxes = all.iter().enumerate();
        boxes.skip(node * FAN).take(FAN)
    }

    /// The numbers of the boxes that come within `margin` of `box_`, in their order.
    pub fn near(&self, box_: [f64; 4], margin: f64) -> impl Iterator<Item = usize> + use<> {
        let mut found = Vec::new();
        self.visit(box_, margin, |i| found.push(i));
        found.sort_unstable();
        found.into_iter()
    }

    /// Calls `visit` with the numbers of the boxes that come within `margin` of `box_`, in no order.
    pub fn visit(&self, box_: [f64; 4], margin: f64, mut visit: impl FnMut(usize)) {
        self.any(box_, margin, |i| {
            visit(i);
            false
        });
    }

    /// Whether `is_it` holds for the number of one of the boxes that come within `margin` of `box_`.
    pub fn any(&self, box_: [f64; 4], margin: f64, mut is_it: impl FnMut(usize) -> bool) -> bool {
        // The highest level has one node at most.
        let mut open = vec![(self.levels.len() - 1, 0)];
        while let Some((level, node)) = open.pop() {
            let boxes = self.within(level, node);
            for (i, _) in boxes.filter(|(_, b)| is_near(**b, box_, margin)) {
                match level.checked_sub(1) {
                    Some(below) => open.push((below, i)),
                    None if self.tags.get(i).is_some_and(|&tag| is_it(tag)) => return true,
                    None => {}
                }
            }
        }
        false
    }

    /// The box that `measure` finds nearest to `box_`, no further than `limit`, and what it says of it: the distance,
    /// which is not below that of the box, and something more. It gets the number of a box and the least distance up to
    /// then, and answers `None` for a box that does not count or is further away. Of equal ones the first number wins.
    pub fn nearest<T>(
        &self,
        box_: [f64; 4],
        limit: f64,
        mut measure: impl FnMut(usize, f64) -> Option<(f64, T)>,
    ) -> Option<(usize, f64, T)> {
        let mut best: Option<(usize, f64, T)> = None;
        let mut reach = limit;
        let mut open = vec![(0.0, self.levels.len() - 1, 0)];
        let mut inside: Vec<(f64, usize)> = Vec::new();
        while let Some((gap, level, node)) = open.pop() {
            if gap > reach {
                continue;
            }
            let boxes = self.within(level, node);
            inside.clear();
            inside.extend(boxes.map(|(i, b)| (box_gap(box_, *b), i)));
            inside.sort_by(|a, b| a.0.total_cmp(&b.0));
            if let Some(below) = level.checked_sub(1) {
                // The nearest one is taken first.
                let nodes = inside.iter().rev().filter(|(gap, _)| *gap <= reach);
                open.extend(nodes.map(|&(gap, i)| (gap, below, i)));
                continue;
            }
            for &(gap, i) in &inside {
                let Some(&tag) = self.tags.get(i).filter(|_| gap <= reach) else {
                    continue;
                };
                let Some((width, more)) = measure(tag, reach).filter(|(w, _)| *w <= reach) else {
                    continue;
                };
                let is_nearer = |b: &(usize, f64, T)| width < b.1 || (width <= b.1 && tag < b.0);
                if best.as_ref().is_none_or(is_nearer) {
                    reach = width;
                    best = Some((tag, width, more));
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-STAT-13.7: a search finds the same boxes as a look at each of them, whatever their sizes.
    #[test]
    fn a_search_finds_every_box_that_is_near() {
        let boxes: Vec<[f64; 4]> = (0..400_u32)
            .map(|i| {
                let [x, y] = [i * 37 % 101, i * 53 % 97].map(f64::from);
                let size = if i % 50 == 0 { 60.0 } else { f64::from(i % 7) };
                [x, y, x + size, y + size / 2.0]
            })
            .collect();
        let filed = Boxes::new(boxes.iter().copied().enumerate());
        for (place, margin) in [([50.0, 50.0, 52.0, 51.0], 0.0), ([0.0, 0.0, 9.0, 0.0], 3.0)] {
            let mut found: Vec<usize> = filed.near(place, margin).collect();
            found.sort_unstable();
            let expected: Vec<usize> = (0..400)
                .filter(|&i| is_near(boxes[i], place, margin))
                .collect();
            assert_eq!(found, expected);
            assert_ne!(found, [0_usize; 0]);
        }
        // The nearest of the odd ones, by a look at each.
        for place in [[50.0, 50.0, 52.0, 51.0], [-9.0, 3.0, -8.0, 200.0]] {
            let measure = |i: usize, _: f64| (i % 2 == 1).then(|| (box_gap(place, boxes[i]), i));
            let found = filed.nearest(place, 1e9, measure).unwrap();
            let gaps = (0..400).filter_map(|i| measure(i, 0.0));
            let least = gaps.reduce(|a, b| if b.0 < a.0 { b } else { a }).unwrap();
            assert_eq!(found, (least.1, least.0, least.1));
            assert_eq!(filed.nearest(place, least.0 - 0.1, measure), None);
        }
        assert_eq!(
            Boxes::new([(0, bounds_of([]))]).near([0.0; 4], 9.0).count(),
            0
        );
    }
}
