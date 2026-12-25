//! The scenes of the cases. Lengths are in millimetres.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use ecad_field::geometry::{add, dot, length, scaled, sub, unit};
use ecad_field::{ColorScale, FieldError, FieldInfo, FrameId, Palette, Plane, Samples, V3};
use pcb_scene3d::mesh::{Mesh, circle};

use super::Case;
use super::electric::{EPSILON_0, Plates, Section, Traces};
use super::lesson::{
    Body, CURRENT, ELECTRIC, Legend, Lesson, Look, MAGNETIC, Moment, Moments, PATH, Row, Vectors,
    along, arrows, info, lines, out_of_sphere, scene, slice, surface, swinging_slice, ways,
};
use super::magnetic::{Bar, MU_0, of_strip, of_wire};
use super::solids::{ball, bar, block, ring, sphere, tube};
use crate::fields::FRAMES;

const COPPER: [f32; 4] = [0.82, 0.5, 0.25, 1.0];
const LAMINATE: [f32; 4] = [0.2, 0.46, 0.3, 1.0];
const PLUS: [f32; 4] = [0.85, 0.25, 0.22, 1.0];
const MINUS: [f32; 4] = [0.25, 0.42, 0.85, 1.0];

/// The same colour, seen through.
fn clear([r, g, b, _]: [f32; 4], opacity: f32) -> [f32; 4] {
    [r, g, b, opacity]
}

fn row(name: &'static str, value: f64, unit: &'static str) -> Row {
    Row { name, value, unit }
}

/// The plane through the origin with x to the right and z up.
fn upright() -> Result<Plane, FieldError> {
    Plane::with_u([0.0; 3], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0])
}

/// The plane at `x` with y to the right and z up.
fn across(x: f64) -> Result<Plane, FieldError> {
    Plane::with_u([x, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
}

fn strength(scale: Result<ColorScale, FieldError>, unit: &str) -> Result<ColorScale, FieldError> {
    scale?.with_unit(unit).with_opacity(0.92)
}

/// Names of the moments of a field that swings `hertz` times a second.
fn turn(hertz: f64) -> Vec<FrameId> {
    (0..FRAMES)
        .map(|index| FrameId {
            index,
            time: None,
            frequency: Some(hertz),
            phase: Some(index as f64 * 360.0 / FRAMES as f64),
        })
        .collect()
}

fn angle(frame: &FrameId) -> f64 {
    frame.phase.unwrap_or(0.0).to_radians()
}

/// A field that stands still: one moment.
fn still(moment: Moment) -> (Vec<FrameId>, Moments) {
    let moments = Moments::new(move |_| Ok(moment.clone()));
    (vec![FrameId::default()], moments)
}

/// The unit vector around the z axis, and the distance from it.
fn around([x, y, _]: V3) -> (V3, f64) {
    let r = x.hypot(y);
    if r > 0.0 {
        ([-y / r, x / r, 0.0], r)
    } else {
        ([0.0; 3], 0.0)
    }
}

/// Computes a case.
///
/// # Errors
/// When a size here makes no field, which the tests rule out.
pub fn lesson(case: Case) -> Result<Lesson, FieldError> {
    match case {
        Case::Coil => coil(),
        Case::Trace => trace(),
        Case::Plates => plates(),
        Case::Traces => traces(),
        Case::Charge => charge(),
        Case::Magnet => magnet(),
        Case::Induction => induction(),
        Case::Displacement => displacement(),
        Case::Wave => wave(),
    }
}

const TURNS: f64 = 8.0;
const COIL_RADIUS: f64 = 5.0;
const COIL_LENGTH: f64 = 16.0;

/// Where the wire is after this part of its length, as far from the axis as `radius`. It starts and
/// ends at the bottom.
fn on_coil(part: f64, radius: f64) -> V3 {
    let (sin, cos) = (part * TURNS * TAU).sin_cos();
    [COIL_LENGTH * (part - 0.5), -radius * sin, -radius * cos]
}

/// The way of the current: along x around the axis.
fn winding(pieces: u32) -> Vec<V3> {
    let count = (TURNS as u32) * pieces;
    (0..=count)
        .map(|i| on_coil(f64::from(i) / f64::from(count), COIL_RADIUS))
        .collect()
}

/// Places on the outside of the wire with the way of the current there, one for each turn at the front
/// and at the back.
fn current_marks() -> Vec<(V3, V3)> {
    let parts = (0..TURNS as u32 * 2).map(|k| (f64::from(k) + 0.5) / (TURNS * 2.0));
    let mark = |part| {
        let [here, next] = [0.0, 1e-5].map(|on| on_coil(part + on, COIL_RADIUS + 0.75));
        (here, unit(sub(next, here)).unwrap_or_default())
    };
    parts.map(mark).collect()
}

fn coil() -> Result<Lesson, FieldError> {
    let wire = winding(32);
    let field = |p: V3| of_wire(&wire, 1.0, p);
    let half = COIL_LENGTH / 2.0;
    let view = [[-18.0, -6.0, -11.0], [18.0, 6.0, 11.0]];
    let mut drawn = winding(48);
    drawn.insert(0, [-half, 0.0, -11.0]);
    drawn.push([half, 0.0, -11.0]);
    let scene = scene(vec![(tube("coil", &drawn, 0.35), COPPER)], view);
    let scale = strength(ColorScale::linear(0.0, 0.8), "mT")?.with_palette(Palette::Magma);
    let name = info("|B|", "mT", FrameId::default());
    let plane = slice(
        &scene,
        name,
        &scale,
        &upright()?,
        [[-19.0, -11.0], [19.0, 11.0]],
        |p| Some(length(field(p))),
    )?;
    let mut seeds = Vec::new();
    for (out, count) in [(1.2, 4), (3.6, 8)] {
        seeds.extend((0..count).map(|k| {
            let (sin, cos) = (TAU * (f64::from(k) + 0.25) / f64::from(count)).sin_cos();
            [-0.01, out * sin, out * cos]
        }));
    }
    let name = info("B", "mT", FrameId::default());
    let room = [[-26.0, -20.0, -20.0], [26.0, 20.0, 20.0]];
    // The turns are a helix, so a line does not quite close. It ends where it started its lap.
    let is_done = |[x, y, z]: V3| (0.0..0.6).contains(&x) && y.hypot(z) < COIL_RADIUS;
    let lines = lines(&scene, name, MAGNETIC, room, &seeds, |p| {
        (!is_done(p)).then(|| field(p))
    })?;
    let onward = current_marks();
    let on_wire: Vec<V3> = onward.iter().map(|(p, _)| *p).collect();
    let look = Look {
        mm_per_unit: 2.4,
        longest: 2.4,
        color: CURRENT,
    };
    let name = info("I", "A", FrameId::default());
    let flow = arrows(&scene, name, look, &on_wire, |p| {
        let found = onward.iter().find(|(at, _)| length(sub(*at, p)) < 1e-9);
        found.map_or([0.0; 3], |(_, way)| *way)
    })?;
    let simple = MU_0 * TURNS / (COIL_LENGTH.powi(2) + 4.0 * COIL_RADIUS.powi(2)).sqrt();
    let (frames, moments) = still(Moment {
        planes: vec![plane],
        arrows: vec![flow],
        rows: vec![
            row(
                "B in the middle, from the wire",
                length(field([0.0; 3])),
                "mT",
            ),
            row("μ₀NI / √(L² + 4R²)", simple, "mT"),
            row("B at the ends", length(field([half, 0.0, 0.0])), "mT"),
        ],
        ..Moment::default()
    });
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "|B|",
            scale,
        }],
        lines: vec![lines],
        labels: vec![([half + 1.4, 0.0, -9.0], "I", CURRENT)],
        frames,
        moments,
        inks: vec![("Lines of B", MAGNETIC), ("Current I", CURRENT)],
    })
}

