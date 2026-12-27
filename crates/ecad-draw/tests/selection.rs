//! Geometric targets for selecting objects independently of their decorations.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Bounds, Owner};
use ecad_model::Board;
use ecad_model::board::{Component, Pad, PadShape};
use ecad_model::geometry::{Point, Size, mm};
use ecad_model::layer::{LayerSpan, Side};
use ecad_model::schematic::{Pin, SchSymbol, Sheet, SheetSymbol};

#[test]
fn cleared_artwork_only_hides_earlier_owners_on_the_same_layer() {
    use ecad_draw::{DrawLayer, Item, LayerKind, Prim, Rgba};

    let mut drawing = board_drawing(&Board::default(), &BoardOptions::default());
    let disk = |radius| {
        Item::new(Prim::Circle {
            center: [0.0, 0.0],
            radius,
            width: 0.0,
        })
    };
    let mut lower = DrawLayer::new("bottom", "Bottom", LayerKind::Copper, Rgba::hex(1), true);
    lower.items.push(disk(5.0).owner(Some(Owner::Zone(0))));
    let mut top = DrawLayer::new("top", "Top", LayerKind::Copper, Rgba::hex(2), true);
    top.items.push(disk(5.0).owner(Some(Owner::Zone(1))));
    let mut clear = disk(3.0);
    clear.clear = true;
    top.items.push(clear);
    top.items.push(disk(1.0).owner(Some(Owner::Pad(0))));
    drawing.layers = vec![lower, top];
    assert_eq!(drawing.hit([2.0, 0.0], 0.1, |_| true), [Owner::Zone(0)]);
    assert_eq!(
        drawing.hit([0.0, 0.0], 0.0, |_| true),
        [Owner::Pad(0), Owner::Zone(0)]
    );
    assert_eq!(
        drawing.hit([3.1, 0.0], 0.5, |_| true),
        [Owner::Zone(0), Owner::Zone(1)]
    );
}

#[test]
fn rotated_images_do_not_capture_the_empty_corners_of_their_bounds() {
    use ecad_draw::{DrawLayer, Item, LayerKind, Prim, Rgba};
    let mut drawing = board_drawing(&Board::default(), &BoardOptions::default());
    let mut layer = DrawLayer::new("image", "Image", LayerKind::Other, Rgba::hex(3), true);
    layer.items.push(
        Item::new(Prim::Image {
            min: [-5.0, -1.0],
            max: [5.0, 1.0],
            rotation: 45.0,
            image: 0,
            opacity: 1.0,
        })
        .owner(Some(Owner::Component(0))),
    );
    drawing.layers = vec![layer];
    assert_eq!(
        drawing.hit([3.0, 3.0], 0.0, |_| true),
        [Owner::Component(0)]
    );
    assert_eq!(drawing.hit([-3.0, 3.0], 0.0, |_| true).len(), 0);
}

#[test]
fn sheet_target_includes_empty_interior_but_excludes_titles_and_stroke_slop() {
    let sheet = Sheet {
        sheet_symbols: vec![SheetSymbol {
            name: "A very long title outside the frame".into(),
            file_name: "long-controller-subsystem.kicad_sch".into(),
            position: Point::new(mm(90.0), mm(-20.0)),
            size: Size::new(mm(20.0), mm(10.0)),
            ..SheetSymbol::default()
        }],
        ..Sheet::default()
    };
    for theme in [SheetTheme::kicad(), SheetTheme::altium()] {
        let d = sheet_drawing(&sheet, &theme);
        let owner = Owner::SheetSymbol(0);
        assert_eq!(
            d.owner_bounds(|_| true)[&owner],
            Bounds {
                min: [90.0, -30.0],
                max: [110.0, -20.0]
            }
        );
        assert_eq!(d.hit([100.0, -25.0], 0.0, |_| true), [owner]);
        assert_eq!(d.hit([100.0, -25.0], 0.0, |_| false), Vec::<Owner>::new());
        for point in [[90.0, -19.9], [100.0, -30.1], [110.1, -25.0]] {
            assert_eq!(d.hit(point, 1.0, |_| true), Vec::<Owner>::new());
        }
    }
}

