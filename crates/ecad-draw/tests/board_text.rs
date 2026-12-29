//! Board text is drawn as the model stores it (CONTRACT D5).

use ecad_draw::board::board_text_prim;
use ecad_draw::{Anchor, Item, Prim};
use ecad_model::board::{BoardText, TextRole};
use ecad_model::geometry::{HAlign, Point, Text, TextMetrics, TextStyle, VAlign, mm};
use ecad_model::layer::{Layer, Side};

fn board_text(layer: Layer, rotation: f64, h: HAlign, v: VAlign, mirrored: bool) -> BoardText {
    BoardText {
        layer,
        text: Text {
            text: "SFP1".into(),
            position: Point::new(mm(10.0), mm(20.0)),
            rotation,
            style: TextStyle {
                height: mm(1.0),
                width: mm(1.0),
                h_align: h,
                v_align: v,
                mirrored,
                metrics: TextMetrics::KiCad,
                ..TextStyle::default()
            },
            visible: true,
        },
        role: TextRole::Plain,
        component: None,
        knockout: false,
        frame: None,
        id: None,
    }
}

fn parts(p: &Prim) -> (f32, Anchor, bool) {
    let Prim::Text {
        rotation,
        anchor,
        mirrored,
        ..
    } = p
    else {
        panic!("not text: {p:?}");
    };
    (*rotation, *anchor, *mirrored)
}

/// DR2: a board text at 270 degrees keeps its angle and anchor (no keep-upright in the drawer).
#[test]
fn kicad_text_keeps_its_stored_angle_and_anchor() {
    let t = board_text(
        Layer::Silkscreen(Side::Top),
        270.0,
        HAlign::Left,
        VAlign::Bottom,
        false,
    );
    let (rotation, anchor, mirrored) = parts(&board_text_prim(&t));
    assert!((rotation - 270.0).abs() < 1e-4, "{rotation}");
    assert_eq!(anchor.h, HAlign::Left);
    assert_eq!(anchor.v, VAlign::Bottom);
    assert!(!mirrored);

    // Footprint text at 180 degrees, left/bottom: the ink lies left of and below the
    // anchor, as a 180-degree turn about it puts it, not flipped to the other side.
    let mut t = board_text(
        Layer::Silkscreen(Side::Top),
        180.0,
        HAlign::Left,
        VAlign::Bottom,
        false,
    );
    t.component = Some(0);
    let prim = board_text_prim(&t);
    let (rotation, anchor, _) = parts(&prim);
    assert!((rotation - 180.0).abs() < 1e-4);
    assert_eq!(anchor.h, HAlign::Left);
    let b = Item::new(prim).bounds();
    assert!(
        b.max[0] <= 10.2 && b.max[1] <= 20.3 && b.min[1] < 19.0,
        "{b:?}"
    );
}

/// DR9: text on a back layer is mirrored only when the model says so.
#[test]
fn back_layer_text_is_mirrored_only_when_the_model_says_so() {
    let t = board_text(
        Layer::Silkscreen(Side::Bottom),
        0.0,
        HAlign::Left,
        VAlign::Bottom,
        false,
    );
    let prim = board_text_prim(&t);
    assert!(!parts(&prim).2);
    let b = Item::new(prim).bounds();
    assert!(b.min[0] >= 10.0 - 0.2, "ink right of the anchor: {b:?}");

    let t = board_text(
        Layer::Silkscreen(Side::Bottom),
        0.0,
        HAlign::Left,
        VAlign::Bottom,
        true,
    );
    let prim = board_text_prim(&t);
    assert!(parts(&prim).2);
    let b = Item::new(prim).bounds();
    assert!(
        b.max[0] <= 10.0 + 0.2,
        "mirrored ink left of the anchor: {b:?}"
    );
}

fn covered(mesh: &ecad_draw::tess::Mesh2, at: [f32; 2]) -> bool {
    let cross =
        |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (at[1] - a[1]) - (at[0] - a[0]) * (b[1] - a[1]);
    mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
        let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
        let sides = [cross(a, b), cross(b, c), cross(c, a)];
        sides.iter().all(|d| *d > 0.0) || sides.iter().all(|d| *d < 0.0)
    })
}

