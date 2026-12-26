//! The faces a plane leaves in the bodies of a scene.
//!
//! Models and added bodies are closed, so their inside is what their cut lines enclose. The parts
//! of a board are not: foil and coatings come as their outer faces, and hole walls as one wall. Such
//! a sheet is taken as thick as the scene says it is, on the side its normals point away from.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use ecad_field::geometry::{V3, dot, sub};
use ecad_field::{CutLine, Plane, Transform, cut_faces, cut_lines, join_lines};

use pcb_scene3d::math::IDENTITY;

use super::layers::Looks;
use super::{Clip, CpuMesh, EMPTY_BOX, MeshId, Scene3dData, grow, m32};
use crate::field::pick::padded;

/// Planes whose cuts are kept, so that going back to one costs nothing.
const PLANES: usize = 8;

/// Triangles one frame cuts before it leaves the rest to the next: a few milliseconds.
const TRIANGLES_PER_CALL: usize = 300_000;
/// Filling an outline takes as long for each of its corners as cutting this many triangles.
const TRIANGLES_PER_CORNER: usize = 8;

/// What the parts of a board measure when the scene does not tell, in millimetres
/// (PV-SCN-2.2 and 2.3).
const FOIL: f64 = 0.035;
const FINISH: f64 = 0.006;
const COVER: f64 = 0.01;
const PASTE: f64 = 0.04;
/// The usual plating of a hole. The scene has its inner wall only.
const PLATING: f64 = 0.025;

/// A corner this near to the plane lies on it, as `ecad_field::cut_lines` has it.
const ON_PLANE: f64 = 1e-5;

/// Which of the faces in one plane is seen: the lowest. Where the mask covers copper both have
/// one, and the copper and the plating lie in the laminate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    Body,
    Laminate,
    Coating,
}

/// What a plane leaves of one mesh, or of a few that make one body.
#[derive(Debug, Clone)]
pub(crate) struct BodyCut {
    /// Where it cuts the surface, in coordinates of the plane.
    pub lines: Vec<CutLine>,
    /// The corners around the inside, when that follows from them alone.
    outline: Vec<CutLine>,
    /// The inside, with the name, the place in the board and the colour of the body. Its vertices are
    /// in coordinates of the plane, with 0 for the third, and its transform puts them in the scene.
    /// `None` for a surface that encloses nothing.
    pub cap: Option<CpuMesh>,
    pub rank: Rank,
}

/// A [`BodyCut`] with the index of the mesh it belongs to.
pub(crate) type Placed = (usize, Arc<BodyCut>);

/// How a group of meshes makes a body.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// Its surface is closed, in one mesh or in all of them together.
    Closed,
    /// One face of a layer this thick.
    Sheet(f64),
}

#[derive(Debug, Clone, PartialEq)]
struct Body {
    /// Indices in the scene, one after the other.
    meshes: std::ops::Range<usize>,
    kind: Kind,
    rank: Rank,
}

/// A mesh as it was when it was cut, and whether it had a pixel to see.
type Source = (Weak<[f32]>, [f32; 16], bool);

struct Entry {
    kind: Kind,
    sources: Vec<Source>,
    /// By the place of the mesh in the body.
    cuts: Vec<(usize, Arc<BodyCut>)>,
}

/// A cut face that a view draws.
#[derive(Debug, Clone)]
pub(crate) struct Cap {
    cut: Arc<BodyCut>,
    /// The index of the mesh it belongs to, in the scene or in the overlay.
    pub of: usize,
    /// Whether that is the copper of a highlighted net.
    pub on_net: bool,
}

impl Cap {
    pub fn mesh(&self) -> Option<&CpuMesh> {
        self.cut.cap.as_ref()
    }

    /// How far it is pushed back, as factor and units of `glPolygonOffset`, so that a surface of
    /// the scene in the same plane is seen before it, and of the cut faces the right one. The
    /// factors are small because they count in steps of a pixel: a face seen nearly edge-on would
    /// otherwise go far behind things that are behind it.
    pub fn offset(&self) -> (f32, f32) {
        match self.cut.rank {
            Rank::Body if self.on_net => (0.06, 2.0),
            Rank::Body => (0.12, 4.0),
            Rank::Laminate => (0.18, 6.0),
            Rank::Coating => (0.24, 8.0),
        }
    }
}

/// How the scene is cut in one frame, for drawing and for picking.
#[derive(Debug, Clone, Default)]
pub(crate) struct CutFrame {
    pub clip: Option<Clip>,
    pub caps: Arc<Vec<Cap>>,
    /// Which meshes of the highlighted net are cut.
    overlay: Arc<[bool]>,
}

