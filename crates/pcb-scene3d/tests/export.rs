//! Boards and models written as one STEP file (specs/EXPORT.md), read back and measured.
#![cfg(feature = "step")]

mod common;
#[path = "support/solid.rs"]
#[allow(dead_code, reason = "each test file uses a part of it")]
mod solid;

use std::collections::{BTreeSet, HashMap};
use std::f64::consts::PI;
use std::sync::Arc;

use common::{SIG, at, board, drilled_pad, via};
use ecad_model::board::{Board, Component, Drill, Hole, Model3d, ModelFormat, ModelSource};
use ecad_model::geometry::{Contour, mm};
use ecad_model::layer::{Layer, LayerInfo};
use pcb_scene3d::analysis::{self, AnalysisOptions, HoleRef};
use pcb_scene3d::edit::{Inventory, Model};
use pcb_scene3d::export::{
    BoardOptions, Copper, HoleFilter, HoleKind, LeftOut, StepAssembly, hole_kind,
};
use pcb_scene3d::loaders::{LoadedModel, MemoryModels, ModelError, read_bytes};
use pcb_scene3d::math::{IDENTITY, Mat4, mul, rotate_z, translate};
use pcb_scene3d::step::parts;
use solid::Solid;

const MASK: [u8; 3] = [0x1f, 0x6b, 0x3a];
const LAMINATE: [u8; 3] = [0xd4, 0xbf, 0x8c];
const GOLD: [u8; 3] = [0xe6, 0xb7, 0x54];

fn hole(x: f64, diameter: f64, is_plated: bool) -> Hole {
    Hole {
        position: at(x, 0.0),
        drill: Drill {
            diameter: mm(diameter),
            plated: is_plated,
            ..Drill::default()
        },
        ..Hole::default()
    }
}

/// 40 × 20 × 1.6 mm with a hole of each kind.
fn plain() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(at(-20.0, -10.0), at(20.0, 10.0))],
        holes: vec![hole(-15.0, 3.2, false)],
        pads: vec![drilled_pad(SIG, at(-5.0, 0.0))],
        vias: vec![via(SIG, at(5.0, 0.0)), {
            let mut wide = via(SIG, at(10.0, 0.0));
            wide.drill = mm(0.6);
            wide.diameter = mm(1.0);
            wide
        }],
        ..Board::default()
    }
}

fn exported(
    board: &Board,
    options: &BoardOptions,
    files: &MemoryModels,
) -> (Vec<u8>, Vec<LeftOut>) {
    let mut out = StepAssembly::new("scene");
    let left_out = out.board("board", &IDENTITY, board, options, files);
    (out.finish(), left_out)
}

fn file(board: &Board, copper: Copper, holes: HoleFilter) -> Vec<u8> {
    let options = BoardOptions {
        copper,
        holes,
        ..BoardOptions::default()
    };
    exported(board, &options, &MemoryModels::default()).0
}

fn inventory(file: &[u8]) -> Inventory {
    let model = Model::read(file.to_vec(), ModelFormat::Step);
    model.and_then(|m| m.inventory()).expect("reads")
}

fn volume(file: &[u8]) -> f64 {
    let bodies = inventory(file).bodies;
    bodies
        .iter()
        .map(|b| b.totals.volume.expect("closed"))
        .sum()
}

#[track_caller]
fn assert_near(value: f64, want: f64, off: f64) {
    assert!((value - want).abs() <= off, "{value}, not {want}");
}

fn shown(file: &[u8]) -> LoadedModel {
    read_bytes(file, ModelFormat::Step).expect("draws")
}

/// The colours of a file as sRGB bytes.
fn colors(file: &[u8]) -> BTreeSet<[u8; 3]> {
    let shown = shown(file);
    let used = shown.meshes.iter().map(|m| &shown.materials[m.material]);
    used.map(|m| {
        let [r, g, b, _] = m.color;
        [r, g, b].map(|v| (pcb_scene3d::linear_to_srgb(v) * 255.0).round() as u8)
    })
    .collect()
}

