//! Annular rings, margins and antipads of holes small enough to work out by hand (`specs/STATISTICS-RINGS.md`).
use ecad_model::board::{
    Drill, Graphic, Hole, Pad, PadCopper, PadKind, PadShape, StackRegion, Via, Zone,
};
use ecad_model::fabrication::{
    DiameterBasis, Evidence, Flash, HoleFunction, HoleRecord, LandFunction, LandRecord,
};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::statistics::rings::{Breakout, HoleLand, HoleRing, LayerRings, RingStatistics};
use ecad_model::statistics::{
    Completeness, DetailOptions, Measurements, MinimumState, StatisticsOptions,
};
use ecad_model::{Board, Owner};

use crate::common::{BOTTOM, TOP, at, near, rect};

/// A board of 40 mm by 20 mm.
fn board(copper: u8) -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 40.0, 20.0)],
        ..Board::new(copper)
    }
}

fn area(layer: Layer, contour: Contour) -> Graphic {
    let stroke = Stroke {
        width: 0,
        ..Stroke::default()
    };
    Graphic {
        filled: true,
        ..Graphic::new(layer, Shape::Polygon(Polygon::simple(contour)), stroke)
    }
}

fn round(diameter: f64) -> Drill {
    Drill {
        diameter: mm(diameter),
        plated: true,
        ..Drill::default()
    }
}

fn hole(x: f64, y: f64, drill: Drill) -> Hole {
    Hole {
        position: at(x, y),
        drill,
        ..Hole::default()
    }
}

fn pad(shape: PadShape, width: f64, height: f64, drill: Drill) -> Pad {
    Pad {
        kind: PadKind::ThroughHole,
        position: at(10.0, 10.0),
        shape,
        size: Size::new(mm(width), mm(height)),
        drill: Some(drill),
        ..Pad::default()
    }
}

fn measure(board: &Board) -> RingStatistics {
    let measured = Measurements::new(board, &StatisticsOptions::default());
    measured.rings(&DetailOptions::default())
}

/// The first hole on the top layer.
fn first(board: &Board) -> HoleRing {
    measure(board).holes[0].clone()
}

fn with_pad(pad: Pad) -> HoleRing {
    let mut b = board(2);
    b.pads.push(pad);
    first(&b)
}

#[track_caller]
fn close(value: Option<f64>, expected: f64) {
    // Micrometres.
    near(value, expected, 0.11);
}

fn codes(statistics: &RingStatistics) -> Vec<(&str, Option<u32>)> {
    let notes = statistics.notes.iter();
    notes.map(|n| (n.code.as_str(), n.count)).collect()
}

/// PV-STAT-15.1, 15.4, 15.5, 15.10: a via has the ring that its land and drill leave, and a round number of
/// micrometres is in the interval that it starts.
#[test]
fn the_ring_of_a_via_is_half_the_difference() {
    let mut b = board(2);
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.6), mm(0.4)));
    b.vias.push(Via::new(at(9.0, 5.0), mm(1.0), mm(0.5)));
    let s = measure(&b);
    assert_eq!((s.layers.len(), s.holes.len()), (2, 4));
    let top = &s.layers[0];
    assert_eq!((top.layer, top.holes, top.identified), (TOP, 2, 2));
    let rings = top.min_ring_um.as_ref().unwrap();
    close(Some(rings.min), 100.0);
    close(Some(rings.median), 175.0);
    close(Some(rings.p5), 107.5);
    close(Some(rings.max), 250.0);
    let filed: Vec<f64> = (top.ring_intervals_um.iter())
        .filter(|i| i.count > 0)
        .map(|i| i.from)
        .collect();
    assert_eq!(filed, [100.0, 250.0]);
    let ring = &s.holes[0];
    assert_eq!((ring.hole, ring.land), (Owner::Via(0), Some(Owner::Via(0))));
    close(ring.min_ring_um, 100.0);
    close(ring.max_ring_um, 100.0);
    close(ring.radial_offset_um, 0.0);
    let least = top.least_ring_um.as_ref().unwrap();
    assert_eq!(least.owners, [Owner::Via(0), Owner::Via(0)]);
    let from_center = |p: Point| p.distance(at(5.0, 5.0)) / 1e3;
    close(Some(from_center(least.from)), 200.0);
    close(Some(from_center(least.to)), 300.0);
    assert_eq!(s.breakouts_um, []);
    // Nothing says how thick the walls are.
    assert_eq!(codes(&s), [("model.statistics.drilled-size", Some(4))]);
}

