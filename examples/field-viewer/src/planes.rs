//! The cut and the plane with values that a state asks for.

use std::sync::Arc;

use ecad_egui::scene3d::Scene3dData;
use ecad_egui::{Clip, FieldPlane};
use ecad_field::{
    ColorScale, Cycle, FieldError, Grid2, Plane, PlaneStack, Reading, Samples, TimeSign, V3,
    Volume, VolumeHit,
};

use crate::fields::{FRAMES, Field};
use crate::heatmap::{info, read};
use crate::state::{Cuts, Sampled, Source, State};

/// Samples along the longer side of a plane.
const SAMPLES: usize = 384;
/// The heights of the layers of [`Source::Layers`]: the faces and the middle of the board, and
/// some above it.
const HEIGHTS: [f64; 6] = [-0.8, 0.0, 0.8, 1.4, 2.2, 3.4];
/// Millimetres between two samples of a layer.
const STEP: f64 = 0.1;

/// The cut of `state`.
pub fn clip(scene: &Scene3dData, state: &State) -> Result<Option<Clip>, FieldError> {
    let Some(cut) = &state.cut else {
        return Ok(None);
    };
    let plane = cut.plane()?;
    let clip = match state.slab {
        Some(thickness) => Clip::slab(plane, thickness)?,
        None => Clip::new(plane),
    };
    Ok(Some(match state.cuts {
        Cuts::All => clip,
        Cuts::Lid => {
            let lid = scene.meshes.iter().filter(|m| &*m.name == "lid");
            clip.only(lid.map(|m| m.id))
        }
    }))
}

/// A field that is asked for one point at a time.
#[derive(Debug)]
struct Formula {
    field: Field,
    frame: usize,
    gaps: bool,
    bounds: [V3; 2],
}

impl Volume<f32> for Formula {
    fn bounds(&self) -> [V3; 2] {
        self.bounds
    }

    fn sample(&self, p: V3) -> VolumeHit {
        VolumeHit {
            reading: read(self.field, self.frame, self.gaps, p),
            sample: None,
            interpolated: false,
        }
    }

    fn spacing(&self, _: V3) -> f64 {
        STEP / 2.0
    }
}

/// The values that planes are cut from. `None` without a plane or a field.
pub fn volume(
    scene: &Scene3dData,
    state: &State,
) -> Result<Option<Arc<dyn Volume<f32>>>, FieldError> {
    let (Some(field), true) = (state.field, state.plane != Sampled::Off) else {
        return Ok(None);
    };
    let (lo, hi) = scene.bounds;
    let bounds = [
        lo.map(|v| f64::from(v) - 1.0),
        hi.map(|v| f64::from(v) + 1.0),
    ];
    let (gaps, frame) = (state.gaps, state.frame);
    if state.source == Source::Formula {
        let volume: Arc<dyn Volume<f32>> = Arc::new(Formula {
            field,
            frame,
            gaps,
            bounds,
        });
        return Ok(Some(volume));
    }
    let [from, to] = bounds.map(|[x, y, _]| [x, y]);
    let count = [0, 1].map(|k| ((to[k] - from[k]) / STEP).ceil() as usize + 1);
    let layers = HEIGHTS.map(|z| {
        let plane = Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0])?;
        Grid2::over(&plane, from, to, count, |p| -> Reading {
            read(field, frame, gaps, p)
        })
    });
    let layers = layers.into_iter().collect::<Result<Vec<_>, _>>()?;
    // The widest gap between two of the heights is bridged.
    let stack = PlaneStack::new(layers, 0.005)?.with_max_gap(1.3)?;
    let volume: Arc<dyn Volume<f32>> = Arc::new(stack);
    Ok(Some(volume))
}

/// The plane of `state` over a whole turn of a field that swings, from its values at 0 and 90 degrees.
/// `None` for a field that does not, and where [`plane`] is.
pub fn swinging(
    scene: &Scene3dData,
    state: &State,
    scale: &ColorScale,
) -> Result<Option<Grid2>, FieldError> {
    if !matches!(state.field, Some(Field::Wave | Field::Echo)) {
        return Ok(None);
    }
    let mut parts = Vec::new();
    for frame in [0, FRAMES / 4] {
        let of = State {
            frame,
            ..state.clone()
        };
        let Some(volume) = volume(scene, &of)? else {
            return Ok(None);
        };
        let made = plane(scene, &of, &volume, scale)?;
        let Some(grid) = made.as_ref().and_then(FieldPlane::samples) else {
            return Ok(None);
        };
        parts.push(Arc::clone(grid));
    }
    let [with_cos, with_sin] = &parts[..] else {
        return Ok(None);
    };
    let pairs = with_cos.samples().iter().zip(with_sin.samples().iter());
    let swings = pairs.map(|(a, b)| match (a, b) {
        (Reading::Value(a), Reading::Value(b)) => Reading::Value([a, b]),
        (Reading::None(why), _) | (_, Reading::None(why)) => Reading::None(why),
    });
    let cycle = Cycle::number(&Samples::from_readings(swings), TimeSign::Minus);
    with_cos.with_samples(cycle.at(0.0)).map(Some)
}

/// The plane with values of `state`. `None` where the volume does not reach it.
pub fn plane(
    scene: &Scene3dData,
    state: &State,
    volume: &Arc<dyn Volume<f32>>,
    scale: &ColorScale,
) -> Result<Option<FieldPlane>, FieldError> {
    let (Some(field), Some(section)) = (state.field, state.section()) else {
        return Ok(None);
    };
    let plane = section.plane()?;
    FieldPlane::slice(
        scene,
        info(field, state.frame),
        scale.clone(),
        volume,
        &plane,
        SAMPLES,
        &|| true,
    )
}
