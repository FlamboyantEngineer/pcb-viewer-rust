//! Prisms over areas with their moments, the layers of a stack at their heights, and the copper in holes.

use super::Measurements;
use super::area::{Moments, Region, Xy};
use super::holes::{Bore, Opening};
use crate::board::{Board, EdgeContour, PlatedEdge, StackRegion};
use crate::geometry::{Coord, Point, Polygon, Shape};
use crate::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use crate::outline::DEFAULT_TOLERANCE;
use crate::plane2d::ring_part;
use crate::stackup::total_thickness;

/// A volume with its first and second moments, in powers of a millimetre.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Solid {
    pub volume: f64,
    /// The integrals of x, y and z.
    pub first: [f64; 3],
    /// The integrals of x², y², z², xy, xz and yz.
    pub second: [f64; 6],
}

impl Solid {
    /// The prism over an area from one height to a higher one.
    pub fn prism(m: Moments, [low, high]: [f64; 2]) -> Self {
        let height = high - low;
        let first = f64::midpoint(low, high) * height;
        Self {
            volume: m.area * height,
            first: [m.first[0] * height, m.first[1] * height, m.area * first],
            second: [
                m.second[0] * height,
                m.second[1] * height,
                m.area * (high.powi(3) - low.powi(3)) / 3.0,
                m.second[2] * height,
                m.first[0] * first,
                m.first[1] * first,
            ],
        }
    }

    /// Adds `factor` times another one. With a density as the factor the sum is a mass.
    pub fn add(&mut self, other: &Self, factor: f64) {
        self.volume += other.volume * factor;
        for (sum, value) in self.first.iter_mut().zip(other.first) {
            *sum += value * factor;
        }
        for (sum, value) in self.second.iter_mut().zip(other.second) {
            *sum += value * factor;
        }
    }

    /// The centre. `None` without a volume.
    pub fn center(&self) -> Option<[f64; 3]> {
        (self.volume > 0.0).then(|| self.first.map(|v| v / self.volume))
    }

    /// The inertia tensor about the centre: xx, yy, zz, xy, xz and yz, where the last three are minus the integrals of
    /// the products.
    pub fn inertia(&self) -> Option<[f64; 6]> {
        let c = self.center()?;
        let at = |k: usize, a: usize, b: usize| self.second[k] - self.volume * c[a] * c[b];
        let [xx, yy, zz] = [at(0, 0, 0), at(1, 1, 1), at(2, 2, 2)];
        Some([
            yy + zz,
            xx + zz,
            xx + yy,
            -at(3, 0, 1),
            -at(4, 0, 2),
            -at(5, 1, 2),
        ])
    }
}

/// The eigenvalues of a symmetric tensor `[xx, yy, zz, xy, xz, yz]`, the smallest first, and the unit vector of each.
/// The largest part of the first two vectors is positive, and the third follows from them by the right hand.
pub(super) fn principal(tensor: [f64; 6]) -> ([f64; 3], [[f64; 3]; 3]) {
    let [xx, yy, zz, xy, xz, yz] = tensor;
    let mut a = [[xx, xy, xz], [xy, yy, yz], [xz, yz, zz]];
    // Row k is the vector of a[k][k].
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let size = xx.abs().max(yy.abs()).max(zz.abs());
    // Jacobi rotations converge quadratically: a tensor of three rows needs fewer than ten rounds.
    for _ in 0..20 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q].abs() <= size * 1e-15 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = f64::copysign(1.0, theta) / (theta.abs() + theta.hypot(1.0));
            let c = 1.0 / t.hypot(1.0);
            let s = t * c;
            for row in &mut a {
                (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
            }
            for rows in [&mut a, &mut v] {
                let (from, to) = (rows[p], rows[q]);
                rows[p] = [0, 1, 2].map(|k| c * from[k] - s * to[k]);
                rows[q] = [0, 1, 2].map(|k| s * from[k] + c * to[k]);
            }
        }
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    let turned = |axis: [f64; 3]| {
        let largest = axis.into_iter().fold(0.0_f64, |most, v| {
            // A hair more, so that rounding does not choose between equal parts.
            if v.abs() > most.abs() + 1e-9 { v } else { most }
        });
        axis.map(|v| if largest < 0.0 { 0.0 - v } else { v })
    };
    let [x, y] = [turned(v[order[0]]), turned(v[order[1]])];
    let z = [
        x[1] * y[2] - x[2] * y[1],
        x[2] * y[0] - x[0] * y[2],
        x[0] * y[1] - x[1] * y[0],
    ];
    (order.map(|i| a[i][i]), [x, y, z])
}

