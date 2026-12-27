//! The list of materials and interfaces beside a view.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{
    Button, Color32, Context, Label, Rect, Response, RichText, ScrollArea, Sense, TextStyle, Ui,
    Vec2, vec2,
};

use super::{
    Channel, Checked, CheckedRegion, Coloring, Group, Interface, Link, Mark, MaterialEvent,
    MaterialMap, Others, Problem, RegionState, Sign, colors, interface_of, paint_sign,
};
use crate::scene3d::{Scene3dView, SceneWord};
use crate::words::{MaterialWord as Word, ViewWord, say};

/// Rows of a group that are in view at once. It has a list that scrolls when it has more.
const ROWS: f32 = 12.0;
/// Interfaces that are in view at once, each on three lines.
const INTERFACES: f32 = 5.0;
const SWATCH: Vec2 = vec2(24.0, 14.0);
/// Problems listed at most. The rest is counted.
const PROBLEMS: usize = 100;

/// The word for a state after a name. Nothing for a region with a confirmed material.
fn state_after(ctx: &Context, state: RegionState) -> String {
    match state {
        RegionState::Assigned => String::new(),
        _ => format!(", {}", say(ctx, Word::State(state))),
    }
}

/// The name of a group.
fn title(ctx: &Context, group: &Group, map: &MaterialMap) -> String {
    let word = match group {
        Group::Material(id) => {
            let material = map.materials.iter().find(|m| m.id == *id);
            return material.map_or(id, |m| &m.name).as_ref().to_owned();
        }
        Group::Missing => Word::Missing,
        Group::Conflicting => Word::Conflicting,
        Group::Stale => Word::Stale,
    };
    say(ctx, word).into_owned()
}

fn counted(ctx: &Context, regions: &[usize], checked: &Checked) -> String {
    let regions_of = regions.iter().filter_map(|at| checked.regions().get(*at));
    let estimated = regions_of.filter(|r| r.state == RegionState::Estimated);
    match estimated.count() {
        0 => regions.len().to_string(),
        n => format!("{}, {}", regions.len(), say(ctx, Word::Estimated(n))),
    }
}

/// Where an assignment comes from, and why it does not hold.
fn details(ctx: &Context, region: &CheckedRegion, checked: &Checked, map: &MaterialMap) -> String {
    let mut lines = vec![region.region.id.to_string()];
    for assignment in region
        .assignments
        .iter()
        .filter_map(|i| map.assignments.get(*i))
    {
        let material = map.materials.iter().find(|m| m.id == assignment.material);
        let name = material.map_or(&assignment.material, |m| &m.name);
        lines.push(match &assignment.provenance {
            Some(from) => format!("{name} ({from})"),
            None => name.as_ref().to_owned(),
        });
    }
    for problem in checked.problems() {
        if let Problem::AssignmentStale(i)
        | Problem::MaterialChanged(i)
        | Problem::MaterialUnknown(i) = problem
            && region.assignments.contains(i)
        {
            lines.push(say(ctx, Word::Problem(problem)).into_owned());
        }
    }
    lines.join("\n")
}

/// A problem behind the name of what has it, where its own text has only a number.
fn explained(ctx: &Context, problem: &Problem, checked: &Checked, map: &MaterialMap) -> String {
    let name = match problem {
        Problem::AssignmentNotFound(i)
        | Problem::AssignmentStale(i)
        | Problem::MaterialChanged(i)
        | Problem::MaterialUnknown(i) => map.assignments.get(*i).map(|a| {
            let region = checked.region(a.region);
            region.map_or_else(|| a.region.to_string(), |r| r.region.name.to_string())
        }),
        Problem::SideNotFound(id, _) | Problem::SideStale(id, _) | Problem::PatchStale(id) => {
            interface_of(map, *id).map(|(_, i)| i.name.to_string())
        }
        // The others name their regions.
        _ => None,
    };
    let text = say(ctx, Word::Problem(problem));
    name.map_or_else(|| text.to_string(), |name| format!("{name}: {text}"))
}

