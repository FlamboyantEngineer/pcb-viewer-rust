//! DR-3: an idle view stops asking for repaints, with or without the bundled fonts, and so does the 3D
//! view with everything on that can move or that is worked out in steps.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ecad_egui::assembly::Pose;
use ecad_egui::measure::{BodyId, Quantity, Query, Subject};
use ecad_egui::{
    Clip, CubePlace, DrawingView, Highlight, InstanceLook, NetHighlighter, NetOverlay, PlaneHandle,
    Scene3dData, Scene3dView, ViewCube,
};
use ecad_field::Plane;
use fixture::{Harness, arc};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::NoModels;

fn delay(h: &mut Harness, mut show: impl FnMut(&mut egui::Ui)) -> Duration {
    let out = h.output(|ui| show(ui));
    out.viewport_output.values().next().unwrap().repaint_delay
}

#[test]
fn an_idle_view_stops_requesting_repaints() {
    let mut h = Harness::new();
    let mut view = DrawingView::new(arc(fixture::kicad_sheet()));
    let delays: Vec<Duration> = (0..5)
        .map(|_| {
            delay(&mut h, |ui| {
                view.show(ui, &Highlight::default(), &[]);
            })
        })
        .collect();
    // Installing the fonts may take a pass or two; after that the view is idle.
    assert!(
        delays[2..].iter().all(|d| *d == Duration::MAX),
        "idle frames keep requesting repaints: {delays:?}"
    );
}

/// Shows frames until none is asked for, and checks that none is after that.
fn come_to_rest(h: &mut Harness, view: &mut Scene3dView, what: &str) {
    /// Two seconds, much longer than any turn of the camera takes.
    const MOST: usize = 120;
    let mut frame = || {
        delay(h, |ui| {
            view.show(ui, &BTreeSet::from([0]));
        })
    };
    let moved = (0..MOST).take_while(|_| frame() != Duration::MAX).count();
    assert!(moved < MOST, "{what}: no rest after {moved} frames");
    for i in 0..3 {
        assert_eq!(frame(), Duration::MAX, "{what}: frame {i} at rest");
    }
}

/// PV-V3D-1.7
#[test]
fn a_3d_view_with_everything_on_comes_to_rest() {
    let board = fixture::board(6, 4);
    let options = SceneOptions::default();
    let one = Scene3dData::build(&board, &options, &mut NoModels);
    // The first is the scene's own board, which a highlighted net belongs to.
    let mut scene = one.clone();
    for (i, z) in [(1, 20.0), (2, 40.0)] {
        let place = Pose::at([0.0, 0.0, z]).transform().unwrap();
        scene.append(&one, &place, i, 1000 * i as usize).unwrap();
    }
    let mut nets = NetHighlighter::new(options);
    let overlay = loop {
        if let NetOverlay::Ready(overlay) = nets.update(&board, &BTreeSet::from([0])) {
            break overlay;
        }
    };
    let mut h = Harness::new();
    let mut view = Scene3dView::new(Arc::new(scene));
    come_to_rest(&mut h, &mut view, "bare");

    view.view_cube = Some(ViewCube::default());
    view.scale_bar = true;
    view.wireframe = true;
    view.set_assembly_editing(true);
    view.select_instance(Some(1)).unwrap();
    view.set_net_overlay(Some(overlay));
    let ghost = InstanceLook {
        opacity: 0.2,
        pickable: false,
        ..InstanceLook::default()
    };
    view.set_instance_look(2, ghost);
    let ids = [1, 2].map(|i| BodyId::instance(view.data(), i).unwrap());
    let query = Query::new(Quantity::Clearance, ids.map(Subject::Body));
    view.annotate(&query).unwrap();
    let across = Plane::across([0.0; 3], [1.0, 0.2, 0.0]).unwrap();
    view.plane_handle = Some(PlaneHandle::turning(across));
    view.clip = Some(Clip::new(across));
    h.hover(400.0, 300.0);
    come_to_rest(&mut h, &mut view, "handles, cut and net");

    let before = view.camera;
    let corner = view
        .view_cube_position(CubePlace::new(1, -1, 1).unwrap())
        .unwrap();
    h.click(corner.x, corner.y);
    come_to_rest(&mut h, &mut view, "a turn of the camera");
    assert_ne!(view.camera, before);

    h.hover(400.0, 300.0);
    view.set_aligning(true).unwrap();
    come_to_rest(&mut h, &mut view, "aligning");
    view.cancel_gesture();
    view.set_measuring(true);
    come_to_rest(&mut h, &mut view, "measuring");
}