impl CutFrame {
    /// The planes that cut a mesh.
    pub fn of(&self, mesh: &CpuMesh) -> Option<&Clip> {
        self.clip.as_ref().filter(|c| c.cuts(mesh.id))
    }

    /// The planes that cut a mesh of the highlighted net, by its index there.
    pub fn of_overlay(&self, mesh: usize) -> Option<&Clip> {
        let is_cut = self.overlay.get(mesh).is_some_and(|cut| *cut);
        self.clip.as_ref().filter(|_| is_cut)
    }
}

/// The cuts of a view, kept until its clip or its scene changes.
#[derive(Default)]
pub(crate) struct Cuts {
    pub frame: CutFrame,
    /// Rises with every change of `frame`.
    pub serial: u64,
    scene: Cutter,
    net: Cutter,
    /// The generations of the scene and the overlay that `frame` was made for, once it has all
    /// of their bodies.
    done: Option<(u64, u64)>,
    /// What of the scene is hidden is not cut.
    looks: Looks,
}

impl Cuts {
    /// The scene or the overlay is another one.
    pub fn scene_changed(&mut self) {
        self.done = None;
    }

    /// Other parts of the scene are hidden. Their cuts are kept for when they are shown again.
    pub(super) fn set_looks(&mut self, looks: Looks) {
        self.looks = looks;
        self.done = None;
    }

    /// Brings the cut up to date, and tells whether there is more to do in the next frame.
    pub fn update(
        &mut self,
        clip: Option<&Clip>,
        scene: &Scene3dData,
        net: Option<&Scene3dData>,
    ) -> bool {
        let made_for = (scene.generation, net.map_or(0, |n| n.generation));
        if self.done == Some(made_for) && self.frame.clip.as_ref() == clip {
            return false;
        }
        let overlay = overlay_cut(clip, scene, net);
        let mut caps = Vec::new();
        let mut complete = true;
        for plane in clip.into_iter().flat_map(Clip::planes) {
            let mut add = |(cuts, all): (Vec<Placed>, bool), on_net: bool| {
                complete &= all;
                let faces = cuts.into_iter().filter(|(_, cut)| cut.cap.is_some());
                caps.extend(faces.map(|(of, cut)| Cap { cut, of, on_net }));
            };
            let looks = &self.looks;
            let is_cut = |_: usize, m: &CpuMesh| {
                clip.is_some_and(|c| c.cuts(m.id)) && looks.seen(m.id) > 0.0
            };
            add(self.scene.cut_some(scene, plane, &is_cut), false);
            if let Some(net) = net {
                let is_cut = |i: usize, _: &CpuMesh| overlay.get(i).is_some_and(|cut| *cut);
                add(self.net.cut_some(net, plane, &is_cut), true);
            }
        }
        if !(caps.is_empty() && self.frame.caps.is_empty()) || self.frame.clip.as_ref() != clip {
            self.serial += 1;
        }
        self.frame = CutFrame {
            clip: clip.cloned(),
            caps: Arc::new(caps),
            overlay: overlay.into(),
        };
        self.done = complete.then_some(made_for);
        !complete
    }
}

/// Which meshes of a highlighted net are cut. They go with those of the board on the same layer.
fn overlay_cut(clip: Option<&Clip>, scene: &Scene3dData, net: Option<&Scene3dData>) -> Vec<bool> {
    let (Some(clip), Some(net)) = (clip, net) else {
        return Vec::new();
    };
    if clip.cuts_everything() {
        return vec![true; net.meshes.len()];
    }
    let board = scene.meshes.iter().filter(|m| !m.is_model());
    let cut: HashSet<_> = (board.filter(|m| clip.cuts(m.id)))
        .map(CpuMesh::layer_id)
        .collect();
    let copper = net.meshes.iter();
    copper.map(|m| cut.contains(&m.layer_id())).collect()
}

/// Cuts scenes in steps between frames, and keeps what it has cut.
#[derive(Default)]
pub(crate) struct Cutter {
    /// The plane used last comes last.
    planes: Vec<(Plane, HashMap<MeshId, Entry>)>,
    revision: u64,
    bodies: Arc<Vec<Body>>,
    /// The meshes that `bodies` were found in.
    found_in: Vec<(MeshId, Weak<[f32]>)>,
    #[cfg(test)]
    searches: u32,
}

fn is_flat(mesh: &CpuMesh) -> bool {
    mesh.vertices.get(5).is_some_and(|nz| nz.abs() > 0.5)
}