/// Half of the width shown of a cut board, and how far it goes back from the cut.
const BOARD_HALF: f64 = 12.0;
const BOARD_BACK: f64 = -34.0;
const BOARD_THICK: f64 = 1.6;
/// Copper is drawn thicker than its 35 µm so that it is seen.
const COPPER_THICK: f64 = 0.12;

/// The board, cut open at x = 0, with traces between these places in y.
fn cut_board(tracks: &[([f64; 2], [f32; 4])]) -> Vec<Body> {
    let low = [BOARD_BACK, -BOARD_HALF, -BOARD_THICK];
    let mut bodies = vec![(block("board", low, [0.0, BOARD_HALF, 0.0]), LAMINATE)];
    bodies.extend(tracks.iter().map(|([from, to], color)| {
        let low = [BOARD_BACK, *from, 0.0];
        (block("trace", low, [0.0, *to, COPPER_THICK]), *color)
    }));
    bodies
}

fn trace() -> Result<Lesson, FieldError> {
    const WIDTH: f64 = 2.0;
    // The strip lies in the middle of its copper.
    let middle = COPPER_THICK / 2.0;
    let field = |[_, y, z]: V3| {
        let [y, z] = of_strip(WIDTH, 1.0, [y, z - middle]);
        [0.0, y, z]
    };
    let view = [[BOARD_BACK, -BOARD_HALF, -7.0], [0.0, BOARD_HALF, 7.0]];
    let half = WIDTH / 2.0;
    let scene = scene(cut_board(&[([-half, half], COPPER)]), view);
    let scale = strength(ColorScale::linear(0.0, 0.3), "mT")?.with_palette(Palette::Magma);
    let name = || info("|B|", "mT", FrameId::default());
    let size = |p: V3| Some(length(field(p)));
    let cut = slice(
        &scene,
        name(),
        &scale,
        &across(0.02)?,
        [[-BOARD_HALF, -7.0], [BOARD_HALF, 7.0]],
        size,
    )?;
    let on_board = Plane::with_u([0.0, 0.0, 0.02], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])?;
    let mut planes = vec![cut];
    for side in [[-BOARD_HALF, -half], [half, BOARD_HALF]] {
        let area = [[BOARD_BACK, side[0]], [0.0, side[1]]];
        planes.push(slice(&scene, name(), &scale, &on_board, area, size)?);
    }
    let mut seeds = Vec::new();
    for x in [0.1, -11.0, -22.0, -33.0] {
        seeds.extend([1.4, 2.6, 4.2, 6.4].map(|z| [x, 0.0, z + middle]));
    }
    let room = [[-40.0, -14.0, -14.0], [4.0, 14.0, 14.0]];
    let name = info("B", "mT", FrameId::default());
    let lines = lines(&scene, name, MAGNETIC, room, &seeds, |p| Some(field(p)))?;
    let flow: Vec<V3> = [-32.0, -24.0, -16.0, -8.0].map(|x| [x, 0.0, 0.35]).to_vec();
    let look = Look {
        mm_per_unit: 5.0,
        longest: 5.0,
        color: CURRENT,
    };
    let name = info("I", "A", FrameId::default());
    let flow = arrows(&scene, name, look, &flow, |_| [1.0, 0.0, 0.0])?;
    let way: Vec<V3> = ring(4.0, 0.0, 720)
        .into_iter()
        .map(|[y, z, _]| [0.0, y, z + middle])
        .collect();
    let above = |h: f64| length(field([0.0, 0.0, h + middle]));
    let (frames, moments) = still(Moment {
        planes,
        arrows: vec![flow],
        rows: vec![
            row(
                "∮ B · dl, 4 mm around the trace",
                along(&way, field),
                "mT mm",
            ),
            row("μ₀ I", MU_0, "mT mm"),
            row("B 1 mm above the trace", above(1.0), "mT"),
            row("B 5 mm above the trace", above(5.0), "mT"),
        ],
        ..Moment::default()
    });
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "|B|",
            scale,
        }],
        lines: vec![lines],
        labels: vec![([-9.5, 0.0, 1.6], "I", CURRENT)],
        frames,
        moments,
        inks: vec![("Lines of B", MAGNETIC), ("Current I", CURRENT)],
    })
}

