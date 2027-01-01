//! The window: the 3D view beside a small property panel.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{
    AlignPicks, AlignState, AlignStep, Alignment, AssemblyError, AssemblyEvent, Certainty, Feature,
    FeatureFilter, FeatureKind, LengthStep, LengthUnit, Pose, Shape,
};
use ecad_egui::scene3d::{Projection, Scene3dView};
use eframe::egui::{self, Key, RichText, TextEdit, Ui};

use crate::document::{Document, Step};
use crate::parts::{STANDOFF, SceneError, scene, standoff_features};

/// Below this width the panel is under the view.
const NARROW: f32 = 640.0;

/// A field with a number. Its text is the person's own while it has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Position(usize),
    Rotation(usize),
    Step,
    Turn,
    Offset,
}

/// What is being typed, with all that is needed to take it after its field is gone.
struct Typed {
    field: Field,
    id: egui::Id,
    /// Where the field was drawn last.
    place: egui::Rect,
    /// What the field had at first.
    shown: String,
    text: String,
    /// The part that was selected and the unit that was read.
    instance: Option<u32>,
    unit: LengthUnit,
}

/// The example.
pub struct Viewer {
    pub(crate) view: Scene3dView,
    pub(crate) document: Document,
    pub(crate) markers: Option<crate::markers::Lab>,
    pub(crate) theme: egui::Theme,
    typed: Option<Typed>,
    /// Why something was not done.
    message: Option<String>,
}

fn describe(feature: &Feature) -> String {
    let what = match (feature.shape, feature.kind) {
        (Shape::Plane { .. }, _) => "flat face".to_owned(),
        (Shape::Line { .. }, _) => "straight edge".to_owned(),
        (Shape::Cylinder { radius, .. }, _) => format!("round wall, radius {radius:.3} mm"),
        (Shape::Circle { radius, .. }, _) => format!("rim, radius {radius:.3} mm"),
        (Shape::Freeform | Shape::Ambiguous, FeatureKind::Face) => "face".to_owned(),
        (Shape::Freeform | Shape::Ambiguous, _) => "edge".to_owned(),
        (_, _) => "shape".to_owned(),
    };
    let how = match feature.certainty {
        Certainty::Exact => "exact",
        _ => "from triangles",
    };
    format!("{what} ({how})")
}

impl Viewer {
    /// The scene as it is at first.
    ///
    /// # Errors
    /// [`SceneError`] when the scene cannot be made.
    pub fn new() -> Result<Self, SceneError> {
        let (data, parts) = scene()?;
        let mut view = Scene3dView::new(Arc::new(data));
        view.set_assembly_editing(true);
        let supplied = view.supply_features(STANDOFF, standoff_features());
        Ok(Self {
            view,
            document: Document::new(parts),
            markers: None,
            theme: egui::Theme::Dark,
            typed: None,
            message: supplied.err().map(|e| e.to_string()),
        })
    }

    pub(crate) fn tell(&mut self, done: Result<(), AssemblyError>) {
        self.message = done.err().map(|e| e.to_string());
    }

    /// Moves an instance as one step of the history, with the pose exactly as given.
    pub(crate) fn set_pose(&mut self, instance: u32, to: Pose) {
        let Some(from) = self.document.part(instance).map(|p| p.pose) else {
            return;
        };
        let done = self.view.set_instance_pose(instance, to);
        if done.is_ok() && from != to {
            self.document.record(Step { instance, from, to });
        }
        self.tell(done);
    }

    pub(crate) fn undo(&mut self) {
        if let Some(step) = self.document.last() {
            let done = self.view.restore_instance_pose(step.instance, step.from);
            if done.is_ok() {
                self.document.undo();
            }
            self.tell(done);
        }
    }

    pub(crate) fn redo(&mut self) {
        if let Some(step) = self.document.next() {
            let done = self.view.restore_instance_pose(step.instance, step.to);
            if done.is_ok() {
                self.document.redo();
            }
            self.tell(done);
        }
    }

