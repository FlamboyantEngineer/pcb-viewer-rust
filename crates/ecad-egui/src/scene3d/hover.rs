//! What the pointer finds: the faces, edges and instances under it, and the pictures of faces and edges.

use std::cell::LazyCell;
use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, scaled, sub};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use super::edit::DARK;
use super::gizmo::along_segment;
use super::instance::corners;
use super::{Filter, MeshId, PickKey, Remembered, Scene3dView};
use crate::assembly::{
    AssemblyError, Drawn, Feature, FeatureFilter, FeatureId, FeatureKind, FeaturePart, Features,
    SuppliedFeature, is_body,
};

/// How near to an edge the pointer finds it, in points: while faces can be found too, and alone.
const EDGE_REACH: [f32; 2] = [6.0, 11.0];

/// How many edges under the pointer are looked at for one that nothing hides.
const TRIED: usize = 16;

/// An edge this far behind the surface before it is still seen, in millimetres: coatings lie over the
/// rims of a board.
const BEHIND: f64 = 0.3;

/// How far beside a rim or a thin part a click still takes it, in points.
const CLICK_REACH: f32 = 5.0;

/// What the pointer found and all that it depends on.
type LastFound = Remembered<(PickKey, FeatureFilter), Found>;

pub(super) type Found = Result<Option<Feature>, AssemblyError>;

/// What a picture of a feature on the screen depends on beside the feature: the view, where the
/// instances are and the colour.
type PaintKey = ((Rect, [f32; 16]), u64, Color32);

struct Picture {
    id: FeatureId,
    drawn: Arc<Drawn>,
    painted: Remembered<PaintKey, Arc<[Shape]>>,
}

/// How many pictures are kept: the source, the target, the one under the pointer, or some picks.
const PICTURES: usize = 16;

/// Finds the faces and edges of the scene, also while assembly editing is off.
#[derive(Default)]
pub(super) struct Finder {
    pub features: Features,
    last: LastFound,
    /// Those of the features that are painted, the last used at the end.
    pictures: Vec<Picture>,
}

impl Finder {
    /// Forgets what was found in features that are others now.
    pub(super) fn features_changed(&mut self) {
        self.pictures.clear();
        self.last.forget();
    }
}

