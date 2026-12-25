//! Materials in the 3D view: which colour each part of a mesh has, what is under the pointer, and the
//! interfaces between regions.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use ecad_field::geometry::{add, scaled, sub};
use ecad_field::{Plane, V3};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use super::highlight::share;
use super::layers::Filter;
use super::{BufferKey, CpuMesh, PickKey, Remembered, Scene3dData, Scene3dEvents, Scene3dView};
use crate::field::pick::{Candidate, Picker};
use crate::material::{
    Channel, Checked, CheckedInterface, ContactPatch, Cover, Interface, InterfaceSide, Mark,
    MaterialMap, MaterialView, Memory, Others, RegionId, Sign, area, colors, interface_of, period,
};

/// How a piece of a mesh is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Look {
    pub color: [f32; 4],
    /// `u_pattern` in `scene.frag`.
    pub pattern: i32,
    /// The size of the pattern on the surface, in the unit of the mesh.
    pub period: f32,
    /// How much of it is seen, from 0 to 1.
    pub presence: f32,
    /// How far it fades toward the background.
    pub fade: f32,
}

/// A mesh, or the triangles of it that one region has.
#[derive(Debug, Clone)]
pub(super) struct Piece {
    pub look: Look,
    /// Its triangles when they are not all of the mesh.
    pub indices: Option<Arc<[u32]>>,
}

impl Look {
    /// One colour without a pattern.
    pub fn plain(color: Color32, presence: f32, fade: f32) -> Self {
        Self {
            color: rgba(color.to_opaque()),
            pattern: Sign::Plain as i32,
            period: 0.0,
            presence,
            fade,
        }
    }
}

impl From<Look> for Piece {
    /// All of a mesh.
    fn from(look: Look) -> Self {
        Self {
            look,
            indices: None,
        }
    }
}

/// Some triangles of a mesh that are marked over everything else.
#[derive(Debug, Clone)]
pub(super) struct Marked {
    pub mesh: usize,
    pub indices: Option<Arc<[u32]>>,
    pub sign: Sign,
    /// The width of its stripes, in millimetres.
    pub period: f32,
}

/// The materials of one frame, for drawing and picking.
#[derive(Debug)]
pub(super) struct MaterialFrame {
    checked: Arc<Checked>,
    /// By the place of the region.
    looks: Vec<Look>,
    /// The surfaces of the interface looked at.
    pub marked: Vec<Marked>,
    /// The places of the interfaces whose patch is drawn.
    patches: Vec<usize>,
}

/// All that a [`MaterialFrame`] depends on.
#[derive(Debug, Clone, PartialEq)]
struct FrameKey {
    view: MaterialView,
    dim: f32,
    net: bool,
    parts: Arc<BTreeSet<usize>>,
}

/// The materials of a view.
#[derive(Default)]
pub(super) struct Materials {
    map: Option<Arc<MaterialMap>>,
    checked: Option<Arc<Checked>>,
    memory: Memory,
    frame: Option<(FrameKey, Arc<MaterialFrame>)>,
    /// Rises with each new frame.
    serial: u64,
    picker: Picker,
    last_pick: Remembered<PickKey, Option<Hit>>,
}

/// What is under a point of the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hit {
    region: RegionId,
    /// The component in the scene.
    component: Option<usize>,
}

impl Materials {
    pub fn scene_changed(&mut self) {
        self.checked = None;
        self.frame = None;
        self.last_pick.forget();
    }
}

/// The colour of a region that several regions share the cut face of.
const MIXED: [f32; 4] = [0.6, 0.6, 0.6, 1.0];

fn rgba(color: Color32) -> [f32; 4] {
    color.to_normalized_gamma_f32()
}