/// How high the walls of a mesh are, in its own frame.
fn height(mesh: &CpuMesh) -> f64 {
    let none = (f32::INFINITY, f32::NEG_INFINITY);
    let (low, high) =
        (mesh.positions()).fold(none, |(low, high), [_, _, z]| (low.min(z), high.max(z)));
    f64::from(high) - f64::from(low)
}

/// The height of the outer face of a mesh of the board, and 1 when it faces up or -1.
fn outer(mesh: &CpuMesh) -> (f64, f64) {
    let vertices = mesh.vertices.as_chunks::<6>().0.iter();
    let flat = vertices.copied().find(|v| v[5].abs() > 0.5);
    flat.map_or((0.0, 1.0), |v| (v[2].into(), f64::from(v[5]).signum()))
}

/// The layer and the outer height of each foil of the scene's own board, once each.
pub(crate) fn copper_heights(scene: &Scene3dData) -> Vec<(&str, f64)> {
    let mut out: Vec<(&str, f64)> = Vec::new();
    let own = scene.meshes.iter().filter(|m| m.id.instance == 0);
    for mesh in own.filter(|m| !m.is_model() && m.name.contains("copper_") && is_flat(m)) {
        let Some(layer) = mesh.layer_id().filter(|l| l.contains("copper")) else {
            continue;
        };
        if out.iter().all(|(l, _)| *l != layer) {
            out.push((layer, outer(mesh).0));
        }
    }
    out
}

/// What the meshes of a scene are bodies of.
fn bodies(scene: &Scene3dData) -> Vec<Body> {
    let meshes = &scene.meshes;
    let mut out: Vec<Body> = Vec::new();
    // The height of the last foil's outer face and how thick it is. The coatings of a side follow
    // its foil.
    let mut foil: Option<(f64, f64)> = None;
    let mut i = 0;
    while let Some(mesh) = meshes.get(i) {
        let start = i;
        i += 1;
        if mesh.id.component.is_some() {
            while meshes.get(i).is_some_and(|m| {
                (m.id.component, m.id.instance) == (mesh.id.component, mesh.id.instance)
            }) {
                i += 1;
            }
            out.push(Body {
                meshes: start..i,
                kind: Kind::Closed,
                rank: Rank::Body,
            });
            continue;
        }
        if mesh.is_model() {
            // Whatever its name is.
            out.push(Body {
                meshes: start..i,
                kind: Kind::Closed,
                rank: Rank::Body,
            });
            continue;
        }
        let next = meshes.get(i).filter(|m| m.id.instance == mesh.id.instance);
        let above_foil = |otherwise: f64| {
            let gap = foil.map_or(otherwise, |(top, _)| (outer(mesh).0 - top).abs());
            Kind::Sheet(if gap > 1e-6 { gap } else { otherwise })
        };
        let (kind, rank) = match &*mesh.name {
            "board_faces" => {
                if next.is_some_and(|m| &*m.name == "board_edges") {
                    i += 1;
                }
                (Kind::Closed, Rank::Laminate)
            }
            "board_edges" => (Kind::Closed, Rank::Laminate),
            "hole_plating" | "via_barrels" => (Kind::Sheet(PLATING), Rank::Body),
            "copper_edges_top" | "copper_edges_bottom" => continue,
            name if name == "copper_top"
                || name == "copper_bottom"
                || name.starts_with("inner_copper_") =>
            {
                // The edge of an inner foil has the name of the foil.
                if !is_flat(mesh) {
                    continue;
                }
                let edges = next.filter(|m| m.name.contains("copper_") && !is_flat(m));
                let thick = edges.map_or(FOIL, height);
                foil = Some((outer(mesh).0, thick));
                (Kind::Sheet(thick), Rank::Body)
            }
            "finish_top" | "finish_bottom" => (above_foil(FINISH), Rank::Body),
            "mask_top" | "mask_bottom" => {
                // It lies on the laminate, and over the foil.
                let (z, up) = outer(mesh);
                let thick = foil.map_or(FOIL, |(top, thick)| (z - (top - thick * up)).abs());
                (Kind::Sheet(thick), Rank::Coating)
            }
            "mask_relief_top" | "mask_relief_bottom" => (above_foil(COVER), Rank::Coating),
            "paste_top" | "paste_bottom" => (above_foil(PASTE), Rank::Coating),
            "silkscreen_top" | "silkscreen_bottom" => (Kind::Sheet(FINISH), Rank::Coating),
            _ => (Kind::Closed, Rank::Body),
        };
        out.push(Body {
            meshes: start..i,
            kind,
            rank,
        });
    }
    out
}

