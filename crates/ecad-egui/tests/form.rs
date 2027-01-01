//! The form of a generator, driven by the names of its fields and buttons.

mod fixture;

use ecad_egui::form::{figure_list, parameter_form};
use ecad_generate::{Figure, Parameter, Value, Values};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton};
use fixture::host::Host;

fn parameters() -> Vec<Parameter> {
    let column = Parameter::count("turns", "Turns", 1, [1, 20]);
    let rows = vec![Values::default().with("turns", 2.0)];
    vec![
        Parameter::number("width", "Width", 0.2, "mm").range(0.05, 10.0),
        Parameter::flag("tap", "Centre tap", false),
        Parameter::number("tap_width", "Tap width", 0.4, "mm").when("tap", true),
        Parameter::text("name", "Name", "L"),
        Parameter::list("layers", "Layers", "layer", vec![column], [1, 3], rows).group("Layers"),
    ]
}

struct Form {
    host: Host,
    values: Values,
    changes: usize,
}

impl Form {
    fn new() -> Self {
        let mut form = Self {
            host: Host::new(),
            values: Values::default(),
            changes: 0,
        };
        form.frames(3);
        form
    }

    fn frames(&mut self, count: usize) {
        let all = parameters();
        for _ in 0..count {
            let (values, changes) = (&mut self.values, &mut self.changes);
            self.host.frame(|ui| {
                *changes += usize::from(parameter_form(ui, &all, values));
            });
        }
    }

    fn click(&mut self, role: Role, name: &str) {
        let at = self.host.centre(role, name);
        self.host.press(at, PointerButton::Primary, Modifiers::NONE);
        self.frames(4);
    }

    fn fill(&mut self, role: Role, name: &str, text: &str) {
        self.click(role, name);
        self.host.key(Key::A, Modifiers::COMMAND);
        self.host.h.event(Event::Text(text.into()));
        self.frames(2);
    }
}

/// PV-GEN-4.1, PV-GEN-4.2
#[test]
fn a_form_keeps_what_differs_from_the_defaults() {
    let mut form = Form::new();
    assert_eq!((form.changes, &form.values), (0, &Values::default()));
    assert!(!form.host.has(Role::SpinButton, "Tap width"));

    form.click(Role::Switch, "Centre tap");
    assert_eq!(form.values.get("tap"), Some(&Value::Flag(true)));
    assert_eq!(form.changes, 1);
    assert!(form.host.has(Role::SpinButton, "Tap width"));
    form.click(Role::Switch, "Centre tap");
    assert_eq!(form.values, Values::default());

    form.fill(Role::SpinButton, "Width", "0.5");
    form.host.key(Key::Enter, Modifiers::NONE);
    form.frames(3);
    assert_eq!(form.values.get("width"), Some(&Value::Number(0.5)));
}

/// PV-GEN-4.2
#[test]
fn a_text_counts_when_it_is_entered_or_left() {
    let mut form = Form::new();
    form.fill(Role::TextInput, "Name", "T1");
    assert_eq!(form.values.get("name"), None);
    form.host.key(Key::Enter, Modifiers::NONE);
    form.frames(3);
    assert_eq!(form.values.get("name"), Some(&Value::Text("T1".into())));
    form.fill(Role::TextInput, "Name", "T2");
    form.click(Role::SpinButton, "Width");
    assert_eq!(form.values.get("name"), Some(&Value::Text("T2".into())));
}

/// PV-GEN-4.3
#[test]
fn rows_are_added_moved_and_removed() {
    let mut form = Form::new();
    form.click(Role::Button, "Add layer");
    form.click(Role::Button, "Add layer");
    // Each is a copy of the one before it, and there are no more than three.
    let turns = |form: &Form| -> Vec<Option<Value>> {
        let rows = form.values.rows("layers").iter();
        rows.map(|row| row.get("turns").cloned()).collect()
    };
    assert_eq!(turns(&form), vec![Some(Value::Number(2.0)); 3]);
    form.click(Role::Button, "Add layer");
    assert_eq!(turns(&form).len(), 3);

    let mut rows = form.values.rows("layers").to_vec();
    rows[2].set("turns", 5.0);
    form.values.set("layers", Value::List(rows));
    form.frames(2);
    form.click(Role::Button, "Move layer 3 up");
    assert_eq!(turns(&form)[1], Some(Value::Number(5.0)));
    form.click(Role::Button, "Remove layer 2");
    form.click(Role::Button, "Remove layer 2");
    // As at first, so there is nothing to keep.
    assert_eq!(form.values, Values::default());
    form.click(Role::Button, "Remove layer 1");
    assert_eq!(form.values, Values::default());
}

/// PV-GEN-4.4
#[test]
fn figures_have_four_digits_and_their_unit() {
    let mut host = Host::new();
    let figures = [
        Figure::new("l", "Inductance", 12.345_678, "uH"),
        Figure::new("n", "Ratio", 3.0, ""),
        Figure::new("r", "Resistance", 0.012_345, "ohm"),
        Figure::new("e", "Error", -0.000_000_4, "mm"),
    ];
    for _ in 0..2 {
        host.frame(|ui| figure_list(ui, &figures));
    }
    for text in ["12.35 uH", "3", "0.01235 ohm", "0 mm", "Inductance"] {
        let said = |n: &egui::accesskit::Node| n.value() == Some(text) || n.label() == Some(text);
        assert!(host.nodes.iter().any(|(_, n)| said(n)), "{text}");
    }
}

/// PV-GEN-4.4
#[test]
fn a_figure_without_a_finite_value_is_listed_and_does_not_panic() {
    let mut host = Host::new();
    let figures = [f64::INFINITY, f64::NEG_INFINITY, f64::NAN]
        .map(|value| Figure::new("r", "Resistance", value, "ohm"));
    for _ in 0..2 {
        host.frame(|ui| figure_list(ui, &figures));
    }
    let mut said = host.nodes.iter().filter_map(|(_, n)| n.value());
    assert!(said.any(|text| text == "inf ohm"), "{:?}", host.nodes);
}
