//! The look, the words and the unit of the tools of the 3D view (`specs/VIEW-3D.md`, PV-V3D-4).

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{Axis, Feature, Handle, LengthUnit, Pose, Shape as Form};
use ecad_egui::measure::{BodyId, BodyPart, Quantity, Query, Subject};
use ecad_egui::scene3d::{AlignStep, Scene3dData, Scene3dLook, Scene3dView, SceneWord};
use ecad_egui::{
    Pin, PlaneGrip, PlaneHandle, Probe, Projection, SectionPlane, ViewCube, section_controls,
};
use ecad_field::geometry::V3;
use ecad_field::{FieldInfo, Plane, Reading, Validity};
use egui::{Color32, Pos2, Shape, Vec2, vec2};
use fixture::Harness;
use pcb_scene3d::Material;
use pcb_scene3d::mesh::{Mesh, circle};

fn part(rings: &[Vec<[f64; 2]>], height: f64) -> Scene3dData {
    let mut mesh = Mesh::new("part", 0);
    mesh.prism(rings, 0.0, height);
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
    Scene3dData::from_meshes([(mesh, metal)])
}

fn square() -> Vec<[f64; 2]> {
    vec![[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]]
}

struct Shown {
    harness: Harness,
    view: Scene3dView,
}

impl Shown {
    /// Two plates with a hole, 5 mm apart, and a block on the first one.
    fn new() -> Self {
        let plate = part(&[square(), circle([0.0, 0.0], 2.0, 48)], 2.0);
        let block = part(&[square()], 2.0);
        let mut scene = Scene3dData::default();
        for (i, (part, at)) in (1..).zip([
            (&plate, [0.0; 3]),
            (&plate, [25.0, 0.0, 0.0]),
            (&block, [0.0, 0.0, 2.0]),
        ]) {
            let place = Pose::at(at).transform().unwrap();
            scene.append(part, &place, i, 0).unwrap();
        }
        let mut shown = Self {
            harness: Harness::new(),
            view: Scene3dView::new(Arc::new(scene)),
        };
        shown.view.camera.yaw = -60.0;
        shown.frame();
        shown
    }

    /// What is painted over the scene.
    fn frame(&mut self) -> Vec<Shape> {
        fn walk(shape: Shape, out: &mut Vec<Shape>) {
            if let Shape::Vec(all) = shape {
                for shape in all {
                    walk(shape, out);
                }
            } else {
                out.push(shape);
            }
        }
        let view = &mut self.view;
        let output = (self.harness).output(|ui| drop(view.show(ui, &BTreeSet::new())));
        let mut out = Vec::new();
        for clipped in output.shapes {
            walk(clipped.shape, &mut out);
        }
        out
    }

    fn hover(&mut self, at: Pos2) -> Vec<Shape> {
        self.harness.hover(at.x, at.y);
        self.frame()
    }

    /// Takes hold of a place and moves it, without letting go.
    fn drag(&mut self, at: Pos2, by: Vec2) -> Vec<Shape> {
        self.hover(at);
        self.harness.primary(at.x, at.y, true);
        self.frame();
        self.hover(at + by / 2.0);
        self.hover(at + by)
    }

    fn release(&mut self, at: Pos2) {
        self.harness.primary(at.x, at.y, false);
        self.frame();
    }

    fn seen(&self, p: V3) -> Pos2 {
        self.view.project(p.map(|v| v as f32)).unwrap()
    }

    fn hole(&mut self, instance: u32) -> Subject {
        let all = self.view.features(instance).unwrap();
        let is_round = |f: &Feature| matches!(f.shape, Form::Circle { .. });
        Subject::Feature(all.into_iter().find(is_round).unwrap().id)
    }

    fn select(&mut self, instance: u32) {
        self.view.set_assembly_editing(true);
        self.view.select_instance(Some(instance)).unwrap();
        self.frame();
    }
}

