//! Measuring in a 2D view (PV-V2D-6), as a user does it: by moving the pointer and clicking.

mod fixture;

use ecad_draw::Pt;
use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::assembly::LengthUnit;
use ecad_egui::{
    DrawingView, Highlight, NavigationScheme, Ruler, RulerPrompt, ViewEvents, translate,
};
use ecad_model::Board;
use ecad_model::geometry::mm;
use ecad_model::layer::Side;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use fixture::{Harness, arc, board, p, written};

struct Shown {
    harness: Harness,
    view: DrawingView,
    board: Board,
    texts: Vec<String>,
}

fn options(side: Side) -> BoardOptions {
    BoardOptions {
        side,
        ..BoardOptions::default()
    }
}

impl Shown {
    /// Two parts of two pads each at y = 3 mm: pads of 1 x 1.2 mm at x = 3 and 9, round ones at 5 and 11.
    fn new(ruler: Ruler) -> Self {
        let board = board(2, 1);
        let mut shown = Self {
            harness: Harness::new(),
            view: DrawingView::new(arc(board_drawing(&board, &options(Side::Top)))),
            board,
            texts: Vec::new(),
        };
        shown.frame();
        shown.frame();
        shown.view.ruler = ruler;
        shown.view.set_measuring(true);
        shown
    }

    fn frame(&mut self) -> ViewEvents {
        let mut events = ViewEvents::default();
        let view = &mut self.view;
        let shapes = (self.harness).shapes(|ui| events = view.show(ui, &Highlight::default(), &[]));
        self.texts = written(&shapes);
        events
    }

    fn screen(&self, at: Pt) -> Pos2 {
        let window = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        self.view.camera.to_screen(window, at)
    }

    fn hover(&mut self, at: Pt) -> ViewEvents {
        let at = self.screen(at);
        self.harness.hover(at.x, at.y);
        self.frame();
        self.frame()
    }

    /// Presses and lets go at a place of the board, and gives the number of the dimension.
    fn click(&mut self, at: Pt) -> Option<u64> {
        self.hover(at);
        let at = self.screen(at);
        self.harness.primary(at.x, at.y, true);
        let down = self.frame();
        self.harness.primary(at.x, at.y, false);
        let up = self.frame();
        assert_eq!(
            (down.clicked, up.clicked),
            (None, None),
            "nothing is selected"
        );
        up.measured
    }

    fn lengths(&self) -> Vec<String> {
        let all = self.view.dimensions().iter();
        all.map(|d| d.text(self.view.unit)).collect()
    }

    fn writes(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.contains(text))
    }
}

/// PV-V2D-6.1, 6.2, 6.3
#[test]
fn two_clicks_measure_from_centre_to_centre() {
    let mut shown = Shown::new(Ruler::Distance);
    let prompt = |shown: &Shown| shown.view.ruler_state().map(|state| state.prompt);
    assert_eq!(prompt(&shown), Some(RulerPrompt::FirstPoint));
    // A little beside the middles of the pads.
    assert_eq!(shown.click([3.05, 3.04]), None);
    assert_eq!(prompt(&shown), Some(RulerPrompt::SecondPoint));
    let events = shown.hover([8.95, 3.05]);
    assert_eq!(events.hovered, None);
    assert!(
        shown.writes("Centre") && shown.writes("6 mm\nX 6  Y 0"),
        "{:?}",
        shown.texts
    );
    assert!(
        shown.view.dimensions().is_empty(),
        "nothing stays before the click"
    );
    let id = shown.click([8.95, 3.05]).expect("a dimension");
    assert_eq!(shown.lengths(), ["6 mm"]);
    assert_eq!(prompt(&shown), Some(RulerPrompt::FirstPoint));
    // It stays when measuring ends, in the unit of the view.
    shown.view.set_measuring(false);
    shown.view.unit = LengthUnit::Mil;
    shown.frame();
    assert!(shown.writes("236.2 mil"), "{:?}", shown.texts);
    assert!(shown.view.remove_dimension(id) && !shown.view.remove_dimension(id));
    shown.frame();
    assert!(!shown.writes("mil"));
}

/// PV-V2D-6.2
#[test]
fn keys_held_let_go_of_places_and_keep_to_a_direction() {
    let mut shown = Shown::new(Ruler::Distance);
    let held = |shown: &mut Shown, modifiers| {
        shown.harness.event(Event::ModifiersChanged(modifiers));
        shown.hover([5.02, 3.1]);
        let preview = shown.view.ruler_state().and_then(|state| state.preview);
        preview.expect("the second point").to
    };
    shown.click([3.0, 3.0]);
    let plain = held(&mut shown, Modifiers::NONE);
    let free = held(&mut shown, Modifiers::COMMAND);
    let level = held(&mut shown, Modifiers::SHIFT);
    assert_ne!(plain, free);
    assert!(
        (free[0] - 5.02).abs() < 0.01 && (free[1] - 3.1).abs() < 0.01,
        "{free:?}"
    );
    assert!(
        (level[1] - 3.0).abs() < 1e-6 && (level[0] - plain[0]).abs() < 1e-5,
        "{level:?}"
    );
}

