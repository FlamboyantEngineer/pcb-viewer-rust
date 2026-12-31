//! A 3D view with a pointer and keys.
#![allow(dead_code, reason = "each test file uses its own part")]

use std::collections::BTreeSet;

use ecad_egui::assembly::{Feature, FeatureId};
use ecad_egui::{Overlay3d, PlaneEvent, Scene3dData, Scene3dEvents, Scene3dView};
use ecad_field::V3;
use ecad_model::Board;
use egui::{CursorIcon, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, Shape};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, Scene};

use crate::fixture::Harness;

/// A metal solid on the board layer for measurements and gestures.
pub fn solid(mesh: Mesh) -> Scene3dData {
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
    let scene = Scene {
        materials: vec![metal],
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels)
}

/// A view in a window of its own. Each test file adds the steps of its subject.
pub struct Shown {
    pub harness: Harness,
    pub view: Scene3dView,
    /// What the host shows over the scene.
    pub markers: Vec<Overlay3d>,
    /// Whether the host does with the plane what it is told.
    pub is_following: bool,
    /// All that was told of the plane.
    pub told: Vec<PlaneEvent>,
    /// The pointer that the last frame asked for.
    pub cursor: CursorIcon,
}

impl Shown {
    /// Before its first frame.
    pub fn showing(view: Scene3dView) -> Self {
        Self {
            harness: Harness::new(),
            view,
            markers: Vec::new(),
            is_following: false,
            told: Vec::new(),
            cursor: CursorIcon::Default,
        }
    }

    pub fn frame(&mut self) -> Scene3dEvents {
        let events = self.output().0;
        for event in &events.plane {
            if let PlaneEvent::Previewed { plane, .. } | PlaneEvent::Cancelled { plane } = event
                && self.is_following
                && let Some(handle) = &mut self.view.plane_handle
            {
                handle.plane = *plane;
            }
        }
        self.told.extend(&events.plane);
        events
    }

    /// A frame, with all that egui gives back for it.
    pub fn output(&mut self) -> (Scene3dEvents, FullOutput) {
        let mut events = Scene3dEvents::default();
        let (view, markers, cursor) = (&mut self.view, &self.markers, &mut self.cursor);
        let output = self.harness.output(|ui| {
            events = view.show_with(ui, &BTreeSet::new(), markers);
            *cursor = ui.ctx().output(|o| o.cursor_icon);
        });
        (events, output)
    }

    /// Where a point of the scene is on the screen.
    pub fn seen(&self, p: V3) -> Pos2 {
        self.view.project(p.map(|v| v as f32)).unwrap()
    }

    pub fn move_to(&mut self, at: Pos2) -> Scene3dEvents {
        self.harness.hover(at.x, at.y);
        self.frame()
    }

    pub fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) -> Scene3dEvents {
        self.harness.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
        self.frame()
    }

    /// Moves to a place and holds the primary button down there.
    pub fn press(&mut self, at: Pos2) -> Scene3dEvents {
        self.move_to(at);
        self.button(at, PointerButton::Primary, true)
    }

    pub fn release(&mut self, at: Pos2) -> Scene3dEvents {
        self.button(at, PointerButton::Primary, false)
    }

    pub fn key(&mut self, key: Key) -> Scene3dEvents {
        for pressed in [true, false] {
            self.harness.key(key, pressed);
        }
        self.frame()
    }

    /// The only feature of an instance that fits.
    pub fn feature(&mut self, instance: u32, fits: impl Fn(&Feature) -> bool) -> Feature {
        let all = self.view.features(instance).unwrap();
        let found: Vec<_> = all.into_iter().filter(fits).collect();
        assert_eq!(found.len(), 1, "{found:?}");
        found[0]
    }

    pub fn feature_id(&mut self, instance: u32, fits: impl Fn(&Feature) -> bool) -> FeatureId {
        self.feature(instance, fits).id
    }
}

/// The single shapes of a picture, in the order in which they are painted.
pub fn shapes(output: &FullOutput) -> Vec<Shape> {
    fn walk(shape: &Shape, out: &mut Vec<Shape>) {
        match shape {
            Shape::Vec(all) => all.iter().for_each(|shape| walk(shape, out)),
            single => out.push(single.clone()),
        }
    }
    let mut out = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}
