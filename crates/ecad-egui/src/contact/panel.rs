//! The list of pairs with its filters.

use std::cmp::Ordering;
use std::ops::Range;
use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{ComboBox, DragValue, Grid, Rect, RichText, ScrollArea, TextStyle, Ui, vec2};
use pcb_scene3d::contact::{
    BodyId, Class, ContactShape, Coverage, PairResult, Reason, Report, Validity,
};

use crate::assembly::LengthUnit;
use crate::measure::Unit;

/// The classes in the order they are listed: what most needs a look comes first.
const CLASSES: [Class; 5] = [
    Class::Overlapping,
    Class::Unresolved,
    Class::Touching,
    Class::WithinTolerance,
    Class::Separated,
];

/// Bodies that the report does not cover up to which their names are shown at once.
const FEW: usize = 3;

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

/// A result in a few words, such as `faces, 60 mm²`.
pub fn describe(pair: &PairResult, unit: LengthUnit) -> String {
    let approximate = if pair.uncertainty > 0.0 {
        format!(" ± {}", unit.text(pair.uncertainty))
    } else {
        String::new()
    };
    match pair.class {
        Class::Separated | Class::WithinTolerance => {
            format!("{}{approximate}", unit.text(pair.separation))
        }
        Class::Touching => touching(pair, unit),
        Class::Overlapping => {
            let Some(overlap) = &pair.overlap else {
                return "in one place".to_owned();
            };
            let volume = (overlap.volume).map_or(String::new(), |v| about(v.value, unit));
            format!("{} thick{volume}", unit.text(overlap.thickness))
        }
        Class::Unresolved => {
            let why = match pair.reason {
                Some(Reason::Approximation) => "fit finer than the triangles",
                Some(Reason::OpenSurface) | None => "a surface is open",
            };
            if pair.separation > 0.0 {
                format!("{why}, {} apart", unit.text(pair.separation))
            } else {
                why.to_owned()
            }
        }
    }
}

/// An estimated volume in cubic millimetres, with three digits that count.
fn about(volume: f64, unit: LengthUnit) -> String {
    let volume = unit.from_mm(unit.from_mm(unit.from_mm(volume)));
    let decimals = (2.0 - volume.max(1e-12).log10().floor()).clamp(0.0, 12.0) as usize;
    format!(", about {volume:.decimals$} {}³", unit.symbol())
}

fn touching(pair: &PairResult, unit: LengthUnit) -> String {
    let area = pair.area();
    if area > 0.0 {
        return format!("faces, {}", Unit::SquareMillimetre.text(area, unit));
    }
    let lines = pair.contacts.iter().map(|c| match c.shape {
        ContactShape::Line { length, .. } => length,
        ContactShape::Face { .. } | ContactShape::Point { .. } => 0.0,
    });
    let long: f64 = lines.sum();
    if long > 0.0 {
        return format!("along {}", unit.text(long));
    }
    match pair.contacts.len() {
        0 | 1 => "at a point".to_owned(),
        count => format!("at {count} points"),
    }
}

/// Which pairs are listed.
#[derive(Debug, Clone, PartialEq)]
pub struct ContactFilter {
    /// The classes listed. Pairs that are apart are not, by default.
    pub classes: Vec<Class>,
    /// Only pairs with this body.
    pub body: Option<BodyId>,
    /// Pairs that have a small gap or are apart, by more than this, are left out, millimetres. Those
    /// that touch, overlap or are unresolved stay.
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
        let is_near = match pair.class {
            Class::Separated | Class::WithinTolerance => pair.separation <= self.largest_gap,
            Class::Overlapping => thickness >= self.least_overlap,
            Class::Touching | Class::Unresolved => true,
        };
        is_near
            && self.classes.contains(&pair.class)
            && self.body.is_none_or(|b| pair.bodies.contains(&b))
    }

    /// The pairs listed, in the order of [`ContactPanel`]: overlaps from the thickest, unresolved
    /// ones, contacts from the largest, then gaps from the smallest.
    pub fn list<'a>(&self, report: &'a Report) -> Vec<&'a PairResult> {
        let places = self.places(&report.pairs).into_iter();
        let pairs = places.filter_map(|i| report.pairs.get(i));
        pairs.map(Arc::as_ref).collect()
    }

    /// The places of the pairs listed in `pairs`, in the order of [`Self::list`].
    fn places(&self, pairs: &[Arc<PairResult>]) -> Vec<usize> {
        let listed = pairs.iter().enumerate().filter(|(_, p)| self.has(p));
        let mut order: Vec<(Rank, usize)> = listed.map(|(i, p)| (Rank::of(p), i)).collect();
        order.sort_by(|(a, _), (b, _)| a.order(b));
        order.into_iter().map(|(_, i)| i).collect()
    }
}

