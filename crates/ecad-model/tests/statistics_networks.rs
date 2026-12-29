//! Networks, nets and test access of boards small enough to work out by hand (`specs/STATISTICS-NETWORKS.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{
    Component, Drill, EdgeContour, Graphic, Hole, Net, Pad, PadKind, PadShape, PinRef, PlatedEdge,
    TestPoint, Track, Via, Zone,
};
use ecad_model::fabrication::{
    Evidence, Flash, HoleFunction, HoleRecord, LandFunction, LandRecord,
};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::statistics::networks::{NetStatistics, NetworkStatistics, TestAccess};
use ecad_model::statistics::{DetailOptions, Measurements, MinimumState, StatisticsOptions};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

fn only(layer: Layer) -> LayerSpan {
    LayerSpan {
        from: layer,
        to: layer,
    }
}

/// A board of 40 mm by 20 mm with the nets A, B and C: 1 mm of laminate between foils of 0.1 mm.
fn board() -> Board {
    let layers = [
        (StackMaterial::Copper, Some(TOP), 0.1),
        (StackMaterial::Dielectric, None, 1.0),
        (StackMaterial::Copper, Some(BOTTOM), 0.1),
    ];
    Board {
        outlines: vec![rect(0.0, 0.0, 40.0, 20.0)],
        nets: ["A", "B", "C"].map(Net::new).to_vec(),
        stackup: layers
            .map(|(material, layer, thickness)| StackEntry {
                layer,
                material,
                thickness: mm(thickness),
                ..StackEntry::default()
            })
            .to_vec(),
        ..Board::new(2)
    }
}

/// A square pad of 1 mm, pin `number` of a part of its own for each net.
fn pad(b: &mut Board, designator: &str, number: &str, net: usize, place: Point, layer: Layer) {
    let known = b.components.iter().position(|c| c.designator == designator);
    let component = known.unwrap_or_else(|| {
        b.components.push(Component {
            designator: designator.to_owned(),
            ..Component::default()
        });
        b.components.len() - 1
    });
    b.pads.push(Pad {
        component: Some(component),
        number: number.to_owned(),
        position: place,
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(only(layer)),
        net: Some(net),
        ..Pad::default()
    });
}

fn track(layer: Layer, width: f64, from: Point, to: Point, net: usize) -> Track {
    Track {
        net: Some(net),
        ..Track::new(
            layer,
            mm(width),
            Shape::Line {
                start: from,
                end: to,
            },
        )
    }
}

fn via(place: Point, net: usize) -> Via {
    Via {
        net: Some(net),
        ..Via::new(place, mm(0.8), mm(0.4))
    }
}

fn networks(board: &Board) -> NetworkStatistics {
    Measurements::new(board, &StatisticsOptions::default()).networks(&DetailOptions::default())
}

fn has(n: &NetworkStatistics, code: &str) -> bool {
    let code = format!("model.statistics.{code}");
    n.notes.iter().any(|n| n.code == code)
}

#[track_caller]
fn close(value: impl Into<Option<f64>>, expected: f64) {
    let value = value.into().expect("a value");
    let is_near = (value - expected).abs() <= 1e-3 * expected.abs().max(0.1);
    assert!(is_near, "{value} is not {expected}");
}

fn disc(diameter: f64) -> f64 {
    PI * diameter * diameter / 4.0
}

/// Net A runs from U1 on top through a via to U2 at the bottom. B has one pin. C has two that nothing joins.
fn routed() -> Board {
    let mut b = board();
    pad(&mut b, "U1", "1", 0, at(5.0, 5.0), TOP);
    pad(&mut b, "U2", "1", 0, at(20.0, 5.0), BOTTOM);
    pad(&mut b, "U1", "2", 1, at(5.0, 7.0), TOP);
    pad(&mut b, "U1", "3", 2, at(5.0, 12.0), TOP);
    pad(&mut b, "U2", "3", 2, at(20.0, 12.0), TOP);
    b.tracks
        .push(track(TOP, 0.2, at(5.0, 5.0), at(10.0, 5.0), 0));
    b.tracks
        .push(track(BOTTOM, 0.3, at(10.0, 5.0), at(20.0, 5.0), 0));
    b.vias.push(via(at(10.0, 5.0), 0));
    b
}

/// PV-STAT-22.1, 22.2, 22.3: networks are counted by their nets and pins, and a net can be divided.
#[test]
fn networks_are_counted_by_nets_and_pins() {
    let mut b = routed();
    // Copper of no net: a loose bar, and a pad of a part.
    b.tracks.push(Track {
        net: None,
        ..track(TOP, 0.5, at(30.0, 3.0), at(35.0, 3.0), 0)
    });
    pad(&mut b, "U3", "1", 0, at(30.0, 10.0), TOP);
    b.pads.last_mut().expect("a pad").net = None;
    let n = networks(&b);
    assert_eq!(n.named_nets, 3);
    assert_eq!((n.single_pin_nets, n.divided_nets), (Some(1), Some(1)));
    assert_eq!(n.named.networks, 4);
    assert_eq!((n.named.single_pin, n.named.isolated), (Some(3), Some(0)));
    assert_eq!(n.anonymous.networks, 2);
    assert_eq!(
        (n.anonymous.single_pin, n.anonymous.isolated),
        (Some(1), Some(1))
    );
    close(n.anonymous_copper_mm2, 1.0 + 2.5 + disc(0.5));
    let islands: Vec<_> = n.nets.iter().map(|n| (n.islands, n.pins, n.pads)).collect();
    assert_eq!(
        islands,
        [
            (1, Some(2), Some(2)),
            (1, Some(1), Some(1)),
            (2, Some(2), Some(2))
        ]
    );
    let own = ecad_model::ratsnest::copper_islands(&b);
    assert_eq!(own.len(), n.named.networks);
}