/// PV-STAT-15.3, 15.5: a hole beside the centre of its land has its offset, and a narrow and a wide side.
#[test]
fn a_hole_off_the_centre_has_a_narrow_and_a_wide_side() {
    let drill = Drill {
        offset: at(0.1, -0.05),
        ..round(0.5)
    };
    let ring = with_pad(pad(PadShape::Rect, 1.0, 2.0, drill));
    let [x, y] = ring.offset_um.unwrap();
    close(Some(x), -100.0);
    close(Some(y), 50.0);
    close(ring.radial_offset_um, 111.8);
    close(ring.min_ring_um, 500.0 - 100.0 - 250.0);
    // To the upper left corner.
    close(ring.max_ring_um, 600.0_f64.hypot(1050.0) - 250.0);
    let [wall, edge] = ring.places.unwrap();
    close(Some(wall.distance(at(10.35, 9.95)) / 1e3), 0.0);
    close(Some(edge.distance(at(10.5, 9.95)) / 1e3), 0.0);
    assert_eq!(ring.breakout, None);
}

/// PV-STAT-15.4: a slot is measured from all of its wall, however it is turned.
#[test]
fn a_slot_has_the_ring_of_its_whole_wall() {
    let slot = Drill {
        slot_length: Some(mm(1.6)),
        ..round(0.6)
    };
    let mut oval = pad(PadShape::Oval, 2.2, 1.0, slot);
    oval.rotation = 30.0;
    let ring = with_pad(oval);
    assert!(ring.slot);
    close(ring.min_ring_um, 200.0);
    close(ring.max_ring_um, 300.0);

    // Past the end of the land by 0.05 mm, though its centre is inside.
    let long = Drill {
        slot_length: Some(mm(1.6)),
        offset: at(0.35, 0.0),
        ..round(0.6)
    };
    let ring = with_pad(pad(PadShape::Rect, 2.2, 1.0, long));
    close(ring.min_ring_um, -50.0);
    assert_eq!(ring.breakout, Some(Breakout::Partial));
}

/// PV-STAT-15.6, 15.12: a part of the wall outside the land is a partial breakout with its depth and place.
#[test]
fn a_hole_over_the_edge_of_its_land_breaks_out() {
    let mut b = board(2);
    let drill = Drill {
        offset: at(0.4, 0.0),
        ..round(0.5)
    };
    b.pads.push(pad(PadShape::Circle, 1.0, 1.0, drill));
    let s = measure(&b);
    close(s.holes[0].min_ring_um, -150.0);
    close(s.holes[0].max_ring_um, 650.0);
    let top = &s.layers[0];
    assert_eq!((top.partial_breakouts, top.complete_breakouts), (1, 0));
    assert_eq!(
        (top.ring_intervals_um[0].count, s.breakouts_um.len()),
        (1, 2)
    );
    let place = &s.breakouts_um[0];
    close(Some(place.value), -150.0);
    // The nearest corner of the chords of the land can be a little beside the axis.
    assert!(place.from.distance(at(10.65, 10.0)) < 10_000.0);
    assert!(place.to.distance(at(10.5, 10.0)) < 10_000.0);
}

/// PV-STAT-15.6: a hole that misses its land, or takes all of it, is a complete breakout and has no widest ring.
#[test]
fn a_hole_that_leaves_no_land_breaks_out_completely() {
    let drill = Drill {
        offset: at(1.0, 0.0),
        ..round(0.5)
    };
    let ring = with_pad(pad(PadShape::Circle, 1.0, 1.0, drill));
    assert_eq!(ring.breakout, Some(Breakout::Complete));
    assert_eq!((ring.state, ring.max_ring_um), (HoleLand::Identified, None));
    close(ring.min_ring_um, -750.0);
    // The far side of the hole.
    close(
        Some(ring.places.unwrap()[0].distance(at(11.25, 10.0)) / 1e3),
        0.0,
    );
    let ring = with_pad(pad(PadShape::Rect, 0.4, 0.4, round(0.8)));
    assert_eq!(ring.breakout, Some(Breakout::Complete));
}

