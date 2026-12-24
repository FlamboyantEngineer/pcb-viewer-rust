//! Arrows and lines of the formulas, as a host makes them from its results.

use std::sync::Arc;

use ecad_egui::field::vectors::{LineStyle, Quantity, VectorLayer, VectorPaint};
use ecad_egui::review;
use ecad_egui::scene3d::Scene3dData;
use ecad_field::arrows::{ArrowLength, ArrowStyle, at_points, on_grid};
use ecad_field::geometry::{add, cross, length, scaled, sub, unit};
use ecad_field::phasor::{Phasor, TimeSign, instant};
use ecad_field::trace::{FnSource, Origin, TraceJob, from_fn, grid_seeds, line_seeds, plane_seeds};
use ecad_field::{
    Basis, ColorScale, FieldError, FieldInfo, FrameId, Grid2, Plane, Reading, Samples, SnapshotKey,
    StreamLines, Tracing, V3, Validity,
};
use ecad_model::layer::Side;

use crate::fields::{OTHER_PAD, PAD, current, poles, power, rotating, swirl};
use crate::state::State;

/// A formula with a vector, and what arrows or lines of it lie on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorField {
    /// [`swirl`] on the copper of the side looked at. Its lines are circles above it.
    Swirl,
    /// [`rotating`] at the phase of the state, on the copper.
    Rotating,
    /// [`current`] in the copper, given along the axes of its surface.
    Current,
    /// [`power`] on an upright slice through pad U1.9.
    Power,
    /// [`poles`] around the board.
    Poles,
    /// A path that a host brings, from U1.9 to C3.1. It has no arrows.
    Path,
}

/// Where lines start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seeds {
    /// Around the probe, which a click places.
    Click,
    /// Along a line from pad C3.1 past U1.9.
    Line,
    /// On a level plane.
    Plane,
    /// At samples on the copper.
    Copper,
}

/// How long arrows are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Length {
    /// All the same.
    Direction,
    /// By the magnitude.
    Proportional,
    /// By its logarithm.
    Log,
}

impl VectorField {
    /// Every one, in the order of the menu.
    pub const ALL: [Self; 6] = [
        Self::Swirl,
        Self::Rotating,
        Self::Current,
        Self::Power,
        Self::Poles,
        Self::Path,
    ];

    /// The name in a [`State`].
    pub fn key(self) -> &'static str {
        match self {
            Self::Swirl => "swirl",
            Self::Rotating => "rotating",
            Self::Current => "current",
            Self::Power => "power",
            Self::Poles => "poles",
            Self::Path => "path",
        }
    }

    /// The name in the window.
    pub fn label(self) -> &'static str {
        match self {
            Self::Swirl => "Vector (-y, x, 0)",
            Self::Rotating => "Rotating phasor",
            Self::Current => "Current around the middle",
            Self::Power => "Beam along x",
            Self::Poles => "Poles at U1.9 and C3.1",
            Self::Path => "U1.9 to C3.1",
        }
    }

    /// The frame shown: only the phasor changes with the phase.
    fn frame(self, state: &State) -> FrameId {
        FrameId {
            phase: (self == Self::Rotating).then_some(f64::from(state.phase)),
            ..FrameId::default()
        }
    }

    /// What is shown now. The formulas never change, so their place in the list names them.
    pub fn now(self, state: &State) -> SnapshotKey {
        SnapshotKey {
            field: self as u64 + 1,
            frame: self.frame(state),
        }
    }

    fn info(self, state: &State) -> FieldInfo {
        FieldInfo {
            id: self.key().into(),
            name: self.label().into(),
            unit: if self == Self::Swirl { "mm" } else { "" }.into(),
            frame: self.frame(state),
        }
    }

    /// The vector at a scene point at the phase of the state.
    fn at(self, p: V3, phase: f64) -> Reading<[f32; 3]> {
        let v = match self {
            Self::Swirl => swirl(p),
            Self::Rotating => return turned(&[p], phase).get(0),
            Self::Current => current(p),
            Self::Power => power(p),
            Self::Poles => match poles(p) {
                Some(v) => v,
                None => return Reading::None(Validity::Masked),
            },
            Self::Path => return Reading::None(Validity::Missing),
        };
        Reading::Value(v.map(|v| v as f32))
    }
}