/// A wrong size, for solvers that find no charge.
const NO_CHARGE: FieldError = FieldError::Range;

fn plates() -> Result<Lesson, FieldError> {
    const SIDE: f64 = 12.0;
    const GAP: f64 = 4.0;
    const VOLTS: f64 = 100.0;
    const THICK: f64 = 0.3;
    let charged = Plates::new(SIDE, GAP, VOLTS).ok_or(NO_CHARGE)?;
    let field = |p: V3| charged.at(p);
    let view = [[-14.0, -6.0, -9.0], [14.0, 6.0, 9.0]];
    let half = SIDE / 2.0;
    let plate = |name: &str, z: f64| block(name, [-half, -half, z], [half, half, z + THICK]);
    let bodies = vec![
        (plate("upper plate", GAP / 2.0), clear(PLUS, 0.5)),
        (plate("lower plate", -GAP / 2.0 - THICK), clear(MINUS, 0.5)),
    ];
    let scene = scene(bodies, view);
    let scale = strength(ColorScale::linear(0.0, 40.0), "V/mm")?;
    let name = info("|E|", "V/mm", FrameId::default());
    let is_metal =
        |[x, _, z]: V3| x.abs() < half && (GAP / 2.0..GAP / 2.0 + THICK).contains(&z.abs());
    let plane = slice(
        &scene,
        name,
        &scale,
        &upright()?,
        [[-14.0, -9.0], [14.0, 9.0]],
        |p| (!is_metal(p)).then(|| length(field(p))),
    )?;
    let mut seeds = Vec::new();
    let places = [-5.7, -3.4, -1.1, 1.1, 3.4, 5.7];
    for x in places {
        seeds.extend([-5.7, -1.9, 1.9, 5.7].map(|y| [x, y, 0.0]));
    }
    // Lines that go around the edges, from the upper face of the upper plate.
    for k in [-3.0, 0.0, 3.0] {
        for edge in [-5.2, 5.2] {
            seeds.extend([[edge, k, 2.35], [k, edge, 2.35]]);
        }
    }
    let room = [[-16.0, -16.0, -12.0], [16.0, 16.0, 12.0]];
    let name = || info("E", "V/mm", FrameId::default());
    let lines = lines(&scene, name(), ELECTRIC, room, &seeds, |p| {
        let near = |k: usize| p[k].abs() < half;
        let in_plate = (p[2].abs() - GAP / 2.0).abs() < 0.03 && near(0) && near(1);
        (!in_plate).then(|| field(p))
    })?;
    let middle = length(field([0.0; 3]));
    let (frames, moments) = still(Moment {
        planes: vec![plane],
        rows: vec![
            row("E in the middle", middle, "V/mm"),
            row("V / d", VOLTS / GAP, "V/mm"),
            row("C = Q / V", charged.capacitance(), "pF"),
            row(
                "ε₀ A / d, without edges",
                EPSILON_0 * SIDE * SIDE / GAP,
                "pF",
            ),
        ],
        ..Moment::default()
    });
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "|E|",
            scale,
        }],
        lines: vec![lines],
        labels: vec![
            ([-7.9, -6.0, 2.2], "+50 V", [255, 150, 140]),
            ([-7.9, -6.0, -2.2], "−50 V", [150, 180, 255]),
        ],
        frames,
        moments,
        inks: vec![("Lines of E", ELECTRIC)],
    })
}

