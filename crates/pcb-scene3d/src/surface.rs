//! Physical surface artwork. Polygon operations happen in board millimetres
//! before triangulation so an aperture removes material even in isolation.

use ecad_model::board::Board;
use ecad_model::geometry::{Color, Point, Shape};
use ecad_model::layer::{Layer, LayerSpan, Side};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::copper::{Foil, has_land};
use crate::drills::Bore;
use crate::mesh::{Mesh, Xy, ring_area};
use crate::{Builder, Material, SceneOptions, mat};

// Distance from the bare substrate face in mm. The base coat is continuous
// wherever there is no aperture, including above a tented via drill.
const PLATING: f64 = 0.024;
const MASK: f64 = 0.030;
const RELIEF: f64 = 0.012;
const PASTE: f64 = 0.048;
const SILK: f64 = 0.054;

/// Gap between a negative plane and a through pad or via on another net, nanometres. The
/// model carries no plane clearance rule; this is Altium's default power-plane clearance
/// (20 mil), the only tool that writes negative planes.
const PLANE_CLEARANCE: i64 = 508_000;

type Region = Vec<Vec<Vec<Xy>>>;

pub(super) fn materials(board: &Board, options: &SceneOptions) -> Vec<Material> {
    let color = |layer: Layer| {
        board
            .stackup
            .iter()
            .find_map(|entry| entry.color.filter(|_| entry.layer == Some(layer)))
    };
    let mask = |side| {
        let c = options
            .mask_color
            .or_else(|| color(Layer::SolderMask(side)))
            .or(board.mask_color)
            .unwrap_or(Color::rgb(0x1f, 0x6b, 0x3a));
        Color { a: 255, ..c }
    };
    let silk = |side| {
        let c = options
            .silk_color
            .or_else(|| color(Layer::Silkscreen(side)))
            .or(board.silkscreen_color)
            .unwrap_or(Color::rgb(0xf4, 0xf4, 0xf0));
        Color { a: 255, ..c }
    };
    let raised = |c: Color| {
        let lift = |v: u8| v.saturating_add((255 - v) / 13);
        Color::rgb(lift(c.r), lift(c.g), lift(c.b))
    };
    let finish = board
        .finish
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let copper = Color::rgb(0xc5, 0x76, 0x40);
    let (name, tint, roughness) = if finish.contains("hasl")
        || finish
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| matches!(word, "tin" | "sn" | "hal" | "snpb"))
        || finish.contains("hot air")
        || finish.contains("silver")
    {
        ("tin", Color::rgb(0xd1, 0xd0, 0xca), 0.38)
    } else if finish.contains("bare copper") || finish.contains("osp") {
        ("copper", copper, 0.35)
    } else {
        // ENIG is the display default for unspecified finishes, including "None".
        ("gold", Color::rgb(0xe6, 0xb7, 0x54), 0.27)
    };
    vec![
        Material::srgb("laminate", options.laminate_color, 0.0, 0.8),
        Material::srgb("mask", mask(Side::Top), 0.0, 0.43),
        Material::srgb("covered_copper", raised(mask(Side::Top)), 0.0, 0.38),
        Material::srgb(name, options.finish_color.unwrap_or(tint), 0.86, roughness),
        Material::srgb("silkscreen", silk(Side::Top), 0.0, 0.72),
        Material::srgb("hole", Color::rgb(0x18, 0x18, 0x18), 0.0, 1.0),
        Material::srgb("body", Color::rgb(0x2a, 0x2a, 0x2e), 0.0, 0.6),
        Material::srgb("solder_paste", Color::rgb(0xa5, 0xa3, 0xa2), 0.55, 0.38),
        Material::srgb("copper", copper, 0.84, 0.36),
        Material::srgb("mask_bottom", mask(Side::Bottom), 0.0, 0.43),
        Material::srgb(
            "covered_copper_bottom",
            raised(mask(Side::Bottom)),
            0.0,
            0.38,
        ),
        Material::srgb("silkscreen_bottom", silk(Side::Bottom), 0.0, 0.72),
        Material::srgb(
            "flex_laminate",
            Color::rgba(0xdb, 0xb9, 0x77, 210),
            0.0,
            0.65,
        ),
    ]
}

