//! STEP files as text, for tests that care for what is in them and not for the reason of a refusal.

use pcb_scene3d::loaders::LoadedModel;
use pcb_scene3d::step::{self, StepPart, TOLERANCE_MM};

pub fn parse(text: &str) -> Option<LoadedModel> {
    step::read(text.as_bytes(), TOLERANCE_MM).ok()
}

pub fn parts(text: &str) -> Option<Vec<StepPart>> {
    step::parts(text.as_bytes()).ok()
}

pub fn recolor(text: &str, colors: &[(&StepPart, [f32; 4])]) -> Option<String> {
    let bytes = step::recolor(text.as_bytes(), colors).ok()?;
    String::from_utf8(bytes).ok()
}
