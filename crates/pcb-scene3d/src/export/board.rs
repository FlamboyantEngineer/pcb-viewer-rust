//! A board and its components as parts of an assembly.

use std::collections::{BTreeSet, HashMap};

use ecad_model::board::{Board, ModelFormat, ModelSource};
use ecad_model::layer::{Layer, Side};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};

use super::prism::{Prism, Rgb, Shapes};
use super::{BoardOptions, Copper, GroupId, LeftOut, StepAssembly};
use crate::analysis::{self, AnalysisOptions, HoleRef, Role, Solid};
use crate::drills::is_through;
use crate::loaders::{LoadedModel, MemoryModels, ModelError, read_bytes};
use crate::math::{IDENTITY, Mat4, mul};
use crate::mesh::{Xy, ring_area};
use crate::surface::{Region, bounds, clipped, combine, overlaps};
use crate::{Builder, SceneOptions, build_scene, linear_to_srgb, mat};

/// Areas narrower than this are what rounding leaves between two outlines, millimetres.
const NARROWEST: f64 = 1e-3;

/// A corner sharper than this is cut off, radians.
const SHARPEST_MITER: f64 = 0.03;

/// How far the walls of copper may be from its outline, millimetres. It is the tolerance of a picture, see
/// [`SceneOptions::tolerance`].
const SLACK: f64 = 0.01;

/// Heights that differ by less are one, millimetres.
const SAME_HEIGHT: f64 = 1e-6;

/// The openings of the mask over an outer copper layer.
struct Mask {
    side: Side,
    windows: Vec<(Vec<Vec<Xy>>, [f64; 4])>,
    is_there: bool,
}

/// The bodies of a board without its components.
struct Bodies<'a> {
    b: Builder<'a>,
    shapes: Shapes,
}

fn is_wide(shape: &[Vec<Xy>]) -> bool {
    let area: f64 = shape.iter().map(|ring| ring_area(ring)).sum();
    let around: f64 = (shape.iter())
        .flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)))
        .map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]))
        .sum();
    area > around * NARROWEST / 2.0
}

/// An area without its parts that have no width. Edges that were meant to lie on each other leave such parts, and a
/// solid is not valid with them.
fn opened(region: &Region) -> Region {
    let by = |offset: f64| OutlineStyle::new(offset).line_join(LineJoin::Miter(SHARPEST_MITER));
    let inner: Region = region.outline(&by(-NARROWEST / 2.0));
    // Grown by more than it shrank and cut with itself, an area keeps all its other corners exactly.
    combine(
        region,
        &inner.outline(&by(NARROWEST * 2.0)),
        OverlayRule::Intersect,
    )
}

