//! The electric field around tracks in a plane across them, by finite volumes.
//!
//! The grid is fine at the edges of the copper, where the field is strongest, and grows from there. The energy of the
//! field gives the capacitance. Two grids, one twice as fine as the other, give the value for an endless one.

/// Permittivity of vacuum times the speed of light: the admittance of free space, in siemens.
const FREE_SPACE: f64 = 1.0 / 376.730_313_668;
/// How far the space beside and over the tracks goes, in heights and widths.
const FAR: f64 = 20.0;
/// Cells at the edge of the copper in the smallest size of the copper, and the growth from there: for the two grids.
const GRIDS: [(f64, f64); 2] = [(3.0, 0.4), (6.0, 0.2)];
/// The error falls with this factor from one grid to the next: with the power 4/3 of the cell size, as at the corner
/// of a square conductor.
const GAIN: f64 = 2.519_842_099_789_746;

/// A rectangle of copper at 1 V, or of ground copper on the same layer.
#[derive(Clone, Copy)]
pub(super) struct Strip {
    pub from: f64,
    pub to: f64,
    pub ground: bool,
}

/// The half right of the middle. Lengths are in micrometres, `y` is 0 at the lower side of the tracks and grows upwards.
pub(super) struct Section<'a> {
    /// The copper on the layer of the track.
    pub strips: &'a [Strip],
    /// Thickness of the tracks.
    pub thickness: f64,
    /// Where the plane below is.
    pub bottom: f64,
    /// Where the plane above is.
    pub top: Option<f64>,
    /// Heights where the material changes.
    pub levels: &'a [f64],
    /// Places beside the tracks where it changes.
    pub sides: &'a [f64],
    /// The permittivity at a place.
    pub permittivity: &'a dyn Fn(f64, f64) -> f64,
    /// What is at the middle: a wall at 0 V, as between two tracks of opposite voltage, or a mirror.
    pub wall: bool,
}

/// Capacitances per length over that of vacuum: with the materials, and with air in their place.
#[derive(Clone, Copy)]
pub(super) struct Capacitance {
    pub filled: f64,
    pub empty: f64,
}

impl Capacitance {
    pub fn ohms(self) -> f64 {
        1.0 / (FREE_SPACE * (self.filled * self.empty).sqrt())
    }

    pub fn permittivity(self) -> f64 {
        self.filled / self.empty
    }
}

