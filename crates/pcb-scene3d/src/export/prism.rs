//! A body with upright walls as exact faces.

use super::outline::{Outline, Side, fit_all};
use crate::iges::curve::{Arc, Curve};
use crate::iges::entities::Face;
use crate::iges::sew::{Edge, SewnFace, Shell};
use crate::iges::surface::{Oriented, Surface};
use crate::iges::write::{Body, Part};
use crate::mesh::Xy;
use crate::step::source::Frame;

/// An sRGB colour.
pub(super) type Rgb = [f32; 3];

/// A body between two heights.
pub(super) struct Prism {
    pub name: String,
    /// The outline counter-clockwise, then its holes clockwise.
    pub rings: Vec<Vec<Xy>>,
    /// How far a wall may pass its corners to be one with the next, millimetres.
    pub slack: f64,
    pub bottom: f64,
    pub top: f64,
    pub top_color: Rgb,
    pub bottom_color: Rgb,
    pub side_color: Rgb,
}

/// The faces of all bodies of a file and the bodies, which name them by their place.
#[derive(Default)]
pub(super) struct Shapes {
    pub faces: Vec<Face>,
    pub bodies: Vec<Body>,
}

/// The edges of one wall: at the bottom, at the top, and upright at its start and its end.
struct Wall {
    bottom: usize,
    top: usize,
    up: [usize; 2],
}

const UP: [f64; 3] = [0.0, 0.0, 1.0];
const DOWN: [f64; 3] = [0.0, 0.0, -1.0];
const ACROSS: [f64; 3] = [1.0, 0.0, 0.0];

impl Shapes {
    /// Adds a surface and gives the face on it. `loops` run with the body's surface on their left, seen from
    /// outside.
    pub(super) fn face(
        &mut self,
        surface: Surface,
        color: Option<Rgb>,
        mut loops: Vec<Vec<(usize, bool)>>,
        is_turned: bool,
    ) -> SewnFace {
        self.faces.push(Face {
            surface: Oriented {
                surface,
                is_opposed: false,
            },
            loops: Vec::new(),
            color,
            group: 0,
        });
        if is_turned {
            for edges in &mut loops {
                edges.reverse();
                for (_, is_along) in edges {
                    *is_along = !*is_along;
                }
            }
        }
        SewnFace {
            face: self.faces.len() - 1,
            loops,
            is_turned,
        }
    }

    /// Adds a prism. One without height or area adds nothing.
    pub(super) fn prism(&mut self, prism: Prism) {
        let outlines = fit_all(&prism.rings, prism.slack);
        if outlines.is_empty() || prism.top <= prism.bottom {
            return;
        }
        let mut shell = Shell {
            is_closed: true,
            ..Shell::default()
        };
        let mut walls: Vec<Vec<Wall>> = Vec::with_capacity(outlines.len());
        let heights = [prism.bottom, prism.top];
        for outline in &outlines {
            walls.push(edges(&mut shell, outline, heights));
        }
        let level = |z: f64, axis| {
            Surface::Plane(Frame {
                origin: [0.0, 0.0, z],
                axis,
                reference: ACROSS,
            })
        };
        let around = |walls: &[Wall]| walls.iter().map(|w| (w.top, true)).collect();
        let tops = walls.iter().map(|w| around(w)).collect();
        let below = |walls: &[Wall]| walls.iter().rev().map(|w| (w.bottom, false)).collect();
        let bottoms = walls.iter().map(|w| below(w)).collect();
        let top = self.face(level(prism.top, UP), Some(prism.top_color), tops, false);
        shell.faces.push(top);
        let bottom = level(prism.bottom, DOWN);
        let bottom = self.face(bottom, Some(prism.bottom_color), bottoms, false);
        shell.faces.push(bottom);
        for (outline, walls) in outlines.iter().zip(&walls) {
            let n = outline.corners.len();
            for (i, wall) in walls.iter().enumerate() {
                let [a, b] = [i, (i + 1) % n].map(|k| outline.corners[k]);
                let (surface, is_turned) = match outline.sides[i] {
                    Side::Line => {
                        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                        let length = dx.hypot(dy);
                        let frame = Frame {
                            origin: [a[0], a[1], prism.bottom],
                            axis: [dy / length, -dx / length, 0.0],
                            reference: [dx / length, dy / length, 0.0],
                        };
                        (Surface::Plane(frame), false)
                    }
                    Side::Arc {
                        center,
                        radius,
                        is_left,
                    } => {
                        let frame = Frame {
                            origin: [center[0], center[1], prism.bottom],
                            axis: UP,
                            reference: ACROSS,
                        };
                        // The material is on the left of the outline, so it is around the axis there.
                        (Surface::Cylinder { frame, radius }, !is_left)
                    }
                };
                let edges = vec![
                    (wall.bottom, true),
                    (wall.up[1], true),
                    (wall.top, false),
                    (wall.up[0], false),
                ];
                let face = self.face(surface, Some(prism.side_color), vec![edges], is_turned);
                shell.faces.push(face);
            }
        }
        self.bodies.push(Body {
            name: prism.name,
            outer: Part {
                shell,
                is_inside_out: false,
            },
            voids: Vec::new(),
        });
    }
}

/// Adds the corners and edges of the walls along an outline.
fn edges(shell: &mut Shell, outline: &Outline, heights: [f64; 2]) -> Vec<Wall> {
    let n = outline.corners.len();
    let first = shell.vertices.len();
    for [x, y] in &outline.corners {
        shell.vertices.extend(heights.map(|z| [*x, *y, z]));
    }
    let vertex = |i: usize, level: usize| first + 2 * (i % n) + level;
    let uprights = shell.edges.len();
    for i in 0..n {
        let ends = [vertex(i, 0), vertex(i, 1)];
        let curve = Curve::Line(ends.map(|v| shell.vertices[v]));
        shell.edges.push(Edge { curve, ends });
    }
    let mut walls = Vec::with_capacity(n);
    for (i, side) in outline.sides.iter().enumerate() {
        let level = [0, 1].map(|level| {
            let ends = [vertex(i, level), vertex(i + 1, level)];
            let curve = match *side {
                Side::Line => Curve::Line(ends.map(|v| shell.vertices[v])),
                Side::Arc {
                    center,
                    radius,
                    is_left,
                } => {
                    let along = if is_left { radius } else { -radius };
                    // The writer takes the ends of a circle from the edge.
                    Curve::Arc(Arc {
                        center: [center[0], center[1], heights[level]],
                        x: [radius, 0.0, 0.0],
                        y: [0.0, along, 0.0],
                        from: 0.0,
                        to: std::f64::consts::TAU,
                    })
                }
            };
            shell.edges.push(Edge { curve, ends });
            shell.edges.len() - 1
        });
        walls.push(Wall {
            bottom: level[0],
            top: level[1],
            up: [uprights + i, uprights + (i + 1) % n],
        });
    }
    walls
}
