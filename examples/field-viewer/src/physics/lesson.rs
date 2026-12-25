//! A case made ready to draw, and what it is made with.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use ecad_egui::FieldPlane;
use ecad_egui::field::vectors::{LineStyle, VectorLayer, VectorPaint};
use ecad_egui::field::{FieldLayer, ResultSurface, SurfaceSamples};
use ecad_egui::scene3d::Scene3dData;
use ecad_field::arrows::at_points;
use ecad_field::geometry::{Transform, add, dot, scaled, sub};
use ecad_field::phasor::Complex;
use ecad_field::trace::{StreamLines, Tracing, from_fn, trace};
use ecad_field::{
    ArrowLength, ArrowStyle, Basis, ColorScale, Cycle, FieldError, FieldInfo, FrameId, Grid2,
    Plane, Reading, Samples, SnapshotKey, TimeSign, V3, Validity,
};
use ecad_model::board::Board;
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, SceneOptions, build_scene};

/// sRGB colours that mean the same in every case.
pub const ELECTRIC: [u8; 3] = [255, 176, 64];
pub const MAGNETIC: [u8; 3] = [96, 208, 255];
pub const CURRENT: [u8; 3] = [255, 240, 110];
/// The way along which a law is summed.
pub const PATH: [u8; 3] = [240, 240, 240];

/// A layer of arrows or lines with the snapshot it belongs to.
pub type Vectors = (Arc<VectorLayer>, SnapshotKey);

/// What a scale of colours stands for.
#[derive(Debug, Clone)]
pub struct Legend {
    pub title: &'static str,
    pub scale: ColorScale,
}

/// One number beside the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// What it is.
    pub name: &'static str,
    pub value: f64,
    pub unit: &'static str,
}

/// What is drawn at one moment.
#[derive(Debug, Clone, Default)]
pub struct Moment {
    pub planes: Vec<Arc<FieldPlane>>,
    pub surfaces: Vec<Arc<FieldLayer>>,
    pub arrows: Vec<Vectors>,
    pub rows: Vec<Row>,
}

/// What makes the picture at an instant.
type Make = dyn Fn(&FrameId) -> Result<Moment, FieldError> + Send + Sync;

/// The picture at any instant, also between two frames.
#[derive(Clone)]
pub struct Moments(Arc<Make>);

impl Moments {
    pub fn new(
        make: impl Fn(&FrameId) -> Result<Moment, FieldError> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(make))
    }

    pub fn at(&self, frame: &FrameId) -> Result<Moment, FieldError> {
        (self.0)(frame)
    }
}

impl std::fmt::Debug for Moments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Moments")
    }
}