/// PV-STAT-15.7: a layer without the land of a pad, and an unplated hole of the size of its land, have none.
#[test]
fn a_removed_land_is_not_a_breakout() {
    let mut p = pad(PadShape::Circle, 1.0, 1.0, round(0.6));
    let bare = PadCopper {
        shape: PadShape::Circle,
        size: Size::new(mm(0.6), mm(0.6)),
        offset: Point::ZERO,
    };
    p.layer_overrides.push((Layer::Copper(1), bare));
    let mut b = board(4);
    b.pads.push(p);
    let mut v = Via::new(at(20.0, 10.0), mm(0.6), mm(0.3));
    v.layer_diameters.push((Layer::Copper(1), mm(0.3)));
    b.vias.push(v);
    b.holes.push(hole(
        30.0,
        10.0,
        Drill {
            plated: false,
            ..round(1.0)
        },
    ));
    let land = area(TOP, Contour::circle(at(30.0, 10.0), mm(0.5)));
    b.graphics.push(land);
    b.fabrication.lands.push(LandRecord::new(Owner::Graphic(0)));
    let s = measure(&b);
    let counts = |l: &LayerRings| (l.identified, l.no_land, l.indeterminate);
    assert_eq!(counts(&s.layers[1]), (0, 3, 0));
    assert_eq!(s.layers[1].antipads_beyond_reach, 3);
    assert_eq!(counts(&s.layers[0]), (2, 1, 0));
    assert_eq!(s.breakouts_um, []);
}

/// PV-STAT-15.2: the hole of a fabrication file has the recorded land that its centre is in, of two the one with the
/// nearest centre (PV-STAT-15.10 for the axes).
#[test]
fn a_hole_finds_its_recorded_land() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(4.0, 4.0, 4.0, 4.0)));
    b.graphics
        .push(area(TOP, Contour::circle(at(5.0, 5.0), mm(0.3))));
    b.holes.push(hole(5.02, 5.0, round(0.4)));
    b.holes.push(hole(7.0, 7.0, round(0.4)));
    let flash = |i, x, y, size| LandRecord {
        flash: Some(Flash {
            position: at(x, y),
            shape: None,
            size: Size::new(mm(size), mm(size)),
            rotation: 0.0,
        }),
        ..LandRecord::new(Owner::Graphic(i))
    };
    let records = [flash(0, 6.0, 6.0, 4.0), flash(1, 5.0, 5.0, 0.6)];
    b.fabrication.lands.extend(records);
    let s = measure(&b);
    assert_eq!(s.holes[0].land, Some(Owner::Graphic(1)));
    close(s.holes[0].min_ring_um, 80.0);
    close(s.holes[0].max_ring_um, 120.0);
    close(s.holes[0].radial_offset_um, 20.0);
    assert_eq!(s.holes[1].land, Some(Owner::Graphic(0)));
    close(s.holes[1].min_ring_um, 800.0);
    // Each axis has its own spread, with the sign.
    let top = &s.layers[0];
    let (x, y) = (top.offset_x_um.as_ref(), top.offset_y_um.as_ref());
    close(x.map(|d| d.min), -1000.0);
    close(x.map(|d| d.max), -20.0);
    close(y.map(|d| d.min), -1000.0);
    close(y.map(|d| d.max), 0.0);
}

/// PV-STAT-15.2: a hole has the land with the function that suits it, and without one a via the smallest around it.
#[test]
fn a_via_in_the_middle_of_a_pad_keeps_its_land() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(8.5, 8.5, 3.0, 3.0)));
    let land = Contour::circle(at(10.0, 10.0), mm(0.3));
    b.graphics.push(area(TOP, land));
    b.holes.push(hole(10.0, 10.0, round(0.3)));
    let record = |i, function| LandRecord {
        function,
        ..LandRecord::new(Owner::Graphic(i))
    };
    let ring = |b: &mut Board, function, lands: [Option<LandFunction>; 2]| {
        b.fabrication.lands = vec![record(0, lands[0]), record(1, lands[1])];
        b.fabrication.holes = vec![HoleRecord {
            function,
            ..HoleRecord::new(Owner::Hole(0))
        }];
        first(b).land
    };
    let (via, lead) = (Some(HoleFunction::Via), Some(HoleFunction::Component));
    let (own, pad) = (Some(LandFunction::Via), Some(LandFunction::SurfaceMount));
    let (small, large) = (Some(Owner::Graphic(1)), Some(Owner::Graphic(0)));
    assert_eq!(ring(&mut b, via, [pad, own]), small);
    assert_eq!(ring(&mut b, via, [None, None]), small);
    assert_eq!(ring(&mut b, lead, [None, None]), large);
    assert_eq!(
        ring(&mut b, lead, [own, Some(LandFunction::ThroughHole)]),
        small
    );
    assert_eq!(ring(&mut b, None, [None, None]), large);
    // The use counts before the distance.
    b.holes[0].position = at(10.1, 10.0);
    b.graphics[0] = area(TOP, rect(8.6, 8.5, 3.0, 3.0));
    assert_eq!(ring(&mut b, via, [pad, own]), small);
}

