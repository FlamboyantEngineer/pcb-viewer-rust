//! The groups of the board statistics against each other (`specs/STATISTICS.md`, PV-STAT-8). The other tests check the
//! values of one group; these check on a few shared boards that no two groups contradict each other.
#![cfg(all(feature = "statistics", feature = "serde"))]

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::num::NonZeroUsize;

use ecad_model::board::{
    Drill, EdgeContour, Graphic, Hole, HoleFill, Net, NetId, Pad, PadKind, PadShape, PlatedEdge,
    StackRegion, Track, Via, ViaMask, ViaProtection, Zone,
};
use ecad_model::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::stackup::{DielectricKind, SurfaceFinish, ViaKind};
use ecad_model::statistics::drilling::HoleRow;
use ecad_model::statistics::mass::{InterconnectKind, MassPart};
use ecad_model::statistics::{
    BoardStatistics, DetailOptions, DetailedStatistics, Distribution, Measurements, Provenance,
    StatisticsOptions, Surface,
};
use ecad_model::{Board, Diagnostic, Owner, jobs};

const TOP: Layer = Layer::TOP_COPPER;
const UPPER: Layer = Layer::Copper(1);
const LOWER: Layer = Layer::Copper(2);
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
const SIDES: [Side; 2] = [Side::Top, Side::Bottom];
const GROUND: Option<NetId> = Some(0);
const SIGNAL: Option<NetId> = Some(1);
const POWER: Option<NetId> = Some(2);

// The boards.

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

fn span(from: Layer, to: Layer) -> LayerSpan {
    LayerSpan { from, to }
}

fn entry(material: StackMaterial, layer: Option<Layer>, thickness: f64) -> StackEntry {
    let mut e = StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    if material != StackMaterial::Copper {
        e.substance = format!("{material:?}");
        e.properties.density_g_cm3 = Some(2.0);
        let heat = ("SpecificHeat".to_owned(), "1 J/g·K".to_owned());
        e.properties.other.insert(heat.0, heat.1);
    }
    e
}

fn foil(layer: Layer, thickness: f64) -> StackEntry {
    entry(StackMaterial::Copper, Some(layer), thickness)
}

fn laminate(kind: DielectricKind, thickness: f64) -> StackEntry {
    StackEntry {
        kind: Some(kind),
        substance: format!("{kind:?}"),
        ..entry(StackMaterial::Dielectric, None, thickness)
    }
}

fn via(
    x: f64,
    y: f64,
    drill: f64,
    layers: LayerSpan,
    net: Option<NetId>,
    protection: ViaProtection,
) -> Via {
    Via {
        span: layers,
        net,
        protection,
        ..Via::new(at(x, y), mm(drill + 0.3), mm(drill))
    }
}

fn hole(x: f64, y: f64, diameter: f64, plated: bool, layers: LayerSpan) -> Hole {
    Hole {
        position: at(x, y),
        drill: Drill {
            diameter: mm(diameter),
            plated,
            ..Drill::default()
        },
        span: Some(layers),
        ..Hole::default()
    }
}

/// A slot of 1 mm by 2.2 mm.
fn slot(rotation: f64) -> Drill {
    Drill {
        diameter: mm(1.0),
        slot_length: Some(mm(2.2)),
        slot_rotation: rotation,
        plated: true,
        ..Drill::default()
    }
}

fn lead(x: f64, y: f64, size: (f64, f64), drill: Drill, net: Option<NetId>) -> Pad {
    Pad {
        kind: PadKind::ThroughHole,
        position: at(x, y),
        shape: PadShape::Rect,
        size: Size::new(mm(size.0), mm(size.1)),
        mask: [true; 2],
        drill: Some(drill),
        net,
        ..Pad::default()
    }
}

fn land(x: f64, y: f64, w: f64, h: f64, layer: Layer, net: Option<NetId>) -> Pad {
    let on = [layer == TOP, layer == BOTTOM];
    Pad {
        position: at(x, y),
        shape: PadShape::Rect,
        size: Size::new(mm(w), mm(h)),
        copper: Some(LayerSpan::on(layer)),
        mask: on,
        paste: on,
        paste_margin: Some(mm(-0.1)),
        net,
        ..Pad::default()
    }
}

fn pour(layer: Layer, area: Contour, net: Option<NetId>) -> Zone {
    Zone {
        net,
        fill: vec![Polygon::simple(area.clone())],
        ..Zone::new(layer, area)
    }
}

fn drawn(layer: Layer, area: Contour) -> Graphic {
    let shape = Shape::Polygon(Polygon::simple(area));
    Graphic {
        filled: true,
        ..Graphic::new(layer, shape, Stroke::default())
    }
}

const FILLED: ViaProtection = ViaProtection {
    filled: true,
    ..OPEN
};
const CAPPED: ViaProtection = ViaProtection {
    capped: true,
    ..OPEN
};
const PLUGGED: ViaProtection = ViaProtection {
    plugged: [true, false],
    ..OPEN
};
const CLOSED: ViaProtection = ViaProtection {
    filled: true,
    capped: true,
    ..OPEN
};
const OPEN: ViaProtection = ViaProtection {
    filled: false,
    capped: false,
    plugged: [false; 2],
    covered: [false; 2],
};

fn stated(owner: Owner) -> HoleRecord {
    HoleRecord {
        plating: Evidence::Stated,
        span: Evidence::Stated,
        basis: DiameterBasis::Finished,
        ..HoleRecord::new(owner)
    }
}