/// PV-STAT-22.4, 22.5, 22.6, 22.7: areas, volumes, lengths, the narrowest conductor and its cross-section.
#[test]
fn a_net_has_its_copper_lengths_and_widths() {
    let mut b = routed();
    b.plating.hole_wall = Some(mm(0.05));
    b.pads[0].mask = [true, false];
    b.pads[1].mask = [false, true];
    let n = networks(&b);
    let a = &n.nets[0];
    assert_eq!((a.vias, a.plated_holes), (Some(1), 1));
    assert_eq!(
        a.layers.iter().map(|l| l.layer).collect::<Vec<_>>(),
        [TOP, BOTTOM]
    );
    // The pad, the track from its edge to that of the land, and the land without its hole.
    let reach = |w: f64| (0.16 - w * w / 4.0_f64).sqrt();
    // The part of the track inside the land is a strip up to the chord of the circle.
    let inside = |w: f64| 0.4 * 0.4 * (w / 0.8).asin() + w / 2.0 * reach(w);
    let top = 1.0 + 4.5 * 0.2 + disc(0.8) - inside(0.2) - disc(0.4);
    let bottom = 1.0 + 9.5 * 0.3 + disc(0.8) - inside(0.3) - disc(0.4);
    close(a.layers[0].area_mm2, top);
    close(a.layers[1].area_mm2, bottom);
    close(a.copper_mm2, top + bottom);
    close(a.exposed_copper_mm2[0], 1.0);
    close(a.exposed_copper_mm2[1], 1.0);
    close(a.layer_copper_mm3, (top + bottom) * 0.1);
    close(a.hole_copper_mm3, (disc(0.5) - disc(0.4)) * 1.0);
    let both = a.layer_copper_mm3.zip(a.hole_copper_mm3);
    close(a.copper_mm3, both.map_or(0.0, |(a, b)| a + b));
    close(a.routed_length_mm, 15.0);
    close(a.vertical_length_mm, 1.1);
    let narrow = a.min_conductor_width_um.as_ref().expect("a width");
    assert_eq!((narrow.value, narrow.layer), (200.0, Some(TOP)));
    assert_eq!(narrow.owners, [Owner::Track(0)]);
    close(a.min_cross_section_mm2.as_ref().map(|s| s.value), 0.02);
    let c = &n.nets[2];
    assert!(c.min_conductor_width_um.is_none() && c.min_cross_section_mm2.is_none());
    assert_eq!((c.routed_length_mm, c.vertical_length_mm), (0.0, Some(0.0)));
    assert_eq!(c.hole_copper_mm3, Some(0.0));
}

/// PV-STAT-22.8: the clearance is the shortest way to another known net on the same layer, within reach.
#[test]
fn clearance_is_to_another_known_net() {
    let mut b = routed();
    // Nearer than any net, and of none.
    b.tracks.push(Track {
        net: None,
        ..track(TOP, 0.2, at(5.0, 3.9), at(9.0, 3.9), 0)
    });
    let n = networks(&b);
    let a = n.nets[0].min_clearance_um.as_ref().expect("a clearance");
    close(a.value, 1000.0);
    assert_eq!(a.layer, Some(TOP));
    assert_eq!(
        (n.nets[0].clearance_to, n.nets[1].clearance_to),
        (Some(1), Some(0))
    );
    close(n.nets[2].min_clearance_um.as_ref().map(|l| l.value), 4000.0);
    let mut options = DetailOptions::default();
    options.reach_mm = 2.0;
    let m = Measurements::new(&b, &StatisticsOptions::default());
    let n = m.networks(&options);
    assert!(n.nets[2].min_clearance_um.is_none() && n.nets[2].clearance_to.is_none());
}

fn four_layers() -> Board {
    let mut b = routed();
    b.copper_layer_count = 4;
    let plate = b.stackup[1].clone();
    let foil = b.stackup[0].clone();
    let layers = [TOP, Layer::Copper(1), Layer::Copper(2), BOTTOM];
    b.stackup = layers
        .iter()
        .flat_map(|&l| {
            let foil = StackEntry {
                layer: Some(l),
                ..foil.clone()
            };
            [foil, plate.clone()]
        })
        .take(7)
        .collect();
    b
}

/// PV-STAT-22.9: a stub is the barrel beyond the last copper that the via joins. A bare land is not joined, a zone is,
/// and a back drill takes the barrel away.
#[test]
fn a_stub_is_the_barrel_beyond_the_joined_layers() {
    let stub = |b: &Board| networks(b).nets[0].max_via_stub_mm.clone();
    let mut b = four_layers();
    assert_eq!(
        stub(&b).map(|s| (s.value, s.from)),
        Some((0.0, at(10.0, 5.0)))
    );
    // From layer 2 to layer 4: two plates and the foils between their middles.
    b.tracks[1].layer = Layer::Copper(1);
    b.pads.remove(1);
    let found = stub(&b).expect("a stub");
    close(found.value, 2.2);
    assert_eq!(found.owners, [Owner::Via(0)]);
    let zone = Zone {
        net: Some(0),
        fill: vec![Polygon::simple(rect(8.0, 3.0, 4.0, 4.0))],
        ..Zone::new(Layer::Copper(2), rect(8.0, 3.0, 4.0, 4.0))
    };
    b.zones.push(zone);
    close(stub(&b).map(|s| s.value), 1.1);
    b.zones.clear();
    b.holes.push(Hole {
        position: at(10.0, 5.0),
        drill: Drill {
            diameter: mm(0.6),
            ..Drill::default()
        },
        span: Some(LayerSpan {
            from: Layer::Copper(2),
            to: BOTTOM,
        }),
        ..Hole::default()
    });
    let n = networks(&b);
    close(n.nets[0].max_via_stub_mm.as_ref().map(|s| s.value), 0.0);
    close(n.nets[0].vertical_length_mm, 1.1);
}

/// PV-STAT-22.9: a pad on the via joins it, however round it is.
#[test]
fn a_round_pad_on_a_via_joins_it() {
    let mut b = four_layers();
    b.tracks.truncate(1);
    b.pads.truncate(1);
    pad(&mut b, "U2", "1", 0, at(10.0, 5.0), BOTTOM);
    b.pads[1].shape = PadShape::Circle;
    close(
        networks(&b).nets[0]
            .max_via_stub_mm
            .as_ref()
            .map(|s| s.value),
        0.0,
    );
}

fn drawn(layer: Layer, shape: Shape, width: f64, net: Option<usize>) -> Graphic {
    let stroke = Stroke {
        width: mm(width),
        ..Stroke::default()
    };
    Graphic {
        net,
        ..Graphic::new(layer, shape, stroke)
    }
}

