//! Joins loose line pieces into lines. Piece `k` has the ends `2 * k` and `2 * k + 1`.

/// For each end the end of another piece that continues it.
pub(crate) type Mates = Vec<Option<usize>>;

/// Joins ends with the same key, two by two.
pub(crate) fn join_equal<K: Ord>(keys: &[K]) -> Mates {
    let mut mates = vec![None; keys.len()];
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by_key(|&e| (&keys[e], e));
    let mut rest = order.as_slice();
    while let [a, b, tail @ ..] = rest {
        if keys[*a] == keys[*b] && a / 2 != b / 2 {
            mates[*a] = Some(*b);
            mates[*b] = Some(*a);
            rest = tail;
        } else {
            rest = &rest[1..];
        }
    }
    mates
}

/// Joins each end that is still loose to the nearest loose end within `reach`.
pub(crate) fn join_near(points: &[[f64; 2]], reach: f64, mates: &mut Mates) {
    let cell = |e: usize| points[e].map(|v| (v / reach).floor() as i64);
    let mut loose: Vec<([i64; 2], usize)> = (0..points.len())
        .filter(|&e| mates[e].is_none())
        .map(|e| (cell(e), e))
        .collect();
    loose.sort_unstable();
    for &([x, y], end) in &loose {
        if mates[end].is_some() {
            continue;
        }
        let mut best: Option<(f64, usize)> = None;
        for column in [x.saturating_sub(1), x, x.saturating_add(1)] {
            let low = [column, y.saturating_sub(1)];
            let high = [column, y.saturating_add(1)];
            let first = loose.partition_point(|(c, _)| *c < low);
            for &(_, other) in loose[first..].iter().take_while(|(c, _)| *c <= high) {
                let [dx, dy] = [0, 1].map(|k| points[end][k] - points[other][k]);
                let far = dx.hypot(dy);
                let free = mates[other].is_none() && other / 2 != end / 2;
                if free && far <= reach && best.is_none_or(|(d, _)| far < d) {
                    best = Some((far, other));
                }
            }
        }
        if let Some((_, other)) = best {
            mates[end] = Some(other);
            mates[other] = Some(end);
        }
    }
}

/// Leaves out points equal to the one before, and the last of a closed line when it is the first.
pub(crate) fn tidy<P: PartialEq>(points: &mut Vec<P>, closed: bool) {
    points.dedup();
    if closed && points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
}

/// The lines, each as the ends along it, and whether it comes back to its start. A closed line
/// does not repeat its first point. Between joined ends only one of the two is listed.
pub(crate) fn walk(mates: &Mates) -> Vec<(Vec<usize>, bool)> {
    let mut seen = vec![false; mates.len() / 2];
    let mut lines = Vec::new();
    let mut follow = |start: usize, closed: bool| {
        if seen[start / 2] {
            return;
        }
        let mut line = vec![start];
        let mut end = start;
        loop {
            seen[end / 2] = true;
            let far = end ^ 1;
            match mates[far] {
                Some(next) if !seen[next / 2] => {
                    line.push(next);
                    end = next;
                }
                Some(_) => break,
                None => {
                    line.push(far);
                    break;
                }
            }
        }
        lines.push((line, closed));
    };
    for end in (0..mates.len()).filter(|&e| mates[e].is_none()) {
        follow(end, false);
    }
    // What is left has no loose end.
    for piece in 0..mates.len() / 2 {
        follow(2 * piece, true);
    }
    lines
}
