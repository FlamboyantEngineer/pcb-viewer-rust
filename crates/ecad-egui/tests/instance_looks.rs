//! What a view shows of each instance of its scene, and what a click there tells (`specs/VIEW-3D.md`,
//! PV-V3D-7).

mod fixture;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ecad_egui::assembly::{
    AlignStep, AssemblyError, AssemblyEvent, Axis, FeatureKind, FeaturePart, Handle, Pose, Shape,
    SuppliedFeature,
};
use ecad_egui::measure::{BodyId, PickFilter, Quantity, Query, Subject};
use ecad_egui::{
    Clip, Hit, InstanceLook, MeshHighlight, MeshId, Scene3dData, Scene3dEvents, Scene3dView,
    SceneLayer, Surroundings, ViewPreset,
};
use ecad_field::Plane;
use ecad_model::Board;
use ecad_model::board::Component;
use ecad_model::geometry::Contour;
use egui::{Event, Modifiers, PointerButton, Pos2};
use fixture::{Harness, p};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, SceneOptions};

/// A block of 12 by 12 by 8 mm of a material with this name.
fn block(material: &str) -> Scene3dData {
    let mesh = Mesh::block("bar", [-6.0, -6.0, 0.0], [6.0, 6.0, 8.0]);
    let material = Material::from_srgb_f32(material, [0.6, 0.6, 0.7, 1.0], 0.2, 0.5);
    Scene3dData::from_meshes([(mesh, material)])
}

/// Instance 1 on the left and 2 on the right.
fn pair(one: &Scene3dData) -> Scene3dData {
    let place = |x: f64| Pose::at([x, 0.0, 0.0]).transform().unwrap();
    Scene3dData::assembled([(1, one, place(-20.0)), (2, one, place(20.0))]).unwrap()
}

const TOP_1: [f32; 3] = [-20.0, 0.0, 8.0];
const TOP_2: [f32; 3] = [20.0, 0.0, 8.0];

fn hidden() -> InstanceLook {
    InstanceLook {
        visible: false,
        ..InstanceLook::default()
    }
}

/// As the parts around an isolated one.
fn ghost() -> InstanceLook {
    InstanceLook {
        opacity: 0.15,
        pickable: false,
        ..InstanceLook::default()
    }
}

struct Shown {
    h: Harness,
    view: Scene3dView,
}

impl Shown {
    fn new(scene: Scene3dData) -> Self {
        let mut shown = Self {
            h: Harness::new(),
            view: Scene3dView::new(Arc::new(scene)),
        };
        shown.view.set_assembly_editing(true);
        shown.frame();
        shown.frame();
        shown
    }

    fn frame(&mut self) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        let view = &mut self.view;
        self.h
            .frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    fn at(&self, place: [f32; 3]) -> Pos2 {
        self.view.project(place).unwrap()
    }

    fn move_to(&mut self, at: Pos2) -> Scene3dEvents {
        self.h.hover(at.x, at.y);
        self.frame()
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) -> Scene3dEvents {
        self.h.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
        self.frame()
    }

    fn click(&mut self, at: Pos2, button: PointerButton) -> Scene3dEvents {
        self.move_to(at);
        self.button(at, button, true);
        self.button(at, button, false)
    }

    fn hovered(&mut self, place: [f32; 3]) -> Option<Hit> {
        self.move_to(self.at(place)).hovered
    }

    /// Drags instance 1 along Y and keeps the button down.
    fn drag(&mut self) -> Pos2 {
        self.view.select_instance(Some(1)).unwrap();
        self.frame();
        let from = self.view.handle_position(Handle::Move(Axis::Y)).unwrap();
        self.move_to(from);
        self.button(from, PointerButton::Primary, true);
        let to = from + (self.at([-20.0, 12.0, 0.0]) - self.at([-20.0, 0.0, 0.0]));
        self.move_to(to);
        assert!(self.y() > 5.0);
        to
    }

    fn y(&self) -> f64 {
        self.view.data().instance_pose(1).unwrap().position[1]
    }
}

fn drawn(view: &Scene3dView) -> BTreeSet<u32> {
    view.shown_meshes().map(|m| m.id.instance).collect()
}