/// Whether a plane passes through a box.
fn crosses(plane: &Plane, bounds: &([f32; 3], [f32; 3])) -> bool {
    let (low, high) = padded(bounds);
    let n = plane.normal();
    let reach = |far: bool| {
        (0..3).fold(-dot(n, plane.origin()), |sum, k| {
            let v = if (n[k] > 0.0) == far { high[k] } else { low[k] };
            sum + n[k] * f64::from(v)
        })
    };
    reach(false) <= 0.0 && reach(true) >= 0.0
}

impl Cutter {
    /// Forgets every cut.
    pub fn clear(&mut self) {
        self.planes.clear();
    }

    /// The bodies of `scene` that `which` picks, cut by `plane`, and whether they are all there. A
    /// large scene takes several calls.
    pub fn cut(
        &mut self,
        scene: &Scene3dData,
        plane: &Plane,
        which: &dyn Fn(&CpuMesh) -> bool,
    ) -> (Vec<Placed>, bool) {
        self.cut_some(scene, plane, &|_, mesh| which(mesh))
    }

    /// The bodies of a scene. They stay the same while its meshes do.
    fn bodies(&mut self, scene: &Scene3dData) -> Arc<Vec<Body>> {
        let same = |((id, vertices), m): (&(MeshId, Weak<[f32]>), &CpuMesh)| {
            *id == m.id && std::ptr::addr_eq(vertices.as_ptr(), Arc::as_ptr(&m.vertices))
        };
        let is_known = self.found_in.len() == scene.meshes.len()
            && self.found_in.iter().zip(&scene.meshes).all(same);
        if !is_known {
            self.bodies = Arc::new(bodies(scene));
            let meshes = scene.meshes.iter();
            self.found_in = meshes
                .map(|m| (m.id, Arc::downgrade(&m.vertices)))
                .collect();
            #[cfg(test)]
            {
                self.searches += 1;
            }
        }
        Arc::clone(&self.bodies)
    }

    /// [`Self::cut`] with the place of each mesh in the scene.
    fn cut_some(
        &mut self,
        scene: &Scene3dData,
        plane: &Plane,
        which: &dyn Fn(usize, &CpuMesh) -> bool,
    ) -> (Vec<Placed>, bool) {
        if self.revision != scene.revision() {
            self.revision = scene.revision();
            self.clear();
        }
        let known = self.planes.iter().position(|(p, _)| p == plane);
        let mut kept = known.map_or_else(|| (*plane, HashMap::new()), |i| self.planes.remove(i));
        let mut left = TRIANGLES_PER_CALL;
        let mut out = Vec::new();
        let mut complete = true;
        for body in self.bodies(scene).iter() {
            let meshes = &scene.meshes[body.meshes.clone()];
            // The meshes of a component go together, and those of the laminate with its faces.
            let with = if meshes[0].id.component.is_some() {
                meshes
            } else {
                &meshes[..1]
            };
            let mut with = (body.meshes.start..).zip(with);
            if !with.any(|(i, m)| which(i, m)) {
                continue;
            }
            // The cut face of a sheet lies inside its own thickness.
            if !meshes
                .iter()
                .any(|m| crosses(plane, &thickened(m, body.kind)))
            {
                continue;
            }
            let id = meshes[0].id;
            let same = |entry: &&Entry| {
                entry.kind == body.kind
                    && entry.sources.len() == meshes.len()
                    && (entry.sources.iter().zip(meshes)).all(|((vertices, place, visible), m)| {
                        std::ptr::addr_eq(vertices.as_ptr(), Arc::as_ptr(&m.vertices))
                            && place.map(f32::to_bits) == m.transform.map(f32::to_bits)
                            && *visible == (m.color[3] > 0.0)
                    })
            };
            let entry = kept.1.get(&id).filter(same);
            if entry.is_none() {
                if left == 0 {
                    complete = false;
                    continue;
                }
                let triangles: usize = meshes.iter().map(|m| m.indices.len() / 3).sum();
                // Where the plane was before, the inside may have been the same.
                let before = self.planes.last().and_then(|(_, cuts)| cuts.get(&id));
                let (cuts, corners) = cut_body(meshes, body, plane, before);
                left = left.saturating_sub(triangles + corners * TRIANGLES_PER_CORNER);
                kept.1.insert(
                    id,
                    Entry {
                        kind: body.kind,
                        sources: (meshes.iter())
                            .map(|m| (Arc::downgrade(&m.vertices), m.transform, m.color[3] > 0.0))
                            .collect(),
                        cuts,
                    },
                );
            }
            for (k, cut) in kept.1.get_mut(&id).into_iter().flat_map(|e| &mut e.cuts) {
                if let Some(mesh) = meshes.get(*k) {
                    recolor(cut, mesh);
                }
                out.push((body.meshes.start + *k, Arc::clone(cut)));
            }
        }
        self.planes.push(kept);
        if self.planes.len() > PLANES {
            self.planes.remove(0);
        }
        // What lies under the others comes first.
        out.sort_by_key(|(_, cut)| std::cmp::Reverse(cut.rank));
        (out, complete)
    }
}