impl Section<'_> {
    pub fn capacitance(&self) -> Capacitance {
        let air = |_: f64, _: f64| 1.0;
        let exact = |permittivity: &dyn Fn(f64, f64) -> f64| {
            let [coarse, fine] =
                GRIDS.map(|(cells, growth)| self.energy(cells, growth, permittivity));
            fine + (fine - coarse) / (GAIN - 1.0)
        };
        Capacitance {
            filled: exact(self.permittivity),
            empty: exact(&air),
        }
    }

    /// Twice the energy of the field at 1 V, over the permittivity of vacuum.
    fn energy(&self, cells: f64, growth: f64, permittivity: &dyn Fn(f64, f64) -> f64) -> f64 {
        let (xs, ys) = self.grid(cells, growth);
        let (columns, rows) = (xs.len(), ys.len());
        let half = |at: &[f64], i: usize| {
            let before = i.checked_sub(1).map_or(0.0, |b| at[i] - at[b]);
            let after = at.get(i + 1).map_or(0.0, |next| next - at[i]);
            [before / 2.0, after / 2.0]
        };
        let voltage = |i: usize, j: usize| {
            let (x, y) = (xs[i], ys[j]);
            if j == 0 || j + 1 == rows || self.wall && i == 0 {
                return Some(0.0);
            }
            let within = |strip: &&Strip| strip.from <= x && x <= strip.to;
            let strip = self.strips.iter().find(within)?;
            (0.0..=self.thickness)
                .contains(&y)
                .then_some(if strip.ground { 0.0 } else { 1.0 })
        };
        // Between a place and the next one to the right, and the next one above.
        let flows = |i: usize, j: usize| {
            let middle = |at: &[f64], i: usize| f64::midpoint(at[i], at[i + 1]);
            let right = (i + 1 < columns).then(|| {
                let [below, above] = half(&ys, j);
                let x = middle(&xs, i);
                let lower = if below > 0.0 {
                    below * permittivity(x, ys[j] - below)
                } else {
                    0.0
                };
                let upper = if above > 0.0 {
                    above * permittivity(x, ys[j] + above)
                } else {
                    0.0
                };
                (lower + upper) / (xs[i + 1] - xs[i])
            });
            let up = (j + 1 < rows).then(|| {
                let [left, right] = half(&xs, i);
                let y = middle(&ys, j);
                let before = if left > 0.0 {
                    left * permittivity(xs[i] - left, y)
                } else {
                    0.0
                };
                let after = if right > 0.0 {
                    right * permittivity(xs[i] + right, y)
                } else {
                    0.0
                };
                (before + after) / (ys[j + 1] - ys[j])
            });
            [right, up]
        };
        let mut system = Banded::new(columns * rows, rows);
        let mut links = Vec::with_capacity(columns * rows * 2);
        let mut volts = Vec::with_capacity(columns * rows);
        for i in 0..columns {
            for j in 0..rows {
                volts.push(voltage(i, j));
                let [right, up] = flows(i, j);
                let node = i * rows + j;
                links.extend(right.map(|flow| (node, node + rows, flow)));
                links.extend(up.map(|flow| (node, node + 1, flow)));
            }
        }
        for (node, volt) in volts.iter().enumerate() {
            if let Some(volt) = *volt {
                system.fix(node, volt);
            }
        }
        for &(a, b, flow) in &links {
            match (volts[a], volts[b]) {
                (None, None) => system.join(a, b, flow),
                (Some(volt), None) => system.pull(b, flow, volt),
                (None, Some(volt)) => system.pull(a, flow, volt),
                (Some(_), Some(_)) => {}
            }
        }
        let volts = system.solve();
        let energy = |&(a, b, flow): &(usize, usize, f64)| flow * (volts[a] - volts[b]).powi(2);
        links.iter().map(energy).sum()
    }

    fn grid(&self, cells: f64, growth: f64) -> (Vec<f64>, Vec<f64>) {
        let edges: Vec<f64> = self
            .strips
            .iter()
            .flat_map(|s| [s.from, s.to])
            .filter(|&x| x > 0.0)
            .collect();
        let last = edges.iter().copied().fold(0.0, f64::max);
        let reach = self
            .top
            .unwrap_or(0.0)
            .max(-self.bottom)
            .max(self.thickness);
        let far = FAR * (reach + last);
        let mut smallest = self.thickness.min(reach);
        let mut before = 0.0;
        for &edge in &edges {
            if edge - before > 1e-6 {
                smallest = smallest.min(edge - before);
            }
            before = edge;
        }
        let size = (smallest / cells).max(reach / 2000.0);
        let mut xs = vec![0.0, last + far];
        xs.extend(edges.iter().chain(self.sides).filter(|x| **x > 0.0));
        let mut ys = vec![self.bottom, 0.0, self.thickness, self.top.unwrap_or(far)];
        ys.extend(self.levels);
        (
            graded(xs, &edges, size, growth),
            graded(ys, &[0.0, self.thickness], size, growth),
        )
    }
}