/// PV-V3D-7.1
#[test]
fn hiding_another_part_leaves_the_drag_the_selection_and_the_scene() {
    let mut shown = Shown::new(pair(&block("steel")));
    let to = shown.drag();
    let (y, revision) = (shown.y(), shown.view.data().revision());
    shown.view.set_instance_look(2, hidden());
    assert_eq!(shown.frame().assembly, []);
    assert_eq!(drawn(&shown.view), BTreeSet::from([1]));
    assert_eq!(
        (shown.y().to_bits(), shown.view.data().revision()),
        (y.to_bits(), revision)
    );
    let end = shown.button(to, PointerButton::Primary, false).assembly;
    assert!(
        matches!(end[..], [AssemblyEvent::Committed { instance: 1, .. }]),
        "{end:?}"
    );
    assert_eq!(shown.view.selected_instance(), Some(1));
    assert_eq!(shown.hovered(TOP_2), None);
    shown.view.set_instance_looks(BTreeMap::new());
    assert_eq!(shown.hovered(TOP_2).unwrap().mesh.instance, 2);
}

/// PV-V3D-7.1
#[test]
fn a_faded_part_that_was_hidden_comes_back_as_it_was() {
    let mut view = Scene3dView::new(Arc::new(pair(&block("a"))));
    let faded = InstanceLook {
        opacity: 0.3,
        ..InstanceLook::default()
    };
    view.set_instance_look(1, faded.clone());
    view.set_instance_visible(1, false);
    assert!(!view.is_instance_visible(1) && view.is_instance_visible(2));
    assert_eq!(drawn(&view), BTreeSet::from([2]));
    view.set_instance_visible(1, true);
    assert_eq!(view.instance_looks().get(&1), Some(&faded));
    view.set_instance_visible(2, false);
    view.set_instance_visible(2, true);
    assert_eq!(view.instance_looks().len(), 1, "2 has no look of its own");
}

/// PV-V3D-7.2
#[test]
fn a_hidden_part_stays_selected_without_handles() {
    let mut shown = Shown::new(pair(&block("steel")));
    shown.view.select_instance(Some(1)).unwrap();
    shown.frame();
    let handle = Handle::Move(Axis::Y);
    let at = shown.view.handle_position(handle).unwrap();
    for look in [
        hidden(),
        InstanceLook {
            opacity: 0.0,
            ..InstanceLook::default()
        },
        InstanceLook {
            opacity: f32::NAN,
            ..InstanceLook::default()
        },
        InstanceLook {
            board_visible: false,
            ..InstanceLook::default()
        },
    ] {
        shown.view.set_instance_look(1, look.clone());
        assert_eq!(shown.frame().assembly, []);
        assert_eq!(shown.view.selected_instance(), Some(1));
        assert_eq!(shown.view.handle_position(handle), None, "{look:?}");
        // A press where the arrow was turns the camera.
        let camera = shown.view.camera;
        shown.move_to(at);
        shown.button(at, PointerButton::Primary, true);
        shown.move_to(at + egui::vec2(20.0, 0.0));
        shown.button(at, PointerButton::Primary, false);
        assert!(shown.y().abs() < 1e-9);
        assert_ne!(shown.view.camera, camera);
        shown.view.camera = camera;
    }
    shown.view.set_instance_look(1, InstanceLook::default());
    shown.frame();
    assert!(shown.view.handle_position(handle).is_some());
    // The same for one whose meshes the host has left out of the scene.
    let less = pair(&block("steel")).filtered(|m| m.id.instance != 1);
    shown.view.set_data(Arc::new(less));
    assert_eq!(shown.frame().assembly, []);
    assert_eq!(shown.view.selected_instance(), Some(1));
    assert_eq!(shown.view.handle_position(handle), None);
}