/// The colours of the shapes, those of lines, areas and texts.
fn colors(shapes: &[Shape]) -> BTreeSet<[u8; 4]> {
    let mut out = BTreeSet::new();
    for shape in shapes {
        let own = match shape {
            Shape::Circle(c) => vec![c.fill, c.stroke.color],
            Shape::LineSegment { stroke, .. } => vec![stroke.color],
            Shape::Path(p) => match p.stroke.color {
                egui::epaint::ColorMode::Solid(c) => vec![p.fill, c],
                egui::epaint::ColorMode::UV(_) => vec![p.fill],
            },
            Shape::Rect(r) => vec![r.fill, r.stroke.color],
            Shape::Text(t) => vec![t.fallback_color],
            Shape::Mesh(m) => m.vertices.iter().map(|v| v.color).collect(),
            _ => Vec::new(),
        };
        out.extend(own.into_iter().map(|c| c.to_array()));
    }
    out
}

fn texts(shapes: &[Shape]) -> Vec<(String, f32)> {
    let texts = shapes.iter().filter_map(|s| match s {
        Shape::Text(t) => {
            let size = t.galley.job.sections.first()?.format.font_id.size;
            Some((t.galley.text().to_owned(), size))
        }
        _ => None,
    });
    texts.collect()
}

fn level() -> Plane {
    Plane::across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]).unwrap()
}

/// A picture of every tool: the cube, the handles of a part and of a plane, picks, and a dimension.
fn tour(look: Option<Scene3dLook>) -> Vec<Shape> {
    let mut shown = Shown::new();
    if let Some(look) = look {
        shown.view.look = look;
    }
    shown.view.background = Color32::from_rgb(1, 1, 1);
    let mut all = Vec::new();
    shown.view.view_cube = Some(ViewCube::default());
    all.extend(shown.frame().split_off(1));
    shown.view.view_cube = None;
    shown.select(1);
    let arrow = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
    all.extend(shown.drag(arrow, vec2(30.0, 0.0)).split_off(1));
    shown.view.cancel_gesture();
    shown.release(arrow);
    shown.view.plane_handle = Some(PlaneHandle::turning(level()));
    shown.frame();
    let knob = shown.view.plane_handle_position(PlaneGrip::Move).unwrap();
    all.extend(shown.drag(knob, vec2(0.0, -30.0)).split_off(1));
    shown.view.cancel_gesture();
    shown.release(knob);
    shown.view.plane_handle = None;
    shown.view.set_aligning(true).unwrap();
    let [Subject::Feature(source), Subject::Feature(target)] = [shown.hole(1), shown.hole(2)]
    else {
        panic!("two features")
    };
    shown.view.align_pick(source).unwrap();
    shown.view.align_pick(target).unwrap();
    let top = shown.seen([-5.0, -8.0, 4.0]);
    all.extend(shown.hover(top).split_off(1));
    shown.view.set_assembly_editing(false);
    shown.view.set_measuring(true);
    shown.view.measure.quantity = Quantity::Clearance;
    let holes = [shown.hole(1), shown.hole(2)];
    (shown.view.annotate(&Query::new(Quantity::Clearance, holes))).unwrap();
    shown.view.measure_pick(holes[0]).unwrap();
    let top = shown.seen([31.0, -8.0, 2.0]);
    all.extend(shown.hover(top).split_off(1));
    all
}

/// PV-V3D-4.16
#[test]
fn every_tool_takes_its_colours_from_the_look() {
    let mut look = Scene3dLook::default();
    let mut own = [
        &mut look.accent,
        &mut look.hot,
        &mut look.source,
        &mut look.target,
        &mut look.hovered,
        &mut look.picked,
        &mut look.dimension,
        &mut look.ink,
    ];
    for (i, color) in (10..).zip(&mut own) {
        **color = Color32::from_rgb(i, 200, 90);
    }
    look.axes = [1, 2, 3].map(|i| Color32::from_rgb(i, 90, 200));
    look.ground = Color32::from_rgb(200, 0, 0);
    let found = colors(&tour(Some(look)));
    let named = [
        look.accent,
        look.hot,
        look.source,
        look.target,
        look.hovered,
        look.picked,
        look.dimension,
        look.ink,
    ];
    for color in named.into_iter().chain(look.axes) {
        assert!(found.contains(&color.to_array()), "{color:?} is not there");
    }
    // Nothing keeps a colour of its own but the cube, which has those of the style.
    let before = colors(&tour(None));
    let style: Vec<_> = {
        let mut shown = Shown::new();
        shown.view.view_cube = Some(ViewCube::default());
        shown.view.look = look;
        colors(&shown.frame()).into_iter().collect()
    };
    let none = Color32::TRANSPARENT.to_array();
    let kept = found.intersection(&before);
    let kept: Vec<_> = kept
        .filter(|c| **c != none && !style.contains(*c))
        .collect();
    assert!(kept.is_empty(), "{kept:?}");
}

