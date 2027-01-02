//! IGES models: read, and written as STEP.
//!
//! An IGES file (`.igs`, `.iges`) holds exact curves and surfaces, as a STEP file does, but most have a
//! loose face for each side of a part. [`to_step`] keeps the geometry, joins the faces into solids and
//! writes them as a STEP file, which everything that takes STEP models can use: KiCad, Altium
//! Designer, and the rest of this crate.
//!
//! ```no_run
//! let igs = std::fs::read("connector.igs")?;
//! let made = pcb_scene3d::iges::to_step(&igs)?;
//! std::fs::write("connector.step", &made.step)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Specification: [IGES](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/IGES.md).

pub(crate) mod curve;
pub(crate) mod entities;
mod orient;
mod records;
pub(crate) mod sew;
mod spline;
pub(crate) mod surface;
pub(crate) mod write;

use std::collections::{BTreeMap, HashMap};

use crate::archive::unpacked;
use crate::gzip::MAX_INFLATED;
use crate::loaders::ModelError;
use crate::math::{cross, distance, dot, sub};
use records::File;
use write::{Body, Entities, Part};

type Vec3 = [f64; 3];

/// A STEP file made from an IGES file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Converted {
    /// The STEP file, AP214 in millimetres.
    pub step: String,
    /// How many closed solids it has.
    pub solids: usize,
    /// How many open surfaces it has: faces that do not enclose anything, or whose edges do not meet.
    pub sheets: usize,
    /// What the IGES file shows and the STEP file does not have.
    pub left_out: Vec<LeftOut>,
}

/// Entities of one kind that were left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LeftOut {
    /// The entity type number, such as 144 for a trimmed surface.
    pub kind: i64,
    /// The form number.
    pub form: i64,
    /// How many of them.
    pub count: usize,
}

/// What a converted file says of itself.
const ABOUT: &str = "Converted from IGES";

/// Makes a STEP file of an IGES file, or of a compressed one.
///
/// # Errors
///
/// Why there is no model in the file. A file with curves alone gives [`ModelError::Empty`].
pub fn to_step(bytes: &[u8]) -> Result<Converted, ModelError> {
    let file = File::read(&unpacked(bytes)?)?;
    let mut model = entities::read(&file)?;
    for face in &mut model.faces {
        orient::orient(face);
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, face) in model.faces.iter().enumerate() {
        groups.entry(face.group).or_default().push(i);
    }
    let mut bodies: Vec<Body> = Vec::new();
    // The body of each solid that can have hollows.
    let mut bodies_of: HashMap<usize, usize> = HashMap::new();
    let (groups, faces): (Vec<_>, Vec<_>) = groups.into_iter().unzip();
    for (group, shells) in groups.into_iter().zip(sew::sew(&model.faces, &faces)) {
        let group = &model.groups[group];
        let is_whole = shells.len() == 1 && shells.iter().all(|s| s.is_closed);
        let mut parts = shells.into_iter().map(|shell| Part {
            shell,
            is_inside_out: false,
        });
        if group.is_void
            && is_whole
            && let Some(body) = group.solid.and_then(|s| bodies_of.get(&s))
        {
            bodies[*body].voids.extend(parts);
            continue;
        }
        if let Some(solid) = group.solid.filter(|_| is_whole) {
            bodies_of.insert(solid, bodies.len());
        }
        bodies.extend(parts.by_ref().map(|outer| Body {
            name: group.name.clone(),
            outer,
            voids: Vec::new(),
        }));
    }
    if bodies.is_empty() {
        return Err(ModelError::Empty);
    }
    let has_hollows = bodies.iter().any(|b| !b.voids.is_empty());
    let write = |bodies: &[Body], is_apart| {
        let mut out = Entities::default();
        let (name, faces) = (&model.name, &model.faces);
        let written = write::write(&mut out, name, bodies, faces, is_apart, MAX_INFLATED);
        let written = written.map(|w| (out.file(&model.name, ABOUT), w.parts));
        written.ok_or(ModelError::TooLarge("uncompressed size"))
    };
    let (mut step, part_of) = write(&bodies, has_hollows)?;
    // Which side of a shell is out shows in its volume.
    let volumes = volumes(&step, &part_of)?;
    let mut is_turned = false;
    let parts = bodies
        .iter_mut()
        .flat_map(|b| std::iter::once(&mut b.outer).chain(&mut b.voids));
    for (i, part) in parts.enumerate() {
        // The shell of a hollow looks outward too. The solid takes it the other way around.
        part.is_inside_out = volumes.get(&i).is_some_and(|volume| *volume < 0.0);
        is_turned |= part.is_inside_out;
    }
    if is_turned || has_hollows {
        (step, _) = write(&bodies, false)?;
    }
    let solids = bodies.iter().filter(|b| b.outer.shell.is_closed).count();
    Ok(Converted {
        step,
        solids,
        sheets: bodies.len() - solids,
        left_out: model.left_out,
    })
}

/// The volume inside each part of a file, below 0 where its faces look inward. The sign means something for
/// a part with gaps too, unless they are large. `part_of` has the part of each face. The parts come from
/// [`parts`](crate::step::parts()), so that a program with a reader in a process of its own reads this file
/// there as well.
fn volumes(step: &str, part_of: &HashMap<u64, usize>) -> Result<HashMap<usize, f64>, ModelError> {
    let parts = match crate::step::parts(step.as_bytes()) {
        Err(ModelError::Empty) => Vec::new(),
        parts => parts?,
    };
    let mut out = HashMap::new();
    for part in parts {
        let own = part.faces.first().and_then(|face| part_of.get(face));
        let Some(own) = own else {
            continue;
        };
        let mesh = &part.mesh;
        let at = |i: u32| mesh.positions[i as usize].map(f64::from);
        // From a point of the part, for less rounding.
        let (from, volume) = out.entry(*own).or_insert_with(|| {
            let first = mesh.indices.first().map_or([0.0; 3], |i| at(*i));
            (first, 0.0)
        });
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| sub(at(i), *from));
            *volume += dot(a, cross(b, c)) / 6.0;
        }
    }
    Ok(out
        .into_iter()
        .map(|(i, (_, volume))| (i, volume))
        .collect())
}
