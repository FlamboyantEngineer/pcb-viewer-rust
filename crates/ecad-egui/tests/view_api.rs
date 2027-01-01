//! What a host asks of a 2D view: what may be picked, which overlay was hit, labels on pads,
//! where to look, and its state.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::{Bounds, Owner};
use ecad_egui::{
    Camera2d, DrawingView, FitArea, Highlight, NavigationScheme, Overlay, OverlayKind, OverlayLook,
    OwnerKind, OwnerKinds, ViewEvents, ViewPadLabels,
};
use ecad_model::Board;
use ecad_model::layer::{Layer, Side};
use egui::{Color32, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, pos2, vec2};
use fixture::{Harness, arc, board};

const WINDOW: Rect = Rect {
    min: Pos2::ZERO,
    max: pos2(800.0, 600.0),
};

fn board_view(board: &Board) -> DrawingView {
    DrawingView::new(arc(board_drawing(board, &BoardOptions::default())))
}

fn show(h: &mut Harness, v: &mut DrawingView, overlays: &[Overlay]) -> ViewEvents {
    let mut ev = None;
    h.frame_only(|ui| ev = Some(v.show(ui, &Highlight::default(), overlays)));
    ev.unwrap()
}

fn press(h: &mut Harness, pos: Pos2, button: PointerButton) {
    h.event(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
}

fn zoomed_board() -> (Board, Harness, DrawingView) {
    let b = board(4, 1);
    let mut h = Harness::new();
    let mut v = board_view(&b);
    show(&mut h, &mut v, &[]);
    v.camera = Camera2d {
        center: [11.0, 3.0],
        scale: 60.0,
        mirrored: false,
    };
    (b, h, v)
}

/// PV-V2D-1.7: the pointer goes through what may not be picked, to what lies under it.
#[test]
fn owners_that_may_not_be_picked_are_transparent() {
    // The first part is on the bottom, so the second one: pads at x 9 and 11, a track from 11.
    let (_, mut h, mut v) = zoomed_board();
    let at = WINDOW.center();
    h.hover(at.x, at.y);
    show(&mut h, &mut v, &[]);
    let all = show(&mut h, &mut v, &[]).hovered;
    assert!(matches!(all, Some(Owner::Pad(_))), "{all:?}");

    v.pickable = OwnerKinds::ALL.set(OwnerKind::Pad, false);
    let ev = show(&mut h, &mut v, &[]);
    let under = ev.hovered.expect("something lies under the pad");
    assert!(!matches!(under, Owner::Pad(_)));
    press(&mut h, at, PointerButton::Primary);
    let ev = show(&mut h, &mut v, &[]);
    let clicked = ev.clicked.expect("a click");
    assert_eq!(clicked.first(), Some(&under), "hover and click agree");
    assert!(!clicked.iter().any(|o| matches!(o, Owner::Pad(_))));

    v.pickable = OwnerKinds::NONE;
    assert_eq!(show(&mut h, &mut v, &[]).hovered, None);
}

/// PV-V2D-1.7: a selection box takes only what may be picked.
#[test]
fn a_selection_box_leaves_out_what_may_not_be_picked() {
    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    v.navigation = NavigationScheme::KiCad;
    v.pickable = [OwnerKind::Component].into_iter().collect();
    show(&mut h, &mut v, &[]);
    h.hover(10.0, 10.0);
    show(&mut h, &mut v, &[]);
    h.primary(10.0, 10.0, true);
    show(&mut h, &mut v, &[]);
    h.hover(790.0, 590.0);
    show(&mut h, &mut v, &[]);
    h.primary(790.0, 590.0, false);
    let boxed = show(&mut h, &mut v, &[]).boxed.expect("a box");
    assert_ne!(boxed, []);
    assert!(
        boxed.iter().all(|o| matches!(o, Owner::Component(_))),
        "{boxed:?}"
    );
}

/// PV-V2D-1.5: in a slow frame the hand is on its way to the next thing before the frame is over.
#[test]
fn a_click_counts_where_it_was_made_and_a_box_ends_where_the_button_was_let_go() {
    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    v.navigation = NavigationScheme::KiCad;
    show(&mut h, &mut v, &[]);
    v.camera = Camera2d {
        center: [11.0, 3.0],
        scale: 60.0,
        mirrored: false,
    };
    show(&mut h, &mut v, &[]);
    let at = WINDOW.center();
    let world = |v: &DrawingView, at: Pos2| v.camera.to_world(WINDOW, at);
    let away = pos2(5.0, 590.0);
    let mut click = |v: &mut DrawingView, button: PointerButton, then: Pos2| {
        press(&mut h, at, button);
        h.hover(then.x, then.y);
        show(&mut h, v, &[])
    };
    let there = click(&mut v, PointerButton::Primary, at).clicked;
    assert!(there.as_ref().is_some_and(|found| !found.is_empty()));
    let hurried = click(&mut v, PointerButton::Primary, away);
    assert_eq!(hurried.clicked, there);
    assert_eq!(hurried.double_clicked, there);
    let (place, found) = click(&mut v, PointerButton::Secondary, away)
        .context
        .unwrap();
    assert_eq!((place, Some(found)), (world(&v, at), there));

    let mut boxed = |then: Pos2| {
        let (from, to) = (pos2(340.0, 240.0), pos2(460.0, 360.0));
        h.hover(from.x, from.y);
        h.primary(from.x, from.y, true);
        show(&mut h, &mut v, &[]);
        h.hover(to.x, to.y);
        show(&mut h, &mut v, &[]);
        h.primary(to.x, to.y, false);
        h.hover(then.x, then.y);
        show(&mut h, &mut v, &[]).boxed.unwrap()
    };
    let there = boxed(pos2(460.0, 360.0));
    assert_ne!(there, []);
    assert_eq!(boxed(pos2(790.0, 590.0)), there);
}

/// PV-V2D-1.8: the response is that of the canvas, with its clicks.
#[test]
fn the_events_carry_the_response_of_the_view() {
    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    show(&mut h, &mut v, &[]);
    press(&mut h, pos2(300.0, 200.0), PointerButton::Secondary);
    let ev = show(&mut h, &mut v, &[]);
    let response = ev.response.expect("a response");
    assert_eq!(response.rect, WINDOW);
    assert!(response.secondary_clicked() && ev.context.is_some());
}

/// PV-V2D-2.2: a host's own key works after a click in the drawing, which takes the focus.
#[test]
fn a_host_key_reaches_a_clicked_view() {
    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    show(&mut h, &mut v, &[]);
    press(&mut h, pos2(300.0, 200.0), PointerButton::Primary);
    show(&mut h, &mut v, &[]);
    h.event(Event::PointerGone);
    show(&mut h, &mut v, &[]);
    for key in [Key::F, Key::Space] {
        h.key(key, true);
    }
    let ev = show(&mut h, &mut v, &[]);
    let response = ev.response.expect("a response");
    assert!(response.has_focus() && !response.hovered());
    assert!(ecad_egui::takes_keys(&response));
    assert!(ev.clicked.is_none(), "Space is not a click on the drawing");
}

fn overlay(kind: OverlayKind, label: &str) -> Overlay {
    Overlay {
        kind,
        color: Color32::RED,
        label: Some(label.into()),
        active: false,
    }
}

const CALLOUT: OverlayLook = OverlayLook::Callout {
    active: Color32::BLUE,
};

/// PV-V2D-3.6: of overlays that lie on each other the topmost is reported, in both looks and
/// from both sides.
#[test]
fn the_topmost_overlay_under_the_pointer_is_reported() {
    let point = OverlayKind::Point([12.0, 8.0]);
    let zone = OverlayKind::Zone(Bounds {
        min: [10.0, 6.0],
        max: [14.0, 10.0],
    });
    let overlays = [overlay(zone, "1"), overlay(point, "2"), overlay(point, "3")];
    for (look, head) in [
        (OverlayLook::Pin, vec2(0.0, -18.0)),
        (CALLOUT, vec2(20.0, -20.0)),
    ] {
        for (mirrored, scale) in [(false, 20.0), (true, 20.0), (true, 90.0)] {
            let mut h = Harness::new();
            let mut v = board_view(&board(4, 3));
            v.overlay_look = look;
            show(&mut h, &mut v, &overlays);
            v.camera = Camera2d {
                center: [12.0, 8.0],
                scale,
                mirrored,
            };
            let foot = v.camera.to_screen(WINDOW, [12.0, 8.0]);
            let corner = v.camera.to_screen(WINDOW, [13.9, 6.1]);
            for (at, want) in [
                (foot, Some(2)),
                (foot + head, Some(2)),
                (foot + head * 0.4, Some(2)),
                (corner, Some(0)),
                (pos2(5.0, 595.0), None),
            ] {
                h.hover(at.x, at.y);
                show(&mut h, &mut v, &overlays);
                let ev = show(&mut h, &mut v, &overlays);
                assert_eq!(ev.overlay, want, "{look:?} {mirrored} {scale} {at:?}");
            }
            press(&mut h, foot + head, PointerButton::Primary);
            let ev = show(&mut h, &mut v, &overlays);
            assert!(ev.clicked.is_some());
            assert_eq!(ev.overlay, Some(2));
            press(&mut h, corner, PointerButton::Secondary);
            let ev = show(&mut h, &mut v, &overlays);
            assert_eq!(ev.context_overlay, Some(0));
        }
    }
}

/// The texts of a frame, in the order in which they are painted, with their places.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, Pos2)> {
    fn walk(shape: &Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Vec(all) => all.iter().for_each(|s| walk(s, out)),
            Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &mut out);
    }
    out
}