/// A board of 40 mm by 20 mm and 1.56 mm of which everything is known. Every hole at another place has another size.
fn rigid() -> Board {
    let through = LayerSpan::THROUGH;
    let mut b = Board {
        outlines: vec![rect(0.0, 0.0, 40.0, 20.0)],
        cutouts: vec![rect(33.0, 2.0, 4.0, 3.0)],
        stackup: vec![
            entry(
                StackMaterial::Silkscreen,
                Some(Layer::Silkscreen(Side::Top)),
                0.01,
            ),
            entry(
                StackMaterial::SolderMask,
                Some(Layer::SolderMask(Side::Top)),
                0.02,
            ),
            foil(TOP, 0.05),
            laminate(DielectricKind::Prepreg, 0.2),
            foil(UPPER, 0.03),
            laminate(DielectricKind::Core, 1.0),
            foil(LOWER, 0.03),
            laminate(DielectricKind::Prepreg, 0.2),
            foil(BOTTOM, 0.05),
            entry(
                StackMaterial::SolderMask,
                Some(Layer::SolderMask(Side::Bottom)),
                0.02,
            ),
        ],
        layers: [
            Layer::SolderMask(Side::Top),
            Layer::SolderMask(Side::Bottom),
            Layer::Silkscreen(Side::Top),
            Layer::SolderPaste(Side::Top),
            Layer::SolderPaste(Side::Bottom),
        ]
        .map(|layer| LayerInfo::new(layer, layer.key()))
        .to_vec(),
        nets: ["GND", "SIG", "PWR"].map(Net::new).to_vec(),
        ..Board::new(4)
    };
    b.fabrication.thickness = Some(mm(1.6));
    b.plating.hole_wall = Some(mm(0.02));
    b.plating.cap = Some(mm(0.015));
    b.plating.fill = Some(HoleFill::Insulating);
    let finish = SurfaceFinish {
        name: "Immersion tin".to_owned(),
        thickness: Some(mm(0.001)),
        ..SurfaceFinish::default()
    };
    b.finish_layers = [Some(finish.clone()), Some(finish)];
    for figures in &mut b.fabrication.finishes {
        figures.density_g_cm3 = Some(7.3);
    }
    b.vias = vec![
        via(5.0, 5.0, 0.30, through, GROUND, CLOSED),
        via(8.0, 5.0, 0.35, through, GROUND, FILLED),
        via(11.0, 5.0, 0.40, through, GROUND, CAPPED),
        via(14.0, 5.0, 0.45, through, GROUND, PLUGGED),
        // Three on one axis, and one in a pad.
        via(5.0, 10.0, 0.10, span(TOP, UPPER), GROUND, FILLED),
        via(5.0, 10.0, 0.20, span(UPPER, LOWER), GROUND, FILLED),
        via(5.0, 10.0, 0.11, span(LOWER, BOTTOM), GROUND, FILLED),
        via(24.0, 15.0, 0.25, span(TOP, UPPER), SIGNAL, CLOSED),
        // Drilled from the bottom, from the top and from both.
        via(10.0, 15.0, 0.26, through, GROUND, CLOSED),
        via(13.0, 15.0, 0.27, through, GROUND, OPEN),
        via(16.0, 15.0, 0.28, through, GROUND, FILLED),
    ];
    // The same hole as that of a pad.
    b.vias.push(via(20.0, 16.0, 0.85, through, SIGNAL, OPEN));
    b.vias[1].mask = [ViaMask::Open { diameter: mm(0.5) }; 2];
    b.holes = vec![
        hole(10.0, 15.0, 0.50, false, span(LOWER, BOTTOM)),
        hole(13.0, 15.0, 0.51, false, LayerSpan::on(TOP)),
        hole(16.0, 15.0, 0.52, false, LayerSpan::on(TOP)),
        hole(16.0, 15.0, 0.53, false, LayerSpan::on(BOTTOM)),
        // The slot of the second pad from its other end, the first via again, and one hole written down twice.
        Hole {
            position: at(20.0, 10.0),
            drill: slot(270.0),
            span: Some(through),
            ..Hole::default()
        },
        hole(5.0, 5.0, 0.30, true, span(BOTTOM, TOP)),
        hole(36.0, 15.0, 3.0, false, through),
        hole(36.0, 15.0, 3.0, false, span(BOTTOM, TOP)),
        hole(20.0, 4.0, 0.60, true, through),
        // A via by its tent alone.
        hole(3.0, 8.0, 0.62, true, through),
    ];
    let round = Drill {
        diameter: mm(0.8),
        plated: true,
        ..Drill::default()
    };
    let wide = Drill {
        diameter: mm(0.9),
        ..round
    };
    b.pads = vec![
        lead(24.0, 5.0, (1.6, 1.6), round, SIGNAL),
        lead(20.0, 10.0, (2.0, 3.2), slot(90.0), SIGNAL),
        lead(
            20.0,
            16.0,
            (1.5, 1.5),
            Drill {
                diameter: mm(0.85),
                ..round
            },
            SIGNAL,
        ),
        // Two pads of one hole.
        lead(26.5, 2.0, (1.3, 1.3), wide, SIGNAL),
        lead(26.5, 2.0, (1.8, 1.8), wide, SIGNAL),
        land(24.0, 15.0, 2.0, 1.0, TOP, SIGNAL),
        land(27.0, 10.0, 1.0, 1.5, BOTTOM, POWER),
    ];
    // The hole of the first pad is that of the tool.
    b.fabrication.holes = vec![
        HoleRecord {
            basis: DiameterBasis::Drilled,
            ..stated(Owner::Pad(0))
        },
        HoleRecord {
            function: Some(HoleFunction::Microvia),
            ..stated(Owner::Via(4))
        },
    ];
    for i in 0..b.holes.len() {
        let is_drill = i < 4;
        b.fabrication.holes.push(HoleRecord {
            function: is_drill.then_some(HoleFunction::BackDrill),
            tented: (i == 9).then_some([true; 2]),
            ..stated(Owner::Hole(i))
        });
    }
    let line = |from, to| Shape::Line {
        start: from,
        end: to,
    };
    let track = |layer, width, from, to| Track {
        net: SIGNAL,
        ..Track::new(layer, mm(width), line(from, to))
    };
    b.tracks = vec![
        track(TOP, 0.3, at(24.0, 5.0), at(24.0, 15.0)),
        track(BOTTOM, 0.25, at(20.0, 10.0), at(24.0, 5.0)),
    ];
    b.zones = vec![
        pour(UPPER, rect(1.0, 1.0, 17.0, 18.0), GROUND),
        pour(LOWER, rect(1.0, 1.0, 17.0, 18.0), GROUND),
        pour(LOWER, rect(26.0, 6.0, 13.0, 11.0), POWER),
        pour(BOTTOM, rect(26.0, 6.0, 13.0, 11.0), POWER),
    ];
    b.plated_edges = vec![PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some([at(10.0, 0.0), at(16.0, 0.0)]),
        net: GROUND,
        span: LayerSpan::THROUGH,
        thickness: Some(mm(0.03)),
    }];
    b.graphics = vec![
        // Copper of no net under the mask, an opening over bare laminate and over a track, and paste beside the pads.
        drawn(TOP, rect(26.0, 16.0, 2.0, 2.0)),
        drawn(TOP, rect(23.9, 11.0, 1.0, 1.0)),
        drawn(Layer::SolderMask(Side::Top), rect(23.0, 8.0, 2.0, 1.0)),
        drawn(Layer::SolderPaste(Side::Top), rect(28.0, 2.0, 1.0, 1.0)),
        // Ink on the board, over a pad and a hole, over the cut-out and beyond the edge.
        drawn(Layer::Silkscreen(Side::Top), rect(6.0, 17.0, 5.0, 1.0)),
        drawn(Layer::Silkscreen(Side::Top), rect(23.5, 4.5, 3.0, 1.0)),
        drawn(Layer::Silkscreen(Side::Top), rect(32.0, 3.0, 3.0, 1.0)),
        drawn(Layer::Silkscreen(Side::Top), rect(38.0, 18.0, 3.0, 1.0)),
    ];
    b
}

/// The same board with a tail that has the two inner layers only.
fn rigid_flex() -> Board {
    let mut b = rigid();
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(28.0, 0.0, 12.0, 20.0)),
        layers: vec![
            foil(UPPER, 0.03),
            laminate(DielectricKind::Core, 0.1),
            foil(LOWER, 0.03),
        ],
        materials: Vec::new(),
        top: mm(0.08),
        bottom: mm(-0.08),
    });
    // Its caps are on the inner layers.
    b.vias
        .push(via(30.0, 9.0, 0.31, LayerSpan::THROUGH, POWER, CLOSED));
    b.zones.push(pour(UPPER, rect(29.0, 7.0, 2.0, 6.0), POWER));
    b
}

/// The rigid board with two holes of which little is known, and a stack-up that lacks two thicknesses.
fn unknown() -> Board {
    let mut b = rigid();
    b.stackup[3].thickness = 0;
    b.fabrication.assumed_layers = vec![5];
    b.holes
        .push(hole(3.0, 17.0, 0.70, true, LayerSpan::THROUGH));
    b.holes
        .push(hole(30.0, 12.0, 0.75, true, LayerSpan::THROUGH));
    let first = b.holes.len() - 2;
    b.fabrication.holes.extend([
        HoleRecord::new(Owner::Hole(first)),
        HoleRecord {
            plating: Evidence::Inferred,
            function: Some(HoleFunction::Via),
            tented: Some([true, false]),
            ..HoleRecord::new(Owner::Hole(first + 1))
        },
    ]);
    b
}

/// The rigid board as a reader gives it that knows of no outline, no stack-up and no plating.
fn bare() -> Board {
    let mut b = rigid();
    b.outlines.clear();
    b.cutouts.clear();
    b.stackup.clear();
    b.fabrication.thickness = None;
    b.plating = ecad_model::board::Plating::default();
    b
}

/// A board with all that is measured of it.
struct Case {
    name: &'static str,
    board: Board,
    summary: BoardStatistics,
    details: DetailedStatistics,
}

fn options() -> DetailOptions {
    let mut options = DetailOptions::default();
    options.windows_mm = vec![5.0, 10.0];
    options.window_board_percent = 0.0;
    options.typical_materials = true;
    options
}

fn case(name: &'static str, board: Board) -> Case {
    let summary = BoardStatistics::of(&board);
    let details = Measurements::new(&board, &StatisticsOptions::default()).details(&options());
    Case {
        name,
        board,
        summary,
        details,
    }
}

fn cases() -> Vec<Case> {
    vec![
        case("rigid", rigid()),
        case("rigid-flex", rigid_flex()),
        case("unknown", unknown()),
        case("bare", bare()),
    ]
}

impl Case {
    /// The corners of areas are rounded to a nanometre or less.
    #[track_caller]
    fn same(&self, what: &str, a: impl Into<Option<f64>>, b: impl Into<Option<f64>>) {
        let (a, b) = (a.into(), b.into());
        let is_same = match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() <= 1e-5_f64.max(b.abs() * 1e-5),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        assert!(is_same, "{}: {what}: {a:?} is not {b:?}", self.name);
    }

    #[track_caller]
    fn count(&self, what: &str, a: usize, b: usize) {
        assert_eq!(a, b, "{}: {what}", self.name);
    }