/// PV-STAT-15.1: an area with a stack of its own that lacks a layer has no ring there.
#[test]
fn a_layer_that_an_area_lacks_has_no_ring() {
    let mut b = board(4);
    let entry = |layer| StackEntry {
        layer: Some(layer),
        material: StackMaterial::Copper,
        ..StackEntry::default()
    };
    b.stack_regions.push(StackRegion {
        name: "flex".to_owned(),
        stack_name: "flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(20.0, 0.0, 20.0, 20.0)),
        layers: [Layer::Copper(1), Layer::Copper(2)].map(entry).to_vec(),
        materials: Vec::new(),
        top: 0,
        bottom: 0,
    });
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.6), mm(0.3)));
    b.vias.push(Via::new(at(30.0, 5.0), mm(0.6), mm(0.3)));
    let s = measure(&b);
    let holes: Vec<usize> = s.layers.iter().map(|l| l.holes).collect();
    assert_eq!(holes, [1, 2, 2, 1]);
    assert!(s.holes.iter().all(|h| h.min_ring_um == Some(150.0)));
    // Nor is there a pad.
    let pad = pad(PadShape::Circle, 1.0, 1.0, round(0.5));
    b.pads = vec![Pad {
        position: at(30.0, 15.0),
        ..pad
    }];
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let pads = measured.pads(&DetailOptions::default());
    assert_eq!(pads.sides[0].as_ref().unwrap().pads, 0);
}

/// PV-STAT-15.15: a back drill takes the land of the via away and has no row of its own.
#[test]
fn a_back_drill_takes_the_land_away() {
    let mut b = board(4);
    b.vias.push(Via::new(at(10.0, 10.0), mm(0.6), mm(0.3)));
    b.holes.push(Hole {
        span: Some(LayerSpan {
            from: Layer::Copper(2),
            to: BOTTOM,
        }),
        ..hole(
            10.0,
            10.0,
            Drill {
                plated: false,
                ..round(0.7)
            },
        )
    });
    let s = measure(&b);
    let rows = |l: &LayerRings| (l.holes, l.identified, l.no_land, l.back_drilled);
    let found: Vec<_> = s.layers.iter().map(rows).collect();
    assert_eq!(
        found,
        [(1, 1, 0, 0), (1, 1, 0, 0), (0, 0, 0, 1), (0, 0, 0, 1)]
    );
    assert_eq!(s.breakouts_um, vec![]);
}

/// PV-STAT-15.8, 15.13: without a record the margin to the edge of the copper stands in for the ring, and the drilled
/// wall is no edge.
#[test]
fn copper_of_no_known_land_gives_a_margin() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(4.0, 4.0, 2.0, 2.0)));
    b.holes.push(hole(4.7, 5.0, round(0.4)));
    b.holes.push(hole(6.0, 5.5, round(0.4)));
    let s = measure(&b);
    let top = &s.layers[0];
    assert_eq!((top.identified, top.no_land, top.indeterminate), (0, 0, 2));
    close(s.holes[0].margin_um, 500.0);
    assert_eq!(
        (s.holes[0].min_ring_um, s.holes[0].antipad_um),
        (None, None)
    );
    // The second one cuts the edge of the copper.
    assert_eq!(s.holes[1].margin_um, Some(0.0));
    assert_eq!(top.margin_um.as_ref().unwrap().count, 2);
    assert_eq!(top.margin_intervals_um[0].count, 1);
    assert_eq!(
        codes(&s)[0],
        ("model.statistics.no-identified-land", Some(2))
    );

    // A slot, and holes that are not taken out of the areas.
    let slot = Drill {
        slot_length: Some(mm(1.0)),
        ..round(0.4)
    };
    b.holes = vec![hole(5.0, 5.2, slot)];
    close(first(&b).margin_um, 500.0);
    let whole = StatisticsOptions {
        subtract_holes: false,
        ..StatisticsOptions::default()
    };
    let undrilled = Measurements::new(&b, &whole).rings(&DetailOptions::default());
    close(undrilled.holes[0].margin_um, 500.0);
}

