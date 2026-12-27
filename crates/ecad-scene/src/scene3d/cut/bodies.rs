//! What the meshes of a scene are bodies of.

use std::collections::HashMap;

use ecad_field::geometry::dot;
use ecad_field::{Plane, Transform, V3};

use super::Rank;
use crate::scene3d::picking::padded;
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// What the parts of a board measure when the scene does not tell, in millimetres
/// (PV-SCN-2.2 and 2.3).
const FOIL: f64 = 0.035;
const FINISH: f64 = 0.006;
const COVER: f64 = 0.01;
const PASTE: f64 = 0.04;
/// The usual plating of a hole. The scene has its inner wall only.
const PLATING: f64 = 0.025;

/// How a group of meshes makes a body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    /// Its surface is closed, in one mesh or in several together.
    Closed,
    /// One face of a layer this thick.
    Sheet(f64),
}

/// Which of its meshes are cut when a clip names some of them.
#[derive(Debug, Clone, Copy, PartialEq)]
enum With {
    /// Those named.
    Each,
    /// All, when any is named.
    Any,
    /// All, when the first one is.
    First,
}

/// The name of a body while its scene is filtered and loaded: that of its first mesh, and how many
/// bodies with that name come before it, which is none unless a host gave a name twice.
pub(super) type Name = (MeshId, u32);

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Body {
    pub name: Name,
    /// Indices in the scene, one after the other.
    pub meshes: std::ops::Range<usize>,
    pub kind: Kind,
    pub rank: Rank,
    with: With,
}

impl Body {
    /// Which of its meshes are cut, when `which` tells those that a clip names. One without a pixel
    /// has no cut face either.
    pub fn cut_meshes(
        &self,
        scene: &Scene3dData,
        which: &dyn Fn(usize, &CpuMesh) -> bool,
    ) -> Vec<bool> {
        let meshes = scene.meshes.get(self.meshes.clone()).unwrap_or_default();
        let named = (self.meshes.start..).zip(meshes);
        let mut named: Vec<bool> = named.map(|(i, m)| which(i, m)).collect();
        let all = match self.with {
            With::Each => None,
            With::Any => Some(named.contains(&true)),
            With::First => named.first().copied(),
        };
        if let Some(all) = all {
            named.fill(all);
        }
        for (is_cut, mesh) in named.iter_mut().zip(meshes) {
            *is_cut &= mesh.color[3] > 0.0;
        }
        named
    }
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

/// The instance, the layer and the height in the scene of the outer face of each foil that lies level, once
/// each.
pub(crate) fn copper_heights(scene: &Scene3dData) -> Vec<(u32, &str, f64)> {
    let mut out: Vec<(u32, &str, f64)> = Vec::new();
    let boards = scene.meshes.iter().filter(|m| !m.is_model());
    for mesh in boards.filter(|m| m.name.contains("copper_") && is_flat(m)) {
        let instance = mesh.id.instance;
        let Some(layer) = mesh.layer_id().filter(|l| l.contains("copper")) else {
            continue;
        };
        if out.iter().any(|(i, l, _)| (*i, *l) == (instance, layer)) {
            continue;
        }
        let own = scene
            .place_in_instance(mesh)
            .point([0.0, 0.0, outer(mesh).0]);
        out.extend(level(&scene.instance_transform(instance), own).map(|z| (instance, layer, z)));
    }
    out
}

/// The height in the scene of a point of an instance. `None` when the board of the instance does not lie
/// level, so that its layers have no height.
pub(crate) fn level(place: &Transform, own: V3) -> Option<f64> {
    let [x, y, z] = place.direction([0.0, 0.0, 1.0]);
    (x.hypot(y) <= 1e-9 * z.abs()).then(|| place.point(own)[2])
}

/// Whether a mesh is a body that was added, such as a part of an enclosure, and no layer of a board,
/// whatever its name is.
fn is_added(mesh: &CpuMesh) -> bool {
    mesh.id.component.is_none() && mesh.is_model()
}

/// What the meshes of a scene are bodies of.
pub(super) fn bodies(scene: &Scene3dData) -> Vec<Body> {
    let meshes = &scene.meshes;
    let mut out: Vec<Body> = Vec::new();
    let mut names: HashMap<MeshId, u32> = HashMap::new();
    // The height of the last foil's outer face and how thick it is. The coatings of a side follow
    // its foil.
    let mut foil: Option<(f64, f64)> = None;
    let mut i = 0;
    while let Some(mesh) = meshes.get(i) {
        let start = i;
        i += 1;
        let before = names.entry(mesh.id).or_default();
        let name = (mesh.id, *before);
        *before += 1;
        let of = |m: &CpuMesh| (m.id.instance, m.id.component);
        if mesh.id.component.is_some() || is_added(mesh) {
            let is_part = mesh.id.component.is_some();
            while (meshes.get(i)).is_some_and(|m| of(m) == of(mesh) && (is_part || is_added(m))) {
                i += 1;
            }
            out.push(Body {
                name,
                meshes: start..i,
                kind: Kind::Closed,
                rank: Rank::Body,
                with: if is_part { With::Any } else { With::Each },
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
            name,
            meshes: start..i,
            kind,
            rank,
            with: With::First,
        });
    }
    out
}

/// Whether a plane passes through a box.
pub(super) fn crosses(plane: &Plane, bounds: &([f32; 3], [f32; 3])) -> bool {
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

/// The box of a mesh with the layer it is the face of.
pub(super) fn thickened(mesh: &CpuMesh, kind: Kind) -> ([f32; 3], [f32; 3]) {
    let more = match kind {
        Kind::Closed => 0.0,
        Kind::Sheet(thick) => thick as f32,
    };
    let (low, high) = mesh.bounds;
    (low.map(|v| v - more), high.map(|v| v + more))
}
