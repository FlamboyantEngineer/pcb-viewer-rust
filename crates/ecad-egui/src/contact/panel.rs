//! The list of pairs with its filters.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use ecad_scene::contact::ContactFilter;
use egui::text::{LayoutJob, TextWrapping};
use egui::{ComboBox, Context, DragValue, Grid, Rect, RichText, ScrollArea, TextStyle, Ui, vec2};
use pcb_scene3d::contact::{BodyId, Class, ContactShape, Coverage, PairResult, Report, Validity};

use crate::assembly::LengthUnit;
use crate::words::{ContactWord as Word, say};

/// Bodies that the report does not cover up to which their names are shown at once.
const FEW: usize = 3;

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
    /// Those listed, in their order.
    order: Arc<[Arc<PairResult>]>,
    /// How many pairs have each of [`Class::WORST_FIRST`], without those that are apart by their boxes.
    counts: [usize; Class::WORST_FIRST.len()],
}

impl Listed {
    /// Makes the list again when the filter or a result is another one.
    fn update(&mut self, filter: &ContactFilter, report: &Report) {
        let same = self.pairs.len() == report.pairs.len()
            && (self.pairs.iter().zip(&report.pairs)).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            self.pairs.clone_from(&report.pairs);
            let count = |class| report.pairs.iter().filter(|p| p.class == class).count();
            self.counts = Class::WORST_FIRST.map(count);
        }
        if !same || self.filter.as_ref() != Some(filter) {
            self.order = filter.list(report).into_iter().cloned().collect();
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
            let why = if !report.pairs.is_empty() {
                Word::NonePasses
            } else if report.is_finished() {
                Word::NoneNear
            } else {
                Word::NotStarted
            };
            ui.weak(say(ui.ctx(), why));
        } else {
            // egui panics at a press on the bar of an area that has lost all its rows.
            self.rows(ui, &name, &mut events);
        }
        ui.separator();
        if let Some(pair) = self.result(report) {
            details(ui, report, pair, self.unit, &name);
            ui.horizontal(|ui| {
                if ui.button(say(ui.ctx(), Word::Focus)).clicked() {
                    events.focus = Some(pair.bodies);
                }
                if ui.button(say(ui.ctx(), Word::Clear)).clicked() {
                    self.selected = None;
                }
            });
        } else if let Some(pair) = self.selected {
            ui.weak(without_result(ui.ctx(), report, pair, &name));
        } else {
            self.scrolled = None;
            ui.weak(say(ui.ctx(), Word::PickOne));
        }
        notes(ui, report, &name);
        events.changed = self.selected != before;
        events
    }

    /// The rows of the list. Only those in view are laid out.
    fn rows(&mut self, ui: &mut Ui, name: &impl Fn(BodyId) -> String, events: &mut ContactEvents) {
        // Room for the details below, whichever pair is picked.
        let height = (ui.available_height() - 190.0).max(120.0);
        let font = TextStyle::Button.resolve(ui.style());
        let lines = 2.0 * ui.ctx().fonts_mut(|f| f.row_height(&font));
        let row_height = lines + 2.0 * ui.spacing().button_padding.y;
        let step = row_height + ui.spacing().item_spacing.y;
        let order = Arc::clone(&self.listed.order);
        let pair_at = |row: usize| order.get(row).map(Arc::as_ref);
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
                let result = one_line(ui, result(ui.ctx(), pair, self.unit));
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
            for (class, count) in Class::WORST_FIRST.into_iter().zip(self.listed.counts) {
                let count = match class {
                    Class::Separated => count + report.separated_by_box,
                    Class::WithinTolerance
                    | Class::Touching
                    | Class::Overlapping
                    | Class::Unresolved => count,
                };
                let is_on = self.filter.classes.contains(&class);
                let text = format!("{} {count}", say(ui.ctx(), Word::Class(class)));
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
            ui.label(say(ui.ctx(), Word::Body));
            let any = say(ui.ctx(), Word::AnyBody).into_owned();
            let shown = self.filter.body.map_or_else(|| any.clone(), name);
            ComboBox::from_id_salt("contact body")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.body, None, any);
                    for body in &report.bodies {
                        let own = Some(body.body);
                        ui.selectable_value(&mut self.filter.body, own, name(body.body));
                    }
                });
            ui.end_row();
            // Both in the unit that is written, with a step of about 0.001 and 0.01 mm.
            let unit = self.unit;
            let field = |ui: &mut Ui, name: Word<'_>, mm: f64, most: f64, step: f64| {
                let label = ui.label(say(ui.ctx(), name));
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
            if let Some(gap) = field(ui, Word::LargestGap, shown, most, 1e-3) {
                // The last digit can get lost on the way through another unit.
                let is_all = gap >= most * (1.0 - 1e-9);
                self.filter.largest_gap = if is_all { f64::INFINITY } else { gap };
            }
            let least = self.filter.least_overlap;
            if let Some(thickness) = field(ui, Word::LeastOverlap, least, 1e3, 0.01) {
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

/// What a pair is, and what was found out about it.
fn result(ctx: &Context, pair: &PairResult, unit: LengthUnit) -> String {
    let class = say(ctx, Word::Class(pair.class));
    format!("{class}: {}", say(ctx, Word::Result(pair, unit)))
}

/// Why there is no result for a pair.
fn without_result(
    ctx: &Context,
    report: &Report,
    [a, b]: [BodyId; 2],
    name: &impl Fn(BodyId) -> String,
) -> Cow<'static, str> {
    if report.pending.contains(&[a.min(b), a.max(b)]) {
        return say(ctx, Word::NotYet);
    }
    for id in [a, b] {
        match report.bodies.iter().find(|c| c.body == id) {
            None => return say(ctx, Word::NotInAssembly(&name(id))),
            Some(body) => {
                if let Some(text) = unchecked(ctx, body, name) {
                    return text;
                }
            }
        }
    }
    if report.is_left_out(a, b) {
        return say(ctx, Word::LeftOut);
    }
    say(ctx, Word::NotNear)
}

