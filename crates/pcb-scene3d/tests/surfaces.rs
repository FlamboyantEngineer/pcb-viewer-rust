//! Synthetic boards for coating, plating and artwork geometry.

use ecad_model::board::{Board, Graphic, Pad, PadKind, PadShape, Track, Via, Zone};
use ecad_model::geometry::{Color, Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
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
            copper: LayerSpan::NONE,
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
        assert_eq!(scene.materials[mat::FINISH].name, expected);
        assert_eq!(
            scene
                .meshes
                .iter()
                .filter(|m| m.material == mat::FINISH)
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
        tented: [true; 2],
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
        tented: [true; 2],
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
        keepout: false,
        component: None,
        name: None,
    });
    b.graphics.push(rect(Layer::BOTTOM_COPPER, 8.0, false));
    let scene = build_scene(&b, &SceneOptions::default());
    for (x, open) in [(0.0, false), (2.0, true), (5.0, false)] {
        assert_eq!(covers(&scene, "mask_bottom", x), !open);
        assert_eq!(covers(&scene, "finish_bottom", x), open);
        assert!(covers(&scene, "mask_top", x));
    }
}
