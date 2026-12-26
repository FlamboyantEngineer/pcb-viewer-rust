//! Materials in the 3D view: which colour each part of a mesh has, what is under the pointer, and the
//! interfaces between regions.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use ecad_field::V3;
use ecad_field::geometry::{add, scaled};
use egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use pcb_scene3d::math::clip_convex;

use super::flat::flat_polygon;
use super::highlight::share;
use super::layers::Filter;
use super::{
    BufferKey, CpuMesh, Hit, PickKey, Remembered, Scene3dData, Scene3dEvents, Scene3dLook,
    Scene3dView, SceneWord,
};
use crate::field::pick::{Candidate, Picker};
use crate::material::{
    Channel, Checked, CheckedInterface, ContactPatch, Cover, Interface, InterfaceSide, Link, Mark,
    MaterialMap, MaterialView, Memory, Others, Part, RegionId, Sign, area_in_scene, colors,
    interface_of, period,
};
use crate::plate::Plate;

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
    last_pick: Remembered<PickKey, Option<OnRegion>>,
    patches: Remembered<PatchKey, Arc<Vec<Patch>>>,
    placed: Remembered<PlacedKey, Arc<Vec<Placed>>>,
    /// How many patches were put on the screen so far.
    #[cfg(test)]
    placings: usize,
}

/// What is under a point of the view.
#[derive(Debug, Clone, Copy, PartialEq)]
struct OnRegion {
    /// `None` for a cut face through several regions.
    region: Option<RegionId>,
    hit: Hit,
}

impl Materials {
    /// Another map divides many meshes as the last one did, so those lists stay. Without one nothing
    /// does but the number of the frames, which no later frame has.
    fn set_map(&mut self, map: Option<Arc<MaterialMap>>) {
        if map.is_none() {
            let serial = self.serial;
            *self = Self {
                serial,
                ..Self::default()
            };
        }
        self.map = map;
        self.checked = None;
        self.frame = None;
        self.last_pick.forget();
    }

    /// The scene is another one. What belongs to meshes that it does not have is let go.
    pub fn scene_changed(&mut self, scene: &Scene3dData) {
        self.checked = None;
        self.frame = None;
        self.last_pick.forget();
        self.picker.retain(&scene.meshes);
        self.memory.sweep();
    }

