//! Closed vias and vias in pads of boards small enough to work out by hand (`specs/STATISTICS-PROTECTION.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{
    Drill, Graphic, Hole, HoleFill, Pad, PadShape, Plating, Via, ViaMask, ViaProtection,
};
use ecad_model::fabrication::{
    DiameterBasis, Evidence, Flash, HoleFunction, HoleRecord, LandFunction, LandRecord,
};
use ecad_model::geometry::{Contour, Point, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::statistics::mass::MassPart;
use ecad_model::statistics::protection::{ArtworkCounts, ProtectionStatistics, SideCount};
use ecad_model::statistics::{DetailOptions, Measurements, Provenance, StatisticsOptions};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
const MASK: Layer = Layer::SolderMask(Side::Top);

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

/// A board of 20 mm by 10 mm with two mask layers.
fn board(copper: u8) -> Board {
    Board {
        outlines: vec![Contour::rect(at(0.0, 0.0), at(20.0, 10.0))],
        layers: [MASK, Layer::SolderMask(Side::Bottom)]
            .map(|l| LayerInfo::new(l, l.key()))
            .to_vec(),
        ..Board::new(copper)
    }
}

fn protection(board: &Board) -> ProtectionStatistics {
    let measured = Measurements::new(board, &StatisticsOptions::default());
    measured.protection(&DetailOptions::default())
}

fn via(x: f64, protection: ViaProtection) -> Via {
    Via {
        protection,
        ..Via::new(at(x, 5.0), mm(0.6), mm(0.3))
    }
}

/// A filled circle.
fn disc(layer: Layer, x: f64, y: f64, diameter: f64) -> Graphic {
    let circle = Shape::Circle {
        center: at(x, y),
        radius: mm(diameter / 2.0),
    };
    let pen = Stroke {
        width: 0,
        ..Stroke::default()
    };
    Graphic {
        filled: true,
        ..Graphic::new(layer, circle, pen)
    }
}

fn pad(x: f64, size: f64) -> Pad {
    Pad {
        shape: PadShape::Circle,
        size: Size::new(mm(size), mm(size)),
        position: at(x, 5.0),
        copper: Some(LayerSpan { from: TOP, to: TOP }),
        mask: [true, false],
        ..Pad::default()
    }
}

fn sides(top: usize, bottom: usize, both: usize) -> SideCount {
    SideCount {
        sides: [top, bottom],
        both,
    }
}

fn artwork(counts: Option<ArtworkCounts>) -> [usize; 3] {
    let c = counts.expect("a mask");
    [c.covered, c.partial, c.exposed]
}

#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 1e-4, "{value} is not {expected}");
}

fn has_note(s: &ProtectionStatistics, code: &str) -> bool {
    let code = format!("model.statistics.{code}");
    s.notes.iter().any(|n| n.code == code)
}