fn cylinder(diameter: f64) -> f64 {
    PI * diameter * diameter / 4.0 * 1.6
}

/// PV-EXPORT-2.1, 2.2, 2.4
#[test]
fn the_plain_board_is_one_solid_with_as_few_faces_as_it_has_sides() {
    let file = file(&plain(), Copper::None, HoleFilter::default());
    let found = inventory(&file);
    assert_eq!(found.bodies.len(), 1);
    assert_eq!((found.totals.faces, found.totals.edges), (6, 12));
    assert_eq!(found.bodies[0].name, "Board");
    let (low, high) = found.totals.bounds;
    assert_eq!((low, high), ([-20.0, -10.0, -0.8], [20.0, 10.0, 0.8]));
    assert_near(volume(&file), 40.0 * 20.0 * 1.6, 1e-3);
}

/// PV-EXPORT-3.1, 3.2, 3.3
#[test]
fn each_kind_of_hole_is_kept_or_closed() {
    let none = HoleFilter::default();
    let cases = [
        (none, vec![]),
        (
            HoleFilter {
                mounting: true,
                ..none
            },
            vec![3.2],
        ),
        (HoleFilter { pads: true, ..none }, vec![1.0]),
        (HoleFilter { vias: true, ..none }, vec![0.3, 0.6]),
        (
            HoleFilter {
                vias_larger_than: Some(0.3),
                ..none
            },
            vec![0.6],
        ),
        (HoleFilter::ALL, vec![3.2, 1.0, 0.3, 0.6]),
        (
            HoleFilter {
                smallest: Some(0.6),
                ..HoleFilter::ALL
            },
            vec![3.2, 1.0, 0.6],
        ),
    ];
    for (holes, drills) in cases {
        let file = file(&plain(), Copper::None, holes);
        let found = inventory(&file);
        // A round hole is one cylinder.
        assert_eq!(found.totals.faces, 6 + drills.len(), "{holes:?}");
        let gone: f64 = drills.iter().map(|d| cylinder(*d)).sum();
        // It is measured as a polygon.
        assert_near(volume(&file), 1280.0 - gone, gone * 0.05 + 1e-3);
    }
}

/// PV-EXPORT-3.4
#[test]
fn a_hole_is_told_by_its_plating_its_size_and_the_other_pads_of_its_part() {
    use HoleKind::{Mounting, Pad, Via};
    let mut board = plain();
    board.holes.extend([
        hole(0.0, 3.0, true),
        hole(1.0, 0.3, true),
        hole(2.0, 0.9, true),
    ]);
    let mut screw = drilled_pad(SIG, at(0.0, 5.0));
    screw.drill = screw.drill.map(|d| Drill {
        diameter: mm(3.2),
        ..d
    });
    screw.component = Some(0);
    let mut stitch = drilled_pad(SIG, at(1.0, 5.0));
    stitch.component = Some(0);
    let mut lead = screw.clone();
    lead.component = Some(1);
    let mut other = lead.clone();
    other.number = "2".into();
    board.pads.extend([screw, stitch, lead, other]);
    let kinds = |make: fn(usize) -> HoleRef, count| -> Vec<_> {
        (0..count).map(|i| hole_kind(&board, make(i))).collect()
    };
    let holes = [Mounting, Mounting, Via, Pad].map(Some);
    assert_eq!(kinds(HoleRef::Hole, 4), holes);
    let pads = [Pad, Mounting, Pad, Pad, Pad].map(Some);
    assert_eq!(kinds(HoleRef::Pad, 5), pads);
    assert_eq!(kinds(HoleRef::Via, 3), [Some(Via), Some(Via), None]);
}

/// PV-EXPORT-4.1, 4.2
#[test]
fn the_plain_board_has_the_colour_of_its_mask_and_laminate() {
    let file = file(&plain(), Copper::None, HoleFilter::default());
    assert_eq!(colors(&file), [MASK, LAMINATE].into());
}

