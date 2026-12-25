//! The formulas put on the surfaces of the scene, as a host puts its results there.

use ecad_egui::field::{FieldLayer, Sampler};
use ecad_egui::scene3d::{CpuMesh, Scene3dData};
use ecad_field::{
    ColorScale, Cycle, FieldError, FieldInfo, Mapping, Reading, Samples, TimeSign, V3, Validity,
};

use crate::fields::{Field, FieldValue, HEAT, OTHER_PAD, PAD, amplitude, frame};
use crate::state::{Covered, State};

/// Where the formulas are asked: 513 samples along the board, and 0.25 mm apart on bodies.
#[must_use]
pub fn sampler() -> Sampler {
    Sampler::new(513, 0.25)
}

/// The number that colours the surface: the length of a vector, and for a phasor the length of its
/// real part.
fn number(value: FieldValue) -> f64 {
    let length = |v: V3| ecad_field::geometry::length(v);
    match value {
        FieldValue::Scalar(v) => v,
        FieldValue::Vector(v) => length(v),
        FieldValue::Phasor(v) => length(v.map(|[re, _]| re)),
    }
}

/// Why a point has no value: the three places where `gaps` takes it away, and one more for the echo.
fn gap(field: Field, gaps: bool, p: V3) -> Option<Validity> {
    let near = |x: f64, y: f64| (p[0] - x).hypot(p[1] - y) < 1.6;
    if !gaps {
        None
    } else if near(3.5, -4.0) || (field == Field::Echo && near(-3.5, -3.0)) {
        Some(Validity::Masked)
    } else if near(-1.5, 2.0) {
        Some(Validity::Missing)
    } else if near(-6.5, -1.5) {
        Some(Validity::NotFinite)
    } else {
        None
    }
}

/// The value at a point in a frame, or none in the places where `gaps` takes it away.
pub(crate) fn read(field: Field, frame: usize, gaps: bool, p: V3) -> Reading {
    match gap(field, gaps, p) {
        Some(why) => Reading::None(why),
        None => Reading::Value(number(field.at(p, frame)) as f32),
    }
}

/// The values of the state's field at points. Of a wave the moment of its cycle, so that the layer of
/// one frame has what every other needs.
fn samples(field: Field, state: &State, points: impl Iterator<Item = V3>) -> Samples {
    let phase = amplitude(field, [0.0; 3]).and(frame(state.frame).phase);
    let Some(phase) = phase else {
        return Samples::from_readings(points.map(|p| read(field, state.frame, state.gaps, p)));
    };
    let swings = points.map(|p| match gap(field, state.gaps, p) {
        Some(why) => Reading::None(why),
        None => Reading::Value(amplitude(field, p).unwrap_or_default().map(|v| v as f32)),
    });
    Cycle::number(&Samples::from_readings(swings), TimeSign::Minus).at(phase)
}

/// The scale of a field over `stats`, or over the bounds the state asks for.
fn scale(field: Field, state: &State, stats: &ecad_field::Stats) -> Result<ColorScale, FieldError> {
    let scale = match (field, state.range) {
        (Field::Phase, _) => ColorScale::cyclic(-180.0, 360.0)?,
        (Field::Wave | Field::Echo, range) => {
            let limit = range.map(|[lo, hi]| hi.abs().max(lo.abs()));
            match limit {
                Some(limit) => ColorScale::symmetric(limit)?,
                None => {
                    ColorScale::automatic(Mapping::Symmetric, stats)?.ok_or(FieldError::Range)?
                }
            }
        }
        (Field::Signed, None) => ColorScale::symmetric(1.0)?,
        (_, Some([lo, hi])) => ColorScale::linear(lo, hi)?,
        (_, None) => ColorScale::automatic(Mapping::Linear, stats)?.ok_or(FieldError::Range)?,
    };
    let (lo, hi) = scale.range();
    let interval = match field {
        // A whole number of lines in a turn.
        Field::Phase => 45.0,
        _ => round_step((hi - lo) / 12.0),
    };
    scale
        .with_unit(field.unit().unwrap_or_default())
        .with_isolines(state.isolines.then_some(interval))
}