/// The box of a mesh with the layer it is the face of.
fn thickened(mesh: &CpuMesh, kind: Kind) -> ([f32; 3], [f32; 3]) {
    let more = match kind {
        Kind::Closed => 0.0,
        Kind::Sheet(thick) => thick as f32,
    };
    let (low, high) = mesh.bounds;
    (low.map(|v| v - more), high.map(|v| v + more))
}

/// The cuts of a body, and how many corners had to be filled between. `before` is what another plane
/// left of the body.
fn cut_body(
    meshes: &[CpuMesh],
    body: &Body,
    plane: &Plane,
    before: Option<&Entry>,
) -> (Vec<(usize, Arc<BodyCut>)>, usize) {
    let mut out = Vec::new();
    let mut open = Vec::new();
    let mut filled = 0;
    // The laminate is one body in two meshes, a model may be a body for each of its meshes.
    let together = body.rank == Rank::Laminate;
    let mut keep = |k: usize, lines: Vec<CutLine>, outline: Vec<CutLine>, cap: Option<CpuMesh>| {
        if !lines.is_empty() || cap.is_some() {
            let cut = BodyCut {
                cap,
                lines,
                outline,
                rank: body.rank,
            };
            out.push((k, Arc::new(cut)));
        }
    };
    let mut fill = |k: usize, mesh: &CpuMesh, lines: &[CutLine]| {
        let outline = outline(lines);
        let cuts = before.into_iter().flat_map(|e| &e.cuts);
        let mut same = cuts.filter(|(i, cut)| *i == k && is_same(&cut.outline, &outline));
        let cap = if let Some(cap) = same.find_map(|(_, cut)| cut.cap.as_ref()) {
            // The same buffers in another plane: nothing is filled and nothing uploaded.
            let corners = outline.iter().flat_map(|l| &l.points);
            Some(in_plane(mesh, plane, cap.clone(), corners))
        } else {
            filled += outline.iter().map(|l| l.points.len()).sum::<usize>();
            cap(
                mesh,
                plane,
                &cut_faces(&outline, &|| true).unwrap_or_default(),
            )
        };
        (outline, cap)
    };
    for (k, mesh) in meshes.iter().enumerate() {
        // A model without a pixel has no cut face either.
        if mesh.color[3] <= 0.0 {
            continue;
        }
        let Ok(place) = Transform::new(mesh.transform.map(f64::from)) else {
            continue;
        };
        let vertices = mesh.vertices.as_chunks::<6>().0;
        let lines = cut_lines(vertices, &mesh.indices, &place, plane, &|| true);
        let mut lines = lines.ok().flatten().unwrap_or_default();
        if let Kind::Sheet(thick) = body.kind {
            let cap = cap(mesh, plane, &sheet_faces(mesh, thick, &place, plane));
            keep(k, lines, Vec::new(), cap);
            continue;
        }
        let ends = if together {
            std::mem::take(&mut lines)
        } else {
            lines.extract_if(.., |l| !l.closed).collect()
        };
        open.extend(ends.into_iter().map(|l| (k, l)));
        let (outline, cap) = fill(k, mesh, &lines);
        keep(k, lines, outline, cap);
    }
    let first = open.first().map(|(k, _)| *k);
    if let Some((k, mesh)) = first.and_then(|k| Some((k, meshes.get(k)?))) {
        let lines = join_lines(open.into_iter().map(|(_, l)| l));
        let (outline, cap) = fill(k, mesh, &lines);
        keep(k, lines, outline, cap);
    }
    (out, filled)
}

/// How far a corner may be beside a straight line and still lie on it, and two outlines apart and be
/// the same, in millimetres: what is lost in reckoning.
const STRAIGHT: f64 = 1e-7;

/// The closed ones of `lines` without the points on their straight stretches. A plane crosses the
/// diagonals of an upright wall at another place at each height, and its corners at the same.
fn outline(lines: &[CutLine]) -> Vec<CutLine> {
    let closed = lines.iter().filter(|l| l.closed);
    let without = closed.map(|line| {
        let next = line.points.iter().cycle().skip(1);
        let mut last = line.points.last().copied().unwrap_or_default();
        let mut points = Vec::with_capacity(line.points.len());
        for (&p, &q) in line.points.iter().zip(next) {
            let (to, on) = ([p[0] - last[0], p[1] - last[1]], [q[0] - p[0], q[1] - p[1]]);
            let aside = (to[0] * on[1] - to[1] * on[0]).abs();
            let is_ahead = to[0] * on[0] + to[1] * on[1] > 0.0;
            let long = (to[0] + on[0]).hypot(to[1] + on[1]);
            if !is_ahead || aside > STRAIGHT * long {
                points.push(p);
                last = p;
            }
        }
        CutLine {
            closed: true,
            points,
        }
    });
    without.collect()
}

