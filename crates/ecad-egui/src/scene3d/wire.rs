//! Component models as the edges of their triangles.

/// Index pairs of the edges of `indices`' triangles. An edge that two triangles share by its
/// vertices is there once.
pub(super) fn edges(indices: &[u32]) -> Vec<u32> {
    let mut pairs: Vec<[u32; 2]> = Vec::with_capacity(indices.len());
    for &[a, b, c] in indices.as_chunks::<3>().0 {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            pairs.push([from.min(to), from.max(to)]);
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs.into_flattened()
}

/// Each edge of each triangle with the number of the triangle, those of one edge one after the other.
pub(crate) fn shared_edges(indices: &[u32]) -> Vec<([u32; 2], u32)> {
    let mut edges = Vec::with_capacity(indices.len());
    for (t, &[a, b, c]) in indices.as_chunks::<3>().0.iter().enumerate() {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            edges.push(([from.min(to), from.max(to)], t as u32));
        }
    }
    edges.sort_unstable();
    edges
}

/// The sRGB colour of the lines of a material: its own, moved half way to white, or to black on a
/// light background. Most bodies are black, and would not show on a dark one.
pub(super) fn ink([r, g, b, _]: [f32; 4], background: [f32; 3]) -> [f32; 3] {
    let [red, green, blue] = background;
    let light = 0.2126 * red + 0.7152 * green + 0.0722 * blue > 0.5;
    let toward = if light { 0.0 } else { 1.0 };
    [r, g, b].map(|v| f32::midpoint(v, toward))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_edge_is_drawn_once() {
        // A square of two triangles has four sides and a diagonal.
        assert_eq!(edges(&[0, 1, 2, 2, 3, 0]), [0, 1, 0, 2, 0, 3, 1, 2, 2, 3],);
        assert_eq!(edges(&[]), [0; 0]);
    }

    #[test]
    fn lines_stand_out_from_the_background() {
        let sum = |c: [f32; 3]| c.iter().sum::<f32>();
        let (black, white) = ([0.05, 0.05, 0.05, 1.0], [0.95, 0.95, 0.95, 1.0]);
        for body in [black, white] {
            assert!(sum(ink(body, [0.1; 3])) > 1.5, "on a dark background");
            assert!(sum(ink(body, [0.95; 3])) < 1.5, "on a light background");
        }
    }
}
