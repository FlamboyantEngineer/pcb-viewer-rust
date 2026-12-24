//! The lists beside a view, driven by name and role, by the pointer and by the keyboard.

mod fixture;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::legend::{LegendOptions, layer_legend_with};
use ecad_egui::{DrawingView, NavigationScheme, ViewKind, navigation_legend};
use ecad_model::layer::{Layer, Side};
use egui::accesskit::{Node, Role};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};
use fixture::{Harness, arc, board};

struct Host {
    h: Harness,
    nodes: Vec<(egui::accesskit::NodeId, Node)>,
    focus: Option<egui::accesskit::NodeId>,
}

impl Host {
    fn new() -> Self {
        let h = Harness::new();
        h.ctx.enable_accesskit();
        Self {
            h,
            nodes: Vec::new(),
            focus: None,
        }
    }

    fn frame(&mut self, ui_fn: impl FnMut(&mut egui::Ui)) {
        let out = self.h.output(ui_fn);
        if let Some(update) = out.platform_output.accesskit_update {
            self.focus = Some(update.focus);
            self.nodes = update.nodes;
        }
    }

    fn named(&self, role: Role, name: &str) -> &Node {
        let found = |n: &&(_, Node)| n.1.role() == role && n.1.label() == Some(name);
        let node = self.nodes.iter().find(found);
        &node.unwrap_or_else(|| panic!("no {role:?} {name:?}")).1
    }

    fn centre(&self, role: Role, name: &str) -> Pos2 {
        let r = self.named(role, name).bounds().expect("bounds");
        pos2(
            f64::midpoint(r.x0, r.x1) as f32,
            f64::midpoint(r.y0, r.y1) as f32,
        )
    }

    fn focused(&self) -> Option<&str> {
        let node = self.nodes.iter().find(|(id, _)| Some(*id) == self.focus)?;
        node.1.label()
    }

