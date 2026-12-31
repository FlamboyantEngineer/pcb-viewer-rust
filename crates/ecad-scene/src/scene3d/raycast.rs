//! What a ray meets first: a component, a body or the board.

use ecad_field::V3;
use ecad_field::geometry::{add, scaled, unit};

use super::cut::{CutFrame, Cuts};
use super::layers::{Filter, Looks};
use super::picking::{Candidate, Picker, slack};
use super::{Clip, CpuMesh, MeshId, Scene3dData, SceneLayer, SceneState, Surface};

/// The visible surface on a ray.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Hit {
    /// The mesh, also for the cut face in it. Its `instance` tells which part of an assembly it is of.
    pub mesh: MeshId,
    /// The component, by its number in the whole scene ([`CpuMesh::component`]). `None` for the board and
    /// for a body that is no component.
    pub component: Option<usize>,
    /// The number of the triangle in the mesh, by which
    /// [`Features::face_at`](crate::assembly::Features::face_at) finds the face. `None` for a cut face, and in a view
    /// that shows materials.
    pub triangle: Option<u32>,
    /// Where it was hit in the scene, millimetres.
    pub world: V3,
    /// Whether this is the face that a [`Clip`] leaves in a body.
    pub cut_face: bool,
}

#[doc(hidden)]
impl Hit {
    /// The place on a mesh, or on the cut face in it, at a distance along a ray.
    pub fn new(
        on: &CpuMesh,
        cut_face: bool,
        triangle: Option<u32>,
        (origin, dir): (V3, V3),
        distance: f64,
    ) -> Self {
        Self {
            mesh: on.id,
            component: on.component,
            triangle: triangle.filter(|_| !cut_face),
            world: add(origin, scaled(dir, distance)),
            cut_face,
        }
    }
}

/// Finds what is seen where a ray goes, as a click in a view does. Keep it for the next ray: what it has
/// worked out for the meshes and the clip is used again while the scene has the same
/// [`Scene3dData::generation`]. A scene whose list of meshes a host has edited by hand gets another one
/// with `filtered(|_| true)`.
///
/// ```
/// use ecad_scene::assembly::Features;
/// use ecad_scene::{OrbitCamera, Raycaster, Scene3dData, SceneState};
/// # use pcb_scene3d::{Material, mesh::Mesh};
/// # let block = Mesh::block("block", [-5.0; 3], [5.0; 3]);
/// # let scene = Scene3dData::from_meshes([(block, Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3))]);
///
/// // The middle of a picture that is twice as wide as high.
/// let mut camera = OrbitCamera::default();
/// camera.fit(scene.bounds);
/// let (origin, dir) = camera.ray([0.0, 0.0], 2.0);
/// let ray = [origin, dir].map(|v| v.map(f64::from));
///
/// let mut raycaster = Raycaster::default();
/// let hit = raycaster.pick(&scene, &SceneState::default(), None, ray[0], ray[1]).ok_or("nothing")?;
/// let triangle = hit.triangle.ok_or("a cut face")?;
/// let face = Features::default().face_at(&scene, hit.mesh, triangle, hit.world)?;
/// assert!(face.shape.normal().is_some());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Default)]
pub struct Raycaster {
    picker: Picker,
    cuts: Cuts,
    looks: Looks,
    /// The generation of the scene and the number of the cut whose surfaces `picker` keeps.
    kept_for: Option<(u64, u64)>,
}

impl std::fmt::Debug for Raycaster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Raycaster")
            .field("indexed", &self.picker.indexed())
            .finish_non_exhaustive()
    }
}

