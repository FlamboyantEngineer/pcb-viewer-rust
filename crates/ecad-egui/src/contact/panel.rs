//! The list of pairs with its filters.

use std::cmp::Ordering;
use std::sync::Arc;

use egui::{ComboBox, DragValue, Grid, RichText, ScrollArea, Ui};
use pcb_scene3d::contact::{BodyId, Class, ContactShape, PairResult, Reason, Report, Validity};

/// The classes in the order they are listed: what most needs a look comes first.
const CLASSES: [Class; 5] = [
    Class::Overlapping,
    Class::Unresolved,
    Class::Touching,
    Class::WithinTolerance,
    Class::Separated,
];

/// Most rows shown. The rest is counted.
const ROWS: usize = 500;

/// What a class is called.
pub fn class_name(class: Class) -> &'static str {
    match class {
        Class::Separated => "Apart",
        Class::WithinTolerance => "Small gap",
        Class::Touching => "Touching",
        Class::Overlapping => "Overlap",
        Class::Unresolved => "Unresolved",
    }
}

/// A result in a few words, such as `faces, 60.00 mm²`.
pub fn describe(pair: &PairResult) -> String {
    let approximate = if pair.uncertainty > 0.0 {
        format!(" ± {}", length(pair.uncertainty))
    } else {
        String::new()
    };
    match pair.class {
        Class::Separated | Class::WithinTolerance => {
            format!("{}{approximate}", length(pair.separation))
        }
        Class::Touching => touching(pair),
        Class::Overlapping => {
            let Some(overlap) = &pair.overlap else {
                return "in one place".to_owned();
            };
            let volume = overlap
                .volume
                .map_or(String::new(), |v| format!(", about {:.3} mm³", v.value));
            format!("{} thick{volume}", length(overlap.thickness))
        }
        Class::Unresolved => {
            let why = match pair.reason {
                Some(Reason::Approximation) => "fit finer than the triangles",
                Some(Reason::OpenSurface) | None => "a surface is open",
            };
            if pair.separation > 0.0 {
                format!("{why}, {} apart", length(pair.separation))
            } else {
                why.to_owned()
            }
        }
    }
}

fn touching(pair: &PairResult) -> String {
    let area = pair.area();
    if area > 0.0 {
        return format!("faces, {area:.2} mm²");
    }
    let lines = pair.contacts.iter().map(|c| match c.shape {
        ContactShape::Line { length, .. } => length,
        ContactShape::Face { .. } | ContactShape::Point { .. } => 0.0,
    });
    let long: f64 = lines.sum();
    if long > 0.0 {
        return format!("along {long:.2} mm");
    }
    match pair.contacts.len() {
        0 | 1 => "at a point".to_owned(),
        count => format!("at {count} points"),
    }
}

/// Millimetres with the digits that matter for a gap.
pub(super) fn length(mm: f64) -> String {
    if mm < 1.0 {
        format!("{mm:.4} mm")
    } else {
        format!("{mm:.2} mm")
    }
}

/// Which pairs are listed.
#[derive(Debug, Clone, PartialEq)]
pub struct ContactFilter {
    /// The classes listed. Pairs that are apart are not, by default.
    pub classes: Vec<Class>,
    /// Only pairs with this body.
    pub body: Option<BodyId>,
    /// Pairs that are apart by more than this are left out, millimetres.
    pub largest_gap: f64,
    /// Overlaps thinner than this are left out, millimetres.
    pub least_overlap: f64,
}

impl Default for ContactFilter {
    fn default() -> Self {
        Self {
            classes: CLASSES[..4].to_vec(),
            body: None,
            largest_gap: f64::INFINITY,
            least_overlap: 0.0,
        }
    }
}