/// A case, computed.
#[derive(Debug, Clone)]
pub struct Lesson {
    pub scene: Arc<Scene3dData>,
    pub legends: Vec<Legend>,
    pub lines: Vec<Vectors>,
    /// Words in the picture, with their colours.
    pub labels: Vec<(V3, &'static str, [u8; 3])>,
    /// Names of the moments, one for a field that stands still.
    pub frames: Vec<FrameId>,
    pub moments: Moments,
    /// What the colours of arrows and lines are.
    pub inks: Vec<(&'static str, [u8; 3])>,
}

/// A body with its sRGB colour and how opaque it is.
pub type Body = (Mesh, [f32; 4]);

/// A scene of these bodies that is framed as the box from `low` to `high`.
pub fn scene(bodies: Vec<Body>, [low, high]: [V3; 2]) -> Arc<Scene3dData> {
    let board = Board::default();
    let mut scene = build_scene(&board, &SceneOptions::default());
    scene.materials.clear();
    scene.meshes.clear();
    for (mut mesh, color) in bodies {
        mesh.material = scene.materials.len();
        let made = Material::from_srgb_f32(&mesh.name, color, 0.1, 0.55);
        scene.materials.push(made);
        scene.meshes.push(mesh);
    }
    let mut data = Scene3dData::from_scene(&scene, &board, &mut NoModels);
    data.bounds = [low, high].map(|p| p.map(|v| v as f32)).into();
    Arc::new(data)
}

pub fn info(name: &str, unit: &str, frame: FrameId) -> FieldInfo {
    FieldInfo {
        id: name.into(),
        name: name.into(),
        unit: unit.into(),
        frame,
    }
}

fn small(v: V3) -> [f32; 3] {
    v.map(|v| v as f32)
}

/// Samples each way of a slice.
pub const FINE: usize = 121;

/// A flat box from `from` to `to` in `plane`, coloured by `value`.
pub fn slice(
    scene: &Scene3dData,
    info: FieldInfo,
    scale: &ColorScale,
    plane: &Plane,
    [from, to]: [[f64; 2]; 2],
    value: impl Fn(V3) -> Option<f64>,
) -> Result<Arc<FieldPlane>, FieldError> {
    let grid = Grid2::over(plane, from, to, [FINE, FINE], |p| {
        value(p).map_or(Reading::None(Validity::Missing), |v| {
            Reading::Value(v as f32)
        })
    })?;
    Ok(Arc::new(FieldPlane::grid(
        scene,
        info,
        scale.clone(),
        &Arc::new(grid),
    )?))
}

/// A flat box whose colours swing.
#[derive(Debug, Clone)]
pub struct Swing {
    info: FieldInfo,
    scale: ColorScale,
    grid: Grid2,
    cycle: Cycle,
}

impl Swing {
    pub fn at(&self, scene: &Scene3dData, frame: &FrameId) -> Result<Arc<FieldPlane>, FieldError> {
        let samples = self.cycle.at(frame.phase.unwrap_or(0.0));
        let info = FieldInfo {
            frame: *frame,
            ..self.info.clone()
        };
        let grid = Arc::new(self.grid.with_samples(samples)?);
        FieldPlane::grid(scene, info, self.scale.clone(), &grid).map(Arc::new)
    }
}

/// A [`slice`] at every moment of a turn, from the parts that go with the cosine and the sine.
pub fn swinging_slice(
    info: FieldInfo,
    scale: &ColorScale,
    plane: &Plane,
    [from, to]: [[f64; 2]; 2],
    value: impl Fn(V3) -> [f64; 2],
) -> Result<Swing, FieldError> {
    let mut parts = Vec::new();
    let grid = Grid2::over(plane, from, to, [FINE, FINE], |p| {
        parts.push(value(p).map(|v| v as f32));
        Reading::Value(0.0_f32)
    })?;
    let cycle = Cycle::number(&Samples::<Complex>::new(parts), TimeSign::Minus);
    Ok(Swing {
        info,
        scale: scale.clone(),
        grid,
        cycle,
    })
}

/// A surface of its own triangles with a value at each corner.
pub fn surface(
    scene: &Scene3dData,
    info: FieldInfo,
    scale: &ColorScale,
    (points, triangles): &(Vec<V3>, Vec<u32>),
    values: Samples,
) -> Result<FieldLayer, FieldError> {
    let mut layer = FieldLayer::new(scene, info, scale.clone());
    let positions: Vec<_> = points.iter().map(|p| small(*p)).collect();
    let shape = ResultSurface {
        name: "surface",
        positions: &positions,
        indices: triangles,
        transform: Transform::default(),
        on: None,
    };
    layer.on_surface(scene, &shape, SurfaceSamples::Vertices(values))?;
    Ok(layer)
}

/// How arrows are made: millimetres for each unit, the longest, and the colour.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub mm_per_unit: f64,
    pub longest: f64,
    pub color: [u8; 3],
}

/// Arrows at points. One without a length is left out.
pub fn arrows(
    scene: &Scene3dData,
    info: FieldInfo,
    look: Look,
    points: &[V3],
    vector: impl Fn(V3) -> V3,
) -> Result<Vectors, FieldError> {
    let samples = Samples::new(points.iter().map(|p| small(vector(*p))).collect::<Vec<_>>());
    let length = ArrowLength::Proportional {
        mm_per_unit: look.mm_per_unit,
    };
    let style = ArrowStyle::new(length, look.longest, 0.0);
    let mut made = at_points(points, &samples, &Basis::World, &style, None)?;
    made.zero.clear();
    let key = SnapshotKey {
        field: samples.version(),
        frame: info.frame,
    };
    let layer = VectorLayer::arrows(scene, info, key, made, VectorPaint::Flat(look.color));
    Ok((Arc::new(layer), key))
}

/// Lines along a field from seeds, inside a box.
pub fn lines(
    scene: &Scene3dData,
    info: FieldInfo,
    color: [u8; 3],
    [low, high]: [V3; 2],
    seeds: &[V3],
    vector: impl Fn(V3) -> Option<V3> + Send + Sync,
) -> Result<Vectors, FieldError> {
    let source = from_fn((low, high), 1.0, |p| {
        vector(p).map_or(Reading::None(Validity::Missing), |v| {
            Reading::Value(small(v))
        })
    });
    let key = SnapshotKey {
        field: 1,
        frame: info.frame,
    };
    let how = Tracing {
        step: 0.4,
        most_steps: 1500,
        longest_mm: 300.0,
        ..Tracing::default()
    };
    let made = trace(&source, seeds, &how, key, &|| true)?;
    let style = LineStyle {
        width: 2.0,
        heads_mm: 6.0,
    };
    let layer = VectorLayer::lines(scene, info, made, style, VectorPaint::Flat(color))?;
    Ok((Arc::new(layer), key))
}

/// Closed ways along which a law is summed.
pub fn ways(scene: &Scene3dData, paths: &[Vec<V3>], width: f32) -> Result<Vectors, FieldError> {
    let key = SnapshotKey::default();
    let made = StreamLines::supplied(paths.iter().map(|p| (p.clone(), None)).collect(), key)?;
    let style = LineStyle {
        width,
        heads_mm: 0.0,
    };
    let info = info("Path", "", key.frame);
    let layer = VectorLayer::lines(scene, info, made, style, VectorPaint::Flat(PATH))?;
    Ok((Arc::new(layer), key))
}

/// What a field adds up to along a way.
pub fn along(path: &[V3], field: impl Fn(V3) -> V3) -> f64 {
    let pieces = path.iter().zip(path.iter().skip(1));
    pieces
        .map(|(a, b)| dot(field(scaled(add(*a, *b), 0.5)), sub(*b, *a)))
        .sum()
}

/// What leaves a sphere in total.
pub fn out_of_sphere(center: V3, radius: f64, field: impl Fn(V3) -> V3) -> f64 {
    const ROWS: u32 = 180;
    const AROUND: u32 = 72;
    let [down, along] = [PI / f64::from(ROWS), TAU / f64::from(AROUND)];
    let mut sum = 0.0;
    for i in 0..ROWS {
        let (out, up) = ((f64::from(i) + 0.5) * down).sin_cos();
        for j in 0..AROUND {
            let (sin, cos) = (f64::from(j) * along).sin_cos();
            let n = [out * cos, out * sin, up];
            sum += dot(field(add(center, scaled(n, radius))), n) * out;
        }
    }
    sum * radius * radius * down * along
}