/// What a pair is listed by, worked out once for each.
struct Rank {
    class: usize,
    thickness: f64,
    area: f64,
    separation: f64,
    bodies: [BodyId; 2],
}

impl Rank {
    fn of(pair: &PairResult) -> Self {
        let class = CLASSES.iter().position(|c| *c == pair.class);
        Self {
            class: class.unwrap_or(CLASSES.len()),
            thickness: pair.overlap.as_ref().map_or(0.0, |o| o.thickness),
            area: pair.area(),
            separation: pair.separation,
            bodies: pair.bodies,
        }
    }

    fn order(&self, other: &Self) -> Ordering {
        (self.class.cmp(&other.class))
            .then_with(|| other.thickness.total_cmp(&self.thickness))
            .then_with(|| other.area.total_cmp(&self.area))
            .then_with(|| self.separation.total_cmp(&other.separation))
            .then_with(|| self.bodies.cmp(&other.bodies))
    }
}

/// What was done in the panel this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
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
    /// What lengths, areas and volumes are written in.
    pub unit: LengthUnit,
    /// The pair whose row was last brought into view.
    scrolled: Option<[BodyId; 2]>,
    listed: Listed,
}

/// The list as it was made last.
#[derive(Debug, Clone, Default)]
struct Listed {
    filter: Option<ContactFilter>,
    /// The results it was made of. Reports share those that stay.
    pairs: Vec<Arc<PairResult>>,
    /// The places of the pairs listed, in their order.
    order: Arc<[usize]>,
    /// How many pairs have each of [`CLASSES`], without those that are apart by their boxes.
    counts: [usize; CLASSES.len()],
}