/// The phasor at some points, then its real vectors at a moment.
fn turned(points: &[V3], phase: f64) -> Samples<[f32; 3]> {
    let phasors: Vec<Phasor> = points
        .iter()
        .map(|p| rotating(*p).map(|c| c.map(|v| v as f32)))
        .collect();
    instant(&Samples::new(phasors), TimeSign::Plus, phase)
}

/// Where the copper of one side is, as cells of a raster of its triangles.
#[derive(Debug, Clone)]
pub struct Copper {
    low: [f64; 2],
    size: [usize; 2],
    cells: Vec<bool>,
    /// Height of its outer face.
    z: f64,
    meshes: Vec<ecad_egui::MeshId>,
}

/// Width of a cell in millimetres.
const CELL: f64 = 0.05;

impl Copper {
    /// The copper of `side`. Holes and clearances are open.
    pub fn of(scene: &Scene3dData, side: Side) -> Self {
        let layer = match side {
            Side::Top => "top_copper",
            Side::Bottom => "bottom_copper",
        };
        let meshes = || scene.meshes.iter().filter(|m| m.layer_id() == Some(layer));
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let mut z = 0.0_f64;
        for m in meshes() {
            for k in 0..2 {
                low[k] = low[k].min(m.bounds.0[k].into());
                high[k] = high[k].max(m.bounds.1[k].into());
            }
            let faces = [m.bounds.0[2], m.bounds.1[2]].map(f64::from);
            z = faces
                .into_iter()
                .fold(z, |z, f| if f.abs() > z.abs() { f } else { z });
        }
        let size = [0, 1].map(|k| ((high[k] - low[k]).max(0.0) / CELL).ceil() as usize + 1);
        let mut copper = Self {
            low,
            size,
            cells: vec![false; size[0] * size[1]],
            z,
            meshes: meshes().map(|m| m.id).collect(),
        };
        for m in meshes() {
            let corners: Vec<_> = m.positions().map(|p| [p[0], p[1]].map(f64::from)).collect();
            for t in m.indices.as_chunks::<3>().0 {
                copper.fill(t.map(|i| corners[i as usize]));
            }
        }
        copper
    }

    /// Marks the cells whose middle is in a triangle seen from above.
    fn fill(&mut self, [a, b, c]: [[f64; 2]; 3]) {
        let side = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
        };
        if side(a, b, c).abs() < 1e-12 {
            return;
        }
        let range = |k: usize| {
            let ends = [a[k], b[k], c[k]];
            let least = ends.into_iter().fold(f64::INFINITY, f64::min);
            let most = ends.into_iter().fold(f64::NEG_INFINITY, f64::max);
            let cell = |v: f64| ((v - self.low[k]) / CELL).max(0.0) as usize;
            cell(least)..(cell(most) + 1).min(self.size[k])
        };
        let (columns, rows) = (range(0), range(1));
        for j in rows {
            for i in columns.clone() {
                let p = [
                    self.low[0] + (i as f64 + 0.5) * CELL,
                    self.low[1] + (j as f64 + 0.5) * CELL,
                ];
                let signs = [side(a, b, p), side(b, c, p), side(c, a, p)];
                if signs.iter().all(|s| *s >= 0.0) || signs.iter().all(|s| *s <= 0.0) {
                    self.cells[j * self.size[0] + i] = true;
                }
            }
        }
    }

    /// Whether there is copper at a point, whatever its height.
    pub fn has(&self, p: V3) -> bool {
        let at = [0, 1].map(|k| (p[k] - self.low[k]) / CELL);
        let inside = [0, 1].map(|k| at[k] >= 0.0 && at[k] < self.size[k] as f64);
        inside == [true; 2] && self.cells[at[1] as usize * self.size[0] + at[0] as usize]
    }

    /// The face as a plane that looks away from the board.
    fn plane(&self) -> Result<Plane, FieldError> {
        Plane::across([0.0, 0.0, self.z], [0.0, 0.0, self.z.signum()])
    }

    /// `f` on the face, every `step` millimetres. There is no value beside the copper.
    fn sheet(
        &self,
        step: f64,
        f: impl Fn(V3) -> Reading<[f32; 3]>,
    ) -> Result<Grid2<[f32; 3]>, FieldError> {
        let plane = self.plane()?;
        let far = [0, 1].map(|k| self.low[k] + self.size[k] as f64 * CELL);
        let ends = [self.low, far].map(|[x, y]| plane.project([x, y, self.z]));
        let from = [0, 1].map(|k| ends[0][k].min(ends[1][k]));
        let to = [0, 1].map(|k| ends[0][k].max(ends[1][k]));
        let count = [0, 1].map(|k| ((to[k] - from[k]) / step).ceil() as usize + 1);
        let to = [0, 1].map(|k| from[k] + (count[k] - 1) as f64 * step);
        Grid2::over(&plane, from, to, count, |p| {
            if self.has(p) {
                f(p)
            } else {
                Reading::None(Validity::Masked)
            }
        })
    }
}

