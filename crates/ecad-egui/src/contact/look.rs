//! The picked pair in the scene.

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Align2, Color32, FontId, Painter, Pos2, Shape, Stroke};
use pcb_scene3d::contact::{Class, ContactShape, PairResult, V3};

use super::panel::length;
use crate::MeshId;
use crate::scene3d::{Scene3dData, Scene3dView};

/// The colours a pair is shown in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairLook {
    /// The first body.
    pub a: Color32,
    /// The second body.
    pub b: Color32,
    /// What lies between them: areas, lines, points and distances.
    pub mark: Color32,
    /// How opaque the two bodies are, 0 to 1. Below 1, a contact is seen through them.
    pub bodies: f32,
    /// How much of all other bodies is left, 0 to 1.
    pub others: f32,
}

impl Default for PairLook {
    /// Blue and orange, which stay apart for most kinds of colour blindness, with yellow marks.
    fn default() -> Self {
        Self {
            a: Color32::from_rgb(0x3b, 0x82, 0xd6),
            b: Color32::from_rgb(0xe0, 0x7b, 0x2c),
            mark: Color32::from_rgb(0xff, 0xe0, 0x3a),
            bodies: 0.6,
            others: 0.15,
        }
    }
}

/// A contact smaller than this is seen from as far as one of this size, millimetres.
const LEAST_SIZE: f32 = 3.0;

fn small(p: V3) -> [f32; 3] {
    p.map(|v| v as f32)
}

/// The points that show where a pair touches, overlaps or comes nearest.
fn places(pair: &PairResult) -> Vec<V3> {
    let mut places = Vec::new();
    for contact in &pair.contacts {
        match &contact.shape {
            ContactShape::Face { polygons, .. } => places.extend(polygons.iter().flatten()),
            ContactShape::Line { segments, .. } => places.extend(segments.iter().flatten()),
            ContactShape::Point { at } => places.push(*at),
        }
    }
    if let Some(overlap) = &pair.overlap {
        places.push(overlap.at);
        places.extend(overlap.crossing.iter().flatten());
    }
    if places.is_empty() {
        places.extend(pair.witness);
    }
    places
}

impl PairLook {
    /// The scene with the two bodies of a pair in their colours and the others faded. `side_of` says
    /// which mesh is of the first body, 0, or of the second, 1. The buffers are those of `scene`, so
    /// that showing it uploads nothing; the geometry and what is checked stay as they are.
    #[must_use]
    pub fn colored(
        &self,
        scene: &Scene3dData,
        mut side_of: impl FnMut(MeshId) -> Option<usize>,
    ) -> Scene3dData {
        let mut data = scene.filtered(|_| true);
        for mesh in &mut data.meshes {
            // What cannot be seen in the scene stays so.
            if mesh.color[3] <= 0.0 {
                continue;
            }
            let color = match side_of(mesh.id) {
                Some(0) => self.a,
                Some(_) => self.b,
                None => {
                    mesh.color[3] *= self.others.clamp(0.0, 1.0);
                    continue;
                }
            };
            let [r, g, b, _] = color.to_array().map(|v| f32::from(v) / 255.0);
            mesh.color = [r, g, b, self.bodies.clamp(0.0, 1.0)];
            mesh.surface = crate::scene3d::Surface::Model;
            mesh.metallic = 0.0;
        }
        data
    }

    /// Moves the camera so that a pair is seen from the direction it has, near enough to tell the
    /// contact and far enough to see what is around it.
    pub fn focus(&self, view: &mut Scene3dView, pair: &PairResult) {
        let places = places(pair);
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for p in places.into_iter().map(small) {
            for i in 0..3 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        let size = (0..3).fold(LEAST_SIZE, |size: f32, i| size.max(high[i] - low[i]));
        let mut camera = view.camera;
        camera.target = [0, 1, 2].map(|i| f32::midpoint(low[i], high[i]));
        camera.distance = size * 5.0;
        view.restore_camera(camera);
    }

    /// Draws over the last frame of `view` where a pair touches or crosses, or the shortest way
    /// between its bodies. The marks are seen through what is in front of them: a contact always lies
    /// between two bodies.
    pub fn paint(&self, painter: &Painter, view: &Scene3dView, pair: &PairResult) {
        let at = |p: V3| view.project(small(p));
        let line = |[p, q]: [V3; 2], width: f32| {
            if let (Some(p), Some(q)) = (at(p), at(q)) {
                painter.line_segment([p, q], Stroke::new(width + 2.0, Color32::BLACK));
                painter.line_segment([p, q], Stroke::new(width, self.mark));
            }
        };
        let dot = |p: Pos2| {
            painter.circle(p, 4.5, self.mark, Stroke::new(1.5, Color32::BLACK));
        };
        let mut areas = Mesh::default();
        for contact in &pair.contacts {
            if !matches!(contact.shape, ContactShape::Face { .. }) {
                continue;
            }
            let (positions, indices) = contact.triangles();
            let corners: Vec<Option<Pos2>> = positions.into_iter().map(at).collect();
            for triangle in indices.as_chunks::<3>().0 {
                let [Some(a), Some(b), Some(c)] = triangle.map(|i| corners[i as usize]) else {
                    continue;
                };
                let first = areas.vertices.len() as u32;
                areas.vertices.extend([a, b, c].map(|pos| Vertex {
                    pos,
                    uv: WHITE_UV,
                    color: self.mark.gamma_multiply(0.7),
                }));
                areas.add_triangle(first, first + 1, first + 2);
            }
        }
        if !areas.is_empty() {
            // One mesh without soft edges: the pieces of an area join without a seam.
            painter.add(Shape::mesh(areas));
        }
        for contact in &pair.contacts {
            match &contact.shape {
                ContactShape::Face { .. } => {}
                ContactShape::Line { segments, .. } => {
                    for segment in segments {
                        line(*segment, 3.0);
                    }
                }
                ContactShape::Point { at: p } => {
                    if let Some(p) = at(*p) {
                        dot(p);
                    }
                }
            }
        }
        if let Some(overlap) = &pair.overlap {
            for segment in &overlap.crossing {
                line(*segment, 2.0);
            }
            if let Some(p) = at(overlap.at) {
                dot(p);
                self.label(painter, p, &format!("{} thick", length(overlap.thickness)));
            }
        }
        let is_apart = match pair.class {
            Class::Separated | Class::WithinTolerance => true,
            Class::Unresolved => pair.separation > 0.0 && pair.contacts.is_empty(),
            Class::Touching | Class::Overlapping => false,
        };
        if is_apart {
            line(pair.witness, 2.0);
            let ends: Vec<Pos2> = pair.witness.into_iter().filter_map(at).collect();
            for p in &ends {
                dot(*p);
            }
            if let [p, q] = ends.as_slice() {
                self.label(painter, p.lerp(*q, 0.5), &length(pair.separation));
            }
        }
    }

    fn label(&self, painter: &Painter, p: Pos2, text: &str) {
        let font = FontId::proportional(13.0);
        let at = p + egui::vec2(10.0, -10.0);
        let galley = painter.layout_no_wrap(text.to_owned(), font, self.mark);
        let rect = Align2::LEFT_BOTTOM.anchor_size(at, galley.size());
        painter.rect_filled(rect.expand(3.0), 3.0, Color32::from_black_alpha(200));
        painter.galley(rect.min, galley, self.mark);
    }
}
