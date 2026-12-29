//! Copper coverage, boundaries, pieces and conductors of boards small enough to work out by hand
//! (`specs/STATISTICS-COPPER.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{
    Drill, EdgeContour, Graphic, Hole, NetId, Pad, PadShape, PlatedEdge, Track, Via,
};
use ecad_model::fabrication::{Evidence, HoleRecord, LandRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::statistics::copper::{CopperIslands, CopperLayer, CopperStatistics};
use ecad_model::statistics::{DetailOptions, Measurements, StatisticsOptions};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

/// A board of 20 mm by 10 mm with two copper layers.
fn board() -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 20.0, 10.0)],
        ..Board::new(2)
    }
}

fn area(x: f64, y: f64, w: f64, h: f64) -> Graphic {
    Graphic {
        filled: true,
        ..Graphic::new(
            TOP,
            Shape::Polygon(Polygon::simple(rect(x, y, w, h))),
            Stroke::default(),
        )
    }
}

fn line(from: Point, to: Point) -> Shape {
    Shape::Line {
        start: from,
        end: to,
    }
}

fn stroke(shape: Shape, width: f64, net: Option<NetId>) -> Graphic {
    let stroke = Stroke {
        width: mm(width),
        ..Stroke::default()
    };
    Graphic {
        net,
        ..Graphic::new(TOP, shape, stroke)
    }
}

fn hole(x: f64, y: f64, plated: bool) -> Hole {
    Hole {
        position: at(x, y),
        drill: Drill {
            diameter: mm(0.5),
            plated,
            ..Drill::default()
        },
        ..Hole::default()
    }
}

fn statistics(board: &Board) -> CopperStatistics {
    Measurements::new(board, &StatisticsOptions::default()).copper(&DetailOptions::default())
}

fn top(board: &Board) -> CopperLayer {
    statistics(board).layers.remove(0)
}

fn codes(statistics: &CopperStatistics) -> Vec<(&str, Option<u32>)> {
    let notes = statistics.notes.iter();
    notes
        .map(|n| {
            let code = n.code.strip_prefix("model.statistics.");
            (code.expect("a code of the statistics"), n.count)
        })
        .collect()
}

#[track_caller]
fn close(value: impl Into<Option<f64>>, expected: f64) {
    let value = value.into().expect("a value");
    assert!((value - expected).abs() < 2e-3, "{value} is not {expected}");
}

/// PV-STAT-11.1, 11.2: shares of the drilled board, and the boundary with the walls of holes.
#[test]
fn copper_has_a_share_of_the_board_and_a_boundary() {
    let mut b = board();
    b.graphics.push(area(1.0, 1.0, 4.0, 3.0));
    b.graphics.push(area(4.0, 1.0, 4.0, 3.0));
    b.holes.push(hole(2.0, 2.0, true));
    b.holes.push(hole(15.0, 5.0, false));
    let layer = top(&b);
    let drill = PI * 0.0625;
    close(layer.copper_mm2, 21.0 - drill);
    let percent = (21.0 - drill) / (200.0 - 2.0 * drill) * 100.0;
    close(layer.copper_percent, percent);
    close(layer.free_percent, 100.0 - percent);
    let boundary = 20.0 + PI * 0.5;
    close(layer.boundary_mm, boundary);
    close(layer.boundary_mm_per_mm2, boundary / 200.0);
}

/// PV-STAT-11.3, 11.4: a piece with a land or a plated hole to another layer is no island, and one with an unplated
/// hole is.
#[test]
fn islands_have_neither_a_land_nor_a_plated_hole() {
    let mut b = board();
    b.graphics.push(area(1.0, 1.0, 2.0, 2.0));
    b.vias.push(Via::new(at(2.0, 2.0), mm(0.8), mm(0.4)));
    b.pads.push(Pad {
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        position: at(6.0, 2.0),
        copper: Some(LayerSpan { from: TOP, to: TOP }),
        ..Pad::default()
    });
    b.graphics.push(area(5.0, 1.0, 1.2, 3.0));
    b.graphics.push(area(8.0, 1.0, 3.0, 2.0));
    b.holes.push(hole(9.0, 2.0, false));
    b.graphics.push(area(12.0, 1.0, 0.5, 0.5));
    let layer = top(&b);
    assert_eq!((layer.regions, layer.undecided_regions), (Some(4), 0));
    let islands = layer.islands.expect("known lands");
    assert_eq!(islands.count, 2);
    let large = 6.0 - PI * 0.0625;
    close(islands.total_mm2, large + 0.25);
    let [smallest, largest] = [islands.smallest_mm2, islands.largest_mm2].map(|i| i.expect("one"));
    close(smallest.value, 0.25);
    close(largest.value, large);
    assert_eq!((smallest.layer, smallest.from), (Some(TOP), smallest.to));
    let place = smallest.from;
    assert!((mm(12.0)..mm(12.5)).contains(&place.x) && (mm(1.0)..mm(1.5)).contains(&place.y));
}

