//! What a board hides itself: the copper inside it, and what lies on its far side. That is more than half of the triangles
//! of a board with many layers, and none of it has a pixel while the laminate is whole.

use std::collections::BTreeMap;

use ecad_field::geometry::{dot, sub};
use ecad_field::{Transform, V3};
use pcb_scene3d::math::apply;

use super::clip::Equations;
use super::draw::{Boxes, Draw, Eye, Frame, Pass, Shading};
use super::look::is_laminate;
use super::{CpuMesh, EMPTY_BOX, Surface, instance::join};

/// How near two heights count as one, in millimetres: far less than the thinnest foil.
const ONE_HEIGHT: f32 = 1e-4;

/// The laminate of one instance, while nothing is seen through it.
struct Slab<'a> {
    /// A mesh of it, which has the frame of all of them.
    first: &'a CpuMesh,
    /// How many meshes it has, and how many of them are drawn whole and opaque.
    meshes: [usize; 2],
    /// The heights of its faces in its own frame.
    faces: Vec<f32>,
    /// In its own frame.
    bounds: ([f32; 3], [f32; 3]),
}

/// What is hidden of an instance, in the frame of its board.
struct Hidden<'a> {
    frame: &'a [f32; 16],
    bounds: ([f32; 3], [f32; 3]),
    /// Whether what is above, and what is below the board, has no pixel but for its thickness. That is at most the
    /// number, in millimetres.
    far: [Option<f32>; 2],
}

/// Whether two meshes have the same frame, to the last digit.
fn is_same(a: &[f32; 16], b: &[f32; 16]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

/// How much of what sticks out behind a board may be seen past its edge or through a hole, in pixels.
const SLIVER: f64 = 0.5;

impl Hidden<'_> {
    /// A layer that reaches past the board can show even when seen straight from above.
    fn has(&self, mesh: &CpuMesh, (from, to): ([f32; 3], [f32; 3])) -> bool {
        let (low, high) = self.bounds;
        if !is_same(&mesh.transform, self.frame)
            || (0..2).any(|k| from[k] < low[k] || to[k] > high[k])
        {
            return false;
        }
        let (from, to, low, high) = (from[2], to[2], low[2], high[2]);
        let is_inside = from > low + ONE_HEIGHT && to < high - ONE_HEIGHT;
        let [above, below] = self.far;
        is_inside
            || above.is_some_and(|room| from >= high - ONE_HEIGHT && to - high <= room)
            || below.is_some_and(|room| to <= low + ONE_HEIGHT && low - from <= room)
    }
}

impl<'a> Slab<'a> {
    fn add(&mut self, draw: &Draw<'_>, boxes: &mut Boxes) {
        let mesh = draw.mesh;
        let is_whole = mesh.surface == Surface::Laminate
            && draw.indices.is_none()
            && draw.shading != Shading::Lines
            && draw.setting.clip == Equations::default()
            && !draw.setting.is_under
            && is_same(&mesh.transform, &self.first.transform);
        if !is_whole {
            return;
        }
        self.meshes[1] += 1;
        join(&mut self.bounds, &boxes.of(mesh));
        for height in boxes.faces(mesh) {
            if !self.faces.iter().any(|h| (h - height).abs() <= ONE_HEIGHT) {
                self.faces.push(*height);
            }
        }
    }