/// PV-EXPORT-2.3, 4.3
#[test]
fn outer_copper_lies_on_the_board_and_shows_its_finish_where_the_mask_is_open() {
    let mut board = plain();
    board.pads[0].mask = [true, false];
    board.layers = vec![LayerInfo::new(Layer::TOP_COPPER, "F.Cu")];
    let file = file(&board, Copper::Outer, HoleFilter::ALL);
    let bodies = inventory(&file).bodies;
    let copper = |name: &str| -> Vec<f64> {
        let named = bodies.iter().filter(|b| b.name == name);
        named.map(|b| b.totals.volume.expect("closed")).collect()
    };
    // The land of the pad and of the two vias.
    let areas = [
        3.2 - PI / 4.0,
        PI / 4.0 * (0.36 - 0.09),
        PI / 4.0 * (1.0 - 0.36),
    ];
    for name in ["F.Cu", "bottom_copper"] {
        let mut found = copper(name);
        found.sort_by(f64::total_cmp);
        let mut wanted = areas.map(|a| a * 0.035);
        wanted.sort_by(f64::total_cmp);
        assert_eq!(found.len(), 3);
        for (found, wanted) in found.iter().zip(wanted) {
            assert_near(*found, wanted, wanted * 0.03);
        }
    }
    let colors = colors(&file);
    assert!(
        colors.contains(&GOLD) && colors.contains(&MASK),
        "{colors:?}"
    );
    let covered = self::file(&plain(), Copper::Outer, HoleFilter::ALL);
    assert!(!self::colors(&covered).contains(&GOLD));
}

/// PV-EXPORT-2.5
#[test]
fn all_copper_and_laminate_fill_the_board_once() {
    let board = board();
    let file = file(&board, Copper::All, HoleFilter::ALL);
    let analysis = analysis::build(&board, &AnalysisOptions::default());
    let wanted: f64 = analysis.solids.iter().map(analysis::Solid::volume).sum();
    assert_near(volume(&file), wanted, wanted * 1e-4);
    let names: BTreeSet<String> = (inventory(&file).bodies.into_iter())
        .map(|b| b.name)
        .collect();
    for name in [
        "Laminate",
        "top_copper SIG",
        "inner1_copper GND",
        "Hole SIG",
        "Edge GND",
    ] {
        assert!(names.contains(name), "{name} in {names:?}");
    }
    // Without its holes the walls and what fills them go too.
    let closed = self::file(&board, Copper::All, HoleFilter::default());
    let names = inventory(&closed).bodies.into_iter().map(|b| b.name);
    let names: BTreeSet<String> = names.collect();
    assert!(!names.contains("Hole SIG") && names.contains("top_copper SIG"));
}

/// A block of 2 × 1 × 1 mm that stands on the origin, in centimetres.
fn block() -> Vec<u8> {
    let mut out = Solid::new();
    out.unit = solid::CM;
    solid::block(&mut out, [0.0; 3], [0.2, 0.1, 0.1]);
    let roof = [[0.0, 0.0], [0.2, 0.0], [0.2, 0.1], [0.0, 0.1]].map(|[x, y]| [x, y, 0.1]);
    out.face([0.0, 0.0, 1.0], &[roof.to_vec()]);
    out.solid("Block", None);
    out.file(&[]).into_bytes()
}

fn with_models(models: &[(&str, Model3d)]) -> Board {
    let mut board = plain();
    for (i, (name, model)) in models.iter().enumerate() {
        board.components.push(Component {
            designator: (*name).into(),
            footprint: "Block".into(),
            position: at(i as f64 * 5.0, 5.0),
            rotation: 90.0,
            models: vec![model.clone()],
            ..Component::default()
        });
    }
    board
}