    pub(crate) fn lock(&mut self, instance: u32, locked: bool) {
        if let Some(part) = (self.document.parts.iter_mut()).find(|p| p.instance == instance) {
            part.locked = locked;
        }
        let all = self.document.parts.iter().filter(|p| p.locked);
        self.view.assembly.locked = all.map(|p| p.instance).collect();
    }

    /// What the view tells. Previews need no work here: the panel reads the pose from the view.
    fn take(&mut self, events: Vec<AssemblyEvent>) {
        for event in events {
            match event {
                AssemblyEvent::Committed { instance, from, to } => {
                    self.document.record(Step { instance, from, to });
                    self.message = None;
                }
                AssemblyEvent::Refused(why) => self.tell(Err(why)),
                AssemblyEvent::Selected(_)
                | AssemblyEvent::Began { .. }
                | AssemblyEvent::Cancelled { .. }
                | AssemblyEvent::AlignEnded => self.message = None,
                // What is shown on the way needs no word, nor does an event of a later version.
                _ => {}
            }
        }
    }

    /// A field with a number, which [`Self::leave`] takes.
    fn number(&mut self, ui: &mut Ui, field: Field, label: &str, shown: &str) {
        let own = self.typed.as_ref().filter(|t| t.field == field);
        let mut text = own.map_or(shown, |t| &t.text).to_owned();
        let name = ui.label(label);
        let edit = TextEdit::singleline(&mut text);
        let response = ui.add_sized([76.0, 20.0], edit).labelled_by(name.id);
        let is_own = self.typed.as_ref().is_some_and(|t| t.field == field);
        if !response.has_focus() {
            if is_own {
                self.leave(ui);
            }
            return;
        }
        if !is_own {
            // The focus came here from another field.
            self.leave(ui);
        }
        let typed = self.typed.get_or_insert_with(|| Typed {
            field,
            id: response.id,
            place: response.rect,
            shown: shown.to_owned(),
            text: String::new(),
            instance: self.view.selected_instance(),
            unit: self.view.unit,
        });
        typed.place = response.rect;
        typed.text = text;
    }