fn shown_texts(h: &mut Harness, v: &mut DrawingView, overlays: &[Overlay]) -> Vec<String> {
    let out = h.output(|ui| {
        v.show(ui, &Highlight::default(), overlays);
    });
    texts(&out.shapes)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// PV-V2D-3.7: pad numbers and nets appear on the pads in view when they can be read, on the
/// face looked at, and under the overlays.
#[test]
fn pad_labels_follow_zoom_side_visibility_and_the_window() {
    let (b, mut h, mut v) = zoomed_board();
    let count = |texts: &[String], what: &str| texts.iter().filter(|t| *t == what).count();
    let without = shown_texts(&mut h, &mut v, &[]);
    v.pad_labels = Some(Arc::new(ViewPadLabels::of(&b)));
    let with = shown_texts(&mut h, &mut v, &[]);
    // The pads at 9 and 11 are in view; those at 3, 5, 15... are up to 6.7 mm away at most.
    let seen = b
        .pads
        .iter()
        .filter(|p| v.camera.visible(WINDOW).contains(ecad_draw::pt(p.position)))
        .count();
    assert!(seen > 0 && seen < b.pads.len());
    // Each line is written twice, once as its shadow.
    assert_eq!(with.len() - without.len(), seen * 4);
    assert!(count(&with, "2") > count(&without, "2") && count(&with, "N0") > 0);

    let marker = overlay(OverlayKind::Point([11.0, 3.0]), "F7");
    let order = shown_texts(&mut h, &mut v, &[marker]);
    let last_label = order.iter().rposition(|t| t == "N0");
    let head = order.iter().position(|t| t == "F7");
    assert!(last_label.is_some() && last_label < head, "{order:?}");

    v.camera.scale = 8.0;
    assert_eq!(
        count(&shown_texts(&mut h, &mut v, &[]), "N0"),
        0,
        "too small"
    );
    v.camera.scale = 60.0;
    v.visible.insert(Layer::TOP_COPPER.key(), false);
    assert_eq!(count(&shown_texts(&mut h, &mut v, &[]), "N0"), 0, "hidden");
    v.visible.insert(Layer::TOP_COPPER.key(), true);
    v.camera.mirrored = true;
    assert_eq!(
        count(&shown_texts(&mut h, &mut v, &[]), "N0"),
        0,
        "far side"
    );
}

fn in_view(v: &DrawingView, b: &Bounds) -> bool {
    let seen = v.camera.visible(WINDOW);
    seen.contains(b.min) && seen.contains(b.max)
}

/// PV-V2D-1.9: owners are framed together, and nothing moves for owners that are not drawn.
#[test]
fn focus_owners_frames_them_all_or_leaves_the_camera() {
    let mut h = Harness::new();
    let mut v = board_view(&board(6, 4));
    show(&mut h, &mut v, &[]);
    let pads = BTreeSet::from([Owner::Pad(2), Owner::Pad(5)]);
    let bounds = v.owner_bounds().clone();
    assert!(v.focus_owners(&pads, 1.0));
    for pad in &pads {
        assert!(in_view(&v, &bounds[pad]), "{pad:?}");
    }
    assert!(!in_view(&v, &v.drawing().frame.clone()), "it zoomed in");
    let before = v.camera;
    assert!(!v.focus_owners(&[Owner::Pad(9999)], 1.0));
    assert_eq!(v.camera, before);

    // What is in view already is not moved to.
    assert!(!v.reveal_owners(&pads));
    assert_eq!(v.camera, before);
    v.camera.center = [-500.0, 0.0];
    assert!(v.reveal_owners(&pads));
    show(&mut h, &mut v, &[]);
    assert!(in_view(&v, &bounds[&Owner::Pad(2)]));
}

/// PV-V2D-1.9: a net is found by its tracks and vias when it has no pad.
#[test]
fn a_net_without_pads_can_be_focused() {
    let mut b = board(6, 4);
    b.pads.clear();
    let net = b.tracks[8].net.expect("a net");
    let mut h = Harness::new();
    let mut v = board_view(&b);
    show(&mut h, &mut v, &[]);
    v.camera.center = [400.0, 400.0];
    let highlight = Highlight {
        nets: BTreeSet::from([net]),
        ..Highlight::default()
    };
    assert!(v.focus_highlight(&highlight, 2.0));
    let track = v.net_bounds(&highlight.nets);
    assert!(!track.is_empty() && in_view(&v, &track));
    assert!(v.net_bounds(&BTreeSet::from([9999])).is_empty());
}

/// PV-V2D-1.9: the other side of the board shows the same place, still mirrored.
#[test]
fn the_other_side_follows_the_camera() {
    let b = board(6, 4);
    let mut h = Harness::new();
    let mut top = board_view(&b);
    let bottom_options = BoardOptions {
        side: Side::Bottom,
        ..BoardOptions::default()
    };
    let mut bottom = DrawingView::new(arc(board_drawing(&b, &bottom_options)));
    show(&mut h, &mut top, &[]);
    top.camera.center = [7.0, 5.0];
    top.camera.scale = 33.0;
    bottom.follow_camera(&top);
    show(&mut h, &mut bottom, &[]);
    let want = Camera2d {
        mirrored: true,
        ..top.camera
    };
    assert_eq!(bottom.camera, want);
}

/// PV-V2D-1.10: camera and layer choices are taken over; layers that are gone are left out.
#[test]
fn a_state_restores_the_view_after_a_reload() {
    let b = board(6, 4);
    let mut h = Harness::new();
    let mut v = board_view(&b);
    assert_eq!(v.state().camera, None, "not shown yet");
    show(&mut h, &mut v, &[]);
    v.camera.center = [7.0, 5.0];
    v.camera.scale = 33.0;
    let (top, bottom) = (Layer::TOP_COPPER.key(), Layer::BOTTOM_COPPER.key());
    v.visible.insert(bottom.clone(), false);
    v.active_layer = Some(top.clone());
    let state = v.state();

    let mut same = board_view(&b);
    same.restore(&state);
    show(&mut h, &mut same, &[]);
    assert_eq!(same.camera, v.camera);
    assert_eq!(same.state(), state);

    let mut without = board_drawing(&b, &BoardOptions::default());
    without.layers.retain(|l| l.key != top);
    let mut less = DrawingView::new(arc(without));
    less.restore(&state);
    show(&mut h, &mut less, &[]);
    assert_eq!(less.camera, v.camera);
    assert_eq!(less.active_layer, None);
    assert!(!less.is_visible(&bottom) && !less.visible.contains_key(&top));

    let mut fitted = board_view(&b);
    let mut state = state;
    state.camera = Some(Camera2d {
        scale: 0.0,
        ..Camera2d::default()
    });
    fitted.restore(&state);
    show(&mut h, &mut fitted, &[]);
    assert!((fitted.zoom_factor() - 1.0).abs() < 1e-3, "it fits instead");
}

/// PV-V2D-1.10: a saved style reads back, and one from before a field existed takes its default.
#[cfg(feature = "serde")]
#[test]
fn saved_styles_and_states_are_read() {
    use ecad_egui::{LayerStyle, ViewState};
    let stored =
        r#"{"copperOpacity":0.25,"othersBrightness":0.5,"othersOpacity":0.75,"netsOnTop":false}"#;
    let style: LayerStyle = serde_json::from_str(stored).unwrap();
    let want = LayerStyle {
        copper_opacity: 0.25,
        others_brightness: 0.5,
        others_opacity: 0.75,
        nets_on_top: false,
    };
    assert_eq!(style, want);
    let older: LayerStyle = serde_json::from_str(r#"{"copperOpacity":0.25}"#).unwrap();
    assert_eq!(older.nets_on_top, LayerStyle::default().nets_on_top);
    assert_eq!(serde_json::to_string(&want).unwrap(), stored);

    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    show(&mut h, &mut v, &[]);
    v.active_layer = Some(Layer::TOP_COPPER.key());
    let text = serde_json::to_string(&v.state()).unwrap();
    assert_eq!(serde_json::from_str::<ViewState>(&text).unwrap(), v.state());
    let empty: ViewState = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, ViewState::default());
}

/// PV-V2D-1.2: with `FitArea::Visible` a hidden layer that reaches further than the rest does not count.
#[test]
fn a_fit_can_leave_out_what_the_hidden_layers_draw() {
    use ecad_draw::{Item, Prim};
    let mut drawing = board_drawing(&board(4, 3), &BoardOptions::default());
    let copper = drawing.layer("top_copper").unwrap().bounds();
    drawing.layers.retain(|l| l.key == "top_copper");
    let mut wide = drawing.layers[0].clone();
    wide.key = "wide".into();
    wide.visible = false;
    wide.items = vec![Item::new(Prim::Circle {
        center: copper.center(),
        radius: 500.0,
        width: 0.0,
    })];
    drawing.layers.push(wide);
    drawing.frame = drawing.layers[1].bounds();
    let mut h = Harness::new();
    let mut v = DrawingView::new(arc(drawing));
    let share = |v: &DrawingView| {
        let [width, height] = copper.size();
        (width * v.camera.scale / WINDOW.width()).max(height * v.camera.scale / WINDOW.height())
    };
    show(&mut h, &mut v, &[]);
    assert!(share(&v) < 0.1, "{}", share(&v));

    v.fit_area = FitArea::Visible;
    v.fit();
    show(&mut h, &mut v, &[]);
    assert!((0.7..0.9).contains(&share(&v)), "{}", share(&v));
    assert!((v.zoom_factor() - 1.0).abs() < 1e-3);

    // The layer counts once it is shown, and a view that shows nothing has the frame.
    for shown in [true, false] {
        v.visible.insert("wide".into(), shown);
        v.visible.insert("top_copper".into(), shown);
        v.fit();
        show(&mut h, &mut v, &[]);
        assert!(share(&v) < 0.1, "{shown}: {}", share(&v));
    }
}

/// Drags with the left button from `from` to `to` and lets go; the events of the last frame, and how far
/// the response says the pointer was dragged.
fn drag(h: &mut Harness, v: &mut DrawingView, from: Pos2, to: Pos2) -> (ViewEvents, egui::Vec2) {
    let mut dragged = egui::Vec2::ZERO;
    let mut last = ViewEvents::default();
    for (at, press) in [
        (from, None),
        (from, Some(true)),
        (from.lerp(to, 0.5), None),
        (to, None),
        (to, Some(false)),
    ] {
        h.hover(at.x, at.y);
        if let Some(pressed) = press {
            h.primary(at.x, at.y, pressed);
        }
        last = show(h, v, &[]);
        dragged += last.response.as_ref().unwrap().drag_delta();
    }
    (last, dragged)
}

/// PV-V2D-2.7: a host keeps a drag, the wheel or the keys for itself and still hears of clicks and drags.
#[test]
fn a_host_keeps_gestures_for_itself() {
    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    let (from, to) = (pos2(300.0, 200.0), pos2(500.0, 350.0));
    show(&mut h, &mut v, &[]);
    for scheme in [NavigationScheme::Default, NavigationScheme::KiCad] {
        v.navigation = scheme;
        v.gestures = ecad_egui::Gestures::default();
        v.gestures.drag = false;
        let camera = v.camera;
        let (events, dragged) = drag(&mut h, &mut v, from, to);
        assert_eq!((events.boxed, v.camera), (None, camera));
        assert!((dragged - (to - from)).length() < 1.0, "{dragged:?}");
    }
    press(&mut h, from, PointerButton::Primary);
    let events = show(&mut h, &mut v, &[]);
    assert!(events.clicked.is_some());

    let camera = v.camera;
    v.gestures.keys = false;
    v.gestures.wheel = false;
    for _ in 0..3 {
        h.key(Key::ArrowRight, true);
        h.zoom(1.5);
        let events = show(&mut h, &mut v, &[]);
        assert!(events.response.unwrap().has_focus(), "the arrow stays here");
    }
    assert_eq!(v.camera, camera);
    v.gestures = ecad_egui::Gestures::default();
    h.zoom(1.5);
    show(&mut h, &mut v, &[]);
    assert!(v.camera.scale > camera.scale * 1.4);
}

/// PV-V2D-1.12: a finished box is told with its place and its direction on the screen, from either side of
/// the board, so that a host can take only what lies inside.
#[test]
fn a_box_is_told_with_its_direction() {
    let b = board(4, 3);
    for side in [Side::Top, Side::Bottom] {
        let options = BoardOptions {
            side,
            ..BoardOptions::default()
        };
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(board_drawing(&b, &options)));
        v.navigation = NavigationScheme::KiCad;
        show(&mut h, &mut v, &[]);
        let owner = b.components.iter().position(|c| c.side == side).unwrap();
        let owner = Owner::Component(owner);
        let part = v.owner_bounds()[&owner];
        let screen = v.screen_rect(WINDOW, &part);
        let drawing = v.drawing().clone();
        let around = screen.expand(3.0);
        // The whole part, and the left half of it.
        for (area, whole) in [
            (around, true),
            (around.with_max_x(screen.center().x), false),
        ] {
            for (from, to, to_left) in [
                (area.left_top(), area.right_bottom(), false),
                (area.right_top(), area.left_bottom(), true),
            ] {
                let events = drag(&mut h, &mut v, from, to).0;
                let boxed = events.box_area.expect("a box");
                assert_eq!(boxed.to_left, to_left);
                let drawn = v.screen_rect(WINDOW, &boxed.bounds);
                assert!((drawn.min - area.min).length() < 0.1, "{drawn:?} {area:?}");
                assert!((drawn.max - area.max).length() < 0.1, "{drawn:?} {area:?}");
                assert!(events.boxed.unwrap().contains(&owner));
                let inside = drawing.enclosed_in(v.owner_bounds(), &boxed.bounds);
                assert_eq!(inside.contains(&owner), whole, "{side:?}");
            }
        }
    }
}