fn traces() -> Result<Lesson, FieldError> {
    let section = Section {
        width: 1.0,
        thickness: COPPER_THICK,
        gap: 1.0,
        board: [2.0 * BOARD_HALF, BOARD_THICK],
        permittivity: 4.4,
    };
    let solved = |permittivity: f64| {
        Traces::new(
            Section {
                permittivity,
                ..section
            },
            5.0,
        )
        .ok_or(NO_CHARGE)
    };
    let (charged, in_air) = (solved(section.permittivity)?, solved(1.0)?);
    let field = |[_, y, z]: V3| {
        let [y, z] = charged.at([y, z]);
        [0.0, y, z]
    };
    let sides = [([0.5, 1.5], PLUS), ([-1.5, -0.5], MINUS)];
    let mut bodies = cut_board(&sides);
    for body in &mut bodies {
        // A shorter piece of a narrower board, as the field is small.
        for p in &mut body.0.positions {
            p[0] *= 0.42;
            p[1] = p[1].clamp(-5.0, 5.0);
        }
    }
    let back = BOARD_BACK * 0.42;
    let view = [[back, -5.0, -3.2], [0.0, 5.0, 3.4]];
    let scene = scene(bodies, view);
    let scale = strength(ColorScale::linear(0.0, 6.0), "V/mm")?;
    let name = || info("|E|", "V/mm", FrameId::default());
    let size = |p: V3| (!charged.is_metal([p[1], p[2]])).then(|| length(field(p)));
    let area = [[-5.0, -3.2], [5.0, 3.4]];
    let mut planes = vec![slice(&scene, name(), &scale, &across(0.01)?, area, size)?];
    let on_board = Plane::with_u([0.0, 0.0, 0.01], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])?;
    for side in [[-5.0, -1.5], [-0.5, 0.5], [1.5, 5.0]] {
        let area = [[back, side[0]], [0.0, side[1]]];
        planes.push(slice(&scene, name(), &scale, &on_board, area, size)?);
    }
    let mut seeds = Vec::new();
    for x in [0.05, back * 0.33, back * 0.66, back] {
        seeds.extend([0.35, 0.7, 1.2, 1.9, 2.9].map(|z| [x, 0.0, z]));
    }
    // Only the cut shows the inside of the board.
    seeds.extend([-0.25, -0.6, -1.05, -1.5, -2.2].map(|z| [0.05, 0.0, z]));
    let room = [[-20.0, -7.0, -6.0], [2.0, 7.0, 7.0]];
    let name = info("E", "V/mm", FrameId::default());
    let lines = lines(&scene, name, ELECTRIC, room, &seeds, |p| {
        (!charged.is_metal([p[1], p[2]])).then(|| field(p))
    })?;
    let bridge: Vec<V3> = (0..=400)
        .map(|i| [0.0, 0.5 - f64::from(i) / 400.0, 0.06])
        .collect();
    let (frames, moments) = still(Moment {
        planes,
        rows: vec![
            row("∫ E · dl across the gap", along(&bridge, field), "V"),
            row(
                "C of each cm on the board",
                charged.capacitance() * 10.0,
                "pF",
            ),
            row(
                "The same without the board",
                in_air.capacitance() * 10.0,
                "pF",
            ),
        ],
        ..Moment::default()
    });
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "|E|",
            scale,
        }],
        lines: vec![lines],
        labels: vec![
            ([0.0, 2.1, 0.75], "+2.5 V", [255, 150, 140]),
            ([0.0, -2.1, 0.75], "−2.5 V", [150, 180, 255]),
        ],
        frames,
        moments,
        inks: vec![("Lines of E", ELECTRIC)],
    })
}

/// Points spread evenly over a sphere.
fn spread(center: V3, radius: f64, count: u32) -> Vec<V3> {
    let golden = PI * (3.0 - 5.0_f64.sqrt());
    (0..count)
        .map(|i| {
            let up = 1.0 - 2.0 * (f64::from(i) + 0.5) / f64::from(count);
            let out = (1.0 - up * up).sqrt();
            let (sin, cos) = (golden * f64::from(i)).sin_cos();
            add(center, scaled([out * cos, out * sin, up], radius))
        })
        .collect()
}

/// A sphere coloured by what passes through it, outward positive.
fn through_sphere(
    scene: &ecad_egui::Scene3dData,
    info: FieldInfo,
    scale: &ColorScale,
    center: V3,
    radius: f64,
    field: impl Fn(V3) -> V3,
) -> Result<std::sync::Arc<ecad_egui::FieldLayer>, FieldError> {
    let shape = sphere(center, radius);
    let out = |p: &V3| dot(field(*p), scaled(sub(*p, center), 1.0 / radius)) as f32;
    let values = Samples::new(shape.0.iter().map(out).collect::<Vec<_>>());
    surface(scene, info, scale, &shape, values).map(Arc::new)
}

fn charge() -> Result<Lesson, FieldError> {
    const PICOCOULOMBS: f64 = 10.0;
    let at = [-4.0, 0.0, 0.0];
    let field = |p: V3| {
        let away = sub(p, at);
        let r = length(away).max(1e-6);
        scaled(away, PICOCOULOMBS / (4.0 * PI * EPSILON_0 * r.powi(3)))
    };
    let view = [[-11.0, -5.0, -6.0], [9.0, 5.0, 6.0]];
    let scene = scene(vec![(ball("charge", at, 0.6), PLUS)], view);
    let scale = ColorScale::symmetric(10.5)?
        .with_unit("V/mm")
        .with_opacity(0.6)?;
    let name = || info("E · n", "V/mm", FrameId::default());
    let holds = ([-5.0, 0.0, 0.0], 4.0);
    let empty = ([3.4, 0.0, 0.0], 3.2);
    let mut surfaces = Vec::new();
    for (center, radius) in [holds, empty] {
        surfaces.push(through_sphere(
            &scene,
            name(),
            &scale,
            center,
            radius,
            field,
        )?);
    }
    let room = [[-14.0, -10.0, -10.0], [14.0, 10.0, 10.0]];
    let name = || info("E", "V/mm", FrameId::default());
    let mut seeds = spread(at, 0.7, 30);
    // Some that surely meet the sphere on the right.
    seeds.extend([-0.18, 0.0, 0.18].map(|z| add(at, [0.68, 0.0, z])));
    let lines = lines(&scene, name(), ELECTRIC, room, &seeds, |p| Some(field(p)))?;
    let (frames, moments) = still(Moment {
        surfaces,
        rows: vec![
            row(
                "∮ E · dA, left sphere",
                out_of_sphere(holds.0, holds.1, field),
                "V mm",
            ),
            row("Q / ε₀", PICOCOULOMBS / EPSILON_0, "V mm"),
            row(
                "∮ E · dA, right sphere",
                out_of_sphere(empty.0, empty.1, field),
                "V mm",
            ),
        ],
        ..Moment::default()
    });
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "E · n",
            scale,
        }],
        lines: vec![lines],
        labels: vec![
            ([-4.0, 0.0, 0.0], "+Q", [255, 235, 230]),
            ([3.4, 0.0, 0.0], "no charge", PATH),
        ],
        frames,
        moments,
        inks: vec![("Lines of E", ELECTRIC)],
    })
}