/// PV-V3D-7.3
#[test]
fn a_faded_part_takes_the_pointer_unless_it_is_a_ghost() {
    let one = block("steel");
    let place = |z: f64| Pose::at([0.0, 0.0, z]).transform().unwrap();
    let stack = Scene3dData::assembled([(1, &one, place(0.0)), (2, &one, place(20.0))]).unwrap();
    let mut shown = Shown::new(stack);
    shown.view.camera.preset(ViewPreset::Top);
    shown.frame();
    let top = [0.5, 0.5, 28.0];
    let mut found = |look: InstanceLook| {
        shown.view.set_instance_look(2, look);
        let at = shown.at(top);
        let hit = shown.hovered(top).unwrap().mesh.instance;
        assert_eq!(
            shown.view.surface_at(at).unwrap().mesh.unwrap().instance,
            hit
        );
        let feature = shown.view.feature_at(at).unwrap().unwrap();
        assert_eq!(feature.id.mesh.instance, hit);
        shown.view.select_instance(None).unwrap();
        let events = shown.click(at, PointerButton::Primary).assembly;
        assert_eq!(events, [AssemblyEvent::Selected(Some(hit))]);
        hit
    };
    assert_eq!(found(InstanceLook::default()), 2);
    for opacity in [0.9, 0.01] {
        let faded = InstanceLook {
            opacity,
            ..InstanceLook::default()
        };
        assert_eq!(found(faded), 2, "{opacity}");
    }
    assert_eq!(found(ghost()), 1);
    assert_eq!(found(hidden()), 1);
    shown.view.set_instance_look(2, ghost());
    assert_eq!(drawn(&shown.view), BTreeSet::from([1, 2]), "it is drawn");
    // Its edges are passed too.
    let at = shown.at([6.0, 0.0, 28.0]);
    let edge = shown.view.feature_at(at).unwrap();
    assert!(edge.is_none_or(|f| f.id.mesh.instance == 1), "{edge:?}");
}

/// PV-V3D-7.3, PV-MEAS-7.6, PV-ASM-7.7
#[test]
fn only_a_part_that_takes_the_pointer_has_corners_and_edges_to_pick() {
    let mut shown = Shown::new(pair(&block("steel")));
    shown.view.camera.preset(ViewPreset::Top);
    shown.view.measure.quantity = Quantity::Clearance;
    shown.frame();
    let of = |subject: Subject| match subject {
        Subject::Spot(id, _) | Subject::Feature(id) | Subject::Axis(id) => id.mesh.instance,
        Subject::Point(anchor) => anchor.instance,
        Subject::Body(id) => id.instance,
        other => panic!("{other:?}"),
    };
    let places = [[26.0, 6.0, 8.0], [26.0, 0.0, 8.0], [20.0, 0.0, 8.0]];
    let faded = InstanceLook {
        opacity: 0.3,
        ..InstanceLook::default()
    };
    for (look, is_found) in [(faded, true), (ghost(), false), (hidden(), false)] {
        shown.view.set_instance_look(2, look.clone());
        for filter in [PickFilter::Auto, PickFilter::Points] {
            shown.view.measure.filter = filter;
            for place in places {
                let found = shown.view.subject_at(shown.at(place)).unwrap().map(of);
                let expected = is_found.then_some(2);
                assert_eq!(found, expected, "{look:?} {filter:?} {place:?}");
            }
        }
    }
}

/// PV-ASM-7.7
#[test]
fn a_hidden_part_offers_no_feature_to_align() {
    let mut shown = Shown::new(pair(&block("steel")));
    // Without triangles nothing but its instance says whether it is seen.
    let line = [[-6.0, -6.0, 8.0], [6.0, -6.0, 8.0]];
    let given = SuppliedFeature {
        number: 4,
        kind: FeatureKind::Edge,
        shape: Shape::Line {
            from: line[0],
            to: line[1],
        },
        triangles: Vec::new(),
        outline: vec![line.to_vec()],
    };
    shown.view.supply_features(2, vec![given]).unwrap();
    let all = shown.view.features(2).unwrap();
    let id = all
        .iter()
        .map(|f| f.id)
        .find(|id| id.part == FeaturePart::Supplied(4));
    shown.view.set_aligning(true).unwrap();
    let mut offered = |look: InstanceLook| {
        shown.view.set_instance_look(2, look);
        let all = shown.view.eligible_features().unwrap();
        let count = all.iter().filter(|f| f.id.mesh.instance == 2).count();
        let picked = shown.view.align_pick(id.unwrap());
        shown.view.align_again(AlignStep::Source).unwrap();
        (count, picked)
    };
    assert_eq!(offered(hidden()), (0, Err(AssemblyError::Hidden)));
    let (count, picked) = offered(ghost());
    assert!(
        count > 1 && picked == Ok(AlignStep::Target),
        "{count} {picked:?}"
    );
}

