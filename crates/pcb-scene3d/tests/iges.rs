//! IGES models: read, joined into solids and written as STEP (specs/IGES.md).
#![cfg(feature = "step")]

use std::f64::consts::PI;

use ecad_model::board::ModelFormat;
use pcb_scene3d::edit::{Inventory, Model};
use pcb_scene3d::iges::{Converted, to_step};
use pcb_scene3d::loaders::{LoadedModel, ModelError, read_bytes, sniff_format};
use pcb_scene3d::refine::{Choices, ColorUse, pieces, refine, survey};

#[path = "support/iges.rs"]
mod file;
use file::{Faces, Iges, P, block, list, text};

const X: P = [1.0, 0.0, 0.0];
const Y: P = [0.0, 1.0, 0.0];
const Z: P = [0.0, 0.0, 1.0];

fn convert(file: &Iges) -> Converted {
    to_step(file.file().as_bytes()).expect("reads")
}

fn shown(made: &Converted) -> LoadedModel {
    read_bytes(made.step.as_bytes(), ModelFormat::Step).expect("draws")
}

fn inventory(made: &Converted) -> Inventory {
    let model = Model::read(made.step.clone().into_bytes(), ModelFormat::Step);
    model.and_then(|m| m.inventory()).expect("reads")
}

/// The volume inside the triangles, less than 0 when they look inward.
fn volume(model: &LoadedModel) -> f64 {
    let mut out = 0.0;
    for mesh in &model.meshes {
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
            out += a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
        }
    }
    out / 6.0
}

#[track_caller]
fn assert_near(value: f64, want: f64, off: f64) {
    assert!((value - want).abs() <= off, "{value}, not {want}");
}

/// The low and high corner of a model.
fn bounds(model: &LoadedModel) -> [P; 2] {
    let points = || model.meshes.iter().flat_map(|m| &m.positions);
    let of = |k: usize| points().map(move |p| f64::from(p[k]));
    let low = std::array::from_fn(|k| of(k).fold(f64::INFINITY, f64::min));
    let high = std::array::from_fn(|k| of(k).fold(f64::NEG_INFINITY, f64::max));
    [low, high]
}

fn cube(size: f64) -> Faces {
    block([0.0; 3], [size; 3])
}

/// A plate with a round hole, all faces loose. The wall of the hole is a line that turns.
fn plate() -> Iges {
    let mut file = Iges::new();
    let faces = block([-5.0, -4.0, 0.0], [5.0, 4.0, 2.0]);
    file.loose(&faces[2..]);
    for ((normal, points), z) in faces[..2].iter().zip([0.0, 2.0]) {
        let surface = file.plane(*normal, points[0]);
        let around = file.outline(points);
        let hole = file.circle([1.0, 0.0, z], 1.5);
        file.trimmed(surface, &[around, hole]);
    }
    let axis = file.line([1.0, 0.0, 0.0], [1.0, 0.0, 2.0]);
    let side = file.line([2.5, 0.0, 0.0], [2.5, 0.0, 2.0]);
    let wall = file.add(120, 0, &format!("{axis},{side},0,{}", 2.0 * PI));
    let (low, high) = (
        file.circle([1.0, 0.0, 0.0], 1.5),
        file.circle([1.0, 0.0, -2.0], 1.5),
    );
    // An arc runs to the left, so the one that runs back is turned about X.
    file.place(high, [X, [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]], [0.0; 3]);
    let (up, down) = (
        file.line([2.5, 0.0, 0.0], [2.5, 0.0, 2.0]),
        file.line([2.5, 0.0, 2.0], [2.5, 0.0, 0.0]),
    );
    let around = file.joined(&[low, up, high, down]);
    file.trimmed(wall, &[around]);
    file
}

