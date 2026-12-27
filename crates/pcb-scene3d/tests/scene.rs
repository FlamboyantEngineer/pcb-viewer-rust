//! Builds a scene for a small hand-made board and checks its meshes and frames.

use ecad_model::board::{
    Board, Component, Drill, Graphic, Model3d, ModelFormat, ModelSource, Pad, PadCopper, PadKind,
    PadShape, Track,
};
use ecad_model::geometry::{Contour, Point, Point3, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use pcb_scene3d::{SceneLayer, SceneOptions, build_scene, math};

/// Laminate face of the 1.6 mm board without a stack-up (default copper 0.035 mm and mask
/// 0.025 mm inside the board thickness, S3-13).
const FACE: f32 = 0.74;
/// Where parts sit: the paste top, 0.04 mm over the outer copper surface (0.775 mm).
const SEAT: f64 = 0.815;

fn board() -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(0.0, 0.0),
            Point::from_mm(20.0, 10.0),
        )],
        ..Board::default()
    };
    b.components.push(Component {
        designator: "R1".into(),
        value: "10k".into(),
        footprint: "R_0603".into(),
        position: Point::from_mm(5.0, 5.0),
        ..Component::default()
    });
    b.components.push(Component {
        designator: "J1".into(),
        position: Point::from_mm(15.0, 5.0),
        rotation: 90.0,
        side: Side::Bottom,
        models: vec![Model3d {
            source: ModelSource::Extruded {
                outline: Contour::rect(Point::from_mm(14.0, 4.0), Point::from_mm(16.0, 6.0)),
                standoff: 0,
                height: mm(2.0),
                color: None,
            },
            format: ModelFormat::Extruded,
            offset: Point3::default(),
            rotation: [0.0; 3],
            scale: [1.0; 3],
            opacity: 1.0,
            visible: true,
        }],
        ..Component::default()
    });
    for (i, x) in [4.2, 5.8].into_iter().enumerate() {
        b.pads.push(Pad {
            component: Some(0),
            number: (i + 1).to_string(),
            position: Point::from_mm(x, 5.0),
            shape: PadShape::RoundRect {
                corner_radius: mm(0.1),
            },
            size: Size::new(mm(0.8), mm(0.9)),
            copper: Some(LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::TOP_COPPER,
            }),
            mask: [true, false],
            ..Pad::default()
        });
    }
    b.pads.push(Pad {
        component: Some(1),
        number: "1".into(),
        kind: PadKind::ThroughHole,
        position: Point::from_mm(15.0, 5.0),
        shape: PadShape::Circle,
        size: Size::new(mm(1.7), mm(1.7)),
        mask: [true, true],
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    b.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.25),
        shape: Shape::Line {
            start: Point::from_mm(5.8, 5.0),
            end: Point::from_mm(15.0, 5.0),
        },
        net: None,
        component: None,
        id: None,
    });
    b
}

