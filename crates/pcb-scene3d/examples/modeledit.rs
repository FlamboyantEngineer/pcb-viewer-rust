//! Repairs models from code, headless:
//! `cargo run -p pcb-scene3d --features step --example modeledit -- [DIR]` writes each step to DIR,
//! and `... -- part.step` lists what is in a file.
//!
//! 1. Fetch what borders a hole, close it, and check that only this changed.
//! 2. Take the same face out of another file and sew it in: a partial round trip.
//! 3. Split a solid that holds a plate and its seal, and give the seal a colour of its own.
//! 4. Replace a whole model: a full round trip.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ecad_model::board::ModelFormat;
use pcb_scene3d::edit::{Candidate, Edit, Editor, Frame, Geometry, Model, Operation};
use pcb_scene3d::feature::Feature;
use pcb_scene3d::step::source::FindingKind;

#[allow(dead_code, reason = "the tests use the rest")]
#[path = "../tests/support/solid.rs"]
mod solid;

fn main() -> Result<(), Box<dyn Error>> {
    let given = std::env::args_os().nth(1).map(PathBuf::from);
    if let Some(file) = given.as_ref().filter(|p| p.is_file()) {
        return list(&Model::read(std::fs::read(file)?, ModelFormat::Step)?);
    }
    let dir = given.unwrap_or_else(|| std::env::temp_dir().join("modeledit"));
    std::fs::create_dir_all(&dir)?;
    repair(&dir)?;
    split(&dir)?;
    println!("the files are in {}", dir.display());
    Ok(())
}

/// Read the inventory before any geometry: it is small.
fn list(model: &Model) -> Result<(), Box<dyn Error>> {
    let inventory = model.inventory()?;
    println!("revision {}", inventory.revision);
    for body in &inventory.bodies {
        let closed = if body.is_closed { "closed" } else { "open" };
        let size = body
            .totals
            .volume
            .map_or_else(String::new, |v| format!(", {v:.1} mm³"));
        println!("  body #{} '{}': {closed}{size}", body.id, body.name);
    }
    for finding in &inventory.findings {
        println!("  {finding}");
    }
    Ok(())
}

/// Stages an operation and tells what the checks say.
fn stage(editor: &Editor, operation: Operation) -> Result<Candidate, Box<dyn Error>> {
    let edit = Edit {
        revision: editor.model().revision(),
        occurrence: None,
        operation,
    };
    let candidate = editor.stage(&edit, &AtomicBool::new(false))?;
    for check in &candidate.report().checks {
        println!("  {:?} {:?}: {}", check.state, check.kind, check.message);
    }
    for inferred in &candidate.report().inferred {
        println!("  inferred: {inferred}");
    }
    Ok(candidate)
}

fn repair(dir: &Path) -> Result<(), Box<dyn Error>> {
    let broken = solid::housing(false, &[]).step;
    std::fs::write(dir.join("housing-before.step"), &broken)?;
    let mut editor = Editor::open(broken.clone().into_bytes(), ModelFormat::Step)?;
    println!("a housing without one of its sides");
    list(editor.model())?;

    let findings = editor.model().inventory()?.findings;
    let hole = findings.iter().find(|f| f.kind == FindingKind::MissingFace);
    let edges = hole.ok_or("a hole")?.edges();
    let around: Vec<Feature> = edges.iter().map(|e| Feature::Edge(*e)).collect();
    let part = editor.model().fetch(&around, 0, 100)?;
    println!(
        "the hole has {} edges between {} faces",
        edges.len(),
        part.context.len()
    );

    println!("closing it with a flat face");
    let close = Operation::Close {
        faces: Vec::new(),
        edges: edges.clone(),
    };
    let closed = stage(&editor, close)?;
    std::fs::write(dir.join("housing-closed.step"), &**closed.model().bytes())?;

    println!("sewing in the face of another file instead; the first candidate is dropped");
    drop(closed);
    let whole = solid::housing(true, &[]);
    let donor = Model::read(whole.step.clone().into_bytes(), ModelFormat::Step)?;
    let face = donor.step_of(&[Feature::Face(whole.side)])?;
    std::fs::write(dir.join("side.step"), &face)?;
    let patch = Operation::Patch {
        faces: Vec::new(),
        edges,
        with: Geometry {
            step: Arc::new(face),
            mm_per_unit: 1.0,
            frame: Frame::Model,
        },
    };
    let candidate = stage(&editor, patch)?;
    let accepted = editor.accept(candidate)?;
    std::fs::write(dir.join("housing-sewn.step"), &*accepted.bytes)?;
    println!("active now: revision {}", accepted.revision);

    println!("and back to the first file, as a whole");
    let back = Operation::ReplaceModel {
        bytes: Arc::new(broken.into_bytes()),
        format: ModelFormat::Step,
    };
    // A solid with a hole does not pass the checks, so the good model stays.
    let candidate = stage(&editor, back)?;
    if let Err(why) = editor.accept(candidate) {
        println!("refused: {why}");
    }
    let whole = Operation::ReplaceModel {
        bytes: Arc::new(whole.step.into_bytes()),
        format: ModelFormat::Step,
    };
    println!("the whole housing as its author made it");
    let candidate = stage(&editor, whole)?;
    editor.accept(candidate)?;
    Ok(())
}

fn split(dir: &Path) -> Result<(), Box<dyn Error>> {
    let fused = solid::sealed();
    std::fs::write(dir.join("sealed-before.step"), &fused.step)?;
    let mut editor = Editor::open(fused.step.into_bytes(), ModelFormat::Step)?;
    println!("a plate and its seal in one solid");
    list(editor.model())?;
    let source = editor.model().source().ok_or("exact geometry")?;
    // The seal stands on the plate at 4 mm, away from the outer edge.
    let edges = source.edges().iter().filter(|(_, e)| {
        let meets = |p: &[f64; 3]| (p[2] - 4.0).abs() < 1e-6 && p[0] > 1.0 && p[0] < 29.0;
        e.ends.iter().all(meets)
    });
    let split = Operation::Split {
        body: fused.body,
        edges: edges.map(|(id, _)| *id).collect(),
        names: vec![
            (fused.floor, "plate".to_owned()),
            (fused.seal, "seal".to_owned()),
        ],
    };
    println!("splitting it where they meet");
    let candidate = stage(&editor, split)?;
    let accepted = editor.accept(candidate)?;
    println!("  {:?}", accepted.mapping.get(Feature::Body(fused.body)));
    list(editor.model())?;
    let text = std::str::from_utf8(&accepted.bytes)?;
    let parts = pcb_scene3d::step::parts(text).ok_or("parts")?;
    let seal = parts.iter().find(|p| p.name == "seal").ok_or("a seal")?;
    let black = [0.03, 0.03, 0.03, 1.0];
    let colored = pcb_scene3d::step::recolor(text, &[(seal, black)]).ok_or("a colour")?;
    std::fs::write(dir.join("sealed-after.step"), colored)?;
    Ok(())
}