    /// Takes what was typed when its field has lost the focus or the pointer is pressed beside it,
    /// before that press selects, drags or undoes anything.
    fn leave_if_done(&mut self, ui: &Ui) {
        let Some(typed) = &self.typed else {
            return;
        };
        let is_pressed_beside = ui.input(|i| {
            let at = i.pointer.interact_pos();
            i.pointer.any_pressed() && at.is_some_and(|p| !typed.place.contains(p))
        });
        let id = typed.id;
        if is_pressed_beside {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        if !ui.memory(|m| m.has_focus(id)) {
            self.leave(ui);
        }
    }

    /// Ends the typing. The number is taken unless Escape was pressed, and only if the person changed
    /// the text: what is shown is rounded.
    fn leave(&mut self, ui: &Ui) {
        let Some(typed) = self.typed.take() else {
            return;
        };
        if typed.text == typed.shown || ui.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        let number = typed.text.trim().parse::<f64>().ok();
        match number.filter(|v| v.is_finite()) {
            Some(number) => self.enter(&typed, number),
            None => self.message = Some(format!("{:?} is no number", typed.text)),
        }
    }

    fn enter(&mut self, typed: &Typed, number: f64) {
        let mm = typed.unit.to_mm(number);
        match typed.field {
            Field::Position(i) => self.change_pose(typed.instance, |pose| pose.position[i] = mm),
            Field::Rotation(i) => {
                self.change_pose(typed.instance, |pose| pose.rotation[i] = number);
            }
            Field::Step => self.view.assembly.snap.length = LengthStep::Mm(mm),
            Field::Turn => self.view.assembly.snap.angle = Some(number).filter(|v| *v > 0.0),
            Field::Offset => {
                if let Some(state) = self.view.align_state() {
                    let mut how = state.how;
                    how.offset = mm;
                    self.set_alignment(how);
                }
            }
        }
    }

    fn change_pose(&mut self, instance: Option<u32>, change: impl FnOnce(&mut Pose)) {
        let pose = instance.and_then(|i| Some((i, self.view.data().instance_pose(i)?)));
        if let Some((instance, mut to)) = pose {
            change(&mut to);
            self.set_pose(instance, to);
        }
    }

    fn parts(&mut self, ui: &mut Ui) {
        ui.strong("Parts");
        for part in self.document.parts.clone() {
            ui.horizontal(|ui| {
                let is_selected = self.view.selected_instance() == Some(part.instance);
                if ui.selectable_label(is_selected, part.name).clicked() {
                    let done = self.view.select_instance(Some(part.instance));
                    self.tell(done);
                }
                let mut locked = part.locked;
                if ui.checkbox(&mut locked, "Lock").changed() {
                    self.lock(part.instance, locked);
                }
            });
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        ui.strong("Units and steps");
        ui.horizontal(|ui| {
            for unit in LengthUnit::ALL {
                ui.selectable_value(&mut self.view.unit, unit, unit.symbol());
            }
        });
        let unit = self.view.unit;
        let snap = self.view.assembly.snap;
        ui.horizontal(|ui| {
            let step = &mut self.view.assembly.snap.length;
            let is_own = matches!(step, LengthStep::Mm(_));
            if (ui.selectable_label(snap.length == LengthStep::Unit, "Default")).clicked() {
                *step = LengthStep::Unit;
            }
            if ui.selectable_label(is_own, "Own").clicked() && !is_own {
                *step = LengthStep::Mm(unit.drag_step() / 2.0);
            }
            if (ui.selectable_label(snap.length == LengthStep::Off, "Off")).clicked() {
                *step = LengthStep::Off;
            }
        });
        if let LengthStep::Mm(mm) = snap.length {
            ui.horizontal(|ui| {
                let label = format!("Step, {}", unit.symbol());
                self.number(ui, Field::Step, &label, &unit.number(mm));
            });
        }
        ui.horizontal(|ui| {
            let shown = snap.angle.unwrap_or_default().to_string();
            self.number(ui, Field::Turn, "Turn step, °", &shown);
        });
        ui.horizontal(|ui| {
            let projection = &mut self.view.camera.projection;
            ui.selectable_value(projection, Projection::Perspective, "Perspective");
            ui.selectable_value(projection, Projection::Parallel, "Orthographic");
        });
    }

    fn pose(&mut self, ui: &mut Ui, instance: u32, pose: Pose) {
        let name = self.document.part(instance).map_or("", |p| p.name);
        ui.strong(format!("Place of {name}"));
        let unit = self.view.unit;
        egui::Grid::new("pose").num_columns(4).show(ui, |ui| {
            for (i, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                let label = format!("{axis}, {}", unit.symbol());
                let shown = unit.number(pose.position[i]);
                self.number(ui, Field::Position(i), &label, &shown);
                // Rounded for reading; a person's own text is taken as it is.
                let shown = ((pose.rotation[i] * 1e4).round() / 1e4 + 0.0).to_string();
                let label = format!("R{}, °", axis.to_lowercase());
                self.number(ui, Field::Rotation(i), &label, &shown);
                ui.end_row();
            }
        });
    }

    fn align(&mut self, ui: &mut Ui, state: &AlignState) {
        ui.strong("Align");
        ui.label(state.step().to_string());
        ui.horizontal(|ui| {
            let filter = &mut self.view.assembly.filter;
            ui.selectable_value(filter, FeatureFilter::All, "Both");
            ui.selectable_value(filter, FeatureFilter::Faces, "Faces");
            ui.selectable_value(filter, FeatureFilter::Edges, "Edges");
        });
        let source = state.moving().map(|moving| moving.source);
        for (label, feature, step) in [
            ("Source", source, AlignStep::Source),
            ("Target", state.target(), AlignStep::Target),
        ] {
            if let Some(feature) = feature {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{label}: {}", describe(&feature)));
                    if ui.small_button("Change").clicked() {
                        let done = self.view.align_again(step);
                        self.tell(done);
                    }
                });
            }
        }
        let mut how = state.how;
        let mut relation = how.relation;
        if let Some((source, target)) = source.zip(state.target()) {
            relation = relation
                .between(&source.shape, &target.shape)
                .unwrap_or(relation);
            ui.horizontal_wrapped(|ui| {
                for other in source.shape.relations(&target.shape) {
                    let button = egui::Button::selectable(*other == relation, format!("{other:?}"));
                    if ui.add(button).clicked() {
                        how.relation = *other;
                    }
                }
            });
        }
        let turns = relation.uses_direction();
        ui.add_enabled(turns, egui::Checkbox::new(&mut how.reversed, "Reversed"));
        if how != state.how {
            self.set_alignment(how);
        }
        if let AlignPicks::Both {
            result: Err(why), ..
        } = state.picks
        {
            ui.colored_label(ui.visuals().warn_fg_color, why.to_string());
        }
        let unit = self.view.unit;
        ui.horizontal(|ui| {
            let label = format!("Offset, {}", unit.symbol());
            self.number(ui, Field::Offset, &label, &unit.number(how.offset));
        });
        ui.horizontal(|ui| {
            let apply = egui::Button::new("Apply");
            let is_ready = state.step() == AlignStep::Ready;
            if ui.add_enabled(is_ready, apply).clicked() {
                let done = self.view.apply_align().map(|_| ());
                self.tell(done);
            }
            let cancel = egui::Button::new("Cancel");
            if ui.add_enabled(source.is_some(), cancel).clicked() {
                self.view.cancel_gesture();
            }
            if ui.button("Done").clicked() {
                let done = self.view.set_aligning(false);
                self.tell(done);
            }
        });
    }

