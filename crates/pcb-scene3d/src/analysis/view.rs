//! Scenes that show the solids, for a 3D view.

use std::collections::BTreeSet;

use ecad_model::board::ValueSource;
use ecad_model::geometry::Color;

use super::{Analysis, Part, Role, Solid, SolidId};
use crate::mesh::Mesh;
use crate::{Material, Scene, SceneLayer};

/// What the colours of [`Analysis::scene`] mean. [`Analysis::scene_with`] takes others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AnalysisView {
    /// What each solid is for ([`Role`]).
    #[default]
    Roles,
    /// Which conductors are joined: one colour for each [`super::Conductor`].
    Conductors,
    /// Where dimensions come from: grey from the board, amber assumed, red where solids of
    /// several nets touch.
    Quality,
}

const DIELECTRIC: Color = Color::rgba(0xd4, 0xbf, 0x8c, 60);
const COPPER: Color = Color::rgb(0xc5, 0x76, 0x40);
const WALL: Color = Color::rgb(0xe6, 0xb7, 0x54);
const CASTELLATION: Color = Color::rgb(0xf2, 0x8c, 0x28);
const CAP: Color = Color::rgb(0xb0, 0xc4, 0xde);
const EDGE: Color = Color::rgb(0x2f, 0xa8, 0x8f);
const FILL: Color = Color::rgb(0x8a, 0x6f, 0xb0);
const GIVEN: Color = Color::rgb(0xa8, 0xad, 0xb4);
const ASSUMED: Color = Color::rgb(0xe0, 0x9a, 0x1f);
const JOINED: Color = Color::rgb(0xd0, 0x2f, 0x3f);

/// How far the faces of dielectrics are drawn inside the solid, millimetres. On the same height as
/// the copper they touch, the two would flicker through each other.
const INSET: f32 = 0.002;

/// The colours of conductors in turn, the largest conductor first.
const CONDUCTORS: [Color; 8] = [
    Color::rgb(0x42, 0x85, 0xc4),
    Color::rgb(0xe0, 0x7b, 0x39),
    Color::rgb(0x3f, 0xa3, 0x6b),
    Color::rgb(0xc4, 0x4e, 0x7d),
    Color::rgb(0x8d, 0x6c, 0xc9),
    Color::rgb(0xc9, 0xb0, 0x37),
    Color::rgb(0x3a, 0xb0, 0xb8),
    Color::rgb(0x9c, 0x6b, 0x4f),
];

fn role_color(role: Role) -> Color {
    match role {
        Role::Dielectric => DIELECTRIC,
        Role::Foil => COPPER,
        Role::HoleWall {
            is_castellated: false,
        } => WALL,
        Role::HoleWall {
            is_castellated: true,
        } => CASTELLATION,
        Role::Cap => CAP,
        Role::EdgePlating => EDGE,
        Role::Fill { .. } => FILL,
    }
}

pub(super) fn layer_of(part: Part) -> SceneLayer {
    match part {
        Part::Dielectric { .. } => SceneLayer::Board,
        Part::Resin { layer } | Part::Foil { layer, .. } => {
            SceneLayer::of(layer).unwrap_or_default()
        }
        Part::HoleWall { .. }
        | Part::Cap { .. }
        | Part::Fill { .. }
        | Part::Plug { .. }
        | Part::Edge { .. } => SceneLayer::Vias,
    }
}

impl Analysis {
    /// The solids as a scene in the colours of a view, see [`Self::scene_with`].
    pub fn scene(&self, view: AnalysisView) -> Scene {
        let mut by_size: Vec<usize> = (0..self.conductors.len()).collect();
        by_size.sort_by_key(|&i| std::cmp::Reverse(self.conductors[i].solids.len()));
        let mut color_of = vec![None; self.solids.len()];
        let mut joined: BTreeSet<usize> = BTreeSet::new();
        for (place, &i) in by_size.iter().enumerate() {
            let conductor = &self.conductors[i];
            for &solid in &conductor.solids {
                color_of[solid] = Some(CONDUCTORS[place % CONDUCTORS.len()]);
            }
            if conductor.nets.len() > 1 {
                joined.extend(&conductor.solids);
            }
        }
        self.scene_with(|i, solid| match view {
            _ if solid.role == Role::Dielectric && view != AnalysisView::Quality => DIELECTRIC,
            AnalysisView::Roles => role_color(solid.role),
            AnalysisView::Conductors => color_of[i].unwrap_or(FILL),
            AnalysisView::Quality => {
                let color = if joined.contains(&i) {
                    JOINED
                } else if solid.thickness_source == ValueSource::File {
                    GIVEN
                } else {
                    ASSUMED
                };
                let a = if solid.role == Role::Dielectric {
                    DIELECTRIC.a
                } else {
                    255
                };
                Color { a, ..color }
            }
        })
    }

    /// The solids as a scene in colours of the caller, who is given each solid and its index: by temperature, by
    /// material, by whatever was computed for them. Solids of one colour share a material.
    ///
    /// There is one mesh for each solid, in the order of [`Analysis::solids`] and named by its id. A foil, and
    /// the resin between its copper, is on the [`SceneLayer`] of its copper layer; walls, caps, fills and plated
    /// edges are on [`SceneLayer::Vias`]. The coordinates are those of [`crate::build_scene`] for the same board, so
    /// the two can be shown over each other. The faces of dielectrics are drawn 2 µm inside the solid,
    /// which keeps them apart from the copper on them: measure [`Solid::mesh`] instead. There are no components.
    pub fn scene_with(&self, color: impl Fn(usize, &Solid) -> Color) -> Scene {
        let mut colors: Vec<Color> = Vec::new();
        let mut meshes = Vec::with_capacity(self.solids.len());
        for (i, solid) in self.solids.iter().enumerate() {
            let color = color(i, solid);
            let material = colors.iter().position(|c| *c == color).unwrap_or_else(|| {
                colors.push(color);
                colors.len() - 1
            });
            let mut mesh = solid.mesh(material);
            if solid.role == Role::Dielectric {
                let middle = f64::midpoint(solid.bottom, solid.top) as f32;
                for [_, _, z] in &mut mesh.positions {
                    *z += if *z > middle { -INSET } else { INSET };
                }
            }
            meshes.push(mesh);
        }
        self.scene_of(colors, meshes)
    }

    /// One solid as a scene, coloured by its role, for showing it over [`Analysis::scene`]. It does
    /// not make the other solids.
    pub fn solid_scene(&self, id: SolidId) -> Option<Scene> {
        let solid = self.solid(id)?;
        Some(self.scene_of(vec![role_color(solid.role)], vec![solid.mesh(0)]))
    }

    fn scene_of(&self, colors: Vec<Color>, meshes: Vec<Mesh>) -> Scene {
        let material = |c: Color| Material::srgb(&format!("analysis_{}", c.hex()), c, 0.0, 0.6);
        Scene {
            origin: self.origin,
            thickness: self.thickness,
            materials: colors.into_iter().map(material).collect(),
            meshes,
            ..Scene::default()
        }
    }
}
