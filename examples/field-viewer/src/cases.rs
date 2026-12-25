//! Pictures of small scenes with a known answer at each place, compared pixel by pixel. The states
//! follow each other in one view, so what stays on the GPU from one to the next is looked at too.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::field::vectors::{LineStyle, VectorLayer, VectorPaint};
use ecad_egui::field::{MarkChoice, ResultSurface, SampleMarks, SurfaceMesh, SurfaceSamples};
use ecad_egui::review::Difference;
use ecad_egui::scene3d::{MeshId, Scene3dData, Scene3dView, Surface, Uploads, ViewPreset};
use ecad_egui::{Camera2d, DrawingView, FieldLayer, Highlight, Projection};
use ecad_field::phasor::Complex;
use ecad_field::trace::trace;
use ecad_field::{
    ColorScale, Component, Cycle, FieldError, FieldInfo, FrameId, FrameMatch, Grid2, Ink,
    Interpolation, Palette, Phasor, Plane, PlaneStack, Reading, Samples, SnapshotKey, Stated,
    TimeSign, Tracing, Transform, V3, Validity,
};
use ecad_model::Board;
use ecad_model::geometry::{Contour, Point, mm};
use ecad_model::layer::Side;
use eframe::egui::{self, ColorImage, Ui};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{SceneOptions, build_scene};
use viewer_shell::{Pictures, Script};

use crate::board::BoardScene;
use crate::verify::{close, pixel};

/// Frames before a picture is taken: the first one fits the camera.
const FRAMES: u32 = 4;
/// The two colours of the pattern for a masked place.
const MASKED: [[u8; 3]; 2] = [[77; 3], [107; 3]];

type Failed = Box<dyn std::error::Error>;

/// How a scene is seen.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// In parallel from the top.
    #[default]
    Top,
    /// In perspective from a side.
    Oblique,
    /// In the 2D view, from this side.
    Flat(Side),
}

/// What a view shows and what has to be seen.
#[derive(Default)]
struct Step {
    name: String,
    scene: Arc<Scene3dData>,
    layers: Vec<Arc<FieldLayer>>,
    /// Places with what was put there.
    places: Vec<(V3, Reading)>,
    /// Bytes of values that may be uploaded, where that matters.
    values: Option<u64>,
    /// Whether nothing of a surface may be uploaded.
    keeps_geometry: bool,
    lines: Option<Lines>,
    against: Option<Against>,
    marks: Option<Marks>,
    seen: Seen,
}

/// Marks of samples, seen from far away.
struct Marks {
    marks: Arc<SampleMarks>,
    /// Places of samples with whether the whole mark is drawn there.
    places: Vec<(V3, bool)>,
}

/// The value of the samples with marks.
const MARKED: f32 = 50.0;

/// Places that look as in the picture of the step before, or all differ from it.
struct Against {
    places: Vec<V3>,
    same: bool,
}

/// Yellow lines over a scene, seen from close by.
struct Lines {
    layer: Arc<VectorLayer>,
    /// Places with whether a line is drawn there.
    places: Vec<(V3, bool)>,
    /// The middle of the picture.
    around: V3,
}

/// The corners of the plate, millimetres. It has one triangle below its diagonal and one above.
const PLATE: [f32; 2] = [3.0, 2.0];

/// A plate of two triangles and nothing else.
fn plate() -> (Arc<Scene3dData>, MeshId) {
    let board = Board::default();
    let mut scene = build_scene(&board, &SceneOptions::default());
    let [x, y] = PLATE;
    let mut mesh = Mesh::new("plate", 0);
    mesh.positions = vec![[-x, -y, 0.0], [x, -y, 0.0], [x, y, 0.0], [-x, y, 0.0]];
    mesh.normals = vec![[0.0, 0.0, 1.0]; 4];
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    scene.meshes = vec![mesh];
    let data = Scene3dData::from_scene(&scene, &board, &mut NoModels);
    let id = data.meshes.first().map_or_else(MeshId::default, |m| m.id);
    (Arc::new(data), id)
}

fn layer(scene: &Scene3dData) -> Result<FieldLayer, FieldError> {
    let info = FieldInfo {
        id: "case".into(),
        name: "case".into(),
        ..FieldInfo::default()
    };
    Ok(FieldLayer::new(scene, info, ColorScale::linear(0.0, 60.0)?))
}

