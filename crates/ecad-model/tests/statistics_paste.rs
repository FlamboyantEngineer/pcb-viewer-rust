//! Apertures of the paste stencil and what they cover, by hand (`specs/STATISTICS-PASTE.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{Drill, Graphic, Hole, Pad, PadKind, PadShape, Via};
use ecad_model::fabrication::{LandFunction, LandRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side};
use ecad_model::statistics::paste::{PasteSide, PasteStatistics};
use ecad_model::statistics::{
    DetailOptions, Located, Measurements, MinimumState, StatisticsOptions,
};
use ecad_model::{Board, Diagnostic, Owner};

const TOP: Layer = Layer::TOP_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

fn area(layer: Layer, contour: Contour) -> Graphic {
    Graphic {
        filled: true,
        ..Graphic::new(
            layer,
            Shape::Polygon(Polygon::simple(contour)),
            Stroke {
                width: -1,
                ..Stroke::default()
            },
        )
    }
}

fn dot(layer: Layer, x: f64, y: f64, diameter: f64) -> Graphic {
    let ring = Shape::Circle {
        center: at(x, y),
        radius: mm(diameter / 2.0),
    };
    Graphic {
        filled: true,
        ..Graphic::new(layer, ring, Stroke::default())
    }
}

fn hole(position: Point, drill: Drill) -> Hole {
    Hole {
        position,
        drill,
        ..Hole::default()
    }
}

#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 1e-2, "{value} is not {expected}");
}

#[track_caller]
fn measured(value: Option<&Located>, expected: f64) -> [Point; 2] {
    let found = value.expect("a place");
    close(found.value, expected);
    [found.from, found.to]
}

fn codes(notes: &[Diagnostic]) -> Vec<(&str, Option<u32>)> {
    notes.iter().map(|n| (n.code.as_str(), n.count)).collect()
}

const PASTE: Layer = Layer::SolderPaste(Side::Top);

/// A board of 20 mm by 10 mm with a paste layer on top.
fn board() -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 20.0, 10.0)],
        layers: vec![LayerInfo::new(PASTE, "paste")],
        ..Board::new(2)
    }
}

fn of(board: &Board) -> PasteStatistics {
    Measurements::new(board, &StatisticsOptions::default()).paste(&DetailOptions::default())
}

#[track_caller]
fn top(board: &Board) -> PasteSide {
    of(board).sides[0].clone().expect("paste on top")
}

/// A square surface pad whose aperture is larger by `margin` on every side.
fn pad(x: f64, size: f64, margin: f64) -> Pad {
    Pad {
        shape: PadShape::Rect,
        size: Size::new(mm(size), mm(size)),
        position: at(x, 5.0),
        copper: Some(LayerSpan { from: TOP, to: TOP }),
        paste: [true, false],
        paste_margin: Some(mm(margin)),
        ..Pad::default()
    }
}

fn land(owner: Owner, function: LandFunction) -> LandRecord {
    LandRecord {
        function: Some(function),
        ..LandRecord::new(owner)
    }
}

/// PV-STAT-24.1, 24.2, 24.3: apertures as drawn, with their widths and the space between them.
#[test]
fn apertures_have_areas_widths_and_spacing() {
    let mut b = board();
    b.graphics.push(area(PASTE, rect(2.0, 2.0, 1.0, 2.0)));
    b.graphics.push(area(PASTE, rect(3.25, 2.0, 0.5, 2.0)));
    // Two that overlap are one, and one beside the board does not count.
    b.graphics.push(area(PASTE, rect(8.0, 2.0, 2.0, 1.0)));
    b.graphics.push(area(PASTE, rect(9.0, 2.0, 2.0, 1.0)));
    b.graphics.push(area(PASTE, rect(30.0, 2.0, 0.1, 1.0)));
    // Half of this one is beside the board. It counts whole, and covers with its other half.
    b.graphics.push(area(PASTE, rect(19.0, 7.0, 2.0, 1.0)));
    let s = top(&b);
    assert_eq!(s.aperture_count, 4);
    let areas = s.aperture_areas_mm2.unwrap();
    close(areas.min, 1.0);
    close(areas.max, 3.0);
    close(s.aperture_perimeter_mm, 6.0 + 5.0 + 8.0 + 6.0);
    measured(s.aperture_widths.narrowest_um.as_ref(), 500.0);
    let [from, to] = measured(s.min_spacing_um.as_ref(), 250.0);
    assert_eq!(from.x.abs_diff(to.x), mm(0.25).unsigned_abs());
    close(s.covered_mm2, 2.0 + 1.0 + 3.0 + 1.0);
    close(s.uncovered_mm2.unwrap(), 193.0);
    close(s.covered_percent.unwrap(), 3.5);
    close(s.uncovered_percent.unwrap(), 96.5);
}