fn is_same(a: &[CutLine], b: &[CutLine]) -> bool {
    let near = |(p, q): (&[f64; 2], &[f64; 2])| {
        (p[0] - q[0]).abs() <= STRAIGHT && (p[1] - q[1]).abs() <= STRAIGHT
    };
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.points.len() == b.points.len() && a.points.iter().zip(&b.points).all(near)
        })
}

/// Triangles in the plane as a mesh of the scene that goes by the name of `of`.
fn cap(of: &CpuMesh, plane: &Plane, faces: &[[[f64; 2]; 3]]) -> Option<CpuMesh> {
    if faces.is_empty() {
        return None;
    }
    let corners = faces.iter().flatten();
    let flat: Vec<[f32; 3]> = corners
        .clone()
        .map(|p| [p[0] as f32, p[1] as f32, 0.0])
        .collect();
    let indices: Vec<u32> = (0..flat.len() as u32).collect();
    let face = CpuMesh::plain(of.id, &of.name, &flat, &indices, m32(&IDENTITY));
    Some(in_plane(of, plane, face, corners))
}

/// A mesh in coordinates of the plane put into the scene, with the looks of `of`. `corners` are those
/// that reach farthest.
fn in_plane<'a>(
    of: &CpuMesh,
    plane: &Plane,
    face: CpuMesh,
    corners: impl Iterator<Item = &'a [f64; 2]>,
) -> CpuMesh {
    let mut bounds = EMPTY_BOX;
    for corner in corners {
        grow(&mut bounds, plane.point(*corner).map(|v| v as f32));
    }
    let [u, v, n, o] = [plane.u(), plane.v(), plane.normal(), plane.origin()];
    #[rustfmt::skip]
    let transform = m32(&[
        u[0], u[1], u[2], 0.0,
        v[0], v[1], v[2], 0.0,
        n[0], n[1], n[2], 0.0,
        o[0], o[1], o[2], 1.0,
    ]);
    let face = CpuMesh {
        transform,
        bounds,
        ..face
    };
    with_looks(face, of)
}

/// `face` with the looks of `of`, shown and hidden with it.
fn with_looks(face: CpuMesh, of: &CpuMesh) -> CpuMesh {
    CpuMesh {
        color: of.color,
        surface: of.surface,
        component: of.component,
        layer: of.layer,
        requires: of.requires,
        ..face
    }
}

/// Gives a cut face that was kept the looks that its mesh has now. Its buffers stay.
fn recolor(cut: &mut Arc<BodyCut>, of: &CpuMesh) {
    let looks = |m: &CpuMesh| {
        let color = m.color.map(f32::to_bits);
        (color, m.surface, m.component, m.layer, m.requires)
    };
    if let Some(cap) = &cut.cap
        && looks(cap) != looks(of)
    {
        let cap = Some(with_looks(cap.clone(), of));
        let was = BodyCut::clone(cut);
        *cut = Arc::new(BodyCut { cap, ..was });
    }
}

/// The edges of a prism between the triangles 0 1 2 and 3 4 5.
const EDGES: [(usize, usize); 9] = [
    (0, 1),
    (1, 2),
    (2, 0),
    (3, 4),
    (4, 5),
    (5, 3),
    (0, 3),
    (1, 4),
    (2, 5),
];