/// The colours of a magnitude, the same at every phase and for arrows and lines: by decades for the
/// poles, whose field is strong beside them.
fn scale(field: VectorField) -> Result<ColorScale, FieldError> {
    let scale = match field {
        VectorField::Poles => ColorScale::log(0.005, 7.0)?,
        VectorField::Swirl => ColorScale::linear(0.0, 17.0)?,
        VectorField::Rotating => ColorScale::linear(0.0, 1.5)?,
        VectorField::Current | VectorField::Power | VectorField::Path => {
            ColorScale::linear(0.0, 1.0)?
        }
    };
    let unit = if field == VectorField::Swirl {
        "mm"
    } else {
        ""
    };
    Ok(scale.with_unit(unit))
}

/// Samples of the copper lie this far apart, millimetres.
const SHEET: f64 = 0.25;

/// The arrows the state asks for.
///
/// # Errors
/// [`FieldError`] when a formula gives numbers that cannot be used, which would be a mistake here.
pub fn arrows(
    scene: &Scene3dData,
    copper: &Copper,
    state: &State,
) -> Result<Option<VectorLayer>, FieldError> {
    let Some(field) = state.arrows.filter(|f| *f != VectorField::Path) else {
        return Ok(None);
    };
    let phase = f64::from(state.phase);
    let (longest, spacing) = (f64::from(state.spacing) * 0.95, f64::from(state.spacing));
    let strongest = match field {
        VectorField::Swirl => 12.0,
        VectorField::Poles => 5.0,
        _ => 1.0,
    };
    let length = match state.length {
        Length::Direction => ArrowLength::Direction,
        Length::Proportional => ArrowLength::Proportional {
            mm_per_unit: longest / strongest,
        },
        Length::Log => ArrowLength::Log {
            lowest: strongest as f32 / 100.0,
            highest: strongest as f32,
        },
    };
    let style = ArrowStyle::new(length, longest, spacing);
    let at = |p| field.at(p, phase);
    let mut on = Vec::new();
    let mut quantity = Quantity::Field;
    let made = match field {
        VectorField::Swirl | VectorField::Rotating => {
            on.clone_from(&copper.meshes);
            let sheet = copper.sheet(SHEET, at)?;
            on_grid(&sheet, &Basis::World, &style, None)?
        }
        VectorField::Current => {
            on.clone_from(&copper.meshes);
            quantity = Quantity::SurfaceCurrent;
            // As a solver gives a surface current: along the axes of the surface, not the scene.
            let plane = copper.plane()?;
            let sheet = copper.sheet(SHEET, |p| {
                let v = current(p);
                let along = |axis: V3| ecad_field::geometry::dot(v, axis) as f32;
                Reading::Value([along(plane.u()), along(plane.v()), 0.0])
            })?;
            let made = on_grid(&sheet, &Basis::of_plane(&plane)?, &style, Some(0.0))?;
            made.within(|p| copper.has(p))
        }
        VectorField::Power => {
            quantity = Quantity::PowerFlow;
            let slice = Plane::with_u([0.0, PAD[1], 0.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0])?;
            let slice = Grid2::over(&slice, [-11.0, 1.2], [11.0, 7.2], [89, 25], at)?;
            on_grid(&slice, &Basis::World, &style, None)?
        }
        VectorField::Poles => {
            let side = |n: i32, step: f64| (-n..=n).map(move |i| f64::from(i) * step);
            let points: Vec<V3> = side(4, spacing)
                .flat_map(|z| side(10, spacing).map(move |y| (y, z)))
                .flat_map(|(y, z)| side(14, spacing).map(move |x| [x, y, z]))
                .filter(|p| p[0].abs() < 14.0 && p[1].abs() < 9.0 && p[2].abs() < 6.0)
                .filter(|p| p[2].abs() > 1.0)
                .collect();
            let vectors = Samples::from_readings(points.iter().map(|p| at(*p)));
            let style = ArrowStyle {
                spacing_mm: 0.0,
                ..style
            };
            at_points(&points, &vectors, &Basis::World, &style, None)?
        }
        VectorField::Path => return Ok(None),
    };
    let paint = VectorPaint::Magnitude(scale(field)?);
    let mut layer = VectorLayer::arrows(scene, field.info(state), field.now(state), made, paint)
        .with_quantity(quantity)
        .on_meshes(on);
    layer.on_top = state.on_top;
    Ok(Some(layer))
}

