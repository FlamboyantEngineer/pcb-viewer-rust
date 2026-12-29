//! Via spans, stacks and chains of boards small enough to work out by hand (`specs/STATISTICS-SPANS.md`).
#![cfg(feature = "statistics")]

use ecad_model::board::{Drill, Graphic, Hole, Net, Track, Via, ViaProtection, Zone};
use ecad_model::fabrication::{Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::stackup::{ViaKind, ViaSpan};
use ecad_model::statistics::spans::{ChainCount, ViaSpanStatistics};
use ecad_model::statistics::{DetailOptions, Measurements, Provenance, StatisticsOptions};
use ecad_model::{Board, Owner};

/// The copper layers of a board of six, from the top.
const L: [Layer; 6] = [
    Layer::TOP_COPPER,
    Layer::Copper(1),
    Layer::Copper(2),
    Layer::Copper(3),
    Layer::Copper(4),
    Layer::BOTTOM_COPPER,
];

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn span(from: usize, to: usize) -> LayerSpan {
    LayerSpan {
        from: L[from],
        to: L[to],
    }
}

fn board() -> Board {
    Board {
        outlines: vec![Contour::rect(at(0.0, 0.0), at(20.0, 10.0))],
        nets: vec![Net::new("A"), Net::new("B")],
        ..Board::new(6)
    }
}

fn spans(board: &Board) -> ViaSpanStatistics {
    let measured = Measurements::new(board, &StatisticsOptions::default());
    measured.spans(&DetailOptions::default())
}

/// A via of net A.
fn via(x: f64, from: usize, to: usize) -> Via {
    Via {
        span: span(from, to),
        net: Some(0),
        ..Via::new(at(x, 5.0), mm(0.3), mm(0.1))
    }
}

fn track(layer: usize, from: f64, to: f64) -> Track {
    let line = Shape::Line {
        start: at(from, 5.0),
        end: at(to, 5.0),
    };
    Track {
        net: Some(0),
        ..Track::new(L[layer], mm(0.1), line)
    }
}

fn rows(counts: &[ChainCount]) -> Vec<(usize, LayerSpan, usize)> {
    counts.iter().map(|c| (c.vias, c.range, c.count)).collect()
}

#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 1e-6, "{value} is not {expected}");
}

/// PV-STAT-20.1, 20.2: vias by their layers, and how many spans of each kind there are.
#[test]
fn vias_are_counted_by_their_layers() {
    let mut b = board();
    let ends = [(0, 5), (0, 5), (0, 1), (1, 0), (4, 5), (1, 4)];
    for (i, (from, to)) in ends.into_iter().enumerate() {
        b.vias.push(via(1.0 + i as f64 * 3.0, from, to));
    }
    b.via_spans.push(ViaSpan {
        name: "uVia".to_owned(),
        span: span(0, 1),
        kind: ViaKind::Micro,
    });
    let s = spans(&b);
    let found: Vec<_> = s
        .spans
        .iter()
        .map(|c| (c.span, c.kind, c.vias, c.microvias))
        .collect();
    assert_eq!(
        found,
        [
            (span(0, 1), ViaKind::Blind, 2, 2),
            (span(0, 5), ViaKind::Through, 2, 0),
            (span(1, 4), ViaKind::Buried, 1, 0),
            (span(4, 5), ViaKind::Blind, 1, 0),
        ]
    );
    let distinct = [s.distinct_through, s.distinct_blind, s.distinct_buried];
    assert_eq!((s.vias, distinct), (6, [1, 2, 1]));
    assert_eq!((s.stacks, s.chains), (vec![], vec![]));
}

/// PV-STAT-20.3, 20.4: vias on one axis are a stack, and its height comes from the stack-up.
#[test]
fn vias_on_one_axis_are_a_stack() {
    let mut b = board();
    b.vias = vec![
        via(2.0, 0, 1),
        via(2.001, 1, 2),
        via(2.0, 2, 3),
        via(6.0, 0, 1),
        via(6.0, 1, 4),
        // It passes the layer where another begins, and does not end there.
        via(9.0, 0, 5),
        via(9.0, 1, 2),
    ];
    let s = spans(&b);
    assert_eq!(rows(&s.stacks), [(2, span(0, 4), 1), (3, span(0, 3), 1)]);
    let most = s.most_stacked.unwrap();
    assert_eq!(
        (most.vias, most.height_mm),
        ([0, 1, 2].map(Owner::Via).to_vec(), None)
    );
    assert_eq!(most.depth_provenance, Provenance::Unavailable);
    assert_eq!((s.highest_stack, s.chains.len()), (None, 0));

    let entry = |layer, material, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    let layers = L.iter().flat_map(|&l| {
        let core = (l != L[5]).then(|| entry(None, StackMaterial::Dielectric, 0.1));
        [Some(entry(Some(l), StackMaterial::Copper, 0.02)), core]
    });
    b.stackup = layers.flatten().collect();
    let s = spans(&b);
    close(s.most_stacked.unwrap().height_mm.unwrap(), 0.38);
    let highest = s.highest_stack.unwrap();
    close(highest.height_mm.unwrap(), 0.5);
    assert_eq!(
        (highest.range, highest.position),
        (span(0, 4), at(6.0, 5.0))
    );
}

