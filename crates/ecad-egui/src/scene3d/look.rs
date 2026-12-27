//! The colours a frame is drawn with: a highlighted net, a selection and lines in place of faces.

use std::collections::BTreeSet;

use egui::Color32;

use super::{CpuMesh, Surface, wire};

/// Whether a mesh is drawn as the edges of its triangles. A fully transparent one has no faces to see, and
/// gets no lines either. Of a board only the laminate is drawn, as a box: see [`is_left_out`].
pub(super) fn is_drawn_as_lines(wireframe: bool, m: &CpuMesh) -> bool {
    wireframe && m.has_pixels() && !is_left_out(wireframe, m)
}

/// Whether a wireframe leaves a mesh out: what lies on or in a board. The triangles of its copper, mask,
/// print and holes would hide the shapes that a wireframe is for.
fn is_left_out(wireframe: bool, m: &CpuMesh) -> bool {
    // Without a material of a board it is another body in its scene.
    wireframe && !m.is_model() && m.surface != Surface::Model && !is_laminate(m)
}

/// Whether a mesh is the body of a board, or of a rigid or flexible region of one.
pub(super) fn is_laminate(m: &CpuMesh) -> bool {
    !m.is_model() && matches!(m.surface, Surface::Laminate | Surface::FlexLaminate)
}

/// How far [`Scene3dView::dim`](super::Scene3dView::dim) fades the rest of the scene by default while nets are
/// highlighted (half way to the background).
pub const NET_FADE: f32 = 0.5;

/// The 2D view's net highlight colour.
pub(super) const NET_COLOR: Color32 = Color32::from_rgb(0xff, 0x8b, 0x24);

/// The colour of a selected component at first, and the light that it gives itself.
pub(super) const SELECTED: Color32 = Color32::from_rgb(166, 77, 255);
const SELECTED_GLOW: Color32 = Color32::from_rgb(48, 9, 76);
/// How much of another colour of the host a selected component gives as light.
const GLOW: f32 = 0.25;

/// How the scene is drawn, with colours in sRGB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Look {
    /// The net's colour and how much of it replaces the copper's own.
    pub(super) tint: [f32; 4],
    /// The background and how far the rest of the scene fades toward it.
    pub(super) fade: [f32; 4],
    /// The scene is drawn as lines.
    pub(super) wireframe: bool,
    /// The instance that is selected in assembly editing, with its tint and how much of that there is.
    pub(super) instance: Option<(u32, [f32; 4])>,
    /// The colour of the components that the host has selected.
    pub(super) selected: Color32,
}

/// How much of the accent replaces the colours of a selected instance: enough to tell it from a copy
/// beside it, and its parts can still be told apart.
const INSTANCE_TINT: f32 = 0.30;

fn rgb(c: Color32) -> [f32; 3] {
    [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0)
}

impl Look {
    /// With the selected instance of assembly editing in a colour.
    pub(super) fn with_instance(self, instance: Option<u32>, color: Color32) -> Self {
        let [r, g, b] = rgb(color);
        Self {
            instance: instance.map(|i| (i, [r, g, b, INSTANCE_TINT])),
            ..self
        }
    }

    pub(super) fn new(net: Color32, background: Color32, dim: Option<f32>) -> Self {
        let [r, g, b] = rgb(net);
        let [br, bg, bb] = rgb(background);
        Self {
            tint: [r, g, b, 0.8],
            fade: [br, bg, bb, dim.map_or(0.0, |d| d.clamp(0.0, 1.0))],
            wireframe: false,
            instance: None,
            selected: SELECTED,
        }
    }

    /// `(tint, fade)` for a mesh of the board (`net` false) or of the net.
    pub(super) fn of(&self, net: bool) -> ([f32; 4], [f32; 4]) {
        if net {
            (self.tint, [0.0; 4])
        } else {
            ([0.0; 4], self.fade)
        }
    }

    /// The tint of a mesh of the scene. One that is `painted` in the colour of its material keeps that,
    /// to be found in the legend; the box and the handles tell what is selected then.
    pub(super) fn instance_tint(&self, m: &CpuMesh, painted: bool) -> [f32; 4] {
        let own = self
            .instance
            .filter(|(i, _)| *i == m.id.instance && !painted);
        own.map_or([0.0; 4], |(_, tint)| tint)
    }

    /// The colour of the lines of a mesh, faded like the rest of the scene. `None` for a mesh
    /// drawn as faces.
    pub(super) fn lines(&self, m: &CpuMesh, color: [f32; 4]) -> Option<[f32; 3]> {
        if !is_drawn_as_lines(self.wireframe, m) {
            return None;
        }
        let [r, g, b, amount] = self.fade;
        let mut ink = wire::ink(color, [r, g, b]);
        for (c, back) in ink.iter_mut().zip([r, g, b]) {
            *c += (back - *c) * amount;
        }
        Some(ink)
    }

    /// Whether a mesh of the scene is not drawn at all.
    pub(super) fn leaves_out(&self, m: &CpuMesh) -> bool {
        is_left_out(self.wireframe, m)
    }

