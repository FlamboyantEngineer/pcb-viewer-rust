//! The formulas put on the surfaces of the scene, as a host puts its results there.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use ecad_egui::field::{FieldLayer, FineSurface};
use ecad_egui::scene3d::{CpuMesh, MeshId, Scene3dData};
use ecad_field::geometry::add;
use ecad_field::{
    ColorScale, Cycle, FieldError, FieldInfo, Grid2, Mapping, Plane, Reading, Samples, TimeSign,
    V3, Validity,
};

use crate::fields::{Field, FieldValue, HEAT, OTHER_PAD, PAD, amplitude, frame};
use crate::state::{Covered, State};

/// Samples along the longer side of the board.
const SAMPLES: f64 = 512.0;
/// How far a surface may lie from the grid of its side: copper and its coating are within it.
const REACH: f64 = 0.12;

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

/// Millimetres between values on the sides of bodies.
const STEP: f64 = 0.25;

/// The bodies with their large triangles divided, made once for all frames.
#[derive(Debug, Clone, Default)]
pub struct Bodies(Arc<Mutex<Divided>>);

/// By the revision of the scene and the mesh. `None` for one that needs no dividing.
type Divided = HashMap<(u64, MeshId), Option<FineSurface>>;

impl Bodies {
    /// `None` when the triangles of the mesh are small enough.
    fn of(&self, scene: &Scene3dData, id: MeshId) -> Result<Option<FineSurface>, FieldError> {
        let key = (scene.revision(), id);
        // A thread that failed leaves whole entries.
        let mut made = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(fine) = made.get(&key) {
            return Ok(fine.clone());
        }
        let fine = Some(FineSurface::of(scene, id, STEP)?).filter(FineSurface::is_divided);
        made.insert(key, fine.clone());
        Ok(fine)
    }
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
    bodies: &Bodies,
) -> Result<Option<FieldLayer>, FieldError> {
    let Some(field) = state.field else {
        return Ok(None);
    };
    let mut layer = FieldLayer::new(
        scene,
        info(field, state.frame),
        ColorScale::linear(0.0, 1.0)?,
    );
    let half = f64::from(scene.thickness) / 2.0;
    let grids = [half, -half].map(|z| grid(scene, field, state, z));
    let [top, bottom] = grids;
    let grids = [Arc::new(top?), Arc::new(bottom?)];
    for mesh in scene.meshes.iter().filter(|m| covers(state, m)) {
        let side = (mesh.id.component.is_none())
            .then(|| [half, -half].iter().position(|z| lies_at(mesh, *z)))
            .flatten();
        if let Some(side) = side {
            layer.on_grid(scene, mesh.id, &grids[side], REACH)?;
        } else if let Some(fine) = bodies.of(scene, mesh.id)? {
            layer.on_fine(scene, &fine, samples(field, state, fine.points()))?;
        } else {
            let place = mesh.transform.map(f64::from);
            let place = ecad_field::Transform::new(place)?;
            let points = mesh.positions().map(|p| place.point(p.map(f64::from)));
            layer.on_vertices(scene, mesh.id, samples(field, state, points))?;
        }
    }
    let stats = match state.on {
        Covered::Nothing => everywhere(scene, field, state.frame),
        Covered::Copper | Covered::Top | Covered::All => layer.stats(),
    };
    let scale = scale(field, state, &stats)?;
    Ok(Some(layer.with_scale(scale)))
}

/// Whether all of a mesh is in reach of a grid at height `z`.
fn lies_at(mesh: &CpuMesh, z: f64) -> bool {
    [mesh.bounds.0[2], mesh.bounds.1[2]]
        .iter()
        .all(|v| (f64::from(*v) - z).abs() < REACH)
}

fn grid(scene: &Scene3dData, field: Field, state: &State, z: f64) -> Result<Grid2, FieldError> {
    let board = scene.meshes.iter().filter(|m| m.id.component.is_none());
    let (lo, hi) = board.map(|m| m.bounds).fold(
        ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
        |(lo, hi), (a, b)| {
            let least = std::array::from_fn(|i| f32::min(lo[i], a[i]));
            (least, std::array::from_fn(|i| f32::max(hi[i], b[i])))
        },
    );
    let size = [f64::from(hi[0] - lo[0]), f64::from(hi[1] - lo[1])];
    let step = size[0].max(size[1]) / SAMPLES;
    let plane = Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0])?;
    let from = [f64::from(lo[0]), f64::from(lo[1])];
    let to = add([from[0], from[1], 0.0], [size[0], size[1], 0.0]);
    let count = size.map(|s| (s / step).ceil() as usize + 1);
    // Where the points are, before what is there.
    let points = Grid2::over(&plane, from, [to[0], to[1]], count, |_| {
        Reading::Value(0.0_f32)
    })?;
    let [across, along] = count;
    let at = (0..along).flat_map(|j| (0..across).map(move |i| [i, j]));
    let at = at.map(|[i, j]| points.position(i, j));
    points.with_samples(samples(field, state, at))
}