    pub(crate) fn set_alignment(&mut self, how: Alignment) {
        let done = self.view.set_alignment(how);
        self.tell(done);
    }

    fn panel(&mut self, ui: &mut Ui) {
        if let Some(lab) = &mut self.markers {
            lab.controls(&mut self.view, ui);
        }
        self.parts(ui);
        ui.separator();
        self.settings(ui);
        ui.separator();
        let selected = self.view.selected_instance();
        // As the view shows it, also in the middle of a drag.
        let pose = selected.and_then(|i| Some((i, self.view.data().instance_pose(i)?)));
        if let Some((instance, pose)) = pose {
            self.pose(ui, instance, pose);
        } else {
            ui.label("Click a part to move it.");
        }
        ui.horizontal(|ui| {
            let undo = ui.add_enabled(self.document.last().is_some(), egui::Button::new("Undo"));
            if undo.clicked() {
                self.undo();
            }
            let redo = ui.add_enabled(self.document.next().is_some(), egui::Button::new("Redo"));
            if redo.clicked() {
                self.redo();
            }
        });
        ui.separator();
        if let Some(state) = self.view.align_state() {
            self.align(ui, &state);
        } else if ui.button("Align…").clicked() {
            let done = self.view.set_aligning(true);
            self.tell(done);
        }
        if let Some(message) = &self.message {
            ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
        }
    }

    /// Draws one frame.
    pub fn show(&mut self, ui: &mut Ui) {
        // The same picture whatever theme the system or the browser has.
        ui.ctx().set_theme(self.theme);
        if self.theme == egui::Theme::Light {
            self.view.background = ui.visuals().panel_fill;
            self.view.look = ecad_egui::Scene3dLook::light();
        }
        self.leave_if_done(ui);
        let panel = if ui.available_width() < NARROW {
            egui::Panel::bottom("panel").exact_size(ui.available_height() * 0.45)
        } else {
            egui::Panel::right("panel").exact_size(290.0)
        };
        panel.show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.panel(ui));
        });
        let events = self.view.show(ui, &BTreeSet::new());
        if !events.assembly.is_empty() {
            // The panel was laid out before the view.
            ui.ctx().request_repaint();
        }
        if let Some(lab) = &mut self.markers {
            lab.take(&mut self.view, &events, ui);
        }
        self.take(events.assembly);
    }
}

impl eframe::App for Viewer {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::accesskit::{Node, NodeId, Role, TreeUpdate};
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    use super::*;
    use crate::parts::{BOARD_1, BOARD_2, ENCLOSURE, STANDOFF};

    /// The window, without anything that draws it.
    struct Window {
        ctx: egui::Context,
        viewer: Viewer,
        tree: TreeUpdate,
    }

