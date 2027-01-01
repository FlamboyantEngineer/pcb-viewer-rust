//! Questions that several groups ask have one answer in all of them (`specs/STATISTICS.md`, PV-STAT-8).
use ecad_model::board::{Drill, EdgeContour, Graphic, Hole, Net, PadKind, PlatedEdge, Track, Via};
use ecad_model::fabrication::{Evidence, HoleFunction, HoleRecord, LandFunction, LandRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Stroke, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackMaterial};
use ecad_model::statistics::mass::InterconnectKind;
use ecad_model::statistics::pads::PadMounting;
use ecad_model::statistics::{DetailOptions, DetailedStatistics, Measurements, StatisticsOptions};
use ecad_model::{Board, Owner};

use crate::common::{BOTTOM, MASK, TOP, area, at, codes, dot, entry, land, near, rect, round_hole};

const PASTE: Layer = Layer::SolderPaste(Side::Top);

/// A board of 40 mm by 20 mm with the nets A and B, a solder mask and paste on top.
fn board(copper: u8) -> Board {
    let layers = [MASK, PASTE].map(|l| LayerInfo::new(l, l.key()));
    Board {
        outlines: vec![rect(0.0, 0.0, 40.0, 20.0)],
        nets: ["A", "B"].map(Net::new).to_vec(),
        layers: layers.to_vec(),
        ..Board::new(copper)
    }
}

fn details(board: &Board) -> DetailedStatistics {
    DetailedStatistics::of(board)
}

fn track(layer: Layer, width: f64, from: Point, to: Point, net: usize) -> Track {
    let line = Shape::Line {
        start: from,
        end: to,
    };
    Track {
        net: Some(net),
        ..Track::new(layer, mm(width), line)
    }
}

fn stroke(shape: Shape, width: f64) -> Graphic {
    let pen = Stroke {
        width: mm(width),
        ..Stroke::default()
    };
    Graphic {
        net: Some(0),
        ..Graphic::new(TOP, shape, pen)
    }
}

/// A foil on each copper layer of a board with 0.2 mm of laminate between them.
fn stack(board: &mut Board) {
    let copper = board.copper_layers();
    let layers = copper.into_iter().flat_map(|layer| {
        let core = entry(StackMaterial::Dielectric, None, 0.2);
        [core, entry(StackMaterial::Copper, Some(layer), 0.035)]
    });
    board.stackup = layers.skip(1).collect();
}

/// PV-STAT-13.1, 16.1, 20.1, 21.3, 22.4: a plated hole without a stated use that ends inside the board is a via in every
/// group, and an unplated one in none.
#[test]
fn a_hole_that_ends_inside_the_board_is_a_via() {
    let mut b = board(4);
    stack(&mut b);
    b.plating.hole_wall = Some(mm(0.02));
    let inner = Layer::Copper(1);
    b.tracks
        .push(track(TOP, 0.3, at(5.0, 5.0), at(9.0, 5.0), 0));
    b.tracks
        .push(track(inner, 0.3, at(5.0, 5.0), at(5.0, 9.0), 0));
    let ends = LayerSpan {
        from: TOP,
        to: inner,
    };
    let drilled = |plated| Hole {
        span: Some(ends),
        ..round_hole(5.0, 5.0, 0.2, plated)
    };
    b.holes.push(drilled(true));
    let found = |b: &Board| {
        let s = details(b);
        let blind = s.mass.interconnects.iter();
        let blind = blind.filter(|i| i.kind == InterconnectKind::BlindVia);
        [
            s.drilling.via_reach.blind,
            s.spans.vias,
            s.protection.protection.vias,
            s.networks.nets[0].vias.expect("known vias"),
            blind.map(|i| i.count).sum(),
        ]
    };
    assert_eq!(found(&b), [1; 5]);
    let s = details(&b);
    assert_eq!(
        (s.spans.unidentified_holes, s.protection.unidentified_holes),
        (0, 0)
    );
    b.holes[0] = drilled(false);
    assert_eq!(found(&b), [0; 5]);
}

/// PV-STAT-13.2, 23.2, 23.3: what the record of a hole shows of its plating counts for its land too.
#[test]
fn the_land_of_a_back_drill_is_unplated() {
    let mut b = board(2);
    b.graphics.push(dot(TOP, 5.0, 5.0, 2.0));
    b.fabrication.lands = vec![LandRecord::new(Owner::Graphic(0))];
    b.holes.push(round_hole(5.0, 5.0, 1.0, true));
    b.fabrication.holes.push(HoleRecord {
        function: Some(HoleFunction::BackDrill),
        ..HoleRecord::new(Owner::Hole(0))
    });
    let s = details(&b);
    let side = s.pads.sides[0].as_ref().expect("known lands");
    assert_eq!((side.pads, side.unidentified_lands), (1, 0));
    assert_eq!(side.mountings[0].mounting, PadMounting::NonPlated);
}