impl Raycaster {
    /// The nearest component on the ray that is seen and not behind a part of the board or another body,
    /// or else the nearest of these. Of parts at the same place it is the last one, whose pixels are the
    /// ones seen. What `clip` takes away is not there, and its cut faces are.
    ///
    /// `state` says which layers and instances are shown and which let the ray through
    /// ([`InstanceLook::pickable`](super::InstanceLook::pickable)); its camera does not matter. A mesh without a pixel is passed. Everything else
    /// is met, however clear its own colour or its look makes it.
    ///
    /// The ray begins at `origin`; `dir` can have any length but 0. [`OrbitCamera::ray`](super::OrbitCamera::ray)
    /// gives that of a point of a picture.
    pub fn pick(
        &mut self,
        scene: &Scene3dData,
        state: &SceneState,
        clip: Option<&Clip>,
        origin: V3,
        dir: V3,
    ) -> Option<Hit> {
        // Picking tolerances are in millimetres. Scale before taking the norm so
        // even a very large or very small direction has a representable length.
        let scale = dir.into_iter().map(f64::abs).fold(0.0, f64::max);
        let dir = unit(dir.map(|v| v / scale))?;
        let shown = Filter::of(state);
        if self.looks != shown.looks {
            self.looks = shown.looks.clone();
            self.cuts.set_looks(self.looks.clone());
        }
        while self.cuts.update(clip, scene, None) {}
        let now = (scene.generation, self.cuts.serial);
        if self.kept_for.replace(now) != Some(now) {
            let faces = self.cuts.frame.caps.iter().filter_map(|c| c.mesh());
            self.picker.retain(scene.meshes.iter().chain(faces));
        }
        let seen = Seen {
            finds: &|_, _| true,
            is_opaque: &|_, _| true,
            is_through: &|_| false,
        };
        let cut = &self.cuts.frame;
        pick(&mut self.picker, scene, cut, &shown, &seen, origin, dir)
    }
}

/// What a view adds to the question whether a ray finds a mesh that is shown. A mesh is given with its place
/// in the scene, a cut face with that of the mesh it is in.
#[doc(hidden)]
pub struct Seen<'a> {
    /// Whether the ray finds it.
    pub finds: &'a dyn Fn(usize, &CpuMesh) -> bool,
    /// Whether it hides the components behind it.
    pub is_opaque: &'a dyn Fn(usize, &CpuMesh) -> bool,
    /// Whether a component is seen through all that is before it.
    pub is_through: &'a dyn Fn(usize) -> bool,
}

/// Whether a mesh of the board, or another body, hides the components behind it. Print and paste lie
/// on what does.
fn hides_components(m: &CpuMesh) -> bool {
    let body = m.surface == Surface::Model && (m.is_model() || m.layer == SceneLayer::Board);
    m.component.is_none()
        && (m.surface.is_laminate()
            || matches!(
                m.surface,
                Surface::Mask | Surface::CoveredCopper | Surface::ViaFill
            )
            || m.surface.is_copper()
            || body)
}

