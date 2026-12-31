//! Copper cut to the regions of a rigid-flex stack.

use ecad_draw::board::{BoardOptions, board_drawing, pad_labels};
use ecad_draw::{Item, Owner, Prim, Pt, point_in_ring};
use ecad_model::Board;
use ecad_model::board::{Graphic, Pad, StackRegion, Track, Via};
use ecad_model::geometry::{Contour, Coord, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, StackEntry, StackMaterial};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn region(outline: Contour, layers: &[Layer], is_flex: bool) -> StackRegion {
    StackRegion {
        name: String::new(),
        stack_name: String::new(),
        is_flex,
        polygon: Polygon::simple(outline),
        layers: layers
            .iter()
            .map(|&l| StackEntry {
                layer: Some(l),
                material: StackMaterial::Copper,
                thickness: 35_000,
                name: String::new(),
                color: None,
                dielectric_constant: None,
                loss_tangent: None,
                ..StackEntry::default()
            })
            .collect(),
        materials: vec![],
        top: 100_000,
        bottom: -100_000,
    }
}

/// A rigid part from x = 0 to 10 and an L-shaped flex without a top foil, 2 mm high from
/// x = 10 to 18 and 10 mm high from there to 20.
fn rigid_flex() -> Board {
    let mut b = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    b.outlines.push(Contour::rect(Point::ZERO, p(20.0, 10.0)));
    let rigid = Contour::rect(Point::ZERO, p(10.0, 10.0));
    b.stack_regions.push(region(rigid, &[TOP, BOTTOM], false));
    let flex = Contour::from_points(&[
        p(10.0, 0.0),
        p(20.0, 0.0),
        p(20.0, 10.0),
        p(18.0, 10.0),
        p(18.0, 2.0),
        p(10.0, 2.0),
    ]);
    b.stack_regions.push(region(flex, &[BOTTOM], true));
    b
}

fn top_items(b: &Board) -> Vec<Item> {
    let d = board_drawing(b, &BoardOptions::default());
    d.layer("top_copper").expect("copper").items.clone()
}

/// PV-DRAW-7.1: a plane and a missing foil have no pad lands to label.
#[test]
fn pad_labels_require_a_land_in_the_regional_stack() {
    let mut b = rigid_flex();
    for (number, x) in [("1", 4.0), ("2", 15.0)] {
        b.pads.push(Pad {
            number: number.into(),
            position: p(x, 1.0),
            size: Size::new(mm(1.0), mm(1.0)),
            ..Pad::default()
        });
    }
    let labels = pad_labels(&b, TOP);
    assert_eq!(labels.iter().map(|l| l.pad).collect::<Vec<_>>(), [0]);
    assert_eq!(pad_labels(&b, BOTTOM).len(), 2);
    b.negative_planes.push(BOTTOM);
    assert_eq!(pad_labels(&b, BOTTOM).len(), 0);
}

#[test]
fn a_dot_beside_a_region_stays_and_one_in_it_goes() {
    for (x, y, stays) in [(12.0, 5.0, true), (12.0, 1.0, false), (5.0, 1.0, true)] {
        let mut b = rigid_flex();
        b.tracks.push(Track::new(
            TOP,
            mm(0.2),
            Shape::Line {
                start: p(x, y),
                end: p(x, y),
            },
        ));
        let items = top_items(&b);
        assert_eq!(items.len(), usize::from(stays), "({x}, {y}): {items:?}");
    }
}

fn circle(x: f64, radius: f64, width: Coord, filled: bool) -> Graphic {
    Graphic {
        filled,
        ..Graphic::new(
            TOP,
            Shape::Circle {
                center: p(x, 1.0),
                radius: mm(radius),
            },
            Stroke {
                width,
                ..Stroke::default()
            },
        )
    }
}

#[test]
fn circles_are_cut_at_a_region_wherever_their_centre_is() {
    // The centre on the rigid part, and on the flex.
    for x in [9.0, 10.5] {
        let mut b = rigid_flex();
        b.graphics.push(circle(x, 6.0, 0, true));
        let items = top_items(&b);
        let covered = |at: Pt| {
            items.iter().any(|i| match &i.prim {
                Prim::Fill { rings } => {
                    rings.iter().filter(|r| point_in_ring(r, at)).count() % 2 == 1
                }
                _ => false,
            })
        };
        for (at, copper) in [
            ([8.0, 1.0], true),
            ([5.5, 1.2], true),
            ([12.0, 1.0], false),
            ([12.0, 4.0], true),
        ] {
            assert_eq!(covered(at), copper, "centre {x}, {at:?}: {items:?}");
        }
        // The same as an outline: a pen of 0.2 mm along the circle.
        b.graphics = vec![circle(x, 6.0, 200_000, false)];
        let items = top_items(&b);
        assert!(!items.is_empty(), "centre {x}");
        for i in &items {
            let Prim::Stroke { points, .. } = &i.prim else {
                panic!("{i:?}");
            };
            for q in points {
                let r = f64::from(q[0]) - x;
                let r = r.hypot(f64::from(q[1]) - 1.0);
                assert!((r - 6.0).abs() < 0.01, "{q:?}");
                let inside = q[0] > 10.001 && q[1] < 1.999 && q[1] > 0.001 && q[0] < 19.999;
                assert!(!inside, "{q:?} is on the flex");
            }
        }
    }
    // Away from the region it stays a circle.
    let mut b = rigid_flex();
    b.graphics.push(circle(3.0, 1.0, 0, true));
    let items = top_items(&b);
    assert!(
        matches!(
            items[..],
            [Item {
                prim: Prim::Circle { .. },
                ..
            }]
        ),
        "{items:?}"
    );
}

/// The land of a via belongs to the stack its hole is in, as a whole.
#[test]
fn via_lands_go_by_their_centre() {
    for (x, lands) in [(9.9, 1), (10.1, 0)] {
        let mut b = rigid_flex();
        b.vias.push(Via::new(p(x, 1.0), mm(0.8), mm(0.3)));
        let items = top_items(&b);
        let vias = items
            .iter()
            .filter(|i| i.owner == Some(Owner::Via(0)) && matches!(i.prim, Prim::Circle { .. }));
        assert_eq!(vias.count(), lands, "x = {x}");
    }
}