/// PV-STAT-3.3, 13.9: slots whose lengths differ by rounding are one row with the middle length, in the drill list and in
/// the rows.
#[test]
fn rows_of_slots_are_the_same_in_both_lists() {
    let mut b = board(2);
    for (x, length) in [(3.0, 2_030_920), (8.0, 2_029_428), (13.0, 2_030_000)] {
        b.holes.push(Hole {
            position: at(x, 5.0),
            drill: Drill {
                diameter: mm(1.0),
                slot_length: Some(length),
                ..Drill::default()
            },
            ..Hole::default()
        });
    }
    let drills = ecad_model::statistics::BoardStatistics::of(&b).drills;
    let list: Vec<_> = drills.iter().map(|d| (d.slot_length, d.count)).collect();
    let rows = details(&b).drilling.rows;
    let rows: Vec<_> = rows.iter().map(|r| (r.slot_length, r.count)).collect();
    assert_eq!(list, [(Some(2_030_000), 3)]);
    assert_eq!(rows, list);
}

/// The pads on top by the pad figures, the mask, the paste and the nets, and the lands that are neither pad nor via.
fn pads(b: &Board) -> ([usize; 4], usize) {
    let s = details(b);
    let side = s.pads.sides[0].as_ref().expect("known lands");
    let mask = s.mask.sides[0].as_ref().and_then(|m| m.pads);
    let mask = mask.expect("known lands");
    let paste = s.paste.sides[0].as_ref().and_then(|p| p.pads.clone());
    let nets = s.networks.nets.iter().filter_map(|n| n.pads);
    (
        [
            side.pads,
            mask.copper_defined + mask.mask_defined + mask.mixed + mask.unclassified,
            paste.expect("known lands").pads.len(),
            nets.sum(),
        ],
        side.unidentified_lands,
    )
}

/// PV-STAT-17.7, 22.4, 23.3, 24.4: a recorded land without a function is what its hole tells, in every group. Around a hole
/// of unknown use it is in no figure of the pads.
#[test]
fn a_land_is_a_pad_in_every_group_or_in_none() {
    let mut b = board(2);
    b.graphics.push(Graphic {
        net: Some(0),
        ..dot(TOP, 5.0, 5.0, 2.0)
    });
    b.graphics.push(dot(MASK, 5.0, 5.0, 2.2));
    b.graphics.push(dot(PASTE, 5.0, 5.0, 1.8));
    b.fabrication.lands = vec![LandRecord::new(Owner::Graphic(0))];
    // Without a hole it is a pad.
    assert_eq!(pads(&b), ([1; 4], 0));
    b.holes.push(round_hole(5.0, 5.0, 0.3, true));
    assert_eq!(pads(&b), ([0; 4], 1));
    let stated = |function| HoleRecord {
        function: Some(function),
        plating: Evidence::Stated,
        span: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    };
    b.fabrication.holes = vec![stated(HoleFunction::Via)];
    assert_eq!(pads(&b), ([0; 4], 0));
    b.fabrication.holes = vec![stated(HoleFunction::Component)];
    assert_eq!(pads(&b), ([1; 4], 0));
}

/// PV-STAT-15.2, 23.3, 24.4: a land that is drawn as a ring around its hole finds it, as a full one does.
#[test]
fn a_land_drawn_as_a_ring_has_its_hole_in_every_group() {
    let mut b = board(2);
    let ring = Polygon {
        outline: Contour::circle(at(5.0, 5.0), mm(0.8)),
        holes: vec![Contour::circle(at(5.0, 5.0), mm(0.25))],
    };
    b.graphics.push(Graphic {
        net: Some(0),
        shape: Shape::Polygon(ring),
        ..dot(TOP, 5.0, 5.0, 1.6)
    });
    b.graphics.push(dot(MASK, 5.0, 5.0, 1.8));
    b.graphics.push(dot(PASTE, 15.0, 5.0, 1.0));
    b.fabrication.lands = vec![LandRecord::new(Owner::Graphic(0))];
    b.holes.push(round_hole(5.0, 5.0, 0.9, true));
    assert_eq!(pads(&b), ([0; 4], 1));
    let paste = details(&b).paste.sides[0]
        .as_ref()
        .and_then(|p| p.pads.clone());
    assert_eq!(
        paste.map(|p| (p.surface_pads, p.without_paste)),
        Some((0, 0))
    );
}