/// PV-V3D-7.4
#[test]
fn a_hidden_part_has_no_cut_face_and_no_dimension() {
    let mut shown = Shown::new(pair(&block("steel")));
    shown.view.camera.preset(ViewPreset::Top);
    let level = Plane::across([0.0, 0.0, 4.0], [0.0, 0.0, 1.0]).unwrap();
    shown.view.clip = Some(Clip::new(level));
    shown.frame();
    let cut = [20.0, 0.0, 4.0];
    let hit = shown.hovered(cut).unwrap();
    assert!(hit.cut_face && hit.mesh.instance == 2, "{hit:?}");
    assert!((hit.world[2] - 4.0).abs() < 1e-3);
    let ids = [1, 2].map(|i| BodyId::instance(shown.view.data(), i).unwrap());
    let query = Query::new(Quantity::Clearance, ids.map(Subject::Body));
    shown.view.annotate(&query).unwrap();
    let shapes = |s: &mut Shown| {
        let view = &mut s.view;
        s.h.frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        })
    };
    shapes(&mut shown);
    let with = shapes(&mut shown);
    shown.view.set_instance_look(2, hidden());
    assert!(shapes(&mut shown) < with, "the dimension ends in nothing");
    assert!(
        shown.view.annotations()[0].result.is_ok(),
        "it has its value"
    );
    assert_eq!(shown.hovered(cut), None);
    shown.view.set_instance_look(2, InstanceLook::default());
    assert_eq!(shapes(&mut shown), with);
    assert_eq!(shown.hovered(cut), Some(hit));
}

fn board() -> Scene3dData {
    let mut board = Board {
        outlines: vec![Contour::rect(p(0.0, 0.0), p(40.0, 30.0))],
        ..Board::default()
    };
    for (i, x) in [10.0, 30.0].into_iter().enumerate() {
        board.components.push(Component {
            designator: format!("U{i}"),
            position: p(x, 15.0),
            ..Component::default()
        });
        board.pads.push(ecad_model::board::Pad {
            component: Some(i),
            position: p(x, 15.0),
            size: ecad_model::geometry::Size::new(4_000_000, 4_000_000),
            ..ecad_model::board::Pad::default()
        });
    }
    Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels)
}

/// PV-V3D-7.1
#[test]
fn components_and_the_bare_board_are_hidden_by_their_numbers_in_their_board() {
    let mut shown = Shown::new(pair(&board()));
    let of = |view: &Scene3dView| -> BTreeSet<(u32, Option<usize>)> {
        let shown = view.shown_meshes();
        shown.map(|m| (m.id.instance, m.id.component)).collect()
    };
    let all = of(&shown.view);
    assert_eq!(all.len(), 6);
    let look = InstanceLook {
        hidden_components: BTreeSet::from([1]),
        ..InstanceLook::default()
    };
    shown.view.set_instance_look(2, look.clone());
    let gone: Vec<_> = all.difference(&of(&shown.view)).copied().collect();
    assert_eq!(gone, [(2, Some(1))]);
    let bare = InstanceLook {
        board_visible: false,
        ..look
    };
    shown.view.set_instance_look(2, bare);
    let gone: Vec<_> = all.difference(&of(&shown.view)).copied().collect();
    assert_eq!(gone, [(2, None), (2, Some(1))]);
}

/// PV-V3D-7.5
#[test]
fn looks_are_kept_with_the_state_and_for_a_part_that_comes_later() {
    let one = block("steel");
    let mut view = Scene3dView::new(Arc::new(Scene3dData::default()));
    let mut look = ghost();
    look.opacity = 7.0;
    look.hidden_components.insert(3);
    view.set_instance_look(2, look.clone());
    look.opacity = 1.0;
    assert_eq!(view.instance_looks(), &BTreeMap::from([(2, look)]));
    let state = view.state();
    let mut other = Scene3dView::new(Arc::new(pair(&one)));
    other.restore(state.clone());
    assert_eq!(other.state(), state);
    view.set_instance_look(2, hidden());
    view.set_data(Arc::new(pair(&one)));
    assert_eq!(drawn(&view), BTreeSet::from([1]));
}