/// PV-V2D-6.2: a pointer at rest takes what is there now.
#[test]
fn what_is_under_a_resting_pointer_follows_the_layers_and_the_zoom() {
    let mut shown = Shown::new(Ruler::Distance);
    shown.hover([3.0, 3.0]);
    shown.frame();
    assert!(shown.writes("Centre"), "{:?}", shown.texts);
    let before = shown.view.visible.clone();
    for on in shown.view.visible.values_mut() {
        *on = false;
    }
    shown.frame();
    assert!(!shown.writes("Centre"), "{:?}", shown.texts);
    shown.view.visible = before;
    shown.frame();
    assert!(shown.writes("Centre"), "{:?}", shown.texts);
    // The place under the pointer is now one beside everything.
    shown.view.camera.center[0] += 100.0;
    shown.frame();
    assert!(!shown.writes("Centre"), "{:?}", shown.texts);
}

/// PV-V2D-6.4
#[test]
fn a_clearance_is_from_edge_to_edge() {
    let mut shown = Shown::new(Ruler::Clearance);
    shown.click([3.2, 3.2]);
    // The same pad again is nothing to measure to, and neither is the empty board.
    assert_eq!(shown.click([2.8, 2.8]), None);
    assert_eq!(shown.click([7.0, 0.7]), None);
    let state = shown.view.ruler_state().expect("measuring");
    assert_eq!(state.prompt, RulerPrompt::SecondObject);
    // From the side of the square pad at 3.5 to the round one of 1.2 mm around 5.
    assert!(shown.click([5.2, 3.2]).is_some());
    assert_eq!(shown.view.dimensions()[0].ruler(), Ruler::Clearance);
    let length = shown.view.dimensions()[0].length;
    assert!((length - 0.9).abs() < 2e-6, "{length}");
    assert_eq!(shown.lengths(), ["0.9 mm"]);
    // The pad and the track that starts in it.
    shown.click([6.5, 3.0]);
    shown.click([5.2, 3.2]);
    shown.frame();
    assert!(shown.view.dimensions()[1].is_touching());
    assert!(
        shown.writes("0 mm\ntouching or crossing"),
        "{:?}",
        shown.texts
    );
}

/// PV-V2D-6.5
#[test]
fn escape_drops_the_pick_and_is_the_host_s_after_that() {
    let mut shown = Shown::new(Ruler::Distance);
    shown.click([3.0, 3.0]);
    let escape = |shown: &mut Shown| {
        shown.harness.key(Key::Escape, true);
        let mut is_left = false;
        let view = &mut shown.view;
        shown.harness.shapes(|ui| {
            view.show(ui, &Highlight::default(), &[]);
            is_left = ui.input(|i| i.key_pressed(Key::Escape));
        });
        is_left
    };
    assert!(!escape(&mut shown));
    assert_eq!(
        shown.view.ruler_state().map(|state| state.prompt),
        Some(RulerPrompt::FirstPoint)
    );
    assert!(escape(&mut shown) && shown.view.is_measuring());
    shown.click([9.0, 3.0]);
    assert_eq!(
        shown.view.ruler_state().unwrap().prompt,
        RulerPrompt::SecondPoint
    );
    shown.view.ruler = Ruler::Clearance;
    assert!(escape(&mut shown), "the other ruler had the pick");
    shown.view.ruler = Ruler::Distance;
    assert_eq!(
        shown.view.ruler_state().unwrap().prompt,
        RulerPrompt::FirstPoint
    );
}

/// PV-V2D-6.1
#[test]
fn a_drag_draws_no_selection_box() {
    let mut shown = Shown::new(Ruler::Distance);
    shown.view.navigation = NavigationScheme::KiCad;
    for measuring in [true, false] {
        shown.view.set_measuring(measuring);
        shown.hover([1.0, 1.0]);
        let (from, to) = (shown.screen([1.0, 1.0]), shown.screen([7.0, 6.0]));
        shown.harness.primary(from.x, from.y, true);
        shown.frame();
        shown.harness.hover(to.x, to.y);
        shown.frame();
        shown.harness.primary(to.x, to.y, false);
        let events = shown.frame();
        assert_eq!(events.boxed.is_none(), measuring);
        assert_eq!(events.measured, None);
    }
}