impl MaterialFrame {
    fn new(key: &FrameKey, map: &MaterialMap, checked: &Arc<Checked>, scene: &Scene3dData) -> Self {
        let view = &key.view;
        let colors = colors(&map.materials, view.coloring);
        let looked_at = (view.interface.filter(|_| view.interfaces))
            .and_then(|id| interface_of(map, id))
            .filter(|(i, _)| {
                checked
                    .interfaces()
                    .get(*i)
                    .is_some_and(CheckedInterface::is_current)
            });
        let rest = match view.others {
            Others::Ghost(opacity) => share(opacity),
            Others::Hidden => 0.0,
        };
        // The regions selected by name, and those of the components that the host has selected.
        let named = view.selected.iter().filter_map(|id| checked.place(*id));
        let mut chosen: BTreeSet<usize> = named.collect();
        for (mesh, cover) in scene.meshes.iter().zip(&checked.cover) {
            if mesh.component.is_some_and(|c| key.parts.contains(&c)) {
                match cover {
                    Cover::Nothing => {}
                    Cover::Whole(region) => chosen.extend([*region]),
                    Cover::Split(list) => chosen.extend(list.iter().map(|(r, _)| *r)),
                }
            }
        }
        let looks = checked.regions().iter().enumerate().map(|(at, region)| {
            let sign = Sign::of(region.state);
            let color = region.material.and_then(|m| colors.get(m)).copied();
            let id = region.region.id;
            let is_shown = match looked_at {
                Some((_, interface)) => interface.sides.iter().any(|s| s.region == id),
                None => {
                    view.isolated.is_empty() || view.isolated.contains(&checked.group(map, region))
                }
            };
            let is_beside = !chosen.is_empty() && !chosen.contains(&at);
            let fades = key.net || is_beside && looked_at.is_none();
            Look {
                color: rgba(sign.base(color)),
                pattern: sign as i32,
                period: period(checked.areas.get(at).copied().unwrap_or_default()),
                presence: if is_shown { 1.0 } else { rest },
                fade: if fades { key.dim.clamp(0.0, 1.0) } else { 0.0 },
            }
        });
        let looks: Vec<Look> = looks.collect();
        let mut frame = Self {
            checked: Arc::clone(checked),
            looks,
            marked: Vec::new(),
            patches: Vec::new(),
        };
        if let Some((_, interface)) = looked_at {
            for (side, sign) in interface.sides.iter().zip([Sign::First, Sign::Second]) {
                frame.mark(scene, side, sign);
            }
            frame.size_stripes(scene);
        }
        if view.interfaces {
            let is_seen = |id: &RegionId| {
                let look = checked.place(*id).and_then(|at| frame.looks.get(at));
                look.is_some_and(|l| l.presence >= 1.0)
            };
            let seen = |(i, interface): &(usize, &Interface)| {
                checked.interfaces().get(*i).is_some_and(|c| c.patch)
                    && looked_at.is_none_or(|(at, _)| at == *i)
                    && interface.sides.iter().any(|s| is_seen(&s.region))
            };
            let all = map.interfaces.iter().enumerate();
            frame.patches = all.filter(seen).map(|(i, _)| i).collect();
        }
        frame
    }

    /// Gives both surfaces of an interface the stripes of the smaller one, as they lie between each
    /// other.
    fn size_stripes(&mut self, scene: &Scene3dData) {
        let mut areas = [0.0; 2];
        for mark in &self.marked {
            let mesh = scene.meshes.get(mark.mesh);
            let own = mesh.map(|m| area(m, mark.indices.as_ref().unwrap_or(&m.indices)));
            areas[usize::from(mark.sign == Sign::Second)] += own.unwrap_or_default();
        }
        let wide = 1.3 * period(areas[0].min(areas[1]));
        self.marked.iter_mut().for_each(|m| m.period = wide);
    }

    fn mark(&mut self, scene: &Scene3dData, side: &InterfaceSide, sign: Sign) {
        for face in &side.faces {
            let mesh = scene.meshes.iter().position(|m| m.id == face.mesh);
            let Some((mesh, all)) = mesh.and_then(|i| Some((i, scene.meshes.get(i)?))) else {
                continue;
            };
            let indices = face.triangles.as_ref().map(|list| {
                let corners = all.indices.as_chunks::<3>().0;
                let own = list.iter().filter_map(|t| corners.get(*t as usize));
                own.flatten().copied().collect()
            });
            self.marked.push(Marked {
                mesh,
                indices,
                sign,
                period: 0.0,
            });
        }
        if !side.faces.is_empty() {
            return;
        }
        let Some(at) = self.checked.place(side.region) else {
            return;
        };
        for (mesh, cover) in self.checked.cover.iter().enumerate() {
            match cover {
                Cover::Whole(r) if *r == at => self.marked.push(Marked {
                    mesh,
                    indices: None,
                    sign,
                    period: 0.0,
                }),
                Cover::Nothing | Cover::Whole(_) => {}
                Cover::Split(list) => {
                    let own = list.iter().filter(|(r, _)| *r == at);
                    self.marked.extend(own.map(|(_, slice)| Marked {
                        mesh,
                        indices: Some(Arc::clone(&slice.indices)),
                        sign,
                        period: 0.0,
                    }));
                }
            }
        }
    }

