//! Checks on copper that is drawn as graphics, as every Gerber file has it.

#[path = "round8_raster_common/mod.rs"]
mod common;

use std::collections::BTreeSet;

use common::{base, check, graphic, track, via, zone};
use ecad_model::board::{Component, Graphic};
use ecad_model::geometry::{Contour, Point, Polygon, Shape};
use ecad_model::{Board, Layer};
use ecad_raster::FrameSpec;
use ecad_raster::checks::{
    CrosstalkRequest, GapKind, NetRef, ReturnPathRequest, crosstalk, return_path,
};

/// A line of copper from `a` to `b` of `net`, 0.4 mm wide.
fn stroke(layer: Layer, net: usize, a: [f64; 2], b: [f64; 2]) -> Graphic {
    let line = Shape::Line {
        start: Point::from_mm(a[0], a[1]),
        end: Point::from_mm(b[0], b[1]),
    };
    Graphic {
        net: Some(net),
        ..graphic(layer, line, 0.4, None)
    }
}

/// A filled rectangle `[x0, y0, x1, y1]` of copper with an outline 0.2 mm wide.
fn area(layer: Layer, net: usize, [x0, y0, x1, y1]: [f64; 4]) -> Graphic {
    let ring = Contour::rect(Point::from_mm(x0, y0), Point::from_mm(x1, y1));
    Graphic {
        net: Some(net),
        filled: true,
        ..graphic(layer, Shape::Polygon(Polygon::simple(ring)), 0.2, None)
    }
}

fn names(nets: &[NetRef]) -> Vec<&str> {
    nets.iter().map(|n| n.name.as_str()).collect()
}

fn coupled(b: &Board, request: &CrosstalkRequest) -> (usize, Vec<String>) {
    let r = crosstalk(b, request).unwrap();
    let missed = names(&r.not_checked).into_iter().map(str::to_owned);
    (r.total, missed.collect())
}

/// Two nets drawn over each other as strokes, without a track.
fn drawn_board() -> Board {
    let mut b = base(&["CLK", "DATA", "GND"]);
    let ends = ([5.0, 10.0], [35.0, 10.0]);
    b.graphics = vec![
        stroke(Layer::TOP_COPPER, 0, ends.0, ends.1),
        stroke(Layer::BOTTOM_COPPER, 1, ends.0, ends.1),
    ];
    b
}

/// PV-RAST-3.3: traces that are drawn as strokes are compared like tracks. Filled areas are
/// not, nor the line around them, and the report names their nets.
#[test]
fn strokes_with_a_net_are_compared_like_tracks() {
    let mut b = drawn_board();
    let all = CrosstalkRequest::default();
    assert_eq!(coupled(&b, &all), (1, vec![]));
    b.graphics
        .push(area(Layer::BOTTOM_COPPER, 2, [2.0, 2.0, 38.0, 8.0]));
    b.graphics
        .push(stroke(Layer::TOP_COPPER, 0, [20.0, 10.0], [20.0, 1.0]));
    assert_eq!(coupled(&b, &all), (1, vec!["GND".to_owned()]));
}

/// PV-RAST-3.12: a net that is asked for and has nothing that the check compares is named.
#[test]
fn crosstalk_names_the_nets_it_did_not_check() {
    let mut b = drawn_board();
    let of = |nets: &[usize], layers| CrosstalkRequest {
        nets: Some(nets.iter().copied().collect()),
        layers,
        ..CrosstalkRequest::default()
    };
    // Without any copper, or with pads and vias alone.
    b.vias.push(via(20.0, 15.0, 2));
    assert_eq!(coupled(&b, &of(&[0, 2], None)), (1, vec!["GND".to_owned()]));
    // Every net that has a run is looked at without being asked for: a lone via has none.
    assert_eq!(coupled(&b, &CrosstalkRequest::default()), (1, vec![]));
    // One layer has no neighbour, so nothing on it is compared.
    b.copper_layer_count = 1;
    b.graphics.truncate(1);
    b.vias.clear();
    assert_eq!(
        coupled(&b, &CrosstalkRequest::default()),
        (0, vec!["CLK".to_owned()])
    );
}

/// PV-RAST-3.12: a return path follows tracks. A net without any on the layers is named and
/// does not read as a net without a problem.
#[test]
fn a_return_path_names_the_nets_without_tracks() {
    let mut b = drawn_board();
    let r = check(&b, &[0], FrameSpec::default());
    assert_eq!((r.pairs.len(), names(&r.not_checked)), (0, vec!["CLK"]));
    b.tracks
        .push(track(Layer::TOP_COPPER, 1, [5.0, 5.0], [35.0, 5.0]));
    let r = check(&b, &[0, 1], FrameSpec::default());
    assert_eq!((r.pairs.len(), names(&r.not_checked)), (1, vec!["CLK"]));
    // On a layer without tracks of the net nothing is measured either.
    let bottom = ReturnPathRequest {
        nets: BTreeSet::from([1]),
        signal_layers: Some(vec![Layer::BOTTOM_COPPER]),
        ..ReturnPathRequest::default()
    };
    let r = return_path(&b, &bottom).unwrap();
    assert_eq!(names(&r.not_checked), ["DATA"]);
}

/// PV-RAST-3.2: a plane is one however it is stored: as a zone or as a filled polygon.
#[test]
fn a_filled_polygon_is_a_plane_like_a_zone() {
    let mut poured = base(&["GND", "VCC", "SIG"]);
    poured
        .tracks
        .push(track(Layer::TOP_COPPER, 2, [5.0, 10.0], [35.0, 10.0]));
    let mut drawn = poured.clone();
    let plane = [1.0, 1.0, 39.0, 19.0];
    poured.zones.push(zone(Layer::BOTTOM_COPPER, 1, plane));
    let mut polygon = area(Layer::BOTTOM_COPPER, 1, plane);
    polygon.stroke.width = -1;
    drawn.graphics.push(polygon);
    let [a, b] = [&poured, &drawn].map(|b| check(b, &[2], FrameSpec::default()));
    assert_eq!(names(&b.pairs[0].reference_nets), ["VCC"]);
    assert_eq!(a.pairs, b.pairs);
    // Copper of a part, such as an antenna, is no plane.
    drawn.graphics[0].component = Some(0);
    drawn.components.push(Component::default());
    let r = check(&drawn, &[2], FrameSpec::default());
    assert_eq!(names(&r.pairs[0].reference_nets), ["GND"]);
    let bare = &r.pairs[0].nets[0];
    assert!(bare.covered_pct.is_sign_positive(), "{bare:?}");
    assert_eq!(r.pairs[0].routes[0].gaps[0].kind, GapKind::NoPlane);
}