/// The sign of a region in a list of the host: a swatch with the colour of its material, or with the pattern that
/// marks in the view that it has none, that it is estimated, in dispute or out of date.
pub fn material_sign(ui: &mut Ui, state: RegionState, material: Option<Color32>) -> Response {
    let place = ui.allocate_exact_size(SWATCH, Sense::hover());
    paint_sign(ui.painter(), place.0, Sign::of(state), material);
    place.1
}

fn swatch(ui: &mut Ui) -> Rect {
    ui.allocate_exact_size(SWATCH, Sense::hover()).0
}

/// Lists the materials that the scene of `view` has with the number of solids and faces of each, and
/// those that have none, whose assignment is out of date or that conflict, each with the sign that
/// marks it in the view. The boxes isolate groups; a click on a solid selects it, with Shift, Ctrl
/// or Cmd beside others. Below come the interfaces and what of the map does not fit the scene.
///
/// The view is changed at once; what comes back says what was. Without a map there is nothing to
/// show.
pub fn material_legend(ui: &mut Ui, view: &mut Scene3dView) -> Option<MaterialEvent> {
    let map = Arc::clone(view.materials()?);
    let checked = view.checked_materials()?;
    let mut event = look(ui, view);
    ui.separator();
    let shown = Shown {
        colors: colors(&map.materials, view.material_view.coloring),
        map: &map,
        checked: &checked,
    };
    for (group, regions) in checked.groups() {
        event = shown.group_row(ui, view, group, regions).or(event);
    }
    if !view.material_view.isolated.is_empty() {
        event = others(ui, view).or(event);
    }
    if !map.interfaces.is_empty() {
        ui.separator();
        event = interfaces(ui, view, &map, &checked).or(event);
    }
    let problems = checked.problems();
    if !problems.is_empty() {
        ui.separator();
        let heading = say(ui.ctx(), Word::DoesNotFit(problems.len()));
        ui.label(RichText::new(heading).strong());
        for problem in problems.iter().take(PROBLEMS) {
            ui.label(explained(ui.ctx(), problem, &checked, &map));
        }
        if let Some(more) = problems.len().checked_sub(PROBLEMS).filter(|n| *n > 0) {
            ui.weak(say(ui.ctx(), Word::More(more)));
        }
    }
    event
}

fn look(ui: &mut Ui, view: &mut Scene3dView) -> Option<MaterialEvent> {
    let now = &mut view.material_view;
    let name = say(ui.ctx(), Word::ColorByMaterial);
    let mut changed = ui.checkbox(&mut now.active, name).changed();
    let mut given = now.coloring == Coloring::Given;
    let own = ui.checkbox(&mut given, say(ui.ctx(), Word::OwnColors));
    if own.changed() {
        now.coloring = if given {
            Coloring::Given
        } else {
            Coloring::Distinct
        };
        changed = true;
    }
    changed.then_some(MaterialEvent::Look)
}

/// What the rows of the groups are made of.
struct Shown<'a> {
    map: &'a MaterialMap,
    checked: &'a Checked,
    /// By the place of the material.
    colors: Vec<Color32>,
}