/// A layer of a stack and where it lies.
pub(super) struct Slab<'a> {
    /// Its place in the list of the source.
    pub index: usize,
    pub entry: &'a StackEntry,
    /// Its thickness, millimetres. `None` when the source has none, also where the reader put one.
    pub thickness: Option<f64>,
    /// The heights of its lower and its upper face over the middle of the board, millimetres. `None` when a layer
    /// that lies between has no known thickness. Solder paste is not on a bare board and lifts nothing.
    pub heights: Option<[f64; 2]>,
    /// The next copper layers above and below, within the same stack.
    pub beside: [Option<Layer>; 2],
    /// Whether a dielectric, a bonding film or a stiffener lies directly on each face.
    pub is_enclosed: bool,
}

impl Slab<'_> {
    /// Whether a hole of this span goes through the layer. What lies outside the copper is passed by holes that start
    /// at that side of the board.
    pub fn is_passed(&self, span: LayerSpan) -> bool {
        if let Some(layer) = self.entry.layer.filter(|l| l.is_copper()) {
            return span.contains(layer);
        }
        self.ends().into_iter().all(|l| span.contains(l))
    }

    /// The copper layers above and below, or those of the two sides of the board.
    fn ends(&self) -> [Layer; 2] {
        let [above, below] = self.beside;
        [
            above.unwrap_or(Layer::TOP_COPPER),
            below.unwrap_or(Layer::BOTTOM_COPPER),
        ]
    }

    /// Whether the wall of a hole of this span is there after back drills over the spans in `removed`. The wall then ends
    /// at the last copper layer that it reaches.
    pub fn has_wall(&self, span: LayerSpan, removed: &[LayerSpan]) -> bool {
        let own = self.entry.layer.filter(|l| l.is_copper());
        let ends = own.map_or_else(|| self.ends(), |l| [l, l]);
        self.is_passed(span) && !removed.iter().any(|r| ends.iter().any(|&l| r.contains(l)))
    }
}

/// The layers of one stack from top to bottom, with the thickness that is known of each entry and the height of its
/// structural top face. Without that height the stack lies around height 0.
fn slabs(
    entries: &[StackEntry],
    known: impl Fn(usize) -> Option<Coord>,
    top: Option<Coord>,
) -> Vec<Slab<'_>> {
    let mm = |t: Coord| t as f64 / 1e6;
    let is_body = |e: &StackEntry| e.material.structural();
    let mut listed = entries.iter().enumerate();
    let is_placed =
        listed.all(|(i, e)| !is_body(e) || known(i).is_some()) && missing_dielectrics(entries) == 0;
    let body = entries.iter().filter(|e| is_body(e));
    let half = mm(total_thickness(body.map(|e| e.thickness))) / 2.0;
    let first = entries.iter().position(is_body).unwrap_or(entries.len());
    let last = entries.iter().rposition(is_body).unwrap_or(0);
    let is_paste = |e: &StackEntry| e.material == StackMaterial::SolderPaste;
    let rise = |e: &StackEntry| {
        if is_paste(e) {
            0.0
        } else {
            mm(e.thickness.max(0))
        }
    };
    let coats = entries.iter().take(first).map(rise);
    let mut height = top.map_or(half, mm) + coats.sum::<f64>();
    let copper = |e: &StackEntry| e.layer.filter(|l| l.is_copper());
    let is_filler = |e: &&StackEntry| is_body(e) && e.material != StackMaterial::Copper;
    let mut out = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let is_inside = index > first && index < last;
        let high = height;
        if is_body(entry) || !is_inside {
            height -= rise(entry);
        }
        let (above, below) = (&entries[..index], &entries[index + 1..]);
        // The other row of a foil and its plating is the layer itself.
        let is_beside =
            |e: &&StackEntry| is_body(e) && !copper(entry).is_some_and(|l| is_row_of(e, l));
        let neighbours = [
            above.iter().rev().find(is_beside),
            below.iter().find(is_beside),
        ];
        // A coating over another one needs the thickness of that.
        let carrier = if index < first {
            index + 1..first
        } else {
            last + 1..index
        };
        let mut carriers = entries
            .iter()
            .enumerate()
            .take(carrier.end)
            .skip(carrier.start);
        let is_carried = carriers.all(|(i, e)| is_paste(e) || known(i).is_some());
        out.push(Slab {
            index,
            entry,
            thickness: known(index).map(mm),
            heights: (is_placed && is_carried).then_some([height, high]),
            beside: [
                above.iter().rev().find_map(copper),
                below.iter().find_map(copper),
            ],
            is_enclosed: neighbours.iter().all(|n| n.is_some_and(|e| is_filler(&e))),
        });
    }
    out
}