impl Bodies<'_> {
    fn color(&self, material: usize) -> Rgb {
        let [r, g, b, _] = self.b.scene.materials[material].color;
        [r, g, b].map(linear_to_srgb)
    }

    /// The colour of a face of the board that has no copper.
    fn face_color(&self, side: Side) -> Rgb {
        let has_mask = self.b.is_present(Layer::SolderMask(side));
        self.color(match side {
            _ if !has_mask => self.substrate(),
            Side::Top => mat::MASK,
            Side::Bottom => mat::BOTTOM_MASK,
        })
    }

    fn substrate(&self) -> usize {
        if self.b.region.is_some_and(|r| r.is_flex) {
            mat::FLEX
        } else {
            mat::LAMINATE
        }
    }

    /// Adds a body for each shape of an area.
    fn add(
        &mut self,
        name: &str,
        region: &Region,
        slack: f64,
        [bottom, top]: [f64; 2],
        colors: [Rgb; 3],
    ) {
        let [top_color, bottom_color, side_color] = colors;
        for rings in opened(region).into_iter().filter(|shape| is_wide(shape)) {
            self.shapes.prism(Prism {
                name: name.to_owned(),
                rings,
                slack,
                bottom,
                top,
                top_color,
                bottom_color,
                side_color,
            });
        }
    }

    /// Copper of an outer layer in two bodies: what the mask covers, in its colour, and what shows.
    fn outer_copper(&mut self, name: &str, copper: &Region, heights: [f64; 2], mask: &Mask) {
        let limits = copper.iter().filter_map(|shape| bounds(shape));
        let limits: Vec<[f64; 4]> = limits.collect();
        let is_near = |b: &[f64; 4]| limits.iter().any(|l| overlaps(l, b));
        let near = mask.windows.iter().filter(|(_, b)| is_near(b));
        let windows: Region = near.map(|(shape, _)| shape.clone()).collect();
        let (shown, covered) = if !mask.is_there {
            (copper.clone(), Region::new())
        } else if windows.is_empty() {
            (Region::new(), copper.clone())
        } else {
            (
                combine(copper, &windows, OverlayRule::Intersect),
                combine(copper, &windows, OverlayRule::Difference),
            )
        };
        let (finish, relief) = match mask.side {
            Side::Top => (mat::FINISH, mat::COVERED_COPPER),
            Side::Bottom => (mat::BOTTOM_FINISH, mat::BOTTOM_COVERED_COPPER),
        };
        let [finish, relief, copper] = [finish, relief, mat::COPPER].map(|m| self.color(m));
        self.add(name, &shown, SLACK, heights, [finish, finish, copper]);
        self.add(name, &covered, SLACK, heights, [relief, relief, relief]);
    }

    /// The board as one body for each of its stacks, and its outer copper on them.
    fn simple(&mut self, has_copper: bool) {
        let whole = self.b.board_area();
        let (bands, _) = self.b.bands(&whole);
        for section in self.b.sections(whole) {
            self.b.enter(&section);
            let bores = self.b.drills(&section.stack);
            // A hole that does not go through, or that is closed again, does not change the shape.
            let holes: Region = (bores.iter())
                .filter(|bore| is_through(bore.span))
                .filter(|bore| !bore.protection.filled && !bore.protection.capped)
                .map(|bore| vec![bore.ring.clone()])
                .collect();
            let body = clipped(section.area.clone(), &section.area, &holes);
            let levels = section.levels;
            let height = |side| {
                if has_copper {
                    levels.laminate(side)
                } else {
                    levels.mask(side)
                }
            };
            let heights = [height(Side::Bottom), height(Side::Top)];
            let colors = [
                self.face_color(Side::Top),
                self.face_color(Side::Bottom),
                self.color(self.substrate()),
            ];
            self.add("Board", &body, 0.0, heights, colors);
            for foil in section.stack.iter().filter(|_| has_copper) {
                let Some(side) = foil.face else { continue };
                let areas = self.b.foil_areas(foil, &bores, &bands, &section.area);
                let Some(areas) = areas else { continue };
                let mask = self.mask(side, areas.windows);
                let (a, b) = (levels.laminate(side), levels.copper(side));
                let name = self.layer_name(foil.layer);
                self.outer_copper(&name, &areas.metal, [a.min(b), a.max(b)], &mask);
            }
        }
    }

    fn mask(&self, side: Side, windows: Region) -> Mask {
        let windows = windows
            .into_iter()
            .filter_map(|shape| Some((bounds(&shape)?, shape)))
            .map(|(limits, shape)| (shape, limits));
        Mask {
            side,
            windows: windows.collect(),
            is_there: self.b.is_present(Layer::SolderMask(side)),
        }
    }

    fn layer_name(&self, layer: Layer) -> String {
        let info = self.b.board.layers.iter().find(|info| info.layer == layer);
        let named = info
            .map(|info| info.name.clone())
            .filter(|name| !name.is_empty());
        named.unwrap_or_else(|| layer.key())
    }

    /// The bodies that the board is made of: every layer of laminate and all copper.
    fn detailed(&mut self, drilled: &BTreeSet<HoleRef>) {
        let options = AnalysisOptions {
            tolerance: TOLERANCE,
            ..AnalysisOptions::default()
        };
        let solids = analysis::solids_with(self.b.board, &options, drilled);
        let whole = self.b.board_area();
        let (bands, _) = self.b.bands(&whole);
        let mut by_region: HashMap<Option<usize>, Vec<Solid>> = HashMap::new();
        for solid in solids {
            by_region.entry(solid.id.region).or_default().push(solid);
        }
        for section in self.b.sections(whole) {
            self.b.enter(&section);
            let bores = self.b.drills(&section.stack);
            let mut masks: HashMap<Layer, Mask> = HashMap::new();
            for foil in &section.stack {
                let Some(side) = foil.face else { continue };
                if let Some(areas) = self.b.foil_areas(foil, &bores, &bands, &section.area) {
                    masks.insert(foil.layer, self.mask(side, areas.windows));
                }
            }
            for solid in by_region.remove(&section.index).unwrap_or_default() {
                self.solid(solid, &masks);
            }
        }
    }

    fn solid(&mut self, solid: Solid, masks: &HashMap<Layer, Mask>) {
        let board = self.b.board;
        let net = solid.net.and_then(|net| board.nets.get(net));
        let net = net.map_or("", |net| net.name.as_str());
        let layer = solid.layer.map(|layer| self.layer_name(layer));
        let what = match solid.role {
            Role::Dielectric => "Laminate".to_owned(),
            Role::Foil => layer.unwrap_or_default(),
            Role::HoleWall { .. } => "Hole".to_owned(),
            Role::Cap => "Cap".to_owned(),
            Role::EdgePlating => "Edge".to_owned(),
            Role::Fill { .. } => "Fill".to_owned(),
        };
        let name = format!("{what} {net}");
        let heights = [solid.bottom, solid.top];
        let mask = solid.layer.and_then(|layer| masks.get(&layer));
        if let (Role::Foil, Some(mask)) = (solid.role, mask) {
            self.outer_copper(name.trim_end(), &vec![solid.rings], heights, mask);
            return;
        }
        let plain = self.color(match solid.role {
            Role::Dielectric => self.substrate(),
            Role::Fill { .. } => mat::VIA_FILL,
            Role::Cap => mat::FINISH,
            Role::Foil | Role::HoleWall { .. } | Role::EdgePlating => mat::COPPER,
        });
        let mut colors = [plain; 3];
        if solid.role == Role::Dielectric {
            let levels = self.b.levels;
            let is_at = |z: f64, side| (z - levels.laminate(side)).abs() < SAME_HEIGHT;
            if is_at(solid.top, Side::Top) {
                colors[0] = self.face_color(Side::Top);
            }
            if is_at(solid.bottom, Side::Bottom) {
                colors[1] = self.face_color(Side::Bottom);
            }
        }
        // Laminate lies against the copper within it, so it follows the same lines. Walls of holes are round.
        let slack = match solid.role {
            Role::Dielectric | Role::Foil | Role::EdgePlating => SLACK,
            Role::HoleWall { .. } | Role::Cap | Role::Fill { .. } => 0.0,
        };
        self.add(name.trim_end(), &vec![solid.rings], slack, heights, colors);
    }
}