impl Listed {
    /// Makes the list again when the filter or a result is another one.
    fn update(&mut self, filter: &ContactFilter, report: &Report) {
        let same = self.pairs.len() == report.pairs.len()
            && (self.pairs.iter().zip(&report.pairs)).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            self.pairs.clone_from(&report.pairs);
            let count = |class| report.pairs.iter().filter(|p| p.class == class).count();
            self.counts = CLASSES.map(count);
        }
        if !same || self.filter.as_ref() != Some(filter) {
            self.order = filter.places(&report.pairs).into();
            self.filter = Some(filter.clone());
        }
    }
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
        self.listed.update(&self.filter, report);
        self.filters(ui, report, &name);
        ui.separator();
        self.listed.update(&self.filter, report);
        if self.listed.order.is_empty() {
            let text = if !report.pairs.is_empty() {
                "No pair passes the filter."
            } else if report.is_finished() {
                "No bodies come near each other."
            } else {
                "Nothing is checked yet."
            };
            ui.weak(text);
        }
        self.rows(ui, report, &name, &mut events);
        ui.separator();
        if let Some(pair) = self.result(report) {
            details(ui, report, pair, self.unit, &name);
            ui.horizontal(|ui| {
                if ui.button("Focus").clicked() {
                    events.focus = Some(pair.bodies);
                }
                if ui.button("Clear").clicked() {
                    self.selected = None;
                }
            });
        } else if let Some(pair) = self.selected {
            ui.weak(without_result(report, pair, &name));
        } else {
            self.scrolled = None;
            ui.weak("Pick a pair to see it in the scene.");
        }
        notes(ui, report, &name);
        events.changed = self.selected != before;
        events
    }

    /// The rows of the list. Only those in view are laid out.
    fn rows(
        &mut self,
        ui: &mut Ui,
        report: &Report,
        name: &impl Fn(BodyId) -> String,
        events: &mut ContactEvents,
    ) {
        // Room for the details below, whichever pair is picked.
        let height = (ui.available_height() - 190.0).max(120.0);
        let font = TextStyle::Button.resolve(ui.style());
        let lines = 2.0 * ui.ctx().fonts_mut(|f| f.row_height(&font));
        let row_height = lines + 2.0 * ui.spacing().button_padding.y;
        let step = row_height + ui.spacing().item_spacing.y;
        let order = Arc::clone(&self.listed.order);
        let pair_at = |row: usize| report.pairs.get(*order.get(row)?).map(Arc::as_ref);
        let area = ScrollArea::vertical().max_height(height);
        let area = area.auto_shrink([false, true]);
        area.show_rows(ui, row_height, order.len(), |ui, rows: Range<usize>| {
            if self.selected != self.scrolled {
                self.scrolled = self.selected;
                let picked = (0..order.len())
                    .find(|row| pair_at(*row).map(|p| p.bodies) == self.selected)
                    .filter(|_| self.selected.is_some());
                if let Some(row) = picked {
                    let top = ui.max_rect().top() + (row as f32 - rows.start as f32) * step;
                    let place = egui::pos2(ui.max_rect().left(), top);
                    ui.scroll_to_rect(Rect::from_min_size(place, vec2(1.0, row_height)), None);
                }
            }
            for pair in rows.filter_map(pair_at) {
                let [a, b] = pair.bodies;
                let title = one_line(ui, format!("{} / {}", name(a), name(b)));
                let class = class_name(pair.class);
                let result = one_line(ui, format!("{class}: {}", describe(pair, self.unit)));
                let is_picked = self.selected == Some(pair.bodies);
                let row = ui.selectable_label(is_picked, format!("{title}\n{result}"));
                if row.clicked() {
                    self.selected = Some(pair.bodies);
                    // It is in view.
                    self.scrolled = self.selected;
                }
                if row.double_clicked() {
                    events.focus = Some(pair.bodies);
                }
            }
        });
    }

    fn filters(&mut self, ui: &mut Ui, report: &Report, name: &impl Fn(BodyId) -> String) {
        ui.horizontal_wrapped(|ui| {
            for (class, count) in CLASSES.into_iter().zip(self.listed.counts) {
                let count = match class {
                    Class::Separated => count + report.separated_by_box,
                    Class::WithinTolerance
                    | Class::Touching
                    | Class::Overlapping
                    | Class::Unresolved => count,
                };
                let is_on = self.filter.classes.contains(&class);
                let text = format!("{} {}", class_name(class), count);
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
            // Both in the unit that is written, with a step of about 0.001 and 0.01 mm.
            let unit = self.unit;
            let field = |ui: &mut Ui, name: &str, mm: f64, most: f64, step: f64| {
                let label = ui.label(name);
                let mut value = unit.from_mm(mm);
                let field = DragValue::new(&mut value)
                    .range(0.0..=unit.from_mm(most))
                    .speed(unit.from_mm(step))
                    .suffix(format!(" {}", unit.symbol()));
                let changed = ui.add(field).labelled_by(label.id).changed();
                ui.end_row();
                changed.then(|| unit.to_mm(value))
            };
            // An endless one is shown as the gap of the report, which no small gap exceeds.
            let most = report.settings.gap;
            let shown = self.filter.largest_gap.min(most);
            if let Some(gap) = field(ui, "Largest gap", shown, most, 1e-3) {
                // The last digit can get lost on the way through another unit.
                let is_all = gap >= most * (1.0 - 1e-9);
                self.filter.largest_gap = if is_all { f64::INFINITY } else { gap };
            }
            let least = self.filter.least_overlap;
            if let Some(thickness) = field(ui, "Least overlap", least, 1e3, 0.01) {
                self.filter.least_overlap = thickness;
            }
        });
    }
}