    /// The rows of the holes themselves, without the back drills.
    fn hole_rows(&self) -> impl Iterator<Item = &HoleRow> {
        let rows = self.details.drilling.rows.iter();
        rows.filter(|r| r.function != Some(HoleFunction::BackDrill))
    }

    fn mass_area(&self, part: MassPart, layer: Layer) -> Option<f64> {
        let rows = self.details.mass.layers.iter();
        let rows = rows.filter(|l| l.part == part && l.layer == Some(layer));
        rows.map(|l| l.area_mm2).sum()
    }
}

fn covered(surface: Option<Surface>) -> Option<f64> {
    surface.map(|s| s.covered_mm2)
}

fn whole(surface: Option<Surface>) -> Option<f64> {
    surface.and_then(|s| Some(s.covered_mm2 + s.uncovered_mm2?))
}

fn count_of(notes: &[Diagnostic], code: &str) -> usize {
    let code = format!("model.statistics.{code}");
    let notes = notes.iter().filter(|n| n.code == code);
    notes.map(|n| n.count.map_or(1, |c| c as usize)).sum()
}

fn total(spread: Option<&Distribution>) -> (usize, f64) {
    spread.map_or((0, 0.0), |d| (d.count, d.mean * d.count as f64))
}

// The relations.

/// PV-STAT-8.1: the area of a layer is the same in every group, and copper, bare board and open holes are the board.
#[test]
fn the_areas_of_copper_layers_agree() {
    for c in cases() {
        let d = &c.details;
        for (i, layer) in c.summary.copper.iter().enumerate() {
            let what = format!("{:?}", layer.layer);
            let (surface, copper) = (layer.surface, &d.copper.layers[i]);
            c.same(&what, copper.copper_mm2, covered(surface));
            let percent = copper.copper_percent;
            let share = whole(surface).map(|all| surface.unwrap().covered_mm2 / all * 100.0);
            c.same(&what, percent, share);
            c.same(&what, copper.free_percent, percent.map(|p| 100.0 - p));
            c.same(&what, d.density.layers[i].coverage_percent, percent);
            // The copper of all nets and that of none.
            let nets = d.networks.nets.iter().flat_map(|n| &n.layers);
            let nets = nets.filter(|l| l.layer == layer.layer).map(|l| l.area_mm2);
            let nets: f64 = nets.sum();
            let own = covered(surface).unwrap();
            assert!(nets <= own + 1e-3, "{}: {what}: {nets} of {own}", c.name);
        }
        let all = c
            .summary
            .copper
            .iter()
            .map(|l| covered(l.surface).unwrap())
            .sum::<f64>();
        let nets = d.networks.nets.iter().map(|n| n.copper_mm2).sum::<f64>();
        c.same(
            "copper of all nets and of none",
            nets + d.networks.anonymous_copper_mm2,
            all,
        );
        for net in &d.networks.nets {
            let layers = net.layers.iter().map(|l| l.area_mm2).sum::<f64>();
            c.same(&net.name, layers, net.copper_mm2);
        }
        let caps = d.protection.cap_mm2.unwrap_or(0.0);
        let mass: Vec<Option<f64>> = c
            .summary
            .copper
            .iter()
            .map(|l| c.mass_area(MassPart::Copper, l.layer))
            .collect();
        let mass: f64 = mass.into_iter().map(Option::unwrap).sum();
        c.same(
            "layers of the mass",
            mass + if c.name == "bare" { 0.0 } else { caps },
            all,
        );
    }
}

/// The board inside one window, for the weight of the window in a mean, and its area on each copper layer before drilling.
fn cropped(board: &Board, x: f64, y: f64, side: f64) -> (BoardStatistics, Vec<f64>) {
    let mut part = board.clone();
    part.outlines = vec![rect(x, y, side, side)];
    let artwork = StatisticsOptions {
        subtract_holes: false,
        ..StatisticsOptions::default()
    };
    let before = BoardStatistics::with(&part, &artwork).copper;
    let before = before.iter().map(|l| whole(l.surface).unwrap_or(0.0));
    (BoardStatistics::of(&part), before.collect())
}

/// PV-STAT-8.2: windows that do not overlap have together what the layer has, when each counts by the board in it.
#[test]
fn windows_add_up_to_the_whole() {
    for c in cases().iter().filter(|c| c.board.outlines.len() == 1) {
        for (w, side) in [5.0, 10.0].into_iter().enumerate() {
            let columns = (40.0 / side) as usize;
            let rows = (20.0 / side) as usize;
            let parts: Vec<_> = (0..columns * rows)
                .map(|i| {
                    cropped(
                        &c.board,
                        (i % columns) as f64 * side,
                        (i / columns) as f64 * side,
                        side,
                    )
                })
                .collect();
            for (i, layer) in c.details.density.layers.iter().enumerate() {
                let what = format!("{side} mm, {:?}", layer.layer);
                let window = &layer.windows[w];
                let values = &window.coverage_percent_map.values;
                c.count(&what, values.len(), parts.len());
                let (mut copper, mut boundary) = (0.0, 0.0);
                for ((value, length), part) in values
                    .iter()
                    .zip(&window.boundary_mm_per_mm2_map.values)
                    .zip(&parts)
                {
                    let surface = part.0.copper[i].surface;
                    let weight = whole(surface).unwrap_or(0.0);
                    copper += value.unwrap_or(0.0) / 100.0 * weight;
                    boundary += length.unwrap_or(0.0) * weight;
                    if value.is_some() {
                        c.same(&what, value.unwrap() / 100.0 * weight, covered(surface));
                    }
                }
                c.same(&what, copper, covered(c.summary.copper[i].surface));
                c.same(&what, boundary, c.details.copper.layers[i].boundary_mm);
            }
            for side_of in SIDES {
                let mask = c.details.mask.sides[side_of as usize].as_ref().unwrap();
                // The board that has the outer copper, with its holes.
                let outer = if side_of == Side::Top { 0 } else { 3 };
                for (windows, whole) in [
                    (&mask.opening_windows[w], mask.opening_area_mm2),
                    (
                        &mask.exposed_copper_windows[w],
                        mask.exposed_copper_mm2.unwrap(),
                    ),
                ] {
                    let shares = windows.percent.iter().zip(&parts);
                    let sum = shares.map(|(p, b)| p.unwrap_or(0.0) / 100.0 * b.1[outer]);
                    c.same(
                        &format!("windows of the mask {side} {side_of:?} {whole}"),
                        sum.sum::<f64>(),
                        whole,
                    );
                }
            }
        }
        for pair in &c.details.density.opposing {
            let of = |layer| {
                let mut layers = c.details.copper.layers.iter();
                layers
                    .find(|l| l.layer == layer)
                    .unwrap()
                    .copper_percent
                    .unwrap()
            };
            c.same(
                "opposing layers",
                pair.difference_points,
                of(pair.upper) - of(pair.lower),
            );
        }
    }
}

/// PV-STAT-8.3: copper and laminate, bare and under mask, with the open holes are one side of the board. Mask, nets,
/// finish and mass have the same exposed copper.
#[test]
fn a_side_is_mask_exposed_copper_and_open_holes() {
    for c in cases() {
        let (s, d) = (&c.summary, &c.details);
        for side in SIDES {
            let i = side as usize;
            let outer = if side == Side::Top { TOP } else { BOTTOM };
            let mask = d.mask.sides[i].as_ref().unwrap();
            c.same(
                "exposed copper",
                mask.exposed_copper_mm2,
                covered(s.exposed_copper[i]),
            );
            let copper = s.copper.iter().find(|l| l.layer == outer).unwrap().surface;
            let both = mask
                .exposed_copper_mm2
                .zip(mask.mask_over_copper_mm2)
                .map(|(a, b)| a + b);
            c.same("outer copper", both, covered(copper));
            let nets = d.networks.nets.iter().map(|n| n.exposed_copper_mm2[i]);
            // The copper of no net is under the mask.
            c.same(
                "exposed copper of nets",
                nets.sum::<Option<f64>>(),
                mask.exposed_copper_mm2,
            );
            c.same(
                "finish",
                c.mass_area(MassPart::SurfaceFinish, outer),
                mask.exposed_copper_mm2,
            );
            c.same(
                "face",
                whole(s.exposed_copper[i]),
                d.paste.sides[i]
                    .as_ref()
                    .and_then(|p| Some(p.covered_mm2 + p.uncovered_mm2?)),
            );
            if s.board_mm2.is_none() {
                assert_eq!((s.solder_mask[i], mask.mask_over_holes_mm2), (None, None));
                continue;
            }
            let over = [
                mask.mask_over_copper_mm2,
                mask.mask_over_substrate_mm2,
                mask.mask_over_holes_mm2,
            ];
            let over = over.into_iter().sum::<Option<f64>>();
            c.same("mask", covered(s.solder_mask[i]), over);
            c.same(
                "mask of the mass",
                c.mass_area(MassPart::SolderMask, Layer::SolderMask(side)),
                over,
            );
            let bare = mask.exposed_copper_mm2.unwrap() + mask.exposed_substrate_mm2.unwrap();
            let face = bare + over.unwrap();
            c.same("face", whole(s.exposed_copper[i]), face);
            let drilled = whole(copper).unwrap() + mask.mask_over_holes_mm2.unwrap();
            c.same("drilled board", drilled, face);
            if c.name == "rigid" {
                // The mask does not span the leads, the via in an opening and the unplated holes. A slot has a middle part.
                let drills = [[0.51, 0.52], [0.50, 0.53]][i];
                let open = [0.8, 0.9, 1.0, 0.85, 0.35, 3.0].into_iter().chain(drills);
                let open = open.map(|d: f64| d * d * PI / 4.0).sum::<f64>() + 1.2;
                // The round ends of the slot have chords.
                let holes = s.board_mm2.unwrap() - face;
                assert!((holes - open).abs() < 3e-3, "{holes} is not {open}");
            }
            c.same(
                "ink",
                c.mass_area(MassPart::Silkscreen, Layer::Silkscreen(side))
                    .filter(|_| side == Side::Top),
                covered(s.silkscreen[i]),
            );
        }
    }
}