/// PV-V3D-3.9, PV-ASM-3.3
#[test]
fn an_axis_has_one_colour_on_the_cube_and_on_the_handles() {
    let mut shown = Shown::new();
    let axes = shown.view.look.axes.map(|c| c.to_array());
    shown.view.view_cube = Some(ViewCube::default());
    let cube = colors(&shown.frame());
    shown.view.view_cube = None;
    shown.select(1);
    let handles = colors(&shown.frame());
    for axis in axes {
        assert!(cube.contains(&axis) && handles.contains(&axis), "{axis:?}");
    }
}

/// PV-V3D-4.16
#[test]
fn larger_handles_are_farther_out_and_taken_where_they_are() {
    let mut shown = Shown::new();
    shown.view.camera.projection = Projection::Parallel;
    shown.select(1);
    let pivot = shown.seen(shown.view.pivot(1).unwrap());
    let length = |shown: &Shown| {
        let tip = shown.view.handle_position(Handle::Move(Axis::Z)).unwrap();
        tip.distance(pivot)
    };
    let before = length(&shown);
    shown.view.look.handle_scale = 1.5;
    assert!((length(&shown) / before - 1.5).abs() < 0.05);
    // At the edge of a tip that is larger too.
    let tip = shown.view.handle_position(Handle::Move(Axis::Z)).unwrap();
    shown.drag(tip + vec2(16.0, 0.0), vec2(0.0, -30.0));
    let drag = shown.view.drag_state().unwrap();
    assert_eq!(drag.handle, Handle::Move(Axis::Z));
    shown.view.cancel_gesture();
    shown.release(tip);
    shown.view.plane_handle = Some(PlaneHandle::turning(level()));
    let reach = |shown: &Shown| {
        let at = |grip| shown.view.plane_handle_position(grip).unwrap();
        at(PlaneGrip::Move).distance(at(PlaneGrip::TurnU))
    };
    let large = reach(&shown);
    shown.view.look.handle_scale = 1.0;
    assert!((large / reach(&shown) - 1.5).abs() < 0.05);
}

/// PV-V3D-4.17
#[test]
fn a_host_writes_the_words_in_its_own_language() {
    let mut shown = Shown::new();
    let body = |shown: &Shown, i| {
        Subject::Body(BodyId::part(shown.view.data(), i, BodyPart::Whole).unwrap())
    };
    let on_each_other = [body(&shown, 1), body(&shown, 3)];
    let holes = [shown.hole(1), shown.hole(2)];
    for subjects in [on_each_other, holes] {
        let query = Query::new(Quantity::Clearance, subjects);
        shown.view.annotate(&query).unwrap();
    }
    for (field, at) in [
        (None, [-9.0, -9.0, 4.0]),
        (Some(FieldInfo::default()), [33.0, -9.0, 2.0]),
    ] {
        shown.view.pins.push(Pin {
            probe: Probe {
                mesh: None,
                name: "part".into(),
                layer: None,
                primitive: 0,
                weights: [1.0, 0.0, 0.0],
                world: at,
                local: at,
                field,
                reading: Reading::None(Validity::Masked),
                sample: None,
                interpolated: false,
                cut_face: false,
            },
            label: String::new(),
        });
    }
    let has = |shapes: &[Shape], text: &str| texts(shapes).iter().any(|(t, _)| t.contains(text));
    let english = shown.frame();
    let expected = [
        "touching or crossing",
        "Centre to centre",
        "no field here",
        "masked",
    ];
    for word in expected {
        assert!(has(&english, word), "{word}: {:?}", texts(&english));
    }
    shown.view.look.translate = |word| match word {
        SceneWord::Touching => "berührt".into(),
        SceneWord::Round(_) => "Mitte zu Mitte".into(),
        SceneWord::NoField => "kein Feld".into(),
        SceneWord::NoValue(Validity::Masked) => "ausgenommen".into(),
        other => other.to_string().into(),
    };
    let german = shown.frame();
    for word in ["berührt", "Mitte zu Mitte ≈ 25", "kein Feld", "ausgenommen"] {
        assert!(has(&german, word), "{word}: {:?}", texts(&german));
    }
    assert!(expected.iter().all(|word| !has(&german, word)));
}