/// A text without the end that has no room beside the edge of the list.
fn one_line(ui: &Ui, text: String) -> String {
    let width = ui.available_width() - 2.0 * ui.spacing().button_padding.x;
    let font = TextStyle::Button.resolve(ui.style());
    let mut job = LayoutJob::simple_singleline(text, font, ui.visuals().text_color());
    job.wrap = TextWrapping::truncate_at_width(width);
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    galley.rows.first().map_or(String::new(), |row| row.text())
}

/// Why there is no result for a pair.
fn without_result(
    report: &Report,
    [a, b]: [BodyId; 2],
    name: &impl Fn(BodyId) -> String,
) -> String {
    if report.pending.contains(&[a.min(b), a.max(b)]) {
        return "This pair is not checked yet.".to_owned();
    }
    for id in [a, b] {
        match report.bodies.iter().find(|c| c.body == id) {
            None => return format!("{} is not in the assembly.", name(id)),
            Some(body) => {
                if let Some(text) = unchecked(body, name) {
                    return text;
                }
            }
        }
    }
    if report.is_left_out(a, b) {
        return "This pair is left out of the check.".to_owned();
    }
    "The picked bodies are not near each other.".to_owned()
}

/// What is said of a body that was not checked.
fn unchecked(body: &Coverage, name: &impl Fn(BodyId) -> String) -> Option<String> {
    let reason = body.geometry.as_ref().err()?;
    Some(format!("{} was not checked: {reason}", name(body.body)))
}

fn details(
    ui: &mut Ui,
    report: &Report,
    pair: &PairResult,
    unit: LengthUnit,
    name: &impl Fn(BodyId) -> String,
) {
    let [a, b] = pair.bodies;
    ui.label(RichText::new(format!("{} / {}", name(a), name(b))).strong());
    ui.label(format!(
        "{}: {}",
        class_name(pair.class),
        describe(pair, unit)
    ));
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
    let edges = |body: &Coverage| match body.geometry {
        Ok(Validity::Open { edges }) => Some(edges),
        Ok(Validity::Closed | Validity::Rewound) | Err(_) => None,
    };
    let missing = report.bodies.iter().filter(|b| b.geometry.is_err());
    let open = report.bodies.iter().filter(|b| edges(b).is_some());
    let counts = [
        (missing.clone().count(), "without geometry"),
        (open.clone().count(), "not closed"),
    ];
    let parts = counts.iter().filter(|(n, _)| *n > 0);
    let parts: Vec<String> = parts.map(|(n, what)| format!("{n} {what}")).collect();
    if parts.is_empty() {
        return;
    }
    let bodies: Vec<&Coverage> = missing.chain(open).collect();
    let header = egui::CollapsingHeader::new(format!("Bodies: {}", parts.join(", ")));
    let header = header.id_salt("contact bodies");
    header.default_open(bodies.len() <= FEW).show(ui, |ui| {
        let height = ui.text_style_height(&TextStyle::Body);
        let area = ScrollArea::vertical().id_salt("contact bodies");
        let area = area.max_height(ui.available_height().max(3.0 * height));
        area.show_rows(ui, height, bodies.len(), |ui, rows| {
            for body in bodies.get(rows).unwrap_or_default() {
                let text = unchecked(body, name).unwrap_or_else(|| {
                    let edges = edges(body).unwrap_or_default();
                    format!("{} is not closed ({edges} open edges)", name(body.body))
                });
                ui.add(egui::Label::new(RichText::new(text).weak()).truncate());
            }
        });
    });
}