    /// The pieces to draw of a mesh of the scene.
    pub fn pieces(&self, mesh: usize) -> Vec<Piece> {
        let piece = |region: usize, indices| {
            let look = *self.looks.get(region)?;
            Some(Piece { look, indices })
        };
        match self.checked.cover.get(mesh) {
            Some(Cover::Whole(region)) => piece(*region, None).into_iter().collect(),
            Some(Cover::Split(list)) => {
                let slices = list.iter();
                let pieces = slices.filter_map(|(r, m)| piece(*r, Some(Arc::clone(&m.indices))));
                pieces.collect()
            }
            Some(Cover::Nothing) | None => Vec::new(),
        }
    }

    /// The look of the cut face of a mesh. That of a mesh with several regions belongs to none of
    /// them: a face does not say how far below the surface its material goes.
    pub fn cut_face(&self, mesh: usize) -> Option<Look> {
        let pieces = self.pieces(mesh);
        let first = pieces.first()?.look;
        let same = pieces.iter().all(|p| p.look == first);
        let most = pieces.iter().map(|p| p.look.presence).fold(0.0, f32::max);
        Some(if same {
            first
        } else {
            Look {
                color: MIXED,
                pattern: Sign::Plain as i32,
                period: 0.0,
                presence: most,
                fade: first.fade,
            }
        })
    }

    /// Whether any of a mesh hides what is behind it.
    pub fn is_solid(&self, mesh: usize) -> bool {
        self.pieces(mesh).iter().any(|p| p.look.presence >= 1.0)
    }
}

/// A contact patch on the screen.
struct Placed {
    id: u64,
    /// Its pieces in the scene, without what is cut away.
    shapes: Vec<Vec<V3>>,
    pieces: Vec<Vec<Pos2>>,
    /// The lines around all pieces together.
    outline: Vec<[Pos2; 2]>,
    /// The middle of its largest piece, where its text points to.
    middle: Pos2,
    top: f32,
}

/// The middle and the area of a convex shape on the screen.
fn extent(shape: &[Pos2]) -> (Pos2, f32) {
    let sum = shape
        .iter()
        .fold(vec2(0.0, 0.0), |sum, p| sum + p.to_vec2());
    let middle = (sum / shape.len().max(1) as f32).to_pos2();
    let edges = shape.iter().zip(shape.iter().cycle().skip(1));
    let twice: f32 = edges
        .map(|(a, b)| (*a - middle).x * (*b - middle).y - (*a - middle).y * (*b - middle).x)
        .sum();
    (middle, twice.abs() / 2.0)
}

/// The part of a convex shape behind a plane.
fn cut_away(shape: &[V3], plane: &Plane) -> Vec<V3> {
    let mut out = Vec::new();
    for (a, b) in shape.iter().zip(shape.iter().cycle().skip(1)) {
        let (from, to) = (plane.distance(*a), plane.distance(*b));
        if from <= 0.0 {
            out.push(*a);
        }
        if (from <= 0.0) != (to <= 0.0) {
            out.push(add(*a, scaled(sub(*b, *a), from / (from - to))));
        }
    }
    out
}

fn contains(shape: &[Pos2], p: Pos2) -> bool {
    let mut turns = shape
        .iter()
        .zip(shape.iter().cycle().skip(1))
        .map(|(a, b)| {
            let (edge, to) = (*b - *a, p - *a);
            edge.x * to.y - edge.y * to.x
        });
    let first = turns.try_fold(0.0_f32, |sign, turn| {
        if sign * turn < 0.0 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(if turn == 0.0 { sign } else { turn })
        }
    });
    matches!(first, ControlFlow::Continue(sign) if sign != 0.0)
}

/// How far around the middle of a small patch the pointer still finds it, in points.
const REACH: f32 = 7.0;

impl Placed {
    fn is_hit(&self, p: Pos2) -> bool {
        self.middle.distance(p) <= REACH || self.pieces.iter().any(|s| contains(s, p))
    }
}