/// PV-STAT-20.5, 20.6: copper of the shared layer joins the vias of a staggered chain.
#[test]
fn copper_joins_a_staggered_chain() {
    let mut b = board();
    b.vias = vec![
        via(2.0, 0, 1),
        // Its land touches that of the first one.
        via(2.25, 1, 2),
        via(2.25, 2, 3),
        // A track leads here.
        via(2.75, 3, 4),
    ];
    b.tracks.push(track(3, 2.25, 2.75));
    let s = spans(&b);
    assert_eq!(rows(&s.chains), [(4, span(0, 4), 1)]);
    assert_eq!(rows(&s.stacks), [(2, span(1, 3), 1)]);
    let offset = s.offset_um.unwrap();
    assert_eq!(offset.count, 2);
    close(offset.min, 250.0);
    close(offset.median, 375.0);
    close(offset.max, 500.0);
    let largest = s.largest_offset_um.unwrap();
    assert_eq!(
        (largest.layer, largest.owners),
        (Some(L[3]), vec![Owner::Via(2), Owner::Via(3)])
    );
    assert_eq!(s.least_offset_um.unwrap().from, at(2.0, 5.0));
    assert_eq!(s.indeterminate_chain, 0);
}

/// PV-STAT-20.5: without copper between them, further apart or on two nets, vias are no chain.
#[test]
fn vias_that_nothing_joins_are_no_chain() {
    let mut b = board();
    b.vias = vec![
        via(2.0, 0, 1),
        via(2.5, 1, 2),
        via(6.0, 0, 1),
        via(7.5, 1, 2),
    ];
    b.tracks.push(track(1, 6.0, 7.5));
    let s = spans(&b);
    assert_eq!((s.chains.len(), s.indeterminate_chain), (0, 0));
    assert_eq!(s.offset_um, None);
    // The reach is an option.
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let mut options = DetailOptions::default();
    options.stagger_reach_mm = 2.0;
    assert_eq!(rows(&measured.spans(&options).chains), [(2, span(0, 2), 1)]);
    b.tracks.push(track(1, 2.0, 2.5));
    b.vias[1].net = Some(1);
    assert_eq!(spans(&b).chains.len(), 0);
}

/// PV-STAT-20.5: a cap leaves no hole in the copper, and a pour joins what lies in it and not in its gaps.
#[test]
fn capped_vias_are_joined_by_the_copper_around_them() {
    let mut b = board();
    b.vias = vec![
        via(2.0, 0, 1),
        via(2.5, 1, 2),
        via(8.0, 0, 1),
        via(8.8, 1, 2),
    ];
    for via in &mut b.vias {
        via.protection.filled = true;
        via.protection.capped = true;
    }
    let mut zone = Zone::new(L[1], Contour::rect(at(0.0, 0.0), at(20.0, 10.0)));
    zone.fill.push(Polygon {
        outline: zone.outline.clone(),
        // The land of the last via stands alone in this gap.
        holes: vec![Contour::rect(at(8.5, 4.5), at(9.5, 5.5))],
    });
    b.zones.push(zone);
    let s = spans(&b);
    assert_eq!(rows(&s.chains), [(2, span(0, 2), 1)]);
    assert_eq!(s.largest_offset_um.unwrap().owners, [0, 1].map(Owner::Via));
    assert_eq!(s.indeterminate_chain, 0);
}

/// PV-STAT-20.7: what may be part of a chain is counted when the copper or the next via is not clear.
#[test]
fn unclear_chains_are_counted() {
    let mut b = board();
    b.vias = vec![via(2.0, 0, 1), via(2.5, 1, 2), via(2.8, 1, 2)];
    b.tracks.push(track(1, 2.0, 2.8));
    let s = spans(&b);
    assert_eq!(rows(&s.chains), [(2, span(0, 2), 1)]);
    // The nearer via goes on, and the other one may too.
    assert_eq!(s.indeterminate_chain, 1);
    close(s.offset_um.unwrap().max, 500.0);

    b.vias.pop();
    b.tracks.clear();
    b.zones
        .push(Zone::new(L[1], Contour::rect(at(0.0, 0.0), at(20.0, 10.0))));
    let s = spans(&b);
    assert_eq!((s.chains.len(), s.indeterminate_chain), (0, 2));
    assert_eq!(s.notes.len(), 1);
    assert_eq!(s.notes[0].code, "model.statistics.via-chain");
}