/// The same samples in other cells, other triangles and grids of another shape.
fn associations() -> Result<Vec<Step>, Failed> {
    let (scene, id) = plate();
    // One place in each triangle, off the diagonal.
    let inside = [[1.5, -1.0, 0.0], [-1.5, 1.0, 0.0]];
    let two = Samples::new(vec![10.0, 50.0]);
    let same: Arc<[u32]> = vec![0, 1].into();
    let turned: Arc<[u32]> = vec![1, 0].into();
    let cells = |map: &Arc<[u32]>| -> Result<_, FieldError> {
        let mut made = layer(&scene)?;
        made.on_cells(&scene, id, two.clone(), Arc::clone(map))?;
        Ok(Arc::new(made))
    };
    let triangles = {
        let mut made = layer(&scene)?;
        made.on_triangles(&scene, id, two.clone())?;
        Arc::new(made)
    };
    let step = |name: &str, layers: Vec<Arc<FieldLayer>>, seen: [f32; 2], values| Step {
        name: name.into(),
        scene: Arc::clone(&scene),
        layers,
        places: inside.into_iter().zip(seen.map(Reading::Value)).collect(),
        values,
        ..Step::default()
    };
    let (straight, crossed) = (cells(&same)?, cells(&turned)?);
    let next_frame = {
        let mut made = layer(&scene)?;
        let values = Samples::new(vec![30.0, 40.0]);
        made.on_cells(&scene, id, values, Arc::clone(&turned))?;
        Arc::new(made)
    };
    let other_colours = (*crossed)
        .clone()
        .with_scale(ColorScale::linear(0.0, 60.0)?.with_palette(Palette::Magma));
    let mut steps = vec![
        step("cells", vec![Arc::clone(&straight)], [10.0, 50.0], None),
        step(
            "cells-crossed",
            vec![Arc::clone(&crossed)],
            [50.0, 10.0],
            None,
        ),
        step("cells-kept", vec![cells(&turned)?], [50.0, 10.0], Some(0)),
        step(
            "cells-palette",
            vec![Arc::new(other_colours)],
            [50.0, 10.0],
            Some(0),
        ),
        step(
            "triangles",
            vec![Arc::clone(&triangles)],
            [10.0, 50.0],
            None,
        ),
        step(
            "cells-crossed-again",
            vec![Arc::clone(&crossed)],
            [50.0, 10.0],
            Some(0),
        ),
        step(
            "triangles-under-cells",
            vec![Arc::clone(&triangles), Arc::clone(&crossed)],
            [50.0, 10.0],
            Some(0),
        ),
        step(
            "cells-under-triangles",
            vec![Arc::clone(&crossed), triangles],
            [10.0, 50.0],
            Some(0),
        ),
        step(
            "two-maps",
            vec![Arc::clone(&crossed), Arc::clone(&straight)],
            [10.0, 50.0],
            Some(0),
        ),
        step("cells-next-frame", vec![next_frame], [40.0, 30.0], None),
        step("cells-back", vec![straight], [10.0, 50.0], Some(0)),
    ];

    // Six values, one of them masked, as rows of two and as rows of three.
    let numbers = vec![5.0, 15.0, 25.0, 35.0, 45.0, 55.0];
    let mut validity = vec![Validity::Valid; 6];
    if let Some(v) = validity.get_mut(3) {
        *v = Validity::Masked;
    }
    let six = Samples::with_validity(numbers, validity)?;
    let grid = |size: [usize; 2], along: f64| -> Result<_, FieldError> {
        let step = [0, 1].map(|k| 2.0 * f64::from(PLATE[k]) / size[k] as f64);
        let first = [0, 1].map(|k| -f64::from(PLATE[k]) + step[k] / 2.0);
        let steps = [[step[0], 0.0, 0.0], [0.0, step[1], 0.0]];
        let origin = [first[0] + along, first[1], 0.0];
        let grid = Grid2::new(size, origin, steps, six.clone())?
            .with_interpolation(Interpolation::Nearest);
        let mut made = layer(&scene)?;
        made.on_grid(&scene, id, &Arc::new(grid.clone()), 0.1)?;
        let places = (0..size[1])
            .flat_map(|j| (0..size[0]).map(move |i| (i, j)))
            .map(|(i, j)| (grid.position(i, j), six.get(j * size[0] + i)))
            // The plate ends before the last ones of a grid that was moved.
            .filter(|(p, _)| p[0].abs() < f64::from(PLATE[0]))
            .collect();
        Ok((vec![Arc::new(made)], places))
    };
    for (name, size, along, values) in [
        ("grid-2x3", [2, 3], 0.0, None),
        ("grid-3x2", [3, 2], 0.0, None),
        ("grid-moved", [3, 2], 0.75, Some(0)),
        ("grid-back", [2, 3], 0.0, Some(0)),
    ] {
        let (layers, places) = grid(size, along)?;
        steps.push(Step {
            name: name.into(),
            scene: Arc::clone(&scene),
            layers,
            places,
            values,
            ..Step::default()
        });
    }
    Ok(steps)
}