/// PV-IGES-1.1, PV-IGES-2.1, PV-IGES-3.2, PV-IGES-4.1
#[test]
fn loose_faces_become_a_solid() {
    let file = plate();
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (1, 0));
    assert_eq!(made.left_out, []);
    let own = inventory(&made);
    assert_eq!(own.bodies.len(), 1);
    assert!(own.bodies[0].is_closed);
    assert_eq!(own.totals.faces, 7);
    // Six sides of a block with twelve edges, two circles and the seam between them.
    assert_eq!(own.totals.edges, 15);
    let model = shown(&made);
    assert_near(volume(&model), 160.0 - PI * 1.5 * 1.5 * 2.0, 0.2);
    assert_eq!(bounds(&model), [[-5.0, -4.0, 0.0], [5.0, 4.0, 2.0]]);
    assert!(made.step.contains("CYLINDRICAL_SURFACE("));
    // The loader gives the same, also for bytes without a name.
    let bytes = file.file();
    assert_eq!(sniff_format(bytes.as_bytes()), ModelFormat::Iges);
    for format in [ModelFormat::Iges, ModelFormat::Unknown] {
        let read = read_bytes(bytes.as_bytes(), format).expect("reads");
        assert_eq!(read.meshes, model.meshes);
    }
}

/// PV-IGES-2.1, PV-IGES-2.5, PV-IGES-4.5
#[test]
fn a_solid_keeps_its_hollow_and_its_name() {
    let mut file = Iges::new();
    let outer = file.shell(&cube(10.0));
    let inner = file.shell(&block([2.0; 3], [5.0; 3]));
    let name = file.add(406, 15, &format!("1,{}", text("Shield can")));
    file.add(186, 0, &format!("{outer},1,1,{inner},1,0,1,{name}"));
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (1, 0));
    assert!(made.step.contains("BREP_WITH_VOIDS('Shield can'"));
    assert_near(volume(&shown(&made)), 1000.0 - 27.0, 1e-3);
}

/// PV-IGES-6.5
#[test]
fn letters_outside_ascii_are_written_in_the_short_form() {
    let mut file = Iges::new();
    let shell = file.shell(&cube(10.0));
    let name = file.add(406, 15, "1,10HGeh\u{e4}use 5\u{b5}");
    file.add(186, 0, &format!("{shell},1,0,0,1,{name}"));
    // Each byte of an IGES file is a character.
    let bytes: Vec<u8> = file.file().chars().map(|c| c as u8).collect();
    let made = to_step(&bytes).expect("reads");
    assert!(made.step.is_ascii());
    let written = r"MANIFOLD_SOLID_BREP('Geh\X2\00E4\X0\use 5\X2\00B5\X0\'";
    assert!(made.step.contains(written));
    assert_eq!(inventory(&made).bodies[0].name, "Geh\u{e4}use 5\u{b5}");
}

/// PV-IGES-2.3
#[test]
fn instances_are_placed() {
    let mut file = Iges::new();
    let faces = file.loose(&cube(2.0));
    let fields = format!("0,{},{}{}", text("Pin"), faces.len(), list(&faces));
    let pin = file.add(308, 0, &fields);
    file.add(408, 0, &format!("{pin},10,0,0,1"));
    let second = file.add(408, 0, &format!("{pin},10,0,0,0.5"));
    // A quarter turn to the left about Z, then up.
    file.place(second, [[0.0, -1.0, 0.0], X, Z], [0.0, 0.0, 7.0]);
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (2, 0));
    let own = inventory(&made);
    let names: Vec<&str> = own.bodies.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["Pin", "Pin"]);
    let model = shown(&made);
    assert_near(volume(&model), 8.0 + 1.0, 1e-3);
    assert_eq!(bounds(&model), [[-1.0, 0.0, 0.0], [12.0, 11.0, 8.0]]);
}