fn files() -> MemoryModels {
    let stl = "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 3 0 0\nvertex 0 3 0\n\
               endloop\nendfacet\nendsolid a\n";
    MemoryModels {
        files: HashMap::from([
            ("block.step".to_owned(), Arc::new(block())),
            ("flat.stl".to_owned(), Arc::new(stl.as_bytes().to_vec())),
            ("bad.step".to_owned(), Arc::new(b"ISO-10303-21;".to_vec())),
        ]),
    }
}

/// PV-EXPORT-1.1, 1.2, 1.3, 1.5
#[test]
fn a_model_is_there_once_and_stands_where_the_board_has_its_parts() {
    let model = Model3d::from_path("block.step");
    let board = with_models(&[("U1", model.clone()), ("U2", model)]);
    let (file, left_out) = exported(&board, &BoardOptions::default(), &files());
    assert_eq!(left_out, []);
    let found = inventory(&file);
    assert_eq!(found.bodies.len(), 2, "the board and one block");
    let block = found.bodies.iter().find(|b| b.name != "Board").expect("it");
    assert_eq!(block.placements.len(), 2);
    let text = String::from_utf8(file.clone()).expect("ASCII");
    assert_eq!(
        text.matches("'U1',''").count() + text.matches("'U2',''").count(),
        2
    );
    // Turned by 90 degrees, 2 mm go up and 1 mm goes left.
    let shown = shown(&file);
    let high = shown.meshes.iter().flat_map(|m| &m.positions);
    let high: Vec<_> = high.filter(|p| p[2] > 1.0).collect();
    let end = |k: usize, pick: fn(f32, f32) -> f32| high.iter().map(|p| p[k]).reduce(pick);
    let ends = [
        end(0, f32::min),
        end(0, f32::max),
        end(1, f32::min),
        end(1, f32::max),
    ];
    for (found, wanted) in ends.into_iter().zip([-1.0, 5.0, 5.0, 7.0]) {
        assert_near(found.expect("points").into(), wanted, 1e-4);
    }
}

/// PV-EXPORT-1.4, 1.6
#[test]
fn other_formats_and_scaled_models_become_flat_faces_and_what_fails_is_named() {
    let mut scaled = Model3d::from_path("block.step");
    scaled.scale = [2.0, 1.0, 1.0];
    let board = with_models(&[
        ("U1", scaled),
        ("U2", Model3d::from_path("flat.stl")),
        ("U3", Model3d::from_path("bad.step")),
        ("U4", Model3d::from_path("gone.step")),
    ]);
    let options = BoardOptions {
        is_bare_board_hidden: true,
        ..BoardOptions::default()
    };
    let (file, left_out) = exported(&board, &options, &files());
    let bodies = inventory(&file).bodies;
    let closed: Vec<bool> = bodies.iter().map(|b| b.is_closed).collect();
    assert_eq!(closed, [true, false]);
    assert_near(bodies[0].totals.volume.expect("closed"), 4.0, 1e-3);
    let why: Vec<_> = (left_out.iter())
        .map(|l| (l.component.as_str(), l.model.as_str(), l.reason))
        .collect();
    assert_eq!(
        why,
        [
            ("U3", "bad.step", ModelError::Damaged),
            ("U4", "gone.step", ModelError::NotFound)
        ]
    );
    let hidden = BoardOptions {
        hidden_components: (0..4).collect(),
        ..BoardOptions::default()
    };
    let (file, left_out) = exported(&board, &hidden, &files());
    assert_eq!((inventory(&file).bodies.len(), left_out.len()), (1, 0));
}