/// Lines through all of `stops`, `size` apart at the places `fine` and further apart with the distance from them.
fn graded(mut stops: Vec<f64>, fine: &[f64], size: f64, growth: f64) -> Vec<f64> {
    const SAMPLES: usize = 64;
    stops.sort_by(f64::total_cmp);
    stops.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let step = |at: f64| {
        let near = fine
            .iter()
            .map(|f| (f - at).abs())
            .fold(f64::INFINITY, f64::min);
        size + growth * near
    };
    let mut out: Vec<f64> = stops.first().copied().into_iter().collect();
    for ends in stops.windows(2) {
        let (from, length) = (ends[0], ends[1] - ends[0]);
        // The density of lines is greatest near the ends, so are the samples.
        let place = |k: usize| {
            let part = k as f64 / SAMPLES as f64;
            from + length * (1.0 - (std::f64::consts::PI * part).cos()) / 2.0
        };
        let mut count = vec![0.0];
        for k in 0..SAMPLES {
            let (a, b) = (place(k), place(k + 1));
            let sum = count[k] + (b - a) / step(f64::midpoint(a, b));
            count.push(sum);
        }
        let total = count[SAMPLES];
        let cells = total.ceil().max(2.0);
        let mut k = 0;
        for line in 1..cells as usize {
            let wanted = total * line as f64 / cells;
            while count[k + 1] < wanted {
                k += 1;
            }
            let part = (wanted - count[k]) / (count[k + 1] - count[k]);
            out.push(place(k) + part * (place(k + 1) - place(k)));
        }
        out.push(ends[1]);
    }
    out
}

/// A symmetric system of equations whose numbers are all near the diagonal.
struct Banded {
    band: usize,
    /// Row by row, `band` numbers left of the diagonal and the diagonal.
    numbers: Vec<f64>,
    right: Vec<f64>,
}

impl Banded {
    fn new(size: usize, band: usize) -> Self {
        Self {
            band,
            numbers: vec![0.0; size * (band + 1)],
            right: vec![0.0; size],
        }
    }

    fn diagonal(&mut self, row: usize) -> &mut f64 {
        &mut self.numbers[row * (self.band + 1) + self.band]
    }

    fn fix(&mut self, row: usize, value: f64) {
        *self.diagonal(row) = 1.0;
        self.right[row] = value;
    }

    fn join(&mut self, a: usize, b: usize, flow: f64) {
        *self.diagonal(a) += flow;
        *self.diagonal(b) += flow;
        self.numbers[b * (self.band + 1) + self.band + a - b] -= flow;
    }

    fn pull(&mut self, row: usize, flow: f64, value: f64) {
        *self.diagonal(row) += flow;
        self.right[row] += flow * value;
    }

    /// Cholesky's method: the numbers become the lower triangle, then both triangles are solved.
    fn solve(mut self) -> Vec<f64> {
        let (band, width) = (self.band, self.band + 1);
        for row in 0..self.right.len() {
            let (above, rest) = self.numbers.split_at_mut(row * width);
            let own = &mut rest[..width];
            for column in row.saturating_sub(band)..row {
                let place = band + column - row;
                let other = &above[column * width..(column + 1) * width];
                // The columns that both rows have.
                let sum = dot(&own[..place], &other[band - place..band]);
                own[place] = (own[place] - sum) / other[band];
            }
            let sum = dot(&own[..band], &own[..band]);
            own[band] = (own[band] - sum).sqrt();
        }
        let mut out = self.right;
        for row in 0..out.len() {
            let first = row.saturating_sub(band);
            let own = &self.numbers[row * width..(row + 1) * width];
            let sum = dot(&own[band + first - row..band], &out[first..row]);
            out[row] = (out[row] - sum) / own[band];
        }
        for row in (0..out.len()).rev() {
            let own = &self.numbers[row * width..(row + 1) * width];
            let value = out[row] / own[band];
            out[row] = value;
            let first = row.saturating_sub(band);
            for (to, number) in out[first..row]
                .iter_mut()
                .zip(&own[band + first - row..band])
            {
                *to -= number * value;
            }
        }
        out
    }
}

/// The sum of products, eight at a time so that the compiler can use vector instructions.
fn dot(a: &[f64], b: &[f64]) -> f64 {
    let (wide_a, rest_a) = a.as_chunks::<8>();
    let (wide_b, rest_b) = b.as_chunks::<8>();
    let mut sums = [0.0; 8];
    for (a, b) in wide_a.iter().zip(wide_b) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += a * b;
        }
    }
    let rest: f64 = rest_a.iter().zip(rest_b).map(|(a, b)| a * b).sum();
    sums.iter().sum::<f64>() + rest
}