impl Shown<'_> {
    fn color(&self, region: &CheckedRegion) -> Option<Color32> {
        self.colors.get(region.material?).copied()
    }

    fn group_row(
        &self,
        ui: &mut Ui,
        view: &mut Scene3dView,
        group: &Group,
        regions: &[usize],
    ) -> Option<MaterialEvent> {
        let mut event = None;
        let title = title(ui.ctx(), group, self.map);
        let of = self.checked.regions().get(*regions.first()?)?;
        let sign = match group {
            // One estimated solid among others has its own sign in the list below.
            Group::Material(_) => Sign::Plain,
            Group::Missing | Group::Conflicting | Group::Stale => Sign::of(of.state),
        };
        ui.horizontal(|ui| {
            let isolated = &mut view.material_view.isolated;
            let mut only = isolated.contains(group);
            let name = say(ui.ctx(), Word::Isolate(&title));
            let check = ui.checkbox(&mut only, "").on_hover_text(name.as_ref());
            check.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, true, only, name.as_ref())
            });
            if check.changed() {
                if only {
                    isolated.insert(group.clone());
                } else {
                    isolated.remove(group);
                }
                event = Some(MaterialEvent::Isolated);
            }
            let place = swatch(ui);
            paint_sign(ui.painter(), place, sign, self.color(of));
            let heading = format!("{title} ({})", counted(ui.ctx(), regions, self.checked));
            let list = egui::CollapsingHeader::new(heading).id_salt(group);
            list.show(ui, |ui| {
                let text = ui.text_style_height(&TextStyle::Button);
                let spacing = ui.spacing();
                let row = text + 2.0 * spacing.button_padding.y;
                let row = row.max(spacing.interact_size.y);
                let height = ROWS * (row + spacing.item_spacing.y);
                let area = ScrollArea::vertical().id_salt(group).max_height(height);
                // The line that the group is in has no height to give.
                let area = area.min_scrolled_height(height);
                area.show_rows(ui, row, regions.len(), |ui, rows| {
                    let rows = regions.get(rows).unwrap_or_default().iter();
                    for region in rows.filter_map(|at| self.checked.regions().get(*at)) {
                        event = self.region_row(ui, view, region).or(event.take());
                    }
                });
            });
        });
        event
    }

    fn region_row(
        &self,
        ui: &mut Ui,
        view: &mut Scene3dView,
        region: &CheckedRegion,
    ) -> Option<MaterialEvent> {
        let id = region.region.id;
        let copy = if id.instance == 0 {
            String::new()
        } else {
            format!(" #{}", id.instance)
        };
        let word = state_after(ui.ctx(), region.state);
        let text = format!("{}{copy}{word}", region.region.name);
        let row = ui.horizontal(|ui| {
            let place = swatch(ui);
            let sign = Sign::of(region.state);
            paint_sign(ui.painter(), place, sign, self.color(region));
            let selected = view.material_view.selected.contains(&id);
            ui.add(Button::selectable(selected, text).truncate())
        });
        let row = row.inner.on_hover_ui(|ui| {
            ui.label(details(ui.ctx(), region, self.checked, self.map));
        });
        let additive = ui.input(|i| i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift);
        let clicked = row.clicked();
        clicked.then(|| view.material_view.select(id, additive))?
    }
}

fn others(ui: &mut Ui, view: &mut Scene3dView) -> Option<MaterialEvent> {
    let ctx = ui.ctx().clone();
    let mut changed = false;
    ui.horizontal(|ui| {
        let word = |word| say(&ctx, word);
        ui.label(word(Word::Others));
        let now = &mut view.material_view.others;
        let ghost = matches!(now, Others::Ghost(_));
        if ui.radio(ghost, word(Word::SeeThrough)).clicked() && !ghost {
            *now = Others::default();
            changed = true;
        }
        if ui.radio(!ghost, word(Word::Hidden)).clicked() && ghost {
            *now = Others::Hidden;
            changed = true;
        }
        if ui.button(say(&ctx, ViewWord::ShowAll)).clicked() {
            view.material_view.isolated = BTreeSet::new();
            changed = true;
        }
    });
    changed.then_some(MaterialEvent::Isolated)
}