/// PV-STAT-15.9: a hole in a clearance has the distance from its wall to the copper, up to the reach.
#[test]
fn a_hole_without_a_land_has_an_antipad_clearance() {
    let mut b = board(4);
    let inner = Layer::Copper(1);
    b.graphics.push(area(inner, rect(1.0, 1.0, 20.0, 18.0)));
    b.graphics.push(Graphic {
        clear: true,
        ..area(inner, rect(9.0, 9.0, 2.0, 2.0))
    });
    b.holes.push(hole(10.1, 10.0, round(0.6)));
    b.holes.push(hole(35.0, 10.0, round(0.6)));
    let s = measure(&b);
    let row = &s.layers[1];
    assert_eq!((row.no_land, row.antipads_beyond_reach), (2, 1));
    let least = row.least_antipad_um.as_ref().unwrap();
    close(Some(least.value), 600.0);
    assert_eq!((least.layer, least.to), (Some(inner), at(11.0, 10.0)));
    assert_eq!(row.antipad_um.as_ref().unwrap().count, 1);
    assert!(codes(&s).contains(&("model.statistics.hole-beyond-reach", Some(7))));
}

/// PV-STAT-15.7, 15.9: on a negative plane a hole has its antipad, or the plane itself when it is joined to it.
#[test]
fn a_negative_plane_has_antipads_and_no_lands() {
    let mut b = board(4);
    let plane = Layer::Copper(1);
    b.negative_planes.push(plane);
    b.plane_clearance = Some(mm(0.3));
    let net = b.intern_net("GND");
    b.zones.push(Zone {
        net: Some(net),
        ..Zone::new(plane, rect(0.0, 0.0, 40.0, 20.0))
    });
    b.vias.push(Via::new(at(10.0, 10.0), mm(0.8), mm(0.4)));
    b.vias.push(Via {
        net: Some(net),
        ..Via::new(at(38.0, 10.0), mm(0.8), mm(0.4))
    });
    let s = measure(&b);
    let on_plane: Vec<&HoleRing> = s.holes.iter().filter(|h| h.layer == plane).collect();
    assert_eq!(on_plane[0].state, HoleLand::NoLand);
    // The chords of the antipad are up to 1 µm inside it.
    let clearance = on_plane[0].antipad_um.unwrap();
    assert!((clearance - 300.0).abs() < 1.0, "{clearance}");
    assert_eq!(on_plane[1].state, HoleLand::Indeterminate);
    close(on_plane[1].margin_um, 1800.0);

    b.outlines.clear();
    b.zones.clear();
    let s = measure(&b);
    assert_eq!(s.layers[1].indeterminate, 2);
    assert_eq!(
        codes(&s),
        [
            ("model.statistics.plane-without-edge", Some(2)),
            // Two holes on four layers with a wall of unknown thickness.
            ("model.statistics.drilled-size", Some(8)),
        ]
    );
}

/// PV-STAT-15.16: rings say which size they are for, and are given for the finished opening and for the barrel.
#[test]
fn rings_name_the_boundary() {
    let mut b = board(2);
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.6), mm(0.3)));
    let slot = Drill {
        slot_length: Some(mm(2.0)),
        ..round(0.5)
    };
    b.pads.push(pad(PadShape::Rect, 3.0, 1.5, slot));
    let record = |owner, finished| HoleRecord {
        basis: DiameterBasis::Drilled,
        finished: Some(mm(finished)),
        ..HoleRecord::new(owner)
    };
    b.fabrication.holes = vec![record(Owner::Via(0), 0.25), record(Owner::Pad(0), 0.4)];
    let s = measure(&b);
    let top = &s.layers[0];
    assert_eq!((top.bases.drilled, top.finished.holes), (2, 2));
    let row = |owner| s.holes.iter().find(|h| h.hole == owner).unwrap();
    for (owner, nominal, finished) in [(Owner::Via(0), 150.0, 175.0), (Owner::Pad(0), 500.0, 550.0)]
    {
        let row = row(owner);
        assert_eq!(row.basis, DiameterBasis::Drilled);
        close(row.min_ring_um, nominal);
        close(row.drilled.unwrap().min_ring_um, nominal);
        close(row.finished.unwrap().min_ring_um, finished);
    }
    close(top.finished.least_ring_um.as_ref().map(|l| l.value), 175.0);
    close(top.drilled.min_ring_um.as_ref().map(|d| d.min), 150.0);
    assert_eq!(s.notes, []);

    // The finished size of the model and a wall give the barrel.
    b.fabrication.holes.clear();
    b.plating.hole_wall = Some(mm(0.025));
    let via = measure(&b).holes[1].clone();
    assert_eq!(
        (via.hole, via.basis),
        (Owner::Via(0), DiameterBasis::Finished)
    );
    close(via.finished.unwrap().min_ring_um, 150.0);
    close(via.drilled.unwrap().min_ring_um, 125.0);

    // Nothing takes the place of an unknown size.
    b.fabrication.holes = vec![HoleRecord::new(Owner::Via(0))];
    let s = measure(&b);
    let via = &s.holes[1];
    assert_eq!(via.basis, DiameterBasis::Unspecified);
    assert_eq!((via.finished, via.drilled), (None, None));
    close(via.min_ring_um, 150.0);
    let top = &s.layers[0];
    assert_eq!((top.finished.unknown, top.drilled.unknown), (1, 1));
    assert_eq!(
        codes(&s),
        [
            ("model.statistics.finished-size", Some(2)),
            ("model.statistics.drilled-size", Some(2))
        ]
    );
}

