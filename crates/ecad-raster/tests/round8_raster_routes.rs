//! Return path: how tracks join into routes, unconnected pins and repeated layers.

mod round8_raster_common;

use std::collections::BTreeSet;

use ecad_model::Layer;
use ecad_model::board::{Drill, Net, Pad, PadKind};
use ecad_model::geometry::{Point, Shape, Size, mm};
use ecad_model::layer::LayerSpan;
use ecad_raster::FrameSpec;
use ecad_raster::checks::{GapKind, ReturnPathRequest, return_path};
use round8_raster_common::{base, check, track, via, window, zone};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
const PLANE: [f64; 4] = [1.0, 1.0, 39.0, 19.0];

fn kinds(gaps: &[ecad_raster::checks::Gap]) -> Vec<GapKind> {
    gaps.iter().map(|g| g.kind).collect()
}

/// RA8-7: KiCad names the net of an unconnected pin after the pin.
#[test]
fn an_unconnected_pin_is_no_return_path() {
    let mut b = base(&["GND", "SIG", "unconnected-(J1-GND-Pad3)"]);
    b.zones.push(zone(BOTTOM, 0, PLANE));
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    b.vias.push(via(20.0, 10.0, 1));
    b.vias.push(via(30.0, 15.0, 0));
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        position: Point::from_mm(21.0, 12.0),
        size: Size::new(mm(1.5), mm(1.5)),
        drill: Some(Drill {
            diameter: mm(0.8),
            plated: true,
            ..Drill::default()
        }),
        net: Some(2),
        ..Pad::default()
    });
    let find = |b: &ecad_model::Board| {
        let r = check(b, &[1], FrameSpec::default());
        assert_eq!(r.reference_nets.len(), 1, "{:?}", r.reference_nets);
        r.vias[0].nearest_return.clone().unwrap()
    };
    let near = find(&b);
    assert_eq!((near.via, near.net.id), (Some(1), 0));
    b.nets[2].name = "unconnected-(U1-PA0/GND-Pad3)".into();
    assert_eq!(find(&b).via, Some(1));
    // Copper poured with such a net is no power plane either.
    b.zones[0].net = Some(2);
    let r = check(&b, &[1], FrameSpec::default());
    assert_eq!(r.pairs[0].reference_nets[0].id, 0);
    // A net named after a ground pin that is connected still counts.
    b.nets[2] = Net {
        name: "Net-(U1-AGND)".into(),
        class: None,
    };
    let r = check(&b, &[1], FrameSpec::default());
    assert_eq!(r.vias[0].nearest_return.as_ref().unwrap().pad, Some(0));
}

/// RA8-11: a joint holds wherever its ends fall on the grid.
#[test]
fn ends_a_nanometre_apart_join() {
    let mut b = base(&["GND", "SIG"]);
    for r in [[1.0, 1.0, 14.0, 19.0], [16.0, 1.0, 39.0, 19.0]] {
        b.zones.push(zone(BOTTOM, 0, r));
    }
    // x = 15.0025 mm is a cell boundary of a 5 µm grid.
    for (apart, routes) in [
        (-2_000, 1),
        (-1, 1),
        (0, 1),
        (1, 1),
        (2_000, 1),
        (20_000, 2),
    ] {
        b.tracks = vec![
            track(TOP, 1, [5.0, 10.0], [15.0025, 10.0]),
            track(TOP, 1, [15.0025, 10.0], [35.0, 10.0]),
        ];
        if let Shape::Line { start, .. } = &mut b.tracks[1].shape {
            start.x -= apart;
        }
        let r = check(&b, &[1], FrameSpec::default());
        let p = &r.pairs[0];
        assert_eq!(p.routes.len(), routes, "{apart} nm: {:?}", p.routes);
        assert_eq!(p.nets[0].splits, usize::from(routes == 1), "{apart} nm");
    }
}

/// RA8-13: a layer named twice is checked once.
#[test]
fn repeated_layers_are_checked_once() {
    let mut b = base(&["GND", "SIG"]);
    b.zones.push(zone(BOTTOM, 0, PLANE));
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    let r = return_path(
        &b,
        &ReturnPathRequest {
            nets: BTreeSet::from([1]),
            signal_layers: Some(vec![TOP, TOP]),
            reference_layers: Some(vec![BOTTOM, BOTTOM]),
            ..ReturnPathRequest::default()
        },
    )
    .unwrap();
    assert_eq!((r.pairs.len(), r.images.len()), (1, 1));
}

/// RA8-14: a route ends at a pad or via of its net.
#[test]
fn routes_end_at_pads_and_vias() {
    let mut b = base(&["GND", "SIG"]);
    b.zones.push(zone(BOTTOM, 0, [1.0, 1.0, 15.0, 19.0]));
    b.zones.push(zone(BOTTOM, 0, [25.0, 1.0, 39.0, 19.0]));
    for (x0, x1) in [(5.0, 16.0), (16.0, 24.0), (24.0, 35.0)] {
        b.tracks.push(track(TOP, 1, [x0, 10.0], [x1, 10.0]));
    }
    let routes = |b: &ecad_model::Board| {
        let r = check(b, &[1], FrameSpec::default());
        let mut out: Vec<_> = r.pairs[0]
            .routes
            .iter()
            .map(|r| (r.tracks.clone(), kinds(&r.gaps)))
            .collect();
        out.sort_by_key(|r| *r.0.iter().min().unwrap());
        out
    };
    assert_eq!(routes(&b), [(vec![0, 1, 2], vec![GapKind::Split])]);
    b.vias.push(via(16.0, 10.0, 1));
    b.vias.push(via(24.0, 10.0, 1));
    let want = [
        (vec![0], vec![GapKind::EndsOff]),
        (vec![1], vec![GapKind::NoPlane]),
        (vec![2], vec![GapKind::EndsOff]),
    ];
    assert_eq!(routes(&b), want);
    // The same routes whatever part of the board is looked at.
    let r = check(&b, &[1], window(Some([18.0, 9.0, 4.0, 2.0])));
    assert_eq!(r.pairs[0].routes.len(), 3);

    // A short piece inside a pad stays with the route that enters the pad.
    b.vias.clear();
    b.tracks = vec![
        track(TOP, 1, [5.0, 10.0], [10.0, 10.0]),
        track(TOP, 1, [10.0, 10.0], [10.4, 10.2]),
        track(TOP, 1, [10.4, 10.2], [14.0, 10.2]),
    ];
    b.pads.push(Pad {
        kind: PadKind::Smd,
        position: Point::from_mm(10.2, 10.1),
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(LayerSpan { from: TOP, to: TOP }),
        net: Some(1),
        ..Pad::default()
    });
    assert_eq!(routes(&b).len(), 2, "{:?}", routes(&b));
    // A pad of another net does not cut the route.
    b.pads[0].net = Some(0);
    assert_eq!(routes(&b).len(), 1);
}
