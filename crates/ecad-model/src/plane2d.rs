//! Points and vectors in a plane as `[f64; 2]`, in any unit: distances, nearest points, boxes, areas and tests with rings.
//!
//! For the integer [`Point`](crate::Point) there are [`Point::distance`](crate::Point::distance),
//! [`Point::distance_to_segment`](crate::Point::distance_to_segment),
//! [`signed_area`](crate::geometry::signed_area) and [`point_in_polygon`](crate::outline::point_in_polygon).
//!
//! A ring is a closed line of points that does not repeat its first point at the end.
//!
//! ```
//! use ecad_model::plane2d::{between, nearest_on, ring_area, ring_contains};
//! let ring = [[0.0, 0.0], [4.0, 0.0], [4.0, 2.0], [0.0, 2.0]];
//! assert_eq!(ring_area(&ring), 8.0);
//! assert!(ring_contains(&ring, [1.0, 1.0]));
//! assert_eq!(nearest_on([ring[0], ring[1]], [3.0, 5.0]), [3.0, 0.0]);
//! assert_eq!(between([ring[0], ring[2]], [ring[1], ring[3]]), [[2.0, 1.0]; 2]);
//! ```

/// A point or a vector.
pub type Xy = [f64; 2];

/// The vector `a - b`.
pub fn less(a: Xy, b: Xy) -> Xy {
    [a[0] - b[0], a[1] - b[1]]
}

/// The point `t` times the vector `d` away from `a`.
pub fn along(a: Xy, d: Xy, t: f64) -> Xy {
    [a[0] + d[0] * t, a[1] + d[1] * t]
}

/// The scalar product.
pub fn dot(a: Xy, b: Xy) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

/// The third coordinate of the vector product, positive when `b` is to the left of `a`.
pub fn cross(a: Xy, b: Xy) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// The length of a vector as the root of its square, many times quicker than [`distance`]. The two can differ in the
/// last digit.
pub fn length(a: Xy) -> f64 {
    dot(a, a).sqrt()
}

/// How far two points are apart, with [`f64::hypot`].
pub fn distance(a: Xy, b: Xy) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The lowest and the highest corner of the box around points. Without points it is the wrong way round, from infinity
/// to minus infinity.
pub fn bounds(points: impl IntoIterator<Item = Xy>) -> [Xy; 2] {
    let none = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
    points.into_iter().fold(none, |[low, high], p| {
        [
            [low[0].min(p[0]), low[1].min(p[1])],
            [high[0].max(p[0]), high[1].max(p[1])],
        ]
    })
}

/// The point of the segment that is nearest to `p`.
pub fn nearest_on([a, b]: [Xy; 2], p: Xy) -> Xy {
    let d = less(b, a);
    let square = dot(d, d);
    if square == 0.0 {
        return a;
    }
    along(a, d, (dot(less(p, a), d) / square).clamp(0.0, 1.0))
}

/// The nearest points of two segments, first that of `s`. They are the same point where the two cross.
pub fn between(s: [Xy; 2], t: [Xy; 2]) -> [Xy; 2] {
    let (d, e) = (less(s[1], s[0]), less(t[1], t[0]));
    let start = less(t[0], s[0]);
    // Not a number or infinite for parallel lines, which is in no range.
    let [u, v] = [e, d].map(|way| cross(start, way) / cross(d, e));
    let unit = 0.0..=1.0;
    if unit.contains(&u) && unit.contains(&v) {
        return [along(s[0], d, u); 2];
    }
    let gap = |[a, b]: &[Xy; 2]| length(less(*b, *a));
    let ours = s.map(|p| [p, nearest_on(t, p)]);
    let theirs = t.map(|p| [nearest_on(s, p), p]);
    let ends = ours.into_iter().chain(theirs);
    let nearest = ends.min_by(|a, b| gap(a).total_cmp(&gap(b)));
    nearest.unwrap_or([s[0], t[0]])
}

/// Whether the edge from `a` to `b` crosses the ray that runs from `p` in the direction of X. The same edge the other
/// way round can give another answer for a `p` within rounding of it.
pub fn crosses_right_of([a, b]: [Xy; 2], p: Xy) -> bool {
    (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
}

/// Whether `p` is inside a ring by the even-odd rule. Each edge is taken from its point to the next one in
/// [`crosses_right_of`].
pub fn ring_contains(ring: &[Xy], p: Xy) -> bool {
    let next = ring.iter().cycle().skip(1);
    let edges = ring.iter().zip(next);
    edges.fold(false, |inside, (a, b)| {
        inside ^ crosses_right_of([*a, *b], p)
    })
}

/// The signed area of a ring, positive when it runs counter-clockwise. It is summed up from the origin, so a small ring
/// far away from there loses digits.
pub fn ring_area(ring: &[Xy]) -> f64 {
    let next = ring.iter().cycle().skip(1);
    let edges = ring.iter().zip(next);
    edges.fold(0.0, |sum, (a, b)| sum + cross(*a, *b)) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_points_of_segments_are_ends_feet_or_the_crossing() {
        let flat = [[0.0, 0.0], [10.0, 0.0]];
        assert_eq!(nearest_on(flat, [3.0, 4.0]), [3.0, 0.0]);
        assert_eq!(nearest_on(flat, [-3.0, 4.0]), [0.0, 0.0]);
        assert_eq!(nearest_on([[1.0, 2.0]; 2], [9.0, 9.0]), [1.0, 2.0]);
        assert_eq!(
            between(flat, [[4.0, 2.0], [4.0, 9.0]]),
            [[4.0, 0.0], [4.0, 2.0]]
        );
        assert_eq!(
            between([[13.0, 4.0], [20.0, 9.0]], flat),
            [[13.0, 4.0], [10.0, 0.0]]
        );
        assert_eq!(between(flat, [[4.0, -1.0], [4.0, 1.0]]), [[4.0, 0.0]; 2]);
        // Parallel lines have no crossing.
        assert_eq!(
            between(flat, [[2.0, 1.0], [5.0, 1.0]]),
            [[2.0, 0.0], [2.0, 1.0]]
        );
        assert_eq!(distance([13.0, 4.0], [10.0, 0.0]), 5.0);
        assert_eq!(length([3.0, -4.0]), 5.0);
    }

    #[test]
    fn a_box_holds_all_points_and_is_empty_without_one() {
        let points = [[1.0, 5.0], [3.0, -2.0], [2.0, 9.0]];
        assert_eq!(bounds(points), [[1.0, -2.0], [3.0, 9.0]]);
        let [low, high] = bounds([]);
        assert!(low[0] > high[0] && low[1] > high[1]);
    }

    #[test]
    fn a_ring_has_an_area_and_an_inside() {
        // A square with a notch from above.
        let ring = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [2.0, 1.0], [0.0, 4.0]];
        assert_eq!(ring_area(&ring), 10.0);
        let back: Vec<Xy> = ring.into_iter().rev().collect();
        assert_eq!(ring_area(&back), -10.0);
        for (p, inside) in [
            ([2.0, 0.5], true),
            ([0.5, 3.0], true),
            ([2.0, 3.0], false),
            ([5.0, 1.0], false),
        ] {
            assert_eq!(ring_contains(&ring, p), inside, "{p:?}");
            assert_eq!(ring_contains(&back, p), inside, "{p:?}");
        }
        assert_eq!((ring_area(&[]), ring_contains(&[], [0.0; 2])), (0.0, false));
    }
}