/// PV-STAT-15.16: margins and antipads are given for both boundaries too.
#[test]
fn margins_and_antipads_name_the_boundary() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(1.0, 1.0, 20.0, 18.0)));
    b.graphics.push(Graphic {
        clear: true,
        ..area(TOP, rect(9.0, 9.0, 2.0, 2.0))
    });
    b.holes.push(hole(10.0, 10.0, round(0.6)));
    b.holes.push(hole(3.0, 5.0, round(0.6)));
    // Its barrel reaches the copper and its opening does not.
    b.holes.push(hole(10.68, 10.0, round(0.6)));
    b.plating.hole_wall = Some(mm(0.025));
    let s = measure(&b);
    let [bare, inside, near] = [0, 1, 2].map(|i| &s.holes[i]);
    assert_eq!(bare.state, HoleLand::NoLand);
    close(bare.antipad_um, 700.0);
    close(bare.finished.unwrap().antipad_um, 700.0);
    close(bare.drilled.unwrap().antipad_um, 675.0);
    let [_, copper] = bare.drilled.unwrap().places.unwrap();
    assert_eq!(copper, bare.places.unwrap()[1]);
    assert_eq!(inside.state, HoleLand::Indeterminate);
    close(inside.finished.unwrap().margin_um, 1700.0);
    close(inside.drilled.unwrap().margin_um, 1675.0);
    close(near.finished.unwrap().antipad_um, 20.0);
    assert_eq!(near.drilled.unwrap().antipad_um, Some(0.0));
    let least = s.layers[0].drilled.least_antipad_um.as_ref();
    assert_eq!(least.map(|l| l.value), Some(0.0));
}

/// PV-STAT-15.1: a blind hole is on the layers that it joins only.
#[test]
fn a_blind_hole_has_rings_on_its_own_layers() {
    let mut b = board(4);
    b.vias.push(Via {
        span: LayerSpan {
            from: TOP,
            to: Layer::Copper(1),
        },
        ..Via::new(at(5.0, 5.0), mm(0.6), mm(0.2))
    });
    let s = measure(&b);
    let holes: Vec<usize> = s.layers.iter().map(|l| l.holes).collect();
    assert_eq!(holes, [1, 1, 0, 0]);
    assert_eq!(s.layers[3].layer, BOTTOM);
    assert_eq!(s.layers[3].min_ring_um, None);
}

/// PV-STAT-15.1: a board without holes has a row for each layer and no figures, and odd values do no harm.
#[test]
fn boards_with_little_or_odd_data_have_no_figures() {
    let s = measure(&board(2));
    assert_eq!((s.layers.len(), s.holes.len(), s.notes.len()), (2, 0, 0));
    assert_eq!(measure(&Board::default()).holes, []);
    let mut odd = Board::new(2);
    odd.pads.push(Pad {
        rotation: f64::NAN,
        ..pad(PadShape::Rect, 0.0, 0.0, round(0.5))
    });
    odd.fabrication.lands.push(LandRecord {
        more: vec![99],
        ..LandRecord::new(Owner::Graphic(7))
    });
    let s = measure(&odd);
    assert_eq!((s.layers[0].no_land, s.layers[0].identified), (1, 0));
}

/// PV-STAT-15.14: the statistics are saved and read back as JSON.
#[cfg(feature = "serde")]
#[test]
fn rings_are_saved_as_json() {
    let mut b = board(2);
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.6), mm(0.4)));
    let s = measure(&b);
    crate::common::assert_json_round_trip(&s);
}