/// PV-EXPORT-1.6: every component is named whose model is damaged, and files of one name inside a board are apart.
#[test]
fn a_model_that_fails_is_named_for_each_component() {
    let inside = |data: Vec<u8>| Model3d {
        source: ModelSource::Embedded {
            name: "own.step".into(),
            data: data.into(),
        },
        ..Model3d::from_path("own.step")
    };
    let board = with_models(&[
        ("U1", Model3d::from_path("bad.step")),
        ("U2", inside(b"ISO-10303-21;".to_vec())),
        ("U3", inside(block())),
        ("U4", Model3d::from_path("bad.step")),
        ("U5", inside(block())),
        ("U6", inside(b"ISO-10303-21;".to_vec())),
    ]);
    let options = BoardOptions {
        is_bare_board_hidden: true,
        ..BoardOptions::default()
    };
    let (file, left_out) = exported(&board, &options, &files());
    let names: Vec<_> = (left_out.iter())
        .map(|l| (l.component.as_str(), l.model.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("U1", "bad.step"),
            ("U2", "own.step"),
            ("U4", "bad.step"),
            ("U6", "own.step")
        ]
    );
    let file = String::from_utf8(file).expect("ASCII");
    assert_eq!(file.matches("MANIFOLD_SOLID_BREP(").count(), 1);
    assert!(file.contains("'U3'") && file.contains("'U5'"));
}

/// PV-EXPORT-1.7: an empty board group and a model without a placement contribute no parts.
#[test]
fn only_placed_parts_make_an_assembly_nonempty() {
    let mut out = StepAssembly::new("panel");
    assert!(out.is_empty());
    let hidden = BoardOptions {
        is_bare_board_hidden: true,
        ..BoardOptions::default()
    };
    let missing = out.board("hidden", &IDENTITY, &plain(), &hidden, &files());
    assert_eq!(missing.len(), 0);
    let part = out
        .model_file("block", &block(), ModelFormat::Step)
        .expect("a part");
    let group = out.group(None, "row", &IDENTITY);
    let nested = out.group(Some(group), "pair", &IDENTITY);
    assert!(out.is_empty());
    out.place(Some(nested), "a", part, &IDENTITY);
    assert!(!out.is_empty());
}

/// PV-EXPORT-1.2: a file whose format nobody named goes in as what it is.
#[test]
fn a_file_without_a_format_keeps_its_surfaces() {
    let with = |format| {
        let mut out = StepAssembly::new("scene");
        let part = out.model_file("block", &block(), format).expect("a part");
        out.place(None, "a", part, &IDENTITY);
        out.finish()
    };
    assert_eq!(with(ModelFormat::Unknown), with(ModelFormat::Step));
}

/// A block twice as one product, with a shape for each of the two bodies.
fn two_shapes() -> String {
    let text = String::from_utf8(block()).expect("ASCII");
    let data = text.find("DATA;").expect("a section") + "DATA;\n".len();
    let end = text[data..].find("ENDSEC;").expect("an end") + data;
    let text = text.replace('#', "#10000");
    let again = text[data..end].replace("#1", "#2");
    let shape = |data: &str| {
        let at = data
            .find("ADVANCED_BREP_SHAPE_REPRESENTATION(")
            .expect("a shape");
        let id = data[..at].rfind('#').expect("an id");
        data[id..at].trim_end_matches(['=', ' ']).to_owned()
    };
    let [one, other] = [shape(&text[data..end]), shape(&again)];
    format!(
        "{}{again}#1=APPLICATION_CONTEXT('');\n#2=PRODUCT_CONTEXT('',#1,'mechanical');\n\
         #3=PRODUCT_DEFINITION_CONTEXT('part definition',#1,'design');\n#4=PRODUCT('p','p','',(#2));\n\
         #5=PRODUCT_DEFINITION_FORMATION('','',#4);\n#6=PRODUCT_DEFINITION('design','',#5,#3);\n\
         #7=PRODUCT_DEFINITION_SHAPE('','',#6);\n#8=SHAPE_DEFINITION_REPRESENTATION(#7,{one});\n\
         #9=PRODUCT_DEFINITION_SHAPE('','',#6);\n#10=SHAPE_DEFINITION_REPRESENTATION(#9,{other});\n{}",
        &text[..end],
        &text[end..]
    )
}