/// PV-STAT-23.3: a file can draw the land of a hole twice. Neither is then without a hole.
#[test]
fn a_land_that_is_drawn_twice_has_the_hole_twice() {
    let mut b = board(2);
    let land = dot(TOP, 5.0, 5.0, 2.0);
    let on_net = |g: &Graphic| Graphic {
        net: Some(0),
        ..g.clone()
    };
    b.graphics = vec![on_net(&land), on_net(&land)];
    b.graphics.push(dot(MASK, 5.0, 5.0, 2.2));
    b.graphics.push(dot(PASTE, 5.0, 5.0, 1.8));
    b.fabrication.lands = vec![
        LandRecord::new(Owner::Graphic(0)),
        LandRecord::new(Owner::Graphic(1)),
    ];
    b.holes = vec![round_hole(5.0, 5.0, 0.3, true)];
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::Via),
        plating: Evidence::Stated,
        span: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    assert_eq!(pads(&b), ([0; 4], 0));
}

/// PV-STAT-16.5, 23.3: a via in a land that can be a pad or that of a via is not known to be in a pad.
#[test]
fn a_via_in_an_unidentified_land_is_undetermined() {
    let mut b = board(2);
    b.graphics.push(dot(TOP, 5.0, 5.0, 0.6));
    b.graphics.push(area(TOP, rect(4.0, 4.0, 4.0, 2.0)));
    b.fabrication.lands = vec![
        LandRecord {
            function: Some(LandFunction::Via),
            ..LandRecord::new(Owner::Graphic(0))
        },
        LandRecord::new(Owner::Graphic(1)),
    ];
    b.holes = vec![
        round_hole(5.0, 5.0, 0.3, true),
        round_hole(7.0, 5.0, 0.3, true),
    ];
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::Via),
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let in_pad = details(&b).protection.in_pad;
    assert_eq!((in_pad.protection.vias, in_pad.undetermined), (0, 1));
    // Without that hole nothing speaks against a pad.
    b.holes.pop();
    let in_pad = details(&b).protection.in_pad;
    assert_eq!((in_pad.protection.vias, in_pad.undetermined), (1, 0));
}

/// PV-STAT-14.8, 22.1: copper that a plated edge or a plated hole joins is one conductor, so nothing between its pieces is a
/// clearance of nets.
#[test]
fn joined_copper_has_no_clearance_to_itself() {
    let mut b = board(2);
    b.tracks
        .push(track(TOP, 1.0, at(5.0, 4.0), at(40.0, 4.0), 0));
    b.tracks
        .push(track(TOP, 1.0, at(5.0, 7.0), at(40.0, 7.0), 1));
    let clearance = |b: &Board| {
        let s = details(b);
        let of_nets = s.conductors.limits.net_clearance_um;
        (of_nets.map(|l| l.value), s.networks.named.networks)
    };
    assert_eq!(clearance(&b), (Some(2_000.0), 2));
    let mut joined = b.clone();
    joined.plated_edges.push(PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some([at(40.0, 2.0), at(40.0, 9.0)]),
        net: None,
        span: LayerSpan::THROUGH,
        thickness: None,
    });
    assert_eq!(clearance(&joined), (None, 1));
    // The same through two holes and copper below.
    b.vias = [4.0, 7.0]
        .map(|y| Via::new(at(10.0, y), mm(0.8), mm(0.4)))
        .to_vec();
    b.tracks
        .push(track(BOTTOM, 0.4, at(10.0, 4.0), at(10.0, 7.0), 0));
    assert_eq!(clearance(&b), (None, 1));
}

/// PV-STAT-11.6, 11.8, 22.6, 22.7: lines that paint an area are no conductors of a net either, and a circle drawn with a pen
/// is one.
#[test]
fn the_conductors_of_the_nets_are_those_of_the_copper() {
    let mut b = board(2);
    let line = |y: f64| Shape::Line {
        start: at(5.0, y),
        end: at(15.0, y),
    };
    for i in 0..5 {
        b.graphics
            .push(stroke(line(5.0 + f64::from(i) * 0.08), 0.1));
    }
    b.graphics.push(stroke(line(10.0), 0.3));
    let ring = Shape::Circle {
        center: at(25.0, 10.0),
        radius: mm(2.0),
    };
    b.graphics.push(stroke(ring, 0.5));
    let s = details(&b);
    let net = &s.networks.nets[0];
    let length = s.copper.layers[0].conductor_length_mm;
    near(
        net.routed_length_mm,
        10.0 + 4.0 * std::f64::consts::PI,
        1e-6,
    );
    near(length, net.routed_length_mm, 1e-9);
    let narrowest = net.min_conductor_width_um.as_ref().map(|l| l.value);
    assert_eq!(narrowest, Some(300.0));
    let nominal = s.conductors.limits.nominal_um.map(|l| l.value);
    assert_eq!(nominal, narrowest);
    assert!(codes(&s.networks.notes).contains(&("model.statistics.drawn-lines", Some(2))));
}