/// Numbers and vectors that swing, given on triangles, corners and a grid, at several angles. Only the
/// first angle of each uploads anything.
fn cycles() -> Result<Vec<Step>, Failed> {
    let (scene, id) = plate();
    let inside = [[1.5, -1.0, 0.0], [-1.5, 1.0, 0.0]];
    let number =
        |list: [Reading<Complex>; 4]| Cycle::number(&Samples::from_readings(list), TimeSign::Plus);
    let length = |list: [Reading<Phasor>; 4]| {
        let list = Samples::from_readings(list);
        Cycle::component(&list, Component::Magnitude, TimeSign::Plus)
    };
    let [a, b] = [[30.0, 40.0], [-20.0, 45.0]].map(Reading::Value);
    let u = Reading::Value([[30.0, 0.0], [0.0, 40.0], [5.0, -5.0]]);
    let v = Reading::Value([[0.0, 10.0], [20.0, 30.0], [-9.0, 12.0]]);
    // Two rows of a grid, and four corners of which the last is masked.
    let forms = [
        (
            "number",
            number([a, b, b, a]),
            number([a, a, a, Reading::None(Validity::Masked)]),
        ),
        (
            "length",
            length([u, v, v, u]),
            length([v, v, v, Reading::None(Validity::Masked)]),
        ),
    ];
    let mut steps = Vec::new();
    for (form, squares, corners) in forms {
        let [x, y] = PLATE.map(f64::from);
        let grid = Grid2::new(
            [2, 2],
            [-x / 2.0, -y / 2.0, 0.0],
            [[x, 0.0, 0.0], [0.0, y, 0.0]],
            squares.at(0.0),
        )?;
        let squares_at = [0, 1, 2, 3].map(|i| (grid.position(i % 2, i / 2), i));
        let grid = Arc::new(grid.with_interpolation(Interpolation::Nearest));
        let mut on_grid = layer(&scene)?;
        on_grid.on_grid(&scene, id, &grid, 0.1)?;
        let mut on_corners = layer(&scene)?;
        on_corners.on_vertices(&scene, id, corners.at(0.0))?;
        let mut on_cells = layer(&scene)?;
        on_cells.on_cells(&scene, id, squares.at(0.0), vec![1, 0])?;
        let [low, high] = inside;
        let given = [
            ("grid", on_grid, &squares, squares_at.to_vec()),
            ("corners", on_corners, &corners, vec![(low, 1), (high, 3)]),
            ("cells", on_cells, &squares, vec![(low, 1), (high, 0)]),
        ];
        let scale = ColorScale::symmetric(60.0)?;
        for (on, first, cycle, places) in given {
            let first = first.with_scale(scale.clone());
            for (index, degrees) in [0.0, 100.0, 215.0, 0.0].into_iter().enumerate() {
                let frame = FrameId {
                    index,
                    phase: Some(degrees),
                    ..FrameId::default()
                };
                let now = cycle.at(degrees);
                let places = places.iter().map(|(p, i)| (*p, now.get(*i)));
                steps.push(Step {
                    name: format!("cycle-{form}-{on}-{index}"),
                    scene: Arc::clone(&scene),
                    layers: vec![Arc::new(first.turned(&frame)?)],
                    places: places.collect(),
                    values: (index > 0).then_some(0),
                    ..Step::default()
                });
            }
        }
    }
    Ok(steps)
}

/// Samples along the sides of the grids of [`two_boards`].
const GRID: [usize; 2] = [121, 81];
/// Where the difference of [`two_boards`] is looked at, in the frame of a board: pads and laminate.
const LOOKED_AT: [[f64; 2]; 7] = [
    [7.8, -0.75],
    [0.85, 2.4],
    [-9.0, -4.0],
    [-4.0, 5.5],
    [10.5, -5.0],
    [3.0, 6.0],
    [-11.0, 3.0],
];

/// The two fields that [`two_boards`] compares, in the frame of a board. Each lacks the values of
/// another place.
fn compared(second: bool, [x, y, _]: V3) -> Reading {
    let (gap, value) = if second {
        ([-9.0, -4.0], 0.5 * x)
    } else {
        ([10.5, -5.0], 2.0 * x - 3.0 * y)
    };
    if (x - gap[0]).hypot(y - gap[1]) < 1.5 {
        Reading::None(Validity::Masked)
    } else {
        Reading::Value(value as f32)
    }
}

/// The imported board twice, the second one turned and moved, with the difference of the same two
/// fields on both. The samples are given once.
fn two_boards() -> Result<Vec<Step>, Failed> {
    let board = BoardScene::load()?;
    let one = board.data.filtered(|part| {
        let copper = part.layer_id() == Some("top_copper");
        copper || &*part.name == "board_faces"
    });
    let (sin, cos) = 40_f64.to_radians().sin_cos();
    let to = Transform::new([
        cos, sin, 0.0, 0.0, -sin, cos, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 37.0, 9.0, 0.0, 1.0,
    ])?;
    let mut both = one.clone();
    both.append(&one, &to, 1, 0)?;
    let scene = Arc::new(both);
    let level = Plane::across([0.0, 0.0, 0.8], [0.0, 0.0, 1.0])?;
    let far = [17.0, 10.2];
    let grid = |second| {
        Grid2::over(&level, far.map(|v: f64| -v), far, GRID, |p| {
            compared(second, p)
        })
    };
    let grids = [grid(false)?, grid(true)?];
    let turned = [grids[0].placed(&to)?, grids[1].placed(&to)?];
    let on = |field: usize, order: [u32; 2]| -> Result<_, FieldError> {
        let mut made = layer(&scene)?;
        for instance in order {
            let of = if instance == 0 { &grids } else { &turned };
            let grid = Arc::new(of[field].clone());
            for mesh in scene.meshes.iter().filter(|m| m.id.instance == instance) {
                made.on_grid(&scene, mesh.id, &grid, 0.2)?;
            }
        }
        Ok(Arc::new(made))
    };
    let stated = Stated {
        same_quantity: true,
        registered: true,
        frames: FrameMatch::default(),
    };
    let places = LOOKED_AT.into_iter().flat_map(|[x, y]| {
        let here = [x, y, 0.8];
        let want = match [false, true].map(|second| compared(second, here).value()) {
            [Some(a), Some(b)] => Reading::Value(a - b),
            _ => Reading::None(Validity::Masked),
        };
        [(here, want), (to.point(here), want)]
    });
    let places: Vec<_> = places.collect();
    let step = |name: &str, order, values| -> Result<_, Failed> {
        let made = Difference::new(&scene, &on(0, order)?, &on(1, order)?, stated, 1e-6)?;
        Ok(Step {
            name: name.into(),
            scene: Arc::clone(&scene),
            layers: vec![Arc::clone(made.with_limit(50.0)?.layer())],
            places: places.clone(),
            values: Some(values),
            ..Step::default()
        })
    };
    // One texture serves every mesh of both boards.
    let texture = (GRID[0] * GRID[1] * 8) as u64;
    Ok(vec![
        step("difference-two-boards", [0, 1], texture)?,
        step("difference-reversed", [1, 0], texture)?,
    ])
}