/// PV-EXPORT-1.2, PV-MOD-3.3: a placement names one shape of a product, and all of them are there.
#[test]
fn all_shapes_of_a_product_go_to_its_place() {
    let mut out = StepAssembly::new("scene");
    let file = two_shapes();
    let part = out.model_file("blocks", file.as_bytes(), ModelFormat::Step);
    let part = part.expect("a part");
    let low = |file: &[u8]| -> Vec<f64> {
        let bodies = inventory(file).bodies;
        bodies.iter().map(|b| b.totals.bounds.0[0]).collect()
    };
    let before = low(file.as_bytes());
    assert_eq!(before.len(), 2);
    out.place(None, "a", part, &translate(100.0, 0.0, 0.0));
    let file = out.finish();
    let moved: Vec<f64> = before.iter().map(|x| x + 100.0).collect();
    assert_eq!(low(&file), moved);
    let drawn = shown(&file);
    let all = drawn.meshes.iter().flat_map(|m| &m.positions);
    let least = all.fold(f32::INFINITY, |least, v| least.min(v[0]));
    assert_near(f64::from(least), moved[0], 1e-4);
}

/// PV-EXPORT-1.6: a file that leaves no ids for what the assembly adds is refused.
#[test]
fn the_highest_ids_are_refused() {
    let text = String::from_utf8(block()).expect("ASCII");
    let far = text.replace(
        "ENDSEC;\nEND-ISO",
        &format!(
            "#{}=DIRECTION('',(0.,0.,1.));\nENDSEC;\nEND-ISO",
            u64::MAX - 1
        ),
    );
    assert_ne!(far, text);
    let mut out = StepAssembly::new("scene");
    let read = out.model_file("block", far.as_bytes(), ModelFormat::Step);
    assert_eq!(read.err(), Some(ModelError::TooLarge("ids")));

    // What was written of a model before its ids were too high is not in the file.
    let far = text.replace(
        "ENDSEC;\nEND-ISO",
        &format!(
            "#{}=DIRECTION('',(0.,0.,1.));\nENDSEC;\nEND-ISO",
            u64::MAX / 2 - 9
        ),
    );
    let read = out.model_file("block", far.as_bytes(), ModelFormat::Step);
    out.place(None, "a", read.expect("a part"), &IDENTITY);
    let flat = read_bytes(&block(), ModelFormat::Step).expect("draws");
    let refused = out.model("flat", &flat, &IDENTITY);
    assert_eq!(refused.err(), Some(ModelError::Empty));
    let file = String::from_utf8(out.finish()).expect("ASCII");
    assert!(!file.contains("'flat'"));
    assert_eq!(inventory(file.as_bytes()).bodies.len(), 1);
}

/// PV-EXPORT-1.1, 1.2: a file of this crate goes into another one, with groups in groups.
#[test]
fn assemblies_stand_in_each_other() {
    let mut inner = StepAssembly::new("pair");
    let part = inner.model_file("block", &block(), ModelFormat::Step);
    let part = part.expect("a part");
    let group = inner.group(None, "row", &translate(0.0, 10.0, 0.0));
    inner.place(Some(group), "a", part, &IDENTITY);
    inner.place(Some(group), "b", part, &translate(5.0, 0.0, 0.0));
    let mut outer = StepAssembly::new("scène 'α'");
    let pair = outer.model_file("pair", &inner.finish(), ModelFormat::Step);
    let place: Mat4 = mul(&translate(0.0, 0.0, 3.0), &rotate_z(90.0));
    outer.place(None, "pair", pair.expect("a part"), &place);
    let file = outer.finish();
    assert!(file.is_ascii());
    let name = br"'sc\X2\00E8\X0\ne ''\X2\03B1\X0\''";
    assert!(file.windows(name.len()).any(|w| w == name));
    assert_eq!(parts(&file).expect("parts").len(), 1);
    let (low, high) = inventory(&file).totals.bounds;
    for (found, wanted) in low
        .iter()
        .chain(&high)
        .zip([-11.0, 0.0, 3.0, -10.0, 7.0, 4.0])
    {
        assert_near(*found, wanted, 1e-4);
    }
}