fn magnet() -> Result<Lesson, FieldError> {
    let steel = Bar {
        radius: 2.0,
        half: 5.0,
        remanence: 1000.0,
    };
    let field = |p: V3| steel.at(p);
    let view = [[-11.0, -7.0, -10.0], [11.0, 7.0, 11.0]];
    let bodies = vec![
        (
            bar("north", steel.radius, 0.0, steel.half),
            clear(PLUS, 0.6),
        ),
        (
            bar("south", steel.radius, -steel.half, 0.0),
            clear(MINUS, 0.6),
        ),
    ];
    let scene = scene(bodies, view);
    let scale = ColorScale::symmetric(200.0)?
        .with_unit("mT")
        .with_opacity(0.6)?;
    let name = info("B · n", "mT", FrameId::default());
    // It meets the wall of the bar, where the field jumps, at 30 degrees: between two rows of the sum.
    let (center, radius) = ([0.0, 0.0, steel.half], 2.0 * steel.radius);
    let around_pole = through_sphere(&scene, name, &scale, center, radius, field)?;
    let mut seeds = Vec::new();
    for (out, count) in [(0.6, 4), (1.3, 6), (1.75, 8)] {
        seeds.extend((0..count).map(|k| {
            let (sin, cos) = (TAU * f64::from(k) / f64::from(count)).sin_cos();
            [out * cos, out * sin, 0.0]
        }));
    }
    let room = [[-16.0, -16.0, -18.0], [16.0, 16.0, 18.0]];
    let name = info("B", "mT", FrameId::default());
    let lines = lines(&scene, name, MAGNETIC, room, &seeds, |p| Some(field(p)))?;
    // The upper and the lower part of the sphere's sum.
    let part = |out: bool| {
        out_of_sphere(center, radius, |p| {
            let b = field(p);
            if (dot(b, sub(p, center)) > 0.0) == out {
                b
            } else {
                [0.0; 3]
            }
        })
    };
    let (leaves, enters) = (part(true), part(false));
    let (frames, moments) = still(Moment {
        surfaces: vec![around_pole],
        rows: vec![
            row("Leaves the sphere", leaves, "mT mm²"),
            row("Enters it", enters, "mT mm²"),
            row("∮ B · dA", out_of_sphere(center, radius, field), "mT mm²"),
        ],
        ..Moment::default()
    });
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "B · n",
            scale,
        }],
        lines: vec![lines],
        labels: vec![
            ([0.0, 0.0, 3.0], "N", [255, 235, 230]),
            ([0.0, 0.0, -3.0], "S", [230, 238, 255]),
        ],
        frames,
        moments,
        inks: vec![("Lines of B", MAGNETIC)],
    })
}

/// The slope of a sum over time at an angle of the turn, for `omega` radians a second.
fn change(omega: f64, at: f64, sum: impl Fn(f64) -> f64) -> f64 {
    const STEP: f64 = 1e-4;
    (sum(at + STEP) - sum(at - STEP)) / (2.0 * STEP) * omega
}

/// What passes upward through a round disc in the plane `z`.
fn through_disc(radius: f64, z: f64, field: impl Fn(V3) -> V3) -> f64 {
    const RINGS: u32 = 60;
    const AROUND: u32 = 48;
    let step = radius / f64::from(RINGS);
    let mut sum = 0.0;
    for i in 0..RINGS {
        let r = (f64::from(i) + 0.5) * step;
        for k in 0..AROUND {
            let (sin, cos) = (TAU * f64::from(k) / f64::from(AROUND)).sin_cos();
            sum += field([r * cos, r * sin, z])[2] * r * step * TAU / f64::from(AROUND);
        }
    }
    sum
}

/// A flat round disc.
fn disc(radius: f64, z: f64) -> (Vec<V3>, Vec<u32>) {
    let mut mesh = Mesh::new("disc", 0);
    mesh.flat(&[circle([0.0, 0.0], radius, 72)], z, true);
    let points = mesh.positions.iter().map(|p| p.map(f64::from)).collect();
    (points, mesh.indices)
}

const CORE: f64 = 5.0;
/// Peak of the field in the core, mT.
const CORE_FIELD: f64 = 100.0;

/// The magnetic field in the core and the electric field around it, in mT and V/m.
fn induced(omega: f64, at: f64, p: V3) -> (V3, V3) {
    let (way, r) = around(p);
    let inside = r <= CORE;
    let up = if inside { CORE_FIELD * at.cos() } else { 0.0 };
    // mT mm / s is 1e-6 V/m.
    let slope = -omega * CORE_FIELD * at.sin() * 1e-6;
    let reach = if inside { r } else { CORE * CORE / r };
    ([0.0, 0.0, up], scaled(way, -slope * reach / 2.0))
}