/// PV-V3D-7.5
#[cfg(feature = "serde")]
#[test]
fn a_saved_state_has_the_looks_and_an_older_one_is_read_without() {
    let mut view = Scene3dView::new(Arc::new(pair(&block("steel"))));
    view.set_instance_look(2, ghost());
    view.set_instance_look(1, hidden());
    let state = view.state();
    let text = serde_json::to_string(&state).unwrap();
    let back: ecad_egui::SceneState = serde_json::from_str(&text).unwrap();
    assert_eq!(back, state);
    let older: ecad_egui::SceneState = serde_json::from_str("{\"wireframe\":true}").unwrap();
    assert!(older.wireframe && older.instances.is_empty());
}

/// PV-V3D-7.1
#[test]
fn a_new_view_of_an_isolated_part_is_framed_on_it() {
    let mut shown = Shown::new(pair(&block("steel")));
    let far = shown.view.camera.distance;
    shown.view.set_instance_look(1, hidden());
    shown.view.fit();
    shown.frame();
    assert!((shown.view.camera.target[0] - 20.0).abs() < 1e-3);
    assert!(shown.view.camera.distance < far * 0.8);
    shown.view.set_instance_look(1, ghost());
    shown.view.fit();
    shown.frame();
    let camera = |shown: &Shown| (shown.view.camera.target[0], shown.view.camera.distance);
    let (target, distance) = camera(&shown);
    assert!((target - 20.0).abs() < 1e-3, "ghosts are only around it");
    assert!(distance < far * 0.8);
    shown.view.set_instance_look(2, ghost());
    shown.view.fit();
    shown.frame();
    assert!(camera(&shown).0.abs() < 1e-3, "there are only ghosts");
}

/// PV-V3D-3.4, PV-V3D-6.3
#[test]
fn clicks_and_menus_tell_which_part_and_where() {
    let mut shown = Shown::new(pair(&block("steel")));
    shown.view.select_instance(Some(1)).unwrap();
    shown.frame();
    let at = shown.at(TOP_2);
    let events = shown.click(at, PointerButton::Secondary);
    let hit = events.context.unwrap().hit.unwrap();
    let id = MeshId {
        instance: 2,
        ..MeshId::default()
    };
    assert_eq!((hit.mesh, hit.component, hit.cut_face), (id, None, false));
    let off = (0..3).map(|k| (hit.world[k] - f64::from(TOP_2[k])).abs());
    assert!(off.fold(0.0, f64::max) < 1e-3, "{hit:?}");
    assert_eq!(shown.view.selected_instance(), Some(1), "it is the host's");
    assert_eq!(events.assembly, []);
    assert_eq!(
        shown.click(at, PointerButton::Primary).clicked,
        Some(Some(hit))
    );
    let free = Pos2::new(6.0, 6.0);
    assert_eq!(
        shown.click(free, PointerButton::Primary).clicked,
        Some(None)
    );
    let context = shown.click(free, PointerButton::Secondary).context.unwrap();
    assert_eq!(context.hit, None);
}

/// PV-V3D-3.4
#[test]
fn a_board_without_a_pixel_does_not_hide_the_part_under_it() {
    for (alpha, found) in [(1.0, None), (0.05, None), (0.0, Some(0))] {
        let mut data = board();
        let top = data.bounds.1[2] + 3.0;
        // The laminate over the parts, as they lie over it from below.
        for mesh in data.meshes.iter_mut().filter(|m| m.component.is_none()) {
            mesh.color[3] = alpha;
            mesh.transform[14] += top;
            mesh.bounds.0[2] += top;
            mesh.bounds.1[2] += top;
        }
        data.bounds.1[2] += top;
        let mut shown = Shown::new(data);
        shown.view.camera.preset(ViewPreset::Top);
        shown.frame();
        let hit = shown.hovered([-10.0, 0.0, 1.0]);
        assert_eq!(hit.and_then(|h| h.component), found, "{alpha}");
        assert_eq!(hit.is_some(), found.is_some() || alpha > 0.0);
    }
}