    /// A place in the view beside every part.
    const NOWHERE: Pos2 = pos2(12.0, 12.0);

    impl Window {
        fn new() -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut window = Self {
                ctx,
                viewer: Viewer::new().unwrap(),
                tree: TreeUpdate {
                    nodes: Vec::new(),
                    tree: None,
                    tree_id: egui::accesskit::TreeId::ROOT,
                    focus: NodeId(0),
                },
            };
            window.viewer.view.select_instance(Some(BOARD_2)).unwrap();
            window.settle();
            window
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 900.0))),
                events,
                ..RawInput::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| self.viewer.show(ui));
            // Nodes come with their children in every frame.
            self.tree = output.platform_output.accesskit_update.take().unwrap();
            output.textures_delta.clear();
        }

        fn settle(&mut self) {
            for _ in 0..3 {
                self.frame(Vec::new());
            }
        }

        fn place(&self, wanted: impl Fn(&Node) -> bool, what: &str) -> Pos2 {
            let found = self.tree.nodes.iter().find(|(_, n)| wanted(n));
            let bounds = found.and_then(|(_, n)| n.bounds());
            let Some(b) = bounds else {
                panic!("{what} is not in the window");
            };
            pos2(
                f64::midpoint(b.x0, b.x1) as f32,
                f64::midpoint(b.y0, b.y1) as f32,
            )
        }

        fn field(&self, label: &str) -> Pos2 {
            let is_label =
                |n: &Node| n.role() == Role::Label && [n.value(), n.label()].contains(&Some(label));
            let ids: Vec<NodeId> = (self.tree.nodes.iter())
                .filter(|(_, n)| is_label(n))
                .map(|(id, _)| *id)
                .collect();
            let is_named = |n: &Node| n.labelled_by().iter().any(|id| ids.contains(id));
            self.place(is_named, label)
        }

        fn button(&self, label: &str) -> Pos2 {
            self.place(
                |n| n.role() != Role::Label && n.label() == Some(label),
                label,
            )
        }

        fn pointer(&mut self, pos: Pos2, pressed: bool) {
            self.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }

        fn click(&mut self, pos: Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            self.pointer(pos, true);
            self.pointer(pos, false);
            self.settle();
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            self.frame(vec![event(true), event(false)]);
            self.settle();
        }

        /// Replaces what a field has, and stays in it.
        fn write(&mut self, label: &str, text: &str) {
            self.click(self.field(label));
            for _ in 0..12 {
                self.key(Key::Backspace, Modifiers::NONE);
                self.key(Key::Delete, Modifiers::NONE);
            }
            self.frame(vec![Event::Text(text.to_owned())]);
            self.settle();
        }

        fn pose(&self, instance: u32) -> Pose {
            self.viewer.view.data().instance_pose(instance).unwrap()
        }

        /// The number went to the second board, as one step of the history, and nowhere else.
        fn assert_moved(&self, wanted: Pose) {
            assert_eq!(self.pose(BOARD_2), wanted);
            assert_eq!(self.viewer.document.part(BOARD_2).unwrap().pose, wanted);
            assert_eq!(self.viewer.document.undoable(), 1);
            assert_eq!(self.pose(BOARD_1), Pose::at([-20.0, 20.0, 0.0]));
        }
    }

    fn at_x(x: f64) -> Pose {
        Pose::at([x, 20.0, 0.0])
    }

    #[test]
    fn a_number_is_taken_when_an_earlier_or_a_later_field_is_clicked() {
        for next in ["X, mm", "Rx, °", "Y, mm", "Rz, °"] {
            let mut window = Window::new();
            window.write("Ry, °", "15");
            assert_eq!(window.pose(BOARD_2), at_x(20.0), "too early");
            window.click(window.field(next));
            let mut wanted = at_x(20.0);
            wanted.rotation[1] = 15.0;
            window.assert_moved(wanted);
        }
    }

    #[test]
    fn a_number_is_taken_with_enter_and_tab() {
        for (key, modifiers) in [
            (Key::Enter, Modifiers::NONE),
            (Key::Tab, Modifiers::NONE),
            (Key::Tab, Modifiers::SHIFT),
        ] {
            let mut window = Window::new();
            window.write("X, mm", "33.25");
            window.key(key, modifiers);
            window.assert_moved(at_x(33.25));
        }
    }

    #[test]
    fn a_number_is_taken_when_the_view_is_clicked_or_dragged() {
        let mut window = Window::new();
        window.write("X, mm", "33.25");
        window.click(NOWHERE);
        window.assert_moved(at_x(33.25));

        let mut window = Window::new();
        window.write("X, mm", "33.25");
        window.pointer(NOWHERE, true);
        window.frame(vec![Event::PointerMoved(NOWHERE + vec2(60.0, 30.0))]);
        window.pointer(NOWHERE + vec2(60.0, 30.0), false);
        window.settle();
        window.assert_moved(at_x(33.25));
    }

    #[test]
    fn a_number_stays_with_its_part_and_its_unit() {
        let mut window = Window::new();
        window.write("X, mm", "33.25");
        window.click(window.button("Board 1"));
        assert_eq!(window.viewer.view.selected_instance(), Some(BOARD_1));
        window.assert_moved(at_x(33.25));

        let mut window = Window::new();
        window.write("X, mm", "33.25");
        window.click(window.button("mil"));
        assert_eq!(window.viewer.view.unit, LengthUnit::Mil);
        window.assert_moved(at_x(33.25));
    }

    #[test]
    fn undo_takes_back_the_number_that_was_just_typed() {
        let mut window = Window::new();
        window.viewer.set_pose(BOARD_2, at_x(25.0));
        window.settle();
        window.write("X, mm", "33.25");
        window.click(window.button("Undo"));
        window.assert_moved(at_x(25.0));
    }

    #[test]
    fn escape_and_text_that_is_no_number_leave_the_part_where_it_is() {
        let mut window = Window::new();
        window.write("X, mm", "33.25");
        window.key(Key::Escape, Modifiers::NONE);
        window.click(NOWHERE);
        assert_eq!(window.pose(BOARD_2), at_x(20.0));

        let mut window = Window::new();
        window.write("X, mm", "3x");
        window.click(window.field("Y, mm"));
        assert_eq!(window.pose(BOARD_2), at_x(20.0));
        assert_eq!(
            window.viewer.message.as_deref(),
            Some("\"3x\" is no number")
        );
        assert_eq!(window.viewer.document.undoable(), 0);
    }

    #[test]
    fn the_checkbox_of_a_marker_hides_it_and_shows_it_again() {
        let mut window = Window::new();
        window.viewer.markers = Some(crate::markers::Lab::default());
        window.viewer.view.select_instance(None).unwrap();
        window.settle();
        for (name, instance, [x, y, z]) in [
            ("Solid", STANDOFF, [1.8, 0.0, 5.0]),
            ("Surface", ENCLOSURE, [-6.0, 0.0, 0.0]),
        ] {
            window.click(window.button(name));
            let place = window.viewer.view.data().instance_transform(instance);
            let at = place.point([x, y, z]).map(|v| v as f32);
            window.click(window.viewer.view.project(at).unwrap());
            let id = window.viewer.view.setup.last().unwrap().id.clone();
            assert!(window.viewer.view.highlight().is_some(), "{name}");
            window.click(window.button(&id));
            assert!(window.viewer.view.highlight().is_none(), "{name}");
            window.click(window.button(&id));
            assert!(window.viewer.view.highlight().is_some(), "{name}");
            // It never gets a dot.
            assert!(!window.viewer.view.setup.last().unwrap().enabled);
        }
        window.click(window.button("Point"));
        let place = window.viewer.view.data().instance_transform(BOARD_1);
        let at = place.point([-5.0, 8.0, 0.8]).map(|v| v as f32);
        window.click(window.viewer.view.project(at).unwrap());
        let is_shown = |window: &Window| window.viewer.view.setup.last().unwrap().enabled;
        assert!(is_shown(&window));
        let id = window.viewer.view.setup.last().unwrap().id.clone();
        window.click(window.button(&id));
        assert!(!is_shown(&window));
    }
}
