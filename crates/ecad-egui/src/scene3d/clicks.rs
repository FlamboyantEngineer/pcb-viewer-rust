//! Clicks that pick one thing after the other.

use egui::{Pos2, Response};

/// How near two clicks are to be a double click, in points.
const SAME_PLACE: f32 = 6.0;

/// Where the last click of a mode was that picks with each click.
#[derive(Debug, Default)]
pub(crate) struct PickClicks(Option<Pos2>);

impl PickClicks {
    /// Whether a click at `at` picks. The second or third one in quick succession at one place is none
    /// of its own: after the first one something else can lie there. Those at different places pick one
    /// thing each.
    pub fn take(&mut self, at: Pos2, response: &Response) -> bool {
        let before = self.0.replace(at);
        let is_same = before.is_some_and(|before| before.distance(at) < SAME_PLACE);
        let is_quick = response.double_clicked() || response.triple_clicked();
        !(is_quick && is_same)
    }

    /// The last click found nothing, or nothing yet, so the next one counts wherever it is.
    pub fn forget(&mut self) {
        self.0 = None;
    }
}
