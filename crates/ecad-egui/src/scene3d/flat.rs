//! Polygons of the scene that are drawn over it, at every angle to the view.

use egui::{Color32, Mesh, Pos2, Shape, Stroke, Vec2};

/// The farthest that the tip of a corner may stick out, in half widths of its line.
const TIP: f32 = 3.0;

/// How far the tip of the sharpest corner sticks out where egui joins the lines, in half widths.
fn longest_tip(points: &[Pos2]) -> f32 {
    let before = points.iter().cycle().skip(points.len().saturating_sub(1));
    let after = points.iter().cycle().skip(1);
    let ways = before.zip(points).zip(after).map(|((a, b), c)| {
        let (to, from) = ((*b - *a).normalized(), (*c - *b).normalized());
        // Two corners at one place have no way between them, and egui goes on with the one before.
        if to == Vec2::ZERO || from == Vec2::ZERO {
            return f32::INFINITY;
        }
        ((to + from) * 0.5).length().recip()
    });
    ways.fold(1.0, f32::max)
}

/// Whether a point is in a polygon without dents. One that is seen from its edge has nothing in it.
pub(super) fn contains(polygon: &[Pos2], p: Pos2) -> bool {
    let ends = polygon.iter().cycle().skip(1);
    let turns = polygon.iter().zip(ends).map(|(from, to)| {
        let (edge, to_p) = (*to - *from, p - *from);
        edge.x * to_p.y - edge.y * to_p.x
    });
    let (left, right) = turns.fold((false, false), |(left, right), t| {
        (left || t > 0.001, right || t < -0.001)
    });
    left != right
}

/// A filled polygon without dents, with a line around it. One that is seen nearly from its edge has sharp
/// corners, and egui draws the lines that meet there far beyond them. Such a polygon gets a line for each
/// side, which ends at the corner.
pub(super) fn flat_polygon(points: Vec<Pos2>, fill: Color32, line: Stroke) -> Shape {
    if points.len() < 3 {
        return Shape::Noop;
    }
    if longest_tip(&points) <= TIP {
        return Shape::convex_polygon(points, fill, line);
    }
    let mut mesh = Mesh::default();
    for p in &points {
        mesh.colored_vertex(*p, fill);
    }
    for k in 2..points.len() as u32 {
        mesh.add_triangle(0, k - 1, k);
    }
    let mut shapes = vec![Shape::mesh(mesh)];
    if !line.is_empty() {
        let ends = points.iter().cycle().skip(1);
        let sides = points.iter().zip(ends);
        shapes.extend(sides.map(|(a, b)| Shape::line_segment([*a, *b], line)));
    }
    Shape::Vec(shapes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, epaint::ClippedShape, pos2};

    #[test]
    fn a_point_is_in_a_polygon_that_turns_either_way() {
        let square = [(0.0, 0.0), (10.0, 0.0), (12.0, 10.0), (2.0, 10.0)];
        let mut square = square.map(|(x, y)| pos2(x, y));
        for _ in 0..2 {
            for (x, y, is_in) in [(5.0, 5.0, true), (0.5, 9.0, false), (13.0, 5.0, false)] {
                assert_eq!(contains(&square, pos2(x, y)), is_in, "{x}, {y}");
            }
            square.reverse();
        }
        // The corners of its box are beside a slanted one, and one seen from its edge is nowhere.
        let slanted = [(5.0, 0.0), (10.0, 3.0), (5.0, 6.0), (0.0, 3.0)];
        let slanted = slanted.map(|(x, y)| pos2(x, y));
        assert!(contains(&slanted, pos2(7.0, 3.0)) && !contains(&slanted, pos2(1.0, 1.0)));
        let edge = square.map(|p| pos2(p.x, 0.0));
        assert!(!contains(&edge, pos2(5.0, 0.0)));
        assert!(!contains(&[Pos2::ZERO; 4], Pos2::ZERO));
    }

    /// PV-V3D-3.10
    #[test]
    fn a_polygon_seen_from_its_edge_stays_in_its_place() {
        let ctx = egui::Context::default();
        let mut first = ctx.run_ui(egui::RawInput::default(), |_| {});
        first.textures_delta.clear();
        for height in [40.0, 5.0, 1.0, 0.3, 0.05, 0.0_f32] {
            for lean in [-60.0, 0.0, 25.0, 60.0_f32] {
                let corners = [(0.0, 0.0), (50.0, height * 0.4), (50.0 + lean, height)];
                let mut points: Vec<_> = corners.map(|(x, y)| pos2(100.0 + x, 100.0 + y)).into();
                points.push(pos2(100.0 + lean, 100.0 + height * 0.6));
                let place = Rect::from_points(&points).expand(6.0);
                for line in [Stroke::NONE, Stroke::new(1.0, Color32::WHITE)] {
                    let shape = flat_polygon(points.clone(), Color32::RED, line);
                    let clipped = ClippedShape {
                        clip_rect: Rect::EVERYTHING,
                        shape,
                        transform_after_tessellation: egui::emath::TSTransform::default(),
                    };
                    for drawn in ctx.tessellate(vec![clipped], 1.0) {
                        let egui::epaint::Primitive::Mesh(mesh) = drawn.primitive else {
                            continue;
                        };
                        let area = mesh.calc_bounds();
                        assert!(place.contains_rect(area), "{height} {lean}: {area} {place}");
                    }
                }
            }
        }
    }
}