fn induction() -> Result<Lesson, FieldError> {
    const HERTZ: f64 = 1000.0;
    const LOOP: f64 = 8.0;
    let omega = TAU * HERTZ;
    let view = [[-10.5, -10.5, -5.5], [10.5, 10.5, 5.5]];
    let bodies = vec![
        (bar("core", CORE, -4.0, 4.0), [0.6, 0.65, 0.72, 0.16]),
        (tube("loop", &ring(LOOP, 0.0, 96), 0.28), COPPER),
    ];
    let scene = scene(bodies, view);
    let frames = turn(HERTZ);
    let scale = ColorScale::symmetric(CORE_FIELD as f32)?
        .with_unit("mT")
        .with_opacity(0.85)?;
    let flat = disc(CORE, 0.0);
    let up: Vec<V3> = (spread_disc(CORE - 0.6, 14).into_iter())
        .map(|[x, y]| [x, y, 0.0])
        .collect();
    let circles: Vec<V3> = [(2.5, 8), (5.0, 14), (8.0, 20)]
        .into_iter()
        .flat_map(|(r, count)| ring(r, 0.35, count).into_iter().skip(1))
        .collect();
    let b_look = Look {
        mm_per_unit: 5.0 / CORE_FIELD,
        longest: 5.0,
        color: MAGNETIC,
    };
    let peak = omega * CORE_FIELD * 1e-6 * CORE / 2.0;
    let e_look = Look {
        mm_per_unit: 2.4 / peak,
        longest: 2.5,
        color: ELECTRIC,
    };
    let path = ring(LOOP, 0.0, 720);
    let (shown_in, colors) = (Arc::clone(&scene), scale.clone());
    let moments = Moments::new(move |frame| {
        let (scene, scale) = (&shown_in, &colors);
        let at = angle(frame);
        let level = (CORE_FIELD * at.cos()) as f32;
        let shown = surface(
            scene,
            info("B up", "mT", *frame),
            scale,
            &flat,
            Samples::new(vec![level; flat.0.len()]),
        )?;
        let b = arrows(scene, info("B", "mT", *frame), b_look, &up, |p| {
            induced(omega, at, p).0
        })?;
        let e = arrows(scene, info("E", "V/m", *frame), e_look, &circles, |p| {
            induced(omega, at, p).1
        })?;
        // V/m times mm is mV, and mT mm² / s is 1e-6 mV.
        let sum = along(&path, |p| induced(omega, at, p).1);
        let flux = |at: f64| through_disc(CORE, 0.0, |p| induced(omega, at, p).0);
        Ok(Moment {
            surfaces: vec![Arc::new(shown)],
            arrows: vec![b, e],
            rows: vec![
                row("∮ E · dl along the loop", sum, "mV"),
                row("− dΦ/dt", -change(omega, at, flux) * 1e-6, "mV"),
                row("B in the core", f64::from(level), "mT"),
            ],
            ..Moment::default()
        })
    });
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "B up",
            scale,
        }],
        lines: Vec::new(),
        labels: vec![([0.0, -8.0, 0.0], "loop", [240, 190, 140])],
        frames,
        moments,
        inks: vec![("B", MAGNETIC), ("E", ELECTRIC)],
    })
}

/// Points spread evenly over a disc.
fn spread_disc(radius: f64, count: u32) -> Vec<[f64; 2]> {
    let golden = PI * (3.0 - 5.0_f64.sqrt());
    (0..count)
        .map(|i| {
            let r = radius * ((f64::from(i) + 0.5) / f64::from(count)).sqrt();
            let (sin, cos) = (golden * f64::from(i)).sin_cos();
            [r * cos, r * sin]
        })
        .collect()
}

const ROUND_PLATE: f64 = 5.0;
const ROUND_GAP: f64 = 1.5;
/// Peak current in A.
const CHARGING: f64 = 1e-3;

/// The part of B that goes with the current, in nT at its peak, around the wire and the gap.
fn around_wire(p: V3) -> V3 {
    const WIRE: f64 = 0.35;
    let (way, r) = around(p);
    let across = if p[2].abs() < ROUND_GAP {
        ROUND_PLATE
    } else {
        WIRE
    };
    let reach = if r < across {
        r / (across * across)
    } else {
        1.0 / r
    };
    scaled(way, MU_0 * CHARGING / TAU * reach * 1e6)
}

/// The part of E in the gap that goes with the sine, V/mm at its peak.
fn in_gap(omega: f64, p: V3) -> V3 {
    let (_, r) = around(p);
    let inside = r < ROUND_PLATE && p[2].abs() < ROUND_GAP;
    // A coulomb is 1e12 pC.
    let charge = CHARGING / omega * 1e12;
    let up = charge / (EPSILON_0 * PI * ROUND_PLATE * ROUND_PLATE);
    [0.0, 0.0, if inside { up } else { 0.0 }]
}