/// How far a chord may be from its arc while areas are cut, millimetres. The arcs are found again after.
const TOLERANCE: f64 = 0.001;

/// The bodies of a board without its components.
fn bodies(board: &Board, options: &BoardOptions) -> Shapes {
    let scene = SceneOptions {
        tolerance: TOLERANCE,
        ..SceneOptions::default()
    };
    let drilled = options.holes.chosen(board);
    let mut b = Builder::new(board, &scene, None);
    b.for_analysis = true;
    b.drilled = Some(&drilled);
    let mut out = Bodies {
        b,
        shapes: Shapes::default(),
    };
    match options.copper {
        Copper::None => out.simple(false),
        Copper::Outer => out.simple(true),
        Copper::All => out.detailed(&drilled),
    }
    out.shapes
}

/// Whether a matrix only moves and turns.
pub(super) fn is_rigid(m: &Mat4) -> bool {
    let axes = [0, 4, 8].map(|k| [m[k], m[k + 1], m[k + 2]]);
    let is = |v: f64, wanted: f64| (v - wanted).abs() < 1e-6;
    let is_square = (0..3).all(|i| {
        (i..3).all(|k| {
            is(
                crate::math::dot(axes[i], axes[k]),
                f64::from(u8::from(i == k)),
            )
        })
    });
    let is_mirrored = crate::math::dot(crate::math::cross(axes[0], axes[1]), axes[2]) < 0.0;
    is_square && !is_mirrored && m.iter().all(|v| v.is_finite())
}

