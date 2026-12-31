//! What lights up under the pointer: the part of the scene that a click there would select or pick.

use std::collections::HashSet;
use std::sync::Arc;

use ecad_scene::internal::own_region;
use egui::Color32;

use super::materials::{Look, Piece};
use super::setup::{Placement, SetupAnchor};
use super::view::Pass;
use super::{CpuMesh, MeshId, Scene3dEvents, Scene3dView};
use crate::assembly::FeatureId;

/// How much of the colour of the pointer lies over what is under it: enough to see at once, and the part
/// keeps its own colours and those of a highlight.
const LIGHT: f32 = 0.45;

/// What is lit in one frame.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Pointed {
    pub meshes: HashSet<MeshId>,
    /// The triangles of a face by the meshes that they are of.
    pub surfaces: Vec<(MeshId, Arc<[u32]>)>,
    pub color: Color32,
}

impl Pointed {
    /// What to draw over a mesh of the scene, or over the cut face in it.
    pub fn over(&self, mesh: MeshId, is_cut: bool, dim: f32) -> impl Iterator<Item = Piece> {
        let look = Look::plain(self.color, LIGHT, dim);
        let faces = self.surfaces.iter().filter(move |s| s.0 == mesh && !is_cut);
        let faces = faces.map(move |(_, triangles)| Piece {
            look,
            indices: Some(Arc::clone(triangles)),
        });
        let whole = self.meshes.contains(&mesh).then(|| Piece::from(look));
        whole.into_iter().chain(faces)
    }
}

impl Scene3dView {
    /// What a click of a host that places something would pick. A point is no part of the scene.
    pub(super) fn pointed_by(
        &mut self,
        placement: Placement,
        anchor: SetupAnchor,
    ) -> Option<Pointed> {
        match anchor {
            SetupAnchor::World(_) => None,
            SetupAnchor::Local { instance, .. } => (placement == Placement::Instance)
                .then(|| self.lit(|m| m.id.instance == instance))
                .flatten(),
            SetupAnchor::Solid { region, .. }
                if placement == Placement::Component && region.component.is_some() =>
            {
                let part = (region.instance, region.component);
                self.lit(|m| (m.id.instance, m.id.component) == part)
            }
            SetupAnchor::Solid { region, .. } => self.lit(|m| own_region(m) == region),
            SetupAnchor::Surface { face, .. } => self.pointed_face(face),
        }
    }

    fn pointed_face(&mut self, face: FeatureId) -> Option<Pointed> {
        let surfaces = self.face_triangles(face).to_vec();
        (!surfaces.is_empty()).then(|| Pointed {
            meshes: HashSet::new(),
            surfaces,
            color: self.look.hovered,
        })
    }

    /// What a click would select while no tool is on: the instance while an assembly is edited, the region
    /// while materials are shown, and else the component, or the body that is none. A board does not
    /// light up, and nothing does where the colours are those of values.
    pub(super) fn pointed_part(&mut self, pass: &Pass<'_>, ev: &Scene3dEvents) -> Option<Pointed> {
        let at = pass.resting_at()?;
        if !self.highlight_hovered || self.values.fields.is_shown() {
            return None;
        }
        if self.is_assembly_editing() {
            let instance = self.instance_at(pass.rect, &pass.filter, at)?;
            return self.lit(|m| m.id.instance == instance);
        }
        if let Some(region) = ev.region_hovered {
            return self.lit(|m| own_region(m) == region);
        }
        let hit = ev.hovered?;
        let (instance, component) = (hit.mesh.instance, hit.mesh.component);
        if component.is_some() {
            return self.lit(|m| (m.id.instance, m.id.component) == (instance, component));
        }
        let mut own = self
            .data
            .meshes
            .iter()
            .filter(|m| m.id.instance == instance);
        if own.any(|m| m.surface.is_laminate()) {
            return None;
        }
        self.lit(|m| m.id.instance == instance)
            // The one part of a scene needs no telling apart.
            .filter(|lit| self.data.meshes.iter().any(|m| !lit.meshes.contains(&m.id)))
    }