/// PV-STAT-8.3: the apertures of the paste are on pads or beside them, and paste within an opening lies on exposed copper.
#[test]
fn paste_is_on_pads_or_beside_them() {
    for c in cases() {
        for side in SIDES {
            let paste = c.details.paste.sides[side as usize].as_ref().unwrap();
            let pads = paste.pads.as_ref().unwrap();
            let (count, area) = total(paste.aperture_areas_mm2.as_ref());
            c.count("apertures", count, paste.aperture_count);
            let on_pads = pads.pads.iter().map(|p| p.aperture_mm2).sum::<f64>();
            let overlap = pads.pads.iter().map(|p| p.overlap_mm2).sum::<f64>();
            c.same("apertures", on_pads + pads.outside_pads_mm2, area);
            c.same("paste on copper", overlap + pads.outside_pads_mm2, area);
            // No aperture leaves the board and none lies on an open hole.
            c.same("paste on the face", paste.covered_mm2, area);
            let exposed = covered(c.summary.exposed_copper[side as usize]).unwrap();
            assert!(
                overlap <= exposed + 1e-3,
                "{}: {overlap} of {exposed}",
                c.name
            );
            let list = c.details.pads.sides[side as usize].as_ref().unwrap();
            // The leads in holes are pads too and get no paste.
            let leads = c.board.pads.iter().filter(|p| p.drill.is_some());
            c.count("pads", list.pads, pads.surface_pads + leads.count());
            assert!(list.exposed_mm2.unwrap() <= exposed + 1e-3, "{}", c.name);
        }
    }
}

/// PV-STAT-8.3: the ink as drawn is on the board, over its cut-outs or beyond it, and the finished ink is what no open
/// hole takes.
#[test]
fn ink_is_on_the_board_or_off_it() {
    for c in cases().iter().filter(|c| c.summary.board_mm2.is_some()) {
        let ink = c.details.legend.sides[0].as_ref().unwrap();
        let area = |o: &Option<ecad_model::statistics::legend::LegendOverlap>| {
            o.as_ref().unwrap().area_mm2
        };
        let on_tail = if c.board.stack_regions.is_empty() {
            0.0
        } else {
            3.0
        };
        let on_board = ink.drawn_mm2 - area(&ink.on_cutouts) - area(&ink.beyond_board) - on_tail;
        // The only hole under ink is open. A part of it lies on the tail, which has no outer layer.
        c.same(
            "ink",
            covered(c.summary.silkscreen[0]),
            on_board - ink.on_holes.area_mm2,
        );
        assert!(area(&ink.on_exposed_copper) <= area(&ink.on_openings));
        let taken = area(&ink.on_openings).max(ink.on_holes.area_mm2);
        c.same("clear ink", ink.clear_mm2, on_board - taken);
    }
}

/// PV-STAT-8.4: every group has the same holes, each once, whatever number of objects describe it.
#[test]
fn every_group_counts_the_same_holes() {
    for c in cases() {
        let (s, d) = (&c.summary, &c.details);
        let list = &d.drilling;
        let holes = list.round + list.slots;
        // The drill list names every object of the board once.
        c.count(
            "drill list",
            s.drills.iter().map(|r| r.count).sum(),
            holes + list.back_drills,
        );
        let named = s
            .drills
            .iter()
            .flat_map(|r| r.holes.iter().chain(&r.others));
        let pads = c.board.pads.iter().filter(|p| p.drill.is_some()).count();
        let objects = pads + c.board.vias.len() + c.board.holes.len();
        c.count("objects", named.clone().count(), objects);
        c.count("objects", named.collect::<BTreeSet<_>>().len(), objects);
        let shared = list
            .shared_holes
            .iter()
            .map(|h| h.owners.len() - 1)
            .sum::<usize>();
        c.count("shared holes", objects - shared, holes + list.back_drills);

        c.count(
            "rows",
            list.rows.iter().map(|r| r.count).sum(),
            holes + list.back_drills,
        );
        c.count(
            "classes",
            list.classes.iter().map(|r| r.round + r.slots).sum(),
            holes + list.back_drills,
        );
        c.count(
            "plating",
            list.plated + list.unplated + list.unknown_plating,
            holes,
        );
        let bases = &list.bases;
        c.count(
            "bases",
            bases.finished + bases.drilled + bases.unspecified,
            holes,
        );
        for (what, reach, all) in [
            ("reach", &list.reach, holes),
            (
                "reach of vias",
                &list.via_reach,
                d.protection.protection.vias,
            ),
        ] {
            c.count(
                what,
                reach.through + reach.blind + reach.buried + reach.unknown,
                all,
            );
        }
        for boundary in [&list.finished_clearances, &list.drilled_clearances] {
            c.count("boundaries", boundary.holes + boundary.unknown, holes);
        }
        c.count(
            "finished size",
            list.finished_clearances.unknown,
            list.unknown_finished,
        );
        c.count(
            "drilled size",
            list.drilled_clearances.unknown,
            list.unknown_drilled,
        );
        c.count("back drilled", list.back_drilled.holes.len(), 3);
        let drills = list
            .back_drilled
            .holes
            .iter()
            .flat_map(|h| h.drills.iter().flatten());
        let drills: BTreeSet<_> = drills.chain(&list.back_drilled.unmatched).collect();
        c.count("back drills", drills.len(), list.back_drills);
    }
}