/// PV-V3D-2.14, PV-V3D-4.1
#[test]
fn the_switches_of_a_board_ask_what_a_body_is_and_not_how_it_is_called() {
    let mut scene = Scene3dData::default();
    for (id, material) in [(1, "copper"), (2, "steel")] {
        let place = Pose::at([f64::from(id) * 20.0, 0.0, 0.0]);
        let place = place.transform().unwrap();
        let mut one = block(material);
        one.meshes[0].name = "copper_top".into();
        scene.append(&one, &place, id, 0).unwrap();
    }
    let mut shown = Shown::new(scene);
    assert!(
        shown
            .view
            .data()
            .meshes
            .iter()
            .all(ecad_egui::scene3d::CpuMesh::is_model)
    );
    assert_eq!(shown.view.data().model_triangle_count(), 24);
    let rows = shown.view.layer_rows();
    let rows: Vec<_> = rows.iter().map(|row| row.layer).collect();
    assert_eq!(rows, [SceneLayer::Models]);
    (shown.view.show_board, shown.view.show_copper) = (false, false);
    assert_eq!(drawn(&shown.view), BTreeSet::from([1, 2]));
    // Cut as the solid it is.
    let level = Plane::across([0.0, 0.0, 4.0], [0.0, 0.0, 1.0]).unwrap();
    shown.view.clip = Some(Clip::new(level));
    shown.view.camera.preset(ViewPreset::Top);
    shown.frame();
    assert!(shown.hovered([20.0, 0.0, 4.0]).unwrap().cut_face);
    shown.view.show_components = false;
    assert_eq!(drawn(&shown.view), BTreeSet::new());
}

/// PV-ASM-3.9
#[test]
fn a_drag_goes_on_in_a_scene_that_has_its_part_as_it_was() {
    let one = block("steel");
    let mut shown = Shown::new(pair(&one));
    let to = shown.drag();
    let y = shown.y();
    // Made anew from what the host knows, in which nothing has moved yet, without the other part.
    let mut rest = Scene3dData::default();
    let place = Pose::at([-20.0, 0.0, 0.0]).transform().unwrap();
    rest.append(&one, &place, 1, 0).unwrap();
    shown.view.set_data(Arc::new(rest));
    assert!((shown.y() - y).abs() < 1e-9);
    assert!(shown.view.drag_state().is_some());
    let on = shown.move_to(to + egui::vec2(0.0, -20.0)).assembly;
    assert!(
        !on.iter()
            .any(|e| matches!(e, AssemblyEvent::Cancelled { .. }))
    );
    let end = shown.button(to, PointerButton::Primary, false).assembly;
    let Some(AssemblyEvent::Committed { from, .. }) = end.last() else {
        panic!("{end:?}");
    };
    assert_eq!(from.position, [-20.0, 0.0, 0.0]);
    // Other geometry at the same place is another part.
    shown.view.set_data(Arc::new(pair(&one)));
    shown.frame();
    shown.drag();
    shown.view.set_data(Arc::new(pair(&block("steel"))));
    let end = shown.frame().assembly;
    assert!(
        matches!(end[..], [AssemblyEvent::Cancelled { instance: 1, .. }]),
        "{end:?}"
    );
    assert!(shown.y().abs() < 1e-9);
}

/// PV-V3D-7.3
#[test]
fn a_highlight_and_a_look_fade_apart_from_each_other() {
    let mut shown = Shown::new(pair(&block("steel")));
    shown.view.set_instance_look(2, ghost());
    shown.view.set_highlight(Some(Arc::new(MeshHighlight {
        rest: 0.5,
        ..MeshHighlight::default()
    })));
    assert_eq!(shown.hovered(TOP_1), None, "what is around a highlight");
    shown.view.set_highlight(None);
    assert!(shown.hovered(TOP_1).is_some());
    assert_eq!(shown.hovered(TOP_2), None);
    shown.view.surroundings = Surroundings::Through;
    assert_eq!(shown.hovered(TOP_2), None);
}