/// PV-STAT-24.2: an open hole under paste is not covered, and not part of the face.
#[test]
fn paste_over_a_hole_does_not_cover() {
    let mut b = board();
    b.graphics.push(dot(PASTE, 5.0, 5.0, 2.0));
    b.holes.push(hole(
        at(5.0, 5.0),
        Drill {
            diameter: mm(1.0),
            ..Drill::default()
        },
    ));
    let s = top(&b);
    close(s.covered_mm2, PI * 0.75);
    close(s.uncovered_mm2.unwrap(), 200.0 - PI);
    close(s.aperture_areas_mm2.unwrap().max, PI);
}

/// PV-STAT-24.5, 24.6: the size of apertures to pads, and the part of each pad under paste.
#[test]
fn paste_is_compared_with_each_pad() {
    let mut b = board();
    b.pads.push(pad(2.0, 1.0, 0.0));
    b.pads.push(pad(5.0, 1.0, -0.1));
    // Larger than its pad: 1.44 mm2, of which 0.44 mm2 is beside it.
    b.pads.push(pad(8.0, 1.0, 0.1));
    // A thermal pad with four windows of 0.25 mm2 each.
    b.pads.push(Pad {
        paste: [false; 2],
        ..pad(12.0, 2.0, 0.0)
    });
    for (x, y) in [(11.2, 4.2), (12.3, 4.2), (11.2, 5.3), (12.3, 5.3)] {
        b.graphics.push(area(PASTE, rect(x, y, 0.5, 0.5)));
    }
    b.pads.push(Pad {
        paste: [false; 2],
        ..pad(16.0, 1.0, 0.0)
    });
    b.graphics.push(area(PASTE, rect(18.0, 1.0, 1.0, 1.0)));
    b.fabrication.lands = vec![land(Owner::Pad(3), LandFunction::Thermal)];
    let s = of(&b);
    assert_eq!(codes(&s.notes), [("model.statistics.no-paste", None)]);
    let pads = s.sides[0].clone().unwrap().pads.unwrap();
    assert_eq!((pads.surface_pads, pads.without_paste), (5, 1));
    assert_eq!(pads.apertures_without_pad, 1);
    close(pads.outside_pads_mm2, 1.44);
    let expected = [
        (1, 100.0, 100.0),
        (1, 64.0, 64.0),
        (1, 144.0, 100.0),
        (4, 25.0, 25.0),
        (0, 0.0, 0.0),
    ];
    assert_eq!(pads.pads.len(), expected.len());
    for (row, (apertures, ratio, overlap)) in pads.pads.iter().zip(expected) {
        assert_eq!(row.apertures, apertures, "{row:?}");
        close(row.ratio_percent, ratio);
        close(row.overlap_percent, overlap);
    }
    close(pads.apertures_per_pad.unwrap().mean, 1.4);
    let ratio = pads.ratio_percent.unwrap();
    assert_eq!(ratio.count, 4);
    close(ratio.max, 144.0);
    close(pads.overlap_percent.unwrap().min, 25.0);
    let thermal = pads.thermal_ratio_percent.unwrap();
    assert_eq!(thermal.count, 1);
    close(thermal.mean, 25.0);
    close(pads.thermal_overlap_percent.unwrap().mean, 25.0);
}

/// PV-STAT-24.5: an aperture over two pads is shared out by its area on each.
#[test]
fn an_aperture_over_two_pads_is_shared() {
    let mut b = board();
    b.pads.push(Pad {
        paste: [false; 2],
        ..pad(3.0, 2.0, 0.0)
    });
    b.pads.push(Pad {
        paste: [false; 2],
        ..pad(6.0, 2.0, 0.0)
    });
    // 1.5 mm on the first, 1 mm between them and 0.5 mm on the second.
    b.graphics.push(area(PASTE, rect(2.5, 4.5, 3.0, 1.0)));
    let pads = top(&b).pads.unwrap();
    close(pads.pads[0].aperture_mm2, 2.25);
    close(pads.pads[1].aperture_mm2, 0.75);
    close(pads.pads[0].overlap_mm2, 1.5);
    close(pads.outside_pads_mm2, 1.0);
    assert_eq!((pads.without_paste, pads.apertures_without_pad), (0, 0));
}