/// The vectors that lines follow. Another thread can have them.
type Source = FnSource<Box<dyn Fn(V3) -> Reading<[f32; 3]> + Send>>;

/// How many seeds lie on [`seed_line`].
const LINE: usize = 24;
/// The box of the seeds in a plane 2 mm above the middle of the board, and how many.
const PLANE: ([f64; 2], [f64; 2], [usize; 2]) = ([-12.0, -8.0], [12.0, 8.0], [9, 7]);
/// Samples of the copper from one seed to the next.
const EVERY: [usize; 2] = [30; 2];

/// From before one pad to behind the other, a little above both.
fn seed_line() -> [V3; 2] {
    let along = sub(PAD, OTHER_PAD);
    [-0.6, 1.6].map(|t| {
        let on = add(OTHER_PAD, scaled(along, t));
        add(on, [0.0, 0.0, 0.8])
    })
}

/// The seeds of the state as a view keeps them. None for a click that did not happen yet.
pub fn saved_seeds(state: &State) -> Option<review::Seeds> {
    Some(match state.seeds {
        Seeds::Click => review::Seeds::Points(vec![state.probe?]),
        Seeds::Line => {
            let [from, to] = seed_line();
            let count = LINE;
            review::Seeds::Line { from, to, count }
        }
        Seeds::Plane => {
            let (from, to, count) = PLANE;
            review::Seeds::Plane {
                plane: Plane::across([0.0, 0.0, 2.0], [0.0, 0.0, 1.0]).ok()?,
                from,
                to,
                count,
            }
        }
        Seeds::Copper => review::Seeds::Grid {
            id: "copper".into(),
            every: EVERY,
        },
    })
}

/// The lines the state asks for, still to be traced. `None` when there is nothing to trace.
///
/// # Errors
/// As [`arrows`].
pub fn job(copper: &Copper, state: &State) -> Result<Option<TraceJob<Source>>, FieldError> {
    let Some(field) = state.lines.filter(|f| *f != VectorField::Path) else {
        return Ok(None);
    };
    let phase = f64::from(state.phase);
    let on_copper = field == VectorField::Current;
    let sheet = Arc::new(copper.sheet(0.1, move |p| field.at(p, phase))?);
    let reach = 1e-3;
    let source: Source = if on_copper {
        // Lines of a surface current stay in the copper, and end where it does.
        let (at, far) = (sheet.corners(), copper.z);
        let low = [0, 1].map(|k| at.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min));
        let high = [0, 1].map(|k| at.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max));
        let bounds = ([low[0], low[1], far], [high[0], high[1], far]);
        let sheet = Arc::clone(&sheet);
        from_fn(
            bounds,
            0.1,
            Box::new(move |p| sheet.sample(p, reach).reading),
        )
    } else {
        let bounds = ([-16.0, -11.0, -6.0], [16.0, 11.0, 8.0]);
        from_fn(bounds, 0.25, Box::new(move |p| field.at(p, phase)))
    };
    let above = |p: V3| if on_copper { [p[0], p[1], copper.z] } else { p };
    let seeds = match state.seeds {
        Seeds::Click => {
            let Some(p) = state.probe else {
                return Ok(None);
            };
            // A little off the surface, so that lines above it are seen.
            let lift = if on_copper { 0.0 } else { 0.4 * p[2].signum() };
            let plane = Plane::across(add(p, [0.0, 0.0, lift]), [0.0, 0.0, 1.0])?;
            plane_seeds(&plane, [-0.6; 2], [0.6; 2], [3, 3])?
        }
        Seeds::Line => {
            let [from, to] = seed_line();
            line_seeds(from, to, LINE)?
        }
        Seeds::Plane => {
            let plane = Plane::across([0.0, 0.0, 2.0], [0.0, 0.0, 1.0])?;
            plane_seeds(&plane, PLANE.0, PLANE.1, PLANE.2)?
        }
        Seeds::Copper => grid_seeds(&sheet, EVERY)?,
    };
    let seeds = seeds.into_iter().map(above).collect();
    let how = Tracing {
        longest_mm: 80.0,
        ..Tracing::default()
    };
    TraceJob::new(source, seeds, how, field.now(state)).map(Some)
}