/// PV-IGES-2.3: a placed solid, and an assembly of one.
#[test]
fn solids_have_instances_too() {
    let mut file = Iges::new();
    let shell = file.shell(&cube(1.0));
    let solid = file.add(186, 0, &format!("{shell},1,0"));
    let first = file.add(430, 1, &solid.to_string());
    file.place(first, [X, Y, Z], [4.0, 0.0, 0.0]);
    let by = file.add(124, 0, "1,0,0,0,0,1,0,8,0,0,1,0");
    file.add(184, 0, &format!("1,{solid},{by}"));
    let made = convert(&file);
    assert_eq!(made.solids, 2);
    assert_eq!(bounds(&shown(&made)), [[0.0; 3], [5.0, 9.0, 1.0]]);
}

/// PV-IGES-1.4
#[test]
fn units_become_millimetres() {
    let high = |unit: (u32, &'static str), size: f64| {
        let mut file = Iges::new();
        (file.unit, file.size) = (unit, size);
        file.loose(&cube(1.0));
        to_step(file.file().as_bytes()).map(|made| bounds(&shown(&made))[1][0])
    };
    for (unit, size, want) in [
        ((1, "IN"), 1.0, 25.4),
        ((2, "MM"), 1.0, 1.0),
        ((10, "CM"), 1.0, 10.0),
        ((3, "INCH"), 1.0, 25.4),
        // A drawing at half the size.
        ((2, "MM"), 0.5, 2.0),
    ] {
        assert_near(high(unit, size).expect("reads"), want, 1e-5);
    }
    assert_eq!(high((3, "ELL"), 1.0), Err(ModelError::Unsupported));
}

/// PV-IGES-2.4
#[test]
fn faces_keep_their_colours() {
    let mut file = Iges::new();
    let faces = file.loose(&cube(1.0));
    for face in &faces[1..] {
        file.paint(*face, [100.0, 0.0, 0.0]);
    }
    file.paint(faces[0], [0.0, 0.0, 100.0]);
    let made = convert(&file);
    let found = survey(made.step.as_bytes(), ModelFormat::Step).expect("reads");
    let colors: Vec<String> = found.colors.iter().map(ColorUse::key).collect();
    assert_eq!(colors, ["#ff0000", "#0000ff"]);
}

/// PV-IGES-4.2: a side in two parts next to one in a single part.
#[test]
fn edges_are_cut_where_others_end() {
    let mut file = Iges::new();
    let faces = cube(2.0);
    file.loose(&faces[1..]);
    for [a, x] in [[0.0, 1.2], [1.2, 2.0]] {
        let points = vec![[a, 0.0, 0.0], [a, 2.0, 0.0], [x, 2.0, 0.0], [x, 0.0, 0.0]];
        file.loose(&[(faces[0].0, points)]);
    }
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (1, 0));
    assert_eq!(inventory(&made).totals.edges, 15);
    assert_near(volume(&shown(&made)), 8.0, 1e-3);
}

/// PV-IGES-4.2: between two sides that are 0.004 mm apart there is a face of that width, and other corners
/// are as far apart, so that no narrower reach joins them.
#[test]
fn a_face_narrower_than_the_reach_is_closed() {
    let mut file = Iges::new();
    let gap = 0.004;
    let mut faces = cube(2.0);
    for p in &mut faces[1].1 {
        // The top begins behind the narrow face, and the far side is off.
        p[0] += gap;
    }
    let strip = vec![
        [0.0, 0.0, 2.0],
        [gap, 0.0, 2.0],
        [gap, 2.0, 2.0],
        [0.0, 2.0, 2.0],
    ];
    faces.push((Z, strip));
    file.loose(&faces);
    let made = convert(&file);
    let serial = ecad_model::jobs::with_limit(std::num::NonZeroUsize::MIN, || convert(&file));
    assert_eq!(serial.step, made.step);
    assert_eq!((made.solids, made.sheets), (1, 0));
    let own = inventory(&made).totals;
    assert_eq!((own.faces, own.edges), (6, 12));
    assert_near(volume(&shown(&made)), 8.0, 0.02);
}