#[test]
fn builds_board_meshes_and_component_frames() {
    let b = board();
    let scene = build_scene(&b, &SceneOptions::default());
    assert!((scene.thickness - 1.6).abs() < 1e-9);
    assert_eq!(scene.origin, Point::from_mm(10.0, 5.0));
    let names: Vec<&str> = scene.meshes.iter().map(|m| m.name.as_str()).collect();
    for want in [
        "board_faces",
        "board_edges",
        "copper_top",
        "finish_top",
        "finish_bottom",
        "hole_plating",
    ] {
        assert!(names.contains(&want), "missing {want} in {names:?}");
    }
    let faces = &scene.meshes[0];
    let (lo, hi) = faces.bounds().unwrap();
    assert!((lo[0] + 10.0).abs() < 1e-4 && (hi[0] - 10.0).abs() < 1e-4);
    assert!((hi[2] - FACE).abs() < 1e-4 && (lo[2] + FACE).abs() < 1e-4);

    // R1 gets a placeholder over its pads; J1's extruded body hangs below the board.
    let r1 = &scene.components[0];
    assert!(r1.models.is_empty() && r1.placeholder.is_some());
    let j1 = &scene.components[1];
    let body = j1.models[0].generated.as_ref().unwrap();
    let mut body = body.clone();
    body.transform(&j1.transform);
    let (lo, hi) = body.bounds().unwrap();
    assert!(
        (f64::from(hi[2]) + SEAT).abs() < 1e-4,
        "top of body on the bottom paste: {hi:?}"
    );
    assert!(
        (f64::from(lo[2]) + SEAT + 2.0).abs() < 1e-4,
        "body 2 mm below: {lo:?}"
    );
    assert!((lo[0] - 4.0).abs() < 1e-4 && (hi[0] - 6.0).abs() < 1e-4);

    // Bottom frame Rz(90)·Rx(180): the footprint flips about its own X axis, so local +X maps
    // to board +Y and local +Y to board +X for a 90 degree component, and Z points down.
    let p = math::apply(&j1.transform, [1.0, 0.0, 0.0]);
    assert!((p[0] - 5.0).abs() < 1e-9 && (p[1] - 1.0).abs() < 1e-9 && (p[2] + SEAT).abs() < 1e-9);
    let p = math::apply(&j1.transform, [0.0, 1.0, 1.0]);
    assert!((p[0] - 6.0).abs() < 1e-9 && p[1].abs() < 1e-9 && (p[2] + SEAT + 1.0).abs() < 1e-9);
    // A proper rotation: no mirrored winding.
    assert!((det3(&j1.transform) - 1.0).abs() < 1e-12);
}

/// Determinant of the rotation part of a column-major 4 × 4 matrix.
fn det3(m: &math::Mat4) -> f64 {
    let a = |r: usize, c: usize| m[c * 4 + r];
    a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1))
        - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0))
}