/// Where the plane cuts a layer whose outer face is `mesh`: for each triangle the part of the plane
/// in the prism below it.
fn sheet_faces(mesh: &CpuMesh, thick: f64, place: &Transform, plane: &Plane) -> Vec<[[f64; 2]; 3]> {
    let mut out = Vec::new();
    let vertices = mesh.vertices.as_chunks::<6>().0;
    // Raised mask has a wall around it, which is the side of its layer and not the face of one.
    let walls = !mesh.name.starts_with("mask_relief");
    let n = plane.normal();
    let across: V3 =
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| dot(n, place.direction(e)));
    let height = dot(n, sub(place.point([0.0; 3]), plane.origin()));
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let Some(corners) = corners(vertices, *triangle) else {
            continue;
        };
        if !walls && corners[0].1[2].abs() < 0.5 {
            continue;
        }
        // The outer corners, then those on the other side of the layer.
        let mut far = [0.0; 6];
        for (k, (p, normal)) in corners.iter().enumerate() {
            far[k] = dot(across, *p) + height;
            far[k + 3] = far[k] - thick * dot(across, *normal);
        }
        let front = far.map(|d| d >= -ON_PLANE);
        if front.iter().all(|f| *f) || !front.iter().any(|f| *f) {
            continue;
        }
        let flat: [[f64; 2]; 6] = std::array::from_fn(|k| {
            let (p, normal) = corners[k % 3];
            let deep = if k < 3 { 0.0 } else { thick };
            let inside: V3 = std::array::from_fn(|i| p[i] - normal[i] * deep);
            plane.project(place.point(inside))
        });
        let mut points = [[0.0; 2]; 9];
        let mut count = 0;
        for (a, b) in EDGES.into_iter().filter(|(a, b)| front[*a] != front[*b]) {
            let t = (far[a] / (far[a] - far[b])).clamp(0.0, 1.0);
            points[count] = [0, 1].map(|i| flat[a][i] + (flat[b][i] - flat[a][i]) * t);
            count += 1;
        }
        fan(&mut points[..count], &mut out);
    }
    out
}

/// The corners of a triangle with their normals.
fn corners(vertices: &[[f32; 6]], triangle: [u32; 3]) -> Option<[(V3, V3); 3]> {
    let mut out = [([0.0; 3], [0.0; 3]); 3];
    for (corner, i) in out.iter_mut().zip(triangle) {
        let [x, y, z, a, b, c] = vertices.get(i as usize)?.map(f64::from);
        *corner = ([x, y, z], [a, b, c]);
    }
    Some(out)
}

/// The triangles of the convex shape with these corners, which come in any order.
fn fan(points: &mut [[f64; 2]], out: &mut Vec<[[f64; 2]; 3]>) {
    let count = points.len() as f64;
    let sum = (points.iter()).fold([0.0; 2], |s, p| [s[0] + p[0], s[1] + p[1]]);
    let middle = sum.map(|v| v / count);
    let angle = |p: &[f64; 2]| (p[1] - middle[1]).atan2(p[0] - middle[0]);
    points.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
    let Some((&first, rest)) = points.split_first() else {
        return;
    };
    for pair in rest.windows(2) {
        let (b, c) = (pair[0], pair[1]);
        let area = (b[0] - first[0]) * (c[1] - first[1]) - (b[1] - first[1]) * (c[0] - first[0]);
        if area > 1e-12 {
            out.push([first, b, c]);
        }
    }
}

/// `CUT` in `scene.frag`, beside the numbers of [`super::Surface`].
pub(crate) const SHADING: i32 = 11;

/// The distance between the lines of the hatch in a scene of this size, in millimetres. It is the same
/// on all faces of a cut.
pub(crate) fn hatch((low, high): ([f32; 3], [f32; 3])) -> f32 {
    let sides = low.iter().zip(&high).map(|(a, b)| (b - a).max(0.0));
    sides.map(|side| side * side).sum::<f32>().sqrt() / 100.0
}

/// Which way the hatch of a body leans, 0 or 1. The bodies of one part lean alike, and parts that follow
/// each other do not.
pub(crate) fn lean(id: MeshId) -> i32 {
    let odd = |n: usize| n % 2 == 1;
    i32::from(odd(id.instance as usize) != id.component.is_some_and(|c| !odd(c)))
}

