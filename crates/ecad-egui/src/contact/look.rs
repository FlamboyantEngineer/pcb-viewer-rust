//! The picked pair in the scene.

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke};
use pcb_scene3d::contact::{Class, ContactShape, PairResult, V3};

use crate::MeshId;
use crate::assembly::LengthUnit;
use crate::plate::Plate;
use crate::scene3d::{HighlightedMesh, MeshHighlight, Scene3dData, Scene3dView, SceneWord};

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
    /// What lengths are written in.
    pub unit: LengthUnit,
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
            unit: LengthUnit::Mm,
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
    /// The two bodies of a pair in their colours, and the others faded, for
    /// [`Scene3dView::set_highlight`]. `side_of` says which mesh is of the first body, 0, or of the
    /// second, 1. The scene stays as it is, so that showing it uploads nothing and what is checked stays
    /// the same. Make it again when the scene has other meshes.
    #[must_use]
    pub fn highlight(
        &self,
        scene: &Scene3dData,
        mut side_of: impl FnMut(MeshId) -> Option<usize>,
    ) -> MeshHighlight {
        let meshes = scene.meshes.iter().filter_map(|mesh| {
            let color = match side_of(mesh.id)? {
                0 => self.a,
                _ => self.b,
            };
            let presence = self.bodies;
            Some((mesh.id, HighlightedMesh { color, presence }))
        });
        MeshHighlight {
            meshes: meshes.collect(),
            rest: self.others,
        }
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
        let dot = |p: Pos2| {
            painter.circle(p, 4.5, self.mark, Stroke::new(1.5, Color32::BLACK));
        };
        // One mesh without soft edges: the pieces of an area join without a seam.
        let mut areas = Mesh::default();
        let mut lines = Lines::new(painter.clip_rect());
        let mut points = Vec::new();
        for contact in &pair.contacts {
            match &contact.shape {
                ContactShape::Face { polygons, .. } => {
                    for polygon in polygons {
                        let shape = view.project_polygon(polygon);
                        convex(&mut areas, &shape, self.mark.gamma_multiply(0.7));
                    }
                }
                ContactShape::Line { segments, .. } => lines.extend(view, segments, 3.0),
                ContactShape::Point { at } => points.extend(view.project(small(*at))),
            }
        }
        if !areas.is_empty() {
            painter.add(Shape::mesh(areas));
        }
        let mut length = None;
        if let Some(overlap) = &pair.overlap {
            lines.extend(view, &overlap.crossing, 2.0);
            let at = view.project(small(overlap.at));
            points.extend(at);
            let thickness = |mm| {
                let word = view.look.word(SceneWord::Thick);
                format!("{} {word}", self.unit.text(mm))
            };
            length = at.map(|at| (at, thickness(overlap.thickness)));
        }
        let is_apart = match pair.class {
            Class::Separated | Class::WithinTolerance => true,
            Class::Unresolved => pair.separation > 0.0 && pair.contacts.is_empty(),
            Class::Touching | Class::Overlapping => false,
        };
        if is_apart {
            lines.extend(view, &[pair.witness], 2.0);
            points.extend(pair.witness.iter().filter_map(|p| view.project(small(*p))));
            let middle = view.project_segment(pair.witness);
            length = middle.map(|[p, q]| (p.lerp(q, 0.5), self.unit.text(pair.separation)));
        }
        lines.paint(painter, self.mark);
        points.into_iter().for_each(dot);
        if let Some((at, text)) = length {
            let at = at + egui::vec2(10.0, -10.0);
            let colors = [self.mark, Color32::from_black_alpha(190)];
            Plate::new(painter, (text, 13.0), colors, Align2::LEFT_BOTTOM, at).paint(painter);
        }
    }
}

/// Adds a convex shape.
fn convex(mesh: &mut Mesh, points: &[Pos2], color: Color32) {
    let first = mesh.vertices.len() as u32;
    mesh.vertices.extend(points.iter().map(|&pos| Vertex {
        pos,
        uv: WHITE_UV,
        color,
    }));
    for i in 2..points.len() as u32 {
        mesh.add_triangle(first, first + i - 1, first + i);
    }
}

/// A piece of a line this short, in points, is joined with the one that goes on from its end.
const SHORT: f32 = 0.5;

/// Pieces of lines on the screen with their widths. The crossing of two bodies can have thousands, so
/// they are painted as two meshes.
struct Lines {
    picture: Rect,
    pieces: Vec<([Pos2; 2], f32)>,
}

impl Lines {
    fn new(picture: Rect) -> Self {
        Self {
            picture,
            pieces: Vec::new(),
        }
    }

    fn extend(&mut self, view: &Scene3dView, segments: &[[V3; 2]], width: f32) {
        // One of another width does not go on from the last.
        let first = self.pieces.len();
        for [p, q] in segments.iter().filter_map(|s| view.project_segment(*s)) {
            if !Rect::from_two_pos(p, q)
                .expand(width)
                .intersects(self.picture)
            {
                continue;
            }
            let goes_on = first < self.pieces.len();
            match self.pieces.last_mut().filter(|_| goes_on) {
                Some(([from, to], _)) if from.distance(*to) < SHORT && to.distance(p) < 0.1 => {
                    *to = q;
                }
                Some(_) | None => self.pieces.push(([p, q], width)),
            }
        }
    }

    /// Black below all of them, so that no edge of one lies over another.
    fn paint(self, painter: &Painter, color: Color32) {
        for (more, color) in [(2.0, Color32::BLACK), (0.0, color)] {
            let mut mesh = Mesh::default();
            for ([p, q], width) in &self.pieces {
                let along = (*q - *p).normalized();
                let side = along.rot90() * (width + more) / 2.0;
                convex(
                    &mut mesh,
                    &[*p + side, *q + side, *q - side, *p - side],
                    color,
                );
            }
            if !mesh.is_empty() {
                painter.add(Shape::mesh(mesh));
            }
        }
    }
}