/// PV-STAT-7.10, 15.17: a clearance of 8 mm is above a reach of 5 mm and exact at 8 mm, and a layer without copper has none.
#[test]
fn clearances_beyond_the_reach_are_told_apart() {
    let mut b = board(4);
    b.graphics
        .push(area(Layer::Copper(1), rect(1.0, 1.0, 9.0, 18.0)));
    b.holes.push(hole(18.3, 10.0, round(0.6)));
    b.negative_planes.push(Layer::Copper(2));
    b.outlines.clear();
    let of = |reach: f64| {
        let mut options = DetailOptions::default();
        options.reach_mm = reach;
        let measured = Measurements::new(&b, &StatisticsOptions::default());
        measured.rings(&options).layers
    };
    let tally = |c: Completeness| (c.state, c.measured, c.beyond_reach, c.unknown);
    let near = of(5.0);
    let found = near[1].antipad_completeness;
    assert_eq!(tally(found), (MinimumState::LowerBound, 0, 1, 0));
    assert_eq!(found.reach_mm, Some(5.0));
    let no_pair = (MinimumState::NoPair, 0, 0, 0);
    assert_eq!(tally(near[1].margin_completeness), no_pair);
    assert_eq!(tally(near[0].antipad_completeness), no_pair);
    // The plane has no edge, so nothing is known at the hole.
    let missing = (MinimumState::MissingGeometry, 0, 0, 1);
    assert_eq!(tally(near[2].antipad_completeness), missing);
    assert_eq!(tally(near[2].margin_completeness), missing);
    for reach in [8.0, 10.0] {
        let far = of(reach);
        let least = far[1].least_antipad_um.as_ref().unwrap();
        close(Some(least.value), 8000.0);
        let found = tally(far[1].antipad_completeness);
        assert_eq!(found, (MinimumState::Exact, 1, 0, 0));
    }
}

/// PV-STAT-15.18: nobody knows what a back drill of unknown layers leaves, so the hole has no row on any layer.
#[test]
fn a_back_drill_of_unknown_layers_leaves_no_ring() {
    let mut b = board(4);
    b.vias.push(Via::new(at(10.0, 10.0), mm(0.6), mm(0.3)));
    let drill = Drill {
        plated: false,
        ..round(0.7)
    };
    b.holes.push(hole(10.0, 10.0, drill));
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::BackDrill),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let s = measure(&b);
    assert_eq!(s.holes.len(), 0);
    let rows = |l: &LayerRings| (l.holes, l.back_drilled, l.maybe_back_drilled);
    let found: Vec<_> = s.layers.iter().map(rows).collect();
    assert_eq!(found, [(0, 0, 1); 4]);
    assert!(codes(&s).contains(&("model.statistics.back-drill-span", Some(4))));
}

/// PV-STAT-15.17: each boundary has its own reach, and says what its distance is worth.
#[test]
fn each_boundary_has_its_own_reach() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(1.0, 1.0, 4.0, 18.0)));
    // 5.01 mm from the finished opening and 4.985 mm from the barrel.
    b.holes.push(hole(10.31, 10.0, round(0.6)));
    b.plating.hole_wall = Some(mm(0.025));
    let s = measure(&b);
    let ring = &s.holes[0];
    let (finished, drilled) = (ring.finished.unwrap(), ring.drilled.unwrap());
    assert_eq!(finished.antipad_um, None);
    let state = |c: Completeness| (c.state, c.measured, c.beyond_reach);
    assert_eq!(
        state(finished.completeness),
        (MinimumState::LowerBound, 0, 1)
    );
    close(drilled.antipad_um, 4985.0);
    assert_eq!(state(drilled.completeness), (MinimumState::Exact, 1, 0));
    let layer = &s.layers[0];
    let worth = [&layer.finished, &layer.drilled].map(|l| state(l.antipad_completeness));
    let expected = [
        (MinimumState::LowerBound, 0, 1),
        (MinimumState::Exact, 1, 0),
    ];
    assert_eq!(worth, expected);
    // A size that nobody knows is a hole that is not measured.
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let layer = measure(&b).layers.remove(0);
    assert_eq!(layer.drilled.antipad_completeness.unknown, 1);
    let saved = &layer.drilled.antipad_completeness;
    assert_eq!(saved.state, MinimumState::MissingGeometry);
}