/// PV-STAT-11.4: a hole that ends on the layer joins nothing, and a capped one joins the copper over it.
#[test]
fn only_a_hole_to_another_layer_joins() {
    let mut b = board();
    b.pads.push(Pad::default());
    b.graphics.push(area(1.0, 1.0, 2.0, 2.0));
    b.graphics.push(area(5.0, 1.0, 2.0, 2.0));
    b.holes.push(Hole {
        span: Some(LayerSpan { from: TOP, to: TOP }),
        ..hole(2.0, 2.0, true)
    });
    let mut capped = hole(6.0, 2.0, true);
    (capped.protection.filled, capped.protection.capped) = (true, true);
    b.holes.push(capped);
    let islands = top(&b).islands.expect("known lands");
    assert_eq!(islands.count, 1);
    close(islands.total_mm2, 4.0 - PI * 0.0625);
}

/// PV-STAT-11.4, 11.11: copper that only an uncertain hole joins is reported apart from islands, whatever its nets are.
#[test]
fn an_uncertain_hole_makes_an_uncertain_island() {
    for nets in [[None; 2], [Some(0); 2], [Some(0), Some(1)]] {
        let mut b = board();
        b.pads.push(Pad::default());
        for (layer, net) in [TOP, Layer::BOTTOM_COPPER].into_iter().zip(nets) {
            b.graphics.push(Graphic {
                layer,
                net,
                ..area(1.0, 1.0, 2.0, 2.0)
            });
        }
        b.holes.push(hole(2.0, 2.0, true));
        let islands = |b: &Board| {
            let layers = statistics(b).layers.into_iter();
            let counts = layers.map(|l| {
                let count = |i: Option<CopperIslands>| i.expect("known lands").count;
                assert_eq!(l.undecided_regions, count(l.uncertain_islands.clone()));
                (count(l.islands), count(l.uncertain_islands))
            });
            counts.collect::<Vec<_>>()
        };
        assert_eq!(islands(&b), [(0, 0); 2]);
        b.holes[0].drill.plated = false;
        assert_eq!(islands(&b), [(1, 0); 2]);
        b.fabrication.holes.push(HoleRecord::new(Owner::Hole(0)));
        for usual in [true, false] {
            b.holes[0].drill.plated = usual;
            assert_eq!(islands(&b), [(0, 1); 2]);
            let island = top(&b).uncertain_islands.expect("known lands");
            close(island.total_mm2, 4.0 - PI * 0.0625);
        }
        // A finished diameter below that of the tool shows the plating.
        b.holes[0].drill.plated = true;
        b.fabrication.holes[0].finished = Some(mm(0.4));
        assert_eq!(islands(&b), [(0, 0); 2]);
    }
}

/// PV-STAT-11.4, 11.11: a back drill takes the wall that joins a piece, a plated edge joins one, and unknown layers make
/// it uncertain.
#[test]
fn islands_follow_the_joins_of_the_networks() {
    let mut b = Board::new(4);
    b.outlines = board().outlines;
    b.pads.push(Pad::default());
    b.graphics.push(area(1.0, 1.0, 2.0, 2.0));
    b.holes.push(hole(2.0, 2.0, true));
    let counts = |b: &Board| {
        let layer = top(b);
        (layer.islands.map(|i| i.count), layer.undecided_regions)
    };
    assert_eq!(counts(&b), (Some(0), 0));
    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    });
    assert_eq!(counts(&b), (Some(0), 1));
    b.fabrication.holes.clear();
    b.holes.push(Hole {
        span: Some(LayerSpan { from: TOP, to: TOP }),
        ..hole(2.0, 2.0, false)
    });
    b.holes[1].drill.diameter = mm(0.7);
    assert_eq!(counts(&b), (Some(1), 0));
    b.graphics.push(area(1.0, 0.0, 1.0, 1.5));
    b.plated_edges.push(PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some([at(0.5, 0.0), at(3.0, 0.0)]),
        net: None,
        span: LayerSpan::THROUGH,
        thickness: None,
    });
    assert_eq!(counts(&b), (Some(0), 0));
}

