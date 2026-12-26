//! The faces a plane leaves in the bodies of a scene.
//!
//! Models and added bodies are closed, so their inside is what their cut lines enclose. The parts
//! of a board are not: foil and coatings come as their outer faces, and hole walls as one wall. Such
//! a sheet is taken as thick as the scene says it is, on the side its normals point away from.

mod bodies;
mod cutter;
mod fill;
mod runs;

use std::collections::HashSet;
use std::sync::Arc;

use ecad_field::CutLine;

pub(crate) use bodies::copper_heights;
pub(crate) use cutter::Cutter;
use cutter::work;

use super::clip::Equations;
use super::layers::Looks;
use super::{Clip, CpuMesh, MeshId, Scene3dData};

/// Which of the faces in one plane is seen: the lowest. Where the mask covers copper both have
/// one, and the copper and the plating lie in the laminate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    Body,
    Laminate,
    Coating,
}

/// What a plane leaves of a body, or of a part of it with one colour.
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

/// A cut face that a view draws.
#[derive(Debug, Clone)]
pub(crate) struct Cap {
    cut: Arc<BodyCut>,
    /// Which plane of the clip it lies in.
    plane: usize,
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

    /// The equations of the planes that take away parts of a cut face: those of the clip without its
    /// own. It lies in that one, and rounding would tear holes into it.
    pub fn beside(&self, cap: &Cap) -> Equations {
        let other = self.clip.as_ref().and_then(|c| c.without(cap.plane));
        Clip::equations(other.as_ref())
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

    /// Other parts of the scene are hidden or faded. A face of one that is hidden is kept for when it is
    /// shown again.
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
        // Without a clip too, so that a scene that is gone does not stay in memory.
        if clip.is_some() || !self.scene.is_empty() {
            self.scene.follow(scene);
        }
        match net {
            Some(net) if clip.is_some() || !self.net.is_empty() => self.net.follow(net),
            Some(_) => {}
            None => self.net = Cutter::default(),
        }
        let overlay = overlay_cut(clip, scene, net);
        let planes: Vec<_> = clip
            .into_iter()
            .flat_map(Clip::planes)
            .enumerate()
            .collect();
        let looks = &self.looks;
        let is_cut =
            |_: usize, m: &CpuMesh| clip.is_some_and(|c| c.cuts(m.id)) && looks.seen(m.id) > 0.0;
        let is_net_cut = |i: usize, _: &CpuMesh| overlay.get(i).is_some_and(|cut| *cut);
        let nothing = Scene3dData::default();
        let on = [scene, net.unwrap_or(&nothing)];
        let tasks: Vec<_> = (planes.iter())
            .flat_map(|&(slot, plane)| {
                [
                    (
                        0,
                        slot,
                        plane,
                        self.scene.tasks(on[0], slot, plane, &is_cut),
                    ),
                    (
                        1,
                        slot,
                        plane,
                        self.net.tasks(on[1], slot, plane, &is_net_cut),
                    ),
                ]
            })
            .collect();
        let crossed: Vec<_> = (tasks.iter())
            .map(|(who, _, plane, tasks)| (*who, *plane, tasks.as_slice()))
            .collect();
        let mut cutters = [(&mut self.scene, on[0]), (&mut self.net, on[1])];
        let complete = work(&mut cutters, &crossed);
        let mut caps = Vec::new();
        for (who, slot, plane, tasks) in &tasks {
            let (cutter, scene) = &mut cutters[*who];
            let cuts = cutter.cuts(scene, plane, tasks, false).into_iter();
            caps.extend(
                cuts.filter(|(_, cut)| cut.cap.is_some())
                    .map(|(of, cut)| Cap {
                        cut,
                        plane: *slot,
                        of,
                        on_net: *who == 1,
                    }),
            );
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
mod tests;