fn displacement() -> Result<Lesson, FieldError> {
    const HERTZ: f64 = 1e7;
    const HIGH: f64 = 6.5;
    const LOOP: f64 = 6.5;
    let omega = TAU * HERTZ;
    let view = [[-10.0, -7.0, -11.0], [10.0, 7.0, 11.0]];
    let thick = 0.4;
    let wire = |from: f64, to: f64| {
        let path = [[0.0, 0.0, from], [0.0, 0.0, to]];
        (tube("wire", &path, 0.35), COPPER)
    };
    let plate = [0.75, 0.77, 0.8, 0.45];
    let bodies = vec![
        wire(-11.0, -ROUND_GAP - thick),
        wire(ROUND_GAP + thick, 11.0),
        (
            bar("lower plate", ROUND_PLATE, -ROUND_GAP - thick, -ROUND_GAP),
            plate,
        ),
        (
            bar("upper plate", ROUND_PLATE, ROUND_GAP, ROUND_GAP + thick),
            plate,
        ),
    ];
    let scene = scene(bodies, view);
    let frames = turn(HERTZ);
    let scale = ColorScale::symmetric(200.0)?
        .with_unit("nT")
        .with_opacity(0.6)?;
    let plane = swinging_slice(
        &scene,
        info("B across", "nT", FrameId::default()),
        &scale,
        &upright()?,
        [[-10.0, -11.0], [10.0, 11.0]],
        |p| [around_wire(p)[1], 0.0],
    )?;
    let loops = [ring(LOOP, HIGH, 96), ring(LOOP, 0.0, 96)];
    let circles: Vec<V3> = [(2.5, HIGH, 8), (LOOP, HIGH, 16), (LOOP, 0.0, 16)]
        .into_iter()
        .flat_map(|(r, z, count)| ring(r, z, count).into_iter().skip(1))
        .collect();
    let gap: Vec<V3> = (spread_disc(ROUND_PLATE - 0.7, 16).into_iter())
        .map(|[x, y]| [x, y, 0.0])
        .collect();
    let along_wire = [[0.9, 0.0, 8.8], [0.9, 0.0, 4.2], [0.9, 0.0, -6.0]];
    let peak = length(around_wire([LOOP, 0.0, 0.0]));
    let look = |mm_per_unit: f64, longest: f64, color: [u8; 3]| Look {
        mm_per_unit,
        longest,
        color,
    };
    let field_peak = length(in_gap(omega, [0.0; 3]));
    let sums = [HIGH, 0.0].map(|z| along(&ring(LOOP, z, 720), around_wire));
    // V mm at the peak of E.
    let through = through_disc(ROUND_PLATE, 0.0, |p| in_gap(omega, p));
    let shown_in = Arc::clone(&scene);
    let moments = Moments::new(move |frame| {
        let scene = &shown_in;
        let (sin, cos) = angle(frame).sin_cos();
        let b = arrows(
            scene,
            info("B", "nT", *frame),
            look(2.4 / peak, 3.4, MAGNETIC),
            &circles,
            |p| scaled(around_wire(p), cos),
        )?;
        let e = arrows(
            scene,
            info("E", "V/mm", *frame),
            look(2.4 / field_peak, 2.4, ELECTRIC),
            &gap,
            |p| scaled(in_gap(omega, p), sin),
        )?;
        let i = arrows(
            scene,
            info("I", "mA", *frame),
            look(2.6, 2.6, CURRENT),
            &along_wire,
            |_| [0.0, 0.0, cos],
        )?;
        // V mm times pF / mm is pC, and pC / s times mT mm / A is 1e-6 nT mm.
        let flux = |at: f64| through * at.sin();
        let term = MU_0 * EPSILON_0 * change(omega, angle(frame), flux) * 1e-6;
        Ok(Moment {
            planes: vec![Arc::new(plane.turned(frame)?)],
            arrows: vec![b, e, i],
            rows: vec![
                row("∮ B · dl around the wire", sums[0] * cos, "nT mm"),
                row("μ₀ I", MU_0 * CHARGING * cos * 1e6, "nT mm"),
                row("∮ B · dl around the gap", sums[1] * cos, "nT mm"),
                row("μ₀ε₀ dΦ/dt", term, "nT mm"),
            ],
            ..Moment::default()
        })
    });
    let ways = ways(&scene, &loops, 1.5)?;
    Ok(Lesson {
        scene,
        legends: vec![Legend {
            title: "B into the plane",
            scale,
        }],
        lines: vec![ways],
        labels: vec![
            ([0.0, 0.0, 10.6], "I", CURRENT),
            ([5.4, 0.0, 0.0], "E", ELECTRIC),
        ],
        frames,
        moments,
        inks: vec![
            ("B", MAGNETIC),
            ("E", ELECTRIC),
            ("Current I", CURRENT),
            ("Loops for ∮ B · dl", PATH),
        ],
    })
}

/// The same, drawn over everything.
fn over((layer, key): Vectors) -> Vectors {
    let mut layer = (*layer).clone();
    layer.on_top = true;
    (Arc::new(layer), key)
}

/// The electric constant times the magnetic one, in s²/m².
const PRODUCT: f64 = EPSILON_0 * MU_0 * 1e-15;