impl Scene3dView {
    /// Gives the view the materials of the scene and the interfaces in it. [`Self::material_view`]
    /// says whether and how they are shown. Another map uploads no geometry of the scene, only the
    /// lists of triangles of a mesh that is divided in another way. `None` forgets the map.
    pub fn set_materials(&mut self, map: Option<Arc<MaterialMap>>) {
        let same = match (&map, &self.materials.map) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.materials.map = map;
            self.materials.scene_changed();
        }
    }

    /// The map given.
    pub fn materials(&self) -> Option<&Arc<MaterialMap>> {
        self.materials.map.as_ref()
    }

    /// The map held against the scene shown: the regions with their states, and what does not fit.
    pub fn checked_materials(&mut self) -> Option<Arc<Checked>> {
        let map = self.materials.map.as_ref()?;
        let checked = self.materials.checked.get_or_insert_with(|| {
            Arc::new(map.check_with(&self.data, &mut self.materials.memory))
        });
        Some(Arc::clone(checked))
    }

    /// The colour that a material has in this view.
    pub fn material_color(&self, material: usize) -> Option<Color32> {
        let map = self.materials.map.as_ref()?;
        let all = colors(&map.materials, self.material_view.coloring);
        all.get(material).copied()
    }

    /// The materials of this frame, when they are shown.
    pub(super) fn material_frame(&mut self) -> Option<Arc<MaterialFrame>> {
        if !self.material_view.active {
            return None;
        }
        let checked = self.checked_materials()?;
        let key = FrameKey {
            view: self.material_view.clone(),
            dim: self.dim,
            net: self.net.is_some(),
            parts: Arc::clone(&self.selected),
        };
        if let Some((last, frame)) = &self.materials.frame
            && *last == key
        {
            return Some(Arc::clone(frame));
        }
        let map = self.materials.map.as_ref()?;
        let frame = Arc::new(MaterialFrame::new(&key, map, &checked, &self.data));
        self.materials.serial += 1;
        self.materials.frame = Some((key, Arc::clone(&frame)));
        Some(frame)
    }

    /// Whether the scene is coloured by material, so that fields and vectors wait.
    pub(super) fn shows_materials(&self) -> bool {
        self.material_view.active && self.materials.map.is_some()
    }

    /// Names what is shown of the materials. `None` while they are not.
    pub(super) fn material_serial(&mut self) -> Option<u64> {
        self.material_frame().map(|_| self.materials.serial)
    }

    /// The region at a screen position of the last frame, also without the pointer there. What is
    /// see-through or hidden is passed. `None` too while materials are not shown.
    pub fn region_at(&mut self, at: Pos2) -> Option<RegionId> {
        let (rect, _) = self.last;
        let shown = self.filter();
        let hit = rect.contains(at).then(|| self.region(rect, &shown, at));
        hit?.map(|hit| hit.region)
    }

    /// The interface whose contact patch is at a screen position of the last frame. It is found
    /// before the regions, as it is drawn over them.
    pub fn interface_at(&mut self, at: Pos2) -> Option<u64> {
        let shown = self.filter();
        let placed = self.place_interfaces(&shown);
        placed.iter().rev().find(|p| p.is_hit(at)).map(|p| p.id)
    }

    /// The component that is seen at a point while materials are shown.
    pub(super) fn part_of_region(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<usize> {
        self.region(rect, shown, at)?.component
    }

    fn region(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Hit> {
        let fields = self.solid_frame();
        let frame = fields.materials.as_ref()?;
        let key = self.pick_key(rect, shown, at);
        if let Some(hit) = self.materials.last_pick.get(&key) {
            return hit;
        }
        let (origin, dir) = self.ray_at(rect, at);
        let cut = &fields.cut;
        let mut surfaces: Vec<(Option<usize>, Candidate<'_>)> = Vec::new();
        for cap in cut.caps.iter().filter(|c| !c.on_net) {
            let is_found = |m: &CpuMesh| shown.has(m) && fields.blocks(cap.of, m);
            if let Some(mesh) = cap.mesh().filter(|m| is_found(m)) {
                let of = match frame.checked.cover.get(cap.of) {
                    Some(Cover::Whole(region)) => Some(*region),
                    Some(Cover::Split(_) | Cover::Nothing) | None => None,
                };
                let clip = cut.of(mesh);
                surfaces.push((of, surface(mesh, clip, true)));
            }
        }
        for (mesh, cover) in self.data.meshes.iter().zip(&frame.checked.cover) {
            if !shown.has(mesh) {
                continue;
            }
            let clip = cut.of(mesh);
            let solid = |r: &usize| {
                let look = frame.looks.get(*r);
                fields.finds(mesh.id, look.is_some_and(|l| l.presence >= 1.0))
            };
            match cover {
                Cover::Whole(r) if solid(r) => {
                    surfaces.push((Some(*r), surface(mesh, clip, false)));
                }
                Cover::Nothing | Cover::Whole(_) => {}
                Cover::Split(list) => {
                    let list = list.iter().filter(|(r, _)| solid(r));
                    surfaces.extend(list.map(|(r, m)| (Some(*r), surface(m, clip, false))));
                }
            }
        }
        let used: HashSet<BufferKey> = surfaces
            .iter()
            .map(|(_, c)| BufferKey::of(c.mesh))
            .collect();
        let picker = &mut self.materials.picker;
        picker.keep(|key| used.contains(key));
        let (origin, dir) = (origin.map(f64::from), dir.map(f64::from));
        let found = picker.nearest(surfaces.iter().map(|(_, c)| c), origin, dir);
        let hit = found.and_then(|(place, _)| {
            let (region, candidate) = surfaces.get(place)?;
            Some(Hit {
                region: frame.checked.regions().get((*region)?)?.region.id,
                component: candidate.mesh.component,
            })
        });
        self.materials.last_pick.put(key, hit)
    }

    /// Adds what the pointer finds of the materials to the events of a frame.
    pub(super) fn material_events(
        &mut self,
        rect: Rect,
        shown: &Filter,
        hovered: Option<Pos2>,
        clicked: Option<Pos2>,
        ev: &mut Scene3dEvents,
    ) {
        if !self.shows_materials() {
            return;
        }
        if let Some(at) = hovered {
            ev.interface_hovered = self.interface_at(at);
            if ev.interface_hovered.is_none() {
                ev.region_hovered = self.region(rect, shown, at).map(|h| h.region);
            }
        }
        if let Some(at) = clicked {
            ev.interface_clicked = self.interface_at(at);
            if ev.interface_clicked.is_none() {
                ev.region_clicked = Some(self.region(rect, shown, at).map(|h| h.region));
            }
        }
    }

    fn place_interfaces(&mut self, shown: &Filter) -> Vec<Placed> {
        let Some(frame) = self.material_frame() else {
            return Vec::new();
        };
        let Some(map) = self.materials.map.clone() else {
            return Vec::new();
        };
        let has_mesh = |id: RegionId| {
            let region = frame.checked.region(id);
            let mut parts = region.into_iter().flat_map(|r| &r.region.parts);
            parts.any(|p| self.data.mesh(p.mesh).is_some_and(|m| shown.has(m)))
        };
        let all = frame.patches.iter().filter_map(|i| map.interfaces.get(*i));
        let all = all.filter(|i| i.sides.iter().any(|s| has_mesh(s.region)));
        all.filter_map(|i| self.place_interface(i)).collect()
    }

    fn place_interface(&self, interface: &Interface) -> Option<Placed> {
        let clip = self.clip.as_ref().filter(|c| c.cuts_everything());
        let planes: Vec<&Plane> = clip.into_iter().flat_map(super::Clip::planes).collect();
        let polygons = &interface.patch.as_ref()?.polygons;
        let (mut shapes, mut pieces) = (Vec::new(), Vec::new());
        // An edge that two pieces share is inside.
        let mut edges: BTreeMap<[[i64; 3]; 2], (usize, [Pos2; 2])> = BTreeMap::new();
        for polygon in polygons {
            let left =
                (planes.iter()).fold(polygon.clone(), |shape, plane| cut_away(&shape, plane));
            let on_screen = left.iter().map(|p| self.project(p.map(|v| v as f32)));
            // A piece that reaches behind the eye has no shape on the screen.
            let Some(points) = on_screen.collect::<Option<Vec<Pos2>>>() else {
                continue;
            };
            if points.len() < 3 {
                continue;
            }
            let places = left.iter().map(|p| p.map(|v| (v * 1e4).round() as i64));
            let places: Vec<[i64; 3]> = places.collect();
            for i in 0..points.len() {
                let next = (i + 1) % points.len();
                let mut key = [places[i], places[next]];
                key.sort_unstable();
                let edge = edges.entry(key).or_insert((0, [points[i], points[next]]));
                edge.0 += 1;
            }
            pieces.push(points);
            shapes.push(left);
        }
        let outline = edges.into_values().filter(|(n, _)| *n == 1).map(|(_, e)| e);
        let outline = outline.collect();
        let sizes = pieces.iter().map(|piece| (piece, extent(piece)));
        let (largest, (middle, _)) = sizes.max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))?;
        let top = largest.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        Some(Placed {
            id: interface.id,
            outline,
            middle,
            top,
            shapes,
            pieces,
        })
    }

    /// Draws the contact patches with the text of both links.
    pub(super) fn paint_interfaces(&mut self, painter: &Painter, shown: &Filter) {
        let placed = self.place_interfaces(shown);
        let Some(map) = self.materials.map.clone() else {
            return;
        };
        for patch in &placed {
            let Some((_, interface)) = interface_of(&map, patch.id) else {
                continue;
            };
            let is_looked_at = self.material_view.interface == Some(patch.id);
            let link = match self.material_view.channel {
                Channel::Electrical => &interface.electrical,
                Channel::Thermal => &interface.thermal,
            };
            let mark = Mark::from(link);
            // The marked surfaces of the interface looked at stay to be seen.
            if !is_looked_at {
                let color = mark.color();
                let fill =
                    |points: Vec<Pos2>, color| Shape::convex_polygon(points, color, Stroke::NONE);
                let faint = color.gamma_multiply(mark.strength());
                painter.extend(patch.pieces.iter().map(|p| fill(p.clone(), faint)));
                let step = interface.patch.as_ref().map_or(1.0, ContactPatch::step);
                for stripe in patch.shapes.iter().flat_map(|s| mark.stripes_on(s, step)) {
                    let points = stripe.iter().map(|p| self.project(p.map(|v| v as f32)));
                    if let Some(points) = points.collect::<Option<Vec<Pos2>>>() {
                        painter.add(fill(points, color));
                    }
                }
            }
            let width = if is_looked_at { 3.0 } else { 1.5 };
            let line = |e: &[Pos2; 2]| Shape::line_segment(*e, Stroke::new(width, mark.color()));
            painter.extend(patch.outline.iter().map(line));
        }
        // Texts lie over all patches. More than a few would hide them, and the scene.
        let few = placed.len() <= LABELS;
        let mut taken = Vec::new();
        for patch in &placed {
            if !few && self.material_view.interface != Some(patch.id) {
                continue;
            }
            if let Some((_, interface)) = interface_of(&map, patch.id) {
                let text = format!(
                    "{}\nElectrical: {}\nThermal: {}",
                    interface.name, interface.electrical, interface.thermal
                );
                label(painter, patch, text, &mut taken);
            }
        }
    }
}