#[cfg(test)]
thread_local! {
    /// How many points [`Scene3dView::nearest_on`] has put on the screen.
    static SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Scene3dView {
    /// Gives the features the host knows of an instance, see [`Features::supply`]. This and asking for
    /// features works with assembly editing on and off. An alignment under way and dimensions follow the
    /// new shapes, and lose those that are gone.
    ///
    /// # Errors
    /// Those of [`Features::supply`].
    pub fn supply_features(
        &mut self,
        instance: u32,
        features: Vec<SuppliedFeature>,
    ) -> Result<(), AssemblyError> {
        (self.finder.features).supply(&self.data, instance, features)?;
        self.finder.features_changed();
        self.measuring.features_changed();
        if let Some(editing) = self.editing.as_deref_mut() {
            editing.hovered = None;
        }
        self.align_again_after_change();
        Ok(())
    }

    /// All faces and edges of an instance, see [`Features::all`].
    ///
    /// # Errors
    /// Those of [`Features::all`].
    pub fn features(&mut self, instance: u32) -> Result<Vec<Feature>, AssemblyError> {
        self.finder.features.all(&self.data, instance)
    }

    /// A feature by its name, see [`Features::get`].
    ///
    /// # Errors
    /// Those of [`Features::get`].
    pub fn feature(&mut self, id: FeatureId) -> Result<Feature, AssemblyError> {
        self.finder.features.get(&self.data, id)
    }

    /// Whether a feature is on a part of the scene that is shown.
    pub(super) fn is_shown(&self, id: FeatureId, shown: &Filter) -> bool {
        let seen = |id: &MeshId| self.data.mesh(*id).is_some_and(|m| shown.has(m));
        // One that the host gave without triangles is hidden with its instance only.
        self.looks.shows(id.mesh.instance) && self.finder.features.is_on(&self.data, id, seen)
    }

    /// The feature at a point of the last frame that a click there would take in align mode, with
    /// [`AssemblySettings::filter`](super::AssemblySettings::filter). Works without an alignment too.
    ///
    /// # Errors
    /// Why the surface there has no feature.
    pub fn feature_at(&mut self, at: Pos2) -> Result<Option<Feature>, AssemblyError> {
        let (rect, _) = self.last;
        if !rect.contains(at) {
            return Ok(None);
        }
        let shown = self.filter();
        self.feature_under(rect, &shown, at, self.assembly.filter)
    }

    /// The feature of any instance at a point of the screen, once the camera of the frame is known.
    pub(super) fn feature_under(
        &mut self,
        rect: Rect,
        shown: &Filter,
        at: Pos2,
        filter: FeatureFilter,
    ) -> Found {
        let key = (self.solid_key(rect, shown, at), filter);
        if let Some(found) = self.finder.last.get(&key) {
            return found;
        }
        let found = self.look_for(rect, shown, at, filter);
        self.finder.last.put(key, found)
    }

    fn look_for(&mut self, rect: Rect, shown: &Filter, at: Pos2, filter: FeatureFilter) -> Found {
        if filter != FeatureFilter::Faces {
            let reach = EDGE_REACH[usize::from(filter == FeatureFilter::Edges)];
            if let Some(id) = self.edge_at(rect, shown, at, reach) {
                return self.feature(id).map(Some);
            }
        }
        if filter == FeatureFilter::Edges {
            return Ok(None);
        }
        let Some(hit) = self.solid(rect, shown, at) else {
            return Ok(None);
        };
        // The face that a cut leaves is no part of the body.
        let (Some(mesh), false) = (hit.mesh, hit.cut_face) else {
            return Ok(None);
        };
        let features = &mut self.finder.features;
        let face = features.face_at(&self.data, mesh, hit.primitive, hit.world)?;
        Ok(self.is_shown(face.id, shown).then_some(face))
    }

    /// Screen position of a point and its depth, for a place between two of them.
    pub(super) fn seen_at(&self, p: V3) -> Option<(Pos2, f32)> {
        let (_, m) = self.last;
        let q = p.map(|v| v as f32);
        let w = m[3] * q[0] + m[7] * q[1] + m[11] * q[2] + m[15];
        Some((self.project(q)?, w))
    }

    /// The place of a line, given in the frame that `place` moves, that is nearest to a point of the
    /// screen, and how far it is from that.
    pub(super) fn nearest_on(&self, line: &[V3], place: &Transform, at: Pos2) -> Option<(f32, V3)> {
        let mut best: Option<(f32, V3)> = None;
        let mut before = None;
        for p in line {
            #[cfg(test)]
            SEEN.set(SEEN.get() + 1);
            let b = place.point(*p);
            let here = self.seen_at(b).map(|seen| (b, seen));
            if let (Some((a, (p, near))), Some((b, (q, far)))) = (before, here) {
                let (nearest, t) = along_segment(at, p, q);
                // Even steps on the screen are longer in space where it is farther.
                let part = t * near / ((1.0 - t) * far + t * near);
                let off = nearest.distance(at);
                if best.is_none_or(|(least, _)| off < least) {
                    best = Some((off, add(a, scaled(sub(b, a), f64::from(part)))));
                }
            }
            before = here;
        }
        best
    }

    /// The nearest edge to a point of the screen that nothing hides.
    fn edge_at(&mut self, rect: Rect, shown: &Filter, at: Pos2, reach: f32) -> Option<FeatureId> {
        /// Nearest place of an edge on the screen, how far it is from the pointer, and where it is.
        struct Near {
            off: f32,
            id: FeatureId,
            place: V3,
        }
        let mut near: Vec<Near> = Vec::new();
        let data = Arc::clone(&self.data);
        let mut features = std::mem::take(&mut self.finder.features);
        let mut look = |id: FeatureId, points: &[V3], place: &Transform, view: &Self| {
            if let Some((off, place)) = view.nearest_on(points, place, at)
                && off <= reach
            {
                near.push(Near { off, id, place });
            }
        };
        for instance in data.instances() {
            if data.instance_pose(instance).is_none() || !shown.looks.is_pickable(instance) {
                continue;
            }
            let place = data.instance_transform(instance);
            let revision = data.instance_revision(instance).unwrap_or_default();
            let near = |low, high| self.is_near(low, high, &place, at, reach);
            for (part, line) in features.given_edges(&data, instance, near) {
                let mesh = MeshId {
                    instance,
                    ..MeshId::default()
                };
                let id = FeatureId {
                    mesh,
                    revision,
                    part,
                };
                look(id, line, &place, self);
            }
            let meshes = data.meshes.iter().filter(|m| m.id.instance == instance);
            for mesh in meshes.filter(|m| is_body(m) && shown.has(m)) {
                let (low, high) = mesh.bounds;
                let (low, high) = (low.map(f64::from), high.map(f64::from));
                if !self.is_near(low, high, &Transform::IDENTITY, at, reach) {
                    continue;
                }
                let found = features.topology(&data, mesh);
                let (topology, place) = (found.topology, place.after(&found.place));
                let near = |low, high| self.is_near(low, high, &place, at, reach);
                for i in topology.edges_near(near) {
                    let edge = &topology.edges[i];
                    let id = FeatureId {
                        mesh: mesh.id,
                        revision,
                        part: FeaturePart::Edge(i as u32),
                    };
                    look(id, &edge.points, &place, self);
                }
            }
        }
        self.finder.features = features;
        // What the host gave stands for the edge found at the same place.
        let rank = |n: &Near| {
            let given = matches!(n.id.part, FeaturePart::Supplied(_));
            n.off - if given { 2.0 } else { 0.0 }
        };
        near.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
        let frame = self.solid_frame();
        let surfaces = LazyCell::new(|| frame.candidates(&data, shown));
        near.into_iter().take(TRIED).find_map(|n| {
            let clip = data.mesh(n.id.mesh).and_then(|m| self.cuts.frame.of(m));
            if clip.is_some_and(|c| c.removes(n.place)) || !self.is_shown(n.id, shown) {
                return None;
            }
            let (grain, _) = self.grain_at(rect, n.place)?;
            self.sees(&surfaces, n.place, BEHIND + 2.0 * grain)
                .then_some(n.id)
        })
    }

    /// Whether a box in the frame that `place` moves comes within reach of a point of the screen.
    fn is_near(&self, low: V3, high: V3, place: &Transform, at: Pos2, reach: f32) -> bool {
        let mut around = Rect::NOTHING;
        for corner in corners(low, high) {
            let Some(seen) = self.seen(place.point(corner)) else {
                // Partly behind the eye, so anywhere on the screen.
                return true;
            };
            around.extend_with(seen);
        }
        around.expand(reach).contains(at)
    }

    /// The instance that a click hits. Beside a rim or a thin part it is that one's.
    pub(super) fn instance_at(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<u32> {
        let aside = (0..8_u8).map(|i| {
            let angle = f32::from(i) * std::f32::consts::FRAC_PI_4;
            Vec2::angled(angle) * CLICK_REACH
        });
        std::iter::once(Vec2::ZERO)
            .chain(aside)
            .find_map(|by| Some(self.solid(rect, shown, at + by)?.mesh?.instance))
    }

    fn picture(&mut self, id: FeatureId) -> &mut Picture {
        let pictures = &mut self.finder.pictures;
        let picture = if let Some(i) = pictures.iter().position(|p| p.id == id) {
            pictures.remove(i)
        } else {
            if pictures.len() >= PICTURES {
                pictures.remove(0);
            }
            Picture {
                id,
                drawn: Arc::new(self.finder.features.drawn(&self.data, id)),
                painted: Remembered::default(),
            }
        };
        pictures.push_mut(picture)
    }

    /// The triangles and lines of a feature in the frame of its instance.
    pub(super) fn drawn(&mut self, id: FeatureId) -> Arc<Drawn> {
        Arc::clone(&self.picture(id).drawn)
    }

    /// Draws a feature over the scene.
    pub(super) fn paint_feature(&mut self, painter: &Painter, feature: &Feature, color: Color32) {
        let key = (self.last, self.data.arrangement(), color);
        let picture = self.picture(feature.id);
        let shapes = if let Some(shapes) = picture.painted.get(&key) {
            shapes
        } else {
            let drawn = Arc::clone(&picture.drawn);
            let shapes = self.project_feature(feature, &drawn, color).into();
            self.picture(feature.id).painted.put(key, shapes)
        };
        painter.extend(shapes.iter().cloned());
    }

    /// The picture of a feature as it is on the screen.
    fn project_feature(&self, feature: &Feature, drawn: &Drawn, color: Color32) -> Vec<Shape> {
        let place = self.data.instance_transform(feature.id.mesh.instance);
        let seen = |p: &V3| self.seen(place.point(*p));
        let corners: Vec<Option<Pos2>> = drawn.corners.iter().map(seen).collect();
        let fill = color.gamma_multiply(0.32);
        let vertex = |pos: &Option<Pos2>| Vertex {
            // Of a corner behind the eye nothing is drawn.
            pos: pos.unwrap_or_default(),
            uv: WHITE_UV,
            color: fill,
        };
        let is_seen = |t: &&[u32; 3]| t.iter().all(|i| corners[*i as usize].is_some());
        let mut shapes = vec![Shape::mesh(Mesh {
            indices: (drawn.fill.iter().filter(is_seen).flatten().copied()).collect(),
            vertices: corners.iter().map(vertex).collect(),
            ..Mesh::default()
        })];
        let width = match feature.kind {
            FeatureKind::Face => 1.5,
            FeatureKind::Edge => 3.5,
        };
        for line in &drawn.lines {
            let points: Vec<Option<Pos2>> = line.iter().map(seen).collect();
            for part in points.split(Option::is_none).filter(|p| p.len() > 1) {
                let part: Vec<Pos2> = part.iter().flatten().copied().collect();
                if feature.kind == FeatureKind::Edge {
                    shapes.push(Shape::line(part.clone(), Stroke::new(width + 2.0, DARK)));
                }
                shapes.push(Shape::line(part, Stroke::new(width, color)));
            }
        }
        shapes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::Scene3dData;
    use ecad_model::Board;
    use egui::vec2;
    use pcb_scene3d::loaders::NoModels;
    use pcb_scene3d::mesh::{Mesh as Body, circle};
    use pcb_scene3d::{Material, Scene};
    use std::collections::BTreeSet;

    /// PV-ASM-7.2
    #[test]
    fn a_pointer_over_many_holes_looks_at_the_edges_near_it_only() {
        let mut body = Body::new("drilled", 0);
        let side = 50.0;
        let mut rings = vec![vec![
            [-side, -side],
            [side, -side],
            [side, side],
            [-side, side],
        ]];
        for i in 0..400 {
            let at = [i % 20, i / 20].map(|k| f64::from(k) * 5.0 - 47.5);
            rings.push(circle(at, 1.25, 24));
        }
        body.prism(&rings, -0.8, 0.8);
        let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
        let scene = Scene {
            materials: vec![metal],
            meshes: vec![body],
            ..Scene::default()
        };
        let part = Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels);
        let mut data = Scene3dData::default();
        (data.append(&part, &Transform::IDENTITY, 1, 0)).unwrap();
        let mut view = Scene3dView::new(Arc::new(data));
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                view.show(ui, &BTreeSet::new());
            });
            out.textures_delta.clear();
        }
        let data = Arc::clone(&view.data);
        let topology = view.finder.features.topology(&data, &data.meshes[0]);
        let topology = topology.topology;
        let all: usize = topology.edges.iter().map(|e| e.points.len()).sum();
        assert!(all > 2 * 400 * 24);
        let rect = view.last.0;
        for (x, y) in [(2.5, 1.2), (-22.5, 13.7), (48.0, -50.0)] {
            let at = view.seen([x, y, 0.8]).unwrap();
            SEEN.set(0);
            let found = view.feature_under(rect, &view.filter(), at, FeatureFilter::All);
            assert!(SEEN.get() < all / 10, "{} of {all} points", SEEN.get());
            // The nearest of them all is among those that were looked at.
            let near = |points: &[V3]| {
                let near = view.nearest_on(points, &Transform::IDENTITY, at);
                near.map_or(f32::INFINITY, |(off, _)| off)
            };
            let least = topology
                .edges
                .iter()
                .map(|e| near(&e.points))
                .fold(f32::INFINITY, f32::min);
            let is_edge = found.unwrap().unwrap().kind == FeatureKind::Edge;
            assert_eq!(is_edge, least <= EDGE_REACH[0], "{least} at {x}, {y}");
        }
    }

    /// PV-ASM-5.2, PV-ASM-7.2
    #[test]
    fn a_pointer_beside_many_supplied_edges_looks_at_none_of_them() {
        let mut body = Body::new("plate", 0);
        let ring = vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]];
        body.prism(&[ring], -0.8, 0.8);
        let scene = Scene {
            materials: vec![Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3)],
            meshes: vec![body],
            ..Scene::default()
        };
        let part = Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels);
        let mut data = Scene3dData::default();
        (data.append(&part, &Transform::IDENTITY, 1, 0)).unwrap();
        let mut view = Scene3dView::new(Arc::new(data));
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            view.show(ui, &BTreeSet::new());
        });
        out.textures_delta.clear();
        // Rows of short lines on the left half, in an order that is not that of their numbers.
        let place = |i: u32| {
            let [x, y] = [i % 40, i / 40].map(f64::from);
            [x - 45.0, 2.0 * y - 45.0, 0.8]
        };
        let given = (0..1600_u32).map(|i| i * 7 % 1600).map(|number| {
            let at = place(number);
            let line: Vec<V3> = (0..=10)
                .map(|k| add(at, [0.0, f64::from(k) * 0.1, 0.0]))
                .collect();
            SuppliedFeature {
                number,
                kind: FeatureKind::Edge,
                shape: crate::assembly::Shape::Line {
                    from: line[0],
                    to: line[10],
                },
                triangles: Vec::new(),
                outline: vec![line],
            }
        });
        view.supply_features(1, given.collect()).unwrap();
        let rect = view.last.0;
        let found = |view: &mut Scene3dView, at: V3| {
            let at = view.seen(at).unwrap();
            SEEN.set(0);
            let found = view.feature_under(rect, &view.filter(), at, FeatureFilter::Edges);
            (found.unwrap().map(|f| f.id.part), SEEN.get())
        };
        // The two ends of the twelve edges of the plate.
        assert_eq!(found(&mut view, [30.0, 0.0, 0.8]), (None, 24));
        let (part, seen) = found(&mut view, add(place(817), [0.0, 0.5, 0.0]));
        assert_eq!(part, Some(FeaturePart::Supplied(817)));
        assert!(seen < 1600, "{seen} of 17600 points");
    }
}