/// Parallel lines that cut the corner of a masked cell, seen from close by.
fn lines_at_a_masked_corner() -> Result<Step, Failed> {
    let (scene, id) = plate();
    let level = Plane::across([0.0; 3], [0.0, 0.0, 1.0])?;
    let [x, y] = PLATE.map(f64::from);
    // Cells of 2 mm. The masked one reaches from (0, -1) to (2, 1).
    let has = |p: V3| p[0] < 0.0 || p[0] > 2.0 || p[1] < -1.0 || p[1] > 1.0;
    let reading = |p: V3, v| {
        if has(p) {
            Reading::Value(v)
        } else {
            Reading::None(Validity::Masked)
        }
    };
    let cells = Grid2::over(&level, [-x, -y], [x, y], [4, 3], |p| reading(p, 6.0))?;
    let cells = Arc::new(cells.with_interpolation(Interpolation::Nearest));
    let mut heat = layer(&scene)?;
    heat.on_grid(&scene, id, &cells, 0.1)?;
    let along = cells.samples().iter().map(|r| match r {
        Reading::Value(_) => Reading::Value([1.0, -1.0, 0.0]),
        Reading::None(why) => Reading::None(why),
    });
    let along = cells.with_samples(Samples::from_readings(along))?;
    let vectors = PlaneStack::new(vec![along], 0.1)?;
    // Just above the plate, so that its surface does not hide them.
    let z = 0.02;
    let seeds = (-8..16).map(|i| {
        // Beside the corner, and not all at the same distance before it.
        let off = 0.011 * f64::from(i) + 0.005;
        let before = 0.3 + 0.013 * f64::from((i + 8) % 5);
        [off - before, off - 1.0 + before, z]
    });
    let seeds: Vec<_> = seeds.collect();
    let how = Tracing {
        longest_mm: 0.7,
        ..Tracing::default()
    };
    let now = SnapshotKey::default();
    let made = trace(&vectors, &seeds, &how, now, &|| true)?;
    // Each line that is in the picture there passes 0.05 mm before the cell.
    let before = seeds.iter().map(|p| [-0.05, p[1] + p[0] + 0.05, z]);
    let mut places: Vec<_> = before.filter(|p| p[1] < -0.75).map(|p| (p, true)).collect();
    // Farther inside the cell than half the width of a line.
    places.extend((0..1600).map(|k| {
        let [a, b] = [k % 40, k / 40].map(|v| 0.008 + 0.005 * f64::from(v));
        ([a, b - 1.0, z], false)
    }));
    let info = FieldInfo {
        name: "Lines".into(),
        ..FieldInfo::default()
    };
    let paint = VectorPaint::Flat([255, 220, 0]);
    let drawn = VectorLayer::lines(&scene, info, made, LineStyle::default(), paint)?;
    Ok(Step {
        name: "lines-at-a-masked-corner".into(),
        scene,
        layers: vec![Arc::new(heat)],
        places: Vec::new(),
        values: None,
        lines: Some(Lines {
            layer: Arc::new(drawn),
            places,
            around: [0.0, -1.0, 0.0],
        }),
        ..Step::default()
    })
}

/// The plate as glass. The values on it have the colours of the scale all the same.
fn on_glass() -> Result<Step, Failed> {
    let (scene, id) = plate();
    let mut scene = Arc::unwrap_or_clone(scene);
    for mesh in &mut scene.meshes {
        mesh.color = [0.1, 0.2, 0.9, 0.5];
        mesh.surface = Surface::Model;
    }
    let mut made = layer(&scene)?;
    made.on_triangles(&scene, id, Samples::new(vec![10.0, 50.0]))?;
    let places = [([1.5, -1.0, 0.0], 10.0), ([-1.5, 1.0, 0.0], 50.0)];
    Ok(Step {
        name: "on-glass".into(),
        scene: Arc::new(scene),
        layers: vec![Arc::new(made)],
        places: places.map(|(p, v)| (p, Reading::Value(v))).to_vec(),
        ..Step::default()
    })
}