/// PV-V2D-1.2: a region is fitted as the camera does it, before the first frame too, and a view that keeps
/// its fit has it in each new size until a person moves the view.
#[test]
fn a_region_is_fitted_and_kept_in_a_new_size() {
    let region = Bounds {
        min: [2.0, 3.0],
        max: [9.0, 5.0],
    };
    let mut h = Harness::new();
    let size = |h: &mut Harness, v: &mut DrawingView, size: egui::Vec2| {
        let rect = Rect::from_min_size(Pos2::ZERO, size);
        h.frame_only(|ui| {
            let place = egui::UiBuilder::new().id_salt("view").max_rect(rect);
            ui.scope_builder(place, |ui| v.show(ui, &Highlight::default(), &[]));
        });
        rect
    };
    let fitted = |rect: Rect, area: &Bounds| {
        let mut camera = Camera2d::default();
        camera.fit(rect, area);
        camera
    };
    let mut v = board_view(&board(4, 3));
    v.keep_fit = true;
    v.fit_to(&region);
    let rect = size(&mut h, &mut v, vec2(800.0, 600.0));
    assert_eq!(v.camera, fitted(rect, &region));
    v.fit();
    size(&mut h, &mut v, vec2(800.0, 600.0));
    v.fit_to(&region);
    let rect = size(&mut h, &mut v, vec2(800.0, 600.0));
    assert_eq!(v.camera, fitted(rect, &region));
    let rect = size(&mut h, &mut v, vec2(300.0, 200.0));
    assert_eq!(v.camera, fitted(rect, &region), "in the new size");
    v.fit();
    size(&mut h, &mut v, vec2(300.0, 200.0));
    let rect = size(&mut h, &mut v, vec2(400.0, 500.0));
    assert_eq!(v.camera, fitted(rect, &v.drawing().frame));

    h.hover(100.0, 100.0);
    h.zoom(1.5);
    size(&mut h, &mut v, vec2(400.0, 500.0));
    let moved = v.camera;
    size(&mut h, &mut v, vec2(600.0, 500.0));
    assert_eq!(v.camera, moved, "a person's zoom stays");
    v.keep_fit = false;
    v.fit_to(&region);
    size(&mut h, &mut v, vec2(600.0, 500.0));
    let kept = v.camera;
    size(&mut h, &mut v, vec2(300.0, 200.0));
    assert_eq!(v.camera, kept, "off by default");
}