/// PV-V2D-6.6
#[test]
fn dimensions_stay_with_the_board_and_go_with_what_moved() {
    let mut shown = Shown::new(Ruler::Distance);
    shown.click([3.0, 3.0]);
    shown.click([9.0, 3.0]);
    shown.click([11.0, 3.0]);
    shown.click([9.0, 3.0]);
    shown.view.ruler = Ruler::Clearance;
    shown.click([3.2, 3.2]);
    shown.click([5.2, 3.2]);
    let before = shown.lengths();
    assert_eq!(before.len(), 3);
    let turned = options(Side::Bottom);
    shown.view.set_side(&shown.board, &turned);
    shown.frame();
    assert_eq!(shown.lengths(), before);
    // The first pad moves: what was measured from it is gone, the rest stays.
    shown.board.pads[0].position = p(2.5, 3.0);
    let moved = board_drawing(&shown.board, &turned);
    // Also in a view of its own, as of a file that was read again.
    let kept = shown.view.keep_dimensions();
    let mut again = DrawingView::new(arc(moved.clone()));
    assert_eq!(again.restore_dimensions(&kept), 2);
    assert_eq!(again.dimensions().len(), 1);
    assert_eq!(again.dimensions()[0].id, kept.all()[1].id);
    shown.view.set_drawing(arc(moved));
    shown.frame();
    assert_eq!(shown.lengths(), ["2 mm"]);
}

/// PV-V2D-6.6
#[test]
fn retained_clearances_follow_small_shifts_but_require_the_same_objects() {
    let mut shown = Shown::new(Ruler::Clearance);
    shown.click([3.2, 3.2]);
    let id = shown.click([5.2, 3.2]).unwrap();
    let update = |shown: &mut Shown| {
        let drawing = board_drawing(&shown.board, &options(Side::Top));
        shown.view.set_drawing(arc(drawing));
    };
    shown.board.pads[1].position = p(5.0008, 3.0);
    update(&mut shown);
    let kept = &shown.view.dimensions()[0];
    assert_eq!(kept.id, id);
    assert!((kept.length - 0.9008).abs() < 2e-6, "{kept:?}");
    // The same gap remains at x = 3.5, but the other edge of the pad moved.
    shown.board.pads[0].position = p(3.1, 3.0);
    shown.board.pads[0].size.width = mm(0.8);
    update(&mut shown);
    assert_eq!(shown.view.dimensions(), []);
}

/// PV-V2D-6.7
#[test]
fn a_line_that_leaves_the_picture_has_its_text_in_it() {
    let mut shown = Shown::new(Ruler::Distance);
    shown.click([3.0, 3.0]);
    shown.click([9.0, 3.0]);
    shown.view.camera.scale *= 12.0;
    shown.view.camera.center = [3.2, 3.0];
    shown.frame();
    assert!(shown.writes("6 mm"));
    shown.view.camera.center = [6.0, 8.0];
    shown.frame();
    assert!(!shown.writes("6 mm"), "nothing of the line is in view");
}

/// PV-V2D-4.9
#[test]
fn the_name_of_a_place_is_in_the_words_of_the_host() {
    let mut shown = Shown::new(Ruler::Distance);
    let view = &mut shown.view;
    shown.harness.shapes(|ui| {
        translate(ui.ctx(), |word| fixture::bracketed(word));
        view.show(ui, &Highlight::default(), &[]);
    });
    shown.hover([3.0, 3.0]);
    assert!(shown.writes("<Centre>"), "{:?}", shown.texts);
}