    /// What it hides from an eye. `None` where something of it is see-through, cut, hidden or out of view, where it has
    /// steps, as a board of several regions does, and for an eye in it.
    fn hides(&self, eye: &Eye) -> Option<Hidden<'a>> {
        let [all, whole] = self.meshes;
        let &[a, b] = self.faces.as_slice() else {
            return None;
        };
        let (low, high) = (a.min(b), a.max(b));
        let (from, to) = self.bounds;
        let is_closed = (from[2] - low).abs() <= ONE_HEIGHT && (to[2] - high).abs() <= ONE_HEIGHT;
        if all != whole || !is_closed {
            return None;
        }
        let model = self.first.transform.map(f64::from);
        let own = Transform::new(model)
            .ok()?
            .inverse()
            .point(eye.at.map(f64::from));
        let (up, down) = (own[2] > f64::from(high), own[2] < f64::from(low));
        let is_beside = (0..2).any(|k| own[k] < f64::from(from[k]) || own[k] > f64::from(to[k]));
        if !(up || down || is_beside) {
            return None;
        }
        let corners: [V3; 8] = std::array::from_fn(|i| {
            [0, 1, 2].map(|k| f64::from(if i >> k & 1 == 0 { from } else { to }[k]))
        });
        let room = self.sliver(eye, own, &corners).map(|room| room as f32);
        Some(Hidden {
            frame: &self.first.transform,
            bounds: ([from[0], from[1], low], [to[0], to[1], high]),
            far: [room.filter(|_| down), room.filter(|_| up)],
        })
    }

    /// How thick something behind the board may be to be seen on no more than [`SLIVER`] pixels beside it.
    fn sliver(&self, eye: &Eye, own: V3, corners: &[V3; 8]) -> Option<f64> {
        let (vp, model) = (eye.vp.map(f64::from), self.first.transform.map(f64::from));
        let length = |row: usize| {
            let way = [0, 4, 8].map(|column| vp[column + row]);
            dot(way, way).sqrt()
        };
        // How many pixels the length of one takes at a depth of one. The depth is the same everywhere in a parallel view.
        let (wide, high, deep) = (length(0), length(1), length(3));
        let pixels = high * f64::from(eye.height) / 2.0;
        // What is at the corner of the picture is this much nearer along the view than to the eye, and as much larger.
        let slant = (1.0 + (deep / wide).powi(2) + (deep / high).powi(2)).sqrt();
        let depths = corners.map(|c| {
            let [x, y, z] = apply(&model, c);
            vp[3] * x + vp[7] * y + vp[11] * z + vp[15]
        });
        let depth = depths.into_iter().fold(f64::INFINITY, f64::min);
        // Seen straight from above nothing sticks out. The eye looks at the farthest corner the flattest.
        let flat = corners.iter().map(|corner| {
            let way = sub(*corner, own);
            way[0].hypot(way[1]) / dot(way, way).sqrt()
        });
        let flat = flat.fold(0.0, f64::max);
        let by_corners = if depth > 0.0 {
            pixels * flat * slant / depth
        } else {
            f64::INFINITY
        };
        // An eye close to the board has corners behind it. What is flat is far then, and what is near is seen from above.
        let above = corners.iter().map(|c| (own[2] - c[2]).abs());
        let above = above.fold(f64::INFINITY, f64::min);
        let by_height = if deep > 0.0 {
            pixels * slant * slant / (2.0 * above * deep)
        } else {
            f64::INFINITY
        };
        let room = SLIVER / by_corners.min(by_height);
        (room > 0.0).then_some(room)
    }
}

/// Takes the draws out that the board they are of hides.
pub(super) fn leave_out(frame: &Frame<'_>, draws: &mut Vec<Draw<'_>>, boxes: &mut Boxes) {
    let mut slabs: BTreeMap<u32, Slab<'_>> = BTreeMap::new();
    for mesh in frame.data.meshes.iter().filter(|m| is_laminate(m)) {
        let slab = slabs.entry(mesh.id.instance).or_insert_with(|| Slab {
            first: mesh,
            meshes: [0; 2],
            faces: Vec::new(),
            bounds: EMPTY_BOX,
        });
        slab.meshes[0] += 1;
    }
    let solid = draws.iter().filter(|d| d.pass == Pass::Opaque && !d.is_cap);
    for draw in solid.filter(|d| is_laminate(d.mesh)) {
        if let Some(slab) = slabs.get_mut(&draw.mesh.id.instance) {
            slab.add(draw, boxes);
        }
    }
    let hidden = slabs
        .iter()
        .filter_map(|(i, slab)| Some((*i, slab.hides(&frame.eye)?)));
    let hidden: BTreeMap<u32, Hidden<'_>> = hidden.collect();
    if hidden.is_empty() {
        return;
    }
    draws.retain(|draw| {
        let mesh = draw.mesh;
        let is_layer = !mesh.is_model() && mesh.id.component.is_none() && !is_laminate(mesh);
        let by = hidden
            .get(&mesh.id.instance)
            .filter(|_| is_layer && !draw.is_cap);
        !by.is_some_and(|by| by.has(mesh, boxes.of(mesh)))
    });
}

#[cfg(test)]
mod tests {
    use super::super::draw::tests::with_frame;
    use super::super::{Projection, Scene3dData, Scene3dView, SceneLayer};
    use super::*;
    use std::sync::Arc;

