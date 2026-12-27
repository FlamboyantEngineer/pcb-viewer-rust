//! Synthetic boards for coating, plating and artwork geometry.

use ecad_model::board::{
    Board, BoardText, Graphic, Pad, PadKind, PadShape, TextFrame, TextRole, Track, Via,
    ViaProtection, Zone,
};
use ecad_model::geometry::{
    Color, Contour, HAlign, Point, Polygon, Shape, Size, Stroke, Text, TextStyle, mm,
};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::stackup::SurfaceFinish;
use pcb_scene3d::{Material, Scene, SceneOptions, build_scene, mat};

fn board() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(-10.0, -5.0),
            Point::from_mm(10.0, 5.0),
        )],
        ..Board::default()
    }
}

fn pad(x: f64, margin: f64) -> Pad {
    Pad {
        position: Point::from_mm(x, 0.0),
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(2.0)),
        mask: [true; 2],
        mask_margin: Some(mm(margin)),
        ..Pad::default()
    }
}

fn rect(layer: Layer, half_width: f64, clear: bool) -> Graphic {
    Graphic {
        layer,
        shape: Shape::Rect {
            min: Point::from_mm(-half_width, -1.0),
            max: Point::from_mm(half_width, 1.0),
            corner_radius: 0,
        },
        stroke: Stroke::default(),
        filled: true,
        component: None,
        net: None,
        clear,
        keepout: None,
        id: None,
    }
}

// Intersect a perpendicular ray with horizontal triangles, excluding walls.
fn covers(scene: &Scene, name: &str, x: f32) -> bool {
    let Some(mesh) = scene.meshes.iter().find(|m| m.name == name) else {
        return false;
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
        let [a, b, c] = tri.map(|idx| mesh.positions[idx as usize]);
        let edge =
            |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]) * (0.07 - p[1]) - (q[1] - p[1]) * (x - p[0]);
        let d = [edge(a, b), edge(b, c), edge(c, a)];
        let area = d.iter().sum::<f32>();
        area.abs() > 1e-8 && d.iter().all(|v| *v * area.signum() >= -1e-7)
    })
}

#[test]
fn plating_requires_both_an_opening_and_a_land() {
    let mut b = board();
    b.pads = vec![
        pad(-3.0, -0.25),
        pad(0.0, 0.25),
        // An opening without a land. Plating is a property of the hole (CONTRACT D4), so the
        // land is left out through the copper span, not through the pad kind.
        Pad {
            kind: PadKind::NonPlated,
            copper: None,
            paste: [true; 2],
            ..pad(3.0, 0.0)
        },
        Pad {
            mask: [false; 2],
            ..pad(6.0, 0.0)
        },
    ];
    let scene = build_scene(&b, &SceneOptions::default());
    for tag in ["top", "bottom"] {
        let hit = |name: &str, x| covers(&scene, &format!("{name}_{tag}"), x);
        // A reduced aperture exposes only the centre of the first pad.
        assert!(hit("finish", -3.0));
        assert!(hit("copper", -2.1));
        assert!(!hit("finish", -2.1));
        assert!(hit("mask", -2.1));
        assert!(hit("mask_relief", -2.1));
        // Expansion uncovers a rim of substrate without plating it.
        assert!(hit("finish", 0.9));
        assert!(!hit("mask", 1.1));
        assert!(!hit("finish", 1.1));
        assert!(hit("mask", 1.4));
        assert!(hit("paste", 3.0));
        assert!(!hit("copper", 3.0));
        assert!(!hit("finish", 3.0));
        assert!(!hit("mask", 3.0));
        assert!(!hit("finish", 6.0));
        assert!(hit("mask_relief", 6.0));
    }
}