/// PV-STAT-8.4: the spans of vias are the same in drilling, spans, protection and mass.
#[test]
fn every_group_has_the_same_spans() {
    for c in cases() {
        let d = &c.details;
        let (reach, spans) = (&d.drilling.via_reach, &d.spans);
        c.count("vias", spans.vias, d.protection.protection.vias);
        c.count(
            "vias",
            spans.spans.iter().map(|r| r.vias).sum::<usize>() + spans.indeterminate_span,
            spans.vias,
        );
        c.count("unknown spans", spans.indeterminate_span, reach.unknown);
        let of = |kind| {
            spans
                .spans
                .iter()
                .filter(move |r| r.kind == kind)
                .map(|r| r.vias)
                .sum()
        };
        c.count("through", of(ViaKind::Through), reach.through);
        c.count("blind", of(ViaKind::Blind), reach.blind);
        c.count("buried", of(ViaKind::Buried), reach.buried);
        let micro = spans.spans.iter().map(|r| r.microvias).sum::<usize>();
        c.count("microvias", micro, reach.microvias);
        let protection: Vec<_> = d
            .protection
            .by_span
            .iter()
            .map(|r| (r.span, r.protection.vias))
            .collect();
        let mut matrix: Vec<_> = spans.spans.iter().map(|r| (Some(r.span), r.vias)).collect();
        if spans.indeterminate_span > 0 {
            matrix.push((None, spans.indeterminate_span));
        }
        assert_eq!(protection, matrix, "{}", c.name);
        // The same matrix from the classes of the drilling, where the use tells the vias.
        for (span, vias) in &matrix {
            let classes = d.drilling.classes.iter().filter(|k| k.span == *span);
            let uses = [Some(HoleFunction::Via), Some(HoleFunction::Microvia)];
            let found: usize = classes
                .filter(|k| uses.contains(&k.function))
                .map(|k| k.round + k.slots)
                .sum();
            // One via is known by its tent alone, and the hole of another is that of a lead.
            let others = if *span == Some(LayerSpan::THROUGH) {
                2
            } else {
                0
            };
            c.count("classes", found + others, *vias);
        }
        c.count(
            "unidentified",
            d.protection.unidentified_holes,
            spans.unidentified_holes,
        );
        // The mass knows the vias by the same kinds.
        let of = |kinds: &[InterconnectKind]| {
            let rows = d
                .mass
                .interconnects
                .iter()
                .filter(|r| kinds.contains(&r.kind));
            rows.map(|r| r.count).sum::<usize>()
        };
        // Without a stack-up the mass has no copper in holes.
        if c.board.stackup.is_empty() {
            continue;
        }
        c.count(
            "microvias",
            of(&[InterconnectKind::Microvia]),
            reach.microvias,
        );
        let walls = [
            InterconnectKind::ThroughVia,
            InterconnectKind::BlindVia,
            InterconnectKind::BuriedVia,
            InterconnectKind::Microvia,
        ];
        // That hole of a lead and a via has the wall of a lead.
        c.count("walls of vias", of(&walls) + 1, spans.vias);
        let all = [
            &walls[..],
            &[InterconnectKind::ComponentHole, InterconnectKind::OtherHole],
        ]
        .concat();
        c.count(
            "walls",
            of(&all),
            d.drilling.plated + d.drilling.unknown_plating,
        );
        c.count(
            "caps",
            of(&[InterconnectKind::Cap]),
            d.protection.protection.capped,
        );
    }
}

/// PV-STAT-8.4: each copper layer has a ring for each hole that passes it, and the nets have the plated ones.
#[test]
fn rings_and_nets_have_the_holes_of_the_drill_list() {
    for c in cases() {
        let d = &c.details;
        for layer in &d.rings.layers {
            let rows = d.rings.holes.iter().filter(|h| h.layer == layer.layer);
            c.count("rings", rows.clone().count(), layer.holes);
            c.count(
                "lands",
                layer.identified + layer.no_land + layer.indeterminate,
                layer.holes,
            );
            for boundary in [&layer.finished, &layer.drilled] {
                c.count("boundaries", boundary.holes + boundary.unknown, layer.holes);
            }
            if c.name == "rigid-flex" {
                continue;
            }
            // Here each hole passes the layers of its span. The mode of a span that is unknown is the usual one.
            let drills = c
                .summary
                .drills
                .iter()
                .filter(|r| r.span.contains(layer.layer));
            let passing: usize = drills.map(|r| r.count).sum();
            let drills = &d.drilling.rows;
            let drills = drills
                .iter()
                .filter(|r| r.function == Some(HoleFunction::BackDrill));
            let drills = drills.filter(|r| r.span.is_some_and(|s| s.contains(layer.layer)));
            let taken: usize = drills.map(|r| r.count).sum();
            let known = layer.holes + layer.back_drilled;
            c.count("passing", known + layer.unknown_span, passing - taken);
            c.count("taken", layer.back_drilled, taken);
        }
        let nets = &d.networks.nets;
        let plated = nets.iter().map(|n| n.plated_holes).sum::<usize>();
        // One plated hole is in no copper.
        c.count("plated holes of nets", plated + 1, d.drilling.plated);
        // A hole that may be a via leaves the vias of its net unknown.
        let vias = nets.iter().map(|n| n.vias).sum::<Option<usize>>();
        let known = (d.spans.unidentified_holes < 2).then(|| d.spans.vias - 1);
        assert_eq!(vias, known, "{}", c.name);
    }
}

/// PV-STAT-8.5: the rows of holes have together what the distributions and the sums have, and the depths are those of
/// the stack-up.
#[test]
fn rows_add_up_to_distributions_and_sums() {
    for c in cases() {
        let list = &c.details.drilling;
        let holes = list.round + list.slots;
        let (known, _) = total(list.depth_mm.as_ref());
        c.count("depths", known + list.unknown_depth, holes);
        let add = |value: fn(&HoleRow) -> Option<f64>, round: Option<bool>| {
            let rows = c
                .hole_rows()
                .filter(|r| round.is_none_or(|q| r.slot_length.is_none() == q));
            let rows = rows.filter_map(|r| Some((r.count, value(r)?)));
            rows.fold((0, 0.0), |all, (n, v)| (all.0 + n, all.1 + v * n as f64))
        };
        for (what, spread, value, round) in [
            (
                "depth",
                &list.depth_mm,
                (|r| r.depth_mm) as fn(&HoleRow) -> Option<f64>,
                None,
            ),
            (
                "ratio",
                &list.depth_to_finished_diameter,
                |r| r.depth_to_finished_diameter,
                None,
            ),
            (
                "nominal ratio",
                &list.depth_to_nominal_diameter,
                |r| r.depth_to_nominal_diameter,
                None,
            ),
            (
                "finished",
                &list.finished_diameter_mm,
                |r| r.finished_diameter_mm,
                Some(true),
            ),
            (
                "slot",
                &list.finished_slot_width_mm,
                |r| r.finished_diameter_mm,
                Some(false),
            ),
            (
                "slot length",
                &list.finished_slot_length_mm,
                |r| r.finished_slot_length_mm,
                Some(false),
            ),
            (
                "nominal",
                &list.nominal_diameter_mm,
                |r| Some(r.diameter as f64 / 1e6),
                Some(true),
            ),
        ] {
            let (rows, all) = (add(value, round), total(spread.as_ref()));
            c.count(what, rows.0, all.0);
            c.same(what, rows.1, all.1);
        }
        for r in c.hole_rows() {
            let ratio = |width: Option<f64>| Some(r.depth_mm? / width?);
            c.same(
                "ratio of a row",
                r.depth_to_finished_diameter,
                ratio(r.finished_diameter_mm),
            );
            c.same(
                "ratio of a row",
                r.depth_to_nominal_diameter,
                ratio(Some(r.diameter as f64 / 1e6)),
            );
        }
        c.same(
            "deepest",
            list.deepest_ratio.as_ref().map(|l| l.value),
            list.depth_to_nominal_diameter.as_ref().map(|d| d.max),
        );
        c.same(
            "narrowest",
            list.smallest_hole_mm.as_ref().map(|l| l.value),
            list.nominal_diameter_mm.as_ref().map(|d| d.min),
        );
    }
}