    /// A board of 100 by 100 mm and 1.6 mm thick with copper in it and on both sides, and a part below it.
    fn board() -> Scene3dData {
        let look = || pcb_scene3d::Material::from_srgb_f32("m", [0.5, 0.5, 0.5, 1.0], 0.0, 0.5);
        let block = |name: &str, [low, high]: [f64; 2]| {
            let body =
                pcb_scene3d::mesh::Mesh::block(name, [-50.0, -50.0, low], [50.0, 50.0, high]);
            (body, look())
        };
        let mut scene = Scene3dData::from_meshes([
            block("laminate", [-0.8, 0.8]),
            block("top", [0.8, 0.835]),
            block("inner", [0.2, 0.235]),
            block("bottom", [-0.835, -0.8]),
            block("barrels", [-0.835, 0.835]),
            block("part", [-5.0, -0.84]),
        ]);
        for mesh in &mut scene.meshes {
            if &*mesh.name != "part" {
                mesh.layer = SceneLayer::Board;
                mesh.surface = Surface::Copper;
                mesh.id = super::super::MeshId::default();
            }
            if &*mesh.name == "laminate" {
                mesh.surface = Surface::Laminate;
            }
        }
        scene
    }

    /// The names of what is drawn of a scene that fills the view.
    fn drawn(view: &mut Scene3dView) -> Vec<String> {
        drawn_from(view, None)
    }

    /// The same from this far away.
    fn drawn_from(view: &mut Scene3dView, distance: Option<f32>) -> Vec<String> {
        let mut camera = view.camera;
        with_frame(view, |frame| {
            let mut eye = frame.eye;
            if let Some(distance) = distance {
                camera.distance = distance;
                eye.vp = camera.view_proj(1.0, 0.05, 1000.0);
                eye.at = camera.viewpoint();
            }
            let frame = &Frame { eye, ..*frame };
            let mut boxes = Boxes::default();
            let mut draws = super::super::draw::draws(frame, &mut boxes);
            leave_out(frame, &mut draws, &mut boxes);
            let mut names: Vec<String> = draws.iter().map(|d| d.mesh.name.to_string()).collect();
            names.sort_unstable();
            names
        })
    }

    /// PV-V3D-4.19
    #[test]
    fn what_a_whole_board_hides_is_not_drawn() {
        let mut view = Scene3dView::new(Arc::new(board()));
        for projection in [Projection::Perspective, Projection::Parallel] {
            view.camera.projection = projection;
            view.camera.pitch = 60.0;
            assert_eq!(drawn(&mut view), ["barrels", "laminate", "part", "top"]);
            view.camera.pitch = -60.0;
            assert_eq!(drawn(&mut view), ["barrels", "bottom", "laminate", "part"]);
        }
        // Close to the board the edge of the copper below is more than a speck.
        view.camera.projection = Projection::Perspective;
        view.camera.pitch = 60.0;
        let all = ["barrels", "bottom", "laminate", "part", "top"];
        assert_eq!(drawn_from(&mut view, Some(5.0)), all);
    }

    /// PV-V3D-4.19
    #[test]
    fn layers_overhanging_the_board_remain_visible() {
        let mut scene = board();
        // Both internal and far-side copper protrude beyond the laminate.
        for (mesh, axis) in scene.meshes[2..4].iter_mut().zip([0, 1]) {
            for vertex in Arc::make_mut(&mut mesh.vertices).as_chunks_mut::<6>().0 {
                vertex[axis] += 5.0;
            }
        }
        let mut view = Scene3dView::new(Arc::new(scene));
        view.camera.pitch = 60.0;
        assert_eq!(
            drawn(&mut view),
            ["barrels", "bottom", "inner", "laminate", "part", "top"]
        );
    }

    /// PV-V3D-4.19
    #[test]
    fn a_board_that_shows_its_inside_hides_nothing() {
        let all = ["barrels", "bottom", "inner", "laminate", "part", "top"];
        let shown = |change: &dyn Fn(&mut Scene3dData)| {
            let mut scene = board();
            change(&mut scene);
            let mut view = Scene3dView::new(Arc::new(scene));
            drawn(&mut view)
        };
        assert_ne!(shown(&|_| ()), all);
        let see_through = |scene: &mut Scene3dData| scene.meshes[0].color[3] = 0.5;
        assert_eq!(shown(&see_through), all);
        // A region with another thickness, as on a rigid-flex board.
        let stepped = |scene: &mut Scene3dData| {
            let mut flex = scene.meshes[2].clone();
            flex.surface = Surface::Laminate;
            flex.name = "flex".into();
            scene.meshes.push(flex);
        };
        assert!(shown(&stepped).contains(&"inner".to_owned()));
        // Cut open.
        let mut view = Scene3dView::new(Arc::new(board()));
        let plane = ecad_field::Plane::across([0.0; 3], [0.0, -1.0, 0.0]).unwrap();
        view.clip = Some(super::super::Clip::new(plane));
        assert!(drawn(&mut view).contains(&"inner".to_owned()));
    }
}