/// [`Raycaster::pick`] with a cut that was made and the rules of a view.
#[doc(hidden)]
pub fn pick(
    picker: &mut Picker,
    data: &Scene3dData,
    cut: &CutFrame,
    shown: &Filter,
    how: &Seen<'_>,
    origin: V3,
    dir: V3,
) -> Option<Hit> {
    let is_there = |m: &CpuMesh| shown.takes_pointer(m) && m.has_pixels();
    let caps = || {
        let caps = cut.caps.iter().filter(|c| !c.on_net);
        let caps = caps.filter_map(|c| Some((c.of, c.mesh()?, true)));
        caps.filter(|(_, m, _)| is_there(m))
    };
    let scene = || {
        let meshes = data.meshes.iter().enumerate();
        meshes.filter_map(|(i, m)| is_there(m).then_some((i, m, false)))
    };
    let surface = |(_, mesh, cut_face)| Candidate::<'_, ()> {
        mesh,
        clip: cut.of(mesh),
        cut_face,
        parts: Vec::new(),
    };
    let seen = |is_component: bool| {
        let all = caps().chain(scene());
        all.filter(move |(i, m, _)| m.component.is_some() == is_component && (how.finds)(*i, m))
    };
    let nearest = |picker: &mut Picker, is_component: bool| {
        let surfaces = seen(is_component).map(surface);
        let (distance, spot, on) = picker.place(surfaces, origin, dir)?;
        let hit = Hit::new(
            on.mesh,
            on.cut_face,
            Some(spot.triangle),
            (origin, dir),
            distance,
        );
        Some((hit, distance, spot.surface))
    };
    let bare = |picker: &mut Picker| nearest(picker, false).map(|(hit, ..)| hit);
    let Some((part, distance, place)) = nearest(picker, true) else {
        return bare(picker);
    };
    if seen(true)
        .nth(place)
        .is_some_and(|(i, ..)| (how.is_through)(i))
    {
        return Some(part);
    }
    // Only now, as most rays meet no component at all.
    let opaque = |i: &usize, m: &CpuMesh| (how.is_opaque)(*i, m);
    // A visible laminate may be on another board or have an opening here.
    let board = scene().filter(|(i, m, _)| hides_components(m) && opaque(i, m));
    let faces = caps().filter(|(i, m, _)| m.component.is_none() && opaque(i, m));
    let before = distance - slack(distance);
    if picker.hides(faces.chain(board).map(surface), origin, dir, before) {
        bare(picker)
    } else {
        Some(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::m32;
    use pcb_scene3d::{math::IDENTITY, mesh::Mesh};

    trait PickComponent {
        fn pick_component(
            &self,
            origin: [f32; 3],
            dir: [f32; 3],
            state: &SceneState,
        ) -> Option<usize>;
    }

    impl PickComponent for Scene3dData {
        fn pick_component(
            &self,
            origin: [f32; 3],
            dir: [f32; 3],
            state: &SceneState,
        ) -> Option<usize> {
            let (origin, dir) = (origin.map(f64::from), dir.map(f64::from));
            let hit = Raycaster::default().pick(self, state, None, origin, dir);
            hit?.component
        }
    }

    fn rectangle(name: &str, x0: f32, x1: f32, z: f32) -> Mesh {
        let mut m = Mesh::new(name, 0);
        m.positions = vec![[x0, -1.0, z], [x0, 1.0, z], [x1, 1.0, z], [x1, -1.0, z]];
        m.normals = vec![[0.0, 0.0, 1.0]; 4];
        m.indices = vec![0, 1, 2, 0, 2, 3];
        m
    }

    /// PV-V3D-3.4
    #[test]
    fn visible_substrate_blocks_far_models_except_through_openings_and_overhangs() {
        let mut d = Scene3dData::default();
        let all = SceneState::default();
        let identity = m32(&IDENTITY);
        // Even a misleading mesh name must leave the print on its own layer.
        d.push(
            &rectangle("board_faces", -6.0, 6.0, 0.1).on(SceneLayer::TopSilkscreen),
            &[],
            identity,
            None,
        );
        for (x0, x1) in [(-5.0, -0.5), (0.5, 5.0)] {
            d.push(&rectangle("board_faces", x0, x1, 0.0), &[], identity, None);
        }
        let mut transform = identity;
        transform[14] = -1.0;
        d.push(&rectangle("far", -0.5, 6.0, 0.0), &[], transform, Some(1));
        d.push(&rectangle("near", -3.0, -2.0, 1.0), &[], identity, Some(2));
        let down = [0.0, 0.0, -1.0];
        let up = [0.0, 0.0, 1.0];
        assert_eq!(d.pick_component([1.0, 0.0, 5.0], down, &all), None);
        assert_eq!(d.pick_component([1.0, 0.0, -5.0], up, &all), Some(1));
        assert_eq!(d.pick_component([-2.5, 0.0, -5.0], up, &all), None);
        assert_eq!(d.pick_component([-2.5, 0.0, 5.0], down, &all), Some(2));
        assert_eq!(d.pick_component([0.0, 0.0, 5.0], down, &all), Some(1));
        assert_eq!(d.pick_component([5.5, 0.0, 5.0], down, &all), Some(1));
        assert_eq!(
            d.pick_component([5.5, 0.0, 5.0], [-0.5, 0.0, -1.0], &all),
            None
        );
        let no_board = SceneState {
            show_board: false,
            ..SceneState::default()
        };
        assert_eq!(d.pick_component([1.0, 0.0, 5.0], down, &no_board), Some(1));
        let bare = d.filtered(|m| m.bounds.0[2] < 0.05);
        assert_eq!(bare.pick_component([1.0, 0.0, 5.0], down, &all), None);
        let hidden = d.filtered(|m| m.component.is_some() || m.bounds.0[2] > 0.05);
        assert_eq!(hidden.pick_component([1.0, 0.0, 5.0], down, &all), Some(1));
        let models_off = d.filtered(|m| m.component.is_none());
        assert_eq!(models_off.pick_component([0.0, 0.0, 5.0], down, &all), None);
    }

    #[test]
    fn mask_and_via_fill_hide_only_what_is_behind_them() {
        use ecad_model::geometry::Color;
        use pcb_scene3d::Material;
        for name in ["mask", "mask_bottom", "covered_copper_top", "via_fill"] {
            let mut d = Scene3dData::default();
            let all = SceneState::default();
            let identity = m32(&IDENTITY);
            let material = Material::srgb(name, Color::rgb(40, 110, 40), 0.0, 0.40);
            d.push(
                &rectangle("coating", 0.0, 1.0, 0.0),
                &[material],
                identity,
                None,
            );
            d.push(&rectangle("model", -1.0, 1.0, -1.0), &[], identity, Some(1));
            let down = [0.0, 0.0, -1.0];
            assert_eq!(d.pick_component([0.5, 0.0, 2.0], down, &all), None);
            assert_eq!(d.pick_component([-0.5, 0.0, 2.0], down, &all), Some(1));
            let bare = d.filtered(|m| m.component.is_some());
            assert_eq!(bare.pick_component([0.5, 0.0, 2.0], down, &all), Some(1));
        }
    }

    /// PV-V3D-3.4
    #[test]
    fn copper_can_hide_a_part_where_the_laminate_does_not() {
        let mut scene = Scene3dData::default();
        let identity = m32(&IDENTITY);
        for (name, left, right) in [("laminate", -1.0, 0.0), ("copper", 0.0, 1.0)] {
            let material = pcb_scene3d::Material::from_srgb_f32(name, [1.0; 4], 0.0, 0.5);
            scene.push(
                &rectangle(name, left, right, 0.0),
                &[material],
                identity,
                None,
            );
        }
        scene.push(&rectangle("part", -1.0, 1.0, -1.0), &[], identity, Some(2));
        let at = |x, show_copper| {
            let state = SceneState {
                show_copper,
                ..SceneState::default()
            };
            scene.pick_component([x, 0.0, 2.0], [0.0, 0.0, -1.0], &state)
        };
        assert_eq!(at(0.5, true), None);
        assert_eq!(at(0.5, false), Some(2));
        assert_eq!(at(-0.5, false), None);
        let mut caster = Raycaster::default();
        let hit = caster.pick(
            &scene,
            &SceneState::default(),
            None,
            [0.5, 0.0, -2.0],
            [0.0, 0.0, 1.0],
        );
        assert_eq!(hit.and_then(|h| h.component), Some(2));
        assert_eq!(
            caster.picker.indexed(),
            1,
            "no index for copper behind the part"
        );
    }

    #[test]
    fn transparent_model_surfaces_do_not_block_the_visible_part() {
        let mut d = Scene3dData::default();
        let all = SceneState::default();
        let identity = m32(&IDENTITY);
        d.push(&rectangle("back", -1.0, 1.0, 0.0), &[], identity, Some(1));
        d.push(&rectangle("front", -1.0, 1.0, 1.0), &[], identity, Some(2));
        let origin = [0.2, 0.0, 4.0];
        let down = [0.0, 0.0, -1.0];
        d.meshes[1].color[3] = 0.5;
        assert_eq!(d.pick_component(origin, down, &all), Some(2));
        d.meshes[1].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, &all), Some(1));
        d.meshes[0].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, &all), None);
    }

    #[test]
    fn empty_space_inside_a_model_box_is_not_a_hit() {
        let mut d = Scene3dData::default();
        let all = SceneState::default();
        let mut mesh = rectangle("package", -1.0, 1.0, 0.0);
        mesh.indices.truncate(3);
        let mut transform = m32(&IDENTITY);
        transform[12] = 10.0;
        d.push(&mesh, &[], transform, Some(3));
        let down = [0.0, 0.0, -1.0];
        assert_eq!(d.pick_component([10.5, -0.5, 2.0], down, &all), None);
        assert_eq!(d.pick_component([9.5, 0.5, 2.0], down, &all), Some(3));
    }
}