    fn lit(&self, is_part: impl Fn(&CpuMesh) -> bool) -> Option<Pointed> {
        let own = self.data.meshes.iter().filter(|m| m.has_pixels());
        let meshes: HashSet<_> = own.filter(|m| is_part(m)).map(|m| m.id).collect();
        (!meshes.is_empty()).then(|| Pointed {
            meshes,
            surfaces: Vec::new(),
            color: self.look.hovered,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use egui::Pos2;
    use pcb_scene3d::{Material, mesh::Mesh};

    use super::super::fixture::frame;
    use super::super::{Scene3dData, Surface, ViewPreset};
    use super::*;
    use crate::canvas::fixture::Harness;

    /// A board with two parts of two bodies each, and a housing beside it as another instance.
    fn scene() -> Arc<Scene3dData> {
        let block = |name: &str, x: f64, z: f64, half: f64| {
            let low = [x - half, -half, z];
            let paint = Material::from_srgb_f32("ink", [0.5, 0.5, 0.5, 1.0], 0.0, 0.5);
            (Mesh::block(name, low, [x + half, half, z + 1.0]), paint)
        };
        let mut board = Scene3dData::from_meshes([
            block("board_faces", 0.0, -1.0, 9.0),
            block("a", -5.0, 0.0, 2.0),
            block("a_pin", -5.0, 0.0, 2.5),
            block("b", 5.0, 0.0, 2.0),
        ]);
        let owners = [None, Some(0), Some(0), Some(1)];
        for (mesh, owner) in board.meshes.iter_mut().zip(owners) {
            (mesh.component, mesh.id.component) = (owner, owner);
            if owner.is_none() {
                mesh.surface = Surface::Laminate;
            }
        }
        let housing = Scene3dData::from_meshes([block("lid", 0.0, 0.0, 2.0)]);
        let there = ecad_field::Transform::of_axes(
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0, 14.0, 0.0],
        )
        .unwrap();
        let still = ecad_field::Transform::IDENTITY;
        Arc::new(Scene3dData::assembled([(1, &board, still), (2, &housing, there)]).unwrap())
    }

    struct Shown {
        h: Harness,
        view: Scene3dView,
    }

    impl Shown {
        fn new() -> Self {
            let mut view = Scene3dView::new(scene());
            view.camera.preset(ViewPreset::Top);
            let mut shown = Self {
                h: Harness::new(),
                view,
            };
            frame(&mut shown.h, &mut shown.view);
            shown
        }

        /// The meshes that light up at a point of the scene.
        fn lit(&mut self, [x, y, z]: [f32; 3]) -> Option<usize> {
            let Pos2 { x, y } = self.view.project([x, y, z]).unwrap();
            self.h.hover(x, y);
            frame(&mut self.h, &mut self.view);
            self.view.picture.pointed.as_ref().map(|p| p.meshes.len())
        }
    }

    const PART: [f32; 3] = [-5.0, 0.0, 1.0];
    const OTHER: [f32; 3] = [5.0, 0.0, 1.0];
    const BOARD: [f32; 3] = [0.0, 0.0, 0.0];
    const HOUSING: [f32; 3] = [0.0, 14.0, 1.0];

    /// PV-V3D-10.3
    #[test]
    fn a_pick_of_a_component_lights_all_of_it_and_one_of_a_solid_its_body() {
        let mut shown = Shown::new();
        let mut lit = |placement, at| {
            shown.view.placement = Some(placement);
            shown.lit(at)
        };
        assert_eq!(lit(Placement::Solid, PART), Some(1));
        assert_eq!(lit(Placement::Component, PART), Some(2));
        assert_eq!(lit(Placement::Component, HOUSING), Some(1));
        assert_eq!(lit(Placement::Solid, BOARD), Some(1));
        assert_eq!(lit(Placement::Instance, PART), Some(4));
        assert_eq!(lit(Placement::Point, PART), None);
    }

    /// PV-V3D-4.18
    #[test]
    fn what_a_click_would_select_lights_up_whole_and_a_board_does_not() {
        let mut shown = Shown::new();
        assert_eq!(shown.lit(PART), Some(2));
        assert_eq!(shown.lit(OTHER), Some(1));
        assert_eq!(shown.lit(HOUSING), Some(1));
        assert_eq!(shown.lit(BOARD), None);
        shown.view.highlight_hovered = false;
        assert_eq!(shown.lit(PART), None);
        shown.view.highlight_hovered = true;
        // Editing selects instances, so the board lights up with its parts.
        shown.view.set_assembly_editing(true);
        assert_eq!(shown.lit(PART), Some(4));
        assert_eq!(shown.lit(BOARD), Some(4));
        // Measuring shows the faces and edges that it picks.
        shown.view.set_measuring(true);
        assert_eq!(shown.lit(PART), None);
    }
}