fn surface<'a>(mesh: &'a CpuMesh, clip: Option<&'a super::Clip>, cut_face: bool) -> Candidate<'a> {
    Candidate {
        mesh,
        clip,
        cut_face,
        parts: Vec::new(),
    }
}

/// Patches up to which each one has its text beside it.
const LABELS: usize = 6;

/// A text on a dark plate above a patch, with a line down to it. It goes above the plates that are
/// there already where it would lie on one.
fn label(painter: &Painter, patch: &Placed, text: String, taken: &mut Vec<Rect>) {
    let ink = Color32::from_gray(240);
    let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), ink);
    let foot = pos2(patch.middle.x, patch.top - 14.0);
    let text_at = Align2::CENTER_BOTTOM.anchor_size(foot, galley.size());
    let mut plate = text_at.expand2(vec2(5.0, 3.0));
    while let Some(other) = taken.iter().find(|r| r.intersects(plate)) {
        plate = plate.translate(vec2(0.0, other.top() - 2.0 - plate.bottom()));
    }
    painter.line_segment([plate.center_bottom(), patch.middle], Stroke::new(1.0, ink));
    painter.circle_filled(patch.middle, 2.5, ink);
    painter.rect_filled(plate, 3.0, Color32::from_black_alpha(190));
    painter.galley(plate.min + vec2(5.0, 3.0), galley, ink);
    taken.push(plate);
}
