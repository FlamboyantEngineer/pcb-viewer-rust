//! Board material identities carried through mesh upload and visibility changes.

/// Optical treatment for a board surface. Values are shared with the fragment shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Surface {
    /// A component or a mesh with no board material.
    Model = 0,
    /// Glass fibre and epoxy, including the cut edges.
    Laminate = 1,
    /// Bare copper foil or plating.
    Copper = 2,
    /// Solder mask over laminate.
    Mask = 3,
    /// Solder mask over a copper trace or plane.
    CoveredCopper = 4,
    /// Gold finish on exposed land.
    Gold = 5,
    /// Tin finish on exposed land.
    Tin = 6,
    /// Printed legend ink.
    Silkscreen = 7,
    /// Solder paste before reflow.
    SolderPaste = 8,
    /// Flexible dielectric film, composited over the far-side conductors.
    FlexLaminate = 9,
    /// Resin in a filled or plugged via.
    ViaFill = 10,
}

impl Surface {
    pub(super) fn from_name(name: &str) -> Self {
        let base = name
            .strip_suffix("_top")
            .or_else(|| name.strip_suffix("_bottom"))
            .unwrap_or(name);
        match base {
            "laminate" => Self::Laminate,
            "flex_laminate" => Self::FlexLaminate,
            "copper" => Self::Copper,
            "mask" | "solder_mask" => Self::Mask,
            "covered_copper" => Self::CoveredCopper,
            "gold" => Self::Gold,
            "tin" | "finish" => Self::Tin,
            "silkscreen" => Self::Silkscreen,
            "solder_paste" => Self::SolderPaste,
            "via_fill" => Self::ViaFill,
            _ => Self::Model,
        }
    }

    /// Whether this is bare or finished copper. Copper seen through the mask is the mask's.
    pub fn is_copper(self) -> bool {
        matches!(self, Self::Copper | Self::Gold | Self::Tin)
    }
}

#[cfg(test)]
mod tests {
    use super::Surface;
    use crate::scene3d::{MemoryModels, Scene3dData, material};
    use ecad_model::{Board, board::Component, geometry::Color, layer::Side};
    use pcb_scene3d::{ComponentNode, Material, Scene, math::IDENTITY, mesh::Mesh};
    use std::collections::BTreeSet;

    fn triangle(index: usize) -> Mesh {
        let mut mesh = Mesh::new("anonymous", index);
        mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        mesh.normals = vec![[0.0, 0.0, 1.0]; 3];
        mesh.indices = vec![0, 1, 2];
        mesh
    }

    #[test]
    fn named_board_finishes_match_shader_slots_and_ignore_stack_side() {
        let source = include_str!("scene.frag");
        for (name, surface) in [
            ("model", Surface::Model),
            ("laminate", Surface::Laminate),
            ("flex_laminate", Surface::FlexLaminate),
            ("copper", Surface::Copper),
            ("mask", Surface::Mask),
            ("covered_copper", Surface::CoveredCopper),
            ("gold", Surface::Gold),
            ("tin", Surface::Tin),
            ("silkscreen", Surface::Silkscreen),
            ("solder_paste", Surface::SolderPaste),
            ("via_fill", Surface::ViaFill),
        ] {
            let declaration = format!("const int {} = {};", name.to_uppercase(), surface as i32);
            assert!(source.contains(&declaration), "{declaration}");
            assert_eq!(Surface::from_name(name), surface);
            if matches!(
                surface,
                Surface::Mask | Surface::CoveredCopper | Surface::Silkscreen
            ) {
                for side in ["top", "bottom"] {
                    assert_eq!(Surface::from_name(&format!("{name}_{side}")), surface);
                }
            }
        }
        assert_eq!(Surface::from_name("unrecognized"), Surface::Model);
    }

    #[test]
    fn flexible_film_preserves_opacity_during_upload_and_filtering() {
        let scene = Scene {
            materials: vec![
                Material::srgb("flex_laminate", Color::rgba(219, 185, 119, 210), 0.0, 0.65),
                Material::srgb("laminate", Color::rgb(210, 180, 130), 0.0, 0.65),
            ],
            meshes: vec![triangle(0), triangle(1)],
            ..Scene::default()
        };
        let data = Scene3dData::from_scene(&scene, &Board::default(), &mut MemoryModels::default());
        let filtered = data.filtered(|mesh| mesh.surface == Surface::FlexLaminate);
        assert_eq!(filtered.meshes.len(), 1);
        let (color, _) = material(&filtered.meshes[0], &BTreeSet::new());
        assert!((color[3] - 210.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn layer_filtering_preserves_face_colours_materials_and_component_appearance() {
        let board = Board {
            components: vec![Component::default()],
            ..Board::default()
        };
        let scene = Scene {
            materials: vec![
                Material::srgb("mask_top", Color::rgb(17, 31, 184), 0.0, 0.36),
                Material::srgb("mask_bottom", Color::rgb(164, 25, 62), 0.0, 0.49),
                Material::srgb("silkscreen_top", Color::rgb(232, 193, 31), 0.0, 0.63),
                Material::srgb("covered_copper_bottom", Color::rgb(192, 34, 71), 0.18, 0.31),
            ],
            meshes: vec![
                triangle(0),
                triangle(1),
                triangle(2),
                triangle(3),
                triangle(99),
            ],
            components: vec![ComponentNode {
                component: 0,
                designator: "C1".into(),
                side: Side::Top,
                transform: IDENTITY,
                models: Vec::new(),
                placeholder: Some(triangle(0)),
            }],
            ..Scene::default()
        };
        let data = Scene3dData::from_scene(&scene, &board, &mut MemoryModels::default());
        let filtered = data.filtered(|mesh| mesh.surface != Surface::Silkscreen);
        assert_eq!(data.meshes[2].surface, Surface::Silkscreen);
        let bytes = |rgb: [f32; 4]| rgb.map(|v| (v * 255.0).round() as u8);
        assert_eq!(bytes(data.meshes[2].color), [232, 193, 31, 255]);
        let m = &filtered.meshes;
        assert_eq!(m[0].surface, Surface::Mask);
        assert_eq!(bytes(m[0].color), [17, 31, 184, 255]);
        assert_eq!(m[1].surface, Surface::Mask);
        assert_eq!(bytes(m[1].color), [164, 25, 62, 255]);
        assert_eq!(m[2].surface, Surface::CoveredCopper);
        assert!((m[2].metallic - 0.18).abs() < f32::EPSILON);
        assert!((m[2].roughness - 0.31).abs() < f32::EPSILON);
        assert_eq!(m[3].surface, Surface::Model);
        assert_eq!(m[4].surface, Surface::Model);
        let selected = BTreeSet::from([0]);
        assert_eq!(bytes(material(&m[0], &selected).0), [17, 31, 184, 255]);
        assert_eq!(bytes(material(&m[4], &selected).0), [166, 77, 255, 255]);
        assert_eq!(
            bytes(material(&m[4], &BTreeSet::new()).0),
            [17, 31, 184, 255]
        );
    }
}
