//! What a frame of the 3D view and a change in it cost with many parts, counted and not timed.
#![expect(
    unsafe_code,
    reason = "the calls of OpenGL are counted by functions that stand in for a driver"
)]

mod fixture;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Arc;

use ecad_egui::assembly::Pose;
use ecad_egui::{InstanceLook, ModelStream, PreparedModel, Scene3dData, Scene3dView};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use ecad_model::geometry::Contour;
use egui_glow::glow;
use fixture::{Harness, p};
use pcb_scene3d::loaders::{LoadedModel, ModelError};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, SceneOptions, build_scene};

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static DRAWS: Cell<usize> = const { Cell::new(0) };
    static NAMES: Cell<u32> = const { Cell::new(1) };
}

fn next_name() -> u32 {
    NAMES.set(NAMES.get() + 1);
    NAMES.get()
}

extern "C" fn any() -> usize {
    CALLS.set(CALLS.get() + 1);
    1
}

extern "C" fn no_error() -> u32 {
    glow::NO_ERROR
}

extern "C" fn draw() {
    any();
    DRAWS.set(DRAWS.get() + 1);
}

extern "C" fn create() -> u32 {
    next_name()
}

extern "C" fn generate(count: i32, out: *mut u32) {
    for i in 0..count as usize {
        // SAFETY: the caller gives room for `count` names, as OpenGL asks for.
        unsafe { *out.add(i) = next_name() };
    }
}

extern "C" fn text(name: u32) -> *const c_char {
    let text: &CStr = if name == glow::SHADING_LANGUAGE_VERSION {
        c"3.30"
    } else {
        c"3.3 counting"
    };
    text.as_ptr()
}

extern "C" fn integer(name: u32, out: *mut i32) {
    let value = if name == glow::MAX_TEXTURE_SIZE {
        8192
    } else {
        0
    };
    // SAFETY: the caller gives room for the number, as OpenGL asks for.
    unsafe { *out = value };
}

extern "C" fn status(_: u32, name: u32, out: *mut i32) {
    // SAFETY: the caller gives room for the number, as OpenGL asks for.
    unsafe { *out = i32::from(name != glow::INFO_LOG_LENGTH) };
}

fn driver() -> Arc<glow::Context> {
    let load = |name: &str| -> *const c_void {
        match name {
            "glGetString" | "glGetStringi" => text as *const c_void,
            "glGetIntegerv" => integer as *const c_void,
            "glGetShaderiv" | "glGetProgramiv" => status as *const c_void,
            "glCreateShader" | "glCreateProgram" => create as *const c_void,
            "glGetError" => no_error as *const c_void,
            _ if name.starts_with("glGen") && !name.contains("Mipmap") => generate as *const c_void,
            _ if name.starts_with("glDraw") && !name.starts_with("glDrawBuffer") => {
                draw as *const c_void
            }
            _ => any as *const c_void,
        }
    };
    // SAFETY: the functions above have the shape of those that glow asks for by these names. The others
    // are called with whatever arguments, which `any` does not look at.
    Arc::new(unsafe { glow::Context::from_loader_function(load) })
}

/// A view that is painted by the driver that counts.
struct Painted {
    h: Harness,
    painter: egui_glow::Painter,
    view: Scene3dView,
}

impl Painted {
    fn new(data: Arc<Scene3dData>) -> Self {
        Self {
            h: Harness::new(),
            painter: egui_glow::Painter::new(driver(), "", None, false).unwrap(),
            view: Scene3dView::new(data),
        }
    }

    /// The calls and the draws among them of one frame.
    fn frame(&mut self) -> (usize, usize) {
        let view = &mut self.view;
        let shapes = self.h.frame(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        CALLS.set(0);
        DRAWS.set(0);
        self.painter.paint_primitives([800, 600], 1.0, &shapes);
        (CALLS.get(), DRAWS.get())
    }
}

fn part() -> Scene3dData {
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.7, 1.0], 0.5, 0.5);
    let body = Mesh::block("body", [0.0; 3], [1.0, 1.0, 1.0]);
    let lid = Mesh::block("lid", [0.0, 0.0, 1.0], [1.0, 1.0, 1.2]);
    Scene3dData::from_meshes([(body, metal.clone()), (lid, metal)])
}

/// Copies of one part in a square.
fn copies(count: u32) -> Arc<Scene3dData> {
    let one = part();
    let place = |i: u32| {
        let at = [f64::from(i % 20) * 2.0, f64::from(i / 20) * 2.0, 0.0];
        Pose::at(at).transform().unwrap()
    };
    let all = (1..=count).map(|i| (i, &one, place(i)));
    Arc::new(Scene3dData::assembled(all).unwrap())
}

/// PV-V3D-4.10
#[test]
fn a_still_frame_costs_as_much_more_as_there_are_more_parts() {
    let cost = |count: u32| {
        let mut shown = Painted::new(copies(count));
        shown.frame();
        let uploaded = shown.view.uploads();
        let (calls, draws) = shown.frame();
        assert_eq!(shown.frame(), (calls, draws), "every frame alike");
        assert_eq!(shown.view.uploads(), uploaded);
        assert!(draws >= 2 * count as usize);
        (calls, draws, uploaded.geometry)
    };
    let (few, many) = (cost(100), cost(400));
    assert_eq!(few.2, many.2, "copies share their buffers");
    let more = |a: usize, b: usize| b.saturating_sub(4 * a);
    assert_eq!((more(few.0, many.0), more(few.1, many.1)), (0, 0));
}

/// PV-V3D-7.1
#[test]
fn a_look_costs_no_upload_and_a_hidden_part_no_draw() {
    let mut shown = Painted::new(copies(50));
    shown.frame();
    let (_, all) = shown.frame();
    let uploaded = shown.view.uploads();
    let mut look = InstanceLook {
        opacity: 0.3,
        ..InstanceLook::default()
    };
    shown.view.set_instance_look(7, look.clone());
    let (_, faded) = shown.frame();
    // The far and the near side of each of its two meshes.
    assert_eq!(faded, all + 2);
    look.visible = false;
    shown.view.set_instance_look(7, look);
    assert_eq!(shown.frame().1, all - 2);
    assert_eq!(shown.view.uploads(), uploaded);
}

/// PV-V3D-5.1
#[test]
fn many_parts_of_a_known_model_are_there_after_few_calls() {
    let mut board = Board {
        outlines: vec![Contour::rect(p(0.0, 0.0), p(100.0, 80.0))],
        ..Board::default()
    };
    for i in 0..2000 {
        board.components.push(Component {
            position: p(f64::from(i % 50) * 2.0, f64::from(i / 50) * 2.0),
            models: vec![Model3d::from_path("part.step")],
            ..Component::default()
        });
    }
    let board = Arc::new(board);
    let scene = build_scene(&board, &SceneOptions::default());
    let bare = Arc::new(Scene3dData::board_only(&scene));
    let known = PreparedModel::from(LoadedModel {
        meshes: vec![Mesh::block("body", [0.0; 3], [1.0, 1.0, 1.0])],
        ..LoadedModel::default()
    });
    let mut view = Scene3dView::new(Arc::clone(&bare));
    let decode = move |_: &Model3d, _: &_| Ok::<_, ModelError>(known.clone());
    let mut stream = ModelStream::start(bare, Arc::new(scene), board, 0, decode, || {});
    let mut calls = 0;
    while stream.progress().is_some() {
        stream.update(&mut view);
        calls += 1;
    }
    assert_eq!(view.data().components.len(), 2000);
    assert!(calls <= 3, "{calls} frames");
}