#[test]
fn fabrication_artwork_obeys_polarity_cutouts_and_side() {
    let mut b = board();
    let mask = Layer::SolderMask(Side::Top);
    b.graphics = vec![
        rect(Layer::TOP_COPPER, 9.0, false),
        rect(mask, 5.0, false),
        rect(mask, 3.0, true),
        rect(mask, 1.0, false),
        rect(Layer::Silkscreen(Side::Top), 9.0, false),
    ];
    b.cutouts.push(Contour::rect(
        Point::from_mm(6.0, -1.0),
        Point::from_mm(8.0, 1.0),
    ));
    let scene = build_scene(&b, &SceneOptions::default());
    for (x, open) in [(0.0, true), (2.0, false), (4.0, true), (5.5, false)] {
        assert_eq!(covers(&scene, "mask_top", x), !open);
        assert_eq!(covers(&scene, "mask_relief_top", x), !open);
        assert_eq!(covers(&scene, "finish_top", x), open);
        assert_eq!(covers(&scene, "silkscreen_top", x), !open);
        assert!(covers(&scene, "mask_bottom", x));
    }
    for m in &scene.meshes {
        assert!(!covers(&scene, &m.name, 7.0), "{} crosses cutout", m.name);
    }
}

/// Mask and paste openings that are not pads reach the model as graphics on the mask and
/// paste layers (a KiCad track that also lists `F.Mask`, Altium pads and expansions on mask
/// or paste layers). They open the mask and expose the copper under them like a pad's
/// opening; a graphic with no outline and no fill opens nothing.
#[test]
fn mask_and_paste_graphics_open_the_coat_like_pad_openings() {
    let mut b = board();
    let top_mask = Layer::SolderMask(Side::Top);
    let line = |x0: f64, x1: f64| Shape::Line {
        start: Point::from_mm(x0, 0.0),
        end: Point::from_mm(x1, 0.0),
    };
    // A track whose first half is also drawn on the mask layer.
    b.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(1.0),
        shape: line(-8.0, -4.0),
        net: None,
        component: None,
        id: None,
    });
    let square = |x: f64| Shape::Rect {
        min: Point::from_mm(x - 1.0, -1.0),
        max: Point::from_mm(x + 1.0, 1.0),
        corner_radius: 0,
    };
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
    b.graphics = vec![
        graphic(top_mask, line(-8.0, -6.0), mm(1.0), false),
        graphic(Layer::SolderPaste(Side::Top), square(3.0), 0, true),
        // No outline, no fill: nothing, not even a hairline along its edge at x = 6.
        graphic(top_mask, square(7.0), -1, false),
    ];
    b.pads = vec![pad(-1.0, 0.0)];
    let scene = build_scene(&b, &SceneOptions::default());
    let hit = |name: &str, x| covers(&scene, name, x);
    // The graphic's opening, like the pad's: no mask, finish on the copper under it.
    for x in [-7.0, -1.0] {
        assert!(!hit("mask_top", x), "mask at {x}");
        assert!(!hit("mask_relief_top", x), "relief at {x}");
        assert!(hit("finish_top", x), "finish at {x}");
    }
    // The rest of the track stays under the mask.
    assert!(hit("mask_top", -5.0));
    assert!(hit("mask_relief_top", -5.0));
    assert!(!hit("finish_top", -5.0));
    assert!(hit("paste_top", 3.0));
    assert!(!hit("paste_top", 5.0));
    for x in [6.0, 7.0] {
        assert!(hit("mask_top", x), "unstroked unfilled graphic at {x}");
    }
    assert!(hit("mask_bottom", -7.0));
}

#[test]
fn board_finish_selects_exposed_pad_material() {
    let mut b = board();
    b.pads.push(pad(0.0, 0.0));
    for (finish, expected) in [
        (None, "gold"),
        (Some("None"), "gold"),
        (Some("ENIG"), "gold"),
        (Some("HASL lead-free"), "tin"),
        (Some("Immersion Tin"), "tin"),
        (Some("Hot Air Solder Leveling"), "tin"),
        (Some("OSP"), "copper"),
    ] {
        b.finish = finish.map(str::to_owned);
        let scene = build_scene(&b, &SceneOptions::default());
        let sides = [mat::FINISH, mat::BOTTOM_FINISH];
        assert_eq!(
            sides.map(|i| scene.materials[i].name.as_str()),
            [expected; 2]
        );
        assert_eq!(
            scene
                .meshes
                .iter()
                .filter(|m| sides.contains(&m.material))
                .count(),
            2
        );
        assert_eq!(scene.materials[mat::COPPER].name, "copper");
    }
}