/// 1, 2 or 5 times a power of ten, at least `v`.
fn round_step(v: f32) -> f32 {
    let power = 10_f32.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .map(|k| k * power)
        .into_iter()
        .find(|s| *s >= v)
        .unwrap_or(10.0 * power)
}

fn covers(state: &State, mesh: &CpuMesh) -> bool {
    let layer = mesh.requires_layer().or_else(|| mesh.layer_id());
    match state.on {
        // The faces of the laminate are under the mask, and have vertices at the outline and the
        // holes only: too few for a field that bends.
        Covered::All => &*mesh.name != "board_faces",
        Covered::Top => layer == Some("top_copper"),
        Covered::Nothing => false,
        Covered::Copper => layer.is_some_and(|l| l == "vias" || l.ends_with("_copper")),
    }
}

/// What a host tells of a field.
pub(crate) fn info(field: Field, frame: usize) -> FieldInfo {
    FieldInfo {
        id: field.key().into(),
        name: field.label().into(),
        unit: field.unit().unwrap_or_default().into(),
        frame: field.frames().get(frame).copied().unwrap_or_default(),
    }
}

/// The values of a few thousand points all over the scene. The scale of a plane that is the only
/// thing with values follows from them, and so stays as the plane moves.
fn everywhere(scene: &Scene3dData, field: Field, frame: usize) -> ecad_field::Stats {
    const SIDE: u16 = 16;
    let (lo, hi) = scene.bounds;
    let at = |k: usize, i: u16| {
        f64::from(lo[k]) + f64::from(hi[k] - lo[k]) * f64::from(i) / f64::from(SIDE)
    };
    let points =
        (0..=SIDE).flat_map(|x| (0..=SIDE).flat_map(move |y| (0..=SIDE).map(move |z| [x, y, z])));
    // The peaks lie between those.
    let points =
        (points.map(|[x, y, z]| [at(0, x), at(1, y), at(2, z)])).chain([PAD, OTHER_PAD, [0.0; 3]]);
    let points = points.chain(HEAT.map(|(at, ..)| at));
    let values = points.map(|p| read(field, frame, false, p));
    ecad_field::Stats::of(values)
}

/// The largest number of a wave and its echo in any frame, for the one scale they all have.
pub fn limit_of_all_frames(scene: &Scene3dData) -> Option<f32> {
    let each = [Field::Wave, Field::Echo].map(|f| {
        let frames = (0..f.frames().len()).map(|i| everywhere(scene, f, i));
        frames.reduce(ecad_field::Stats::union)
    });
    let all = each
        .into_iter()
        .flatten()
        .reduce(ecad_field::Stats::union)?;
    all.range(Mapping::Symmetric).map(|(_, limit)| limit)
}

/// The field of `state` on the surfaces it asks for. `None` without a field.
///
/// What lies flat on a face of the board gets a grid at that height, because a field can bend
/// within one large triangle. The sides of bodies are divided for the same reason.
///
/// # Errors
/// [`FieldError`] when the samples do not fit the scene, which would be a mistake here.
pub fn heatmap(
    scene: &Scene3dData,
    state: &State,
    sampler: &Sampler,
) -> Result<Option<FieldLayer>, FieldError> {
    let Some(field) = state.field else {
        return Ok(None);
    };
    let mut layer = FieldLayer::new(
        scene,
        info(field, state.frame),
        ColorScale::linear(0.0, 1.0)?,
    );
    let meshes = scene.meshes.iter().filter(|m| covers(state, m));
    let values = |points: &mut dyn ExactSizeIterator<Item = V3>| samples(field, state, points);
    sampler.put(&mut layer, scene, meshes.map(|m| m.id), values)?;
    let stats = match state.on {
        Covered::Nothing => everywhere(scene, field, state.frame),
        Covered::Copper | Covered::Top | Covered::All => layer.stats(),
    };
    let scale = scale(field, state, &stats)?;
    Ok(Some(layer.with_scale(scale)))
}
