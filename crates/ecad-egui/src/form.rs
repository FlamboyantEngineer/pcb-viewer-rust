//! The parameters of a generator as a form, and the figures of what it made.

use ecad_generate::{Figure, Kind, Parameter, Value, Values};
use egui::{Align, Label, Layout, RichText, Ui};
use rusty_components::{
    Button, Decimal, Density, Glyph, Input, LabelLayout, NumberField, PropertyCard, PropertyRow,
    PropertySection, Select, Size, Switch,
};

use crate::words::{FormWord as Word, say};

/// Lists `figures`, each with its unit. A note is in the tooltip.
pub fn figure_list(ui: &mut Ui, figures: &[Figure]) {
    ui.scope(|ui| {
        // Lines of text need less room than controls.
        ui.spacing_mut().interact_size.y = 18.0;
        for figure in figures {
            let line = ui.horizontal(|ui| {
                let text = format!("{} {}", shown(figure.value), figure.unit);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(text.trim_end());
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let color = ui.visuals().weak_text_color();
                        ui.add(Label::new(RichText::new(&figure.label).color(color)).truncate());
                    });
                });
            });
            if !figure.note.is_empty() {
                line.response.on_hover_text(&figure.note);
            }
        }
    });
}

/// Four digits are more than an estimate has.
fn shown(value: f64) -> String {
    let whole = value.abs().max(f64::MIN_POSITIVE).log10().floor() as i32 + 1;
    let decimals = usize::try_from(4 - whole).unwrap_or(0).min(6);
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// The fields of `parameters`, with a section for each group and those that few need in a closed card. A field that
/// does not matter with the other values is left out. `values` gets only what differs from the defaults. A text
/// counts with Enter or when the user leaves its field.
///
/// The values can be ones that make no part: pass them to [`ecad_generate::run`], show its reasons with
/// [`ecad_generate::labels`], and keep the last part on screen.
///
/// ```
/// use ecad_generate::{Parameter, Values};
///
/// let parameters = [Parameter::number("width", "Width", 0.2, "mm").range(0.05, 10.0)];
/// let mut values = Values::default();
/// # let ctx = egui::Context::default();
/// # let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
/// if ecad_egui::form::parameter_form(ui, &parameters, &mut values) {
///     // Make the part again.
/// }
/// # });
/// # output.textures_delta.clear();
/// ```
///
/// Returns whether a value changed.
pub fn parameter_form(ui: &mut Ui, parameters: &[Parameter], values: &mut Values) -> bool {
    let before = values.clone();
    let mut groups: Vec<&str> = Vec::new();
    for parameter in parameters {
        if !groups.contains(&parameter.group) {
            groups.push(parameter.group);
        }
    }
    for group in groups {
        let mine = parameters.iter().filter(|p| p.group == group);
        let mine: Vec<_> = mine.filter(|p| p.matters(parameters, values)).collect();
        if mine.is_empty() {
            continue;
        }
        let title = if group.is_empty() {
            say(ui.ctx(), Word::Values)
        } else {
            group.into()
        };
        PropertySection::new(title).show(ui, |ui| {
            let (more, main): (Vec<_>, Vec<_>) = mine.into_iter().partition(|p| p.advanced);
            for parameter in main {
                field(ui, parameter, values, "");
            }
            if !more.is_empty() {
                PropertyCard::new(say(ui.ctx(), Word::More)).show(ui, |ui| {
                    for parameter in more {
                        field(ui, parameter, values, "");
                    }
                });
            }
        });
    }
    *values != before
}

/// The field of one parameter. `row` tells fields of the same label in the rows of a list apart.
fn field(ui: &mut Ui, of: &Parameter, values: &mut Values, row: &str) {
    if let Kind::List {
        row,
        columns,
        min,
        max,
    } = &of.kind
    {
        let mut rows = match values.get(of.id).unwrap_or(&of.default) {
            Value::List(rows) => rows.clone(),
            _ => Vec::new(),
        };
        let before = rows.clone();
        list(
            ui,
            [of.label, of.group],
            row,
            columns,
            [*min, *max],
            &mut rows,
        );
        if rows != before {
            set(values, of, Value::List(rows));
        }
        return;
    }
    let old = values.get(of.id).unwrap_or(&of.default).clone();
    let mut now = old.clone();
    let label = if row.is_empty() {
        of.label.to_owned()
    } else {
        format!("{}, {row}", of.label)
    };
    if let (Kind::Flag, Value::Flag(flag)) = (&of.kind, &mut now) {
        let switch = Switch::new(flag, of.label).size(Size::Sm);
        let switch = ui.push_id(&label, |ui| ui.add(switch)).inner;
        if !of.help.is_empty() {
            switch.on_hover_text(of.help);
        }
        if now != old {
            set(values, of, now);
        }
        return;
    }
    let mut line = PropertyRow::new(of.label)
        // The rows of a list start different from each other.
        .overridden(row.is_empty() && old != of.default)
        .resettable(true);
    if let Kind::Number { unit, .. } = &of.kind
        && !unit.is_empty()
    {
        line = line.unit(*unit);
    }
    let shown = line.show(ui, |ui| control(ui, of, &label, &mut now));
    if !of.help.is_empty() {
        shown.response.on_hover_text(of.help);
    }
    if shown.reset {
        now = of.default.clone();
    }
    if now != old {
        set(values, of, now);
    }
}

/// A value that is the default is left out, so that the proposal has only what was chosen.
fn set(values: &mut Values, of: &Parameter, value: Value) {
    if value == of.default {
        values.remove(of.id);
    } else {
        values.set(of.id, value);
    }
}

fn control(ui: &mut Ui, of: &Parameter, label: &str, value: &mut Value) {
    let limits = match &of.kind {
        Kind::Number { min, max, .. } => [*min, *max],
        Kind::Count { min, max } => [Some(f64::from(*min)), Some(f64::from(*max))],
        _ => [None; 2],
    };
    match (&of.kind, value) {
        (Kind::Number { .. } | Kind::Count { .. }, Value::Number(number)) => {
            let mut typed = decimal(*number);
            let before = typed;
            let mut field = NumberField::new(label, &mut typed)
                .label_layout(LabelLayout::ControlOnly)
                .density(Density::Compact)
                .size(Size::Sm)
                .width(ui.available_width());
            if let Some(min) = limits[0].and_then(decimal) {
                field = field.min(min);
            }
            if let Some(max) = limits[1].and_then(decimal) {
                field = field.max(max);
            }
            if matches!(of.kind, Kind::Count { .. }) {
                field = field.scale(0).show_stepper(true);
            }
            field.show(ui);
            if typed != before
                && let Some(typed) = typed.and_then(|t| t.to_string().parse().ok())
            {
                *number = typed;
            }
        }
        (Kind::Choice { options }, Value::Text(chosen)) => {
            let options: Vec<_> = (options.iter())
                .map(|o| (o.id.to_owned(), o.label.to_owned()))
                .collect();
            let width = ui.available_width();
            let select = Select::new(chosen, options).label(label);
            ui.push_id(label, |ui| ui.add(select.size(Size::Sm).width(width)));
        }
        (_, Value::Text(text)) => text_input(ui, label, text),
        _ => {}
    }
}

fn decimal(value: f64) -> Option<Decimal> {
    value.to_string().parse().ok()
}

/// A field whose text counts with Enter or when the user leaves it, since half a name fits no winding.
fn text_input(ui: &mut Ui, label: &str, value: &mut String) {
    let id = ui.make_persistent_id(("pattern-text", label));
    let typed: Option<String> = ui.data(|d| d.get_temp(id));
    let mut text = typed.clone().unwrap_or_else(|| value.clone());
    let field = Input::new(&mut text)
        .label(label)
        .size(Size::Sm)
        .id_salt(("pattern-field", label))
        .width(ui.available_width());
    let is_entered = ui.input(|i| i.key_pressed(egui::Key::Enter));
    if ui.add(field).has_focus() && !is_entered {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else if typed.is_some() {
        ui.data_mut(|d| d.remove_temp::<String>(id));
        text.trim().clone_into(value);
    }
}

/// What the user did to a list.
enum Change {
    Add,
    Remove(usize),
    Up(usize),
}

/// A card for each row, and a button for one more.
fn list(
    ui: &mut Ui,
    [label, group]: [&str; 2],
    row: &str,
    columns: &[Parameter],
    [min, max]: [usize; 2],
    rows: &mut Vec<Values>,
) {
    let mut change = None;
    let count = rows.len();
    if label != group {
        ui.weak(label);
    }
    let ctx = ui.ctx().clone();
    for (i, values) in rows.iter_mut().enumerate() {
        let name = format!("{row} {}", i + 1);
        let title = capital(&name);
        let card = PropertyCard::new(&title)
            .summary(summary(&ctx, columns, values))
            .actions(|ui| {
                let up = Button::icon(Glyph::ArrowUp, say(&ctx, Word::MoveUp(&name)));
                if ui.add(up.size(Size::Xs).enabled(i > 0)).clicked() {
                    change = Some(Change::Up(i));
                }
                let remove = Button::icon(Glyph::Trash, say(&ctx, Word::Remove(&name)));
                if ui.add(remove.size(Size::Xs).enabled(count > min)).clicked() {
                    change = Some(Change::Remove(i));
                }
            });
        card.show(ui, |ui| {
            for column in columns {
                if column.matters(columns, values) {
                    field(ui, column, values, &name);
                }
            }
        });
    }
    ui.add_space(4.0);
    let add = Button::new(say(&ctx, Word::Add(row))).size(Size::Sm);
    if ui.add(add.enabled(count < max)).clicked() {
        change = Some(Change::Add);
    }
    match change {
        // One like the last is nearer to what is wanted than an empty one.
        Some(Change::Add) => rows.push(rows.last().cloned().unwrap_or_default()),
        Some(Change::Remove(i)) => {
            rows.remove(i);
        }
        Some(Change::Up(i)) => rows.swap(i - 1, i),
        None => {}
    }
}

fn capital(text: &str) -> String {
    let mut rest = text.chars();
    let first = rest.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + rest.as_str()
}

/// The first values of a row, for its closed card.
fn summary(ctx: &egui::Context, columns: &[Parameter], values: &Values) -> String {
    let parts = columns.iter().take(2).filter_map(|column| {
        let value = values.get(column.id).unwrap_or(&column.default);
        match value {
            Value::Text(text) if text.is_empty() => {
                Some(say(ctx, Word::Without(column.label)).into_owned())
            }
            Value::Text(text) => Some(match &column.kind {
                Kind::Choice { options } => {
                    let chosen = options.iter().find(|o| o.id == text);
                    chosen.map_or(text.clone(), |o| o.label.to_lowercase())
                }
                _ => text.clone(),
            }),
            Value::Number(number) => Some(format!("{} {number}", column.label.to_lowercase())),
            _ => None,
        }
    });
    parts.collect::<Vec<_>>().join(", ")
}