/// PV-STAT-8.5: the room and the walls are those of the rows, with each back drilled hole as it is after back drilling. The
/// inner copper in which the stacked vias meet is in the depth of two of them, and its room counts once.
#[test]
fn back_drills_change_room_and_walls_once() {
    for c in cases() {
        let list = &c.details.drilling;
        let after = &list.back_drilled;
        let sizes: Vec<i64> = after
            .holes
            .iter()
            .map(|h| {
                let Some(Owner::Via(i)) = h.hole else {
                    panic!("a via")
                };
                c.board.vias[i].drill
            })
            .collect();
        let rest = |r: &&HoleRow| !sizes.contains(&r.diameter);
        let sum = |values: Vec<Option<f64>>| {
            let known: Vec<f64> = values.into_iter().flatten().collect();
            (!known.is_empty()).then(|| known.iter().sum::<f64>())
        };
        let mut room: Vec<_> = c.hole_rows().filter(rest).map(|r| r.void_mm3).collect();
        room.push(after.void_mm3);
        // The middle via is the widest, so the room in common is that of the other two in 0.03 mm of copper. Room of unknown
        // depth is in no sum, so nothing is in common with it.
        let middle = c.hole_rows().find(|r| r.diameter == mm(0.20));
        let is_middle_known = middle.is_some_and(|r| r.void_mm3.is_some());
        let outer = |r: &&HoleRow| [mm(0.10), mm(0.11)].contains(&r.diameter);
        let in_copper = |r: &HoleRow| {
            r.void_mm3.filter(|_| is_middle_known)?;
            Some(r.finished_diameter_mm?.powi(2) * PI / 4.0 * 0.03)
        };
        let shared: f64 = c.hole_rows().filter(outer).filter_map(in_copper).sum();
        let once = sum(room).map(|all| all - shared);
        c.same("room", list.void_mm3, once);
        if c.name == "rigid" {
            c.same(
                "room in common",
                shared,
                (0.10_f64.powi(2) + 0.11_f64.powi(2)) * PI / 4.0 * 0.03,
            );
        }
        for (plated, all, part) in [
            (true, list.plated_wall_mm2, after.plated_wall_mm2),
            (false, list.unplated_wall_mm2, after.enlarged_wall_mm2),
        ] {
            let rows = c
                .hole_rows()
                .filter(rest)
                .filter(|r| r.plated == Some(plated));
            let mut walls: Vec<_> = rows.map(|r| r.wall_mm2).collect();
            walls.push(part);
            c.same("walls", all, sum(walls));
        }
        for (total, parts) in [
            (
                after.void_mm3,
                after.holes.iter().map(|h| h.void_mm3).collect(),
            ),
            (
                after.barrel_mm,
                after.holes.iter().map(|h| h.barrel_mm).collect(),
            ),
            (
                after.plated_wall_mm2,
                after.holes.iter().map(|h| h.plated_wall_mm2).collect(),
            ),
            (
                after.enlarged_wall_mm2,
                after
                    .holes
                    .iter()
                    .map(|h| h.enlarged_wall_mm2)
                    .collect::<Vec<_>>(),
            ),
        ] {
            c.same("back drilled", total, sum(parts));
        }
        for h in &after.holes {
            let parts = [h.enlarged_depth_mm[0], h.barrel_mm, h.enlarged_depth_mm[1]];
            // What the drills and the barrel take is the depth of the hole.
            let depth = parts.into_iter().sum::<Option<f64>>();
            if depth.is_some() {
                let row = c.hole_rows().find(|r| r.span == h.span).unwrap();
                c.same("depth", depth, row.depth_mm);
            }
        }
    }
}

/// PV-STAT-8.6: caps, fill and what stays open are the room of the closed holes, in protection, in mass and on the nets.
#[test]
fn caps_fill_and_residual_void_are_the_room() {
    for c in cases() {
        let (p, m) = (&c.details.protection, &c.details.mass);
        let rows: Vec<f64> = p.fills.iter().filter_map(|r| r.volume_mm3).collect();
        let sum = (!rows.is_empty()).then(|| rows.iter().sum::<f64>());
        c.same("fills", p.fill_mm3, sum);
        c.count(
            "fills",
            p.fills.iter().map(|r| r.vias).sum(),
            p.protection.filled,
        );
        for r in &p.fills {
            if r.unknown == 0 {
                let parts = r.volume_mm3.zip(r.cap_mm3).map(|(a, b)| a + b);
                c.same("row of fills", parts, r.capacity_mm3);
            }
        }
        let fill = m.materials.iter().find(|r| r.part == MassPart::HoleFill);
        c.same(
            "fill of the mass",
            fill.map(|f| f.known_volume_mm3).filter(|v| *v > 0.0),
            p.fill_mm3,
        );
        let caps = m
            .interconnects
            .iter()
            .find(|r| r.kind == InterconnectKind::Cap);
        c.same(
            "caps of the mass",
            caps.and_then(|r| r.volume_mm3),
            p.cap_mm3,
        );
        // Where a depth is unknown the caps are known without the room that they are in.
        if c.details.drilling.unknown_depth == 0 && c.board.plating.cap.is_some() {
            // The plug is the only one whose room is unknown.
            c.count("open room", p.unknown_residual, 1);
            let plugged = c.hole_rows().find(|r| r.diameter == mm(0.45)).unwrap();
            let parts = p.fill_mm3.unwrap() + p.cap_mm3.unwrap() + p.residual_void_mm3.unwrap();
            c.same("room", p.capacity_mm3, plugged.void_mm3.map(|v| v + parts));
        }
        // The copper in the holes of all nets and of the one without a net.
        let nets = c
            .details
            .networks
            .nets
            .iter()
            .map(|n| n.hole_copper_mm3)
            .sum::<Option<f64>>();
        let holes = m
            .interconnects
            .iter()
            .filter(|r| !matches!(r.kind, InterconnectKind::OtherHole | InterconnectKind::Edge));
        c.same(
            "copper in holes",
            nets,
            holes
                .map(|r| r.volume_mm3)
                .sum::<Option<f64>>()
                .filter(|_| !c.board.stackup.is_empty()),
        );
    }
}

/// PV-STAT-8.7: layers, materials and totals have the same volumes and masses.
#[test]
fn masses_add_up_by_layer_and_by_material() {
    for c in cases() {
        let m = &c.details.mass;
        let layers = m.layers.iter().filter_map(|l| l.mass_g).sum::<f64>();
        let in_holes = m.interconnects.iter().filter_map(|r| r.mass_g).sum::<f64>();
        let known = m.finished.known.as_ref().map_or(0.0, |k| k.mass_g);
        // The finish on walls and edges is in no layer.
        let walls = m.plated_finish.as_ref();
        let on_walls = walls
            .and_then(|t| t.known.as_ref())
            .map_or(0.0, |k| k.mass_g);
        c.same("mass", layers + in_holes + on_walls, known);
        let volumes = m.layers.iter().filter_map(|l| l.volume_mm3).sum::<f64>();
        let plated = m
            .interconnects
            .iter()
            .filter_map(|r| r.volume_mm3)
            .sum::<f64>();
        let fill = m.materials.iter().filter(|r| r.part == MassPart::HoleFill);
        let fill = fill.map(|r| r.known_volume_mm3).sum::<f64>();
        c.same(
            "volume",
            volumes + plated + fill + walls.map_or(0.0, |t| t.known_volume_mm3),
            m.finished.known_volume_mm3,
        );
        let materials = m.materials.iter().map(|r| r.known_volume_mm3).sum::<f64>();
        c.same("materials", materials, m.finished.known_volume_mm3);
        // The coatings beyond the subtotal.
        let more = [&m.legend, &m.surface_finish, &m.plated_finish]
            .into_iter()
            .flatten();
        let more: Vec<_> = more.collect();
        let own = m.known.as_ref().map_or(0.0, |k| k.mass_g);
        let coats = more
            .iter()
            .filter_map(|t| t.known.as_ref())
            .map(|k| k.mass_g)
            .sum::<f64>();
        c.same("coatings", own + coats, known);
        let coats = more.iter().map(|t| t.known_volume_mm3).sum::<f64>();
        c.same(
            "coatings",
            m.known_volume_mm3 + coats,
            m.finished.known_volume_mm3,
        );
        // Copper.
        let foils = m.layers.iter().filter(|l| l.part == MassPart::Copper);
        c.same(
            "foils",
            foils.map(|l| l.volume_mm3).sum::<Option<f64>>(),
            m.copper.layers_mm3,
        );
        c.same(
            "copper in holes",
            m.interconnects
                .iter()
                .map(|r| r.volume_mm3)
                .sum::<Option<f64>>()
                .filter(|_| !c.board.stackup.is_empty()),
            m.copper.interconnects_mm3,
        );
        let both = m
            .copper
            .layers_mm3
            .zip(m.copper.interconnects_mm3)
            .map(|(a, b)| a + b);
        c.same("copper", both, m.copper.volume_mm3);
        let row = m.materials.iter().find(|r| r.part == MassPart::Copper);
        c.same("copper", row.and_then(|r| r.mass_g), m.copper.mass_g);
        let nets = c
            .details
            .networks
            .nets
            .iter()
            .map(|n| n.layer_copper_mm3)
            .sum::<Option<f64>>();
        if let Some(nets) = nets {
            // All copper of no net is on top.
            let top = c.board.stackup.iter().find(|e| e.layer == Some(TOP));
            let rest =
                c.details.networks.anonymous_copper_mm2 * top.unwrap().thickness as f64 / 1e6;
            c.same("foils of nets", nets + rest, m.copper.layers_mm3);
        }
    }
}

