//! What a 2D view with its layers on the GPU really paints, beside the same view drawn as egui triangles.
#![cfg(target_os = "linux")]
#![expect(unsafe_code, reason = "a context of OpenGL is made and read by hand")]

mod fixture;
#[path = "fixture/screen.rs"]
mod screen;

use std::collections::BTreeSet;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::{DrawLayer, Drawing, Item, LayerKind, Prim, Pt, Rgba};
use ecad_egui::{Camera2d, DrawingView, Highlight};
use ecad_model::layer::Side;
use egui::{Color32, FontId, Rect, pos2, vec2};
use fixture::{arc, board};
use screen::{Api, Picture, SIZE, Screen};

const WINDOW: Rect = Rect {
    min: pos2(0.0, 0.0),
    max: pos2(SIZE[0] as f32, SIZE[1] as f32),
};
/// The net of the pour. The parts have those from 0 on.
const POUR: usize = 7;
/// In the pour, and in a hole of it.
const COPPER: Pt = [4.0, 13.0];
const HOLE: Pt = [8.0, 13.0];
/// In the plane, and where a clear item cuts it.
const PLANE: Pt = [22.0, 13.0];
const CUT: Pt = [18.0, 13.0];

fn ring(center: Pt, radius: f32, points: usize) -> Vec<Pt> {
    let angle = |i| i as f32 / points as f32 * std::f32::consts::TAU;
    let point = |a: f32| [center[0] + radius * a.cos(), center[1] + radius * a.sin()];
    (0..points).map(|i| point(angle(i))).collect()
}

fn fill(rings: Vec<Vec<Pt>>) -> Item {
    Item::new(Prim::Fill { rings })
}

/// Parts and tracks, a pour that is large enough for the stencil and has holes, a negative plane with clear
/// items, and a layer of translucent ink whose items overlap.
fn drawing(side: Side) -> Drawing {
    let options = BoardOptions {
        side,
        ..BoardOptions::default()
    };
    let mut d = board_drawing(&board(4, 3), &options);
    let mut pour = DrawLayer::new(
        "pour",
        "Pour",
        LayerKind::Copper,
        Rgba::hex(0xc8_3434),
        true,
    );
    let mut area = fill(vec![
        ring([8.0, 13.0], 5.0, 600),
        ring(HOLE, 1.5, 40),
        ring([10.5, 11.0], 0.8, 40),
    ]);
    area.net = Some(POUR);
    pour.items.push(area);
    let mut plane = DrawLayer::new(
        "plane",
        "Plane",
        LayerKind::Copper,
        Rgba::hex(0x4d_7fc4),
        true,
    );
    plane.items.push(fill(vec![vec![
        [14.0, 9.0],
        [26.0, 9.0],
        [26.0, 17.0],
        [14.0, 17.0],
    ]]));
    for center in [CUT, [24.5, 10.5]] {
        let mut clear = fill(vec![ring(center, 1.2, 40)]);
        clear.clear = true;
        plane.items.push(clear);
    }
    let ink = Rgba::hex(0x20_c0a0).with_alpha(120);
    let mut film = DrawLayer::new("film", "Film", LayerKind::Other, ink, true);
    for x in [2.0, 5.0] {
        let [a, b] = [[x, 1.0], [x + 6.0, 5.0]];
        film.items
            .push(fill(vec![vec![a, [b[0], a[1]], b, [a[0], b[1]]]]));
    }
    let holes = d.layers.len() - 1;
    d.layers.splice(holes..holes, [plane, pour, film]);
    d
}

fn at(view: &DrawingView, p: Pt) -> egui::Pos2 {
    view.camera.to_screen(WINDOW, p)
}

/// The picture of `drawing` with its layers on the GPU or not.
fn picture(
    screen: &mut Screen,
    drawing: &Drawing,
    gpu: bool,
    highlight: &Highlight,
) -> (Picture, DrawingView) {
    let mut view = DrawingView::new(arc(drawing.clone()));
    view.set_gpu(gpu);
    let picture = screen.picture_of(&mut |ui| {
        view.show(ui, highlight, &[]);
        let ink = Color32::WHITE;
        // What is painted after the layers has to come to the same place.
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(4.0, 4.0), vec2(20.0, 20.0)),
            0.0,
            ink,
        );
        let font = FontId::proportional(12.0);
        (ui.painter()).text(pos2(30.0, 4.0), egui::Align2::LEFT_TOP, "after", font, ink);
    });
    assert_eq!(view.gpu(), gpu, "the shaders build");
    (picture, view)
}

/// How far the colours of two places are apart.
fn apart(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|k| a[k].abs_diff(b[k])).max().unwrap_or(0)
}

/// Both ways to draw `drawing` agree but for the edges, which only the GPU smooths.
fn agree(screen: &mut Screen, side: Side, highlight: &Highlight) -> Picture {
    let drawing = drawing(side);
    let (cpu, view) = picture(screen, &drawing, false, highlight);
    let (gpu, _) = picture(screen, &drawing, true, highlight);
    let edges = gpu.differs(&cpu, 40);
    let share = edges as f32 / (SIZE[0] * SIZE[1]) as f32;
    assert!(share < 0.01, "{side:?} {:?}: {share}", highlight.nets);
    for p in [COPPER, HOLE, PLANE, CUT] {
        let (cpu, gpu) = (cpu.at(at(&view, p)), gpu.at(at(&view, p)));
        assert!(apart(cpu, gpu) <= 3, "{side:?} {p:?}: {cpu:?} {gpu:?}");
    }
    gpu
}

/// PV-V2D-4.1: the board looks the same with its layers on the GPU, plain, with a highlighted net and from
/// below, on a desktop and with the shaders of a browser.
#[test]
fn layers_on_the_gpu_look_as_those_that_egui_draws() {
    for api in [Api::Desktop, Api::Embedded] {
        let Some(mut screen) = Screen::new(api) else {
            return;
        };
        let mut camera = Camera2d::default();
        camera.fit(WINDOW, &drawing(Side::Top).frame);
        let seen = |picture: &Picture, p| picture.at(camera.to_screen(WINDOW, p));
        let plain = agree(&mut screen, Side::Top, &Highlight::default());
        assert!(apart(seen(&plain, COPPER), seen(&plain, HOLE)) > 40);
        assert!(apart(seen(&plain, PLANE), seen(&plain, CUT)) > 40);
        let net = Highlight {
            nets: BTreeSet::from([POUR]),
            ..Highlight::default()
        };
        let lit = agree(&mut screen, Side::Top, &net);
        assert!(apart(seen(&plain, COPPER), seen(&lit, COPPER)) < 12);
        assert!(apart(seen(&plain, PLANE), seen(&lit, PLANE)) > 20, "faded");
        agree(&mut screen, Side::Bottom, &Highlight::default());
    }
}

/// PV-V2D-4.6: in a program that draws its user interface into a framebuffer of its own, the layers and
/// what comes after them are in that framebuffer too.
#[test]
fn layers_go_where_the_host_draws_the_rest() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let drawing = drawing(Side::Top);
    let (window, _) = picture(&mut screen, &drawing, true, &Highlight::default());
    screen.own_framebuffer();
    let (own, _) = picture(&mut screen, &drawing, true, &Highlight::default());
    assert_eq!(own.differs(&window, 2), 0);
}