/// PV-STAT-20.5, 22.1: a via joins every piece of copper that touches its wall, whichever is nearest.
#[test]
fn a_chain_goes_on_from_any_copper_at_the_wall() {
    let [first, second] = [Layer::Copper(1), Layer::Copper(2)];
    let via = |x: f64, from, to| Via {
        span: LayerSpan { from, to },
        net: Some(0),
        // Without a land on the layer between, only the tracks end at the wall.
        ..Via::new(at(x, 5.0), mm(0.1), mm(0.2))
    };
    let mut b = board(4);
    b.vias = vec![
        via(20.0, TOP, first),
        via(17.0, first, second),
        via(23.0, first, second),
    ];
    for x in [17.0, 23.0] {
        b.tracks
            .push(track(first, 0.1, at(20.0, 5.0), at(x, 5.0), 0));
    }
    let mut options = DetailOptions::default();
    options.stagger_reach_mm = 5.0;
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    assert_eq!(measured.copper(&options).layers[1].regions, Some(2));
    // Only one via goes on from the first. The other one could.
    let s = measured.spans(&options);
    assert_eq!((s.chains.len(), s.indeterminate_chain), (1, 1));
}

/// PV-STAT-7.14: one distance has one value in all groups, to 0.1 µm.
#[test]
fn a_distance_has_the_same_value_in_every_group() {
    let mut b = board(2);
    for (net, x) in [(0, 5.0), (1, 6.200_04)] {
        let mut pad = land(x, 5.0, 1.0, 1.0, TOP);
        pad.net = Some(net);
        pad.kind = PadKind::Smd;
        pad.mask = [true, false];
        b.pads.push(pad);
    }
    b.holes = vec![
        round_hole(5.0, 15.0, 1.0, false),
        round_hole(6.200_04, 15.0, 1.0, false),
    ];
    let s = details(&b);
    let limits = &s.conductors.limits;
    let mask = s.mask.sides[0].as_ref().expect("a mask");
    let pads = s.pads.sides[0].as_ref().expect("pads");
    let found = [
        &limits.net_clearance_um,
        &limits.piece_gap_um,
        &s.networks.nets[0].min_clearance_um,
        &mask.web_widths.narrowest_um,
        &pads.any.least_spacing_um,
        &s.drilling.wall_clearance_um,
    ];
    let found = found.map(|l| l.as_ref().map(|l| l.value));
    assert_eq!(found, [Some(200.0); 6]);
}

/// The volume of the copper on a plated edge, and whether the mass, the networks and the copper say that it has no place.
fn edge(b: &Board, part: [Point; 2]) -> (Option<f64>, [bool; 3]) {
    let mut b = b.clone();
    b.plated_edges.push(PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some(part),
        net: None,
        span: LayerSpan::THROUGH,
        thickness: Some(mm(0.05)),
    });
    let s = details(&b);
    let row = &s.mass.interconnects[0];
    assert_eq!(row.kind, InterconnectKind::Edge);
    let has = |notes: &[ecad_model::Diagnostic], code: &str| {
        let code = format!("model.statistics.{code}");
        notes.iter().any(|n| n.code == code)
    };
    let said = [
        has(&s.mass.notes, "edge-plating"),
        has(&s.networks.notes, "plated-edge"),
        has(&s.copper.notes, "plated-edge"),
    ];
    (row.volume_mm3, said)
}

/// PV-STAT-21.3, 22.1: a plated edge needs one place on its contour, as in the 3D scene. One without is reported and joins
/// nothing.
#[test]
fn a_plated_edge_without_a_place_is_reported() {
    let mut b = board(2);
    // A slit of 5 µm from the top edge down to the middle.
    let corners = [
        (0.0, 0.0),
        (40.0, 0.0),
        (40.0, 20.0),
        (20.005, 20.0),
        (20.005, 10.0),
        (20.0, 10.0),
        (20.0, 20.0),
        (0.0, 20.0),
    ];
    b.outlines = vec![Contour::from_points(&corners.map(|(x, y)| at(x, y)))];
    stack(&mut b);
    // An end is up to 10 µm and the error of the chords away.
    let (volume, said) = edge(&b, [at(40.0105, 2.0), at(40.0, 8.0)]);
    near(volume, 6.0 * 0.05 * 0.27, 2e-3);
    assert_eq!(said, [false; 3]);
    // The slit passes this end twice, the next part has no length and the last one is off the board.
    for part in [
        [at(20.0025, 15.0), at(0.0, 15.0)],
        [at(40.0, 8.0), at(40.0, 8.004)],
        [at(40.02, 2.0), at(40.0, 8.0)],
    ] {
        assert_eq!(edge(&b, part), (None, [true; 3]), "{part:?}");
    }
}