/// Whether a stack-up lists copper, so that it is one of the source.
pub(super) fn has_stack(entries: &[StackEntry]) -> bool {
    entries.iter().any(|e| e.material == StackMaterial::Copper)
}

/// How often two copper layers of a stack-up follow each other with no dielectric, film or cover between them. The source
/// leaves something out there. Two rows of one layer are a foil and what is plated on it.
pub(super) fn missing_dielectrics<'a>(entries: impl IntoIterator<Item = &'a StackEntry>) -> usize {
    let mut count = 0;
    let mut above: Option<Option<Layer>> = None;
    for entry in entries {
        if entry.material == StackMaterial::Copper {
            let is_same = above.is_some_and(|l| l.is_some() && l == entry.layer);
            count += usize::from(above.is_some() && !is_same);
            above = Some(entry.layer);
        } else if entry.material.structural() || entry.material == StackMaterial::Coverlay {
            above = None;
        }
    }
    count
}

/// The areas with a stack of their own that replaces that of the board.
pub(super) fn regional_stacks(board: &Board) -> impl Iterator<Item = (usize, &StackRegion)> {
    let regions = board.stack_regions.iter().enumerate();
    regions.filter(|(_, r)| {
        let has_copper = |e: &StackEntry| e.layer.is_some_and(Layer::is_copper);
        r.layers.iter().any(has_copper)
    })
}

impl Measurements<'_> {
    /// The layers of the stack of the board, or of an area with a stack of its own, by index.
    pub(super) fn slabs(&self, region: Option<usize>) -> Vec<Slab<'_>> {
        let Some(index) = region else {
            return slabs(&self.source.stackup, |i| self.thickness_of(i), None);
        };
        let region = self.source.stack_regions.get(index);
        region.map_or_else(Vec::new, |r| {
            slabs(&r.layers, |i| thickness_in(r, i), Some(r.top))
        })
    }

    /// The copper of a layer as the stack-up of the source has it, millimetres. `None` without a thickness, and where areas
    /// with a stack of their own have another one. A foil and what is plated on it count together.
    pub(super) fn copper_thickness(&self, layer: Layer) -> Option<f64> {
        let whole = rows_thickness(&self.source.stackup, layer, |i| self.thickness_of(i))?;
        let mut others = regional_stacks(self.source).filter(|(_, r)| r.contains_layer(layer));
        others
            .all(|(_, r)| rows_thickness(&r.layers, layer, |i| thickness_in(r, i)) == Some(whole))
            .then_some(whole as f64 / 1e6)
    }
}

/// The thickness of a layer of an area with a stack of its own. `None` when the source has none.
pub(super) fn thickness_in(region: &StackRegion, entry: usize) -> Option<Coord> {
    let entry = region.layers.get(entry)?;
    Some(entry.thickness).filter(|&t| t > 0)
}

/// Whether an entry of a stack-up is copper of this layer. A foil and what is plated on it are two of them.
pub(super) fn is_row_of(entry: &StackEntry, layer: Layer) -> bool {
    entry.material == StackMaterial::Copper && entry.layer == Some(layer)
}

/// The thickness of all rows of a copper layer together. `None` without a row, and when that of one is unknown.
fn rows_thickness(
    entries: &[StackEntry],
    layer: Layer,
    known: impl Fn(usize) -> Option<Coord>,
) -> Option<Coord> {
    let rows = entries.iter().enumerate();
    let rows = rows.filter(|(_, e)| is_row_of(e, layer));
    let rows: Vec<Coord> = rows.map(|(i, _)| known(i)).collect::<Option<_>>()?;
    (!rows.is_empty()).then(|| total_thickness(rows))
}

/// The cross-section of a hole, from the wall of the laminate to its opening.
pub(super) struct Wall {
    /// What is cut from the laminate. At the size that the source gives when that before plating is unknown.
    pub outer: Region,
    /// What stays open inside the plating. `None` when the finished size is unknown.
    pub inner: Option<Region>,
    /// Whether the copper between the two is known. It is nothing in an unplated hole, and unknown where nothing says
    /// whether the hole is plated.
    pub is_known: bool,
}