impl ContactFilter {
    /// Whether a pair is listed.
    pub fn has(&self, pair: &PairResult) -> bool {
        let thickness = pair.overlap.as_ref().map_or(0.0, |o| o.thickness);
        self.classes.contains(&pair.class)
            && self.body.is_none_or(|b| pair.bodies.contains(&b))
            && (pair.class == Class::Overlapping || pair.separation <= self.largest_gap)
            && (pair.class != Class::Overlapping || thickness >= self.least_overlap)
    }

    /// The pairs listed, in the order of [`ContactPanel`]: overlaps from the thickest, unresolved
    /// ones, contacts from the largest, then gaps from the smallest.
    pub fn list<'a>(&self, report: &'a Report) -> Vec<&'a PairResult> {
        let mut pairs: Vec<&PairResult> = (report.pairs.iter())
            .map(Arc::as_ref)
            .filter(|p| self.has(p))
            .collect();
        pairs.sort_by(|a, b| order(a, b));
        pairs
    }
}

fn order(a: &PairResult, b: &PairResult) -> Ordering {
    let place = |p: &PairResult| CLASSES.iter().position(|c| *c == p.class);
    let thickness = |p: &PairResult| p.overlap.as_ref().map_or(0.0, |o| o.thickness);
    place(a)
        .cmp(&place(b))
        .then_with(|| thickness(b).total_cmp(&thickness(a)))
        .then_with(|| b.area().total_cmp(&a.area()))
        .then_with(|| a.separation.total_cmp(&b.separation))
        .then_with(|| a.bodies.cmp(&b.bodies))
}

/// What was done in the panel this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContactEvents {
    /// Another pair was picked, or none; [`ContactPanel::selected`] has it.
    pub changed: bool,
    /// A pair to bring into view: its row was clicked twice, or its button.
    pub focus: Option<[BodyId; 2]>,
}

/// A list of the pairs of a report. Keep it between frames.
#[derive(Debug, Clone, Default)]
pub struct ContactPanel {
    /// Which pairs are listed.
    pub filter: ContactFilter,
    /// The pair picked, by its bodies. It stays picked while a filter hides it and while the report
    /// changes.
    pub selected: Option<[BodyId; 2]>,
    /// The pair whose row was last brought into view.
    scrolled: Option<[BodyId; 2]>,
}