/// PV-STAT-20.1, 20.5, 20.7: holes of fabrication files are vias when their records say so, and their artwork joins them.
#[test]
fn holes_of_fabrication_files_make_chains_too() {
    let mut b = Board {
        outlines: vec![Contour::rect(at(0.0, 0.0), at(20.0, 10.0))],
        ..Board::new(6)
    };
    let hole = |x, from, to| Hole {
        position: at(x, 5.0),
        drill: Drill {
            diameter: mm(0.1),
            plated: true,
            ..Drill::default()
        },
        span: Some(span(from, to)),
        ..Hole::default()
    };
    b.holes = vec![
        hole(2.0, 0, 1),
        hole(2.4, 1, 2),
        hole(5.0, 0, 1),
        hole(7.0, 0, 5),
        Hole {
            protection: ViaProtection {
                filled: true,
                ..ViaProtection::default()
            },
            ..hole(9.0, 0, 5)
        },
    ];
    let line = track(1, 2.0, 2.4).shape;
    let pen = Stroke {
        width: mm(0.2),
        ..Stroke::default()
    };
    b.graphics.push(Graphic::new(L[1], line, pen));
    let record = |i, span| HoleRecord {
        function: Some(HoleFunction::Via),
        span,
        ..HoleRecord::new(Owner::Hole(i))
    };
    b.fabrication.holes = vec![
        record(0, Evidence::Stated),
        record(1, Evidence::Inferred),
        record(2, Evidence::Unknown),
    ];
    let s = spans(&b);
    assert_eq!(
        (s.vias, s.indeterminate_span, s.unidentified_holes),
        (4, 1, 1)
    );
    assert_eq!(rows(&s.chains), [(2, span(0, 2), 1)]);
    close(s.offset_um.unwrap().median, 400.0);
}

/// PV-STAT-20.9: a stack or chain with a via of unknown plating is reported apart, and an unplated hole is in none.
#[test]
fn uncertain_vias_make_uncertain_chains() {
    let hole = |x, from, to| Hole {
        position: at(x, 5.0),
        drill: Drill {
            diameter: mm(0.1),
            plated: true,
            ..Drill::default()
        },
        span: Some(span(from, to)),
        ..Hole::default()
    };
    // Tenting tells that the last hole is a via, and its record nothing of its plating.
    let record = |plating| HoleRecord {
        plating,
        span: Evidence::Stated,
        tented: Some([true; 2]),
        ..HoleRecord::new(Owner::Hole(0))
    };
    for net in [None, Some(0), Some(1)] {
        for (x, is_stack) in [(2.0, true), (2.4, false)] {
            let mut b = board();
            b.vias = vec![via(2.0, 0, 1), via(2.0, 1, 2)];
            b.holes = vec![hole(x, 2, 3)];
            b.tracks.push(Track {
                net,
                ..track(2, 2.0, 2.4)
            });
            let look = |b: &Board| {
                let s = spans(b);
                assert_eq!((s.vias, s.indeterminate_chain), (3, 0));
                let [known, uncertain] = if is_stack {
                    [&s.stacks, &s.uncertain_stacks]
                } else {
                    [&s.chains, &s.uncertain_chains]
                };
                (rows(known), rows(uncertain), s.notes.len())
            };
            b.fabrication.holes = vec![record(Evidence::Unknown)];
            let whole = vec![(3, span(0, 3), 1)];
            let part = if is_stack {
                vec![(2, span(0, 2), 1)]
            } else {
                vec![]
            };
            assert_eq!(look(&b), (part.clone(), whole.clone(), 1));
            assert_eq!(rows(&spans(&b).stacks), [(2, span(0, 2), 1)]);
            assert!(spans(&b).offset_um.is_none());
            b.fabrication.holes = vec![record(Evidence::Stated)];
            assert_eq!(look(&b), (whole, vec![], 0));
            b.holes[0].drill.plated = false;
            assert_eq!(look(&b), (part, vec![], 0));
        }
    }
}