impl StepAssembly {
    /// Adds a board as a group of its own: its body with the name `Board`, and its components by their
    /// designators. The origin of the board is that of [`crate::Scene`]. Components that are not populated
    /// and models that are hidden are left out, and so are colours that a model does not have.
    ///
    /// Gives the models that could not be added. The rest of the board is there.
    pub fn board(
        &mut self,
        name: &str,
        place: &Mat4,
        board: &Board,
        options: &BoardOptions,
        files: &MemoryModels,
    ) -> Vec<LeftOut> {
        let group = self.group(None, name, place);
        if !options.is_bare_board_hidden {
            let shapes = bodies(board, options);
            if let Some(part) = self.shapes("Board", &shapes) {
                self.place(Some(group), "Board", part, &IDENTITY);
            }
        }
        self.components(group, board, options, files)
    }

    fn components(
        &mut self,
        group: GroupId,
        board: &Board,
        options: &BoardOptions,
        files: &MemoryModels,
    ) -> Vec<LeftOut> {
        let scene = SceneOptions {
            surface: false,
            placeholders: false,
            ..SceneOptions::default()
        };
        let scene = build_scene(board, &scene);
        let mut left_out = Vec::new();
        for node in &scene.components {
            if options.hidden_components.contains(&node.component) {
                continue;
            }
            let component = &board.components[node.component];
            for model in &node.models {
                let place = mul(&node.transform, &model.transform);
                let added = if let Some(mesh) = &model.generated {
                    let mut mesh = mesh.clone();
                    let material = scene.materials[mesh.material].clone();
                    mesh.material = 0;
                    let body = LoadedModel {
                        meshes: vec![mesh],
                        materials: vec![material],
                    };
                    self.model(&component.footprint, &body, &IDENTITY)
                        .map(|part| self.place(Some(group), &node.designator, part, &place))
                } else {
                    let source = &component.models_of(scene.model_set)[model.model];
                    let own = |bytes: &[u8], format| {
                        self.file(
                            group,
                            &component.footprint,
                            &node.designator,
                            &place,
                            (bytes, format),
                        )
                    };
                    files.try_load_with(source, own)
                };
                if let Err(reason) = added {
                    let source = &component.models_of(scene.model_set)[model.model].source;
                    left_out.push(LeftOut {
                        component: node.designator.clone(),
                        model: match source {
                            ModelSource::Path { path } => path.clone(),
                            ModelSource::Embedded { name, .. } => name.clone(),
                            ModelSource::Extruded { .. } => String::new(),
                        },
                        reason,
                    });
                }
            }
        }
        left_out
    }

    /// Adds a model file to a group. A STEP file that is scaled goes in as flat faces, for a place in an assembly
    /// only moves and turns.
    fn file(
        &mut self,
        group: GroupId,
        part_name: &str,
        name: &str,
        place: &Mat4,
        (bytes, format): (&[u8], ModelFormat),
    ) -> Result<(), ModelError> {
        if is_rigid(place) {
            let part = self.model_file(part_name, bytes, format)?;
            self.place(Some(group), name, part, place);
        } else {
            let part = self.model(part_name, &read_bytes(bytes, format)?, place)?;
            self.place(Some(group), name, part, &IDENTITY);
        }
        Ok(())
    }
}
