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
    assert!(b.max[0] <= 10.2 && b.max[1] <= 20.3 && b.min[1] < 19.0, "{b:?}");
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
