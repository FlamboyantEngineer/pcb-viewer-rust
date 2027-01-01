//! What the pointer finds: the faces, edges and instances under it, and the pictures of faces and edges.

use std::cell::LazyCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ecad_field::Transform;
use ecad_field::geometry::{V3, corners};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, Context, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use super::tool::Tool;
use super::{CpuMesh, Filter, MeshId, PickKey, Remembered, Scene3dData, Scene3dView};
use crate::assembly::{
    AssemblyError, Drawn, Feature, FeatureFilter, FeatureId, FeatureKind, FeaturePart, Features,
    SuppliedFeature, is_body,
};
use crate::background::{Background, Progress, Wake};
use crate::field::pick::Candidate;
use crate::measure::REST;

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
/// instances are and the colours.
type PaintKey = ((Rect, [f32; 16]), u64, [Color32; 2]);

struct Picture {
    id: FeatureId,
    drawn: Arc<Drawn>,
    painted: Remembered<PaintKey, Arc<[Shape]>>,
}

/// How many pictures are kept: the source, the target, the one under the pointer, or some picks.
const PICTURES: usize = 16;

/// The triangles of a face by the meshes that they are of.
type Surface = Vec<(MeshId, Arc<[u32]>)>;

/// Finds the faces and edges of the scene, also while assembly editing is off.
#[derive(Default)]
pub(super) struct Finder {
    pub features: Features,
    last: LastFound,
    preparing: Preparing,
    /// Those of the features that are painted, the last used at the end.
    pictures: Vec<Picture>,
    /// The surfaces that were highlighted.
    surfaces: HashMap<FeatureId, Surface>,
}

impl Finder {
    /// Forgets what was found in features that are others now.
    pub(super) fn features_changed(&mut self) {
        self.pictures.clear();
        self.surfaces.clear();
        self.last.forget();
    }

    /// Keeps looking for the faces and edges that the last question lacked.
    pub(super) fn keep_on(&mut self) {
        self.preparing.is_asked = true;
    }

    /// Whether the faces and edges of a mesh are known or found within this frame. Otherwise they are
    /// looked for in the next ones.
    fn is_ready(&mut self, data: &Scene3dData, mesh: &CpuMesh) -> bool {
        if self.features.is_known(data, mesh) {
            return true;
        }
        let size = mesh.indices.len() / 3;
        let fits = size <= self.preparing.left;
        if fits {
            self.preparing.left -= size;
        } else if !self.preparing.wanted.contains(&mesh.id) {
            self.preparing.wanted.push(mesh.id);
        }
        fits
    }

    /// Begins a frame: takes what a thread found and starts with the next large mesh. Says whether
    /// there is something new.
    fn turn(&mut self, data: &Arc<Scene3dData>, wake: &Wake) -> bool {
        let preparing = &mut self.preparing;
        preparing.left = PER_FRAME;
        if !std::mem::take(&mut preparing.is_asked) {
            preparing.wanted.clear();
        }
        let mut is_new = false;
        if let Some(thread) = &preparing.thread {
            match thread.fetch() {
                Progress::Running => return false,
                Progress::Ended(Some(found)) => {
                    self.features.absorb(data, found);
                    is_new = true;
                }
                // It broke off. Here the fault shows as it does in any call.
                Progress::Ended(None) => preparing.has_threads = false,
            }
            preparing.thread = None;
        }
        let first = preparing.wanted.first().copied();
        preparing.wanted.retain(|id| {
            let mesh = data.mesh(*id);
            mesh.is_some_and(|mesh| !self.features.is_known(data, mesh))
        });
        let next = preparing.wanted.first().copied();
        let Some(id) = next else {
            preparing.turns = 0;
            return is_new;
        };
        preparing.turns = if next == first {
            preparing.turns + 1
        } else {
            0
        };
        if preparing.has_threads {
            let data = Arc::clone(data);
            let find = move |_: &AtomicBool| {
                let mut features = Features::default();
                if let Some(mesh) = data.mesh(id) {
                    features.topology(&data, mesh);
                }
                features
            };
            preparing.thread = Background::start("features", find, Arc::clone(wake));
            preparing.has_threads = preparing.thread.is_some();
        }
        // Without threads it holds up one frame, but not for a pointer that is on its way elsewhere.
        if !preparing.has_threads
            && preparing.turns > REST
            && let Some(mesh) = data.mesh(id)
        {
            self.features.topology(data, mesh);
            is_new = true;
        }
        is_new
    }
}