/// A flat body over the plate that is seen through: its near face alone, then with its far face, whose
/// triangles come after those of the near one and then before them.
fn seen_through() -> Result<Vec<Step>, Failed> {
    let (scene, _) = plate();
    let [x, y] = PLATE;
    let near = [[-x, -y, 1.0], [x, -y, 1.0], [x, y, 1.0], [-x, y, 1.0]];
    let positions: Vec<_> = near
        .into_iter()
        .chain(near.map(|[x, y, _]| [x, y, 0.5]))
        .collect();
    let values = [[60.0; 4], [0.0; 4]].concat();
    let (up, down) = ([0, 1, 2, 0, 2, 3], [4, 6, 5, 4, 7, 6]);
    let step = |name: &str, indices: &[u32], same: Option<bool>| -> Result<_, Failed> {
        let scale = ColorScale::linear(0.0, 60.0)?.with_opacity(0.5)?;
        let mut made = layer(&scene)?.with_scale(scale);
        let body = ResultSurface {
            name: "body",
            positions: &positions,
            indices,
            transform: Transform::default(),
            on: None,
        };
        let samples = SurfaceSamples::Vertices(Samples::new(values.clone()));
        made.on_surface(&scene, &body, samples)?;
        Ok(Step {
            name: name.into(),
            scene: Arc::clone(&scene),
            layers: vec![Arc::new(made)],
            against: same.map(|same| Against {
                places: vec![[1.5, -1.0, 1.0], [-1.5, 1.0, 1.0]],
                same,
            }),
            ..Step::default()
        })
    };
    Ok(vec![
        step("seen-through-near", &up, None)?,
        step("seen-through-near-first", &[up, down].concat(), Some(false))?,
        step("seen-through-far-first", &[down, up].concat(), Some(true))?,
    ])
}

/// A plate of many triangles whose values are all at one bound of the scale, with a second one at the
/// other bound that is what makes it the automatic scale.
fn at_the_bounds() -> Result<Vec<Step>, Failed> {
    const MANY: usize = 20;
    let [x, y] = PLATE;
    let mut scene = build_scene(&Board::default(), &SceneOptions::default());
    let mut mesh = Mesh::new("plate", 0);
    let along = |i: usize, far: f32| f64::from(far) * (2.0 * i as f64 / MANY as f64 - 1.0);
    for j in 0..MANY {
        for i in 0..MANY {
            let corner = |a, b| [along(i + a, x), along(j + b, y), 0.0];
            let [a, b, c, d] = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)];
            mesh.triangle(a, b, c);
            mesh.triangle(a, c, d);
        }
    }
    scene.meshes = vec![mesh];
    let data = Arc::new(Scene3dData::from_scene(
        &scene,
        &Board::default(),
        &mut NoModels,
    ));
    let Some(plate) = data.meshes.first() else {
        return Err("no plate".into());
    };
    let places: Vec<V3> = (0..60 * 40)
        .map(|k| {
            let at = |i: i32, n: i32, far: f32| {
                f64::from(far) * (1.9 * f64::from(i) / f64::from(n) - 0.93)
            };
            [at(k % 60, 60, x), at(k / 60, 40, y), 0.0]
        })
        .collect();
    let mut steps = Vec::new();
    for (name, value, other) in [("upper", 3.3, 0.0), ("lower", -5.1, 7.3)] {
        let count = plate.positions().len();
        let corners = Samples::new(vec![value; count]);
        let cells = Samples::new(vec![value, other]);
        let mut on_corners = layer(&data)?;
        on_corners.on_vertices(&data, plate.id, corners)?;
        let mut on_cells = layer(&data)?;
        on_cells.on_cells(&data, plate.id, cells, vec![0; plate.indices.len() / 3])?;
        let scale = ColorScale::linear(value.min(other), value.max(other))?;
        for (how, made) in [("corners", on_corners), ("cells", on_cells)] {
            steps.push(Step {
                name: format!("at-the-{name}-bound-{how}"),
                scene: Arc::clone(&data),
                layers: vec![Arc::new(made.with_scale(scale.clone()))],
                places: places.iter().map(|p| (*p, Reading::Value(value))).collect(),
                seen: Seen::Oblique,
                ..Step::default()
            });
        }
    }
    Ok(steps)
}

