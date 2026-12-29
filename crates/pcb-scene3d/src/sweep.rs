//! Which of many boxes come near each other.

/// A box in a plane: its lowest x and y, then its highest.
pub(crate) type Flat = [f64; 4];

/// The box around boxes.
pub(crate) fn hull(boxes: impl Iterator<Item = Flat>) -> Option<Flat> {
    boxes.reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// Calls `meet` once for every two boxes that are no farther apart than `reach` along either axis,
/// in no particular order.
///
/// The plane is cut into strips and each strip is swept on its own, so that boxes at the two ends of
/// a column are not compared.
pub(crate) fn sweep(boxes: &[Flat], reach: f64, mut meet: impl FnMut(usize, usize)) {
    let spread = |k: usize| {
        let low = boxes.iter().map(|b| b[k]).fold(f64::INFINITY, f64::min);
        let high = boxes.iter().map(|b| b[k + 2]);
        (low, high.fold(f64::NEG_INFINITY, f64::max) - low)
    };
    let (of_x, of_y) = (spread(0), spread(1));
    let (along, across, (low, wide)) = if of_y.1 > of_x.1 {
        (1, 0, of_x)
    } else {
        (0, 1, of_y)
    };
    // No thinner than the boxes are on average, so that each is in few strips.
    let count = boxes.len() as f64;
    let thick = boxes.iter().map(|b| b[across + 2] - b[across]).sum::<f64>() / count + reach;
    let strip = (wide / (count.sqrt() / 2.0)).max(thick);
    let strip_of = |v: f64| {
        if strip > 0.0 {
            ((v - low) / strip) as usize
        } else {
            0
        }
    };
    let mut entries: Vec<(usize, f64, usize)> = Vec::with_capacity(boxes.len() * 2);
    for (i, b) in boxes.iter().enumerate() {
        let strips = strip_of(b[across])..=strip_of(b[across + 2] + reach);
        entries.extend(strips.map(|strip| (strip, b[along], i)));
    }
    entries.sort_unstable_by(|a, b| (a.0.cmp(&b.0)).then(a.1.total_cmp(&b.1)));
    for (at, &(strip, _, i)) in entries.iter().enumerate() {
        let a = &boxes[i];
        for &(other, from, j) in &entries[at + 1..] {
            if other != strip || from > a[along + 2] + reach {
                break;
            }
            let b = &boxes[j];
            // Two boxes that share several strips meet in the first of them.
            if a[across] <= b[across + 2] + reach
                && b[across] <= a[across + 2] + reach
                && strip_of(a[across].max(b[across])) == strip
            {
                meet(i, j);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-SOLID-5.1
    #[test]
    fn a_sweep_gives_every_two_near_boxes_once() {
        let mut seed = 3_u64;
        let mut next = |below: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) % below) as f64
        };
        for (round, reach) in [(0, 0.0), (1, 0.0), (2, 1.0), (3, 2.5), (4, 0.0)] {
            // Whole numbers, so that many boxes touch; a few are as long as the field, and in the
            // last round all are in one point.
            let mut boxes: Vec<Flat> = Vec::new();
            for k in 0..if round == 4 { 5 } else { 300 } {
                let field = [[90, 90], [400, 20], [15, 700], [60, 60], [1, 1]][round];
                let [x, y] = field.map(&mut next);
                let [w, h] = match k % 40 {
                    _ if round == 4 => [0.0; 2],
                    0 => [300.0, 1.0],
                    1 => [1.0, 300.0],
                    _ => [next(5), next(5)],
                };
                boxes.push([x, y, x + w, y + h]);
            }
            let mut found = Vec::new();
            sweep(&boxes, reach, |i, j| found.push((i.min(j), i.max(j))));
            found.sort_unstable();
            let mut all = Vec::new();
            for (i, a) in boxes.iter().enumerate() {
                for (j, b) in boxes.iter().enumerate().skip(i + 1) {
                    if (0..2).all(|k| a[k] <= b[k + 2] + reach && b[k] <= a[k + 2] + reach) {
                        all.push((i, j));
                    }
                }
            }
            assert_eq!(found, all, "{round}");
        }
        sweep(&[], 1.0, |_, _| panic!("there are no boxes"));
    }
}