/// Presses a button on a board, moves far away, presses and lets go the other buttons there and lets the first go.
fn drag_with_others(scheme: NavigationScheme, others: &[PointerButton]) -> Vec<ViewEvents> {
    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    v.navigation = scheme;
    let (from, to) = (pos2(300.0, 200.0), pos2(500.0, 350.0));
    let button = |pos, button, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let mut events = vec![
        Event::PointerMoved(from),
        button(from, PointerButton::Primary, true),
        Event::PointerMoved(to),
    ];
    events.extend(others.iter().map(|b| button(to, *b, true)));
    events.push(button(to, PointerButton::Primary, false));
    events.extend(others.iter().map(|b| button(to, *b, false)));
    show(&mut h, &mut v, &[]);
    let mut told: Vec<ViewEvents> = Vec::new();
    for event in events {
        h.event(event);
        told.push(show(&mut h, &mut v, &[]));
    }
    // The next click is one again.
    press(&mut h, to, PointerButton::Primary);
    assert!(show(&mut h, &mut v, &[]).clicked.is_some());
    told
}

/// PV-V2D-1.5: a drag is no click, whatever else is pressed on the way.
#[test]
fn a_drag_with_another_button_pressed_on_the_way_ends_without_a_click() {
    let second = [PointerButton::Secondary];
    for others in [&[][..], &second, &[PointerButton::Middle]] {
        for (scheme, is_box) in [
            (NavigationScheme::Default, false),
            (NavigationScheme::KiCad, true),
        ] {
            let told = drag_with_others(scheme, others);
            let no_click = |e: &ViewEvents| {
                e.clicked.is_none() && e.double_clicked.is_none() && e.context.is_none()
            };
            assert!(told.iter().all(no_click), "{scheme:?} {others:?}");
            let boxes = told.iter().filter(|e| e.boxed.is_some()).count();
            assert_eq!(boxes, usize::from(is_box), "{scheme:?} {others:?}");
        }
    }
}

/// PV-V2D-1.5: in a slow frame a drag can end and a click follow it, or all of the drag pass.
#[test]
fn a_click_after_a_drag_in_one_frame_counts() {
    let mut h = Harness::new();
    let mut v = board_view(&board(4, 3));
    show(&mut h, &mut v, &[]);
    let (from, to) = (pos2(300.0, 200.0), pos2(500.0, 350.0));
    h.hover(from.x, from.y);
    h.primary(from.x, from.y, true);
    show(&mut h, &mut v, &[]);
    h.hover(to.x, to.y);
    show(&mut h, &mut v, &[]);
    h.primary(to.x, to.y, false);
    press(&mut h, to, PointerButton::Primary);
    assert!(show(&mut h, &mut v, &[]).clicked.is_some());

    h.hover(from.x, from.y);
    h.primary(from.x, from.y, true);
    h.hover(to.x, to.y);
    h.event(Event::PointerButton {
        pos: to,
        button: PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.primary(to.x, to.y, false);
    assert!(show(&mut h, &mut v, &[]).clicked.is_none());
}