    /// The meshes of the scene are somewhere else. Only patches depend on that.
    pub fn scene_moved(&mut self, scene: &Scene3dData) {
        let Some((map, checked)) = self.map.as_ref().zip(self.checked.as_mut()) else {
            return;
        };
        if checked.is_moved(map, scene) {
            self.frame = None;
            Arc::make_mut(checked).check_patches(map, scene);
        }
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
        let looked_at = (view.looked_at())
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
        let sides: BTreeSet<usize> = (looked_at.iter())
            .flat_map(|(_, interface)| &interface.sides)
            .flat_map(|side| checked.seen_in(side.region))
            .collect();
        let looks = checked.regions().iter().enumerate().map(|(at, region)| {
            let sign = Sign::of(region.state);
            let color = region.material.and_then(|m| colors.get(m)).copied();
            let is_shown = if looked_at.is_some() {
                sides.contains(&at)
            } else {
                view.isolated.is_empty() || view.isolated.contains(&checked.group(map, region))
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
                let mut looks = checked.seen_in(*id).filter_map(|at| frame.looks.get(at));
                looks.any(|l| l.presence >= 1.0)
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
            let own = mesh.map(|m| area_in_scene(m, mark.indices.as_ref().unwrap_or(&m.indices)));
            areas[usize::from(mark.sign == Sign::Second)] += own.unwrap_or_default();
        }
        let wide = 1.3 * period(areas[0].min(areas[1]));
        self.marked.iter_mut().for_each(|m| m.period = wide);
    }

    fn mark(&mut self, scene: &Scene3dData, side: &InterfaceSide, sign: Sign) {
        let faces = if side.faces.is_empty() {
            // One without a material has no look of its own to be found by.
            self.checked.bare_parts(side.region).unwrap_or_default()
        } else {
            &side.faces
        };
        for face in faces {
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
        if !faces.is_empty() {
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
                    self.marked.extend(own.map(|(_, triangles)| Marked {
                        mesh,
                        indices: Some(Arc::clone(triangles)),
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
                let pieces = slices.filter_map(|(r, list)| piece(*r, Some(Arc::clone(list))));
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

/// A contact patch in the scene, without what the clip takes away.
struct Patch {
    /// The place of the interface in the map.
    interface: usize,
    pieces: Vec<Vec<V3>>,
    stripes: Vec<Vec<V3>>,
    /// The lines around all pieces together.
    outline: Vec<[V3; 2]>,
}

/// All that the patches in the scene depend on: the materials ([`Materials::serial`]), the clip and
/// what is shown.
#[derive(Debug, Clone, PartialEq)]
struct PatchKey {
    frame: u64,
    clip: Option<super::Clip>,
    shown: Filter,
}

/// What the patches on the screen depend on: also the rectangle and the matrix of the last frame.
type PlacedKey = (PatchKey, (Rect, [f32; 16]));

/// A contact patch on the screen.
struct Placed {
    interface: usize,
    id: u64,
    pieces: Vec<Vec<Pos2>>,
    stripes: Vec<Vec<Pos2>>,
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
        let same = match (&map, &self.values.materials.map) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.values.materials.set_map(map);
        }
    }

    /// The map given.
    pub fn materials(&self) -> Option<&Arc<MaterialMap>> {
        self.values.materials.map.as_ref()
    }

    /// The map held against the scene shown: the regions with their states, and what does not fit.
    pub fn checked_materials(&mut self) -> Option<Arc<Checked>> {
        let map = self.values.materials.map.as_ref()?;
        let checked = self.values.materials.checked.get_or_insert_with(|| {
            Arc::new(map.check_with(&self.data, &mut self.values.materials.memory))
        });
        Some(Arc::clone(checked))
    }

    /// The colour that a material has in this view.
    pub fn material_color(&self, material: usize) -> Option<Color32> {
        let map = self.values.materials.map.as_ref()?;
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
            net: self.given.net.is_some(),
            parts: Arc::clone(&self.picture.selected),
        };
        if let Some((last, frame)) = &self.values.materials.frame
            && *last == key
        {
            return Some(Arc::clone(frame));
        }
        let map = self.values.materials.map.as_ref()?;
        let frame = Arc::new(MaterialFrame::new(&key, map, &checked, &self.data));
        self.values.materials.serial += 1;
        self.values.materials.frame = Some((key, Arc::clone(&frame)));
        Some(frame)
    }

    /// Whether the scene is coloured by material, so that fields and vectors wait.
    pub(super) fn shows_materials(&self) -> bool {
        self.material_view.active && self.values.materials.map.is_some()
    }

    /// Names what is shown of the materials. `None` while they are not.
    pub(super) fn material_serial(&mut self) -> Option<u64> {
        self.material_frame().map(|_| self.values.materials.serial)
    }

    /// The region at a screen position of the last frame, also without the pointer there. What is
    /// see-through or hidden is passed. `None` too while materials are not shown.
    pub fn region_at(&mut self, at: Pos2) -> Option<RegionId> {
        let (rect, _) = self.picture.last;
        let shown = self.filter();
        let hit = rect.contains(at).then(|| self.region(rect, &shown, at));
        hit??.region
    }

    /// The interface whose contact patch is at a screen position of the last frame. It is found
    /// before the regions, as it is drawn over them.
    pub fn interface_at(&mut self, at: Pos2) -> Option<u64> {
        let placed = self.place_interfaces(&self.filter());
        placed.iter().rev().find(|p| p.is_hit(at)).map(|p| p.id)
    }

    /// What is seen at a point while materials are shown.
    pub(super) fn hit_of_region(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Hit> {
        Some(self.region(rect, shown, at)?.hit)
    }

    fn region(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<OnRegion> {
        let fields = self.solid_frame();
        let frame = fields.materials.as_ref()?;
        let key = self.pick_key(rect, shown, at);
        if let Some(hit) = self.values.materials.last_pick.get(&key) {
            return hit;
        }
        let (origin, dir) = self.ray_at(rect, at);
        let cut = &fields.cut;
        // The region of each surface, if it has one, and whether it is a cut face.
        let mut surfaces: Vec<(Option<usize>, Cow<'_, CpuMesh>, bool)> = Vec::new();
        for cap in cut.caps.iter().filter(|c| !c.on_net) {
            let is_found = |m: &CpuMesh| shown.takes_pointer(m) && fields.blocks(cap.of, m);
            if let Some(mesh) = cap.mesh().filter(|m| is_found(m)) {
                let of = match frame.checked.cover.get(cap.of) {
                    Some(Cover::Whole(region)) => Some(*region),
                    Some(Cover::Split(_) | Cover::Nothing) | None => None,
                };
                surfaces.push((of, Cow::Borrowed(mesh), true));
            }
        }
        for (mesh, cover) in self.data.meshes.iter().zip(&frame.checked.cover) {
            if !shown.takes_pointer(mesh) {
                continue;
            }
            let solid = |r: &usize| {
                let look = frame.looks.get(*r);
                fields.finds(mesh.id, look.is_some_and(|l| l.presence >= 1.0))
            };
            match cover {
                Cover::Whole(r) if solid(r) => {
                    surfaces.push((Some(*r), Cow::Borrowed(mesh), false));
                }
                Cover::Nothing | Cover::Whole(_) => {}
                Cover::Split(list) => {
                    let list = list.iter().filter(|(r, _)| solid(r));
                    surfaces.extend(list.map(|(r, triangles)| {
                        let part = CpuMesh {
                            indices: Arc::clone(triangles),
                            ..mesh.clone()
                        };
                        (Some(*r), Cow::Owned(part), false)
                    }));
                }
            }
        }
        let used = surfaces.iter().map(|(_, m, _)| BufferKey::of(m));
        let used: HashSet<BufferKey> = used.collect();
        let picker = &mut self.values.materials.picker;
        picker.keep(|key| used.contains(key));
        let (origin, dir) = (origin.map(f64::from), dir.map(f64::from));
        let candidates = surfaces.iter().map(|(_, mesh, cut_face)| Candidate {
            mesh,
            clip: cut.of(mesh),
            cut_face: *cut_face,
            parts: Vec::new(),
        });
        let found = picker.nearest(candidates, origin, dir);
        let hit = found.and_then(|(place, distance)| {
            let (region, mesh, cut_face) = surfaces.get(place)?;
            let region = region.and_then(|r| frame.checked.regions().get(r));
            Some(OnRegion {
                region: region.map(|r| r.region.id),
                hit: Hit {
                    mesh: mesh.id,
                    component: mesh.component,
                    world: add(origin, scaled(dir, distance)),
                    cut_face: *cut_face,
                },
            })
        });
        self.values.materials.last_pick.put(key, hit)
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
                ev.region_hovered = self.region(rect, shown, at).and_then(|h| h.region);
            }
        }
        if let Some(at) = clicked {
            ev.interface_clicked = self.interface_at(at);
            if ev.interface_clicked.is_none() {
                ev.region_clicked = Some(self.region(rect, shown, at).and_then(|h| h.region));
            }
        }
    }

    /// The patches in the scene. The camera does not matter to them.
    fn patches(&mut self, shown: &Filter) -> Option<(PatchKey, Arc<Vec<Patch>>)> {
        let frame = self.material_frame()?;
        let key = PatchKey {
            frame: self.values.materials.serial,
            clip: self.clip.clone().filter(super::Clip::cuts_everything),
            shown: shown.clone(),
        };
        if let Some(patches) = self.values.materials.patches.get(&key) {
            return Some((key, patches));
        }
        let map = self.values.materials.map.clone()?;
        let mut patches = Vec::new();
        if !frame.patches.is_empty() {
            let index = self.data.index();
            let has_mesh = |id: RegionId| {
                let region = frame.checked.shape(id);
                let mut parts = region.into_iter().flat_map(|r| &r.parts);
                let mesh = |p: &Part| self.data.meshes.get(*index.get(&p.mesh)?);
                parts.any(|p| mesh(p).is_some_and(|m| shown.has(m)))
            };
            let all = frame.patches.iter();
            let all = all.filter_map(|i| Some((*i, map.interfaces.get(*i)?)));
            let all = all.filter(|(_, i)| i.sides.iter().any(|s| has_mesh(s.region)));
            patches.extend(all.filter_map(|(i, interface)| {
                let patch = interface.patch.as_ref()?;
                // The marked surfaces of the interface looked at stay to be seen.
                let is_looked_at = self.material_view.looked_at() == Some(interface.id);
                let mark = (!is_looked_at).then(|| Mark::from(self.link(interface)));
                Some(Patch::new(i, patch, key.clip.as_ref(), mark))
            }));
        }
        let patches = self
            .values
            .materials
            .patches
            .put(key.clone(), Arc::new(patches));
        Some((key, patches))
    }

    /// The link of an interface that is shown.
    fn link<'a>(&self, interface: &'a Interface) -> &'a Link {
        match self.material_view.channel {
            Channel::Electrical => &interface.electrical,
            Channel::Thermal => &interface.thermal,
        }
    }

    fn place_interfaces(&mut self, shown: &Filter) -> Arc<Vec<Placed>> {
        let Some((key, patches)) = self.patches(shown) else {
            return Arc::default();
        };
        let key = (key, self.picture.last);
        if let Some(placed) = self.values.materials.placed.get(&key) {
            return placed;
        }
        let Some(map) = self.values.materials.map.clone() else {
            return Arc::default();
        };
        #[cfg(test)]
        {
            self.values.materials.placings += patches.len();
        }
        let placed = patches.iter().filter_map(|patch| {
            let id = map.interfaces.get(patch.interface)?.id;
            self.place(patch, id)
        });
        let placed = Arc::new(placed.collect());
        self.values.materials.placed.put(key, placed)
    }

    fn place(&self, patch: &Patch, id: u64) -> Option<Placed> {
        let on_screen = |shapes: &[Vec<V3>]| -> Vec<Vec<Pos2>> {
            let shapes = shapes.iter().map(|s| self.project_polygon(s));
            shapes.filter(|s| !s.is_empty()).collect()
        };
        let pieces = on_screen(&patch.pieces);
        let sizes = pieces.iter().map(|piece| (piece, extent(piece)));
        let (largest, (middle, _)) = sizes.max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))?;
        let top = largest.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let outline = patch.outline.iter();
        Some(Placed {
            interface: patch.interface,
            id,
            stripes: on_screen(&patch.stripes),
            outline: outline.filter_map(|e| self.project_segment(*e)).collect(),
            middle,
            top,
            pieces,
        })
    }

    /// Draws the contact patches with the text of both links.
    pub(super) fn paint_interfaces(&mut self, painter: &Painter, shown: &Filter) {
        let placed = self.place_interfaces(shown);
        let Some(map) = self.values.materials.map.clone() else {
            return;
        };
        let interface = |patch: &Placed| map.interfaces.get(patch.interface);
        let looked_at = self.material_view.looked_at();
        for patch in placed.iter() {
            let Some(interface) = interface(patch) else {
                continue;
            };
            let is_looked_at = looked_at == Some(patch.id);
            let mark = Mark::from(self.link(interface));
            let color = mark.color();
            if !is_looked_at {
                let fill =
                    |points: &Vec<Pos2>, color| flat_polygon(points.clone(), color, Stroke::NONE);
                let faint = color.gamma_multiply(mark.strength());
                painter.extend(patch.pieces.iter().map(|p| fill(p, faint)));
                painter.extend(patch.stripes.iter().map(|p| fill(p, color)));
            }
            let width = if is_looked_at { 3.0 } else { 1.5 };
            let line = |e: &[Pos2; 2]| Shape::line_segment(*e, Stroke::new(width, color));
            painter.extend(patch.outline.iter().map(line));
        }
        // Texts lie over all patches. More than a few would hide them, and the scene.
        let few = placed.len() <= LABELS;
        let (look, mut taken) = (self.look, Vec::new());
        for patch in placed.iter().filter(|p| few || looked_at == Some(p.id)) {
            if let Some(interface) = interface(patch) {
                let text = format!(
                    "{}\n{}: {}\n{}: {}",
                    interface.name,
                    look.word(SceneWord::Electrical),
                    look.link(&interface.electrical),
                    look.word(SceneWord::Thermal),
                    look.link(&interface.thermal),
                );
                label(painter, &look, patch, text, &mut taken);
            }
        }
    }
}

impl Patch {
    /// The part of a patch behind the planes of a clip, with the stripes of a mark.
    fn new(
        interface: usize,
        patch: &ContactPatch,
        clip: Option<&super::Clip>,
        mark: Option<Mark>,
    ) -> Self {
        let mut pieces = Vec::new();
        // An edge that two pieces share is inside.
        let mut edges: BTreeMap<[[i64; 3]; 2], (usize, [V3; 2])> = BTreeMap::new();
        for polygon in &patch.polygons {
            let planes = clip.into_iter().flat_map(super::Clip::planes);
            let left = planes.fold(polygon.clone(), |shape, plane| {
                clip_convex(&shape, |p| -plane.distance(p))
            });
            if left.len() < 3 {
                continue;
            }
            for (p, q) in left.iter().zip(left.iter().cycle().skip(1)) {
                let mut key = [p, q].map(|p| p.map(|v| (v * 1e4).round() as i64));
                key.sort_unstable();
                edges.entry(key).or_insert((0, [*p, *q])).0 += 1;
            }
            pieces.push(left);
        }
        let step = patch.step();
        let marks = mark.iter();
        let stripes = marks.flat_map(|m| pieces.iter().flat_map(|s| m.stripes_on(s, step)));
        let outline = edges.into_values().filter(|(n, _)| *n == 1).map(|(_, e)| e);
        Self {
            interface,
            stripes: stripes.collect(),
            outline: outline.collect(),
            pieces,
        }
    }
}

/// Patches up to which each one has its text beside it.
const LABELS: usize = 6;

/// A text on a plate above a patch, with a line down to it, clear of the plates that are there
/// already.
fn label(
    painter: &Painter,
    look: &Scene3dLook,
    patch: &Placed,
    text: String,
    taken: &mut Vec<Rect>,
) {
    let (ink, text) = (look.ink, (text, look.text_size - 2.0));
    let foot = pos2(patch.middle.x, patch.top - 11.0);
    let mut plate = Plate::new(painter, text, look.plate(), Align2::CENTER_BOTTOM, foot);
    plate.clear_of(taken, painter.clip_rect());
    let end = plate.rect.center_bottom();
    painter.line_segment([end, patch.middle], Stroke::new(1.0, ink));
    painter.circle_filled(patch.middle, 2.5, ink);
    taken.push(plate.rect);
    plate.paint(painter);
}

#[cfg(test)]
mod tests {
    use pcb_scene3d::math::translate;
    use pcb_scene3d::mesh::Mesh;

    use super::super::{ViewPreset, m32};
    use super::*;
    use crate::canvas::fixture::Harness;
    use crate::material::{Assignment, Feature, Material, Problem, Region};

    /// Two blocks of 10 x 10 x 2 mm on each other, and the square in which they touch as interface 7.
    fn stack() -> (Arc<Scene3dData>, Arc<MaterialMap>) {
        let mut data = Scene3dData::default();
        let ring = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let mut block = Mesh::new("block", 0);
        block.prism(&[ring], 0.0, 2.0);
        for (part, z) in [(0, 0.0), (1, 2.0)] {
            data.push(&block, &[], m32(&translate(0.0, 0.0, z)), Some(part));
        }
        let [lower, upper] = data.meshes.as_mut_slice() else {
            panic!("two blocks");
        };
        upper.vertices = Arc::clone(&lower.vertices);
        upper.indices = Arc::clone(&lower.indices);
        let steel = Material::new("steel", "steel");
        let regions = data.regions();
        let sides = [0, 1].map(|i| InterfaceSide::whole(&regions[i]));
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let square = square.map(|[x, y]| [x, y, 2.0]).to_vec();
        let interface = Interface {
            id: 7,
            name: "joint".into(),
            patch: Some(ContactPatch::new(&data, &sides, vec![square])),
            sides,
            electrical: Link::Isolated,
            thermal: Link::Bonded,
            provenance: None,
        };
        let map = MaterialMap {
            assignments: regions.iter().map(|r| Assignment::new(r, &steel)).collect(),
            materials: vec![steel],
            interfaces: vec![interface],
            ..MaterialMap::default()
        };
        (Arc::new(data), Arc::new(map))
    }

    fn shown(data: &Arc<Scene3dData>, map: &Arc<MaterialMap>) -> (Harness, Scene3dView) {
        let mut view = Scene3dView::new(Arc::clone(data));
        view.set_materials(Some(Arc::clone(map)));
        view.material_view.active = true;
        view.material_view.interfaces = true;
        view.camera.preset(ViewPreset::Top);
        let mut h = Harness::new();
        frame(&mut h, &mut view);
        (h, view)
    }

    fn frame(h: &mut Harness, view: &mut Scene3dView) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        h.frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    /// PV-MAT-5.8
    #[test]
    fn a_contact_is_put_on_the_screen_once_for_all_that_asks() {
        let (data, map) = stack();
        let (mut h, mut view) = shown(&data, &map);
        let at = view.project([5.0, 5.0, 2.0]).unwrap();
        frame(&mut h, &mut view);
        view.values.materials.placings = 0;
        h.hover(at.x, at.y);
        assert_eq!(frame(&mut h, &mut view).interface_hovered, Some(7));
        assert_eq!(view.values.materials.placings, 0, "nothing has changed");
        view.camera.yaw += 5.0;
        h.click(at.x, at.y);
        assert_eq!(frame(&mut h, &mut view).interface_clicked, Some(7));
        assert_eq!(view.values.materials.placings, 1);
        view.clip = Some(super::super::Clip::new(
            ecad_field::Plane::across([3.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap(),
        ));
        frame(&mut h, &mut view);
        assert_eq!(view.values.materials.placings, 2);
        let at = view.project([5.0, 5.0, 2.0]).unwrap();
        assert_eq!(view.interface_at(at), None, "it is cut away there");
    }

    /// The upper triangle of the top of a block as a face with a number.
    fn face(data: &Scene3dData, part: usize) -> Region {
        let mesh = data.meshes[part].id;
        let id = RegionId {
            instance: mesh.instance,
            component: mesh.component,
            feature: Feature::Face(1),
        };
        let triangles = Some([0].into());
        Region::new(data, id, "plating", vec![Part { mesh, triangles }]).unwrap()
    }

    /// PV-MAT-3.12
    #[test]
    fn copies_that_are_divided_alike_share_their_lists() {
        let (data, map) = stack();
        let mut map = MaterialMap::clone(&map);
        for part in [0, 1] {
            let face = face(&data, part);
            let steel = Material::new("steel", "steel");
            map.assignments.push(Assignment::new(&face, &steel));
            map.regions.push(face);
        }
        let checked = map.check(&data);
        assert_eq!(checked.problems(), []);
        let [Cover::Split(a), Cover::Split(b)] = checked.cover.as_slice() else {
            panic!("{:?}", checked.cover);
        };
        assert_eq!((a.len(), b.len()), (2, 2));
        for ((region_a, list_a), (region_b, list_b)) in a.iter().zip(b) {
            assert_ne!(region_a, region_b, "each has regions of its own");
            assert!(Arc::ptr_eq(list_a, list_b));
        }
    }

    /// PV-MAT-3.13
    #[test]
    fn the_lists_of_a_map_and_a_scene_that_are_gone_are_let_go() {
        let (data, map) = stack();
        let mut map = MaterialMap::clone(&map);
        let face = face(&data, 0);
        let steel = Material::new("steel", "steel");
        map.assignments.push(Assignment::new(&face, &steel));
        map.regions.push(face);
        let map = Arc::new(map);
        let list = |view: &mut Scene3dView| {
            let checked = view.checked_materials().unwrap();
            let Cover::Split(list) = &checked.cover[0] else {
                panic!("it is divided");
            };
            Arc::downgrade(&list[0].1)
        };
        let (_, mut view) = shown(&data, &map);
        let first = list(&mut view);
        view.set_materials(Some(Arc::new(MaterialMap::clone(&map))));
        assert!(std::sync::Weak::ptr_eq(&first, &list(&mut view)));
        view.set_materials(None);
        assert_eq!(first.strong_count(), 0);

        view.set_materials(Some(map));
        let list = list(&mut view);
        let at = view.project([5.0, 5.0, 4.0]).unwrap();
        view.material_view.interfaces = false;
        assert!(view.region_at(at).is_some());
        view.material_view.active = false;
        let corners = Arc::downgrade(&data.meshes[1].vertices);
        drop(data);
        view.set_data(Arc::new(Scene3dData::default()));
        assert_eq!(corners.strong_count(), 0, "the picker held them");
        assert_eq!(list.strong_count(), 0);
    }

    /// PV-MAT-5.7
    #[test]
    fn stripes_of_the_surfaces_looked_at_have_their_size_in_the_scene() {
        let (data, map) = stack();
        let period = |data: &Arc<Scene3dData>| {
            let (_, mut view) = shown(data, &map);
            view.material_view.interface = Some(7);
            let frame = view.material_frame().unwrap();
            assert_eq!(frame.marked.len(), 2);
            frame.marked[0].period
        };
        let same = period(&data);
        // The transform of a model has its scale. Its corners tell nothing of that.
        let mut wide = Scene3dData::clone(&data);
        for mesh in &mut wide.meshes {
            for axis in [0, 5, 10] {
                mesh.transform[axis] *= 3.0;
            }
        }
        assert!((period(&Arc::new(wide)) - 3.0 * same).abs() < 1e-4 * same);
    }

    /// PV-MAT-1.6
    #[test]
    fn a_move_checks_patches_and_nothing_else() {
        let (data, map) = stack();
        let mut both = Scene3dData::default();
        for (id, z) in [(1, 0.0), (2, 40.0)] {
            let place = ecad_field::Transform::new(translate(0.0, 0.0, z)).unwrap();
            both.append(&data, &place, id, 10 * id as usize).unwrap();
        }
        let regions = both.regions();
        let sides = [&regions[1], &regions[2]].map(InterfaceSide::whole);
        let mut map = MaterialMap::clone(&map);
        map.assignments = regions
            .iter()
            .map(|r| Assignment::new(r, &map.materials[0]))
            .collect();
        map.interfaces[0].patch = Some(ContactPatch::new(&both, &sides, Vec::new()));
        map.interfaces[0].sides = sides;
        let (_, mut view) = shown(&Arc::new(both), &Arc::new(map.clone()));
        let before = view.checked_materials().unwrap();
        assert_eq!(before.problems(), []);
        assert!(before.interfaces()[0].patch);

        let place = |z: f64| {
            let place = ecad_field::Transform::new(translate(0.0, 0.0, z)).unwrap();
            crate::assembly::Pose::from_transform(&place).unwrap()
        };
        view.set_instance_pose(2, place(41.0)).unwrap();
        let moved = view
            .values
            .materials
            .checked
            .clone()
            .expect("it is not made again");
        assert!(!moved.interfaces()[0].patch);
        assert_eq!(moved.problems(), [Problem::PatchStale(7)]);
        assert_eq!(moved.problems(), map.check(view.data()).problems());
        view.set_instance_pose(2, place(42.0)).unwrap();
        let after = view.checked_materials().unwrap();
        assert!(
            Arc::ptr_eq(&moved, &after),
            "a further move changes nothing"
        );
        view.set_instance_pose(2, place(40.0)).unwrap();
        let back = view.checked_materials().unwrap();
        assert!(back.interfaces()[0].patch);
        assert_eq!(back.problems(), []);
    }
}