/// PV-STAT-16.1, 16.2: what closes vias, by side and span.
#[test]
fn vias_are_counted_by_what_closes_them() {
    let none = ViaProtection::default();
    let mut b = board(4);
    let open = ViaMask::Open { diameter: mm(0.7) };
    b.vias = vec![
        via(1.0, none),
        Via {
            mask: [open, ViaMask::Covered],
            ..via(3.0, none)
        },
        Via {
            mask: [open; 2],
            ..via(5.0, none)
        },
        via(
            7.0,
            ViaProtection {
                plugged: [true, false],
                covered: [true; 2],
                ..none
            },
        ),
        // The cap makes the opening in the mask no open via.
        Via {
            mask: [open; 2],
            ..via(
                9.0,
                ViaProtection {
                    filled: true,
                    capped: true,
                    ..none
                },
            )
        },
        // It reaches no side and nothing says how it is closed.
        Via {
            span: LayerSpan {
                from: Layer::Copper(1),
                to: Layer::Copper(2),
            },
            ..via(11.0, none)
        },
    ];
    let s = protection(&b);
    let p = s.protection;
    assert_eq!(p.vias, 6);
    assert_eq!(p.open, sides(2, 1, 1));
    assert_eq!(p.tented, sides(2, 3, 2));
    assert_eq!(p.covered, sides(1, 1, 1));
    assert_eq!(p.plugged, sides(1, 0, 0));
    assert_eq!((p.filled, p.capped, p.filled_and_capped), (1, 1, 1));
    assert_eq!((p.unspecified, p.conflicting), (1, 0));
    assert_eq!(s.unspecified.count, 1);
    close(s.unspecified.percent.unwrap(), 100.0 / 6.0);
    let spans: Vec<_> = s.by_span.iter().map(|r| r.protection.vias).collect();
    assert_eq!(spans, [5, 1]);
    assert_eq!(s.by_span[1].protection.unspecified, 1);
    // Without a mask the state of the mask over a via says nothing.
    b.layers.clear();
    b.vias.truncate(1);
    let s = protection(&b);
    assert_eq!(s.protection.unspecified, 1);
    assert_eq!(s.hole_artwork, [None, None]);
    assert!(has_note(&s, "no-mask") && has_note(&s, "via-protection"));
}

/// PV-STAT-16.3, 16.4: the artwork may contradict what is stated.
#[test]
fn artwork_shows_how_much_of_a_via_is_open() {
    let mut b = board(2);
    let none = ViaProtection::default();
    let cap = ViaProtection {
        capped: true,
        ..none
    };
    b.vias = vec![
        via(2.0, none),
        via(5.0, none),
        via(8.0, none),
        via(11.0, cap),
    ];
    b.graphics = vec![
        // A part of the hole, all of the land, and a part of the land beside the hole.
        disc(MASK, 2.15, 5.0, 0.3),
        disc(MASK, 5.0, 5.0, 1.0),
        disc(MASK, 8.25, 5.0, 0.1),
    ];
    let s = protection(&b);
    assert_eq!(artwork(s.hole_artwork[0]), [2, 1, 1]);
    assert_eq!(artwork(s.land_artwork[0]), [1, 2, 1]);
    assert_eq!(artwork(s.hole_artwork[1]), [4, 0, 0]);
    assert_eq!(s.conflicts.closed_but_opened, 2);
    assert_eq!(s.conflicts.cap_without_fill, 1);
    let owners = [0, 1, 3].map(Owner::Via);
    assert_eq!(s.conflicts.vias, owners);
    assert_eq!(
        (s.conflicting.count, s.conflicting.percent),
        (3, Some(75.0))
    );
}