/// PV-STAT-11.5: artwork alone does not tell an island from a pad, and records of lands do.
#[test]
fn islands_are_unknown_without_lands() {
    let mut b = board();
    b.graphics.push(area(1.0, 1.0, 2.0, 2.0));
    b.graphics.push(area(5.0, 1.0, 2.0, 2.0));
    b.graphics.push(area(9.0, 1.0, 2.0, 2.0));
    b.holes.push(hole(2.0, 2.0, true));
    let s = statistics(&b);
    let layer = &s.layers[0];
    assert_eq!((&layer.islands, layer.undecided_regions), (&None, 2));
    assert!(codes(&s).contains(&("lands-unknown", None)));

    b.fabrication.lands.push(LandRecord::new(Owner::Graphic(1)));
    let layer = top(&b);
    assert_eq!(layer.islands.expect("known lands").count, 1);
    assert_eq!(layer.undecided_regions, 0);

    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Unknown,
        ..HoleRecord::new(Owner::Hole(0))
    });
    let s = statistics(&b);
    let layer = &s.layers[0];
    assert_eq!(layer.islands.as_ref().map(|i| i.count), Some(1));
    assert_eq!(layer.undecided_regions, 1);
    assert!(codes(&s).contains(&("island-unknown", Some(1))));
}

/// PV-STAT-11.6: tracks are straight or curved, and a dot is neither.
#[test]
fn tracks_have_segments_and_a_length() {
    let mut b = board();
    let arc = Shape::Arc {
        center: at(5.0, 5.0),
        radius: mm(2.0),
        start_angle: 0.0,
        sweep: -90.0,
    };
    let shapes = [
        line(at(1.0, 1.0), at(4.0, 5.0)),
        arc,
        line(at(9.0, 9.0), at(9.0, 9.0)),
    ];
    b.tracks.extend(shapes.map(|s| Track::new(TOP, mm(0.2), s)));
    // Artwork without a net beside tracks is a drawing.
    b.graphics
        .push(stroke(line(at(12.0, 1.0), at(15.0, 1.0)), 0.2, None));
    let s = statistics(&b);
    let layer = &s.layers[0];
    let counts = (layer.straight_segments, layer.curved_segments);
    assert_eq!(counts, (Some(1), Some(1)));
    close(layer.conductor_length_mm, 5.0 + PI);
    assert_eq!(layer.unnamed_strokes, 1);
    assert_eq!(codes(&s), [("line-without-net", Some(1))]);
    assert_eq!(s.layers[1].straight_segments, Some(0));
}

/// PV-STAT-11.6, 11.7: the strokes of a fabrication file are conductors where they have a net, or where none has.
#[test]
fn strokes_are_conductors() {
    let mut b = board();
    let net = Some(0);
    let path = Shape::Polyline {
        points: vec![at(1.0, 1.0), at(4.0, 1.0), at(4.0, 3.0)],
    };
    let circle = Shape::Circle {
        center: at(8.0, 5.0),
        radius: mm(1.0),
    };
    b.graphics.push(stroke(path, 0.2, net));
    b.graphics.push(stroke(circle, 0.2, net));
    b.graphics
        .push(stroke(line(at(12.0, 1.0), at(15.0, 1.0)), 0.2, None));
    // A land drawn with a pen, erased copper and a filled area are none.
    b.graphics
        .push(stroke(line(at(12.0, 3.0), at(13.0, 3.0)), 1.0, net));
    b.fabrication.lands.push(LandRecord::new(Owner::Graphic(3)));
    b.graphics.push(Graphic {
        clear: true,
        ..stroke(line(at(1.0, 9.0), at(9.0, 9.0)), 0.2, net)
    });
    b.graphics.push(area(16.0, 1.0, 1.0, 1.0));
    let layer = top(&b);
    let counts = (layer.straight_segments, layer.curved_segments);
    assert_eq!(counts, (Some(2), Some(1)));
    close(layer.conductor_length_mm, 5.0 + 2.0 * PI);
    assert_eq!(layer.unnamed_strokes, 1);

    for graphic in &mut b.graphics {
        graphic.net = None;
    }
    let s = statistics(&b);
    assert_eq!(s.layers[0].straight_segments, Some(3));
    assert_eq!(s.layers[0].unnamed_strokes, 0);
    assert_eq!(codes(&s), [("conductors-guessed", None)]);
}