    fn press(&mut self, at: Pos2, button: PointerButton, modifiers: Modifiers) {
        self.h.event(Event::ModifiersChanged(modifiers));
        self.h.event(Event::PointerMoved(at));
        for pressed in [true, false] {
            self.h.event(Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers,
            });
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.h.event(Event::ModifiersChanged(modifiers));
        for pressed in [true, false] {
            self.h.event(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
        }
    }
}

fn view(side: Side) -> DrawingView {
    let options = BoardOptions {
        side,
        ..BoardOptions::default()
    };
    DrawingView::new(arc(board_drawing(&board(4, 3), &options)))
}

fn shown(v: &DrawingView) -> Vec<&str> {
    let layers = v.drawing().layers.iter();
    let shown = layers.filter(|l| v.is_visible(&l.key));
    shown.map(|l| l.key.as_str()).collect()
}

/// Shows the legend until a click or key has had its effect; whether it reported a change.
fn settle(host: &mut Host, v: &mut DrawingView, options: LegendOptions<'_>) -> bool {
    let mut changed = false;
    for _ in 0..3 {
        host.frame(|ui| changed |= layer_legend_with(ui, v, options));
    }
    changed
}

/// PV-V2D-4.4: the rows are a list of named controls; pointer and names do what they say.
#[test]
fn layers_are_toggled_isolated_and_made_active_by_name() {
    let mut host = Host::new();
    let mut v = view(Side::Top);
    let options = LegendOptions::default();
    settle(&mut host, &mut v, options);
    assert_eq!(host.named(Role::List, "Layers").role(), Role::List);
    let all = v.drawing().layers.len();

    let hide = host.centre(Role::Button, "Hide all");
    host.press(hide, PointerButton::Primary, Modifiers::NONE);
    assert!(settle(&mut host, &mut v, options));
    assert!(shown(&v).is_empty());
    let show = host.centre(Role::Button, "Show all");
    host.press(show, PointerButton::Primary, Modifiers::NONE);
    assert!(settle(&mut host, &mut v, options));
    assert_eq!(shown(&v).len(), all);

    let top = Layer::TOP_COPPER.key();
    let name = v.drawing().layer(&top).expect("top copper").name.clone();
    let eye = host.centre(Role::Button, &format!("Show {name}"));
    host.press(eye, PointerButton::Primary, Modifiers::NONE);
    assert!(settle(&mut host, &mut v, options));
    assert_eq!(shown(&v).len(), all - 1);
    assert!(!v.is_visible(&top));

    let row = host.centre(Role::Button, &name);
    host.press(row, PointerButton::Primary, Modifiers::NONE);
    settle(&mut host, &mut v, options);
    assert_eq!(v.active_layer.as_ref(), Some(&top));
    assert!(v.is_visible(&top), "an active layer is shown");

    host.press(row, PointerButton::Primary, Modifiers::ALT);
    settle(&mut host, &mut v, options);
    assert_eq!(shown(&v), [top.as_str()]);
}

/// PV-V2D-4.4: the list is one tab stop; arrows move in it and the menu opens from the keyboard.
#[test]
fn a_layer_is_isolated_from_the_keyboard() {
    let mut host = Host::new();
    let mut v = view(Side::Top);
    let options = LegendOptions {
        plain: true,
        ..LegendOptions::default()
    };
    settle(&mut host, &mut v, options);
    let first = v.drawing().layers[0].name.clone();
    let second = v.drawing().layers[1].clone();
    for _ in 0..4 {
        if host.focused() == Some(first.as_str()) {
            break;
        }
        host.key(Key::Tab, Modifiers::NONE);
        settle(&mut host, &mut v, options);
    }
    assert_eq!(host.focused(), Some(first.as_str()));
    host.key(Key::ArrowDown, Modifiers::NONE);
    settle(&mut host, &mut v, options);
    assert_eq!(host.focused(), Some(second.name.as_str()));
    host.key(Key::F10, Modifiers::SHIFT);
    settle(&mut host, &mut v, options);
    host.named(Role::MenuItem, "Show only this layer");
    host.key(Key::Enter, Modifiers::NONE);
    settle(&mut host, &mut v, options);
    assert_eq!(shown(&v), [second.key.as_str()]);
}

/// PV-V2D-4.4: with the board, the layers are listed from the top face down on either side.
#[test]
fn the_physical_order_does_not_turn_with_the_board() {
    let mut b = board(4, 3);
    b.copper_layer_count = 4;
    b.stackup = [
        Layer::TOP_COPPER,
        Layer::Copper(1),
        Layer::Copper(2),
        Layer::BOTTOM_COPPER,
    ]
    .map(|layer| ecad_model::layer::StackEntry {
        layer: Some(layer),
        ..Default::default()
    })
    .into();
    for side in [Side::Top, Side::Bottom] {
        let options = BoardOptions {
            side,
            ..BoardOptions::default()
        };
        let mut v = DrawingView::new(arc(board_drawing(&b, &options)));
        let mut host = Host::new();
        let legend = LegendOptions {
            stack: Some(&b),
            ..LegendOptions::default()
        };
        settle(&mut host, &mut v, legend);
        let heights: Vec<f32> = b
            .copper_layers()
            .iter()
            .map(|l| {
                let name = &v.drawing().layer(&l.key()).expect("a layer").name;
                host.centre(Role::Button, name).y
            })
            .collect();
        assert!(heights.is_sorted(), "{side:?}: {heights:?}");
    }
}

/// PV-V2D-2.6: the legend reads out its gestures, and a click offers the other schemes.
#[test]
fn the_navigation_legend_names_the_gestures_and_changes_the_scheme() {
    let mut host = Host::new();
    let mut scheme = NavigationScheme::Fusion;
    let mut settle = |host: &mut Host| {
        for _ in 0..3 {
            host.frame(|ui| {
                navigation_legend(ui, &mut scheme, ViewKind::Scene);
            });
        }
        scheme
    };
    settle(&mut host);
    let name = "Mouse navigation, Fusion: \
        Pan · Middle drag, Zoom · Wheel, Orbit · Shift+Middle drag";
    let at = host.centre(Role::Button, name);
    host.press(at, PointerButton::Primary, Modifiers::NONE);
    settle(&mut host);
    let kicad = host.centre(Role::MenuItemCheckBox, "KiCad");
    host.press(kicad, PointerButton::Primary, Modifiers::NONE);
    assert_eq!(settle(&mut host), NavigationScheme::KiCad);
}