#[test]
fn coatings_use_side_colors_then_board_defaults_unless_overridden() {
    let mut b = board();
    let red = Color::rgb(175, 12, 10);
    let blue = Color::rgb(0, 29, 150);
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    b.mask_color = Some(red);
    b.silkscreen_color = Some(white);
    for (layer, material, color) in [
        (
            Layer::SolderMask(Side::Bottom),
            StackMaterial::SolderMask,
            blue,
        ),
        (
            Layer::Silkscreen(Side::Top),
            StackMaterial::Silkscreen,
            black,
        ),
    ] {
        b.stackup.push(StackEntry {
            layer: Some(layer),
            material,
            thickness: mm(0.02),
            name: String::new(),
            color: Some(color),
            ..Default::default()
        });
    }
    let palette = |opts: &SceneOptions| {
        let scene = build_scene(&b, opts);
        [mat::MASK, mat::BOTTOM_MASK, mat::SILK, mat::BOTTOM_SILK].map(|i| scene.materials[i].color)
    };
    let linear = |c| Material::srgb("", c, 0.0, 0.0).color;
    assert_eq!(
        palette(&SceneOptions::default()),
        [red, blue, black, white].map(linear)
    );
    let opts = SceneOptions {
        mask_color: Some(black),
        silk_color: Some(white),
        ..SceneOptions::default()
    };
    assert_eq!(palette(&opts), [black, black, white, white].map(linear));
}