/// PV-V2D-6.1: a click with another button, or on the view of another program state, measures nothing.
#[test]
fn a_secondary_click_still_asks_for_a_menu() {
    let mut shown = Shown::new(Ruler::Distance);
    let at = shown.screen([3.0, 3.0]);
    shown.hover([3.0, 3.0]);
    let button = |pressed| Event::PointerButton {
        pos: pos2(at.x, at.y),
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    shown.harness.event(button(true));
    shown.frame();
    shown.harness.event(button(false));
    let events = shown.frame();
    assert!(events.context.is_some() && events.measured.is_none());
    assert_eq!(
        shown.view.ruler_state().map(|state| state.prompt),
        Some(RulerPrompt::FirstPoint)
    );
}

/// PV-V2D-6.6: a dimension stays though a layer that is hidden has another kind of place at its end.
#[test]
fn dimensions_between_places_under_hidden_ones_stay() {
    // The track on the bottom begins at the middle of a pad on the top.
    let mut shown = Shown::new(Ruler::Distance);
    let same = arc(board_drawing(&shown.board, &options(Side::Top)));
    shown.view.set_drawing(same.clone());
    for (key, on) in &mut shown.view.visible {
        *on = key == "bottom_copper";
    }
    shown.click([11.0, 3.0]);
    shown.click([15.0, 3.0]);
    assert_eq!(shown.lengths(), ["4 mm"]);
    shown.view.set_drawing(same);
    assert_eq!(shown.lengths(), ["4 mm"], "nothing has changed");
    shown.view.set_side(&shown.board, &options(Side::Bottom));
    assert_eq!(shown.lengths(), ["4 mm"]);
    // The track is the last one.
    shown.board.tracks.pop();
    let without = board_drawing(&shown.board, &options(Side::Bottom));
    shown.view.set_drawing(arc(without));
    assert_eq!(shown.lengths(), [""; 0]);
}

/// PV-V2D-6.6
#[test]
fn a_clearance_stays_when_its_objects_get_other_numbers() {
    let mut shown = Shown::new(Ruler::Clearance);
    shown.click([3.2, 3.2]);
    shown.click([5.2, 3.2]);
    let mut other = shown.board.pads[0].clone();
    other.position = p(14.0, 7.5);
    shown.board.pads.insert(0, other);
    let update = |shown: &mut Shown| {
        let drawing = board_drawing(&shown.board, &options(Side::Top));
        shown.view.set_drawing(arc(drawing));
    };
    update(&mut shown);
    assert_eq!(shown.lengths(), ["0.9 mm"]);
    // It follows the objects by their new numbers from then on.
    shown.board.pads[0].position = p(14.0, 7.0);
    update(&mut shown);
    assert_eq!(shown.lengths(), ["0.9 mm"]);
    shown.board.pads[1].position = p(2.5, 3.0);
    update(&mut shown);
    assert_eq!(shown.lengths(), [""; 0]);
}

/// PV-V2D-6.9
#[test]
fn a_quick_second_click_counts_after_a_miss() {
    let mut shown = Shown::new(Ruler::Clearance);
    let quick = |shown: &mut Shown, x: f32| {
        let at = shown.screen([x, 3.0]);
        shown.harness.hover(at.x, at.y);
        for pressed in [true, false] {
            shown.harness.primary(at.x, at.y, pressed);
            shown.frame();
        }
        shown.view.ruler_state().map(|state| state.prompt)
    };
    // The pad begins at 2.5 mm.
    assert!(shown.screen([2.53, 3.0]).x - shown.screen([2.4, 3.0]).x < 6.0);
    assert_eq!(quick(&mut shown, 2.4), Some(RulerPrompt::FirstObject));
    assert_eq!(quick(&mut shown, 2.53), Some(RulerPrompt::SecondObject));
}

/// PV-V2D-6.7: no line strikes through the text of another dimension.
#[test]
fn texts_lie_over_the_lines_of_all_dimensions() {
    let mut shown = Shown::new(Ruler::Distance);
    for at in [[3.0, 3.0], [9.0, 3.0], [5.0, 3.0], [11.0, 3.0]] {
        shown.click(at);
    }
    assert_eq!(shown.lengths(), ["6 mm", "6 mm"]);
    shown.view.set_measuring(false);
    let color = shown.view.look.dimension;
    let view = &mut shown.view;
    let shapes = (shown.harness).shapes(|ui| {
        view.show(ui, &Highlight::default(), &[]);
    });
    let is_line = |s: &egui::Shape| matches!(s, egui::Shape::LineSegment { stroke, .. } if stroke.color == color);
    let is_text =
        |s: &egui::Shape| matches!(s, egui::Shape::Text(t) if t.galley.text().starts_with("6 mm"));
    let shapes: Vec<_> = shapes.iter().map(|s| &s.shape).collect();
    let last = shapes.iter().rposition(|s| is_line(s)).expect("lines");
    let first = shapes.iter().position(|s| is_text(s)).expect("texts");
    assert!(last < first, "{last} {first}");
}

/// PV-V2D-6.4: after a hole the copper of a pad is meant, and not its drill.
#[test]
fn a_clearance_from_a_hole_is_to_the_copper_of_a_pad() {
    use ecad_model::board::{Drill, Hole};
    use ecad_model::layer::LayerSpan;
    let mut shown = Shown::new(Ruler::Clearance);
    let drill = |d| Drill {
        diameter: mm(d),
        ..Drill::default()
    };
    shown.board.pads[0].drill = Some(drill(0.5));
    shown.board.pads[0].copper = Some(LayerSpan::THROUGH);
    shown.board.holes.push(Hole {
        position: p(1.0, 3.0),
        drill: drill(1.0),
        ..Hole::default()
    });
    let drawing = board_drawing(&shown.board, &options(Side::Top));
    shown.view.set_drawing(arc(drawing));
    shown.click([1.0, 3.0]);
    shown.click([3.0, 3.0]);
    assert_eq!(shown.lengths(), ["1 mm"]);
}