/// The two faces of a board, which are one mesh, in the 2D view from both sides.
fn both_sides() -> Result<Vec<Step>, Failed> {
    let [x, y] = PLATE;
    let board = Board {
        thickness: mm(1.6),
        outlines: vec![Contour::rect(
            Point::new(mm(-f64::from(x)), mm(-f64::from(y))),
            Point::new(mm(f64::from(x)), mm(f64::from(y))),
        )],
        ..Board::default()
    };
    let built = build_scene(&board, &SceneOptions::default());
    let scene = Arc::new(Scene3dData::from_scene(&built, &board, &mut NoModels));
    let faces = scene.meshes.iter().find(|m| &*m.name == "board_faces");
    let faces = faces.ok_or("no laminate")?;
    let values: Vec<f32> = faces
        .positions()
        .map(|[_, _, z]| if z < 0.0 { 0.0 } else { 60.0 })
        .collect();
    let mut made = layer(&scene)?;
    made.on_vertices(&scene, faces.id, Samples::new(values))?;
    let made = Arc::new(made);
    let sides = [
        ("top", Side::Top, 60.0, 0.8),
        ("bottom", Side::Bottom, 0.0, -0.8),
    ];
    let steps = sides.map(|(name, side, value, z)| Step {
        name: format!("flat-from-the-{name}"),
        scene: Arc::clone(&scene),
        layers: vec![Arc::clone(&made)],
        places: [[1.5, -1.0, z], [-1.5, 1.0, z]]
            .map(|p| (p, Reading::Value(value)))
            .to_vec(),
        seen: Seen::Flat(side),
        ..Step::default()
    });
    Ok(steps.into())
}

fn drawing_of_nothing(side: Side) -> DrawingView {
    let options = BoardOptions {
        side,
        ..BoardOptions::default()
    };
    DrawingView::new(Arc::new(board_drawing(&Board::default(), &options)))
}

/// Two frames on one surface of the host over the plate. The second uploads its values only.
fn on_a_prepared_surface() -> Result<Vec<Step>, Failed> {
    let (scene, _) = plate();
    let [x, y] = PLATE;
    let surface = SurfaceMesh::new(
        &scene,
        &ResultSurface {
            name: "result",
            positions: &[[-x, -y, 0.2], [x, -y, 0.2], [x, y, 0.2], [-x, y, 0.2]],
            indices: &[0, 1, 2, 0, 2, 3],
            transform: Transform::default(),
            on: None,
        },
    )?;
    let step = |name: &str, seen: [f32; 2], keeps_geometry| -> Result<_, Failed> {
        let mut made = layer(&scene)?;
        let samples = SurfaceSamples::Triangles(Samples::new(seen.to_vec()));
        made.on(&scene, &surface, samples)?;
        let places = [[1.5, -1.0, 0.2], [-1.5, 1.0, 0.2]].into_iter();
        Ok(Step {
            name: name.into(),
            scene: Arc::clone(&scene),
            layers: vec![Arc::new(made)],
            places: places.zip(seen.map(Reading::Value)).collect(),
            values: Some(48),
            keeps_geometry,
            ..Step::default()
        })
    };
    Ok(vec![
        step("prepared-surface", [10.0, 50.0], false)?,
        step("prepared-surface-again", [50.0, 20.0], true)?,
    ])
}

/// Marks on a plate where a point of the picture is wider than the plate above it is away. That one
/// covers the half with the second mark.
fn marks_from_far() -> Result<Vec<Step>, Failed> {
    let (scene, _) = plate();
    let [x, y] = PLATE;
    let level = |right: f32, z| -> Result<_, FieldError> {
        let surface = ResultSurface {
            name: "level",
            positions: &[[-x, -y, z], [right, -y, z], [right, y, z], [-x, y, z]],
            indices: &[0, 1, 2, 0, 2, 3],
            transform: Transform::default(),
            on: None,
        };
        SurfaceMesh::new(&scene, &surface)
    };
    let (lower, upper) = (level(x, 0.1)?, level(0.0, 0.2)?);
    let put = |surfaces: &[&SurfaceMesh], value| -> Result<_, FieldError> {
        let mut made = layer(&scene)?;
        for surface in surfaces {
            let samples = SurfaceSamples::Triangles(Samples::new(vec![value; 2]));
            made.on(&scene, surface, samples)?;
        }
        Ok(made)
    };
    let shown = Arc::new(put(&[&lower, &upper], 10.0)?);
    let marked = put(&[&lower], MARKED)?;
    let marks = Arc::new(SampleMarks::of_layer(
        &scene,
        &marked,
        &MarkChoice::default(),
    ));
    let (a, b) = (f64::from(x) / 3.0, f64::from(y) / 3.0);
    let seen = [("top", Seen::Top), ("side", Seen::Oblique)];
    let steps = seen.map(|(name, seen)| Step {
        name: format!("marks-from-the-{name}"),
        scene: Arc::clone(&scene),
        layers: vec![Arc::clone(&shown)],
        marks: Some(Marks {
            marks: Arc::clone(&marks),
            places: vec![([a, -b, 0.1], true), ([-a, b, 0.1], false)],
        }),
        seen,
        ..Step::default()
    });
    Ok(steps.into())
}

/// Shows the steps one after the other and closes the window.
pub struct Cases {
    steps: std::vec::IntoIter<Step>,
    now: Option<Step>,
    view: Scene3dView,
    flat: DrawingView,
    folder: PathBuf,
    frames: u32,
    /// What was uploaded before this step.
    before: Uploads,
    out: String,
    wrong: usize,
    last: Option<Arc<ColorImage>>,
    pictures: Pictures,
    /// Where the view was drawn.
    rect: egui::Rect,
}