#[test]
fn bare_board_has_only_drilled_laminate() {
    let mut b = board();
    b.pads.push(pad(3.0, 0.0));
    b.vias.push(Via {
        position: Point::ZERO,
        diameter: mm(1.2),
        drill: mm(0.6),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ecad_model::board::ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    let scene = build_scene(
        &b,
        &SceneOptions {
            surface: false,
            ..SceneOptions::default()
        },
    );
    assert!(scene.meshes.iter().all(|m| m.material == mat::LAMINATE));
    assert!(!covers(&scene, "board_faces", 0.0));
    assert!(covers(&scene, "board_faces", 0.4));
}

#[test]
fn tenting_suppresses_the_via_window_but_keeps_independent_pad_openings() {
    let mut b = board();
    b.vias.push(Via {
        position: Point::ZERO,
        diameter: mm(1.2),
        drill: mm(0.6),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ecad_model::board::ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    b.pads.push(Pad {
        mask: [true, false],
        ..pad(0.0, 0.0)
    });
    let scene = build_scene(&b, &SceneOptions::default());
    for (tag, covered) in [("top", false), ("bottom", true)] {
        let hit = |name: &str, x| covers(&scene, &format!("{name}_{tag}"), x);
        assert_eq!(hit("mask", 0.0), covered);
        assert!(!hit("copper", 0.0));
        assert!(!hit("finish", 0.0));
        assert!(!hit("mask_relief", 0.0));
        assert!(hit("copper", 0.45));
        assert_eq!(hit("finish", 0.45), !covered);
        assert_eq!(hit("mask_relief", 0.45), covered);
    }
}

#[test]
fn mask_region_preserves_holes_and_applies_only_to_its_own_face() {
    let mut b = board();
    let outline = Contour::rect(Point::from_mm(-4.0, -2.0), Point::from_mm(4.0, 2.0));
    let island = Contour::rect(Point::from_mm(-1.0, -1.0), Point::from_mm(1.0, 1.0));
    b.zones.push(Zone {
        layer: Layer::SolderMask(Side::Bottom),
        net: None,
        fill: vec![Polygon {
            outline: outline.clone(),
            holes: vec![island],
        }],
        outline,
        priority: 0,
        holes: Vec::new(),
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    b.graphics.push(rect(Layer::BOTTOM_COPPER, 8.0, false));
    let scene = build_scene(&b, &SceneOptions::default());
    for (x, open) in [(0.0, false), (2.0, true), (5.0, false)] {
        assert_eq!(covers(&scene, "mask_bottom", x), !open);
        assert_eq!(covers(&scene, "finish_bottom", x), open);
        assert!(covers(&scene, "mask_top", x));
    }
}

// Like `covers`, at any point of the board plane.
fn covers_xy(scene: &Scene, name: &str, [x, y]: [f32; 2]) -> bool {
    let Some(mesh) = scene.meshes.iter().find(|m| m.name == name) else {
        return false;
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
        let [a, b, c] = tri.map(|idx| mesh.positions[idx as usize]);
        let edge =
            |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
        let d = [edge(a, b), edge(b, c), edge(c, a)];
        let area = d.iter().sum::<f32>();
        area.abs() > 1e-8 && d.iter().all(|v| *v * area.signum() >= -1e-7)
    })
}

// Whether the 2D mesh paints `at`.
fn paints(mesh: &ecad_draw::tess::Mesh2, [x, y]: [f32; 2]) -> bool {
    mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
        let [a, b, c] = tri.map(|idx| mesh.positions[idx as usize]);
        let edge =
            |p: [f32; 2], q: [f32; 2]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
        let d = [edge(a, b), edge(b, c), edge(c, a)];
        let area = d.iter().sum::<f32>();
        area.abs() > 1e-8 && d.iter().all(|v| *v * area.signum() >= -1e-7)
    })
}

fn silk_text(text: &str, rotation: f64, mirrored: bool, knockout: bool) -> BoardText {
    BoardText {
        layer: Layer::Silkscreen(Side::Top),
        text: Text {
            text: text.into(),
            position: Point::ZERO,
            rotation,
            style: TextStyle {
                height: mm(2.0),
                mirrored,
                ..TextStyle::default()
            },
            visible: true,
        },
        role: TextRole::Plain,
        component: None,
        knockout,
        frame: None,
        id: None,
    }
}

/// DR3 in 3D: knockout stroke text is the 2D drawing's plate with the glyphs removed, also
/// from silkscreen drawn under it; both views agree at the probes.
#[test]
fn knockout_silkscreen_text_is_a_plate_with_the_glyphs_removed_in_both_views() {
    for knockout in [false, true] {
        let mut b = board();
        let t = silk_text("-", 30.0, false, knockout);
        let prim = ecad_draw::board::board_text_prim(&t);
        let stroke = &prim.stroke_text().unwrap().strokes[0];
        let glyph = [
            f32::midpoint(stroke[0][0], stroke[1][0]),
            f32::midpoint(stroke[0][1], stroke[1][1]),
        ];
        let Some(ecad_draw::Prim::Fill { rings }) = ecad_draw::board::knockout_plate(&prim) else {
            panic!("stroke text has a plate");
        };
        let ring = &rings[0];
        let centre = [0, 1].map(|i| ring.iter().map(|p| p[i]).sum::<f32>() / 4.0);
        // Inside the plate near a corner, away from the glyph.
        let margin = [0, 1].map(|i| centre[i] + 0.8 * (ring[2][i] - centre[i]));
        // Silkscreen drawn earlier under the glyph: erased by a knockout glyph too.
        b.graphics.push(Graphic {
            layer: Layer::Silkscreen(Side::Top),
            shape: Shape::Circle {
                center: Point::from_mm(f64::from(glyph[0]), f64::from(glyph[1])),
                radius: mm(0.05),
            },
            stroke: Stroke::default(),
            filled: true,
            component: None,
            net: None,
            clear: false,
            keepout: None,
            id: None,
        });
        b.texts.push(t);
        let scene = build_scene(&b, &SceneOptions::default());
        let drawing =
            ecad_draw::board::board_drawing(&b, &ecad_draw::board::BoardOptions::default());
        let flat = ecad_draw::tess::Mesh2::board_layer(
            drawing.layer(&Layer::Silkscreen(Side::Top).key()).unwrap(),
        );
        for (at, inked) in [(glyph, !knockout), (margin, knockout)] {
            assert_eq!(
                covers_xy(&scene, "silkscreen_top", at),
                inked,
                "3D {at:?} knockout {knockout}"
            );
            assert_eq!(paints(&flat, at), inked, "2D {at:?} knockout {knockout}");
        }
    }
}

/// D4-8 in 3D: a framed knockout text uses its frame as the plate, as 2D does
/// (`text_frame_ring`), not the box around the glyphs; both views agree at the probes.
#[test]
fn framed_knockout_text_uses_the_frame_as_its_plate_in_both_views() {
    let mut b = board();
    let mut t = silk_text("-", 0.0, false, true);
    t.text.position = Point::from_mm(-8.0, -4.0);
    t.frame = Some(TextFrame {
        size: Size::new(mm(16.0), mm(8.0)),
        border: mm(0.5),
        horizontal: HAlign::Center,
        vertical: ecad_model::geometry::VAlign::Middle,
    });
    let ring = ecad_draw::board::text_frame_ring(&t).unwrap();
    let corner = [0, 1].map(|i| ring[0][i] + 0.1 * (ring[2][i] - ring[0][i]));
    b.texts.push(t);
    let scene = build_scene(&b, &SceneOptions::default());
    let drawing = ecad_draw::board::board_drawing(&b, &ecad_draw::board::BoardOptions::default());
    let flat = ecad_draw::tess::Mesh2::board_layer(
        drawing.layer(&Layer::Silkscreen(Side::Top).key()).unwrap(),
    );
    // Inside the frame, far from the glyphs: inked by the frame plate only.
    assert!(paints(&flat, corner), "2D {corner:?}");
    assert!(covers_xy(&scene, "silkscreen_top", corner), "3D {corner:?}");
}

/// CONTRACT D5 in 3D: board text is drawn at its stored angle and mirror state, with no
/// keep-upright turn (the 3D silkscreen takes its glyphs from `board_text_prim`, as 2D).
#[test]
fn board_text_is_placed_at_its_stored_angle_and_mirror_state() {
    // Midpoints of every glyph stroke of `t` as the 2D drawing lays it out.
    let midpoints = |t: &BoardText| -> Vec<[f32; 2]> {
        let prim = ecad_draw::board::board_text_prim(t);
        let ecad_draw::Prim::Text {
            rotation, mirrored, ..
        } = &prim
        else {
            panic!("board text is a text primitive");
        };
        assert!((f64::from(*rotation) - t.text.rotation.rem_euclid(360.0)).abs() < 1e-4);
        assert_eq!(*mirrored, t.text.style.mirrored);
        prim.stroke_text()
            .unwrap()
            .strokes
            .iter()
            .flat_map(|s| {
                s.windows(2)
                    .map(|w| {
                        [
                            f32::midpoint(w[0][0], w[1][0]),
                            f32::midpoint(w[0][1], w[1][1]),
                        ]
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    for (rotation, mirrored) in [(180.0, false), (90.0, true), (200.0, true)] {
        let mut b = board();
        let t = silk_text("L7", rotation, mirrored, false);
        b.texts.push(t.clone());
        let scene = build_scene(&b, &SceneOptions::default());
        let ink = midpoints(&t);
        for at in &ink {
            assert!(
                covers_xy(&scene, "silkscreen_top", *at),
                "{rotation} {mirrored}: glyph at {at:?}"
            );
        }
        // What a keep-upright turn (180°, anchor swapped) or a dropped mirror would draw
        // instead leaves some of its strokes outside the 3D silkscreen.
        let mut upright = t.clone();
        upright.text.rotation = rotation - 180.0;
        upright.text.style.h_align = HAlign::Right;
        let mut unmirrored = t;
        unmirrored.text.style.mirrored = !mirrored;
        for other in [upright, unmirrored] {
            assert!(
                midpoints(&other)
                    .iter()
                    .any(|at| !covers_xy(&scene, "silkscreen_top", *at)),
                "{rotation} {mirrored}: {other:?} would draw the same"
            );
        }
    }
}

/// R2/AP8 and R5/KP18: the mask opens by the via's own opening diameter on each side, and each
/// copper layer gets the via's land of that layer.
#[test]
fn vias_open_the_mask_by_their_opening_and_have_per_layer_lands() {
    use ecad_model::board::ViaMask;
    let mut b = board();
    b.vias.push(Via {
        position: Point::ZERO,
        diameter: mm(1.2),
        drill: mm(0.6),
        span: LayerSpan::THROUGH,
        net: None,
        // Top: wider than the land; bottom: smaller than the land.
        mask: [
            ViaMask::Open { diameter: mm(2.0) },
            ViaMask::Open { diameter: mm(0.8) },
        ],
        // A wide top land, none on the bottom.
        layer_diameters: vec![
            (Layer::TOP_COPPER, mm(1.6)),
            (Layer::BOTTOM_COPPER, mm(0.6)),
        ],
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    // Top: copper out to r = 0.8, mask open out to r = 1.0.
    assert!(covers(&scene, "copper_top", 0.7));
    assert!(!covers(&scene, "copper_top", 0.85));
    assert!(!covers(&scene, "mask_top", 0.9));
    assert!(covers(&scene, "mask_top", 1.1));
    // Bottom: no land, so no copper at all; the mask is open out to r = 0.4 only.
    assert!(!covers(&scene, "copper_bottom", 0.45));
    assert!(!covers(&scene, "mask_bottom", 0.35));
    assert!(covers(&scene, "mask_bottom", 0.5));
}

/// R5/KP18: a negative plane's copper is its zone outline minus the zone's holes.
#[test]
fn a_zone_hole_leaves_no_plane_copper() {
    let mut b = board();
    b.copper_layer_count = 4;
    let inner = Layer::Copper(1);
    b.negative_planes.push(inner);
    b.zones.push(Zone {
        layer: inner,
        net: None,
        outline: Contour::rect(Point::from_mm(-8.0, -4.0), Point::from_mm(8.0, 4.0)),
        holes: vec![Contour::rect(
            Point::from_mm(1.0, -1.0),
            Point::from_mm(3.0, 1.0),
        )],
        fill: Vec::new(),
        priority: 0,
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    assert!(covers(&scene, "inner_copper_1", 0.0));
    assert!(!covers(&scene, "inner_copper_1", 2.0));
    assert!(covers(&scene, "inner_copper_1", 4.0));
}

/// R5/KP18: with a paste margin ratio each pad axis grows by its own share of the pad size.
#[test]
fn paste_grows_each_pad_axis_by_its_own_ratio() {
    let mut b = board();
    b.pads.push(Pad {
        size: Size::new(mm(4.0), mm(2.0)),
        paste: [true, false],
        paste_margin: Some(mm(0.1)),
        paste_margin_ratio: Some(-0.25),
        ..pad(0.0, 0.0)
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let paste = scene.meshes.iter().find(|m| m.name == "paste_top").unwrap();
    let (lo, hi) = paste.bounds().unwrap();
    // X: 4 + 2·(0.1 − 1.0) = 2.2; Y: 2 + 2·(0.1 − 0.5) = 1.2.
    assert!((hi[0] - lo[0] - 2.2).abs() < 1e-5, "{lo:?} {hi:?}");
    assert!((hi[1] - lo[1] - 1.2).abs() < 1e-5, "{lo:?} {hi:?}");
}

/// S4-8: a surface finish covers all copper the mask leaves open, not only pad lands: a
/// track end inside a pad's opening and an untented via land are finished too.
#[test]
fn every_exposed_copper_gets_the_finish() {
    use ecad_model::board::ViaMask;
    let mut b = board();
    b.pads.push(Pad {
        position: Point::from_mm(-5.0, 0.0),
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
        mask: [true, false],
        ..pad(0.0, 0.1)
    });
    b.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.3),
        shape: Shape::Line {
            start: Point::from_mm(-5.0, 0.0),
            end: Point::from_mm(-2.0, 0.0),
        },
        net: None,
        component: None,
        id: None,
    });
    b.vias.push(Via {
        position: Point::from_mm(5.0, 0.0),
        diameter: mm(1.0),
        drill: mm(0.4),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Open { diameter: mm(1.1) }; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let hit = |name: &str, p| covers_xy(&scene, name, p);
    for (what, p, open) in [
        ("pad centre", [-5.0, 0.0], true),
        ("track in the pad's opening", [-4.45, 0.0], true),
        ("track under the mask", [-3.0, 0.0], false),
        ("open via land", [5.35, 0.0], true),
    ] {
        assert!(hit("copper_top", p), "{what}");
        assert_eq!(hit("finish_top", p), open, "{what}");
        assert_eq!(hit("mask_relief_top", p), !open, "{what}");
    }
    // The bottom via land is open too; the drill itself is never finished.
    assert!(hit("finish_bottom", [5.35, 0.0]));
    assert!(!hit("finish_top", [5.0, 0.0]));
}

#[test]
fn line_endings_sit_at_the_end_of_their_line() {
    // S6-2: a board whose origin is not (0, 0): scene points are board points less (10, 5).
    use ecad_model::geometry::{Dash, LineEnding, LineEndingStyle};
    let mut b = Board {
        outlines: vec![Contour::rect(
            Point::from_mm(0.0, 0.0),
            Point::from_mm(20.0, 10.0),
        )],
        ..board()
    };
    let silk = |shape, stroke| Graphic {
        layer: Layer::Silkscreen(Side::Top),
        shape,
        stroke,
        filled: false,
        component: None,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    };
    // A 0.15 mm line from (2, 2) to (4, 2) with an arrow of the automatic size (0.75 mm) at
    // its end: the arrow's tip is the end point, and the shortened body ends under it.
    b.graphics.push(silk(
        Shape::Line {
            start: Point::from_mm(2.0, 2.0),
            end: Point::from_mm(4.0, 2.0),
        },
        Stroke {
            width: mm(0.15),
            end_ending: Some(LineEnding::new(LineEndingStyle::Arrow)),
            ..Stroke::default()
        },
    ));
    let scene = build_scene(&b, &SceneOptions::default());
    let mesh = scene
        .meshes
        .iter()
        .find(|m| m.name == "silkscreen_top")
        .unwrap();
    let (lo, hi) = mesh.bounds().unwrap();
    // The round cap is a polygon: allow for its chords.
    let near = |a: f32, b: f32| (a - b).abs() < 0.012;
    assert!(near(lo[0], -8.075) && near(hi[0], -6.0), "{lo:?} {hi:?}");
    assert!(near(lo[1], -3.375) && near(hi[1], -2.625), "{lo:?} {hi:?}");

    // A dashed line has the gaps of the 2D drawing.
    b.graphics.clear();
    b.graphics.push(silk(
        Shape::Line {
            start: Point::from_mm(2.0, 6.0),
            end: Point::from_mm(18.0, 6.0),
        },
        Stroke {
            width: mm(0.2),
            dash: Dash::Dash,
            ..Stroke::default()
        },
    ));
    let scene = build_scene(&b, &SceneOptions::default());
    let drawing = ecad_draw::board::board_drawing(&b, &ecad_draw::board::BoardOptions::default());
    let flat = ecad_draw::tess::Mesh2::board_layer(
        drawing.layer(&Layer::Silkscreen(Side::Top).key()).unwrap(),
    );
    let (mut gaps, mut dashes) = (0, 0);
    for i in 0..=320 {
        let x = 2.0 + i as f32 * 0.05;
        let in_2d = paints(&flat, [x, 6.0]);
        // Skip probes near the end of a dash, where the two tessellations may differ.
        if paints(&flat, [x - 0.03, 6.0]) != in_2d || paints(&flat, [x + 0.03, 6.0]) != in_2d {
            continue;
        }
        assert_eq!(
            covers_xy(&scene, "silkscreen_top", [x - 10.0, 1.0]),
            in_2d,
            "at x = {x}"
        );
        if in_2d {
            dashes += 1;
        } else {
            gaps += 1;
        }
    }
    assert!(gaps > 10 && dashes > 10, "{gaps} gaps, {dashes} dashes");
}

/// PV-FONT-3.3: KiCad board text in an outline font has the same ink in 3D as in the 2D
/// drawing and captures, mirrored or not.
#[cfg(feature = "liberation-fonts")]
#[test]
fn kicad_outline_font_text_has_the_ink_of_the_2d_drawing() {
    use ecad_model::geometry::VAlign;
    for mirrored in [false, true] {
        let mut t = silk_text("LEO", 0.0, mirrored, false);
        t.text.style.font = Some("Arial".into());
        t.text.style.v_align = VAlign::Middle;
        let ink = ecad_draw::lettering::text_ink(&ecad_draw::board::board_text_prim(&t)).unwrap();
        // Even-odd along the probe line of `covers`.
        let inked = |x: f32| {
            let crossings = ink.iter().flatten().flat_map(|ring| {
                let next = ring.iter().cycle().skip(1);
                ring.iter().zip(next).filter(move |(a, b)| {
                    (a[1] > 0.07) != (b[1] > 0.07)
                        && x < a[0] + (0.07 - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
                })
            });
            crossings.count() % 2 == 1
        };
        let mut b = board();
        b.texts = vec![t];
        let scene = build_scene(&b, &SceneOptions::default());
        let mut hits = 0;
        for i in -80..80 {
            let x = i as f32 * 0.1 + 0.013;
            hits += usize::from(inked(x));
            assert_eq!(
                covers(&scene, "silkscreen_top", x),
                inked(x),
                "at {x}, {mirrored}"
            );
        }
        assert!(hits > 5, "{hits} probes on ink");
    }
}

/// PV-SCN-3.5: each side has the finish that the board gives it.
#[test]
fn the_two_sides_have_their_own_finish() {
    let finish = |name: &str, color| {
        Some(SurfaceFinish {
            name: name.to_owned(),
            color,
            ..SurfaceFinish::default()
        })
    };
    let mut b = board();
    b.pads = vec![pad(0.0, 0.1)];
    b.finish_layers = [finish("HASL", None), finish("OSP", None)];
    let materials = |b: &Board, options: &SceneOptions| {
        let scene = build_scene(b, options);
        ["finish_top", "finish_bottom"].map(|name| {
            let mesh = scene.meshes.iter().find(|m| m.name == name).unwrap();
            scene.materials[mesh.material].clone()
        })
    };
    let names = |b: &Board| materials(b, &SceneOptions::default()).map(|m| m.name);
    assert_eq!(names(&b), ["tin", "copper"]);
    // A side without one has that of the board, and a name that says nothing leaves it there.
    b.finish = Some("HASL".to_owned());
    b.finish_layers = [None, finish("Special", None)];
    assert_eq!(names(&b), ["tin", "tin"]);

    let blue = Color::rgb(10, 20, 200);
    b.finish_layers[1] = finish("OSP", Some(blue));
    let [_, bottom] = materials(&b, &SceneOptions::default());
    assert_eq!(bottom, Material::srgb("copper", blue, 0.86, 0.35));
    let red = Color::rgb(200, 20, 10);
    let options = SceneOptions {
        finish_color: Some(red),
        ..SceneOptions::default()
    };
    for material in materials(&b, &options) {
        assert_eq!(material.color, Material::srgb("", red, 0.0, 0.0).color);
    }
}