// Every exterior has positive winding, every hole negative. Non-zero fill
// merges overlapping pads and traces without cancelling their intersections.
fn wind(region: &mut Region) {
    for shape in region {
        for (index, ring) in shape.iter_mut().enumerate() {
            if (ring_area(ring) < 0.0) == (index == 0) {
                ring.reverse();
            }
        }
    }
}

fn combine(a: &Region, b: &Region, op: OverlayRule) -> Region {
    a.overlay(b, op, FillRule::NonZero)
}

fn clipped(mut shapes: Region, area: &Region, holes: &Region) -> Region {
    if shapes.is_empty() {
        return Region::new();
    }
    wind(&mut shapes);
    let mut result = combine(&shapes, area, OverlayRule::Intersect);
    if !holes.is_empty() {
        result = combine(&result, holes, OverlayRule::Difference);
    }
    result
}

fn face(mesh: &mut Mesh, shapes: &Region, z: f64, up: bool) {
    for rings in shapes {
        mesh.flat(rings, z, up);
    }
}

fn walls(mesh: &mut Mesh, shapes: &Region, a: f64, b: f64) {
    for shape in shapes {
        for (i, ring) in shape.iter().enumerate() {
            mesh.wall(ring, a.min(b), a.max(b), i == 0);
        }
    }
}