fn all() -> Result<Vec<Step>, Failed> {
    let mut steps = associations()?;
    steps.extend(cycles()?);
    steps.extend(two_boards()?);
    steps.push(lines_at_a_masked_corner()?);
    steps.push(on_glass()?);
    steps.extend(seen_through()?);
    steps.extend(at_the_bounds()?);
    steps.extend(both_sides()?);
    steps.extend(on_a_prepared_surface()?);
    steps.extend(marks_from_far()?);
    Ok(steps)
}

/// Whether two readings are the same but for the rounding of places.
fn alike(a: Reading, b: Reading) -> bool {
    match (a, b) {
        (Reading::Value(a), Reading::Value(b)) => (a - b).abs() < 1e-3,
        (a, b) => a == b,
    }
}

/// Whether a place of a picture has the colour of a reading.
fn has(got: [u8; 3], scale: &ColorScale, reading: Reading) -> bool {
    match scale.paint(reading) {
        Ink::Color(want) => close(want, got),
        Ink::Masked => MASKED.into_iter().any(|m| close(m, got)),
        // No case has these.
        Ink::Missing | Ink::Below(_) | Ink::Above(_) | Ink::NotPositive | Ink::NotFinite => false,
    }
}

impl Cases {
    /// All cases, whose pictures go to `folder`.
    pub fn new(folder: PathBuf) -> Result<Self, String> {
        let steps = all().map_err(|e| e.to_string())?;
        Ok(Self {
            steps: steps.into_iter(),
            now: None,
            view: Scene3dView::new(plate().0),
            flat: drawing_of_nothing(Side::Top),
            folder,
            frames: 0,
            before: Uploads::default(),
            out: String::new(),
            wrong: 0,
            last: None,
            pictures: Pictures::default(),
            rect: egui::Rect::NOTHING,
        })
    }

    fn begin(&mut self) {
        let Some(step) = &self.now else {
            return;
        };
        if !Arc::ptr_eq(self.view.data(), &step.scene) {
            self.view.set_data(Arc::clone(&step.scene));
            self.view.fit();
        }
        self.view.camera.preset(ViewPreset::Top);
        self.view.camera.projection = Projection::Parallel;
        if let Some(lines) = &step.lines {
            let mut near = self.view.camera;
            near.fit(step.scene.bounds);
            near.target = lines.around.map(|v| v as f32);
            near.distance /= 14.0;
            self.view.restore_camera(near);
        }
        if step.seen == Seen::Oblique {
            self.view.camera.projection = Projection::Perspective;
            (self.view.camera.yaw, self.view.camera.pitch) = (-50.0, 35.0);
        }
        if let Seen::Flat(side) = step.seen {
            self.flat = drawing_of_nothing(side);
            let [x, y, _] = step.scene.to_board([0.0; 3]);
            self.flat.restore_camera(Camera2d {
                center: [x, y],
                scale: 60.0,
                ..self.flat.camera
            });
            self.flat.set_fields(&step.scene, step.layers.clone());
        }
        self.view.set_fields(step.layers.clone());
        let lines = step.lines.iter();
        let lines = lines.map(|l| (Arc::clone(&l.layer), l.layer.snapshot()));
        self.view.set_vectors(lines.collect());
        let marks = step.marks.iter().map(|m| Arc::clone(&m.marks));
        self.view.set_sample_marks(marks.collect());
        if step.marks.is_some() {
            let mut far = self.view.camera;
            far.fit(step.scene.bounds);
            far.distance *= 12.0;
            self.view.restore_camera(far);
        }
        self.frames = 0;
        self.before = self.view.uploads();
    }