fn interfaces(
    ui: &mut Ui,
    view: &mut Scene3dView,
    map: &MaterialMap,
    checked: &Checked,
) -> Option<MaterialEvent> {
    let mut event = None;
    let now = &mut view.material_view;
    let name = say(ui.ctx(), Word::ShowInterfaces);
    if ui.checkbox(&mut now.interfaces, name).changed() {
        event = Some(MaterialEvent::Look);
    }
    if !now.interfaces {
        return event;
    }
    ui.horizontal(|ui| {
        ui.label(say(ui.ctx(), Word::ColorBy));
        for channel in [Channel::Electrical, Channel::Thermal] {
            let text = say(ui.ctx(), Word::Channel(channel));
            if ui.radio_value(&mut now.channel, channel, text).changed() {
                event = Some(MaterialEvent::Look);
            }
        }
    });
    let line = |style| ui.text_style_height(&style);
    let spacing = ui.spacing();
    let (between, padding) = (spacing.item_spacing.y, spacing.button_padding.y);
    let name = (line(TextStyle::Button) + 2.0 * padding).max(spacing.interact_size.y);
    let row = name + 2.0 * (line(TextStyle::Body) + between);
    let height = INTERFACES * (row + between);
    // The last interface that the list was moved to, so that a person can scroll away from it.
    let key = ui.scope_id().with("interface in view");
    let area = ScrollArea::vertical().id_salt(key).max_height(height);
    let area = area.min_scrolled_height(height);
    area.show_rows(ui, row, map.interfaces.len(), |ui, rows| {
        let looked_at = view.material_view.interface;
        if ui.data(|d| d.get_temp(key)) != Some(looked_at) {
            ui.data_mut(|d| d.insert_temp(key, looked_at));
            let found = looked_at.and_then(|id| interface_of(map, id));
            if let Some((at, _)) = found {
                let left = ui.max_rect().left_top();
                let down = (at as f32 - rows.start as f32) * (row + between);
                let place = Rect::from_min_size(left + vec2(0.0, down), vec2(1.0, row));
                ui.scroll_to_rect(place, None);
            }
        }
        let shown = map.interfaces.iter().zip(checked.interfaces());
        for (interface, state) in shown.skip(rows.start).take(rows.len()) {
            ui.push_id(interface.id, |ui| {
                ui.set_height(row);
                event = interface_row(ui, view, interface, state.is_current()).or(event.take());
            });
        }
        // One clicked is in view.
        if matches!(event, Some(MaterialEvent::Interface(_))) {
            ui.data_mut(|d| d.insert_temp(key, view.material_view.interface));
        }
    });
    let looked_at = view.material_view.interface;
    if let Some((_, interface)) = looked_at.and_then(|id| interface_of(map, id)) {
        sides(ui, checked, interface);
    }
    event
}

/// A row of the list, which is as high as every other one.
fn interface_row(
    ui: &mut Ui,
    view: &mut Scene3dView,
    interface: &Interface,
    is_current: bool,
) -> Option<MaterialEvent> {
    let now = &mut view.material_view;
    let looked_at = now.interface == Some(interface.id);
    let link = match now.channel {
        Channel::Electrical => &interface.electrical,
        Channel::Thermal => &interface.thermal,
    };
    let row = ui.horizontal(|ui| {
        let place = swatch(ui);
        let corners = [
            place.left_top(),
            place.right_top(),
            place.right_bottom(),
            place.left_bottom(),
        ];
        ui.painter().extend(Mark::from(link).fill(&corners));
        let state = if is_current {
            RegionState::Assigned
        } else {
            RegionState::Stale
        };
        let name = format!("{}{}", interface.name, state_after(ui.ctx(), state));
        ui.add(Button::selectable(looked_at, name).truncate())
    });
    let mut row = row.inner;
    if let Some(from) = &interface.provenance {
        row = row.on_hover_text(from.as_ref());
    }
    ui.indent("links", |ui| {
        for (kind, link) in [
            (SceneWord::Electrical, &interface.electrical),
            (SceneWord::Thermal, &interface.thermal),
        ] {
            let text = format!("{}: {}", say(ui.ctx(), kind), link_text(ui.ctx(), link));
            ui.add(Label::new(text).truncate());
        }
    });
    let next = (!looked_at).then_some(interface.id);
    let clicked = row.clicked();
    clicked.then(|| now.look_at(next))?
}

/// How something passes an interface. A resistance has no word.
fn link_text(ctx: &Context, link: &Link) -> Cow<'static, str> {
    match SceneWord::of(link) {
        Some(word) => say(ctx, word),
        None => link.to_string().into(),
    }
}

/// The two regions of the interface looked at, each with the sign that marks its surface.
fn sides(ui: &mut Ui, checked: &Checked, interface: &Interface) {
    ui.strong(interface.name.as_ref());
    ui.indent("sides", |ui| {
        for (side, sign) in interface.sides.iter().zip([Sign::First, Sign::Second]) {
            ui.horizontal(|ui| {
                let place = swatch(ui);
                paint_sign(ui.painter(), place, sign, None);
                let name = checked.shape(side.region).map(|r| r.name.to_string());
                ui.label(name.unwrap_or_else(|| side.region.to_string()));
            });
        }
    });
}