/// PV-STAT-11.8: lines side by side paint an area. Two that overlap, and tracks beside each other, do not.
#[test]
fn painted_areas_are_no_conductors() {
    let mut b = board();
    let across = |y: f64| stroke(line(at(1.0, y), at(6.0, y)), 0.2, Some(0));
    b.graphics.extend([1.0, 1.15, 1.3, 1.45].map(across));
    b.graphics.extend([4.0, 4.4, 4.8, 6.0, 6.1].map(across));
    let s = statistics(&b);
    let layer = &s.layers[0];
    let counts = (layer.straight_segments, layer.painting_strokes);
    assert_eq!(counts, (Some(5), 4));
    close(layer.conductor_length_mm, 25.0);
    assert_eq!(layer.regions, Some(5));
    assert!(codes(&s).contains(&("painted-area", Some(4))));
}

/// PV-STAT-11.7: a source that draws all copper as areas tells no conductor.
#[test]
fn conductors_are_unknown_when_all_copper_is_areas() {
    let mut b = board();
    b.graphics.push(area(1.0, 1.0, 9.0, 0.2));
    let s = statistics(&b);
    let layer = &s.layers[0];
    assert_eq!(
        (layer.straight_segments, layer.curved_segments),
        (None, None)
    );
    assert_eq!(layer.conductor_length_mm, None);
    assert!(codes(&s).contains(&("conductors-unknown", None)));
}

/// PV-STAT-11.1, 11.9: no outline gives no share, a plane without an edge gives nothing, and an empty layer gives 0.
#[test]
fn what_cannot_be_measured_is_unknown() {
    let empty = top(&board());
    assert_eq!(
        (empty.copper_percent, empty.free_percent),
        (Some(0.0), Some(100.0))
    );
    assert_eq!((empty.boundary_mm, empty.regions), (Some(0.0), Some(0)));
    assert_eq!(empty.islands.expect("no copper at all").count, 0);

    let mut b = Board::new(3);
    b.graphics.push(area(1.0, 1.0, 2.0, 2.0));
    b.negative_planes.push(Layer::Copper(1));
    let s = statistics(&b);
    let outer = &s.layers[0];
    assert_eq!((outer.copper_mm2, outer.regions), (Some(4.0), Some(1)));
    assert_eq!(
        (outer.copper_percent, outer.boundary_mm_per_mm2),
        (None, None)
    );
    let plane = &s.layers[1];
    assert_eq!((plane.copper_mm2, plane.boundary_mm), (None, None));
    assert_eq!((plane.regions, &plane.islands), (None, &None));
    let codes = codes(&s);
    assert!(codes.contains(&("no-outline", None)) && codes.contains(&("endless-plane", None)));

    let nothing = statistics(&Board::default());
    assert!(nothing.layers.iter().all(|l| l.copper_mm2 == Some(0.0)));
}

/// PV-STAT-11.10: the statistics are saved and read back as JSON.
#[cfg(feature = "serde")]
#[test]
fn copper_statistics_are_saved_as_json() {
    let mut b = board();
    b.graphics.push(area(1.0, 1.0, 2.0, 2.0));
    b.pads.push(Pad::default());
    let s = statistics(&b);
    assert_eq!(s.layers[0].islands.as_ref().map(|i| i.count), Some(1));
    let json = serde_json::to_string(&s).expect("JSON");
    let read: CopperStatistics = serde_json::from_str(&json).expect("statistics");
    assert_eq!(read, s);
}