/// DR3: KiCad knockout text is a filled plate with the glyph strokes removed.
#[test]
fn kicad_knockout_text_is_a_plate_with_the_glyphs_removed() {
    use ecad_draw::board::{BoardOptions, board_drawing, text_plate};
    use ecad_draw::tess::Mesh2;
    for rotation in [0.0, 30.0] {
        let mut board = ecad_model::Board::default();
        let mut t = board_text(
            Layer::Silkscreen(Side::Top),
            rotation,
            HAlign::Left,
            VAlign::Bottom,
            false,
        );
        t.text.text = "AB".into();
        t.knockout = true;
        board.texts.push(t.clone());
        let d = board_drawing(&board, &BoardOptions::default());
        let layer = d.layer(&Layer::Silkscreen(Side::Top).key()).unwrap();
        assert_eq!(layer.items.len(), 2);
        let prim = board_text_prim(&t);
        let rings = text_plate(&t, &prim).expect("a plate");
        assert_eq!(layer.items[0].prim, Prim::Fill { rings });
        let plain = BoardText {
            knockout: false,
            ..t.clone()
        };
        assert_eq!(text_plate(&plain, &prim), None);
        assert!(layer.items[1].clear);
        let mesh = Mesh2::board_layer(layer);
        let laid = board_text_prim(&t).stroke_text().unwrap();
        // Every stroke's segment midpoints are erased.
        for s in &laid.strokes {
            for w in s.windows(2) {
                let m = [
                    f32::midpoint(w[0][0], w[1][0]),
                    f32::midpoint(w[0][1], w[1][1]),
                ];
                assert!(!covered(&mesh, m), "glyph ink at {m:?} must be removed");
            }
        }
        // The margin before the first glyph is solid, in the text's own frame.
        let (s, c) = (rotation as f32).to_radians().sin_cos();
        let mut upright = t;
        upright.text.rotation = 0.0;
        let ub = board_text_prim(&upright).stroke_text().unwrap().bounds;
        let local = [
            ub.min[0] - 0.04 - 10.0,
            f32::midpoint(ub.min[1], ub.max[1]) - 20.0,
        ];
        let at = [
            10.0 + local[0] * c - local[1] * s,
            20.0 + local[0] * s + local[1] * c,
        ];
        assert!(covered(&mesh, at), "margin at {at:?} at {rotation}");
    }
}

/// DR12: the bounds of mirrored outline-font text lie on the side its glyphs are drawn.
#[test]
fn mirrored_outline_text_bounds_lie_on_the_drawn_side() {
    let mut t = board_text(
        Layer::Silkscreen(Side::Bottom),
        0.0,
        HAlign::Left,
        VAlign::Bottom,
        true,
    );
    t.text.text = "ABCDEF".into();
    t.text.style.font = Some("Arial".into());
    let b = Item::new(board_text_prim(&t)).bounds();
    assert!(b.max[0] <= 10.0 + 1e-4 && b.min[0] < 8.0, "{b:?}");
    t.text.style.mirrored = false;
    let b = Item::new(board_text_prim(&t)).bounds();
    assert!(b.min[0] >= 10.0 - 1e-4 && b.max[0] > 12.0, "{b:?}");
}

/// DR26: the shared outline layout and the text box agree in both views.
#[test]
fn outline_layout_and_box_agree_in_both_views() {
    for mirrored in [false, true] {
        let mut t = board_text(
            Layer::Silkscreen(Side::Top),
            0.0,
            HAlign::Left,
            VAlign::Bottom,
            mirrored,
        );
        t.text.style.font = Some("Arial".into());
        let prim = board_text_prim(&t);
        let b = Item::new(prim.clone()).bounds();
        // +1 when the box lies right of the anchor in model x.
        let side = if b.min[0] >= 10.0 - 1e-4 { 1 } else { -1 };
        for view_mirrored in [false, true] {
            let l = prim.outline_layout(view_mirrored).unwrap();
            // On screen a mirrored view turns model +x to the left.
            let screen_side = if view_mirrored { -side } else { side };
            let want = if screen_side > 0 {
                HAlign::Left
            } else {
                HAlign::Right
            };
            assert_eq!(l.h, want, "mirrored {mirrored} view {view_mirrored}");
        }
    }
}

/// DR26 (c): an Altium outline text anchored at the bottom sits with its first baseline on
/// the anchor, so its box reaches below the anchor by the descent and further lines stack
/// below; a KiCad bottom anchor follows KiCad's line block.
#[test]
fn altium_bottom_anchored_outline_text_box_hangs_from_its_baseline() {
    let boxed = |text: &str, metrics: TextMetrics| {
        let mut t = board_text(
            Layer::Silkscreen(Side::Top),
            0.0,
            HAlign::Left,
            VAlign::Bottom,
            false,
        );
        t.text.text = text.into();
        t.text.style.font = Some("Arial".into());
        t.text.style.metrics = metrics;
        let prim = board_text_prim(&t);
        let em = prim.outline_layout(false).unwrap().em;
        (Item::new(prim).bounds(), em)
    };
    let (one, em) = boxed("SFP1", TextMetrics::Altium);
    let pitch = em * ecad_draw::OUTLINE_LINE_PITCH;
    let ascent = em * ecad_draw::OUTLINE_ASCENT;
    assert!((one.max[1] - (20.0 + ascent)).abs() < 1e-4, "{one:?}");
    assert!(
        (one.min[1] - (20.0 + ascent - pitch)).abs() < 1e-4,
        "{one:?}"
    );
    assert!(one.min[1] < 20.0);
    let (two, _) = boxed("SFP1\nJ2", TextMetrics::Altium);
    assert!((two.max[1] - one.max[1]).abs() < 1e-4);
    assert!((two.min[1] - (one.min[1] - pitch)).abs() < 1e-4, "{two:?}");
    // KiCad's bottom anchor is the bottom of its line block (D6-2): the last baseline
    // 0.17 sizes above it, and the box reaches that line's descent below.
    let (kicad, em) = boxed("SFP1\nJ2", TextMetrics::KiCad);
    let size = em / ecad_draw::KICAD_OUTLINE_EM;
    let last = 20.0 + (ecad_draw::KICAD_FIRST_LINE - 1.0) * size;
    let descent = (ecad_draw::KICAD_OUTLINE_LINE_PITCH - ecad_draw::OUTLINE_ASCENT) * em;
    assert!((kicad.min[1] - (last - descent)).abs() < 1e-4, "{kicad:?}");
}