/// PV-IGES-4.1
#[test]
fn faces_that_nearly_meet_are_joined() {
    let apart = |gap: f64| {
        let mut file = Iges::new();
        let mut faces = cube(2.0);
        for p in &mut faces[1].1 {
            p[0] += gap;
        }
        file.loose(&faces);
        let made = convert(&file);
        (made.solids, made.sheets)
    };
    assert_eq!(apart(0.0), (1, 0));
    assert_eq!(apart(0.01), (1, 0));
    assert_eq!(apart(0.1), (0, 1));
}

/// PV-IGES-4.3, PV-IGES-4.4: no face says which side is out, and all agree on the wrong one.
#[test]
fn the_outside_is_found() {
    let mut file = Iges::new();
    let mut faces = cube(3.0);
    for (normal, points) in &mut faces {
        *normal = normal.map(|v| -v);
        points.reverse();
    }
    file.loose(&faces);
    // Every other face of a second one.
    let mut faces = block([5.0; 3], [6.0; 3]);
    for (_, points) in faces.iter_mut().step_by(2) {
        points.reverse();
    }
    file.loose(&faces);
    let made = convert(&file);
    assert_eq!(made.solids, 2);
    let model = shown(&made);
    assert_near(volume(&model), 28.0, 1e-3);
    assert_eq!(inventory(&made).findings, []);
}

/// PV-IGES-1.5, PV-IGES-2.2
#[test]
fn what_is_not_shown_or_not_known_is_left_out() {
    let mut file = Iges::new();
    let faces = file.loose(&cube(1.0));
    file.hide(faces[1]);
    // A ball by its measures.
    file.add(158, 0, "2,0,0,0");
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (0, 1));
    assert_eq!(inventory(&made).totals.faces, 5);
    let left: Vec<_> = made
        .left_out
        .iter()
        .map(|l| (l.kind, l.form, l.count))
        .collect();
    assert_eq!(left, [(158, 0, 1)]);
    let mut file = Iges::new();
    file.line([0.0; 3], [1.0; 3]);
    assert_eq!(to_step(file.file().as_bytes()), Err(ModelError::Empty));
}

/// PV-IGES-2.2: the numbers of a direction and the flag of an outline are no pointers.
#[test]
fn a_number_that_is_no_pointer_hides_nothing() {
    let mut file = Iges::new();
    // The first entity, named by the ones below as a coordinate only.
    assert_eq!(file.add(122, 0, "3,0,0,5"), 1);
    file.line([0.0; 3], [5.0, 0.0, 0.0]);
    let line = file.line([1.0, 9.0, 0.0], [4.0, 9.0, 0.0]);
    file.add(122, 0, &format!("{line},1,9,5"));
    file.loose(&block([20.0; 3], [21.0; 3]));
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (1, 2));
}

/// PV-IGES-5.2: a face of one short circle, whose only vertex says nothing about how long it is.
#[test]
fn a_lone_round_face_is_quick() {
    let mut file = Iges::new();
    let surface = file.plane(Z, [0.0; 3]);
    let circle = file.circle([0.0; 3], 500.0);
    file.trimmed(surface, &[circle]);
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (0, 1));
}

/// PV-IGES-5.2: a surface that says it has more patches than its file has numbers.
#[test]
fn patches_that_are_not_there_take_no_room() {
    let mut file = Iges::new();
    file.loose(&cube(1.0));
    let count = 60_000;
    file.add(
        114,
        0,
        &format!("3,1,{count},{count}{}", ",1".repeat(2 * count + 9)),
    );
    let made = convert(&file);
    assert_eq!((made.solids, made.sheets), (1, 0));
    let left: Vec<_> = made.left_out.iter().map(|l| (l.kind, l.count)).collect();
    assert_eq!(left, [(114, 1)]);
}