#[test]
fn unit_outline_includes_only_its_visible_pin_segments_and_keeps_pin_picking_independent() {
    let sheet = Sheet {
        symbols: vec![
            SchSymbol {
                designator: "U1".into(),
                unit: 1,
                pins: vec![
                    Pin {
                        position: Point::new(mm(-5.0), 0),
                        length: mm(5.0),
                        direction: 0.0,
                        show_name: true,
                        name: "A very long name outside the pin segment".into(),
                        ..Pin::default()
                    },
                    Pin {
                        position: Point::new(mm(-15.0), 0),
                        hidden: true,
                        ..Pin::default()
                    },
                ],
                ..SchSymbol::default()
            },
            SchSymbol {
                designator: "U1".into(),
                unit: 2,
                position: Point::new(mm(50.0), 0),
                ..SchSymbol::default()
            },
        ],
        ..Sheet::default()
    };
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    assert_eq!(
        d.targets.outlines[&Owner::Symbol(0)],
        Bounds {
            min: [-5.0, 0.0],
            max: [0.0, 0.0]
        }
    );
    let hits = d.hit([-3.0, 0.0], 0.01, |_| true);
    assert!(hits.contains(&Owner::Pin { symbol: 0, pin: 0 }));
    assert!(!hits.contains(&Owner::Symbol(0)));
    assert!(!hits.contains(&Owner::Symbol(1)));
}

#[test]
fn only_the_viewed_placement_is_pickable_even_for_through_pads() {
    let mut board = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    for (i, side) in [Side::Top, Side::Bottom].into_iter().enumerate() {
        board.components.push(Component {
            side,
            ..Component::default()
        });
        board.pads.push(Pad {
            component: Some(i),
            size: Size::new(mm(2.0), mm(2.0)),
            shape: PadShape::Rect,
            copper: Some(LayerSpan::THROUGH),
            ..Pad::default()
        });
    }
    for (i, side) in [Side::Top, Side::Bottom].into_iter().enumerate() {
        let d = board_drawing(
            &board,
            &BoardOptions {
                side,
                ..BoardOptions::default()
            },
        );
        let area = Bounds {
            min: [0.4, 0.4],
            max: [1.5, 1.5],
        };
        for hits in [
            d.hit([0.0, 0.0], 0.0, |_| true),
            d.intersecting(&area, |_| true),
        ] {
            assert!(hits.contains(&Owner::Pad(i)));
            assert!(hits.contains(&Owner::Component(i)));
            assert!(!hits.contains(&Owner::Pad(1 - i)));
            assert!(!hits.contains(&Owner::Component(1 - i)));
        }
        assert!(d.owner_bounds(|_| true).contains_key(&Owner::Pad(1 - i)));
        // PV-DRAW-4.5: the box cuts through what it touches, and a wide one encloses it.
        let owners = d.owner_bounds(|_| true);
        assert_eq!(d.enclosed_in(&owners, &area), []);
        let wide = Bounds {
            min: [-9.0, -9.0],
            max: [9.0, 9.0],
        };
        let inside = d.enclosed_in(&owners, &wide);
        assert_eq!(inside, d.intersecting(&wide, |_| true));
        assert!(inside.contains(&Owner::Pad(i)) && !inside.contains(&Owner::Pad(1 - i)));
    }
}

#[test]
fn repeated_field_values_retain_their_own_index_and_bounds() {
    use ecad_model::geometry::{Text, TextStyle};
    use ecad_model::schematic::Field;
    let field = |x, visible| Field {
        name: "Value".into(),
        text: Text {
            text: "GND".into(),
            position: Point::new(mm(x), mm(2.0)),
            rotation: 0.0,
            style: TextStyle::default(),
            visible,
        },
        role: ecad_model::schematic::FieldRole::Value,
        show_name: false,
    };
    let sheet = Sheet {
        symbols: vec![SchSymbol {
            fields: vec![field(5.0, false), field(10.0, true), field(20.0, true)],
            ..SchSymbol::default()
        }],
        ..Sheet::default()
    };
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let bounds = d.owner_bounds(|_| true);
    assert!(!bounds.contains_key(&Owner::Field {
        symbol: 0,
        field: 0
    }));
    for field in 1..=2 {
        let owner = Owner::Field { symbol: 0, field };
        let b = bounds[&owner];
        assert_eq!(d.hit(b.center(), 0.0, |_| true), [owner]);
        assert!(
            !d.hit([b.min[0] - 0.1, b.center()[1]], 3.0, |_| true)
                .contains(&owner)
        );
        assert!(!bounds[&Owner::Symbol(0)].contains(b.center()));
    }
}