/// The colour of a cut face: that of its body, half way to grey, so that it is not taken for the
/// surface of the body or for a value of a field.
pub(crate) fn muted([r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let gray = 0.25 + 0.4 * light;
    let [r, g, b] = [r, g, b].map(|v| f32::midpoint(v, gray));
    [r, g, b, a]
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::mesh::Mesh;

    #[test]
    fn the_hatch_of_the_next_part_leans_the_other_way() {
        let of = |instance, component, index| {
            lean(MeshId {
                instance,
                component,
                index,
            })
        };
        assert_eq!(of(1, None, 0), of(1, None, 1));
        assert_ne!(of(1, None, 0), of(2, None, 0));
        // The first component on a board, and the next one.
        assert_ne!(of(1, None, 0), of(1, Some(0), 0));
        assert_ne!(of(1, Some(0), 0), of(1, Some(1), 0));
    }

    /// Upright bodies on each other: 10 mm wide with a hole up to z = 1, then 6 mm wide.
    fn tower() -> Scene3dData {
        let ring = |r: f64| vec![[-r, -r], [r, -r], [r, r], [-r, r]];
        let mut data = Scene3dData::default();
        for (name, rings, low, high) in [
            ("foot", vec![ring(5.0), ring(2.0)], 0.0, 1.0),
            ("post", vec![ring(3.0)], 1.5, 4.0),
        ] {
            let mut mesh = Mesh::new(name, 0);
            mesh.prism(&rings, low, high);
            data.push(&mesh, &[], m32(&IDENTITY), None);
        }
        data
    }

    fn level(z: f64) -> Clip {
        Clip::new(Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap())
    }

    /// PV-FIELD-24.7
    #[test]
    fn a_level_cut_between_the_same_faces_keeps_its_buffers() {
        let data = tower();
        let mut cuts = Cuts::default();
        let mut face = |z: f64| {
            assert!(!cuts.update(Some(&level(z)), &data, None));
            assert_eq!(cuts.frame.caps.len(), 1);
            cuts.frame.caps[0].mesh().unwrap().clone()
        };
        let first = face(0.25);
        for z in [0.75, 0.1] {
            let next = face(z);
            assert!(Arc::ptr_eq(&first.vertices, &next.vertices), "{z}");
            assert!(Arc::ptr_eq(&first.indices, &next.indices));
            assert_eq!(next.bounds, ([-5.0, -5.0, z as f32], [5.0, 5.0, z as f32]));
            // The diagonals of the walls add no corners: eight around the hole and the outside.
            let area: f64 = (next.indices.as_chunks::<3>().0.iter())
                .map(|t| {
                    let [a, b, c] = super::super::picking::face(&next, *t).unwrap();
                    f64::from((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
                })
                .sum();
            assert!((area - (100.0 - 16.0)).abs() < 1e-3, "{area}");
        }
        let above = face(2.0);
        assert_eq!(&*above.name, "post");
        assert!(!Arc::ptr_eq(&first.vertices, &above.vertices));
    }

    /// PV-FIELD-24.4: colours can change without another revision.
    #[test]
    fn a_kept_cut_face_has_the_colour_that_its_body_has_now() {
        let data = tower();
        let mut cuts = Cuts::default();
        let mut face = |data: &Scene3dData| {
            cuts.update(Some(&level(0.5)), data, None);
            cuts.frame.caps.first().and_then(Cap::mesh).cloned()
        };
        let before = face(&data).unwrap();
        let mut other = data.filtered(|_| true);
        assert_eq!(other.revision(), data.revision());
        other.meshes[0].color = [0.25, 0.5, 0.75, 1.0];
        let after = face(&other).unwrap();
        assert_eq!(
            after.color.map(f32::to_bits),
            other.meshes[0].color.map(f32::to_bits)
        );
        assert!(Arc::ptr_eq(&before.vertices, &after.vertices));
        other.meshes[0].color[3] = 0.0;
        assert!(face(&other.filtered(|_| true)).is_none());
        assert!(face(&data).is_some(), "it is seen again");
    }

    /// PV-FIELD-24.7
    #[test]
    fn the_bodies_of_a_scene_are_found_once_for_all_planes() {
        let data = tower();
        let mut cuts = Cuts::default();
        for step in 0..10 {
            let plane = Plane::across([0.0, f64::from(step) * 0.2, 0.0], [0.0, -1.0, 0.0]);
            let slab = Clip::slab(plane.unwrap(), 1.0).unwrap();
            cuts.update(Some(&slab), &data, None);
        }
        assert!(!cuts.frame.caps.is_empty());
        assert_eq!(cuts.scene.searches, 1);
        cuts.scene_changed();
        cuts.update(
            Some(&level(2.0)),
            &data.filtered(|m| &*m.name == "post"),
            None,
        );
        assert_eq!(cuts.scene.searches, 2);
    }

    /// PV-FIELD-24.2
    #[test]
    fn a_highlighted_net_is_cut_with_the_layers_that_are() {
        let named = |names: &[&str]| {
            let mut data = Scene3dData::default();
            for name in names {
                let mut mesh = Mesh::new(*name, 0);
                mesh.prism(&[vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]], 0.0, 1.0);
                data.push(&mesh, &[], m32(&IDENTITY), None);
            }
            data
        };
        let (board, net) = (
            named(&["copper_top", "copper_bottom"]),
            named(&["copper_bottom", "copper_top"]),
        );
        let cut = |clip: &Clip| {
            let mut cuts = Cuts::default();
            cuts.update(Some(clip), &board, Some(&net));
            [0, 1, 2].map(|i| cuts.frame.of_overlay(i).is_some())
        };
        assert_eq!(cut(&level(0.5)), [true, true, false]);
        let top = level(0.5).only([board.meshes[0].id]);
        assert_eq!(cut(&top), [false, true, false]);
    }
}