/// PV-IGES-5.2, PV-IGES-5.3
#[test]
fn a_small_file_cannot_ask_for_endless_work() {
    let mut file = Iges::new();
    let faces = file.loose(&cube(1.0)[..1]);
    let mut part = file.add(308, 0, &format!("0,{},1,{}", text("a"), faces[0]));
    for depth in 1..28 {
        let ids = [0; 2].map(|_| file.add(408, 0, &format!("{part},1,0,0")));
        let fields = format!("{depth},{},2,{},{}", text("a"), ids[0], ids[1]);
        part = file.add(308, 0, &fields);
    }
    file.add(408, 0, &format!("{part},0,0,0"));
    let read = to_step(file.file().as_bytes());
    assert!(matches!(
        read,
        Err(ModelError::TooLarge("faces" | "nesting"))
    ));
    // An entity that holds itself.
    let mut file = Iges::new();
    file.add(408, 0, "3,0,0,0");
    file.add(308, 0, &format!("1,{},1,5", text("a")));
    file.add(408, 0, "3,0,0,0");
    assert!(to_step(file.file().as_bytes()).is_err());
    let mut file = Iges::new();
    file.loose(&block([0.0; 3], [1e300, 1.0, 1.0]));
    let far = to_step(file.file().as_bytes()).expect("a face is near");
    assert_eq!((far.solids, far.left_out[0].count), (0, 5));
}

/// PV-IGES-5.2: instances without a face take room too, and a name takes it for each of them.
#[test]
fn nested_instances_and_their_names_have_a_limit() {
    // Each of the levels has five instances of the next one; none has a face.
    let nested = |levels: usize, name: usize| {
        let name = text(&"n".repeat(name));
        let mut file = Iges::new();
        file.loose(&cube(1.0));
        let mut part = file.add(308, 0, &format!("0,{name},0"));
        for _ in 0..levels {
            let one = file.add(408, 0, &format!("{part},0,0,0"));
            part = file.add(308, 0, &format!("0,{name},5{}", list(&[one; 5])));
        }
        file.add(408, 0, &format!("{part},0,0,0"));
        to_step(file.file().as_bytes()).map(|made| made.solids)
    };
    assert_eq!(nested(4, 40), Ok(1));
    let refused = Err(ModelError::TooLarge("nesting"));
    assert_eq!(nested(10, 1), refused);
    assert_eq!(nested(7, 1000), refused);
}

/// PV-IGES-5.4
#[test]
fn damaged_files_do_no_harm() {
    let mut solid = Iges::new();
    let shell = solid.shell(&cube(1.0));
    solid.add(186, 0, &format!("{shell},1,0"));
    let mut read = 0;
    for file in [plate().file(), solid.file()] {
        let bytes = file.as_bytes();
        for cut in (0..bytes.len()).step_by(997) {
            read += usize::from(to_step(&bytes[..cut]).is_ok());
        }
        for (i, b) in bytes.iter().enumerate().step_by(61) {
            let mut other = bytes.to_vec();
            other[i] = match b {
                b'0'..=b'8' => b + 1,
                b'9' => b'-',
                b',' => b'9',
                _ => b'1',
            };
            if let Ok(made) = to_step(&other) {
                read += 1;
                assert!(
                    read_bytes(made.step.as_bytes(), ModelFormat::Step).is_ok(),
                    "{i}"
                );
            }
        }
    }
    assert!(read > 100, "{read}");
}

/// PV-IGES-6.2
#[test]
fn an_edited_or_refined_model_is_a_step_file() {
    let file = plate().file().into_bytes();
    let step = to_step(&file).expect("reads").step.into_bytes();
    let model = Model::read(file.clone(), ModelFormat::Unknown).expect("reads");
    assert_eq!(model.format(), ModelFormat::Step);
    assert_eq!(**model.bytes(), step);
    let found = survey(&file, ModelFormat::Iges).expect("reads");
    assert_eq!(found.colors.len(), 1);
    let listed = pieces(&file, ModelFormat::Iges).expect("reads");
    assert_eq!(listed.faces.len(), 7);
    let same = refine(&file, ModelFormat::Iges, &Choices::default());
    assert_eq!(same.expect("reads"), step);
    let shiny = refine(&file, ModelFormat::Iges, &found.recommended()).expect("writes");
    assert_eq!(sniff_format(&shiny), ModelFormat::Step);
}