/// PV-ASM-2.6
#[test]
fn drags_dimensions_and_the_section_have_one_unit() {
    let mut shown = Shown::new();
    let holes = [shown.hole(1), shown.hole(2)];
    let query = Query::new(Quantity::Clearance, holes);
    shown.view.annotate(&query).unwrap();
    shown.select(3);
    let tip = shown.view.handle_position(Handle::Move(Axis::Z)).unwrap();
    for unit in LengthUnit::ALL {
        shown.view.unit = unit;
        shown.view.look.text_size = 15.0;
        let shapes = shown.drag(tip, vec2(0.0, -60.0));
        shown.view.cancel_gesture();
        shown.release(tip);
        let written = texts(&shapes);
        let with_unit = |start: &str| {
            let own = written.iter().find(|(t, _)| t.starts_with(start)).unwrap();
            assert!(own.0.contains(unit.symbol()), "{own:?}");
            own.1
        };
        assert!((with_unit("Z +") - 16.0).abs() < f32::EPSILON);
        assert!((with_unit("≈") - 15.0).abs() < f32::EPSILON);
    }
}

/// PV-FIELD-26.2
#[test]
fn the_controls_of_a_section_read_and_write_in_the_unit() {
    let shown = Shown::new();
    let scene = shown.view.data();
    let start = SectionPlane {
        offset: 1.234_56,
        ..SectionPlane::default()
    };
    for (unit, text) in [
        (LengthUnit::Mm, "1.235"),
        (LengthUnit::Inch, "0.0486"),
        (LengthUnit::Mil, "48.6"),
    ] {
        let (mut harness, mut section) = (Harness::new(), start);
        let mut frame = |harness: &mut Harness| {
            let (mut is_changed, mut at, mut has_unit) = (false, None, false);
            let output = harness.output(|ui| {
                is_changed = section_controls(ui, &mut section, scene, unit);
            });
            for clipped in &output.shapes {
                if let Shape::Text(t) = &clipped.shape {
                    has_unit |= t.galley.text().trim() == unit.symbol();
                    if t.galley.text() == text {
                        at = Some(t.visual_bounding_rect().center());
                    }
                }
            }
            assert!(has_unit, "{}", unit.symbol());
            (is_changed, at, section)
        };
        frame(&mut harness);
        let (is_changed, at, section) = frame(&mut harness);
        assert!(!is_changed);
        assert_eq!(section, start, "to look at it changes nothing");
        let at = at.expect(text);
        harness.hover(at.x, at.y);
        frame(&mut harness);
        harness.primary(at.x, at.y, true);
        frame(&mut harness);
        harness.hover(at.x + 100.0, at.y);
        let (is_changed, _, section) = frame(&mut harness);
        let moved = section.offset - start.offset;
        assert!(
            is_changed && (0.3..0.7).contains(&moved),
            "{moved} mm by a drag in {}",
            unit.symbol()
        );
    }
}

/// PV-ASM-7.3
#[test]
fn a_panel_reads_the_alignment_of_a_view_it_only_looks_at() {
    let mut shown = Shown::new();
    shown.select(1);
    shown.view.set_aligning(true).unwrap();
    let step = |view: &Scene3dView| view.align_state().unwrap().step();
    let mut asked = vec![step(&shown.view)];
    for i in [1, 2] {
        if let Subject::Feature(id) = shown.hole(i) {
            shown.view.align_pick(id).unwrap();
        }
        asked.push(step(&shown.view));
    }
    let texts: Vec<_> = asked.iter().map(ToString::to_string).collect();
    assert_eq!(
        asked,
        [AlignStep::Source, AlignStep::Target, AlignStep::Ready]
    );
    assert_eq!(texts[0], "Pick a face or an edge of the part that moves");
    // The source is where the part is shown, and the same scene given again changes nothing.
    let state = shown.view.align_state().unwrap();
    let source = state.moving().unwrap().source;
    assert_eq!(shown.view.feature(source.id).unwrap(), source);
    let again = Arc::new(Scene3dData::clone(shown.view.data()));
    shown.view.set_data(again);
    assert_eq!(shown.view.align_state(), Some(state));
}