/// What is said of a body that was not checked.
fn unchecked(
    ctx: &Context,
    body: &Coverage,
    name: &impl Fn(BodyId) -> String,
) -> Option<Cow<'static, str>> {
    let reason = body.geometry.as_ref().err()?;
    Some(say(ctx, Word::Unchecked(&name(body.body), reason)))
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
    ui.label(result(ui.ctx(), pair, unit));
    let count =
        |is: fn(&ContactShape) -> bool| pair.contacts.iter().filter(|c| is(&c.shape)).count();
    let areas = count(|s| matches!(s, ContactShape::Face { .. }));
    let lines = count(|s| matches!(s, ContactShape::Line { .. }));
    let points = count(|s| matches!(s, ContactShape::Point { .. }));
    let counts = [
        (areas, Word::Areas(areas)),
        (lines, Word::Lines(lines)),
        (points, Word::Points(points)),
    ];
    let parts = counted(ui.ctx(), counts);
    if !parts.is_empty() {
        ui.label(parts.join(", "));
    }
    if pair.class != Class::Unresolved && !pair.is_certain(&report.settings) {
        ui.label(say(ui.ctx(), Word::Approximated));
    }
}

/// The words whose number is not 0.
fn counted<const N: usize>(
    ctx: &Context,
    counts: [(usize, Word<'_>); N],
) -> Vec<Cow<'static, str>> {
    let some = counts.into_iter().filter(|(n, _)| *n > 0);
    some.map(|(_, word)| say(ctx, word)).collect()
}

/// What the report does not cover.
fn notes(ui: &mut Ui, report: &Report, name: &impl Fn(BodyId) -> String) {
    if !report.is_finished() {
        ui.weak(say(ui.ctx(), Word::Pending(report.pending.len())));
    }
    let edges = |body: &Coverage| match body.geometry {
        Ok(Validity::Open { edges }) => Some(edges),
        Ok(Validity::Closed | Validity::Rewound) | Err(_) => None,
    };
    let missing = report.bodies.iter().filter(|b| b.geometry.is_err());
    let open = report.bodies.iter().filter(|b| edges(b).is_some());
    let (without, not_closed) = (missing.clone().count(), open.clone().count());
    let counts = [
        (without, Word::WithoutGeometry(without)),
        (not_closed, Word::NotClosed(not_closed)),
    ];
    let parts = counted(ui.ctx(), counts);
    if parts.is_empty() {
        return;
    }
    let bodies: Vec<&Coverage> = missing.chain(open).collect();
    let header = egui::CollapsingHeader::new(format!(
        "{}: {}",
        say(ui.ctx(), Word::Bodies),
        parts.join(", ")
    ));
    let header = header.id_salt("contact bodies");
    header.default_open(bodies.len() <= FEW).show(ui, |ui| {
        let height = ui.text_style_height(&TextStyle::Body);
        let area = ScrollArea::vertical().id_salt("contact bodies");
        let area = area.max_height(ui.available_height().max(3.0 * height));
        area.show_rows(ui, height, bodies.len(), |ui, rows| {
            for body in bodies.get(rows).unwrap_or_default() {
                let text = unchecked(ui.ctx(), body, name).unwrap_or_else(|| {
                    let edges = edges(body).unwrap_or_default();
                    say(ui.ctx(), Word::OpenEdges(&name(body.body), edges))
                });
                ui.add(egui::Label::new(RichText::new(text).weak()).truncate());
            }
        });
    });
}