impl ContactPanel {
    /// The result of the picked pair, when the report has one.
    pub fn result<'a>(&self, report: &'a Report) -> Option<&'a PairResult> {
        let [a, b] = self.selected?;
        report.pair(a, b)
    }

    /// Shows the filters, the list and what is known about the picked pair. `name` names a body.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        report: &Report,
        name: impl Fn(BodyId) -> String,
    ) -> ContactEvents {
        let before = self.selected;
        let mut events = ContactEvents::default();
        self.filters(ui, report, &name);
        ui.separator();
        let pairs = self.filter.list(report);
        if pairs.is_empty() {
            let text = if report.pairs.is_empty() {
                "No bodies come near each other."
            } else {
                "No pair passes the filter."
            };
            ui.weak(text);
        }
        // Room for the details below, whichever pair is picked.
        let height = (ui.available_height() - 190.0).max(120.0);
        ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for pair in pairs.iter().take(ROWS) {
                    let [a, b] = pair.bodies;
                    let title = format!("{} / {}", name(a), name(b));
                    let text = format!("{title}\n{}: {}", class_name(pair.class), describe(pair));
                    let is_picked = self.selected == Some(pair.bodies);
                    let row = ui.selectable_label(is_picked, text);
                    if is_picked && self.scrolled != self.selected {
                        self.scrolled = self.selected;
                        row.scroll_to_me(None);
                    }
                    if row.clicked() {
                        self.selected = Some(pair.bodies);
                    }
                    if row.double_clicked() {
                        events.focus = Some(pair.bodies);
                    }
                }
                if pairs.len() > ROWS {
                    ui.weak(format!("{} more", pairs.len() - ROWS));
                }
            });
        ui.separator();
        if let Some(pair) = self.result(report) {
            details(ui, report, pair, &name);
            ui.horizontal(|ui| {
                if ui.button("Focus").clicked() {
                    events.focus = Some(pair.bodies);
                }
                if ui.button("Clear").clicked() {
                    self.selected = None;
                }
            });
        } else if self.selected.is_some() {
            ui.weak("The picked bodies are not near each other.");
        } else {
            self.scrolled = None;
            ui.weak("Pick a pair to see it in the scene.");
        }
        notes(ui, report, &name);
        events.changed = self.selected != before;
        events
    }

    fn filters(&mut self, ui: &mut Ui, report: &Report, name: &impl Fn(BodyId) -> String) {
        ui.horizontal_wrapped(|ui| {
            for class in CLASSES {
                let is_on = self.filter.classes.contains(&class);
                let text = format!("{} {}", class_name(class), report.count(class));
                if ui.selectable_label(is_on, text).clicked() {
                    if is_on {
                        self.filter.classes.retain(|c| *c != class);
                    } else {
                        self.filter.classes.push(class);
                    }
                }
            }
        });
        Grid::new("contact filters").num_columns(2).show(ui, |ui| {
            ui.label("Body");
            let shown = self.filter.body.map_or("Any".to_owned(), name);
            ComboBox::from_id_salt("contact body")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.body, None, "Any");
                    for body in &report.bodies {
                        let own = Some(body.body);
                        ui.selectable_value(&mut self.filter.body, own, name(body.body));
                    }
                });
            ui.end_row();
            let gap = ui.label("Largest gap");
            // An endless one is shown as the gap of the report, which no small gap exceeds.
            let mut largest = self.filter.largest_gap.min(report.settings.gap);
            let field = DragValue::new(&mut largest)
                .range(0.0..=report.settings.gap)
                .speed(0.001)
                .suffix(" mm");
            if ui.add(field).labelled_by(gap.id).changed() {
                self.filter.largest_gap = if largest < report.settings.gap {
                    largest
                } else {
                    f64::INFINITY
                };
            }
            ui.end_row();
            let least = ui.label("Least overlap");
            let field = DragValue::new(&mut self.filter.least_overlap)
                .range(0.0..=1e3)
                .speed(0.01)
                .suffix(" mm");
            ui.add(field).labelled_by(least.id);
            ui.end_row();
        });
    }
}

fn details(ui: &mut Ui, report: &Report, pair: &PairResult, name: &impl Fn(BodyId) -> String) {
    let [a, b] = pair.bodies;
    ui.label(RichText::new(format!("{} / {}", name(a), name(b))).strong());
    ui.label(format!("{}: {}", class_name(pair.class), describe(pair)));
    let count =
        |is: fn(&ContactShape) -> bool| pair.contacts.iter().filter(|c| is(&c.shape)).count();
    let counts = [
        (count(|s| matches!(s, ContactShape::Face { .. })), "areas"),
        (count(|s| matches!(s, ContactShape::Line { .. })), "lines"),
        (count(|s| matches!(s, ContactShape::Point { .. })), "points"),
    ];
    let parts: Vec<String> = (counts.iter())
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{what}: {n}"))
        .collect();
    if !parts.is_empty() {
        ui.label(parts.join(", "));
    }
    if pair.class != Class::Unresolved && !pair.is_certain(&report.settings) {
        ui.label("Round surfaces are approximated by triangles: the class may differ.");
    }
}

/// What the report does not cover.
fn notes(ui: &mut Ui, report: &Report, name: &impl Fn(BodyId) -> String) {
    if !report.is_finished() {
        ui.weak(format!("{} pairs not checked yet", report.pending.len()));
    }
    for body in &report.bodies {
        match &body.geometry {
            Err(reason) => {
                ui.weak(format!("{} was not checked: {reason}", name(body.body)));
            }
            Ok(Validity::Open { edges }) => {
                let text = format!("{} is not closed ({edges} open edges)", name(body.body));
                ui.weak(text);
            }
            Ok(Validity::Closed | Validity::Rewound) => {}
        }
    }
}