/// PV-STAT-15.17, 15.18, 15.19: a hole of unknown layers, and one under such a back drill, are unknown in the margins and
/// clearances of every boundary.
#[test]
fn holes_of_unknown_layers_are_told() {
    let mut b = board(4);
    b.graphics = vec![
        area(TOP, rect(4.0, 4.0, 2.0, 2.0)),
        area(Layer::Copper(2), rect(5.3, 4.0, 2.0, 2.0)),
    ];
    b.holes.push(hole(5.0, 5.0, round(0.4)));
    let record = HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    };
    b.fabrication.holes = vec![record];
    let mut drilled = b.clone();
    drilled.vias.push(Via::new(at(5.0, 5.0), 0, mm(0.3)));
    drilled.holes[0].drill.plated = false;
    drilled.fabrication.holes[0].function = Some(HoleFunction::BackDrill);
    for (b, code, counts) in [
        (&b, "model.statistics.hole-span", (1, 0)),
        (&drilled, "model.statistics.back-drill-span", (0, 1)),
    ] {
        let s = measure(b);
        assert_eq!(s.holes, []);
        assert!(codes(&s).contains(&(code, Some(4))));
        // The layers between have no copper to be near to.
        for (l, unknown) in s.layers.iter().zip([1, 0, 1, 0]) {
            assert_eq!((l.unknown_span, l.maybe_back_drilled), counts);
            for c in [
                l.margin_completeness,
                l.antipad_completeness,
                l.finished.margin_completeness,
                l.finished.antipad_completeness,
                l.drilled.margin_completeness,
                l.drilled.antipad_completeness,
            ] {
                assert_eq!(c.unknown, unknown);
            }
        }
    }
    // A land of its own shows that it is there.
    b.pads.push(Pad {
        copper: Some(LayerSpan::on(TOP)),
        ..pad(PadShape::Circle, 1.0, 1.0, round(0.4))
    });
    b.pads[0].position = at(5.0, 5.0);
    b.pads[0].drill = None;
    let s = measure(&b);
    assert_eq!((s.holes.len(), s.layers[0].unknown_span), (1, 0));
    close(s.holes[0].min_ring_um, 300.0);
}

/// PV-STAT-15.2, 8.9: of two pads with one hole the largest land counts, whichever comes first.
#[test]
fn the_largest_land_of_a_hole_counts() {
    for lands in [[0.8, 1.2], [1.2, 0.8]] {
        let mut b = board(2);
        b.pads = lands
            .map(|d| pad(PadShape::Circle, d, d, round(0.4)))
            .to_vec();
        let s = measure(&b);
        assert_eq!(s.holes.len(), 2);
        close(s.holes[0].min_ring_um, 400.0);
    }
}

/// A circle of copper at the middle of the hole with a smaller one left out of it, as artwork draws the land of a hole.
fn donut(place: Point, outer: f64, inner: f64) -> Polygon {
    Polygon {
        outline: Contour::circle(place, mm(outer / 2.0)),
        holes: vec![Contour::circle(place, mm(inner / 2.0))],
    }
}

/// PV-STAT-15.2: a land that is drawn as a ring inside which the drill takes the rest is the same as a full one.
#[test]
fn a_land_drawn_as_a_ring_is_a_full_one() {
    for inner in [0.0, 0.5, 0.9] {
        let own = with_pad(pad(
            PadShape::Custom {
                polygons: vec![donut(Point::ZERO, 1.6, inner)],
            },
            1.6,
            1.6,
            round(0.9),
        ));
        let mut b = board(2);
        b.graphics.push(Graphic {
            shape: Shape::Polygon(donut(at(10.0, 10.0), 1.6, inner)),
            ..area(TOP, rect(0.0, 0.0, 1.0, 1.0))
        });
        b.fabrication.lands = vec![LandRecord {
            function: Some(LandFunction::ThroughHole),
            ..LandRecord::new(Owner::Graphic(0))
        }];
        b.holes.push(hole(10.0, 10.0, round(0.9)));
        for row in [own, first(&b)] {
            assert_eq!((row.state, row.breakout), (HoleLand::Identified, None));
            close(row.min_ring_um, 350.0);
            close(row.max_ring_um, 350.0);
        }
    }
    // The wall of a slot takes the inside away too, and plating makes the finished hole smaller than it.
    let mut b = board(2);
    b.plating.hole_wall = Some(mm(0.025));
    b.graphics.push(Graphic {
        shape: Shape::Polygon(Polygon {
            outline: rect(8.0, 9.0, 4.0, 2.0),
            holes: vec![rect(9.5, 9.6, 1.0, 0.8)],
        }),
        ..area(TOP, rect(0.0, 0.0, 1.0, 1.0))
    });
    b.fabrication.lands = vec![LandRecord::new(Owner::Graphic(0))];
    b.holes.push(hole(
        10.0,
        10.0,
        Drill {
            slot_length: Some(mm(2.0)),
            ..round(0.8)
        },
    ));
    close(first(&b).min_ring_um, 600.0);

    // A cavity that the hole does not fill is there, and the hole does not meet the copper.
    let wide = pad(
        PadShape::Custom {
            polygons: vec![donut(Point::ZERO, 1.6, 1.2)],
        },
        1.6,
        1.6,
        round(0.9),
    );
    assert_eq!(with_pad(wide).breakout, Some(Breakout::Complete));
}
