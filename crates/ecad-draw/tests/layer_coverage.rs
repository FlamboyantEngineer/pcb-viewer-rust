//! A single PCB layer deposits one coat everywhere, regardless of primitive overlap.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::tess::Mesh2;
use ecad_draw::{DrawLayer, Item, LayerKind, Owner, Prim, Pt, Rgba};
use ecad_model::Board;
use ecad_model::board::{Pad, PadShape, Track, Zone};
use ecad_model::geometry::{Color, Contour, Point, Polygon, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan};

fn box_ring(x: f32, y: f32, w: f32, h: f32) -> Vec<Pt> {
    vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
}

/// Count actual painted triangles at a sample away from edges.
fn coats(mesh: &Mesh2, at: Pt) -> Vec<Rgba> {
    let cross = |a: Pt, b: Pt| (b[0] - a[0]) * (at[1] - a[1]) - (at[0] - a[0]) * (b[1] - a[1]);
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            let sides = [cross(a, b), cross(b, c), cross(c, a)];
            if sides.iter().all(|d| *d > 0.0) || sides.iter().all(|d| *d < 0.0) {
                Some(mesh.colors[tri[0] as usize])
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_back_layer_has_one_ink_over_a_zone_pad_and_round_ended_tracks() {
    let mut board = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    let layer = Layer::BOTTOM_COPPER;
    board.layers.push(LayerInfo {
        color: Some(Color::rgb(0, 0, 0)),
        ..LayerInfo::new(layer, "Bottom")
    });
    let zone = Contour::rect(Point::from_mm(5.0, 4.0), Point::from_mm(10.0, 6.0));
    board.zones.push(Zone {
        layer,
        net: None,
        outline: zone.clone(),
        fill: vec![Polygon::simple(zone)],
        priority: 0,
        holes: Vec::new(),
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    board.pads.push(Pad {
        shape: PadShape::Rect,
        position: Point::from_mm(5.0, 5.0),
        size: Size::new(mm(1.8), mm(1.8)),
        copper: Some(LayerSpan::THROUGH),
        ..Pad::default()
    });
    for (from, to) in [(1.0, 5.0), (5.0, 8.0)] {
        board.tracks.push(Track {
            layer,
            width: mm(1.0),
            net: None,
            component: None,
            shape: Shape::Line {
                start: Point::from_mm(from, 5.0),
                end: Point::from_mm(to, 5.0),
            },
            id: None,
        });
    }
    let d = board_drawing(&board, &BoardOptions::default());
    let bottom = d.layer(&layer.key()).unwrap();
    assert!(bottom.needs_coverage_mesh());
    let expected = Rgba([0, 0, 0, 170]);
    assert_eq!(bottom.color, expected);
    assert!(bottom.items.iter().all(|i| i.color.is_none()));
    let original = bottom.items.clone();
    let mesh = Mesh2::board_layer(bottom);
    for p in [
        [0.731, 5.023],
        [1.213, 4.902],
        [4.861, 5.057],
        [5.127, 5.283],
        [8.23, 5.031],
        [9.62, 5.135],
    ] {
        assert_eq!(coats(&mesh, p), [expected], "overlap at {p:?}");
    }
    assert_eq!(bottom.items, original);
    let visible = |l: &DrawLayer| l.key == bottom.key;
    let hits = d.hit([5.12, 5.1], 0.05, visible);
    assert!(hits.contains(&Owner::Pad(0)));
    assert!(hits.contains(&Owner::Track(1)));
    assert_eq!(d.hit([5.12, 5.1], 0.05, |_| false).len(), 0);
    assert_ne!(
        d.layer(&Layer::TOP_COPPER.key()).unwrap().color,
        bottom.color
    );
}

#[test]
fn overlapping_mask_and_overlay_shapes_do_not_cancel_holes_or_repaint_joins() {
    for kind in [
        LayerKind::SolderMask,
        LayerKind::Silkscreen,
        LayerKind::Other,
    ] {
        let ink = Rgba([210, 43, 142, 130]);
        let mut layer = DrawLayer::new("overlay", "Test", kind, ink, true);
        assert!(layer.needs_coverage_mesh());
        let outer = box_ring(0.0, 0.0, 9.0, 6.0);
        let hole = box_ring(1.0, 1.0, 3.0, 3.0);
        layer.items.push(Item::new(Prim::Fill {
            rings: vec![outer, hole],
        }));
        let mut reverse = box_ring(3.0, 1.0, 4.0, 4.0);
        reverse.reverse();
        layer.items.push(Item::new(Prim::Fill {
            rings: vec![reverse],
        }));
        layer.items.push(Item::new(Prim::Circle {
            center: [4.0, 3.0],
            radius: 1.25,
            width: 0.0,
        }));
        layer.items.push(Item::new(Prim::Stroke {
            points: vec![[7.0, 5.0], [11.0, 5.0], [11.0, 7.0]],
            width: 1.5,
            closed: false,
        }));
        let mut clear = Item::new(Prim::Fill {
            rings: vec![box_ring(5.0, 1.0, 1.0, 1.0)],
        });
        clear.clear = true;
        layer.items.push(clear);
        let mesh = Mesh2::board_layer(&layer);
        for p in [[4.28, 3.05], [3.21, 1.32], [7.149, 5.211], [10.76, 5.239]] {
            assert_eq!(coats(&mesh, p), [ink], "{kind:?} {p:?}");
        }
        for p in [[2.0, 2.122], [5.47, 1.71], [9.32, 2.3]] {
            assert_eq!(coats(&mesh, p).len(), 0, "{kind:?} {p:?}");
        }
    }
}

#[test]
fn circular_clearances_and_authored_colors_survive_projection_at_large_offsets() {
    let ink = Rgba([255, 2, 18, 127]);
    let contrast = Rgba([1, 245, 3, 127]);
    let mut layer = DrawLayer::new("front", "Test", LayerKind::Copper, ink, true);
    let center = [1420.0, 831.0];
    layer.items.push(Item::new(Prim::Circle {
        center,
        radius: 1.2,
        width: 0.2,
    }));
    layer.items.push(Item::new(Prim::Circle {
        center,
        radius: 1.2,
        width: 0.2,
    }));
    layer.items.push(
        Item::new(Prim::Fill {
            rings: vec![box_ring(1421.0, 830.0, 0.4, 2.0)],
        })
        .color(Some(contrast.with_alpha(255))),
    );
    let mesh = Mesh2::board_layer(&layer);
    assert_eq!(coats(&mesh, [1420.45, 831.03]).len(), 0);
    assert_eq!(coats(&mesh, [1418.79, 831.03]), [ink]);
    assert_eq!(coats(&mesh, [1421.23, 831.03]), [contrast]);
}

fn area(mesh: &Mesh2) -> f32 {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
        })
        .sum()
}

/// DR1, CONTRACT D7: a clear item erases only what the layer drew before it.
#[test]
fn clear_polarity_erases_only_earlier_items() {
    let ink = Rgba::hex(0xc8_3434);
    let mut layer = DrawLayer::new("gbr", "Gerber", LayerKind::Copper, ink, true);
    layer.items.push(Item::new(Prim::Fill {
        rings: vec![box_ring(0.0, 0.0, 10.0, 10.0)],
    }));
    let mut clear = Item::new(Prim::Fill {
        rings: vec![box_ring(2.0, 2.0, 6.0, 6.0)],
    });
    clear.clear = true;
    layer.items.push(clear);
    layer.items.push(Item::new(Prim::Fill {
        rings: vec![box_ring(4.0, 4.0, 2.0, 2.0)],
    }));
    let mesh = Mesh2::board_layer(&layer);
    assert_eq!(coats(&mesh, [5.1, 4.7]), [ink], "later dark item survives");
    assert_eq!(coats(&mesh, [3.1, 2.7]).len(), 0, "cleared window");
    assert_eq!(coats(&mesh, [1.1, 0.7]), [ink]);
    assert!((area(&mesh) - 68.0).abs() < 1e-3, "area {}", area(&mesh));

    // A second clear run cuts through the later dark item as well, and a third dark
    // item drawn afterwards stays.
    let mut clear = Item::new(Prim::Fill {
        rings: vec![box_ring(4.5, 0.0, 1.0, 10.0)],
    });
    clear.clear = true;
    layer.items.push(clear);
    layer.items.push(Item::new(Prim::Stroke {
        points: vec![[5.0, 0.5], [5.0, 1.5]],
        width: 0.4,
        closed: false,
    }));
    let mesh = Mesh2::board_layer(&layer);
    assert_eq!(coats(&mesh, [5.1, 4.7]).len(), 0);
    assert_eq!(coats(&mesh, [5.03, 8.2]).len(), 0);
    assert_eq!(coats(&mesh, [5.07, 1.13]), [ink]);
    assert_eq!(coats(&mesh, [4.2, 5.3]), [ink]);
}

/// DR5, S3-6: every outline is substrate, cut-outs are holes, and an island inside a
/// cut-out is solid again.
#[test]
fn substrate_covers_every_outline_and_islands_in_cutouts() {
    let mut board = Board::default();
    let r =
        |x: f64, y: f64, s: f64| Contour::rect(Point::from_mm(x, y), Point::from_mm(x + s, y + s));
    board.outlines.push(r(0.0, 0.0, 10.0));
    board.outlines.push(r(20.0, 0.0, 10.0));
    board.cutouts.push(r(2.0, 2.0, 6.0));
    board.outlines.push(r(4.0, 4.0, 2.0));
    let d = board_drawing(&board, &BoardOptions::default());
    let (rings, color) = d.substrate.unwrap();
    let mut mesh = Mesh2::default();
    mesh.fill_even_odd(&rings, color);
    assert!(
        (area(&mesh) - (100.0 + 100.0 - 36.0 + 4.0)).abs() < 1e-3,
        "{}",
        area(&mesh)
    );
    assert_eq!(coats(&mesh, [25.1, 4.7]), [color], "second board");
    assert_eq!(coats(&mesh, [5.1, 4.7]), [color], "island");
    assert_eq!(coats(&mesh, [3.1, 2.7]).len(), 0, "cut-out");
}

/// DR7, CONTRACT D6: a negative plane is the zone area minus the layer's items and the
/// antipads of vias on another net; no via land is drawn.
#[test]
fn negative_plane_layers_draw_the_plane_minus_items_and_antipads() {
    use ecad_model::board::{Via, ViaProtection};
    let mut board = Board {
        copper_layer_count: 4,
        ..Board::default()
    };
    board.outlines.push(Contour::rect(
        Point::from_mm(0.0, 0.0),
        Point::from_mm(20.0, 20.0),
    ));
    let gnd = board.intern_net("GND");
    let sig = board.intern_net("SIG");
    let plane = Layer::Copper(1);
    board.negative_planes.push(plane);
    board.zones.push(Zone {
        layer: plane,
        net: Some(gnd),
        outline: Contour::rect(Point::from_mm(1.0, 1.0), Point::from_mm(19.0, 19.0)),
        fill: Vec::new(),
        priority: 0,
        holes: Vec::new(),
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    for (x, net) in [(5.0, Some(sig)), (15.0, Some(gnd))] {
        board.vias.push(Via {
            position: Point::from_mm(x, 10.0),
            diameter: mm(0.6),
            drill: mm(0.3),
            span: LayerSpan::THROUGH,
            net,
            mask: [ecad_model::board::ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
    }
    // A split line drawn on the plane removes copper.
    board.tracks.push(Track {
        layer: plane,
        width: mm(0.5),
        net: None,
        component: None,
        shape: Shape::Line {
            start: Point::from_mm(10.0, 1.0),
            end: Point::from_mm(10.0, 19.0),
        },
        id: None,
    });
    let d = board_drawing(&board, &BoardOptions::default());
    let l = d.layer(&plane.key()).unwrap();
    let mesh = Mesh2::board_layer(l);
    let ink = l.color;
    assert_eq!(coats(&mesh, [3.1, 3.3]), [ink], "plane copper");
    assert_eq!(
        coats(&mesh, [5.02, 10.03]).len(),
        0,
        "via on another net: antipad"
    );
    assert_eq!(
        coats(&mesh, [5.5, 10.03]).len(),
        0,
        "antipad reaches past the land"
    );
    assert_eq!(
        coats(&mesh, [15.02, 10.03]),
        [ink],
        "via on the plane's net: solid"
    );
    assert_eq!(coats(&mesh, [10.02, 7.03]).len(), 0, "split line");
    assert_eq!(coats(&mesh, [0.5, 0.5]).len(), 0, "outside the zone");
    assert!(
        !l.items
            .iter()
            .any(|i| i.owner == Some(Owner::Via(0)) && !i.clear)
    );

    // Without a zone the plane is the board area.
    board.zones.clear();
    let d = board_drawing(&board, &BoardOptions::default());
    let mesh = Mesh2::board_layer(d.layer(&plane.key()).unwrap());
    assert_eq!(coats(&mesh, [0.5, 0.7]).len(), 1);
    assert_eq!(
        coats(&mesh, [15.02, 10.03]).len(),
        0,
        "no zone net: every via clears"
    );
}

/// Mask and paste openings that are not pads reach the model as graphics on the mask and
/// paste layers (a KiCad track that also lists `F.Mask`, Altium pads and expansions on mask
/// or paste layers). The mask layer shows openings, so they are drawn there like a pad's
/// opening; a graphic with no outline and no fill draws nothing.
#[test]
fn mask_and_paste_graphics_are_drawn_like_pad_openings() {
    use ecad_model::board::Graphic;
    use ecad_model::geometry::Stroke;
    use ecad_model::layer::Side;
    let mut board = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    let mask = Layer::SolderMask(Side::Top);
    let graphic = |layer, shape, width, filled| Graphic {
        layer,
        shape,
        stroke: Stroke {
            width,
            ..Stroke::default()
        },
        filled,
        component: None,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    };
    let square = |x: f64| Shape::Rect {
        min: Point::from_mm(x - 1.0, -1.0),
        max: Point::from_mm(x + 1.0, 1.0),
        corner_radius: 0,
    };
    board.graphics = vec![
        graphic(
            mask,
            Shape::Line {
                start: Point::from_mm(-8.0, 0.0),
                end: Point::from_mm(-6.0, 0.0),
            },
            mm(1.0),
            false,
        ),
        graphic(Layer::SolderPaste(Side::Top), square(3.0), 0, true),
        graphic(mask, square(7.0), -1, false),
    ];
    board.pads.push(Pad {
        position: Point::from_mm(-1.0, 0.0),
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(2.0)),
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
        mask: [true, false],
        paste: [true, false],
        ..Pad::default()
    });
    let d = board_drawing(&board, &BoardOptions::default());
    let layer = d.layer(&mask.key()).unwrap();
    let opening = Mesh2::board_layer(layer);
    for at in [[-7.03, 0.07], [-1.03, 0.07]] {
        assert_eq!(coats(&opening, at), [layer.color], "opening at {at:?}");
    }
    let left = coats(&opening, [-5.03, 0.07]);
    assert!(left.is_empty(), "{left:?}");
    for at in [[6.0, 0.07], [7.03, 0.07]] {
        assert!(
            coats(&opening, at).is_empty(),
            "no outline, no fill at {at:?}"
        );
    }
    let paste = d.layer(&Layer::SolderPaste(Side::Top).key()).unwrap();
    let paste_mesh = Mesh2::board_layer(paste);
    assert_eq!(coats(&paste_mesh, [3.03, 0.07]), [paste.color]);
    assert_eq!(coats(&paste_mesh, [-1.03, 0.07]), [paste.color]);
}

/// DR18: an unfilled zone and a keep-out area are drawn as outlines and can be picked.
#[test]
fn unfilled_zones_and_keepouts_show_their_outline() {
    let mut board = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    for (keepout, x) in [(false, 0.0), (true, 20.0)] {
        board.zones.push(Zone {
            layer: Layer::TOP_COPPER,
            net: None,
            outline: Contour::rect(Point::from_mm(x, 0.0), Point::from_mm(x + 10.0, 10.0)),
            holes: Vec::new(),
            fill: Vec::new(),
            priority: 0,
            keepout: keepout.then_some(ecad_model::board::KeepOut::ALL),
            component: None,
            name: None,
            id: None,
            settings: None,
        });
    }
    let d = board_drawing(&board, &BoardOptions::default());
    let visible = |l: &DrawLayer| l.key == Layer::TOP_COPPER.key();
    for (i, x) in [(0, 0.0), (1, 20.0)] {
        let hits = d.hit([x + 0.5, 0.0], 0.05, visible);
        assert!(hits.contains(&Owner::Zone(i)), "{i}: {hits:?}");
    }
}

/// R10, KP18: unfilled zones and keep-outs are hairline outlines, holes included; a point in
/// a hole of a keep-out is not on it.
#[test]
fn zone_outlines_are_hairlines_and_include_their_holes() {
    let mut board = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    board.zones.push(Zone {
        layer: Layer::TOP_COPPER,
        net: None,
        outline: Contour::rect(Point::from_mm(0.0, 0.0), Point::from_mm(10.0, 10.0)),
        holes: vec![Contour::rect(
            Point::from_mm(4.0, 4.0),
            Point::from_mm(6.0, 6.0),
        )],
        fill: Vec::new(),
        priority: 0,
        keepout: Some(ecad_model::board::KeepOut::ALL),
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    let d = board_drawing(&board, &BoardOptions::default());
    let copper = d.layer(&Layer::TOP_COPPER.key()).unwrap();
    assert!(copper.items.iter().all(|i| matches!(
        i.prim,
        Prim::Stroke { width, .. } if width == ecad_draw::HAIRLINE
    )));
    // Dashes run along the hole's edge too.
    let on_hole = copper.items.iter().any(|i| match &i.prim {
        Prim::Stroke { points, .. } => points
            .iter()
            .any(|p| (p[0] - 4.0).abs() < 1e-4 && p[1] > 4.0 && p[1] < 6.0),
        _ => false,
    });
    assert!(on_hole);
    let visible = |l: &DrawLayer| l.key == Layer::TOP_COPPER.key();
    assert!(d.hit([4.0, 5.0], 0.05, visible).contains(&Owner::Zone(0)));
}

/// R4, AP16: a keep-out graphic on a copper layer is drawn in the keep-out style (dashed
/// hairlines around the area its stroke covers), never as copper, also on a negative plane.
#[test]
fn keepout_graphics_are_outlined_not_copper() {
    use ecad_model::board::{Graphic, KeepOut};
    use ecad_model::geometry::Stroke;
    for plane in [false, true] {
        let mut board = Board {
            copper_layer_count: 2,
            ..Board::default()
        };
        if plane {
            board.negative_planes.push(Layer::TOP_COPPER);
        }
        board.graphics.push(Graphic {
            layer: Layer::TOP_COPPER,
            shape: Shape::Line {
                start: Point::from_mm(0.0, 0.0),
                end: Point::from_mm(10.0, 0.0),
            },
            stroke: Stroke {
                width: mm(2.0),
                ..Stroke::default()
            },
            filled: false,
            component: None,
            net: None,
            clear: false,
            keepout: Some(KeepOut::ALL),
            id: None,
        });
        let d = board_drawing(&board, &BoardOptions::default());
        let copper = d.layer(&Layer::TOP_COPPER.key()).unwrap();
        let outline: Vec<&Item> = copper
            .items
            .iter()
            .filter(
                |i| matches!(i.prim, Prim::Stroke { width, .. } if width == ecad_draw::HAIRLINE),
            )
            .collect();
        assert!(outline.len() > 2, "plane {plane}: {:?}", copper.items);
        assert!(outline.iter().all(|i| !i.clear));
        // The dashes follow the edge of the 2 mm band, one millimetre off the centre line.
        for i in &outline {
            let Prim::Stroke { points, .. } = &i.prim else {
                unreachable!()
            };
            for p in points {
                let d = ecad_draw::dist_to_polyline(&[[0.0, 0.0], [10.0, 0.0]], false, *p);
                assert!((d - 1.0).abs() < 0.01, "{p:?}");
            }
        }
        // No item of the keep-out paints copper at its centre line.
        let mesh = Mesh2::board_layer(copper);
        assert!(
            coats(&mesh, [5.0, 0.0]).is_empty() || plane,
            "plane {plane}"
        );
        assert!(
            copper
                .items
                .iter()
                .all(|i| !matches!(i.prim, Prim::Stroke { width, .. } if width > 1.0))
        );
    }
}

/// KP18: a via lands on each copper layer with that layer's diameter (none where it is not
/// larger than the drill), and paste openings grow per axis with the paste ratio.
#[test]
fn via_lands_per_layer_and_paste_per_axis() {
    use ecad_model::board::{Via, ViaMask, ViaProtection};
    use ecad_model::layer::Side;
    let mut board = Board {
        copper_layer_count: 4,
        ..Board::default()
    };
    board.vias.push(Via {
        position: Point::from_mm(0.0, 0.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: vec![(Layer::Copper(1), mm(0.9)), (Layer::Copper(2), mm(0.3))],
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    board.pads.push(Pad {
        shape: PadShape::Rect,
        position: Point::from_mm(10.0, 0.0),
        size: Size::new(mm(2.0), mm(1.0)),
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
        paste: [true, false],
        paste_margin: Some(mm(0.1)),
        paste_margin_ratio: Some(0.1),
        ..Pad::default()
    });
    let d = board_drawing(&board, &BoardOptions::default());
    let land = |l: Layer| {
        d.layer(&l.key())
            .unwrap()
            .items
            .iter()
            .filter(|i| i.owner == Some(Owner::Via(0)))
            .map(|i| match i.prim {
                Prim::Circle { radius, .. } => radius,
                ref p => panic!("{p:?}"),
            })
            .collect::<Vec<f32>>()
    };
    assert_eq!(land(Layer::TOP_COPPER), [0.3]);
    assert_eq!(land(Layer::Copper(1)), [0.45]);
    let none = land(Layer::Copper(2));
    assert!(none.is_empty(), "{none:?}");
    assert_eq!(land(Layer::BOTTOM_COPPER), [0.3]);

    // 2 x 1 mm grows by 0.1 + 0.2 per side in x and 0.1 + 0.1 in y: 2.6 x 1.4 mm.
    let paste = d.layer(&Layer::SolderPaste(Side::Top).key()).unwrap();
    let b = paste.bounds();
    let s = b.size();
    assert!(
        (s[0] - 2.6).abs() < 1e-4 && (s[1] - 1.4).abs() < 1e-4,
        "{s:?}"
    );
}

/// KP18: on a negative plane, a zone's holes are not plane copper and a via in a hole is
/// not connected to the zone's net.
#[test]
fn negative_plane_zones_keep_their_holes() {
    use ecad_model::board::{Via, ViaMask, ViaProtection};
    let mut board = Board {
        copper_layer_count: 4,
        negative_planes: vec![Layer::Copper(1)],
        ..Board::default()
    };
    board.nets.push(ecad_model::board::Net::new("GND"));
    board.zones.push(Zone {
        layer: Layer::Copper(1),
        net: Some(0),
        outline: Contour::rect(Point::from_mm(0.0, 0.0), Point::from_mm(20.0, 20.0)),
        holes: vec![Contour::rect(
            Point::from_mm(5.0, 5.0),
            Point::from_mm(15.0, 15.0),
        )],
        fill: Vec::new(),
        priority: 0,
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    for x in [2.0, 10.0] {
        board.vias.push(Via {
            position: Point::from_mm(x, 10.0),
            diameter: mm(0.6),
            drill: mm(0.3),
            span: LayerSpan::THROUGH,
            net: Some(0),
            mask: [ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
    }
    let plane = ecad_draw::board::negative_plane(&board, Layer::Copper(1)).unwrap();
    // Only the via in the hole is isolated.
    assert_eq!(plane.antipads.len(), 1);
    let d = board_drawing(&board, &BoardOptions::default());
    let mesh = Mesh2::board_layer(d.layer(&Layer::Copper(1).key()).unwrap());
    assert!(!coats(&mesh, [1.0, 2.3]).is_empty(), "plane copper");
    assert!(coats(&mesh, [8.0, 9.3]).is_empty(), "hole");
}

#[test]
fn overlapping_cuts_and_edge_notches_remove_substrate_and_negative_copper() {
    let p = Point::from_mm;
    let board = Board {
        outlines: vec![Contour::rect(p(0.0, 0.0), p(10.0, 10.0))],
        cutouts: vec![
            Contour::rect(p(-2.0, 4.0), p(2.0, 6.0)),
            Contour::rect(p(3.0, 3.0), p(6.0, 6.0)),
            // Opposite winding must still remove the overlap.
            Contour::from_points(&[p(4.0, 4.0), p(4.0, 7.0), p(7.0, 7.0), p(7.0, 4.0)]),
        ],
        negative_planes: vec![Layer::TOP_COPPER],
        ..Board::default()
    };
    let d = board_drawing(&board, &BoardOptions::default());
    let (rings, color) = d.substrate.as_ref().unwrap();
    let mut substrate = Mesh2::default();
    substrate.fill_even_odd(rings, *color);
    let copper = Mesh2::board_layer(d.layer("top_copper").unwrap());
    for mesh in [&substrate, &copper] {
        assert!((area(mesh) - 82.0).abs() < 1e-3, "{}", area(mesh));
        assert!(coats(mesh, [0.7, 5.2]).is_empty(), "edge notch");
        assert!(coats(mesh, [5.2, 5.3]).is_empty(), "overlap");
    }
}

#[test]
fn drill_centres_determine_plane_connections_after_pad_rotation() {
    use ecad_model::board::Drill;
    let plane = Layer::Copper(1);
    let mut board = Board {
        negative_planes: vec![plane],
        ..Board::default()
    };
    board.zones.push(Zone {
        layer: plane,
        net: Some(0),
        outline: Contour::rect(Point::ZERO, Point::from_mm(10.0, 10.0)),
        fill: Vec::new(),
        priority: 0,
        holes: Vec::new(),
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    for (y, offset) in [(9.5, 1.0), (10.5, -1.0)] {
        board.pads.push(Pad {
            position: Point::from_mm(5.0, y),
            rotation: 90.0,
            net: Some(0),
            drill: Some(Drill {
                diameter: mm(0.2),
                offset: Point::from_mm(offset, 0.0),
                plated: true,
                ..Drill::default()
            }),
            ..Pad::default()
        });
    }
    let cuts = ecad_draw::board::negative_plane(&board, plane)
        .unwrap()
        .antipads;
    assert_eq!(cuts.len(), 1);
    assert!(cuts[0].bbox().center().distance(Point::from_mm(5.0, 10.5)) < 1000.0);
}

#[test]
fn a_split_plane_also_stops_at_routed_edges() {
    let p = Point::from_mm;
    let board = Board {
        outlines: vec![Contour::rect(p(0.0, 0.0), p(10.0, 10.0))],
        cutouts: vec![Contour::rect(p(3.0, 3.0), p(5.0, 5.0))],
        negative_planes: vec![Layer::TOP_COPPER],
        zones: vec![Zone {
            layer: Layer::TOP_COPPER,
            net: Some(0),
            outline: Contour::rect(p(1.0, 1.0), p(15.0, 9.0)),
            fill: Vec::new(),
            priority: 0,
            holes: Vec::new(),
            keepout: None,
            component: None,
            name: None,
            id: None,
            settings: None,
        }],
        ..Board::default()
    };
    let d = board_drawing(&board, &BoardOptions::default());
    let copper = Mesh2::board_layer(d.layer("top_copper").unwrap());
    assert!((area(&copper) - 68.0).abs() < 1e-3, "{}", area(&copper));
    assert_eq!(coats(&copper, [4.1, 4.3]).len(), 0);
    assert_eq!(coats(&copper, [12.1, 4.3]).len(), 0);
}