    /// How a mesh is shaded: its own surface, except that a highlighted net's copper under
    /// solder mask and its plated finish are drawn as bare copper, so the whole net shows
    /// in one clear colour.
    pub(super) fn surface(m: &CpuMesh, net: bool) -> (Surface, [f32; 2], [f32; 4]) {
        if net
            && matches!(
                m.surface,
                Surface::CoveredCopper | Surface::Gold | Surface::Tin
            )
        {
            (Surface::Copper, COPPER_FINISH, COPPER_COLOR)
        } else {
            (m.surface, [m.metallic, m.roughness], m.color)
        }
    }
}

/// Bare copper as pcb-scene3d's `copper` material: sRGB colour, metallic and roughness.
const COPPER_COLOR: [f32; 4] = [
    0xc5 as f32 / 255.0,
    0x76 as f32 / 255.0,
    0x40 as f32 / 255.0,
    1.0,
];

const COPPER_FINISH: [f32; 2] = [0.84, 0.36];

// Each selected placement gets its own diffuse and emissive colours in sRGB.
// The source material can be shared by many placements. The alpha stays the material's own,
// which also decides the pass it is drawn in: a lens stays a lens, an invisible model invisible.
pub(super) fn material(
    mesh: &CpuMesh,
    selected: &BTreeSet<usize>,
    color: Color32,
) -> ([f32; 4], [f32; 3]) {
    if mesh.component.is_some_and(|i| selected.contains(&i)) {
        let [r, g, b] = rgb(color);
        let glow = if color == SELECTED {
            rgb(SELECTED_GLOW)
        } else {
            [r, g, b].map(|v| v * GLOW)
        };
        ([r, g, b, mesh.color[3]], glow)
    } else {
        (mesh.color, [0.0; 3])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::Scene3dView;
    use crate::scene3d::Surface;
    use crate::scene3d::fixture::mesh;
    use std::sync::Arc;

    #[test]
    fn the_shader_numbers_the_finishes_as_the_scene_does() {
        let source = include_str!("scene.frag");
        for (name, surface) in [
            ("MODEL", Surface::Model),
            ("LAMINATE", Surface::Laminate),
            ("FLEX_LAMINATE", Surface::FlexLaminate),
            ("COPPER", Surface::Copper),
            ("MASK", Surface::Mask),
            ("COVERED_COPPER", Surface::CoveredCopper),
            ("GOLD", Surface::Gold),
            ("TIN", Surface::Tin),
            ("SILKSCREEN", Surface::Silkscreen),
            ("SOLDER_PASTE", Surface::SolderPaste),
            ("VIA_FILL", Surface::ViaFill),
        ] {
            let declaration = format!("const int {name} = {};", surface as i32);
            assert!(source.contains(&declaration), "{declaration}");
        }
    }

    #[test]
    fn a_selected_component_is_tinted_and_the_board_keeps_its_colour() {
        let coloured = |component| {
            let mut mesh = mesh(component, 0.0);
            mesh.color = [17, 31, 184, 210].map(|v: u8| f32::from(v) / 255.0);
            mesh
        };
        let bytes = |mesh, selected: &[usize]| {
            let selected = selected.iter().copied().collect();
            material(mesh, &selected, SELECTED)
                .0
                .map(|v| (v * 255.0).round() as u8)
        };
        let (board, part) = (coloured(None), coloured(Some(0)));
        assert_eq!(bytes(&board, &[0]), [17, 31, 184, 210]);
        assert_eq!(bytes(&part, &[]), [17, 31, 184, 210]);
        assert_eq!(bytes(&part, &[0])[..3], [166, 77, 255]);
    }

    #[test]
    fn a_net_highlight_tints_its_copper_and_fades_the_rest() {
        let look = Look::new(NET_COLOR, Color32::from_rgb(0, 0, 255), Some(0.5));
        let (tint, fade) = look.of(false);
        let bits = |v: f32| v.to_bits();
        assert_eq!(bits(tint[3]), bits(0.0));
        assert_eq!(fade.map(bits), [0.0, 0.0, 1.0, 0.5].map(bits));
        let (tint, fade) = look.of(true);
        assert_eq!(bits(fade[3]), bits(0.0));
        assert!((tint[0] - 1.0).abs() < 1e-6 && tint[3] > 0.0);
        // No net, no fade; the amount is clamped.
        assert_eq!(
            bits(Look::new(NET_COLOR, Color32::BLACK, None).fade[3]),
            bits(0.0)
        );
        assert_eq!(
            bits(Look::new(NET_COLOR, Color32::BLACK, Some(3.0)).fade[3]),
            bits(1.0)
        );
    }

    #[test]
    fn a_highlighted_net_without_copper_fades_the_rest() {
        let mut view = Scene3dView::new(Arc::default());
        let fade = |v: &Scene3dView| v.frame_look().fade[3].to_bits();
        assert_eq!(fade(&view), 0.0_f32.to_bits());
        view.set_net_overlay(Some(Arc::default()));
        assert_eq!(fade(&view), NET_FADE.to_bits());
        view.set_net_overlay(None);
        assert_eq!(fade(&view), 0.0_f32.to_bits());
    }

    #[test]
    fn a_nets_copper_under_mask_and_finish_is_shaded_like_bare_copper() {
        let mut covered = mesh(None, 0.0);
        covered.surface = Surface::CoveredCopper;
        covered.color = [0.1, 0.5, 0.2, 1.0];
        let mut exposed = mesh(None, 0.0);
        exposed.surface = Surface::Copper;
        exposed.color = COPPER_COLOR;
        exposed.metallic = COPPER_FINISH[0];
        exposed.roughness = COPPER_FINISH[1];
        assert_eq!(Look::surface(&covered, true), Look::surface(&exposed, true));
        let mut gold = mesh(None, 0.0);
        gold.surface = Surface::Gold;
        assert_eq!(Look::surface(&gold, true), Look::surface(&exposed, true));
        // The board's own coating keeps its look.
        assert_eq!(Look::surface(&covered, false).0, Surface::CoveredCopper);
    }

    /// PV-MAT-4.1, PV-ASM-3.1
    #[test]
    fn a_selected_instance_keeps_the_colours_of_its_materials() {
        let accent = Color32::from_rgb(51, 102, 255);
        let look = |i| Look::new(NET_COLOR, Color32::BLACK, None).with_instance(Some(i), accent);
        let part = mesh(Some(1), 0.0);
        assert_eq!(look(0).instance_tint(&part, false), [0.2, 0.4, 1.0, 0.3]);
        assert_eq!(look(0).instance_tint(&part, true), [0.0; 4]);
        assert_eq!(look(1).instance_tint(&part, false), [0.0; 4]);
    }

    /// PV-V3D-4.5: the board's body and the visible models are drawn as lines, faded with the scene. What is on
    /// and in the board is left out.
    #[test]
    fn a_wireframe_is_of_the_board_and_the_models() {
        let part = mesh(Some(1), 0.0);
        let mut view = Scene3dView::new(Arc::default());
        assert_eq!(view.frame_look().lines(&part, part.color), None);
        view.wireframe = true;
        let lines = view.frame_look().lines(&part, part.color);
        assert!(lines.is_some());
        let mut body = mesh(None, 0.0);
        body.layer = super::super::SceneLayer::Models;
        assert!(view.frame_look().lines(&body, body.color).is_some());
        for (surface, is_drawn) in [
            (Surface::Laminate, true),
            (Surface::FlexLaminate, true),
            (Surface::Mask, false),
            (Surface::Copper, false),
            (Surface::Silkscreen, false),
        ] {
            let mut board = mesh(None, 0.0);
            board.layer = super::super::SceneLayer::Board;
            board.surface = surface;
            assert_eq!(
                view.frame_look().lines(&board, board.color).is_some(),
                is_drawn
            );
            assert_eq!(view.frame_look().leaves_out(&board), !is_drawn);
        }
        // A body put into the scene of a board beside its layers, such as a housing, is on the board's layer.
        let mut housing = mesh(None, 0.0);
        housing.layer = super::super::SceneLayer::Board;
        housing.surface = Surface::Model;
        assert!(view.frame_look().lines(&housing, housing.color).is_some());
        assert!(!view.frame_look().leaves_out(&housing));
        let mut invisible = mesh(Some(1), 0.0);
        invisible.color[3] = 0.0;
        assert_eq!(view.frame_look().lines(&invisible, invisible.color), None);
        view.set_net_overlay(Some(Arc::default()));
        assert!(view.frame_look().lines(&part, part.color) < lines, "faded");
    }

    #[test]
    fn selection_replaces_only_the_chosen_placement_and_restores_on_clear() {
        let one = mesh(Some(1), 1.0);
        let two = mesh(Some(2), 2.0);
        let selected = BTreeSet::from([1]);
        let (purple, emission) = material(&one, &selected, SELECTED);
        assert_eq!(
            purple.map(|c| (c * 255.0).round() as u8),
            [0xa6, 0x4d, 0xff, 0xff]
        );
        assert_eq!(
            emission.map(|c| (c * 255.0).round() as u8),
            [0x30, 0x09, 0x4c]
        );
        assert_eq!(material(&two, &selected, SELECTED), (two.color, [0.0; 3]));
        assert_eq!(
            material(&one, &BTreeSet::new(), SELECTED),
            (one.color, [0.0; 3])
        );
        let board = mesh(None, 0.0);
        assert_eq!(
            material(&board, &selected, SELECTED),
            (board.color, [0.0; 3])
        );
    }

    /// PV-V3D-4.4
    #[test]
    fn a_selection_has_the_colour_of_the_host() {
        let mut view = Scene3dView::new(Arc::default());
        assert_eq!(view.frame_look().selected, SELECTED);
        view.look.selected = Color32::from_rgb(0, 255, 0);
        let part = mesh(Some(1), 0.0);
        let (color, glow) = material(&part, &BTreeSet::from([1]), view.frame_look().selected);
        assert_eq!((color, glow), ([0.0, 1.0, 0.0, 1.0], [0.0, 0.25, 0.0]));
    }
}
