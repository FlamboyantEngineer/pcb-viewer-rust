//! The assembly as the host keeps it: names, locks, places and what was done.

use ecad_egui::assembly::Pose;

/// One instance.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its number in the scene.
    pub instance: u32,
    /// Its name in the panel.
    pub name: &'static str,
    /// Where it is.
    pub pose: Pose,
    /// Whether it stays there.
    pub locked: bool,
}

/// One change of one instance, for undo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    /// Which instance.
    pub instance: u32,
    /// Where it was.
    pub from: Pose,
    /// Where it went.
    pub to: Pose,
}

/// The parts and the history of their places.
#[derive(Debug, Clone, Default)]
pub struct Document {
    /// The parts, in the order of the panel.
    pub parts: Vec<Part>,
    steps: Vec<Step>,
    done: usize,
}

impl Document {
    /// A document without a history.
    pub fn new(parts: Vec<Part>) -> Self {
        Self {
            parts,
            steps: Vec::new(),
            done: 0,
        }
    }

    /// A part by the number of its instance.
    pub fn part(&self, instance: u32) -> Option<&Part> {
        self.parts.iter().find(|p| p.instance == instance)
    }

    fn put(&mut self, instance: u32, pose: Pose) {
        if let Some(part) = self.parts.iter_mut().find(|p| p.instance == instance) {
            part.pose = pose;
        }
    }

    /// Keeps a change that was made. What was undone before can no longer be redone.
    pub fn record(&mut self, step: Step) {
        self.steps.truncate(self.done);
        self.steps.push(step);
        self.done = self.steps.len();
        self.put(step.instance, step.to);
    }

    /// The change that undo takes back.
    pub fn last(&self) -> Option<Step> {
        self.steps.get(self.done.checked_sub(1)?).copied()
    }

    /// The change that redo makes again.
    pub fn next(&self) -> Option<Step> {
        self.steps.get(self.done).copied()
    }

    /// Takes the last change back.
    pub fn undo(&mut self) {
        if let Some(step) = self.last() {
            self.done -= 1;
            self.put(step.instance, step.from);
        }
    }

    /// Makes the next change again.
    pub fn redo(&mut self) {
        if let Some(step) = self.next() {
            self.done += 1;
            self.put(step.instance, step.to);
        }
    }

    /// How many changes undo can take back.
    pub fn undoable(&self) -> usize {
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_go_through_the_steps_and_a_new_one_ends_redo() {
        let [a, b, c] = [0.0, 1.0, 2.0].map(|x| Pose::at([x, 0.0, 0.0]));
        let mut document = Document::new(vec![Part {
            instance: 1,
            name: "Board",
            pose: a,
            locked: false,
        }]);
        let step = |from, to| Step {
            instance: 1,
            from,
            to,
        };
        document.record(step(a, b));
        document.record(step(b, c));
        document.undo();
        document.undo();
        document.undo();
        assert_eq!(document.part(1).unwrap().pose, a);
        document.redo();
        assert_eq!(document.part(1).unwrap().pose, b);
        document.record(step(b, a));
        assert_eq!((document.undoable(), document.next()), (2, None));
    }
}