impl Measurements<'_> {
    /// A hole at another width, nanometres wider or narrower than the source gives it by twice `more`.
    fn widened(&self, bore: &Bore, more: Coord) -> Region {
        let tolerance = self.options.tolerance;
        if more == 0 {
            return self.hole(bore).clone();
        }
        if bore.drill.slot_length.is_none() {
            let diameter = bore.drill.diameter.saturating_add(more.saturating_mul(2));
            return Region::circle(bore.center, diameter, tolerance);
        }
        let outline = Shape::Polygon(Polygon::simple(bore.contour.clone()));
        let band = Region::stroke(&outline, more.saturating_abs().saturating_mul(2), tolerance);
        let mut hole = self.hole(bore).clone();
        if more < 0 {
            return hole.less(&band);
        }
        hole.add(band);
        hole.merged()
    }

    /// The area of one of the openings of a hole.
    fn opened(&self, bore: &Bore, opening: Opening) -> Region {
        let width = (opening.width * 1e6).round() as Coord;
        self.widened(bore, (width - bore.drill.diameter) / 2)
    }

    /// The finished opening of a hole, and what a film of this thickness on its wall leaves of it. `None` when its size is
    /// unknown.
    pub(super) fn film(&self, bore: &Bore, thickness: Coord) -> Option<[Region; 2]> {
        let finished = self.finished(bore)?;
        let width = finished.width - 2.0 * thickness as f64 / 1e6;
        let left = if width > 0.0 {
            self.opened(bore, Opening { width, ..finished })
        } else {
            Region::default()
        };
        Some([self.opened(bore, finished), left])
    }

    /// The plating of a hole: what is between [`Self::drilled`] and [`Self::finished`].
    pub(super) fn wall(&self, bore: &Bore) -> Wall {
        let (drilled, finished) = (self.drilled(bore), self.finished(bore));
        let is_known = match self.hole_plating(bore) {
            None => false,
            Some(false) => true,
            // Equal sizes say nothing of the copper that is there.
            Some(true) => drilled
                .zip(finished)
                .is_some_and(|(d, f)| d.width > f.width),
        };
        Wall {
            outer: drilled.map_or_else(|| self.hole(bore).clone(), |o| self.opened(bore, o)),
            inner: finished.map(|o| self.opened(bore, o)),
            is_known,
        }
    }
}

/// The part of a contour that is plated, as a line. `None` when the board has no such contour, or its place on it is not
/// to be found.
pub(super) fn edge_path(measured: &Measurements<'_>, edge: &PlatedEdge) -> Option<Shape> {
    let board = measured.source;
    let contour = match edge.contour {
        EdgeContour::Outline(i) => board.outlines.get(i),
        EdgeContour::Cutout(i) => board.cutouts.get(i),
    }?;
    let nanometres = |p: Point| [p.x as f64, p.y as f64];
    let ring = contour.flatten(measured.options.tolerance).into_iter();
    let ring: Vec<Xy> = ring.map(nanometres).collect();
    let Some(ends) = edge.part else {
        return (ring.len() > 2).then(|| Shape::Polygon(Polygon::simple(contour.clone())));
    };
    let tolerance = DEFAULT_TOLERANCE as f64 + measured.options.tolerance;
    let path = ring_part(&ring, ends.map(nanometres), tolerance).ok()?;
    let rounded = |[x, y]: Xy| Point::new(x.round() as Coord, y.round() as Coord);
    Some(Shape::Polyline {
        points: path.into_iter().map(rounded).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Contour;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9 * b.abs().max(1.0)
    }

    /// PV-STAT-21.8: a plate that is turned has its axes along its sides, and its moments are those of the formula.
    #[test]
    fn a_turned_plate_has_its_axes_along_its_sides() {
        let corners = [(0.0, 0.0), (8.0, 6.0), (6.5, 8.0), (-1.5, 2.0)];
        let corners = corners.map(|(x, y)| Point::from_mm(x + 100.0, y + 50.0));
        let plate = Region::contour(&Contour::from_points(&corners), 1.0).merged();
        let solid = Solid::prism(plate.moments([90.0, 40.0]), [1.0, 3.0]);
        // 10 mm by 2.5 mm by 2 mm.
        assert!(near(solid.volume, 50.0));
        let center = solid.center().unwrap();
        assert!(near(center[0], 13.25) && near(center[1], 14.0) && near(center[2], 2.0));
        let (values, axes) = principal(solid.inertia().unwrap());
        let expected = [6.25 + 4.0, 100.0 + 4.0, 106.25].map(|v| v * 50.0 / 12.0);
        assert!(values.iter().zip(expected).all(|(a, b)| near(*a, b)));
        assert!(near(axes[0][0], 0.8) && near(axes[0][1], 0.6) && near(axes[0][2], 0.0));
        assert!(near(axes[2][2].abs(), 1.0), "{axes:?}");
    }

    /// PV-STAT-21.8: equal moments leave the axes of the board.
    #[test]
    fn a_tensor_without_products_keeps_its_axes() {
        let (values, axes) = principal([3.0, 1.0, 2.0, 0.0, 0.0, 0.0]);
        assert_eq!(values, [1.0, 2.0, 3.0]);
        assert_eq!(axes[..2], [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_eq!(principal([0.0; 6]).0, [0.0; 3]);
    }
}