#[test]
fn bottom_models_keep_their_kicad_world_placement() {
    use math::{mul, rotate_x, rotate_y, rotate_z, scale, translate};
    // A KiCad bottom footprint's model, with the values as the file writes them.
    let (offset, rotation) = ([1.0, 2.0, 3.0], [10.0, 20.0, 30.0]);
    let mut b = board();
    b.components.push(Component {
        designator: "K1".into(),
        position: Point::from_mm(12.0, 3.0),
        rotation: 30.0,
        side: Side::Bottom,
        models: vec![Model3d {
            offset: Point3 {
                x: mm(offset[0]),
                y: mm(offset[1]),
                z: mm(offset[2]),
            },
            rotation,
            scale: [1.0, 2.0, 3.0],
            ..Model3d::from_path("part.step")
        }],
        ..Component::default()
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let k1 = scene
        .components
        .iter()
        .find(|c| c.designator == "K1")
        .unwrap();
    let world = mul(&k1.transform, &k1.models[0].transform);
    // The placement before the bottom frame became Rz·Rx(180): frame Rz·Ry(180), and the
    // reader stored the model with a half turn about Z and the X/Y offset negated.
    let model = |o: [f64; 3], r: [f64; 3]| {
        mul(
            &translate(o[0], o[1], o[2]),
            &mul(
                &mul(&rotate_z(r[2]), &mul(&rotate_y(r[1]), &rotate_x(r[0]))),
                &scale(1.0, 2.0, 3.0),
            ),
        )
    };
    let at = [2.0, -2.0, -SEAT]; // (12, 3) from the scene origin (10, 5), bottom seat
    let old_frame = mul(
        &mul(&translate(at[0], at[1], at[2]), &rotate_z(30.0)),
        &rotate_y(180.0),
    );
    let old = mul(
        &old_frame,
        &model(
            [-offset[0], -offset[1], offset[2]],
            [rotation[0], rotation[1], rotation[2] + 180.0],
        ),
    );
    for (a, e) in world.iter().zip(old) {
        assert!((a - e).abs() < 1e-9, "{world:?} vs {old:?}");
    }
    assert!((det3(&k1.transform) - 1.0).abs() < 1e-12);
}

#[test]
fn draws_silkscreen_text() {
    let mut b = board();
    let text = ecad_model::geometry::Text {
        text: "R1".into(),
        position: Point::from_mm(5.0, 7.0),
        rotation: 0.0,
        style: ecad_model::geometry::TextStyle {
            height: mm(1.0),
            ..Default::default()
        },
        visible: true,
    };
    b.texts.push(ecad_model::board::BoardText {
        layer: Layer::Silkscreen(Side::Top),
        text,
        role: ecad_model::board::TextRole::Plain,
        component: Some(0),
        knockout: false,
        frame: None,
        id: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let silk = scene
        .meshes
        .iter()
        .find(|m| m.name == "silkscreen_top")
        .expect("silkscreen mesh");
    let (lo, hi) = silk.bounds().unwrap();
    // Text sits on the top mask (0.8 mm), around its anchor (scene origin is the board centre).
    assert!(lo[2] > 0.8 && hi[2] < 0.81, "{lo:?} {hi:?}");
    assert!(lo[0] > -5.5 && hi[0] < -2.5, "{lo:?} {hi:?}");
    assert!(lo[1] > 1.5 && hi[1] < 3.5, "{lo:?} {hi:?}");
}

#[test]
fn rotated_bottom_pad_and_stencil_align_in_both_views() {
    let mut b = board();
    let face = PadCopper {
        shape: PadShape::Custom {
            polygons: vec![Polygon {
                outline: Contour::rect(Point::from_mm(-1.0, -0.5), Point::from_mm(1.0, 0.5)),
                holes: vec![Contour::circle(Point::ZERO, mm(0.1))],
            }],
        },
        size: Size::new(mm(2.0), mm(1.0)),
        offset: Point::from_mm(2.0, 1.0),
    };
    let pad = Pad {
        component: Some(1),
        position: Point::from_mm(15.0, 5.0),
        rotation: 90.0,
        layer_overrides: vec![(Layer::BOTTOM_COPPER, face.clone())],
        copper: Some(LayerSpan {
            from: Layer::BOTTOM_COPPER,
            to: Layer::BOTTOM_COPPER,
        }),
        mask: [false, true],
        paste: [false, true],
        ..Default::default()
    };
    // The footprint angle is already included in the absolute pad angle.
    // The local offset (2, 1) becomes (-1, 2) and the hole follows the offset.
    let primitives = ecad_draw::board::pad_prims(&pad, &face, 0);
    let ecad_draw::Prim::Fill { rings } = &primitives[0] else {
        panic!("pad fill")
    };
    assert_eq!(rings.len(), 2);
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
    assert!(near(rings[0][0], [14.5, 6.0]), "{:?}", rings[0][0]);
    assert!(near(rings[1][0], [14.0, 7.1]), "{:?}", rings[1][0]);
    b.pads = vec![pad];
    b.graphics.push(Graphic {
        layer: Layer::SolderPaste(Side::Top),
        shape: Shape::Polygon(Polygon::simple(Contour::rect(
            Point::from_mm(2.0, 2.0),
            Point::from_mm(3.0, 4.0),
        ))),
        stroke: Stroke::default(),
        filled: true,
        component: Some(0),
        net: None,
        clear: false,
        keepout: None,
        id: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let mesh = |name: &str| scene.meshes.iter().find(|m| m.name == name).unwrap();
    for layer in ["finish_bottom", "paste_bottom"] {
        let (lo, hi) = mesh(layer).bounds().unwrap();
        // The same board coordinates, relative to the (10, 5) scene centre.
        assert_eq!(lo[..2], [3.5, 1.0]);
        assert_eq!(hi[..2], [4.5, 3.0]);
        assert!(hi[2] < -FACE);
    }
    let (lo, hi) = mesh("paste_top").bounds().unwrap();
    assert_eq!(lo[..2], [-8.0, -3.0]);
    assert_eq!(hi[..2], [-7.0, -1.0]);
    assert!(lo[2] > FACE);
}

#[test]
fn face_specific_pad_margins_and_stencil_only_pads() {
    let mut b = board();
    let mut pad = Pad {
        position: Point::from_mm(5.0, 5.0),
        shape: PadShape::Octagon,
        size: Size::new(mm(2.0), mm(1.0)),
        layer_overrides: vec![(
            Layer::BOTTOM_COPPER,
            PadCopper {
                shape: PadShape::RoundRect {
                    corner_radius: mm(0.2),
                },
                offset: Point::from_mm(0.5, 0.0),
                size: Size::new(mm(1.0), mm(1.0)),
            },
        )],
        mask: [true; 2],
        paste: [false, true],
        paste_margin: Some(mm(-0.1)),
        ..Default::default()
    };
    let top = pad.surface_geometry(Side::Top);
    assert_eq!(top.polygons()[0].outline.start, Point::from_mm(-0.75, -0.5));
    let bottom = pad.surface_geometry(Side::Bottom);
    let grown = pad.placed_polygons(&bottom, mm(0.1));
    assert_eq!(grown[0].outline.start, Point::from_mm(5.2, 4.4));
    assert_eq!(
        pad.placed_polygons(&bottom, mm(-0.5)),
        Vec::<Polygon>::new()
    );
    b.pads = vec![pad.clone()];
    pad.copper = Some(LayerSpan {
        from: Layer::BOTTOM_COPPER,
        to: Layer::BOTTOM_COPPER,
    });
    pad.position = Point::from_mm(8.0, 4.0);
    pad.paste = [true, false];
    pad.paste_margin = None;
    b.pads.push(pad);
    let scene = build_scene(&b, &SceneOptions::default());
    let bounds = |name: &str| {
        scene
            .meshes
            .iter()
            .find(|m| m.name == name)
            .unwrap()
            .bounds()
            .unwrap()
    };
    let (lo, hi) = bounds("paste_bottom");
    assert_eq!(lo[..2], [-4.9, -0.4]);
    assert_eq!(hi[..2], [-4.1, 0.4]);
    let (lo, hi) = bounds("paste_top");
    assert_eq!(lo[..2], [-3.0, -1.5]);
    assert_eq!(hi[..2], [-1.0, -0.5]);
}

/// Whether a triangle of `mesh` facing up at height `z` covers the scene point `(x, y)`.
fn covers_up(mesh: &pcb_scene3d::mesh::Mesh, x: f64, y: f64, z: f32) -> bool {
    let inside = |t: [[f32; 3]; 3]| {
        let s = |a: [f32; 3], b: [f32; 3]| {
            (f64::from(b[0]) - f64::from(a[0])) * (y - f64::from(a[1]))
                - (f64::from(b[1]) - f64::from(a[1])) * (x - f64::from(a[0]))
        };
        let (d1, d2, d3) = (s(t[0], t[1]), s(t[1], t[2]), s(t[2], t[0]));
        !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|t| {
        let tri = t.map(|i| mesh.positions[i as usize]);
        tri.iter().all(|p| (p[2] - z).abs() < 1e-4) && inside(tri)
    })
}

#[test]
fn a_board_inside_a_panel_frame_cut_out_stays_solid() {
    // Frame 0..100, slot 10..90, board 20..80: the inner board is an island in the cut-out.
    let rect = |a: f64, b: f64| Contour::rect(Point::from_mm(a, a), Point::from_mm(b, b));
    let b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![rect(0.0, 100.0), rect(20.0, 80.0)],
        cutouts: vec![rect(10.0, 90.0)],
        ..Board::default()
    };
    let scene = build_scene(&b, &SceneOptions::default());
    assert_eq!(scene.origin, Point::from_mm(50.0, 50.0));
    let faces = scene
        .meshes
        .iter()
        .find(|m| m.name == "board_faces")
        .unwrap();
    assert!(covers_up(faces, 0.0, 0.0, FACE), "inner board centre");
    assert!(covers_up(faces, -45.0, 0.0, FACE), "frame");
    assert!(!covers_up(faces, -35.0, 0.0, FACE), "slot");
}

#[test]
fn empty_inputs_build_an_empty_scene() {
    // S3-10, CX12: no geometry at all; a part on such a board stays near the origin.
    let scene = build_scene(&Board::default(), &SceneOptions::default());
    assert!(scene.meshes.is_empty() && scene.components.is_empty());
    assert_eq!(scene.origin, Point::ZERO);
    let lone = Board {
        components: vec![Component {
            position: Point::from_mm(3.0, 4.0),
            ..Component::default()
        }],
        ..Board::default()
    };
    let scene = build_scene(&lone, &SceneOptions::default());
    let at = math::apply(&scene.components[0].transform, [0.0; 3]);
    assert!(at.iter().all(|v| v.abs() < 10.0), "{at:?}");
}

#[test]
fn extruded_bodies_combine_opacity_with_both_default_and_explicit_colours() {
    let mut b = board();
    let mut body = b.components[1].models[0].clone();
    body.opacity = 0.5;
    b.components[1].models.push(body.clone());
    if let ModelSource::Extruded { color, .. } = &mut body.source {
        *color = Some(ecad_model::geometry::Color::rgba(10, 20, 30, 102));
    }
    b.components[1].models.push(body);
    let scene = build_scene(&b, &SceneOptions::default());
    for (model, alpha) in scene.components[1].models.iter().zip([1.0, 0.5, 0.2]) {
        let mesh = model.generated.as_ref().unwrap();
        assert!((scene.materials[mesh.material].color[3] - alpha).abs() < 1e-6);
    }
}

#[test]
fn bodies_of_one_colour_share_one_material() {
    // S3-16: twenty extruded bodies in two colours add two materials, not twenty.
    let mut b = board();
    b.components.clear();
    for i in 0..20 {
        let x = f64::from(i);
        b.components.push(Component {
            designator: format!("U{i}"),
            position: Point::from_mm(x, 5.0),
            models: vec![Model3d {
                source: ModelSource::Extruded {
                    outline: Contour::rect(Point::from_mm(x, 4.0), Point::from_mm(x + 0.5, 6.0)),
                    standoff: 0,
                    height: mm(1.0),
                    color: Some(if i % 2 == 0 {
                        ecad_model::geometry::Color::rgb(10, 10, 10)
                    } else {
                        ecad_model::geometry::Color::rgb(200, 0, 0)
                    }),
                },
                format: ModelFormat::Extruded,
                ..Model3d::from_path("")
            }],
            ..Component::default()
        });
    }
    let plain = build_scene(&board(), &SceneOptions::default())
        .materials
        .len();
    let scene = build_scene(&b, &SceneOptions::default());
    assert_eq!(scene.materials.len(), plain + 2);
}

/// PV-SCN-3.16: every mesh of a board belongs to a layer by its type, and relief of the mask also
/// needs its foil.
#[test]
fn meshes_name_their_layer_and_the_one_they_lie_on() {
    let scene = build_scene(&board(), &SceneOptions::default());
    let layers: std::collections::BTreeSet<_> = scene.meshes.iter().map(|m| m.layer).collect();
    for layer in [SceneLayer::Board, SceneLayer::TopCopper, SceneLayer::Vias] {
        assert!(layers.contains(&layer), "{layer:?} in {layers:?}");
    }
    for mesh in &scene.meshes {
        let is_relief = mesh.name.starts_with("mask_relief_");
        assert_eq!(mesh.requires.is_some(), is_relief, "{}", mesh.name);
    }
    let relief = scene.meshes.iter().find(|m| m.name == "mask_relief_top");
    let relief = relief.unwrap();
    assert_eq!(relief.layer, SceneLayer::TopMask);
    assert_eq!(relief.requires, Some(SceneLayer::TopCopper));
    // What a host makes is where the host puts it, whatever its name.
    let own = pcb_scene3d::mesh::Mesh::new("mask_top", 0);
    assert_eq!(own.layer, SceneLayer::Board);
    assert_eq!(own.on(SceneLayer::Models).layer, SceneLayer::Models);
}

/// PV-SCN-4.4
#[test]
fn models_used_most_are_loaded_first_and_equal_parts_follow_each_other() {
    let part = |paths: &[&str]| Component {
        models: paths.iter().map(|p| Model3d::from_path(p)).collect(),
        ..Component::default()
    };
    let b = Board {
        components: vec![
            part(&["single.step"]),
            part(&["pair.step"]),
            part(&["often.step"]),
            part(&["often.step"]),
            part(&["pair.step"]),
            part(&["often.step"]),
            part(&["often.step", "cap.step"]),
        ],
        ..board()
    };
    let mut scene = build_scene(&b, &SceneOptions::default());
    scene.repeated_models_first(&b);
    let order: Vec<usize> = scene.components.iter().map(|c| c.component).collect();
    assert_eq!(order, [2, 3, 5, 1, 4, 0, 6]);
}

/// PV-SCN-2.5: the only land of a hole through a board with one copper layer is on that layer.
#[test]
fn a_board_with_one_copper_layer_has_a_bare_side() {
    let mut b = Board {
        copper_layer_count: 1,
        thickness: mm(1.6),
        outlines: vec![Contour::rect(
            Point::from_mm(-5.0, -5.0),
            Point::from_mm(5.0, 5.0),
        )],
        pads: vec![Pad {
            size: Size::new(mm(2.0), mm(2.0)),
            drill: Some(Drill {
                diameter: mm(1.0),
                ..Default::default()
            }),
            copper: Some(LayerSpan::THROUGH),
            mask: [true; 2],
            ..Pad::default()
        }],
        ..Board::default()
    };
    let scene = build_scene(&b, &SceneOptions::default());
    let on = |scene: &pcb_scene3d::Scene, layer| scene.meshes.iter().any(|m| m.layer == layer);
    assert!(on(&scene, SceneLayer::TopCopper) && on(&scene, SceneLayer::BottomMask));
    assert!(!on(&scene, SceneLayer::BottomCopper));
    let body = scene
        .meshes
        .iter()
        .find(|m| m.name == "board_edges")
        .unwrap();
    let heights = || body.positions.iter().map(|p| f64::from(p[2]));
    let height = heights().fold(f64::MIN, f64::max) - heights().fold(f64::MAX, f64::min);
    assert!(
        (height - (1.6 - 0.035 - 2.0 * 0.025)).abs() < 1e-6,
        "{height}"
    );
    // Copper drawn there makes the layer real, whatever the count says.
    b.tracks.push(Track {
        layer: Layer::BOTTOM_COPPER,
        width: mm(0.2),
        shape: Shape::Line {
            start: Point::from_mm(-3.0, 3.0),
            end: Point::from_mm(3.0, 3.0),
        },
        net: None,
        component: None,
        id: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    assert!(on(&scene, SceneLayer::BottomCopper));
}

/// PV-SCN-3.19
#[test]
fn a_board_whose_outline_encloses_nothing_is_built_as_one_without() {
    let mut b = board();
    b.outlines.clear();
    let names = |b: &Board| -> Vec<String> {
        let scene = build_scene(b, &SceneOptions::default());
        scene.meshes.into_iter().map(|m| m.name).collect()
    };
    let expected = names(&b);
    assert!(expected.iter().any(|n| n == "board_faces"));
    b.outlines = vec![Contour::default()];
    assert_eq!(names(&b), expected);
    b.outlines = vec![Contour::from_points(&[
        Point::from_mm(0.0, 0.0),
        Point::from_mm(8.0, 0.0),
    ])];
    assert_eq!(names(&b), expected);
}