/// PV-STAT-8.7: what is solid and what is open are the board: its area times its thickness, area by area.
#[test]
fn solids_and_room_fill_the_board() {
    // The same board with the sizes of the tools.
    let mut tools = rigid();
    for i in (1..tools.vias.len()).filter(|i| *i != 4) {
        tools.fabrication.holes.push(HoleRecord {
            basis: DiameterBasis::Drilled,
            ..stated(Owner::Via(i))
        });
    }
    for mut board in [rigid(), rigid_flex(), tools] {
        // A plug has no known volume, and nothing lies beside the copper of an outer layer.
        board.vias[3].protection = OPEN;
        for layer in [TOP, UPPER, LOWER, BOTTOM] {
            board
                .zones
                .push(pour(layer, rect(0.0, 0.0, 40.0, 20.0), None));
        }
        let c = case("closed", board);
        let m = &c.details.mass;
        let build = &c.details.construction;
        let tails = build
            .regions
            .iter()
            .map(|r| (r.area_mm2.unwrap(), r.stack.structural_mm.unwrap()));
        let tails: Vec<(f64, f64)> = tails.collect();
        let main = c.summary.board_mm2.unwrap() - tails.iter().map(|t| t.0).sum::<f64>();
        let main = main * build.stack.as_ref().unwrap().structural_mm.unwrap();
        let bulk = main + tails.iter().map(|(area, high)| area * high).sum::<f64>();
        let masks = m.layers.iter().filter(|l| l.part == MassPart::SolderMask);
        let masks = masks.map(|l| l.volume_mm3).sum::<Option<f64>>().unwrap();
        let p = &c.details.protection;
        let open = c.details.drilling.void_mm3.unwrap() - p.fill_mm3.unwrap() - p.cap_mm3.unwrap();
        let solid = m.volume_mm3.unwrap() - masks;
        assert!(
            (solid + open - bulk).abs() < 0.01,
            "{solid} and {open} are not {bulk}"
        );
    }
}

/// PV-STAT-21.3: where the finished size is stated to be that of the tool, the fill is that of the finished size as in the
/// protection, and nothing tells the wall.
#[test]
fn a_finished_size_that_leaves_no_wall_is_taken_as_stated() {
    let mut board = rigid();
    board.fabrication.holes.push(HoleRecord {
        basis: DiameterBasis::Drilled,
        ..stated(Owner::Via(0))
    });
    let c = case("one size", board);
    let m = &c.details.mass;
    let fill = m.materials.iter().find(|r| r.part == MassPart::HoleFill);
    let of_vias = c.details.protection.fill_mm3;
    c.same("fill", fill.map(|f| f.known_volume_mm3), of_vias);
    let walls = m.interconnects.iter();
    let walls = walls.filter(|r| r.kind == InterconnectKind::ThroughVia);
    assert_eq!(walls.map(|r| r.volume_mm3).collect::<Vec<_>>(), [None]);
    assert_eq!(count_of(&m.notes, "hole-wall"), 1);
}

/// PV-STAT-8.8: the thickness and how it is known are the same in the summary, the construction, the holes and the mass.
#[test]
fn the_thickness_is_known_in_the_same_way() {
    for c in cases() {
        let (t, build) = (&c.summary.thickness, &c.details.construction);
        c.same(
            "declared",
            t.declared.map(|v| v as f64 / 1e6),
            build.declared_mm,
        );
        assert_eq!(
            t.declared_provenance, build.declared_provenance,
            "{}",
            c.name
        );
        let known = c.summary.build.layers.iter();
        let is_counted =
            |e: &StackEntry| e.material.structural() || e.material == StackMaterial::SolderMask;
        let known: Vec<_> = known.filter(|l| is_counted(&l.entry)).collect();
        let count = |p: Provenance| known.iter().filter(|l| l.thickness_provenance == p).count();
        c.count(
            "stated layers",
            count(Provenance::Stated),
            build.data.thickness.explicit,
        );
        c.count(
            "assumed layers",
            count(Provenance::Assumed),
            build.data.thickness.assumed,
        );
        c.count(
            "missing layers",
            count(Provenance::Unavailable),
            build.data.thickness.missing,
        );
        let through = c
            .hole_rows()
            .find(|r| r.span == Some(LayerSpan::THROUGH) && r.count == 1);
        let through = through.and_then(|r| r.depth_mm);
        let Some(stack) = &build.stack else {
            assert_eq!((t.stackup, t.partial), (None, None));
            c.same("depth", through, build.declared_mm);
            continue;
        };
        c.count(
            "layers without a thickness",
            t.layers_without_thickness,
            build.data.thickness.assumed + build.data.thickness.missing,
        );
        let masks = c
            .board
            .stackup
            .iter()
            .filter(|e| e.material == StackMaterial::SolderMask);
        let masks = masks.map(|e| e.thickness as f64 / 1e6).sum::<f64>();
        c.same(
            "sum",
            t.stackup.map(|v| v as f64 / 1e6),
            stack.structural_mm.map(|v| v + masks),
        );
        c.same(
            "partial sum",
            t.partial.map(|v| v as f64 / 1e6),
            stack
                .known_structural_mm
                .filter(|_| stack.structural_mm.is_none())
                .map(|v| v + masks),
        );
        c.same("depth", through, stack.structural_mm.or(build.declared_mm));
        let rows = c
            .details
            .mass
            .layers
            .iter()
            .filter(|l| l.stack_region.is_none() && l.part != MassPart::GapFill);
        for row in rows.filter(|l| l.entry.is_some()) {
            let layer = &c.summary.build.layers[row.entry.unwrap()];
            let is_stated = layer.thickness_provenance == Provenance::Stated;
            assert_eq!(
                row.thickness_um.is_some(),
                is_stated,
                "{}: {}",
                c.name,
                row.name
            );
        }
        // The holes to plug are as deep as the same holes of the drilling.
        let plug = c.summary.to_plug.as_ref().unwrap();
        c.count(
            "to plug",
            plug.holes.len(),
            c.details.protection.protection.filled + 1,
        );
        for h in &plug.holes {
            let row = c.hole_rows().find(|r| r.diameter == h.diameter).unwrap();
            let depth = h.depth.filter(|_| h.provenance <= Provenance::Inferred);
            c.same("depth to plug", depth.map(|v| v as f64 / 1e6), row.depth_mm);
        }
        let known = plug.known_volume_mm3.unwrap_or(0.0) + plug.estimated_volume_mm3.unwrap_or(0.0);
        c.same(
            "to plug",
            plug.volume_mm3,
            (plug.unknown_depth == 0).then_some(known),
        );
        let stack = c.details.spans.most_stacked.as_ref().unwrap();
        assert_eq!(stack.range, LayerSpan::THROUGH);
        c.same("stack of vias", stack.height_mm, through);
    }
}

/// PV-STAT-8.8: what is unknown is `None` in one group when it is in another, and each has a note with the number of holes.
#[test]
fn what_is_unknown_has_a_note() {
    for c in cases() {
        let list = &c.details.drilling;
        for (code, count) in [
            ("hole-plating", list.unknown_plating),
            ("hole-depth", list.unknown_depth),
            ("hole-span", list.reach.unknown),
            ("hole-function", list.unknown_function),
            ("finished-size", list.unknown_finished),
            ("drilled-size", list.unknown_drilled),
        ] {
            c.count(code, count_of(&list.notes, code), count);
        }
        let (spans, closed) = (&c.details.spans, &c.details.protection);
        c.count(
            "via-span",
            count_of(&spans.notes, "via-span"),
            spans.indeterminate_span,
        );
        c.count(
            "unidentified",
            count_of(&spans.notes, "unidentified-hole"),
            spans.unidentified_holes,
        );
        c.count(
            "unidentified",
            count_of(&closed.notes, "unidentified-hole"),
            spans.unidentified_holes,
        );
        c.count(
            "unspecified",
            count_of(&closed.notes, "via-protection"),
            closed.protection.unspecified,
        );
        if !c.board.stackup.is_empty() {
            for (code, other) in [("plug-depth", "plug"), ("fill-volume", "fill")] {
                let notes = [(&closed.notes, code), (&c.details.mass.notes, other)];
                let [own, others] = notes.map(|(notes, code)| count_of(notes, code));
                c.count(code, own, others);
            }
        }
        let is_unknown = c
            .details
            .construction
            .stack
            .as_ref()
            .is_none_or(|s| s.structural_mm.is_none());
        assert_eq!(
            count_of(&c.details.density.notes, "moment-thickness") > 0,
            is_unknown && c.summary.board_mm2.is_some(),
            "{}",
            c.name
        );
        assert_eq!(
            count_of(&c.details.networks.notes, "copper-heights") > 0,
            is_unknown,
            "{}",
            c.name
        );
        let no_outline = c.summary.board_mm2.is_none();
        for (what, notes) in [
            ("copper", &c.details.copper.notes),
            ("density", &c.details.density.notes),
            ("drilling", &list.notes),
            ("mask", &c.details.mask.notes),
            ("paste", &c.details.paste.notes),
            ("legend", &c.details.legend.notes),
        ] {
            assert_eq!(
                count_of(notes, "no-outline") > 0,
                no_outline,
                "{}: {what}",
                c.name
            );
        }
    }
}