impl Builder<'_> {
    /// Compose runs of positive and negative artwork before combining them
    /// with pads. Clear areas are empty even when the substrate is hidden.
    fn artwork(&self, layer: Layer) -> Region {
        self.drawn(layer, true)
    }

    /// The layer's drawn items: graphics in order (clear ones erase what came before),
    /// tracks, texts and, with `zones`, the stored zone fills.
    fn drawn(&self, layer: Layer, zones: bool) -> Region {
        let mut merged = Region::new();
        let mut run = Region::new();
        let mut clear = false;
        let flush = |merged: &mut Region, run: &mut Region, clear| {
            if run.is_empty() {
                return;
            }
            wind(run);
            *merged = if clear {
                combine(merged, run, OverlayRule::Difference)
            } else if merged.is_empty() {
                std::mem::take(run)
            } else {
                combine(merged, run, OverlayRule::Union)
            };
            run.clear();
        };
        for g in self.board.graphics.iter().filter(|g| g.layer == layer) {
            if g.clear != clear {
                flush(&mut merged, &mut run, clear);
                clear = g.clear;
            }
            run.extend(self.shape_polygons(&g.shape, g.filled, g.stroke.width));
        }
        flush(&mut merged, &mut run, clear);
        for zone in self
            .board
            .zones
            .iter()
            .filter(|z| zones && z.layer == layer && !z.keepout)
        {
            merged.extend(zone.fill.iter().map(|p| self.polygon_rings(p)));
        }
        for trace in self.board.tracks.iter().filter(|t| t.layer == layer) {
            merged.extend(self.shape_polygons(&trace.shape, false, trace.width));
        }
        for t in self
            .board
            .texts
            .iter()
            .filter(|t| t.text.visible && t.layer == layer)
        {
            #[cfg(feature = "liberation-fonts")]
            if let Some(ink) = ecad_draw::lettering::ink(t) {
                for polygon in ink {
                    merged.push(
                        polygon
                            .into_iter()
                            .map(|ring| {
                                ring.into_iter()
                                    .map(|[x, y]| {
                                        self.xy(Point::from_mm(f64::from(x), f64::from(y)))
                                    })
                                    .collect()
                            })
                            .collect(),
                    );
                }
                continue;
            }
            let mut prim = ecad_draw::board::board_text_prim(t);
            if let ecad_draw::Prim::Text { font, .. } = &mut prim {
                *font = ecad_draw::TextFont::Stroke;
            }
            let Some(stroked) = prim.stroke_text() else {
                continue;
            };
            let to_nm = |p: [f32; 2]| Point::from_mm(f64::from(p[0]), f64::from(p[1]));
            let pen = Point::from_mm(f64::from(stroked.pen), 0.0).x;
            for stroke in stroked.strokes {
                let shape = Shape::Polyline {
                    points: stroke.into_iter().map(to_nm).collect(),
                };
                merged.extend(self.shape_polygons(&shape, false, pen));
            }
        }
        merged
    }

    /// The copper of a negative plane layer (`Board::negative_planes`): the zone outlines on
    /// the layer, or the board area when there are none, minus everything drawn on the layer
    /// and minus an antipad around each through pad or via whose net is not the net of the
    /// plane it crosses.
    fn negative_plane(&self, layer: Layer, area: &Region) -> Region {
        let zones: Vec<_> = self
            .board
            .zones
            .iter()
            .filter(|z| z.layer == layer && !z.keepout)
            .collect();
        let mut plane = if zones.is_empty() {
            area.clone()
        } else {
            let mut outlines: Region = zones.iter().map(|z| vec![self.ring(&z.outline)]).collect();
            wind(&mut outlines);
            combine(&outlines, area, OverlayRule::Intersect)
        };
        let flat: Vec<_> = zones
            .iter()
            .map(|z| z.outline.flatten(self.tol_nm))
            .collect();
        // The plane net at a point: the highest-priority zone outline around it.
        let plane_net = |p: Point| {
            zones
                .iter()
                .zip(&flat)
                .filter(|(_, ring)| ecad_model::outline::point_in_polygon(p, ring))
                .max_by_key(|(z, _)| z.priority)
                .and_then(|(z, _)| z.net)
        };
        let isolated = |net: Option<_>, at: Point| net.is_none() || net != plane_net(at);
        let mut removed = self.drawn(layer, false);
        for pad in &self.board.pads {
            let Some(drill) = pad.drill.filter(|_| pad.copper.contains(layer)) else {
                continue;
            };
            if !isolated(pad.net, pad.position) {
                continue;
            }
            match pad.copper_on(layer) {
                Some(c) => removed.extend(
                    pad.placed_polygons(&c, PLANE_CLEARANCE)
                        .iter()
                        .map(|p| self.polygon_rings(p)),
                ),
                None => {
                    let grown = ecad_model::board::Drill {
                        diameter: drill.diameter.saturating_add(2 * PLANE_CLEARANCE),
                        slot_length: drill
                            .slot_length
                            .map(|l| l.saturating_add(2 * PLANE_CLEARANCE)),
                        ..drill
                    };
                    removed.push(vec![self.ring(&grown.contour(pad.position, pad.rotation))]);
                }
            }
        }
        for via in &self.board.vias {
            if via.span.contains(layer) && isolated(via.net, via.position) {
                let r = (via.diameter.max(via.drill) / 2).saturating_add(PLANE_CLEARANCE);
                let ring = self.ring(&ecad_model::geometry::Contour::circle(via.position, r));
                removed.push(vec![ring]);
            }
        }
        if !removed.is_empty() {
            wind(&mut removed);
            plane = combine(&plane, &removed, OverlayRule::Difference);
        }
        plane
    }

    pub(super) fn surface(&mut self, foil: &Foil, bores: &[Bore<'_>], area: &Region) {
        let layer = foil.layer;
        let Layer::Copper(index) = layer else { return };
        // A continuous internal foil can become either outer surface when the
        // enclosing layers stop. Artwork belongs to the physical face, while
        // foil, edge and plating visibility stay with the original copper ID.
        let side = layer.side().or_else(|| {
            let region = self.region?;
            if foil.z > region.top as f64 / 1e6 {
                Some(Side::Top)
            } else if foil.z < region.bottom as f64 / 1e6 {
                Some(Side::Bottom)
            } else {
                None
            }
        });
        let mut metal = if foil.negative_plane {
            self.negative_plane(layer, area)
        } else {
            self.artwork(layer)
        };
        let mut holes = Region::new();
        let mut windows = Region::new();
        let mut lands = Region::new();
        let mut paste = Region::new();
        for pad in &self.board.pads {
            if foil.negative_plane && pad.copper == LayerSpan::THROUGH {
                continue;
            }
            let placed = |geometry: &ecad_model::board::PadCopper, margin| {
                pad.placed_polygons(geometry, margin)
                    .iter()
                    .map(|p| self.polygon_rings(p))
                    .collect::<Region>()
            };
            if let Some(c) = pad.copper_on(layer)
                && has_land(pad, &c)
            {
                let copper = placed(&c, 0);
                if side.is_some() {
                    lands.extend(copper.iter().cloned());
                }
                metal.extend(copper);
            }
            if let Some(s) = side {
                if pad.mask_open(s) {
                    windows.extend(placed(
                        &pad.surface_geometry(s),
                        pad.mask_margin.unwrap_or(0),
                    ));
                }
                if pad.has_paste(s) {
                    paste.extend(placed(
                        &pad.surface_geometry(s),
                        pad.paste_margin.unwrap_or(0),
                    ));
                }
            }
        }
        for bore in bores.iter().filter(|b| b.span.contains(layer)) {
            holes.push(vec![bore.ring.clone()]);
            if let Some(outer) = bore.via_land() {
                if !foil.negative_plane {
                    metal.push(vec![outer.clone()]);
                }
                if let Some(s) = side
                    && bore.via.is_some_and(|v| !v.tented[s as usize])
                {
                    windows.push(vec![outer]);
                }
            } else if side.is_some() {
                // Drills still open through a pad with a zero or reduced mask aperture.
                windows.push(vec![bore.ring.clone()]);
            }
        }
        // The barrel mesh already lines the drill. Extrude the undrilled
        // artwork boundary so it cannot duplicate a shaft wall.
        let solid = clipped(metal, area, &Region::new());
        let metal = combine(&solid, &holes, OverlayRule::Difference);
        let Some(s) = side else {
            let mut inner = Mesh::new(format!("inner_copper_{index}"), mat::COPPER);
            face(&mut inner, &metal, foil.z, true);
            self.scene.meshes.push(inner);
            return;
        };
        let (base, sign) = self.face_z(s);
        let up = s == Side::Top;
        let (tag, mask_index, relief_index, silk_index) = if up {
            ("top", mat::MASK, mat::COVERED_COPPER, mat::SILK)
        } else {
            (
                "bottom",
                mat::BOTTOM_MASK,
                mat::BOTTOM_COVERED_COPPER,
                mat::BOTTOM_SILK,
            )
        };
        let z = |height| base + sign * height;
        let foil_name = |kind| {
            if layer.side().is_some() {
                format!("{kind}_{tag}")
            } else {
                format!("inner_copper_{index}")
            }
        };
        let mut foil_mesh = Mesh::new(foil_name("copper"), mat::COPPER);
        face(&mut foil_mesh, &metal, foil.z, up);
        let mut edges = Mesh::new(foil_name("copper_edges"), mat::COPPER);
        walls(&mut edges, &solid, base, foil.z);

        // Mask artwork also defines exposed lands on fabrication-only boards.
        let present = |layer| self.region.is_none_or(|r| r.contains_layer(layer));
        if present(Layer::SolderMask(s)) {
            let artwork = self.artwork(Layer::SolderMask(s));
            lands.extend(artwork.iter().cloned());
            windows.extend(artwork);
        }
        wind(&mut windows);
        wind(&mut lands);
        let mask = if present(Layer::SolderMask(s)) {
            combine(area, &windows, OverlayRule::Difference)
        } else {
            Region::new()
        };
        let plated = combine(
            &combine(&lands, &metal, OverlayRule::Intersect),
            &windows,
            OverlayRule::Intersect,
        );
        let covered = combine(&metal, &mask, OverlayRule::Intersect);
        let mut finish = Mesh::new(foil_name("finish"), mat::FINISH);
        face(&mut finish, &plated, z(PLATING), up);
        let mut film = Mesh::new(format!("mask_{tag}"), mask_index);
        face(&mut film, &mask, z(MASK), up);
        let mut relief = Mesh::new(format!("mask_relief_{tag}"), relief_index);
        face(&mut relief, &covered, z(MASK + RELIEF), up);
        walls(&mut relief, &covered, z(MASK), z(MASK + RELIEF));

        let mut stencil = Mesh::new(format!("paste_{tag}"), mat::PASTE);
        if present(Layer::SolderPaste(s)) {
            paste.extend(self.artwork(Layer::SolderPaste(s)));
            face(&mut stencil, &clipped(paste, area, &holes), z(PASTE), up);
        }
        let mut silk = Mesh::new(format!("silkscreen_{tag}"), silk_index);
        if present(Layer::Silkscreen(s)) {
            let ink = self.artwork(Layer::Silkscreen(s));
            let substrate = if present(Layer::SolderMask(s)) {
                &mask
            } else {
                area
            };
            face(
                &mut silk,
                &clipped(ink, substrate, &Region::new()),
                z(SILK),
                up,
            );
        }
        self.scene
            .meshes
            .extend([foil_mesh, edges, finish, film, relief, stencil, silk]);
    }
}