/// PV-STAT-24.4: vias, leads in holes, contacts, test points and fiducials are not missing paste.
#[test]
fn only_surface_pads_can_miss_paste() {
    let mut b = board();
    let bare = |x| Pad {
        paste: [false; 2],
        ..pad(x, 1.0, 0.0)
    };
    b.pads.push(bare(1.0));
    b.pads.push(Pad {
        kind: PadKind::Connector,
        ..bare(3.0)
    });
    b.pads.push(bare(5.0));
    b.pads.push(bare(7.0));
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        copper: Some(LayerSpan::THROUGH),
        drill: Some(Drill {
            diameter: mm(0.5),
            plated: true,
            ..Drill::default()
        }),
        ..bare(9.0)
    });
    b.vias.push(Via::new(at(11.0, 5.0), mm(0.8), mm(0.4)));
    b.fabrication.lands = vec![
        land(Owner::Pad(2), LandFunction::Test),
        land(Owner::Pad(3), LandFunction::Fiducial),
    ];
    let pads = top(&b).pads.unwrap();
    assert_eq!((pads.surface_pads, pads.without_paste), (1, 1));
    assert_eq!(pads.pads.len(), 1);
    // A lead in a hole that gets paste is listed and is not a surface pad.
    b.graphics.push(area(PASTE, rect(8.5, 4.5, 1.0, 1.0)));
    let pads = top(&b).pads.unwrap();
    assert_eq!((pads.surface_pads, pads.pads.len()), (1, 2));
    assert_eq!(pads.pads[1].owner, Owner::Pad(4));
}

/// PV-STAT-24.4: flashes are pads where the reader says so, and one around a hole is not a surface pad.
#[test]
fn flashes_of_a_fabrication_file_are_pads_by_record() {
    let mut b = board();
    b.graphics.push(dot(TOP, 3.0, 5.0, 1.0));
    b.graphics.push(dot(TOP, 6.0, 5.0, 1.0));
    b.graphics.push(dot(PASTE, 3.0, 5.0, 0.8));
    b.holes.push(hole(
        at(6.0, 5.0),
        Drill {
            diameter: mm(0.5),
            plated: true,
            ..Drill::default()
        },
    ));
    let s = of(&b);
    assert_eq!(s.sides[0].as_ref().unwrap().pads, None);
    let expected = [
        ("model.statistics.unknown-lands", None),
        ("model.statistics.no-paste", None),
    ];
    assert_eq!(codes(&s.notes), expected);

    b.fabrication.lands = [0, 1].map(|i| LandRecord::new(Owner::Graphic(i))).to_vec();
    let s = of(&b);
    let pads = s.sides[0].clone().unwrap().pads.unwrap();
    assert_eq!((pads.surface_pads, pads.without_paste), (1, 0));
    close(pads.pads[0].ratio_percent, 64.0);
    assert_eq!(codes(&s.notes)[0].0, "model.statistics.unknown-functions");
}

/// PV-STAT-24.7: no paste layer is not the same as pads without paste.
#[test]
fn a_missing_paste_layer_is_unknown() {
    let mut b = Board::new(2);
    assert_eq!(of(&b).sides, [None, None]);
    b.pads.push(Pad {
        paste: [false; 2],
        ..pad(3.0, 1.0, 0.0)
    });
    assert_eq!(of(&b).sides, [None, None]);
    // The paste of a pad is enough to know the side. Without an outline there is no rest of the face.
    b.pads.push(pad(6.0, 1.0, 0.0));
    let s = of(&b);
    let side = s.sides[0].clone().unwrap();
    close(side.covered_mm2, 1.0);
    assert_eq!((side.uncovered_mm2, side.covered_percent), (None, None));
    assert_eq!(side.pads.unwrap().without_paste, 1);
    assert_eq!(s.sides[1], None);
    assert_eq!(
        codes(&s.notes).last(),
        Some(&("model.statistics.no-outline", None))
    );

    let none = top(&board());
    assert_eq!((none.aperture_count, none.min_spacing_um), (0, None));
    close(none.uncovered_mm2.unwrap(), 200.0);
}