/// PV-STAT-8.3: where a tail without outer layers begins, the board goes on. That is no edge for openings and ink, ink there
/// is not beyond the board, and the windows of the mask are those of the density.
#[test]
fn the_border_of_a_tail_is_no_edge_of_the_board() {
    let mut b = rigid_flex();
    b.stack_regions[0].polygon = Polygon::simple(rect(0.0, 0.0, 12.0, 20.0));
    b.pads = vec![land(14.0, 10.0, 2.0, 1.0, TOP, SIGNAL)];
    b.vias.clear();
    b.holes.clear();
    b.fabrication.holes.clear();
    b.cutouts.clear();
    b.graphics = vec![
        drawn(Layer::Silkscreen(Side::Top), rect(13.0, 5.0, 1.0, 1.0)),
        drawn(Layer::Silkscreen(Side::Top), rect(3.0, 5.0, 2.0, 1.0)),
    ];
    let mut options = options();
    options.reach_mm = 12.0;
    let details = Measurements::new(&b, &StatisticsOptions::default()).details(&options);
    let mask = details.mask.sides[0].as_ref().unwrap();
    let distance = |l: &Option<ecad_model::statistics::Located>| l.as_ref().unwrap().value;
    assert_eq!(distance(&mask.min_opening_to_profile_um), 9_500.0);
    let ink = details.legend.sides[0].as_ref().unwrap();
    assert_eq!(distance(&ink.min_profile_clearance_um), 5_000.0);
    let off = [&ink.on_cutouts, &ink.beyond_board].map(|o| o.as_ref().unwrap().area_mm2);
    assert_eq!(off, [0.0, 0.0]);
    let density = &details.density.layers[0].windows;
    for (windows, density) in mask.opening_windows.iter().zip(density) {
        let map = &density.coverage_percent_map;
        assert_eq!((windows.origin, windows.columns), (map.origin, map.columns));
    }
}

// The order of the objects.

/// The place of each of `count` objects in an order that is neither that of the board nor its opposite.
fn moved(count: usize, i: usize) -> usize {
    (count * 2 - 1 - i + count / 3) % count
}

fn shuffle<T: Clone>(all: &mut [T]) {
    let old = all.to_vec();
    for (i, one) in old.into_iter().enumerate() {
        let count = all.len();
        all[moved(count, i)] = one;
    }
}

fn shuffled(board: &Board) -> Board {
    let mut b = board.clone();
    shuffle(&mut b.pads);
    shuffle(&mut b.vias);
    shuffle(&mut b.holes);
    shuffle(&mut b.tracks);
    shuffle(&mut b.zones);
    // Nothing here is drawn clear, so the order of the graphics means nothing.
    shuffle(&mut b.graphics);
    shuffle(&mut b.fabrication.holes);
    for record in &mut b.fabrication.holes {
        record.owner = match record.owner {
            Owner::Pad(i) => Owner::Pad(moved(b.pads.len(), i)),
            Owner::Via(i) => Owner::Via(moved(b.vias.len(), i)),
            Owner::Hole(i) => Owner::Hole(moved(b.holes.len(), i)),
            other => other,
        };
    }
    b
}

/// The statistics of a board as JSON.
fn saved(c: &Case) -> serde_json::Value {
    serde_json::json!({ "summary": c.summary, "details": c.details })
}

/// Gives every object its name in `names`, sorts what is listed in the order of the board, and leaves out the places: of two
/// equal values either can be the least.
fn in_order(value: &mut serde_json::Value, names: &BTreeMap<String, String>) {
    use serde_json::Value;
    match value {
        Value::String(text) => {
            if let Some(name) = names.get(text) {
                text.clone_from(name);
            }
        }
        Value::Array(all) => {
            for one in all.iter_mut() {
                in_order(one, names);
            }
            let is_of_board = |one: &Value| {
                let keys = ["hole", "owner", "owners"];
                one.is_string() || keys.iter().any(|k| one.get(k).is_some())
            };
            if all.iter().all(is_of_board) {
                all.sort_by_cached_key(|one| {
                    let keys = ["layer", "hole", "owner", "owners"];
                    (
                        one.as_str().map(str::to_owned),
                        keys.map(|k| one.get(k).map(Value::to_string)),
                    )
                });
            }
        }
        Value::Object(all) => {
            if all.contains_key("from") && all.contains_key("owners") {
                all.retain(|key, _| key == "value");
            }
            all.retain(|key, _| key != "places");
            for one in all.values_mut() {
                in_order(one, names);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Finds where two values differ by more than the rounding of a sum.
fn differences(path: &str, a: &serde_json::Value, b: &serde_json::Value, out: &mut Vec<String>) {
    use serde_json::Value;
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            if (x - y).abs() > 1e-6_f64.max(y.abs() * 1e-9) {
                out.push(format!("{path}: {x} {y}"));
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (x, y)) in x.iter().zip(y).enumerate() {
                differences(&format!("{path}/{i}"), x, y, out);
            }
        }
        (Value::Object(x), Value::Object(y)) if x.keys().eq(y.keys()) => {
            for (key, x) in x {
                differences(&format!("{path}/{key}"), x, &y[key], out);
            }
        }
        _ if a == b => {}
        _ => out.push(format!("{path}: {a} {b}")),
    }
}

/// PV-STAT-8.9: the order of the objects changes nothing but their indices.
#[test]
fn the_order_of_the_board_changes_nothing() {
    for c in cases() {
        let b = &c.board;
        let owners = [
            (b.pads.len(), Owner::Pad as fn(usize) -> Owner),
            (b.vias.len(), Owner::Via),
            (b.holes.len(), Owner::Hole),
            (b.tracks.len(), Owner::Track),
            (b.zones.len(), Owner::Zone),
            (b.graphics.len(), Owner::Graphic),
        ];
        let names = |place: fn(usize, usize) -> usize| {
            let all = owners.iter().flat_map(|&(count, owner)| {
                (0..count).map(move |i| (owner(place(count, i)).to_string(), owner(i).to_string()))
            });
            // Two records of one hole have the same rank, so either gives it its name.
            let one = |(key, name): (String, String)| {
                let name = match name.as_str() {
                    "hole-7" => "hole-6".to_owned(),
                    "pad-4" => "pad-3".to_owned(),
                    _ => name,
                };
                (key, name)
            };
            all.map(one).collect::<BTreeMap<_, _>>()
        };
        let (mut one, mut other) = (saved(&c), saved(&case(c.name, shuffled(b))));
        in_order(&mut one, &names(|_, i| i));
        in_order(&mut other, &names(moved));
        let mut found = Vec::new();
        differences("", &one, &other, &mut found);
        assert!(found.is_empty(), "{}: {found:#?}", c.name);
    }
}

/// PV-STAT-7.13: a bound on the threads changes no figure, no place and no note.
#[test]
fn any_number_of_threads_gives_the_same() {
    for c in cases() {
        let again = || case(c.name, c.board.clone());
        assert_eq!(
            saved(&jobs::with_limit(NonZeroUsize::MIN, again)),
            saved(&c),
            "{}",
            c.name
        );
    }
}

/// PV-STAT-8.9: what is saved is read back, with what is unknown and the notes.
#[test]
fn json_keeps_values_unknowns_and_notes() {
    for c in cases() {
        let summary = serde_json::to_string(&c.summary).unwrap();
        assert_eq!(
            serde_json::from_str::<BoardStatistics>(&summary).unwrap(),
            c.summary
        );
        let details = serde_json::to_string(&c.details).unwrap();
        assert_eq!(
            serde_json::from_str::<DetailedStatistics>(&details).unwrap(),
            c.details
        );
        let board = serde_json::to_string(&c.board).unwrap();
        let read: Board = serde_json::from_str(&board).unwrap();
        assert_eq!(saved(&case(c.name, read)), saved(&c), "{}", c.name);
    }
    let json = saved(&case("unknown", unknown()));
    let details = &json["details"];
    assert!(details["construction"]["stack"]["structural_mm"].is_null());
    assert!(
        details["mass"]["whole"].is_null() && json["summary"]["thickness"]["stackup"].is_null()
    );
    let notes = details["drilling"]["notes"].as_array().unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n["code"] == "model.statistics.hole-plating" && n["count"] == 1)
    );
}