/// An arc over the board that nothing computed: a host has such paths too.
fn path() -> Vec<V3> {
    let across = sub(OTHER_PAD, PAD);
    let middle = add(PAD, scaled(across, 0.5));
    let radius = length(across) / 2.0;
    let along = unit(across).unwrap_or([1.0, 0.0, 0.0]);
    let up = cross(cross(along, [0.0, 0.0, 1.0]), along);
    (0..=48)
        .map(|i| {
            let (s, c) = (std::f64::consts::PI * f64::from(i) / 48.0).sin_cos();
            add(
                middle,
                add(scaled(along, -c * radius), scaled(up, s * radius * 0.8)),
            )
        })
        .collect()
}

/// The path as lines of the host.
///
/// # Errors
/// As [`arrows`].
pub fn supplied(state: &State) -> Result<StreamLines, FieldError> {
    StreamLines::supplied(vec![(path(), None)], VectorField::Path.now(state))
}

/// Lines that have arrived, ready for the views.
///
/// # Errors
/// As [`arrows`].
pub fn lines(
    scene: &Scene3dData,
    copper: &Copper,
    state: &State,
    field: VectorField,
    made: StreamLines,
) -> Result<VectorLayer, FieldError> {
    let style = LineStyle {
        width: 2.5,
        heads_mm: if field == VectorField::Current {
            1.5
        } else {
            3.0
        },
    };
    let paint = match made.origin {
        Origin::Supplied => VectorPaint::Flat([255, 150, 40]),
        Origin::Traced => VectorPaint::Magnitude(scale(field)?),
    };
    let mut layer = VectorLayer::lines(scene, field.info(state), made, style, paint)?;
    if field == VectorField::Current {
        layer = layer
            .with_quantity(Quantity::SurfaceCurrent)
            .on_meshes(copper.meshes.clone());
    }
    layer.on_top = state.on_top;
    Ok(layer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BoardScene;

    #[test]
    fn a_current_stays_in_the_copper_on_both_sides() {
        let board = BoardScene::load().unwrap();
        for side in [Side::Top, Side::Bottom] {
            let copper = Copper::of(&board.data, side);
            let area = copper.cells.iter().filter(|c| **c).count() as f64 * CELL * CELL;
            assert!(area > 20.0, "{area} mm² of copper");
            let state = State {
                lines: Some(VectorField::Current),
                seeds: Seeds::Copper,
                ..State::default()
            };
            let mut job = job(&copper, &state).unwrap().unwrap();
            while job.step(&|| true) {}
            let made = job.finish();
            // One seed for every 3 by 3 mm.
            let (lines, seeds) = (made.lines.len() as f64, area / 9.0);
            assert!(
                (lines / seeds - 1.0).abs() < 0.5,
                "{lines} lines, {seeds} seeds"
            );
            for p in made.lines.iter().flat_map(|l| &l.points) {
                // A sample is as wide as two cells, so a line may end that far over the edge.
                let near = [-1.0, 0.0, 1.0].iter().any(|x| {
                    let beside = |y: &f64| copper.has(add(*p, [x * 0.1, y * 0.1, 0.0]));
                    [-1.0, 0.0, 1.0].iter().any(beside)
                });
                assert!(
                    near && (p[2] - copper.z).abs() < 1e-9,
                    "{p:?} is beside the copper"
                );
            }
        }
    }
}