/// The board of [`routed`] as fabrication files give it: artwork, holes and the pins of a netlist.
fn artwork(net: impl Fn(usize) -> Option<usize>) -> Board {
    let native = routed();
    let mut b = Board {
        stackup: Vec::new(),
        nets: native.nets.clone(),
        ..board()
    };
    for t in &native.tracks {
        let width = t.width as f64 / 1e6;
        let own = t.net.and_then(&net);
        b.graphics.push(drawn(t.layer, t.shape.clone(), width, own));
    }
    for p in &native.pads {
        let corner = p.position - at(0.5, 0.5);
        let [x, y] = [corner.x, corner.y].map(|v| v as f64 / 1e6);
        let layer = p.copper.expect("copper").from;
        let shape = Shape::Polygon(Polygon::simple(rect(x, y, 1.0, 1.0)));
        b.graphics.push(Graphic {
            filled: true,
            ..drawn(layer, shape, 0.0, p.net.and_then(&net))
        });
    }
    for layer in [TOP, BOTTOM] {
        let shape = Shape::Circle {
            center: at(10.0, 5.0),
            radius: mm(0.4),
        };
        b.graphics.push(Graphic {
            filled: true,
            ..drawn(layer, shape, 0.0, net(0))
        });
    }
    b.holes.push(Hole {
        position: at(10.0, 5.0),
        drill: Drill {
            diameter: mm(0.4),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    b
}

/// PV-STAT-22.1, 22.10: artwork gives the same copper and lengths as the design, and what it does not say is unknown.
#[test]
fn artwork_gives_the_same_nets() {
    let mut b = artwork(Some);
    for (designator, pin, net, place) in [
        ("U1", "1", 0, at(5.0, 5.0)),
        ("U2", "1", 0, at(20.0, 5.0)),
        ("U1", "2", 1, at(5.0, 7.0)),
        ("U1", "3", 2, at(5.0, 12.0)),
        ("U2", "3", 2, at(20.0, 12.0)),
        ("U9", "1", 2, at(39.0, 19.0)),
    ] {
        b.test_points.push(TestPoint {
            designator: designator.to_owned(),
            pin: pin.to_owned(),
            net: Some(net),
            position: place,
            side: None,
        });
    }
    let (n, native) = (networks(&b), networks(&routed()));
    let counts = |n: &NetworkStatistics| (n.named, n.anonymous, n.single_pin_nets, n.divided_nets);
    assert_eq!(counts(&n), counts(&native));
    assert!(has(&n, "pin-without-copper"));
    let same = |f: &dyn Fn(&NetStatistics) -> f64| {
        for (a, b) in n.nets.iter().zip(&native.nets) {
            close(f(a), f(b));
        }
    };
    same(&|n| n.copper_mm2);
    same(&|n| n.routed_length_mm);
    same(&|n| n.min_clearance_um.as_ref().map_or(0.0, |l| l.value));
    let a = &n.nets[0];
    assert_eq!((a.pads, a.vias, a.plated_holes), (None, None, 1));
    assert!(a.copper_mm3.is_none() && a.layer_copper_mm3.is_none());
    assert!(a.min_cross_section_mm2.is_none() && a.max_via_stub_mm.is_none());
    assert!(a.vertical_length_mm.is_none());
    for code in [
        "no-lands",
        "unnamed-holes",
        "copper-heights",
        "drawn-lines",
        "test-access",
    ] {
        assert!(has(&n, code), "{code}");
    }
    // Pins of a netlist are no designated test points.
    assert!(n.test_points.is_none() && a.test_access == TestAccess::Unknown);
}

/// PV-STAT-22.4: records of the reader say which artwork is a pad and which hole a via.
#[test]
fn records_name_pads_and_vias_of_artwork() {
    let mut b = artwork(Some);
    b.stackup = board().stackup;
    let record = |i: usize, function, place| LandRecord {
        function,
        flash: Some(Flash {
            position: place,
            shape: None,
            size: Size::new(mm(1.0), mm(1.0)),
            rotation: 0.0,
        }),
        ..LandRecord::new(Owner::Graphic(i))
    };
    b.fabrication.lands = vec![
        LandRecord {
            pin: Some(PinRef {
                designator: "U1".to_owned(),
                pad: "1".to_owned(),
            }),
            ..record(2, Some(LandFunction::SurfaceMount), at(5.0, 5.0))
        },
        record(3, Some(LandFunction::SurfaceMount), at(20.0, 5.0)),
        record(7, None, at(10.0, 5.0)),
        record(8, Some(LandFunction::Via), at(10.0, 5.0)),
    ];
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::Via),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let n = networks(&b);
    let a = &n.nets[0];
    assert_eq!((a.pins, a.pads, a.vias), (Some(1), Some(2), Some(1)));
    close(a.max_via_stub_mm.as_ref().map(|s| s.value), 0.0);
    assert_eq!(n.single_pin_nets, Some(1));
}

/// PV-STAT-22.4: the lands around a plated hole are one pad, also with the hole near their end.
#[test]
fn lands_beside_the_middle_of_their_hole_are_one_pad() {
    let mut b = Board {
        fabrication: ecad_model::fabrication::FabricationData::default(),
        ..board()
    };
    for (i, layer) in [TOP, BOTTOM].into_iter().enumerate() {
        let land = Shape::Polygon(Polygon::simple(rect(5.0, 5.0, 3.0, 1.0)));
        b.graphics.push(Graphic {
            filled: true,
            ..drawn(layer, land, 0.0, Some(0))
        });
        b.fabrication.lands.push(LandRecord {
            function: Some(LandFunction::ThroughHole),
            ..LandRecord::new(Owner::Graphic(i))
        });
    }
    b.holes.push(Hole {
        position: at(5.5, 5.5),
        drill: Drill {
            diameter: mm(0.6),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    let n = networks(&b);
    assert_eq!((n.nets[0].pads, n.nets[0].plated_holes), (Some(1), 1));
}

/// PV-STAT-22.1, 22.2: without any net the copper is still joined into networks.
#[test]
fn copper_without_nets_is_joined_into_networks() {
    let mut b = artwork(|_| None);
    b.nets.clear();
    let n = networks(&b);
    assert_eq!((n.named.networks, n.anonymous.networks), (0, 4));
    assert_eq!((n.anonymous.single_pin, n.anonymous.isolated), (None, None));
    assert!(n.nets.is_empty() && has(&n, "no-nets") && has(&n, "no-pins"));
    // An unplated hole joins nothing.
    b.holes[0].drill.plated = false;
    assert_eq!(networks(&b).anonymous.networks, 5);
    // Copper that is plated on an edge joins what reaches it.
    let bar = |y: f64| Shape::Polygon(Polygon::simple(rect(36.0, y, 4.0, 1.0)));
    for (layer, y) in [(TOP, 2.0), (BOTTOM, 6.0)] {
        b.graphics.push(Graphic {
            filled: true,
            ..drawn(layer, bar(y), 0.0, None)
        });
    }
    assert_eq!(networks(&b).anonymous.networks, 7);
    b.plated_edges.push(PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some([at(40.0, 1.0), at(40.0, 8.0)]),
        net: None,
        span: LayerSpan::THROUGH,
        thickness: None,
    });
    assert_eq!(networks(&b).anonymous.networks, 6);
}

/// PV-STAT-22.1: a plated slot joins what touches its ends.
#[test]
fn a_slot_joins_copper_at_its_ends() {
    let mut b = board();
    for x in [5.0, 8.0] {
        pad(&mut b, "U1", "1", 0, at(x, 5.0), TOP);
    }
    assert_eq!(networks(&b).named.networks, 2);
    b.holes.push(Hole {
        position: at(6.5, 5.0),
        drill: Drill {
            diameter: mm(0.5),
            slot_length: Some(mm(2.5)),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    let n = networks(&b);
    assert_eq!((n.named.networks, n.nets[0].plated_holes), (1, 1));
}

/// PV-STAT-22.11, 22.12: only designated test points count, with the sides that reach them.
#[test]
fn designated_test_points_give_access() {
    let mut b = routed();
    let test = |owner| LandRecord {
        function: Some(LandFunction::Test),
        ..LandRecord::new(owner)
    };
    b.fabrication.lands = vec![
        test(Owner::Pad(0)),
        test(Owner::Pad(3)),
        test(Owner::Pad(4)),
    ];
    let n = networks(&b);
    assert_eq!(
        (n.test_points, n.test_points_by_side),
        (Some(3), Some([3, 0]))
    );
    let access: Vec<_> = n
        .nets
        .iter()
        .map(|n| (n.test_points, n.test_access))
        .collect();
    let expected = [
        (Some(1), TestAccess::Top),
        (Some(0), TestAccess::None),
        (Some(2), TestAccess::Top),
    ];
    assert_eq!(access, expected);
    let (top, none) = (n.test_access.top, n.test_access.none);
    assert_eq!((top.count, none.count), (2, 1));
    close(top.percent, 200.0 / 3.0);

    // A place to test that is no pin, at the bottom of A and on the via, which both sides reach.
    let place = |position, side| TestPoint {
        position,
        side,
        ..TestPoint::default()
    };
    b.fabrication.lands.truncate(1);
    b.test_points = vec![place(at(20.0, 5.0), Some(Side::Bottom))];
    let n = networks(&b);
    assert_eq!(n.nets[0].test_points_by_side, Some([1, 1]));
    assert_eq!(n.nets[0].test_access, TestAccess::Both);
    b.fabrication.lands.clear();
    let n = networks(&b);
    assert_eq!(n.nets[0].test_access, TestAccess::Bottom);
    b.test_points = vec![place(at(10.0, 5.0), None)];
    let n = networks(&b);
    assert_eq!(
        (n.test_points, n.nets[0].test_access),
        (Some(1), TestAccess::Both)
    );
    // A through pad is one test point that both sides reach.
    b.test_points.clear();
    b.pads[0].copper = Some(LayerSpan::THROUGH);
    b.pads[0].kind = PadKind::ThroughHole;
    b.fabrication.lands = vec![test(Owner::Pad(0))];
    let n = networks(&b);
    assert_eq!(
        (n.test_points, n.nets[0].test_points_by_side),
        (Some(1), Some([1, 1]))
    );
}

/// PV-STAT-22.1, 22.2: a plane over the whole board is copper of no net, which the holes of others do not join.
#[test]
fn a_plane_without_a_net_is_an_anonymous_network() {
    let mut b = four_layers();
    b.negative_planes = vec![Layer::Copper(1)];
    b.plane_clearance = Some(mm(0.3));
    let n = networks(&b);
    assert_eq!((n.anonymous.networks, n.anonymous.isolated), (1, Some(1)));
    close(n.anonymous_copper_mm2, 800.0 - disc(1.0));
    assert_eq!(n.nets[0].islands, 1);
}

/// PV-STAT-22.10: boards without anything, and records and nets of nothing, give no figures.
#[test]
fn empty_and_damaged_boards_have_no_networks() {
    let n = networks(&Board::default());
    assert_eq!(
        (n.named_nets, n.named.networks, n.anonymous.networks),
        (0, 0, 0)
    );
    assert!(n.notes.is_empty(), "{:?}", n.notes);
    let mut b = board();
    b.fabrication.lands = vec![
        LandRecord::new(Owner::Graphic(9)),
        LandRecord::new(Owner::Pad(9)),
    ];
    b.vias.push(via(at(5.0, 5.0), 77));
    pad(&mut b, "U1", "1", 99, at(30.0, 5.0), TOP);
    b.pads[0].rotation = f64::NAN;
    b.pads[0].component = Some(42);
    b.tracks
        .push(track(TOP, 0.0, at(1.0, 1.0), at(2.0, 1.0), 0));
    b.tracks
        .push(track(TOP, 0.2, at(9.0, 1.0), at(9.0, 1.0), 0));
    let n = networks(&b);
    assert_eq!((n.nets[0].routed_length_mm, n.nets[0].vias), (0.0, Some(0)));
    assert!(n.nets[0].min_conductor_width_um.is_none());
    assert_eq!(n.nets[0].exposed_copper_mm2, [None; 2]);
}

/// PV-STAT-22.8: copper of one net wholly inside that of another touches it, however far apart their edges are.
#[test]
fn copper_inside_copper_of_another_net_has_no_clearance() {
    let mut b = board();
    pad(&mut b, "U1", "1", 0, at(10.0, 10.0), TOP);
    pad(&mut b, "U1", "2", 1, at(10.0, 10.0), TOP);
    b.pads[0].size = Size::new(mm(10.0), mm(10.0));
    let n = networks(&b);
    for (net, other) in [(0, 1), (1, 0)] {
        let row = &n.nets[net];
        assert_eq!(row.min_clearance_um.as_ref().map(|l| l.value), Some(0.0));
        assert_eq!(row.clearance_to, Some(other));
    }
}

fn copper_of_the_board(b: &Board) -> Option<f64> {
    let m = Measurements::new(b, &StatisticsOptions::default());
    m.mass(&DetailOptions::default()).copper.volume_mm3
}

/// PV-STAT-22.5: the net has the copper that the board has, at the edge of the board, under a back drill and with caps.
#[test]
fn the_copper_of_a_net_is_that_of_the_board() {
    let mut b = four_layers();
    b.plating.hole_wall = Some(mm(0.025));
    b.plating.cap = Some(mm(0.02));
    b.nets.truncate(1);
    b.pads.clear();
    b.tracks.clear();
    b.vias = vec![via(at(0.0, 5.0), 0)];
    let ring = disc(0.45) - disc(0.4);
    let half = networks(&b);
    // Half the wall is on the board, and the lands hold it on their layers.
    close(half.nets[0].hole_copper_mm3, ring / 2.0 * 3.0);
    b.vias.push(via(at(10.0, 5.0), 0));
    b.vias[1].protection.capped = true;
    b.vias[1].protection.filled = true;
    b.holes.push(Hole {
        position: at(20.0, 5.0),
        drill: Drill {
            diameter: mm(0.6),
            ..Drill::default()
        },
        span: Some(LayerSpan {
            from: Layer::Copper(2),
            to: BOTTOM,
        }),
        ..Hole::default()
    });
    b.vias.push(via(at(20.0, 5.0), 0));
    let n = networks(&b);
    let walls = ring * (1.5 + 3.0 + 1.0);
    close(n.nets[0].hole_copper_mm3, walls + disc(0.4) * 0.04);
    let (own, whole) = (
        n.nets[0].copper_mm3,
        copper_of_the_board(&b).expect("a volume"),
    );
    assert!((own.expect("a volume") - whole).abs() < 1e-9 * whole);
}

/// PV-STAT-22.5, 22.6: a thickness that the reader filled in gives no volume, cross-section or height.
#[test]
fn an_assumed_thickness_gives_no_quantities() {
    let mut b = routed();
    b.plating.hole_wall = Some(mm(0.025));
    b.fabrication.assumed_layers = vec![0];
    let n = networks(&b);
    let a = &n.nets[0];
    assert!(a.layers[0].volume_mm3.is_none() && a.layers[1].volume_mm3.is_some());
    assert!(a.layer_copper_mm3.is_none() && a.min_cross_section_mm2.is_none());
    assert!(a.vertical_length_mm.is_none() && a.max_via_stub_mm.is_none());
    assert!(has(&n, "copper-thickness") && has(&n, "copper-heights"));
    // The lands of the via hold its wall, so only the laminate counts.
    close(a.hole_copper_mm3, disc(0.45) - disc(0.4));
    b.fabrication.assumed_layers = vec![1];
    assert!(networks(&b).nets[0].hole_copper_mm3.is_none());
}

/// PV-STAT-22.1, 22.4: a hole that may be plated joins its copper, unless that is of two nets, and is counted apart.
#[test]
fn a_hole_of_unknown_plating_is_counted_apart() {
    let mut b = artwork(Some);
    b.stackup = board().stackup;
    b.plating.hole_wall = Some(mm(0.025));
    b.fabrication.holes = vec![HoleRecord::new(Owner::Hole(0))];
    let n = networks(&b);
    let a = &n.nets[0];
    assert_eq!((a.plated_holes, a.holes_of_unknown_plating), (0, 1));
    assert_eq!(a.islands, 1);
    assert!(a.hole_copper_mm3.is_none() && a.vertical_length_mm.is_none());
    let note = "model.statistics.unknown-plating";
    let note = n.notes.iter().find(|n| n.code == note);
    assert_eq!(note.and_then(|n| n.count), Some(1));
    // The land at the bottom and its track are of another net.
    for i in [1, 3, 8] {
        b.graphics[i].net = Some(1);
    }
    assert_eq!(networks(&b).nets[0].islands, 1);
    assert_eq!(networks(&b).named.networks, 5);
    b.fabrication.holes[0].function = Some(HoleFunction::Via);
    let n = networks(&b);
    assert_eq!(n.named.networks, 4);
    assert!(!has(&n, "unknown-plating"));
}

/// PV-STAT-22.2: parts are told apart by themselves and not by their designators, of which some have none.
#[test]
fn parts_with_one_designator_have_their_own_pins() {
    for designator in ["REF**", ""] {
        let mut b = board();
        for x in [5.0, 15.0] {
            b.components.push(Component {
                designator: designator.to_owned(),
                ..Component::default()
            });
            pad(&mut b, "U1", "1", 0, at(x, 5.0), TOP);
            b.pads.last_mut().expect("a pad").component = Some(b.components.len() - 1);
        }
        b.tracks
            .push(track(TOP, 0.2, at(5.0, 5.0), at(15.0, 5.0), 0));
        // A netlist that names a pin of the board adds none.
        b.test_points.push(TestPoint {
            designator: designator.to_owned(),
            pin: if designator.is_empty() { "" } else { "1" }.to_owned(),
            net: Some(0),
            position: at(15.0, 5.0),
            side: None,
        });
        let n = networks(&b);
        assert_eq!((n.nets[0].pins, n.single_pin_nets), (Some(2), Some(0)));
        assert_eq!(n.named.single_pin, Some(0));
    }
}

/// PV-STAT-22.2: a pin whose place is on copper of another net is on that of its own.
#[test]
fn a_pin_on_copper_of_another_net_is_not_on_its_network() {
    let mut b = artwork(Some);
    let point = |pin: &str, net, position| TestPoint {
        designator: "U1".to_owned(),
        pin: pin.to_owned(),
        net: Some(net),
        position,
        side: Some(Side::Top),
    };
    // The second one lies on net B.
    b.test_points = vec![
        point("1", 0, at(5.0, 5.0)),
        point("2", 0, at(5.0, 7.0)),
        point("3", 1, at(5.0, 7.0)),
    ];
    let n = networks(&b);
    assert_eq!((n.divided_nets, n.named.single_pin), (Some(0), Some(1)));
    assert!(!has(&n, "pin-without-copper"));
    // Net C is in two pieces, so nothing tells on which one its pin is.
    b.test_points = vec![point("1", 2, at(5.0, 5.0))];
    let n = networks(&b);
    assert_eq!(n.named.single_pin, Some(0));
    assert!(has(&n, "pin-without-copper"));
}

/// PV-STAT-22.3, 22.12: a net without a name has a row and is none of the named nets.
#[test]
fn a_net_without_a_name_is_not_a_named_one() {
    let mut b = routed();
    b.nets[1].name.clear();
    let n = networks(&b);
    assert_eq!((n.named_nets, n.nets.len()), (2, 3));
    assert_eq!((n.single_pin_nets, n.divided_nets), (Some(0), Some(1)));
    assert_eq!(n.test_access.unknown.count, 2);
    close(n.test_access.unknown.percent, 100.0);
}

/// PV-STAT-22.11: a record at the place of a test land is that land.
#[test]
fn a_test_land_and_its_record_are_one_test_point() {
    let mut b = routed();
    b.fabrication.lands = vec![LandRecord {
        function: Some(LandFunction::Test),
        ..LandRecord::new(Owner::Pad(0))
    }];
    let place = |position, side| TestPoint {
        net: Some(0),
        position,
        side,
        ..TestPoint::default()
    };
    b.test_points = vec![
        place(at(5.0, 5.0), None),
        place(at(5.2, 5.0), Some(Side::Top)),
    ];
    let n = networks(&b);
    assert_eq!(
        (n.test_points, n.test_points_by_side),
        (Some(1), Some([1, 0]))
    );
    // One that is reached from the other side is another one.
    b.test_points = vec![place(at(5.0, 5.0), Some(Side::Bottom))];
    let n = networks(&b);
    assert_eq!(
        (n.test_points, n.test_points_by_side),
        (Some(2), Some([1, 1]))
    );
}

/// PV-STAT-22.9: a via that joins nothing has no stub that is known. Beside one without a stub the value is 0.
#[test]
fn a_via_that_joins_nothing_has_no_known_stub() {
    let mut b = board();
    b.vias.push(via(at(5.0, 5.0), 1));
    let n = networks(&b);
    assert!(n.nets[1].max_via_stub_mm.is_none() && has(&n, "unjoined-vias"));
    b.vias.push(via(at(10.0, 5.0), 1));
    for layer in [TOP, BOTTOM] {
        b.tracks
            .push(track(layer, 0.2, at(10.0, 5.0), at(15.0, 5.0), 1));
    }
    let n = networks(&b);
    assert_eq!(
        n.nets[1].max_via_stub_mm.as_ref().map(|s| s.value),
        Some(0.0)
    );
}

/// PV-STAT-22.4: every land finds its own hole among many, whichever lies first.
#[test]
fn each_of_many_lands_belongs_to_its_own_hole() {
    let mut b = board();
    b.nets.clear();
    for i in 0..300_i32 {
        let place = at(1.0 + f64::from(i % 30), 1.0 + f64::from(i / 30));
        let net = b.nets.len();
        b.nets.push(Net::new(format!("N{i}")));
        for layer in [TOP, BOTTOM] {
            let ring = Shape::Circle {
                center: place,
                radius: mm(0.3),
            };
            let land = b.graphics.len();
            b.graphics.push(drawn(layer, ring, 0.2, Some(net)));
            b.fabrication
                .lands
                .push(LandRecord::new(Owner::Graphic(land)));
        }
        b.holes.push(Hole {
            position: place,
            drill: Drill {
                diameter: mm(0.4),
                plated: true,
                ..Drill::default()
            },
            ..Hole::default()
        });
    }
    let n = networks(&b);
    let counts = |n: &NetStatistics| (n.pads, n.plated_holes, n.islands);
    assert!(n.nets.iter().all(|n| counts(n) == (Some(1), 1, 1)));
}

/// A pin on top and one at the bottom, with only a hole between them.
fn two_sides(nets: [Option<usize>; 2], plated: bool, plating: Evidence) -> Board {
    let mut b = board();
    for (i, (layer, part)) in [(TOP, "U1"), (BOTTOM, "U2")].into_iter().enumerate() {
        pad(&mut b, part, "1", 0, at(10.0, 5.0), layer);
        b.pads[i].net = nets[i];
    }
    b.holes.push(hole_at(10.0, 0.4, plated));
    b.fabrication.holes.push(HoleRecord {
        plating,
        ..HoleRecord::new(Owner::Hole(0))
    });
    b
}

fn hole_at(x: f64, diameter: f64, plated: bool) -> Hole {
    Hole {
        position: at(x, 5.0),
        drill: Drill {
            diameter: mm(diameter),
            plated,
            ..Drill::default()
        },
        ..Hole::default()
    }
}

const NO_NET: [Option<usize>; 2] = [None; 2];
const ONE_NET: [Option<usize>; 2] = [Some(0); 2];
const TWO_NETS: [Option<usize>; 2] = [Some(0), Some(1)];

/// PV-STAT-22.13, 22.14, 22.15: a hole of unknown plating is an uncertain join, whatever the nets are and whatever the
/// model holds as the usual value.
#[test]
fn a_hole_of_unknown_plating_is_an_uncertain_join() {
    for usual in [true, false] {
        for (nets, known, is_conflicting) in [
            (NO_NET, vec![], false),
            (ONE_NET, vec![0], false),
            (TWO_NETS, vec![0, 1], true),
        ] {
            let n = networks(&two_sides(nets, usual, Evidence::Unknown));
            let (counts, possible) = if nets == NO_NET {
                (n.anonymous, n.possible_anonymous)
            } else {
                (n.named, n.possible_named)
            };
            assert_eq!((counts.networks, possible.networks), (2, 1));
            assert_eq!((counts.single_pin, counts.isolated), (Some(2), Some(0)));
            assert_eq!((possible.single_pin, possible.isolated), (Some(0), Some(0)));
            // Only the net on both sides may be divided, and it is not known to be.
            let is_open = usize::from(nets == ONE_NET);
            assert_eq!(
                (n.divided_nets, n.possibly_divided_nets),
                (Some(0), Some(is_open))
            );
            let [join] = n.uncertain_joins.as_slice() else {
                panic!("one join: {:?}", n.uncertain_joins);
            };
            assert_eq!((join.hole, join.position), (Owner::Hole(0), at(10.0, 5.0)));
            assert!(join.is_plating_unknown && !join.is_span_unknown);
            assert_eq!((join.networks, &join.nets), (2, &known));
            assert_eq!(join.is_conflicting, is_conflicting);
            assert!(has(&n, "uncertain-joins"));
            if nets == ONE_NET {
                assert_eq!((n.nets[0].islands, n.nets[0].confirmed_islands), (1, 2));
                assert_eq!(n.nets[0].holes_of_unknown_plating, 1);
            }
        }
    }
}

/// PV-STAT-22.13, 22.14: a hole of known plating leaves nothing uncertain.
#[test]
fn known_plating_joins_or_divides() {
    for evidence in [Evidence::Stated, Evidence::Inferred] {
        for nets in [NO_NET, ONE_NET, TWO_NETS] {
            for (plated, count) in [(true, 1), (false, 2)] {
                let n = networks(&two_sides(nets, plated, evidence));
                let counts = [n.named, n.anonymous];
                assert_eq!(counts, [n.possible_named, n.possible_anonymous]);
                assert_eq!(counts[usize::from(nets == NO_NET)].networks, count);
                let divided = usize::from(nets == ONE_NET && !plated);
                assert_eq!(
                    (n.divided_nets, n.possibly_divided_nets),
                    (Some(divided), Some(0))
                );
                assert!(n.uncertain_joins.is_empty() && !has(&n, "uncertain-joins"));
                let islands = |n: &NetStatistics| n.islands == n.confirmed_islands;
                assert!(n.nets.iter().all(islands));
            }
        }
    }
}

/// PV-STAT-22.13: a hole joins nothing for sure when its layers are unknown, or how far a back drill over it goes.
#[test]
fn unknown_layers_are_an_uncertain_join() {
    let mut b = two_sides(ONE_NET, true, Evidence::Stated);
    let layers = four_layers();
    (b.copper_layer_count, b.stackup) = (layers.copper_layer_count, layers.stackup);
    let n = networks(&b);
    assert_eq!((n.named.networks, n.possible_named.networks), (2, 1));
    assert_eq!(
        (n.divided_nets, n.possibly_divided_nets),
        (Some(0), Some(1))
    );
    let join = &n.uncertain_joins[0];
    assert!(join.is_span_unknown && !join.is_plating_unknown);
    let a = &n.nets[0];
    assert_eq!((a.plated_holes, a.holes_of_unknown_plating), (1, 0));
    assert!(a.vertical_length_mm.is_none() && a.hole_copper_mm3.is_none());
    assert!(has(&n, "unknown-span") && !has(&n, "unknown-plating"));

    b.fabrication.holes[0].span = Evidence::Stated;
    let n = networks(&b);
    assert_eq!((n.named.networks, n.uncertain_joins.len()), (1, 0));
    close(n.nets[0].vertical_length_mm, 3.3);

    b.holes.push(hole_at(10.0, 0.6, false));
    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(1))
    });
    let n = networks(&b);
    assert_eq!((n.named.networks, n.possible_named.networks), (2, 1));
    assert!(n.uncertain_joins[0].is_span_unknown);
    // Of the same layers it is the same hole, and one of the two is wrong on the plating.
    b.fabrication.holes[1].span = Evidence::Stated;
    let n = networks(&b);
    assert_eq!((n.named.networks, n.possible_named.networks), (2, 1));
    assert!(n.uncertain_joins[0].is_plating_unknown);
    b.fabrication.holes[1].function = Some(HoleFunction::BackDrill);
    let n = networks(&b);
    assert_eq!((n.named.networks, n.possible_named.networks), (2, 2));
    assert_eq!((n.divided_nets, n.uncertain_joins.len()), (Some(1), 0));
}

/// PV-STAT-22.15: an uncertain hole beside a plated one changes no count, and the nets of a whole network conflict.
#[test]
fn an_uncertain_join_tells_its_effect() {
    let mut b = two_sides(ONE_NET, true, Evidence::Unknown);
    b.holes[0].drill.diameter = mm(0.2);
    b.vias.push(Via {
        net: Some(0),
        ..Via::new(at(10.35, 5.0), mm(0.2), mm(0.1))
    });
    let n = networks(&b);
    assert_eq!(n.uncertain_joins[0].networks, 1);
    assert_eq!((n.named.networks, n.possibly_divided_nets), (1, Some(0)));
    assert!(!has(&n, "uncertain-joins"));

    // The copper at the bottom has no net, but a via joins it to net B on top.
    let mut b = two_sides([Some(0), None], true, Evidence::Unknown);
    b.tracks.push(Track {
        net: None,
        ..track(BOTTOM, 0.3, at(10.0, 5.0), at(15.0, 5.0), 0)
    });
    pad(&mut b, "U3", "1", 1, at(15.0, 5.0), TOP);
    b.holes.push(hole_at(15.0, 0.2, true));
    let n = networks(&b);
    let join = &n.uncertain_joins[0];
    assert_eq!((join.networks, join.nets.as_slice()), (2, &[0, 1][..]));
    assert!(join.is_conflicting);
}

/// PV-STAT-6.1: the statistics are saved and read back.
#[cfg(feature = "serde")]
#[test]
fn networks_are_saved_as_json() {
    let n = networks(&routed());
    let text = serde_json::to_string(&n).expect("JSON");
    let again: NetworkStatistics = serde_json::from_str(&text).expect("the same");
    assert_eq!((again.named, again.nets.len()), (n.named, n.nets.len()));
    assert_eq!(again.nets[0].layers.len(), 2);
    let uncertain = networks(&two_sides(TWO_NETS, true, Evidence::Unknown));
    let text = serde_json::to_string(&uncertain).expect("JSON");
    let again: NetworkStatistics = serde_json::from_str(&text).expect("the same");
    assert_eq!(again.uncertain_joins, uncertain.uncertain_joins);
}

/// PV-STAT-7.10, 22.16: a net knows whether another one is beyond the reach or is not there at all.
#[test]
fn a_clearance_says_what_it_is_worth() {
    let mut b = routed();
    let of = |b: &Board, reach: f64| {
        let mut options = DetailOptions::default();
        options.reach_mm = reach;
        let measured = Measurements::new(b, &StatisticsOptions::default());
        measured.networks(&options).nets
    };
    // 4 mm from the others.
    for (reach, state) in [
        (2.0, MinimumState::LowerBound),
        (3.999, MinimumState::LowerBound),
        (4.0, MinimumState::Exact),
    ] {
        let net = of(&b, reach).remove(2);
        assert_eq!(net.clearance_completeness.state, state, "{reach}");
        assert_eq!(net.clearance_completeness.reach_mm, Some(reach));
        let is_exact = state == MinimumState::Exact;
        assert_eq!(net.min_clearance_um.is_some(), is_exact);
    }
    b.intern_net("NOWHERE");
    let nets = of(&b, 5.0);
    let nowhere = nets.last().expect("a net").clearance_completeness;
    assert_eq!(nowhere.state, MinimumState::NoPair);
}

/// PV-STAT-22.17: a hole of several objects has the net of any of them, and counts for no net when they contradict each
/// other, whichever comes first.
#[test]
fn a_hole_has_the_net_of_all_its_objects() {
    let of = |nets: [Option<usize>; 2]| {
        let mut b = board();
        b.vias = nets
            .map(|net| Via {
                net,
                diameter: 0,
                ..via(at(10.0, 5.0), 0)
            })
            .to_vec();
        let n = networks(&b);
        let vias = [0, 1].map(|i| n.nets[i].vias);
        (vias, has(&n, "conflicting-net"))
    };
    for nets in [[None, Some(1)], [Some(1), None], [Some(1), Some(1)]] {
        assert_eq!(of(nets), ([Some(0), Some(1)], false));
    }
    for nets in [[Some(0), Some(1)], [Some(1), Some(0)]] {
        assert_eq!(of(nets), ([Some(0), Some(0)], true));
    }
}

/// PV-STAT-22.9: without the dielectric between two copper layers no height is known, so no stub is.
#[test]
fn a_missing_dielectric_leaves_the_stubs_unknown() {
    let mut b = four_layers();
    assert!(networks(&b).nets[0].max_via_stub_mm.is_some());
    b.stackup.remove(1);
    let n = networks(&b);
    assert!(n.nets[0].max_via_stub_mm.is_none() && n.nets[0].vertical_length_mm.is_none());
}

/// PV-STAT-22.13, 13.21: a hole that is named a back drill is unplated, also where nothing else says so.
#[test]
fn a_named_back_drill_is_a_certain_one() {
    let mut b = four_layers();
    b.holes.push(Hole {
        span: Some(only(BOTTOM)),
        ..hole_at(10.0, 0.6, false)
    });
    let record = HoleRecord {
        plating: Evidence::Unknown,
        span: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    };
    b.fabrication.holes = vec![record];
    assert_eq!(networks(&b).uncertain_joins.len(), 1);
    b.fabrication.holes[0].function = Some(HoleFunction::BackDrill);
    let n = networks(&b);
    assert_eq!(n.uncertain_joins.len(), 0);
    // The bottom track is off the via.
    assert_eq!(n.nets[0].islands, 2);
}

/// PV-STAT-22.13: a wider hole of unknown plating may divide a net, whatever the reader took for it.
#[test]
fn the_usual_plating_of_a_wider_hole_divides_nothing() {
    for usual in [true, false] {
        let mut b = two_sides(ONE_NET, true, Evidence::Stated);
        b.copper_layer_count = 4;
        for pad in &mut b.pads {
            pad.size = Size::new(mm(2.0), mm(2.0));
        }
        b.fabrication.holes.clear();
        b.holes = vec![Hole {
            span: Some(LayerSpan {
                from: Layer::Copper(2),
                to: BOTTOM,
            }),
            ..hole_at(10.0, 0.6, usual)
        }];
        b.vias.push(via(at(10.0, 5.0), 0));
        b.fabrication.holes.push(HoleRecord {
            plating: Evidence::Unknown,
            span: Evidence::Stated,
            ..HoleRecord::new(Owner::Hole(0))
        });
        let n = networks(&b);
        let a = &n.nets[0];
        // The via joins the two layers above the wider hole for sure, and no other.
        assert_eq!((a.islands, a.confirmed_islands), (1, 3));
        assert_eq!(
            (n.divided_nets, n.possibly_divided_nets),
            (Some(0), Some(1))
        );
    }
}

/// PV-STAT-22.18: a drill of unknown plating that can only reach the bottom leaves the layers above it joined.
#[test]
fn what_no_doubtful_drill_reaches_is_joined() {
    let mut b = Board {
        outlines: board().outlines,
        nets: vec![Net::new("A")],
        ..Board::new(4)
    };
    let land = |layer, w| Graphic {
        filled: true,
        net: Some(0),
        ..Graphic::new(
            layer,
            Shape::Polygon(Polygon::simple(rect(4.0, 4.0, w, 2.0))),
            Stroke::default(),
        )
    };
    b.graphics = vec![land(TOP, 2.0), land(Layer::Copper(1), 5.0)];
    b.vias.push(Via {
        net: Some(0),
        ..Via::new(at(5.0, 5.0), 0, mm(0.3))
    });
    b.holes.push(Hole {
        position: at(5.0, 5.0),
        drill: Drill {
            diameter: mm(0.6),
            plated: false,
            ..Drill::default()
        },
        span: Some(only(BOTTOM)),
        ..Hole::default()
    });
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Unknown,
        span: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let look = |b: &Board| {
        let measured = Measurements::new(b, &StatisticsOptions::default());
        let options = DetailOptions::default();
        let n = measured.networks(&options);
        let copper = measured.copper(&options).layers.remove(1);
        let uncertain = copper.uncertain_islands.map(|i| i.count);
        let confirmed = n.nets[0].confirmed_islands;
        (n.named.networks, confirmed, n.nets[0].islands, uncertain)
    };
    assert_eq!(look(&b), (1, 1, 1, Some(0)));
    // One that may go up to the second layer parts it from the first.
    b.holes[0].span = Some(LayerSpan {
        from: Layer::Copper(1),
        to: BOTTOM,
    });
    assert_eq!((look(&b).0, look(&b).1), (2, 2));
    // Nor is anything certain when nobody knows its layers.
    b.holes[0].span = Some(only(BOTTOM));
    b.fabrication.holes[0].plating = Evidence::Stated;
    b.fabrication.holes[0].span = Evidence::Unknown;
    assert_eq!(look(&b), (2, 2, 1, Some(1)));
}