/// The faces and edges of parts that are too large to look for them within a frame.
struct Preparing {
    /// The meshes that the last search could not look at, the one under the pointer first.
    wanted: Vec<MeshId>,
    /// Whether something asked since the last frame.
    is_asked: bool,
    /// For how many frames the first of `wanted` was asked for.
    turns: u32,
    /// How many triangles may still be looked at in this frame.
    left: usize,
    thread: Option<Background<Features>>,
    has_threads: bool,
}

/// How many triangles are looked at in a frame at most, unless there is no other way.
const PER_FRAME: usize = 5000;

impl Default for Preparing {
    fn default() -> Self {
        Self {
            wanted: Vec::new(),
            is_asked: false,
            turns: 0,
            left: PER_FRAME,
            thread: None,
            has_threads: true,
        }
    }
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
        (self.tools.finder.features).supply(&self.data, instance, features)?;
        self.tools.finder.features_changed();
        self.tools.measuring.features_changed();
        match &mut self.tools.on {
            Tool::Select => {}
            Tool::Align(session) => session.hovered = None,
            Tool::Measure(session) => session.features_changed(),
        }
        self.align_again_after_change();
        Ok(())
    }

    /// All faces and edges of an instance, see [`Features::all`].
    ///
    /// # Errors
    /// Those of [`Features::all`].
    pub fn features(&mut self, instance: u32) -> Result<Vec<Feature>, AssemblyError> {
        self.tools.finder.features.all(&self.data, instance)
    }

    /// A feature by its name, see [`Features::get`].
    ///
    /// # Errors
    /// Those of [`Features::get`].
    pub fn feature(&mut self, id: FeatureId) -> Result<Feature, AssemblyError> {
        self.tools.finder.features.get(&self.data, id)
    }

    /// Whether a feature is on a part of the scene that is shown.
    pub(super) fn is_shown(&self, id: FeatureId, shown: &Filter) -> bool {
        let seen = |id: &MeshId| self.data.mesh(*id).is_some_and(|m| shown.has(m));
        // One that the host gave without triangles is hidden with its instance only.
        self.given.looks.shows(id.mesh.instance)
            && self.tools.finder.features.is_on(&self.data, id, seen)
    }

    /// The feature at a point of the last frame that a click there would take in align mode, with
    /// [`AssemblySettings::filter`](super::AssemblySettings::filter). Works without an alignment too.
    ///
    /// # Errors
    /// Why the surface there has no feature.
    pub fn feature_at(&mut self, at: Pos2) -> Result<Option<Feature>, AssemblyError> {
        let Some((rect, shown)) = self.last_at(at) else {
            return Ok(None);
        };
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
        self.tools.finder.keep_on();
        let key = (self.solid_key(rect, shown, at), filter);
        if let Some(found) = self.tools.finder.last.get(&key) {
            return found;
        }
        let found = self.look_for(rect, shown, at, filter);
        if found == Err(AssemblyError::Pending) {
            return found;
        }
        // It is forgotten when a part that could not be looked at yet is ready.
        self.tools.finder.last.put(key, found)
    }

    /// Takes the faces and edges of parts that were found elsewhere, such as on the thread that loaded
    /// them: call [`Features::all`] there for each instance of the same meshes. The view then need not
    /// look for them when the pointer comes to a large part for the first time. Those of meshes that
    /// [`Self::data`] does not have are left out, and features that were supplied go with
    /// [`Self::supply_features`].
    pub fn adopt_features(&mut self, features: Features) {
        self.tools.finder.features.absorb(&self.data, features);
        self.tools.finder.last.forget();
        self.tools.measuring.forget_last();
    }

    /// Takes what threads have ready for this frame, and begins with what comes next.
    pub(super) fn begin_work(&mut self, ctx: &Context) {
        let ctx = ctx.clone();
        let wake: Wake = Arc::new(move || ctx.request_repaint());
        if self.tools.finder.turn(&self.data, &wake) {
            self.tools.finder.last.forget();
            self.tools.measuring.forget_last();
        }
        let (features, dimensions) = (
            &mut self.tools.finder.features,
            &mut self.tools.measuring.dimensions,
        );
        dimensions.turn(&self.data, features, &wake);
    }

    /// Asks for another frame while there is work that no thread does.
    pub(super) fn end_work(&self, ctx: &Context) {
        let preparing = &self.tools.finder.preparing;
        let is_waiting = preparing.thread.is_none() && !preparing.wanted.is_empty();
        if is_waiting || self.tools.measuring.dimensions.wants_frame() {
            ctx.request_repaint();
        }
    }

    fn look_for(&mut self, rect: Rect, shown: &Filter, at: Pos2, filter: FeatureFilter) -> Found {
        self.tools.finder.preparing.wanted.clear();
        if filter != FeatureFilter::Faces {
            let reach = EDGE_REACH[usize::from(filter == FeatureFilter::Edges)];
            let edge = self.edge_at(rect, shown, at, reach);
            if !self.tools.finder.preparing.wanted.is_empty() {
                let hit = self.solid(rect, shown, at).and_then(|hit| hit.mesh);
                let wanted = &mut self.tools.finder.preparing.wanted;
                if let Some(first) = wanted.iter().position(|id| Some(*id) == hit) {
                    wanted.swap(0, first);
                    return Err(AssemblyError::Pending);
                }
            }
            if let Some(id) = edge {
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
        let (finder, data) = (&mut self.tools.finder, &self.data);
        let mut is_ready = true;
        for id in finder.features.needed_at(data, mesh, hit.primitive) {
            is_ready &= data.mesh(id).is_none_or(|m| finder.is_ready(data, m));
        }
        if !is_ready {
            return Err(AssemblyError::Pending);
        }
        let face = (finder.features).face_at(data, mesh, hit.primitive, hit.world)?;
        Ok(self.is_shown(face.id, shown).then_some(face))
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
        // Taken out so that the view can be asked meanwhile.
        let mut finder = std::mem::take(&mut self.tools.finder);
        let mut look = |id: FeatureId, points: &[V3], place: &Transform, view: &Self| {
            if let Some((off, place)) = view.nearest_on(points, place, at)
                && off <= reach
            {
                near.push(Near { off, id, place });
            }
        };
        let rigid = |instance: u32| {
            data.instance_pose(instance)?;
            let revision = data.instance_revision(instance)?;
            Some((data.instance_transform(instance), revision))
        };
        for instance in data.instances() {
            if !shown.looks.is_pickable(instance) {
                continue;
            }
            let Some((place, revision)) = rigid(instance) else {
                continue;
            };
            let near = |low, high| self.is_near(low, high, &place, at, reach);
            for (part, line) in finder.features.given_edges(&data, instance, near) {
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
        }
        // The meshes of an instance follow each other, so its place is looked up once.
        let mut last = None;
        let bodies = data.meshes.iter().filter(|m| is_body(m) && shown.has(m));
        for mesh in bodies.filter(|m| shown.looks.is_pickable(m.id.instance)) {
            let (low, high) = mesh.bounds;
            let (low, high) = (low.map(f64::from), high.map(f64::from));
            if !self.is_near(low, high, &Transform::IDENTITY, at, reach) {
                continue;
            }
            let instance = mesh.id.instance;
            let (_, found) = match last {
                Some(known @ (of, _)) if of == instance => known,
                _ => *last.insert((instance, rigid(instance))),
            };
            let Some((place, revision)) = found else {
                continue;
            };
            if !finder.is_ready(&data, mesh) {
                continue;
            }
            let found = finder.features.topology(&data, mesh);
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
        self.tools.finder = finder;
        // What the host gave stands for the edge found at the same place.
        let rank = |n: &Near| {
            let given = matches!(n.id.part, FeaturePart::Supplied(_));
            n.off - if given { 2.0 } else { 0.0 }
        };
        near.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
        let frame = self.solid_frame();
        let surfaces = LazyCell::new(|| frame.candidates(&data, shown));
        near.into_iter().take(TRIED).find_map(|n| {
            self.sees_feature(rect, shown, n.id, n.place, || &surfaces)
                .then_some(n.id)
        })
    }

    /// Whether a place on a feature can be seen, by the rules for surfaces: its part is shown, no cut took
    /// the place away and nothing opaque of `surfaces` is before it.
    fn sees_feature<'a>(
        &mut self,
        rect: Rect,
        shown: &Filter,
        id: FeatureId,
        place: V3,
        surfaces: impl FnOnce() -> &'a [Candidate<'a>],
    ) -> bool {
        let clip = self.data.mesh(id.mesh);
        let clip = clip.and_then(|m| self.picture.cuts.frame.of(m));
        if clip.is_some_and(|c| c.removes(place)) || !self.is_shown(id, shown) {
            return false;
        }
        self.grain_at(rect, place)
            .is_some_and(|(grain, _)| self.sees(surfaces(), place, BEHIND + 2.0 * grain))
    }

    /// [`Self::sees_feature`] for one place.
    pub(super) fn is_place_seen(
        &mut self,
        rect: Rect,
        shown: &Filter,
        id: FeatureId,
        place: V3,
    ) -> bool {
        let (frame, data) = (self.solid_frame(), Arc::clone(&self.data));
        let surfaces = LazyCell::new(|| frame.candidates(&data, shown));
        self.sees_feature(rect, shown, id, place, || &surfaces)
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
        let key = self.solid_key(rect, shown, at);
        if let Some(instance) = self.picture.last_instance.get(&key) {
            return instance;
        }
        let aside = (0..8_u8).map(|i| {
            let angle = f32::from(i) * std::f32::consts::FRAC_PI_4;
            Vec2::angled(angle) * CLICK_REACH
        });
        let (frame, data) = (self.solid_frame(), Arc::clone(&self.data));
        let surfaces = frame.candidates(&data, shown);
        let found = std::iter::once(Vec2::ZERO)
            .chain(aside)
            .find_map(|by| Some(self.first_of(&surfaces, rect, at + by)?.mesh?.instance));
        self.picture.last_instance.put(key, found)
    }

    fn picture(&mut self, id: FeatureId) -> &mut Picture {
        let pictures = &mut self.tools.finder.pictures;
        let picture = if let Some(i) = pictures.iter().position(|p| p.id == id) {
            pictures.remove(i)
        } else {
            if pictures.len() >= PICTURES {
                pictures.remove(0);
            }
            Picture {
                id,
                drawn: Arc::new(self.tools.finder.features.drawn(&self.data, id)),
                painted: Remembered::default(),
            }
        };
        pictures.push_mut(picture)
    }

    /// The triangles of a face in the buffers of the scene. The lists stay the same, so they are
    /// uploaded once.
    pub(super) fn face_triangles(&mut self, id: FeatureId) -> &[(MeshId, Arc<[u32]>)] {
        let finder = &mut self.tools.finder;
        finder.surfaces.entry(id).or_insert_with(|| {
            let found = finder.features.surface(&self.data, id).into_iter();
            found.map(|(mesh, list)| (mesh, list.into())).collect()
        })
    }

    /// The triangles and lines of a feature in the frame of its instance.
    pub(super) fn drawn(&mut self, id: FeatureId) -> Arc<Drawn> {
        Arc::clone(&self.picture(id).drawn)
    }

    /// Draws a feature over the scene.
    pub(super) fn paint_feature(&mut self, painter: &Painter, feature: &Feature, color: Color32) {
        let key = (
            self.picture.last,
            self.data.arrangement(),
            [color, self.look.ground],
        );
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
        let mut fill = Mesh {
            indices: (drawn.fill.iter().filter(is_seen).flatten().copied()).collect(),
            vertices: corners.iter().map(vertex).collect(),
            ..Mesh::default()
        };
        // Of one that reaches behind the eye the part before it.
        for triangle in drawn.fill.iter().filter(|t| !is_seen(t)) {
            let whole = triangle.map(|i| place.point(drawn.corners[i as usize]));
            let part = self.project_polygon(&whole);
            let first = fill.vertices.len() as u32;
            (fill.vertices).extend(part.iter().map(|p| vertex(&Some(*p))));
            for i in 2..part.len() as u32 {
                fill.add_triangle(first, first + i - 1, first + i);
            }
        }
        let dark = self.look.under(190);
        let mut shapes = vec![Shape::mesh(fill)];
        let width = match feature.kind {
            FeatureKind::Edge => 3.5,
            _ => 1.5,
        };
        let mut draw = |line: Vec<Pos2>| {
            if line.len() < 2 {
                return;
            }
            if feature.kind == FeatureKind::Edge {
                shapes.push(Shape::line(line.clone(), Stroke::new(width + 2.0, dark)));
            }
            shapes.push(Shape::line(line, Stroke::new(width, color)));
        };
        for line in &drawn.lines {
            let mut run: Vec<Pos2> = Vec::new();
            for pair in line.windows(2) {
                let ends = [pair[0], pair[1]].map(|p| place.point(p));
                let Some(([from, to], part)) = self.project_part(ends) else {
                    draw(std::mem::take(&mut run));
                    continue;
                };
                if run.is_empty() {
                    run.push(from);
                }
                run.push(to);
                if part[1] < 1.0 {
                    draw(std::mem::take(&mut run));
                }
            }
            draw(run);
        }
        shapes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::screen::SEEN;
    use ecad_field::geometry::add;
    use ecad_model::Board;
    use egui::vec2;
    use pcb_scene3d::loaders::NoModels;
    use pcb_scene3d::mesh::{Mesh as Body, circle};
    use pcb_scene3d::{Material, Scene};
    use std::collections::BTreeSet;

    fn shown_body(body: Body, metal: Material, frames: usize) -> Scene3dView {
        let scene = Scene {
            materials: vec![metal],
            meshes: vec![body],
            ..Scene::default()
        };
        let part = Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels);
        let mut data = Scene3dData::default();
        (data.append(&part, &Transform::IDENTITY, 1, 0)).unwrap();
        let mut view = Scene3dView::new(Arc::new(data));
        let ctx = Context::default();
        for _ in 0..frames {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                view.show(ui, &BTreeSet::new());
            });
            out.textures_delta.clear();
        }
        view
    }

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
        let mut view = shown_body(body, metal, 2);
        let data = Arc::clone(&view.data);
        let topology = view.tools.finder.features.topology(&data, &data.meshes[0]);
        let topology = topology.topology;
        let all: usize = topology.edges.iter().map(|e| e.points.len()).sum();
        assert!(all > 2 * 400 * 24);
        let rect = view.picture.last.0;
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
        let metal = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
        let mut view = shown_body(body, metal, 1);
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
        let rect = view.picture.last.0;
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

    /// Measure mode over a sheet too large for one frame, where there are no threads.
    fn over_a_large_sheet() -> (Scene3dView, crate::canvas::fixture::Harness) {
        let mut grid = Body::new("grid", 0);
        let n = 60_u32;
        let p = |i: u32, k: u32| [f64::from(i) - 30.0, f64::from(k) - 30.0, 0.0];
        for i in 0..n {
            for k in 0..n {
                grid.triangle(p(i, k), p(i + 1, k), p(i + 1, k + 1));
                grid.triangle(p(i, k), p(i + 1, k + 1), p(i, k + 1));
            }
        }
        let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
        let part = Scene3dData::from_meshes([(grid, metal)]);
        assert!(part.triangle_count() > PER_FRAME);
        let mut scene = Scene3dData::default();
        (scene.append(&part, &Transform::IDENTITY, 1, 0)).unwrap();
        let mut view = Scene3dView::new(Arc::new(scene));
        view.tools.finder.preparing.has_threads = false;
        view.set_measuring(true);
        view.measure.quantity = crate::measure::Quantity::Clearance;
        let mut harness = crate::canvas::fixture::Harness::new();
        for _ in 0..2 {
            harness.frame_only(|ui| drop(view.show(ui, &BTreeSet::new())));
        }
        (view, harness)
    }

    /// PV-ASM-7.8
    #[test]
    fn without_threads_a_large_part_waits_for_a_pointer_that_rests() {
        let (mut view, mut harness) = over_a_large_sheet();
        let mut frame = |view: &mut Scene3dView, x: f32| {
            harness.hover(x, 300.0);
            harness.frame_only(|ui| drop(view.show(ui, &BTreeSet::new())));
            let state = view.measure_state().unwrap();
            assert_eq!(
                state.hovered.is_none(),
                state.problem == Some(crate::measure::MeasureError::Pending)
            );
            state.hovered.is_some()
        };
        for i in 0..REST {
            assert!(!frame(&mut view, 400.0 + i as f32));
        }
        let later = (0..5).position(|_| frame(&mut view, 400.0));
        assert!(later.is_some_and(|n| n > 0));
        assert_eq!(view.tools.finder.preparing.wanted.len(), 0);
    }

    /// PV-ASM-7.8
    #[test]
    fn a_large_part_beside_the_pointer_is_looked_at_too() {
        let (mut view, mut harness) = over_a_large_sheet();
        // Where nothing is hit, and nothing says that something is missing.
        let at = view.seen([5.0, -30.0, 0.0]).unwrap() + vec2(0.0, 4.0);
        harness.hover(at.x, at.y);
        let mut hovered = None;
        for _ in 0..REST + 5 {
            harness.frame_only(|ui| drop(view.show(ui, &BTreeSet::new())));
            hovered = view.measure_state().unwrap().hovered;
        }
        assert!(hovered.is_some());
    }

    /// PV-V3D-10.2
    #[test]
    fn a_face_lights_up_as_it_is_now() {
        use crate::scene3d::SetupAnchor;
        let mut body = Body::new("plate", 0);
        body.prism(&[circle([0.0; 2], 5.0, 4)], -0.8, 0.8);
        let metal = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
        let mut view = shown_body(body, metal, 1);
        let mesh = view.data.meshes[0].clone();
        let given = |t: u32| SuppliedFeature {
            number: 1,
            kind: FeatureKind::Face,
            shape: crate::assembly::Shape::Plane {
                point: [0.0, 0.0, 0.8],
                normal: [0.0, 0.0, 1.0],
            },
            triangles: vec![(mesh.id, t)],
            outline: Vec::new(),
        };
        let revision = view.data.instance_revision(1).unwrap();
        let face = FeatureId {
            mesh: MeshId {
                instance: 1,
                ..MeshId::default()
            },
            revision,
            part: FeaturePart::Supplied(1),
        };
        let anchor = SetupAnchor::Surface {
            face,
            point: [0.0; 3],
        };
        for t in [0, 2] {
            view.supply_features(1, vec![given(t)]).unwrap();
            let lit = view.setup_highlight(anchor, Color32::RED, 1.0).unwrap();
            let triangles = lit.surfaces[0].triangles.as_ref().unwrap();
            let first = t as usize * 3;
            assert_eq!(**triangles, mesh.indices[first..first + 3]);
        }
    }

    /// PV-V3D-10.2
    #[test]
    fn a_face_takes_its_coat_along_also_when_that_comes_later() {
        use crate::assembly::Shape as Of;
        use crate::scene3d::SetupAnchor;
        use ecad_model::geometry::{Contour, Point, mm};
        let board = Board {
            thickness: mm(1.6),
            copper_layer_count: 2,
            outlines: vec![Contour::rect(
                Point::new(mm(0.0), mm(0.0)),
                Point::new(mm(30.0), mm(20.0)),
            )],
            ..Board::default()
        };
        let options = pcb_scene3d::SceneOptions::default();
        let full = Arc::new(Scene3dData::build(&board, &options, &mut NoModels));
        let bare = full.filtered(|m| m.surface != crate::scene3d::Surface::Mask);
        let mut view = Scene3dView::new(Arc::new(bare));
        let features = view.features(0).unwrap();
        let top = features.iter().find(|f| {
            let mesh = view.data.mesh(f.id.mesh);
            mesh.is_some_and(|m| m.surface.is_laminate())
                && matches!(f.shape, Of::Plane { normal, .. } if normal[2] > 0.9)
        });
        let anchor = SetupAnchor::Surface {
            face: top.unwrap().id,
            point: [0.0; 3],
        };
        let meshes = |view: &mut Scene3dView| {
            let lit = view.setup_highlight(anchor, Color32::RED, 1.0);
            lit.unwrap().surfaces.len()
        };
        assert_eq!(meshes(&mut view), 1);
        view.set_data(full);
        assert_eq!(meshes(&mut view), 2);
    }
}