    fn check(&mut self, step: &Step, image: &ColorImage, density: f32) -> Result<(), Failed> {
        let mut said = Vec::new();
        let scale = step.layers.last().map(|l| l.scale().clone());
        for (place, want) in &step.places {
            let place = place.map(|v| v as f32);
            let (at, probe) = if let Seen::Flat(_) = step.seen {
                let [x, y, _] = step.scene.to_board(place);
                let on_board = [x, y];
                let at = self.flat.camera.to_screen(self.rect, on_board);
                (Some(at), self.flat.probe_at(on_board))
            } else {
                let at = self.view.project(place);
                (at, at.and_then(|at| self.view.probe_at(at)))
            };
            let (Some(at), Some(scale)) = (at, &scale) else {
                said.push(format!("{place:?} is not seen"));
                continue;
            };
            let probe = probe.map(|p| p.reading);
            if !probe.is_some_and(|p| alike(p, *want)) {
                said.push(format!("{place:?} reads {probe:?}, not {want:?}"));
            }
            let got = pixel(image, at, density);
            if !has(got, scale, *want) {
                said.push(format!("{place:?} is drawn {got:?}, not as {want:?}"));
            }
        }
        for (place, want) in step.lines.iter().flat_map(|l| &l.places) {
            let at = self.view.project(place.map(|v| v as f32));
            // A line is thin, so it may run just beside the pixel of its middle.
            let around = if *want { -1..=1 } else { 0..=0 };
            let mut near = around
                .clone()
                .flat_map(|i| around.clone().map(move |j| egui::vec2(i as f32, j as f32)));
            let yellow = |[r, _, b]: [u8; 3]| r > 150 && b < 40;
            let is_drawn = at.map(|at| near.any(|by| yellow(pixel(image, at + by, density))));
            if is_drawn != Some(*want) {
                said.push(format!(
                    "{place:?}: a line is drawn {is_drawn:?}, not {want}"
                ));
            }
        }
        for (place, want) in step.marks.iter().flat_map(|m| &m.places) {
            let at = self.view.project(place.map(|v| v as f32));
            let ink = |at| pixel(image, at, density);
            let is_mark = |at| {
                let scale = scale.as_ref();
                scale.is_some_and(|s| has(ink(at), s, Reading::Value(MARKED)))
            };
            // The middle and near the rim on each side.
            let around = [(0.0, 0.0), (2.0, 0.0), (-2.0, 0.0), (0.0, 2.0), (0.0, -2.0)];
            let drawn = at.map(|at| around.map(|(x, y)| is_mark(at + egui::vec2(x, y))));
            if drawn != Some([*want; 5]) {
                said.push(format!("{place:?}: a mark is drawn {drawn:?}, not {want}"));
            }
        }
        if let (Some(against), Some(last)) = (&step.against, &self.last) {
            for place in &against.places {
                let at = self.view.project(place.map(|v| v as f32));
                let colours = at.map(|at| [image, &**last].map(|i| pixel(i, at, density)));
                if colours.is_none_or(|[now, before]| close(now, before) != against.same) {
                    let same = against.same;
                    said.push(format!("{place:?}: {colours:?}, the same: not {same}"));
                }
            }
        }
        let uploads = self.view.uploads();
        let uploaded = uploads.values - self.before.values;
        if step.keeps_geometry && uploads.geometry != self.before.geometry {
            said.push("triangles uploaded".into());
        }
        if step.values.is_some_and(|most| uploaded > most) {
            said.push(format!("{uploaded} bytes of values uploaded"));
        }
        let held = self.view.gpu_memory().fields;
        let lines = step.lines.as_ref().map_or(0, |l| l.places.len());
        let against = step.against.as_ref().map_or(0, |a| a.places.len());
        let marks = step.marks.as_ref().map_or(0, |m| m.places.len());
        let places = step.places.len() + lines + against + marks;
        let state = if said.is_empty() { "ok   " } else { "WRONG" };
        writeln!(
            self.out,
            "{state} {:<24} {places:>3} places {uploaded:>8} B uploaded {held:>8} B held",
            step.name
        )?;
        for line in &said {
            writeln!(self.out, "      {line}")?;
        }
        self.wrong += usize::from(!said.is_empty());
        viewer_shell::save(&self.folder, &step.name, image)?;
        Ok(())
    }

    fn advance(&mut self, ctx: &egui::Context) -> Result<bool, Failed> {
        if let Some(image) = self.pictures.take()?
            && let Some(step) = self.now.take()
        {
            self.check(&step, &image, ctx.pixels_per_point())?;
            self.last = Some(image);
        }
        if self.now.is_none() {
            self.now = self.steps.next();
            self.begin();
        }
        self.frames += 1;
        if self.frames == FRAMES {
            self.pictures.request(ctx);
        }
        Ok(self.now.is_some())
    }
}

impl Script for Cases {
    fn step(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) -> Result<Option<String>, String> {
        use eframe::glow::HasContext as _;
        if self.out.is_empty()
            && let Some(gl) = frame.gl()
        {
            let software = std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some();
            let name = &gl.version().vendor_info;
            self.out = format!("OpenGL {name}, software renderer: {software}\n");
        }
        if self.advance(ui.ctx()).map_err(|e| e.to_string())? {
            self.rect = ui.available_rect_before_wrap();
            if let Some(Seen::Flat(_)) = self.now.as_ref().map(|s| s.seen) {
                self.flat.show(ui, &Highlight::default(), &[]);
            } else {
                self.view.show(ui, &BTreeSet::new());
            }
            return Ok(None);
        }
        let table = std::mem::take(&mut self.out);
        if self.wrong == 0 {
            Ok(Some(table))
        } else {
            Err(table)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_case_has_places_and_layers_of_its_scene() {
        let steps = all().unwrap();
        assert_eq!(steps.len(), 56);
        for s in &steps {
            let lines = s.lines.as_ref().map_or(0, |l| l.places.len());
            let against = s.against.as_ref().map_or(0, |a| a.places.len());
            let marks = s.marks.as_ref().map_or(0, |m| m.places.len());
            let is_first = s.name == "seen-through-near";
            assert!(
                s.places.len() + lines + against + marks >= 2 || is_first,
                "{}",
                s.name
            );
            let revision = s.scene.revision();
            assert!(
                s.layers.iter().all(|l| l.revision() == revision),
                "{}",
                s.name
            );
        }
    }
}