/// PV-STAT-24.7: saved as JSON and read back.
#[cfg(feature = "serde")]
#[test]
fn paste_statistics_are_saved_as_json() {
    let mut b = board();
    b.pads.push(pad(3.0, 1.0, -0.05));
    let json = serde_json::to_string(&of(&b)).unwrap();
    let back: PasteStatistics = serde_json::from_str(&json).unwrap();
    assert_eq!(serde_json::to_string(&back).unwrap(), json);
}

/// PV-STAT-24.4: a land is around a hole when the centre of the hole lies in it, in its middle or not.
#[test]
fn a_land_with_its_hole_at_one_end_is_no_surface_pad() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(5.0, 5.0, 3.0, 1.5)));
    b.graphics.push(area(TOP, rect(10.0, 5.0, 3.0, 1.5)));
    for i in 0..2 {
        b.fabrication.lands.push(LandRecord::new(Owner::Graphic(i)));
    }
    let drill = Drill {
        diameter: mm(0.8),
        plated: true,
        ..Drill::default()
    };
    b.holes.push(hole(at(5.75, 5.75), drill));
    // One beside the other land.
    b.holes.push(hole(at(13.5, 5.75), drill));
    let pads = top(&b).pads.expect("pads");
    assert_eq!((pads.surface_pads, pads.without_paste), (1, 1));
    assert_eq!(pads.pads[0].owner, Owner::Graphic(1));
}

/// PV-STAT-24.4: a land with several holes in it is a pad with vias under it.
#[test]
fn a_land_with_several_holes_is_a_surface_pad() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(5.0, 3.0, 4.0, 4.0)));
    b.fabrication.lands = vec![LandRecord::new(Owner::Graphic(0))];
    let drill = Drill {
        diameter: mm(0.3),
        plated: true,
        ..Drill::default()
    };
    b.holes.push(hole(at(7.0, 5.0), drill));
    assert_eq!(top(&b).pads.expect("pads").surface_pads, 0);
    b.holes.push(hole(at(6.0, 4.0), drill));
    let pads = top(&b).pads.expect("pads");
    assert_eq!((pads.surface_pads, pads.without_paste), (1, 1));
}

/// PV-STAT-7.10, 24.8: apertures wider than the reach are told from none.
#[test]
fn an_aperture_wider_than_the_reach_is_a_lower_bound() {
    let mut b = board();
    b.graphics.push(area(PASTE, rect(2.0, 1.0, 8.0, 8.0)));
    let side = |b: &Board| of(b).sides[0].clone().expect("paste on top");
    let widths = side(&b).aperture_widths;
    assert_eq!(widths.completeness.state, MinimumState::LowerBound);
    assert_eq!(widths.narrowest_um, None);
    b.graphics.push(area(PASTE, rect(12.0, 1.0, 2.0, 2.0)));
    let widths = side(&b).aperture_widths;
    assert_eq!(widths.completeness.state, MinimumState::Exact);
    assert!(widths.completeness.beyond_reach > 0);
}

/// PV-STAT-24.9: the areas alone are those of the whole, with the notes on what has no area.
#[test]
fn the_paste_of_each_face_is_measured_alone() {
    let mut b = board();
    b.graphics.push(area(PASTE, rect(5.0, 3.0, 4.0, 2.0)));
    let drill = Drill {
        diameter: mm(1.0),
        ..Drill::default()
    };
    b.holes.push(hole(at(7.0, 4.0), drill));
    let hairline = Graphic {
        filled: false,
        ..area(PASTE, rect(1.0, 1.0, 1.0, 1.0))
    };
    b.graphics.push(Graphic {
        stroke: Stroke {
            width: 0,
            ..Stroke::default()
        },
        ..hairline
    });
    let alone = |b: &Board| Measurements::new(b, &StatisticsOptions::default()).paste_surfaces();
    let found = alone(&b);
    let surface = found.sides[0].expect("paste on top");
    close(surface.covered_mm2, 8.0 - PI / 4.0);
    close(surface.uncovered_mm2.expect("a face"), 192.0);
    let whole = top(&b);
    assert_eq!(surface.covered_mm2, whole.covered_mm2);
    assert_eq!(surface.uncovered_mm2, whole.uncovered_mm2);
    assert_eq!(found.sides[1], None);
    assert_eq!(
        codes(&found.notes),
        [("model.statistics.no-width", Some(1))]
    );
    b.outlines.clear();
    let surface = alone(&b).sides[0].expect("paste on top");
    close(surface.covered_mm2, 8.0 - PI / 4.0);
    assert_eq!(surface.uncovered_mm2, None);
}