/// PV-STAT-20.8: an empty board has no spans, odd ones do not panic, and the statistics are saved as JSON.
#[test]
fn empty_and_odd_boards_do_not_panic() {
    assert_eq!(spans(&Board::default()), ViaSpanStatistics::default());
    let mut b = board();
    b.vias = vec![
        via(2.0, 1, 1),
        via(2.0, 1, 1),
        via(2.0, 0, 1),
        via(2.0, 1, 2),
    ];
    b.vias[1].drill = mm(0.2);
    b.tracks.push(track(1, 2.0, 2.4));
    let s = spans(&b);
    assert_eq!(rows(&s.stacks), [(2, span(0, 2), 1)]);
    #[cfg(feature = "serde")]
    {
        let json = serde_json::to_string(&s).unwrap();
        let read: ViaSpanStatistics = serde_json::from_str(&json).unwrap();
        assert_eq!(read, s);
    }
}

/// PV-STAT-20.10: a stack goes as far as back drills leave its vias, and is uncertain where nothing tells how far.
#[test]
fn a_back_drill_shortens_a_stack() {
    let mut b = board();
    b.vias = vec![via(2.0, 0, 3), via(2.0, 3, 5)];
    assert_eq!(rows(&spans(&b).stacks), [(2, span(0, 5), 1)]);
    b.holes.push(Hole {
        position: at(2.0, 5.0),
        drill: Drill {
            diameter: mm(0.2),
            ..Drill::default()
        },
        span: Some(span(5, 5)),
        ..Hole::default()
    });
    let s = spans(&b);
    assert_eq!(rows(&s.stacks), [(2, span(0, 4), 1)]);
    // The spans are those that were drilled first.
    assert_eq!((s.vias, s.spans.len()), (2, 2));
    // It takes the lower via away whole.
    b.holes[0].span = Some(span(3, 5));
    assert_eq!(rows(&spans(&b).stacks), []);
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let s = spans(&b);
    assert_eq!(rows(&s.stacks), []);
    assert_eq!(rows(&s.uncertain_stacks), [(2, span(0, 5), 1)]);
}

/// PV-STAT-20.5: a via has the net of any object of its hole.
#[test]
fn a_via_of_a_chain_has_the_net_of_all_its_objects() {
    for nets in [[None, Some(1)], [Some(1), None]] {
        let mut b = board();
        b.vias = vec![via(2.0, 0, 1), via(2.25, 1, 2), via(2.25, 1, 2)];
        for (via, net) in b.vias.iter_mut().skip(1).zip(nets) {
            via.net = net;
        }
        // The two nets touch, which is no chain.
        assert_eq!(rows(&spans(&b).chains), []);
    }
}

/// PV-STAT-20.11: the height of a stack is as well known as the thickness and the spans behind it.
#[test]
fn a_height_says_how_it_is_known() {
    let mut b = board();
    b.thickness = mm(1.2);
    b.vias = vec![via(2.0, 0, 1), via(2.0, 1, 5)];
    let known = |b: &Board| {
        let stack = spans(b).highest_stack.expect("a stack");
        close(stack.height_mm.unwrap(), 1.2);
        stack.depth_provenance
    };
    assert_eq!(known(&b), Provenance::Inferred);
    b.fabrication.thickness = Some(mm(1.2));
    assert_eq!(known(&b), Provenance::Stated);
    b.vias.pop();
    b.holes.push(Hole {
        position: at(2.0, 5.0),
        drill: Drill {
            diameter: mm(0.1),
            plated: true,
            ..Drill::default()
        },
        span: Some(span(1, 5)),
        ..Hole::default()
    });
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Stated,
        span: Evidence::Inferred,
        function: Some(HoleFunction::Via),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    assert_eq!(known(&b), Provenance::Inferred);
}

/// PV-STAT-20.12: where a via of unknown plating would take the place of a known one there is one chain, not two.
#[test]
fn one_chain_counts_once() {
    let mut b = board();
    b.tracks.push(Track {
        width: mm(1.0),
        ..track(1, 2.0, 3.0)
    });
    b.vias = vec![via(2.0, 0, 1), via(2.6, 1, 2)];
    b.holes = vec![Hole {
        position: at(2.3, 5.0),
        drill: Drill {
            diameter: mm(0.1),
            plated: true,
            ..Drill::default()
        },
        span: Some(span(1, 2)),
        ..Hole::default()
    }];
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Unknown,
        span: Evidence::Stated,
        tented: Some([true; 2]),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let s = spans(&b);
    assert_eq!(rows(&s.chains), [(2, span(0, 2), 1)]);
    assert_eq!(rows(&s.uncertain_chains), []);
    assert_eq!(s.indeterminate_chain, 1);
}