/// PV-STAT-16.4: a hole that is stated to be open under closed artwork.
#[test]
fn stated_openings_need_an_opening() {
    let mut b = board(2);
    b.holes.push(Hole {
        position: at(5.0, 5.0),
        drill: Drill {
            diameter: mm(0.3),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    b.fabrication.holes = vec![HoleRecord {
        tented: Some([true, false]),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let s = protection(&b);
    assert_eq!(s.protection.tented, sides(1, 0, 0));
    assert_eq!(s.protection.open, sides(0, 1, 0));
    assert_eq!(s.conflicts.open_but_closed, 1);
    assert_eq!(s.protection.unspecified, 0);
}

/// PV-STAT-16.4: a cover over a via with an open mask closes it, and nothing is contradicted.
#[test]
fn a_cover_over_an_open_mask_is_no_conflict() {
    let mut b = board(2);
    b.vias.push(Via {
        mask: [ViaMask::Open { diameter: mm(0.7) }; 2],
        ..via(
            5.0,
            ViaProtection {
                covered: [true; 2],
                ..ViaProtection::default()
            },
        )
    });
    let s = protection(&b);
    assert_eq!((s.conflicts.open_but_closed, s.conflicting.count), (0, 0));
    assert_eq!(s.protection.covered.both, 1);
}

/// PV-STAT-16.5: a drawing on the copper of a side without pads leaves the pads of a design known.
#[test]
fn a_logo_does_not_hide_the_pads_of_a_design() {
    let mut b = board(4);
    b.pads.push(pad(2.0, 1.0));
    // It has no land at the bottom.
    b.vias.push(Via {
        span: LayerSpan {
            from: TOP,
            to: Layer::Copper(1),
        },
        ..via(2.3, ViaProtection::default())
    });
    b.graphics.push(disc(BOTTOM, 15.0, 5.0, 2.0));
    let s = protection(&b);
    assert_eq!((s.in_pad.count, s.in_pad.sides[1]), (Some(1), Some(0)));
    assert!(!has_note(&s, "no-lands"));
}

/// PV-STAT-16.5: a via in the middle of a pad of artwork is in the pad, also when no land has a stated use.
#[test]
fn a_via_in_the_middle_of_a_pad_is_in_it() {
    let mut b = board(2);
    b.graphics = vec![
        disc(TOP, 5.0, 5.0, 3.0),
        disc(TOP, 5.0, 5.0, 0.6),
        disc(BOTTOM, 5.0, 5.0, 0.6),
    ];
    b.holes.push(Hole {
        position: at(5.0, 5.0),
        drill: Drill {
            diameter: mm(0.3),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::Via),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let (pad, land) = (Some(LandFunction::SurfaceMount), Some(LandFunction::Via));
    for functions in [[pad, land, land], [None; 3]] {
        let lands = functions.into_iter().enumerate();
        let lands = lands.map(|(i, function)| LandRecord {
            function,
            ..LandRecord::new(Owner::Graphic(i))
        });
        b.fabrication.lands = lands.collect();
        let s = protection(&b);
        assert_eq!(s.in_pad.sides, [Some(1), Some(0)]);
        assert_eq!((s.in_pad.count, s.in_pad.undetermined), (Some(1), 0));
    }
}

/// PV-STAT-16.8: fill beside the board is in no density.
#[test]
fn fill_beside_the_board_has_no_density() {
    let mut b = board(2);
    b.thickness = mm(1.0);
    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    b.vias = vec![via(2.0, filled), via(25.0, filled), via(26.0, filled)];
    let s = protection(&b);
    let one = PI * 0.0225;
    close(s.fill_mm3.unwrap(), 3.0 * one);
    close(s.fill_mm3_per_cm2.unwrap(), one / 2.0);
    close(s.local_fill_mm3[0].peak_per_cm2, one * 4.0);
}

/// PV-STAT-16.5: a via is in a pad where its hole meets the pad, not where only its land does.
#[test]
fn vias_in_pads_are_found_by_their_hole() {
    let mut b = board(4);
    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    b.pads = vec![pad(2.0, 1.0), pad(6.0, 1.0), pad(10.0, 1.0)];
    b.vias = vec![
        via(2.3, filled),
        // Its land lies on the pad and its hole beside it.
        via(6.7, filled),
        // It ends below the pad.
        Via {
            span: LayerSpan {
                from: Layer::Copper(1),
                to: BOTTOM,
            },
            ..via(10.0, filled)
        },
        via(1.7, ViaProtection::default()),
    ];
    let s = protection(&b);
    let p = &s.in_pad;
    assert_eq!(
        (p.count, p.sides, p.both),
        (Some(2), [Some(2), Some(0)], Some(0))
    );
    assert_eq!((p.protection.filled, p.protection.tented.both), (1, 2));
    assert_eq!((p.exposed, p.undetermined), (Some(2), 0));
    assert_eq!(p.rows.len(), 1);
    assert_eq!((p.rows[0].side, p.rows[0].protection.vias), (Side::Top, 2));
    assert_eq!(p.rows[0].span, Some(LayerSpan::THROUGH));
}

/// PV-STAT-16.5: the same board as artwork gives the same vias in pads, as far as its lands have a use.
#[test]
fn artwork_gives_the_same_vias_in_pads() {
    let mut b = board(2);
    let land = |i, function, x, size| LandRecord {
        function,
        flash: Some(Flash {
            position: at(x, 5.0),
            shape: Some(PadShape::Circle),
            size: Size::new(mm(size), mm(size)),
            rotation: 0.0,
        }),
        ..LandRecord::new(Owner::Graphic(i))
    };
    b.graphics = vec![
        disc(TOP, 2.0, 5.0, 1.0),
        disc(TOP, 2.3, 5.0, 0.6),
        disc(BOTTOM, 2.3, 5.0, 0.6),
        disc(MASK, 2.0, 5.0, 1.0),
        disc(TOP, 8.0, 5.0, 0.6),
    ];
    let hole = |x| Hole {
        position: at(x, 5.0),
        drill: Drill {
            diameter: mm(0.3),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    };
    b.holes = vec![hole(2.3), hole(8.0)];
    let s = protection(&b);
    // Nothing says what is a via and what a land.
    assert_eq!((s.protection.vias, s.unidentified_holes), (0, 2));
    assert_eq!((s.in_pad.count, s.fill_mm3), (None, None));
    assert!(has_note(&s, "no-lands") && has_note(&s, "unidentified-hole"));

    b.fabrication.holes = [0, 1]
        .map(|i| HoleRecord {
            function: Some(HoleFunction::Via),
            plating: Evidence::Stated,
            span: Evidence::Stated,
            ..HoleRecord::new(Owner::Hole(i))
        })
        .to_vec();
    let via_land = Some(LandFunction::Via);
    b.fabrication.lands = vec![
        land(0, Some(LandFunction::SurfaceMount), 2.0, 1.0),
        land(1, via_land, 2.3, 0.6),
        land(2, via_land, 2.3, 0.6),
        land(4, None, 8.0, 0.6),
    ];
    let s = protection(&b);
    let p = &s.in_pad;
    assert_eq!((p.count, p.sides), (Some(1), [Some(1), Some(0)]));
    assert_eq!((p.exposed, p.undetermined), (Some(1), 1));
    assert_eq!(p.protection.unspecified, 1);
    assert_eq!(artwork(s.hole_artwork[0]), [1, 0, 1]);
    assert_eq!(artwork(s.land_artwork[0]), [0, 1, 0]);
}

/// PV-STAT-16.6, 16.7: fill and caps need the finished size, the depth and the thickness of the cap.
#[test]
fn fill_and_caps_have_a_volume_where_their_size_is_known() {
    let mut b = board(2);
    let closed = ViaProtection {
        filled: true,
        capped: true,
        ..ViaProtection::default()
    };
    b.vias = vec![via(2.0, closed), via(3.0, closed), via(12.0, closed)];
    let unspecified = [0, 1, 2].map(|i| HoleRecord::new(Owner::Via(i)));
    b.fabrication.holes = unspecified.to_vec();
    let s = protection(&b);
    assert_eq!((s.fill_mm3, s.cap_mm2, s.cap_mm3), (None, None, None));
    assert_eq!(
        (s.unknown_caps, s.fills[0].unknown, s.fills[0].vias),
        (3, 3, 3)
    );
    for code in ["fill-volume", "fill-material", "cap-thickness"] {
        assert!(has_note(&s, code), "{code}");
    }
    let entry = |layer, material, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    b.stackup = vec![
        entry(Some(TOP), StackMaterial::Copper, 0.05),
        entry(None, StackMaterial::Dielectric, 0.9),
        entry(Some(BOTTOM), StackMaterial::Copper, 0.05),
    ];
    b.plating = Plating {
        hole_wall: Some(mm(0.05)),
        cap: Some(mm(0.02)),
        fill: Some(HoleFill::Insulating),
        ..Plating::default()
    };
    for record in b.fabrication.holes.iter_mut().take(2) {
        record.basis = DiameterBasis::Drilled;
    }
    let s = protection(&b);
    // 0.3 mm less two walls, 1 mm deep, of which the caps take 0.04 mm.
    let area = PI * 0.01;
    let row = &s.fills[0];
    assert_eq!(row.material, Some(HoleFill::Insulating));
    assert_eq!((row.vias, row.unknown), (3, 1));
    close(row.volume_mm3.unwrap(), 2.0 * area * 0.96);
    close(s.fill_mm3.unwrap(), 2.0 * area * 0.96);
    close(s.cap_mm2.unwrap(), 4.0 * area);
    close(s.cap_mm3.unwrap(), 4.0 * area * 0.02);
    assert_eq!(s.unknown_caps, 1);
    close(s.fill_mm3_per_cm2.unwrap(), area * 0.96);
    let small = s.local_fill_mm3[0];
    assert_eq!(small.window_mm, 5.0);
    close(small.peak_per_cm2, 8.0 * area * 0.96);
}

/// A board of 1.2 mm with two foils of 0.1 mm, caps of 0.05 mm and one via of 0.4 mm in the middle.
fn closed_via(protection: ViaProtection) -> Board {
    let entry = |layer, material, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    let mut b = board(2);
    b.stackup = vec![
        entry(Some(TOP), StackMaterial::Copper, 0.1),
        entry(None, StackMaterial::Dielectric, 1.0),
        entry(Some(BOTTOM), StackMaterial::Copper, 0.1),
    ];
    b.plating = Plating {
        hole_wall: Some(mm(0.02)),
        cap: Some(mm(0.05)),
        fill: Some(HoleFill::Insulating),
        ..Plating::default()
    };
    b.vias.push(Via {
        protection,
        ..Via::new(at(10.0, 5.0), mm(0.8), mm(0.4))
    });
    b
}

/// The volume of the fill in the material totals.
fn fill_of_the_board(b: &Board) -> Option<f64> {
    let measured = Measurements::new(b, &StatisticsOptions::default());
    let mass = measured.mass(&DetailOptions::default());
    let mut rows = mass.materials.iter();
    rows.find(|m| m.part == MassPart::HoleFill)?.volume_mm3
}

/// PV-STAT-16.6, 16.9, 21.13: caps take their thickness from the depth of the fill, in every figure and in the mass.
#[test]
fn flush_caps_shorten_the_fill() {
    let near = |a: Option<f64>, b: f64| {
        let a = a.expect("a value");
        assert!((a - b).abs() < 1e-5, "{a} is not {b}");
    };
    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    let both = ViaProtection {
        capped: true,
        ..filled
    };
    let area = PI * 0.04;
    let mut b = closed_via(both);
    let s = protection(&b);
    near(s.fill_mm3, 0.13823);
    near(s.fill_mm3, area * 1.1);
    near(s.fills[0].volume_mm3, area * 1.1);
    near(s.fills[0].capacity_mm3, area * 1.2);
    near(s.fills[0].cap_mm3, area * 0.1);
    near(s.capacity_mm3, area * 1.2);
    near(s.cap_mm3, area * 0.1);
    assert_eq!((s.residual_void_mm3, s.unknown_residual), (Some(0.0), 0));
    // 2 cm² of board, and a window of 5 mm around the via.
    near(s.fill_mm3_per_cm2, area * 1.1 / 2.0);
    near(Some(s.local_fill_mm3[0].peak_per_cm2), area * 1.1 * 4.0);
    near(fill_of_the_board(&b), area * 1.1);

    // Without caps the fill goes from face to face.
    b.vias[0].protection = filled;
    let s = protection(&b);
    near(s.fill_mm3, area * 1.2);
    assert_eq!((s.cap_mm3, s.fills[0].cap_mm3), (Some(0.0), Some(0.0)));
    near(fill_of_the_board(&b), area * 1.2);

    // Caps over nothing leave the room between them open.
    b.vias[0].protection = ViaProtection {
        filled: false,
        ..both
    };
    let s = protection(&b);
    assert_eq!(s.fill_mm3, Some(0.0));
    near(s.residual_void_mm3, area * 1.1);
    assert_eq!(fill_of_the_board(&b), None);
}

/// PV-STAT-16.9, 21.13: where the thickness of a cap or the finished size is not stated the fill is unknown in both
/// reports, and not the whole room.
#[test]
fn an_unknown_cap_leaves_the_fill_unknown() {
    let both = ViaProtection {
        filled: true,
        capped: true,
        ..ViaProtection::default()
    };
    let area = PI * 0.04;
    let mut b = closed_via(both);
    for cap in [None, Some(0)] {
        b.plating.cap = cap;
        let s = protection(&b);
        assert_eq!((s.fill_mm3, s.fills[0].volume_mm3), (None, None));
        assert_eq!((s.fills[0].unknown, s.unknown_caps), (1, 0));
        assert_eq!((s.cap_mm3, s.fills[0].cap_mm3), (None, None));
        close(s.fills[0].capacity_mm3.unwrap(), area * 1.2);
        close(s.cap_mm2.unwrap(), area * 2.0);
        assert_eq!(s.fill_mm3_per_cm2, None);
        assert!(has_note(&s, "fill-volume") && has_note(&s, "cap-thickness"));
        assert_eq!(fill_of_the_board(&b), None);
    }
    b.plating.cap = Some(mm(0.05));
    b.fabrication.holes = vec![HoleRecord::new(Owner::Via(0))];
    assert_eq!(protection(&b).capacity_mm3, None);
    assert_eq!(fill_of_the_board(&b), None);
    // The depth of a plug is not stated.
    b.fabrication.holes.clear();
    b.vias[0].protection = ViaProtection {
        plugged: [true, false],
        ..ViaProtection::default()
    };
    let s = protection(&b);
    close(s.capacity_mm3.unwrap(), area * 1.2);
    assert_eq!((s.residual_void_mm3, s.unknown_residual), (None, 1));
}

/// PV-STAT-16.10: a back drill takes the cap and the fill of its end away.
#[test]
fn a_back_drill_takes_fill_and_cap_away() {
    let mut b = closed_via(ViaProtection {
        filled: true,
        capped: true,
        ..ViaProtection::default()
    });
    b.holes.push(Hole {
        position: at(10.0, 5.0),
        drill: Drill {
            diameter: mm(0.7),
            ..Drill::default()
        },
        span: Some(LayerSpan {
            from: BOTTOM,
            to: BOTTOM,
        }),
        ..Hole::default()
    });
    // The upper foil is left, with one cap in it.
    let s = protection(&b);
    let area = PI * 0.04;
    close(s.fill_mm3.unwrap(), area * 0.05);
    close(s.cap_mm2.unwrap(), area);
    close(s.cap_mm3.unwrap(), area * 0.05);
    close(fill_of_the_board(&b).unwrap(), area * 0.05);
}

/// PV-STAT-16.7: no statement on closing is not the same as no fill.
#[test]
fn silence_on_fill_is_not_zero() {
    let mut b = board(2);
    b.vias.push(via(2.0, ViaProtection::default()));
    let s = protection(&b);
    assert_eq!((s.fill_mm3, s.cap_mm2, s.cap_mm3), (None, None, None));
    b.vias.push(via(
        4.0,
        ViaProtection {
            plugged: [true; 2],
            ..ViaProtection::default()
        },
    ));
    let s = protection(&b);
    assert_eq!(
        (s.fill_mm3, s.cap_mm2, s.cap_mm3),
        (Some(0.0), Some(0.0), Some(0.0))
    );
    assert!(has_note(&s, "plug-depth"));
}

/// PV-STAT-16.8: an empty board has no vias, and it is saved as JSON.
#[test]
fn empty_boards_do_not_panic() {
    let s = protection(&Board::default());
    assert_eq!((s.protection.vias, s.unspecified.percent), (0, None));
    assert_eq!((s.in_pad.count, s.fill_mm3), (Some(0), Some(0.0)));
    #[cfg(feature = "serde")]
    {
        let json = serde_json::to_string(&s).unwrap();
        let read: ProtectionStatistics = serde_json::from_str(&json).unwrap();
        assert_eq!(read, s);
    }
}

/// A filled via of 0.3 mm through a board of 1.2 mm between its faces.
fn filled_via(capped: bool) -> Board {
    let mut b = board(2);
    let entry = |layer, material, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    b.stackup = vec![
        entry(Some(TOP), StackMaterial::Copper, 0.1),
        entry(None, StackMaterial::Dielectric, 1.0),
        entry(Some(BOTTOM), StackMaterial::Copper, 0.1),
    ];
    b.vias.push(via(
        10.0,
        ViaProtection {
            filled: true,
            capped,
            ..ViaProtection::default()
        },
    ));
    b
}

/// PV-STAT-16.7: caps that the hole has no room for have an unknown volume.
#[test]
fn caps_are_no_larger_than_the_bore() {
    let mut b = filled_via(true);
    b.plating.cap = Some(mm(0.6));
    let s = protection(&b);
    let room = PI * 0.0225 * 1.2;
    close(s.capacity_mm3.unwrap(), room);
    close(s.cap_mm3.unwrap(), room);
    close(s.fill_mm3.unwrap(), 0.0);
    b.plating.cap = Some(mm(0.7));
    let s = protection(&b);
    assert_eq!((s.cap_mm3, s.fill_mm3), (None, None));
    close(s.capacity_mm3.unwrap(), room);
    assert!(has_note(&s, "cap-thickness") && has_note(&s, "fill-volume"));
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let mass = measured.mass(&DetailOptions::default());
    assert_eq!(mass.copper.interconnects_mm3, None);
    assert!(mass.notes.iter().any(|n| n.code == "model.statistics.cap"));
}

/// PV-STAT-16.10: nothing is left to fill in a barrel that is drilled away, whatever its size was.
#[test]
fn no_fill_is_left_in_a_hole_drilled_away() {
    let mut b = filled_via(false);
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Stated,
        span: Evidence::Stated,
        ..HoleRecord::new(Owner::Via(0))
    }];
    // By name, since a wider hole of the same layers would be the same opening.
    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Stated,
        span: Evidence::Stated,
        basis: DiameterBasis::Finished,
        function: Some(HoleFunction::BackDrill),
        ..HoleRecord::new(Owner::Hole(0))
    });
    b.holes.push(Hole {
        position: at(10.0, 5.0),
        drill: Drill {
            diameter: mm(0.7),
            ..Drill::default()
        },
        span: Some(LayerSpan::THROUGH),
        ..Hole::default()
    });
    let s = protection(&b);
    assert_eq!((s.fills[0].unknown, s.fills[0].volume_mm3), (0, Some(0.0)));
    assert_eq!((s.fill_mm3, s.capacity_mm3), (Some(0.0), Some(0.0)));
    assert!(!has_note(&s, "fill-volume"));
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let mass = measured.mass(&DetailOptions::default());
    assert!(mass.missing.iter().all(|m| m.part != MassPart::HoleFill));
}

/// PV-STAT-16.11: fill and room are as well known as the depths behind them.
#[test]
fn fill_says_how_its_depth_is_known() {
    let mut b = filled_via(false);
    let known = |b: &Board| {
        let s = protection(b);
        assert_eq!(s.fills[0].depth_provenance, s.depth_provenance);
        s.depth_provenance
    };
    assert_eq!(known(&b), Provenance::Stated);
    b.stackup.clear();
    // The usual thickness gives no depth.
    assert_eq!(known(&b), Provenance::Unavailable);
    b.thickness = mm(1.2);
    assert_eq!(known(&b), Provenance::Inferred);
    close(protection(&b).fill_mm3.unwrap(), PI * 0.0225 * 1.2);
    b.fabrication.thickness = Some(mm(1.2));
    assert_eq!(known(&b), Provenance::Stated);
}