fn wave() -> Result<Lesson, FieldError> {
    const LONG: f64 = 20.0;
    const PEAK: f64 = 100.0;
    const HIGH: f64 = 6.0;
    let speed = 1.0 / PRODUCT.sqrt();
    // Radians for each metre and each second.
    let k = TAU / (LONG * 1e-3);
    let omega = k * speed;
    // At an angle of the turn: V/m along z, nT along y.
    let electric = move |x: f64, at: f64| PEAK * (k * x * 1e-3 - at).cos();
    let magnetic = move |x: f64, at: f64| -electric(x, at) / speed * 1e9;
    let view = [[-20.0, -6.0, -6.5], [20.0, 6.0, 6.5]];
    let axis = tube("axis", &[[-20.0, 0.0, 0.0], [21.5, 0.0, 0.0]], 0.08);
    let scene = scene(vec![(axis, [0.8, 0.8, 0.8, 1.0])], view);
    let frames = turn(omega / TAU);
    let e_scale = ColorScale::symmetric(PEAK as f32)?
        .with_unit("V/m")
        .with_opacity(0.4)?;
    let limit = PEAK / speed * 1e9;
    let b_scale = ColorScale::symmetric(limit as f32)?
        .with_unit("nT")
        .with_opacity(0.4)?;
    let flat = Plane::with_u([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])?;
    let area = [[-20.0, -HIGH], [20.0, HIGH]];
    let parts = |field: &dyn Fn(f64, f64) -> f64, x: f64| [field(x, 0.0), field(x, PI / 2.0)];
    let e_plane = swinging_slice(
        &scene,
        info("E along z", "V/m", FrameId::default()),
        &e_scale,
        &upright()?,
        area,
        |p| parts(&electric, p[0]),
    )?;
    let b_plane = swinging_slice(
        &scene,
        info("B along y", "nT", FrameId::default()),
        &b_scale,
        &flat,
        area,
        |p| parts(&magnetic, p[0]),
    )?;
    let places: Vec<V3> = (-19..=19).map(|x| [f64::from(x), 0.0, 0.0]).collect();
    let shown_in = Arc::clone(&scene);
    let moments = Moments::new(move |frame| {
        let scene = &shown_in;
        let at = angle(frame);
        let look = |peak: f64, color: [u8; 3]| Look {
            mm_per_unit: 5.4 / peak,
            longest: 5.5,
            color,
        };
        let e = arrows(
            scene,
            info("E", "V/m", *frame),
            look(PEAK, ELECTRIC),
            &places,
            |p| [0.0, 0.0, electric(p[0], at)],
        )?;
        let b = arrows(
            scene,
            info("B", "nT", *frame),
            look(limit, MAGNETIC),
            &places,
            |p| [0.0, magnetic(p[0], at), 0.0],
        )?;
        // Slopes in the middle of the picture, for each metre.
        let slope = |f: &dyn Fn(f64, f64) -> f64| (f(1e-3, at) - f(-1e-3, at)) / 2e-6;
        let later = |f: &dyn Fn(f64, f64) -> f64| change(omega, at, |t| f(0.0, t));
        // In units that keep both sides of an equation of one size.
        Ok(Moment {
            planes: vec![
                Arc::new(e_plane.turned(frame)?),
                Arc::new(b_plane.turned(frame)?),
            ],
            arrows: vec![over(e), over(b)],
            rows: vec![
                row("∂E/∂x", slope(&electric) * 1e-3, "kV/m²"),
                row("∂B/∂t", later(&magnetic) * 1e-12, "kT/s"),
                row("∂B/∂x", slope(&magnetic) * 1e-3, "µT/m"),
                row("μ₀ε₀ ∂E/∂t", PRODUCT * later(&electric) * 1e6, "µT/m"),
            ],
            ..Moment::default()
        })
    });
    Ok(Lesson {
        scene,
        legends: vec![
            Legend {
                title: "E along z",
                scale: e_scale,
            },
            Legend {
                title: "B along y",
                scale: b_scale,
            },
        ],
        lines: Vec::new(),
        labels: vec![([22.5, 0.0, 0.0], "x", PATH)],
        frames,
        moments,
        inks: vec![("E", ELECTRIC), ("B", MAGNETIC)],
    })
}

#[cfg(test)]
mod tests {
    use ecad_field::geometry::cross;

    use super::*;

    /// The rows of a case, by moment.
    fn rows(case: Case) -> Vec<Vec<f64>> {
        let made = lesson(case).unwrap();
        let of = |f: &FrameId| {
            let moment = made.moments.at(f).unwrap();
            moment.rows.iter().map(|r| r.value).collect()
        };
        made.frames.iter().map(of).collect()
    }

    #[track_caller]
    fn near(a: f64, b: f64, apart: f64) {
        assert!((a - b).abs() <= apart, "{a} and {b}");
    }

    #[test]
    fn both_sides_of_each_equation_come_out_the_same() {
        let [charge, magnet] = [Case::Charge, Case::Magnet].map(|c| rows(c).remove(0));
        near(charge[0], charge[1], 0.01 * charge[1]);
        near(charge[2], 0.0, 0.001 * charge[1]);
        assert!(magnet[0] > 1000.0, "{magnet:?}");
        near(magnet[2], 0.0, 0.01 * magnet[0]);
        for (case, pairs) in [
            (Case::Induction, vec![[0, 1]]),
            (Case::Displacement, vec![[0, 1], [2, 3]]),
            (Case::Wave, vec![[0, 1], [2, 3]]),
        ] {
            let all = rows(case);
            assert_eq!(all.len(), FRAMES);
            for [left, right] in pairs {
                let peak = all.iter().map(|r| r[left].abs()).fold(0.0, f64::max);
                assert!(peak > 1.0, "{case:?} moves");
                for r in &all {
                    near(r[left], r[right], 0.005 * peak);
                }
            }
        }
    }

    #[test]
    fn the_things_agree_with_their_formulas() {
        let coil = rows(Case::Coil).remove(0);
        near(coil[0], coil[1], 0.03 * coil[1]);
        // Half as strong at the ends of a long coil, a little more in one this short.
        assert!((0.5..0.65).contains(&(coil[2] / coil[0])), "{coil:?}");
        let trace = rows(Case::Trace).remove(0);
        near(trace[0], trace[1], 0.001 * trace[1]);
        let plates = rows(Case::Plates).remove(0);
        near(plates[0], plates[1], 0.06 * plates[1]);
        assert!(plates[2] > plates[3], "edges add: {plates:?}");
        let traces = rows(Case::Traces).remove(0);
        near(traces[0], 5.0, 0.02);
        assert!(traces[1] > 1.8 * traces[2], "the board adds: {traces:?}");
    }

    #[test]
    fn the_current_of_the_coil_turns_as_its_field_asks() {
        // The right hand: around the axis with the current, along it with the field.
        let field = of_wire(&winding(32), 1.0, [0.0; 3]);
        let marks = current_marks();
        assert_eq!(marks.len(), 16);
        for (at, way) in marks {
            let turn = cross([0.0, at[1], at[2]], way);
            assert!(turn[0] * field[0] > 0.0, "{at:?} {way:?}");
        }
    }

    #[test]
    fn a_wave_of_light_is_as_fast_as_light() {
        near(1.0 / PRODUCT.sqrt(), 299_792_458.0, 1000.0);
    }
}
