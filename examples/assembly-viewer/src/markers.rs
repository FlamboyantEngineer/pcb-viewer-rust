//! Optional lab for host-owned placement and selection.

use std::collections::BTreeSet;

use ecad_egui::scene3d::{Placement, Scene3dEvents, Scene3dView, SetupAnchor, SetupMarker};
use eframe::egui::Ui;

#[derive(Default)]
pub(crate) struct Lab {
    next: u64,
    pub(crate) unresolved: Vec<String>,
    /// The solids and faces whose checkbox is clear, by their ID. They have no dot to switch off.
    hidden: BTreeSet<String>,
}

/// Dots are for points. A solid and a face are highlighted.
fn has_dot(anchor: SetupAnchor) -> bool {
    matches!(anchor, SetupAnchor::World(_) | SetupAnchor::Local { .. })
}

impl Lab {
    pub(crate) fn controls(&mut self, view: &mut Scene3dView, ui: &mut Ui) {
        ui.strong("Setup markers");
        ui.add_enabled_ui(!view.is_aligning(), |ui| {
            ui.horizontal(|ui| {
                for kind in [Placement::Point, Placement::Solid, Placement::Surface] {
                    let active = view.placement == Some(kind);
                    if ui.selectable_label(active, format!("{kind:?}")).clicked() {
                        view.placement = (!active).then_some(kind);
                    }
                }
            });
        });
        if view.placement.is_some() {
            ui.label("Click a body to place. Esc cancels.");
        } else if view.setup.is_empty() {
            ui.label("Choose a marker, then pick on a body.");
        }
        let mut focus = None;
        for m in &mut view.setup {
            ui.horizontal(|ui| {
                let mut is_shown = if has_dot(m.anchor) {
                    m.enabled
                } else {
                    !self.hidden.contains(&m.id)
                };
                if ui.checkbox(&mut is_shown, &m.id).changed() {
                    if has_dot(m.anchor) {
                        m.enabled = is_shown;
                    } else if is_shown {
                        self.hidden.remove(&m.id);
                    } else {
                        self.hidden.insert(m.id.clone());
                    }
                }
                if ui.selectable_label(m.selected, &m.label).clicked() {
                    focus = Some(m.id.clone());
                }
                if self.unresolved.contains(&m.id) {
                    ui.colored_label(ui.visuals().error_fg_color, "Unresolved");
                }
            });
        }
        if let Some(id) = focus {
            Self::select(view, &id);
            view.focus_setup(&id);
        }
        if !view.setup.is_empty() && ui.button("Clear markers").clicked() {
            view.setup.clear();
            self.hidden.clear();
            view.set_highlight(None);
        }
        ui.separator();
    }

    fn select(view: &mut Scene3dView, id: &str) {
        for m in &mut view.setup {
            m.selected = m.id == id;
        }
    }

    pub(crate) fn take(&mut self, view: &mut Scene3dView, events: &Scene3dEvents, ui: &Ui) {
        if self.unresolved != events.unresolved {
            self.unresolved.clone_from(&events.unresolved);
            ui.ctx().request_repaint();
        }
        if let Some(id) = &events.setup_clicked {
            Self::select(view, id);
            ui.ctx().request_repaint();
        }
        if let Some(anchor) = events.candidate {
            let (label, color) = match anchor {
                SetupAnchor::World(_) | SetupAnchor::Local { .. } => ("Probe", view.look.accent),
                SetupAnchor::Solid { .. } => ("Source", view.look.source),
                SetupAnchor::Surface { .. } => ("Boundary", view.look.target),
            };
            self.next += 1;
            let id = format!("M{}", self.next);
            Self::select(view, &id);
            view.setup.push(SetupMarker {
                id,
                label: label.to_owned(),
                anchor,
                color,
                enabled: has_dot(anchor),
                selected: true,
            });
            view.placement = None;
            ui.ctx().request_repaint();
        }
        let marked = view
            .setup
            .iter()
            .find(|m| m.selected && !self.hidden.contains(&m.id))
            .map(|m| (m.anchor, m.color));
        let highlight = marked.and_then(|(anchor, color)| view.setup_highlight(anchor, color, 1.0));
        view.set_highlight(highlight.map(Into::into));
    }
}
