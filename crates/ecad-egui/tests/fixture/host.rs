//! A headless egui whose widgets are found by role and name.

use egui::accesskit::{Node, Role};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};

use super::Harness;

/// Shows widgets and finds them by role and name, as a screen reader does.
pub struct Host {
    pub h: Harness,
    pub nodes: Vec<(egui::accesskit::NodeId, Node)>,
    focus: Option<egui::accesskit::NodeId>,
}

impl Host {
    pub fn new() -> Self {
        let h = Harness::new();
        h.ctx.enable_accesskit();
        Self {
            h,
            nodes: Vec::new(),
            focus: None,
        }
    }

    pub fn frame(&mut self, ui_fn: impl FnMut(&mut egui::Ui)) {
        let out = self.h.output(ui_fn);
        if let Some(update) = out.platform_output.accesskit_update {
            self.focus = Some(update.focus);
            self.nodes = update.nodes;
        }
    }

    pub fn named(&self, role: Role, name: &str) -> &Node {
        let found = |n: &&(_, Node)| n.1.role() == role && n.1.label() == Some(name);
        let node = self.nodes.iter().find(found);
        &node.unwrap_or_else(|| panic!("no {role:?} {name:?}")).1
    }

    pub fn has(&self, role: Role, name: &str) -> bool {
        let mut nodes = self.nodes.iter();
        nodes.any(|(_, n)| n.role() == role && n.label() == Some(name))
    }

    pub fn centre(&self, role: Role, name: &str) -> Pos2 {
        let r = self.named(role, name).bounds().expect("bounds");
        pos2(
            f64::midpoint(r.x0, r.x1) as f32,
            f64::midpoint(r.y0, r.y1) as f32,
        )
    }

    pub fn focused(&self) -> Option<&str> {
        let node = self.nodes.iter().find(|(id, _)| Some(*id) == self.focus)?;
        node.1.label()
    }

    pub fn press(&mut self, at: Pos2, button: PointerButton, modifiers: Modifiers) {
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

    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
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
