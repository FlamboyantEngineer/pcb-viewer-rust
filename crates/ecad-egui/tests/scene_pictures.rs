//! What the 3D view really paints, with OpenGL as on a desktop and as in a browser.
#![cfg(target_os = "linux")]
#![expect(unsafe_code, reason = "a context of OpenGL is made and read by hand")]

mod fixture;
#[path = "fixture/screen.rs"]
mod screen;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::field::{FieldLayer, ResultSurface, SurfaceMesh, SurfaceSamples};
use ecad_egui::material::{Assignment, MaterialMap};
use ecad_egui::scene3d::{
    HighlightedMesh, HighlightedSurface, MeshHighlight, MeshId, Scene3dData, Scene3dView,
    ViewPreset,
};
use ecad_egui::{Clip, InstanceLook, Projection};
use ecad_field::{ColorScale, FieldInfo, Grid2, Palette, Plane, Reading, Samples, Transform};
use ecad_model::Board;
use ecad_model::board::Track;
use ecad_model::geometry::{Color, Contour, Shape, mm};
use ecad_model::layer::Layer;
use pcb_scene3d::mesh::{Mesh, circle, rectangle};
use pcb_scene3d::{Material, SceneOptions, build_scene, loaders::NoModels};
use screen::{Api, SIZE, Screen};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 0.7];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 0.7];

fn block(name: &str, low: [f64; 3], high: [f64; 3], color: [f32; 4]) -> Scene3dData {
    let mut mesh = Mesh::new(name, 0);
    let ring = vec![
        [low[0], low[1]],
        [high[0], low[1]],
        [high[0], high[1]],
        [low[0], high[1]],
    ];
    mesh.prism(&[ring], low[2], high[2]);
    Scene3dData::from_meshes([(mesh, Material::from_srgb_f32(name, color, 0.0, 0.5))])
}

fn at(p: [f64; 3]) -> Transform {
    let [x, y, z] = p;
    #[rustfmt::skip]
    let m = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0];
    Transform::new(m).unwrap()
}

fn assembled(parts: &[(&Scene3dData, [f64; 3])]) -> Scene3dData {
    let parts = (1..).zip(parts).map(|(i, (part, p))| (i, *part, at(*p)));
    Scene3dData::assembled(parts).unwrap()
}

/// A board of 30 by 20 mm with a wide track on both sides. Its top is red and its bottom blue, and all of
/// it see-through.
fn two_sided() -> Scene3dData {
    let mut board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(fixture::p(0.0, 0.0), fixture::p(30.0, 20.0))],
        ..Board::default()
    };
    for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
        board.tracks.push(Track::new(
            layer,
            mm(6.0),
            Shape::Line {
                start: fixture::p(5.0, 10.0),
                end: fixture::p(25.0, 10.0),
            },
        ));
    }
    let mut data = Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels);
    for mesh in &mut data.meshes {
        mesh.color = match &*mesh.name {
            name if !name.contains("mask") => [0.5, 0.5, 0.5, 0.1],
            _ if mesh.bounds.0[2] > 0.0 => RED,
            _ => BLUE,
        };
    }
    data
}

fn view_of(data: Scene3dData) -> Scene3dView {
    Scene3dView::new(Arc::new(data))
}

/// The mean colour where a point of the scene is seen, with the camera at `preset`.
fn color_at(screen: &mut Screen, data: &Scene3dData, preset: ViewPreset, p: [f32; 3]) -> [u8; 3] {
    let mut view = view_of(data.clone());
    view.camera.preset(preset);
    let picture = screen.picture(&mut view, &BTreeSet::new());
    picture.at(view.project(p).unwrap())
}

fn is_red([r, _, b]: [u8; 3]) -> bool {
    r > b.saturating_add(50)
}

fn is_blue([r, _, b]: [u8; 3]) -> bool {
    b > r.saturating_add(50)
}

/// PV-V3D-4.12
#[test]
fn of_two_see_through_plates_the_nearer_one_is_seen_on_top() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let plate = |color| block("plate", [-10.0, -10.0, 0.0], [10.0, 10.0, 1.0], color);
    let (red, blue) = (plate(RED), plate(BLUE));
    let (upper, lower) = ([0.0, 0.0, 9.0], [0.0; 3]);
    for data in [
        assembled(&[(&red, upper), (&blue, lower)]),
        assembled(&[(&blue, lower), (&red, upper)]),
    ] {
        let top = color_at(&mut screen, &data, ViewPreset::Top, [0.0, 0.0, 10.0]);
        assert!(is_red(top), "{top:?}");
        let bottom = color_at(&mut screen, &data, ViewPreset::Bottom, [0.0; 3]);
        assert!(is_blue(bottom), "{bottom:?}");
    }
}

/// PV-V3D-4.12
#[test]
fn a_small_part_at_the_far_edge_is_seen_on_a_see_through_plate() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let plate = block("plate", [-50.0, -50.0, 0.0], [50.0, 50.0, 2.0], BLUE);
    let part = block("part", [-5.0, -5.0, 2.0], [5.0, 5.0, 4.0], RED);
    // The middle of the part is farther from the eye than that of the plate.
    let data = assembled(&[(&plate, [0.0; 3]), (&part, [0.0, 42.0, 0.0])]);
    let mut view = view_of(data);
    view.camera.preset(ViewPreset::Top);
    view.camera.yaw = -90.0;
    view.camera.pitch = 30.0;
    let picture = screen.picture(&mut view, &BTreeSet::new());
    let seen = picture.at(view.project([0.0, 42.0, 4.0]).unwrap());
    assert!(is_red(seen), "{seen:?}");
}

/// PV-V3D-4.12
#[test]
fn a_see_through_board_shows_the_side_that_the_eye_is_on() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let one = two_sided();
    let turned = Transform::new([
        1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);
    let upside_down = Scene3dData::assembled([(1, &one, turned.unwrap())]).unwrap();
    let two = assembled(&[(&one, [0.0, 0.0, 20.0]), (&one, [0.0; 3])]);
    // Beside the track, and between its middle and the edge.
    let place = |z| [0.0, 6.0, z];
    for (data, high, top_is_red) in [
        (one, 0.8, true),
        (upside_down, 0.8, false),
        (two, 20.8, true),
    ] {
        let top = color_at(&mut screen, &data, ViewPreset::Top, place(high));
        let bottom = color_at(&mut screen, &data, ViewPreset::Bottom, place(-0.8));
        let (upper, lower) = if top_is_red {
            (top, bottom)
        } else {
            (bottom, top)
        };
        assert!(is_red(upper) && is_blue(lower), "{top:?} {bottom:?}");
    }
}

/// PV-V3D-4.12
#[test]
fn a_see_through_part_between_two_boards_covers_the_lower_one_only() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let board = two_sided();
    let green = block(
        "part",
        [-9.0, -9.0, -1.0],
        [9.0, 9.0, 1.0],
        [0.0, 1.0, 0.0, 0.9],
    );
    let share = |green: [u8; 3]| i32::from(green[1]) - i32::from(green[0].max(green[2]));
    let seen = [[0.0, 0.0, 30.0], [0.0, 0.0, 10.0], [0.0, 0.0, -10.0]].map(|part| {
        // Listed first, so that the order of the list helps none of them.
        let data = assembled(&[
            (&green, part),
            (&board, [0.0, 0.0, 20.0]),
            (&board, [0.0; 3]),
        ]);
        share(color_at(
            &mut screen,
            &data,
            ViewPreset::Top,
            [0.0, 6.0, 20.8],
        ))
    });
    assert!(seen.is_sorted_by(|a, b| a > &(b + 15)), "{seen:?}");
}

/// PV-V3D-4.11
#[test]
fn a_part_is_seen_through_a_board_that_is_half_clear() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let mut board = two_sided();
    let part = block(
        "part",
        [-9.0, -9.0, -6.0],
        [9.0, 9.0, -3.0],
        [1.0, 0.0, 0.0, 1.0],
    );
    let mut red = |alpha: f32| {
        for mesh in &mut board.meshes {
            mesh.color = [0.1, 0.4, 0.1, alpha];
        }
        let data = assembled(&[(&board, [0.0; 3]), (&part, [0.0; 3])]);
        color_at(&mut screen, &data, ViewPreset::Top, [0.0, 6.0, 0.8])[0]
    };
    let (solid, half) = (red(1.0), red(0.3));
    assert!(half > solid + 40, "{half} {solid}");
}

/// PV-V3D-4.6
#[test]
fn a_mirrored_see_through_body_looks_as_one_that_is_made_so() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let clear = [0.8, 0.8, 0.8, 0.85];
    let made = block("b", [-5.0, -5.0, 0.0], [12.0, 5.0, 20.0], clear);
    let source = block("b", [-12.0, -5.0, 0.0], [5.0, 5.0, 20.0], clear);
    let mirror = Transform::new([
        -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);
    let mirrored = Scene3dData::assembled([(1, &source, mirror.unwrap())]).unwrap();
    let [made, mirrored] = [assembled(&[(&made, [0.0; 3])]), mirrored]
        .map(|data| screen.picture(&mut view_of(data), &BTreeSet::new()));
    assert_eq!(made.differs(&mirrored, 3), 0);
}

/// A view straight at the plane y = 0, which cuts the scene.
fn cut_view(data: Scene3dData, target: [f32; 3], distance: f32) -> Scene3dView {
    let mut view = view_of(data);
    let plane = Plane::across([0.0; 3], [0.0, -1.0, 0.0]).unwrap();
    view.clip = Some(Clip::new(plane));
    let mut camera = view.camera;
    camera.projection = Projection::Parallel;
    (camera.yaw, camera.pitch) = (-90.0, 0.0);
    (camera.target, camera.distance) = (target, distance);
    view.restore_camera(camera);
    view
}

/// PV-FIELD-24.4
#[test]
fn the_hatch_of_a_part_stays_while_another_one_is_moved() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let gray = [0.8, 0.8, 0.8, 1.0];
    let part = block("block", [100.0, -30.0, 0.0], [160.0, 30.0, 40.0], gray);
    let other = block("other", [-3.0; 3], [3.0; 3], gray);
    let data = assembled(&[(&part, [0.0; 3]), (&other, [-50.0, 60.0, 0.0])]);
    let mut view = cut_view(data, [130.0, 0.0, 20.0], 90.0);
    let before = screen.picture(&mut view, &BTreeSet::new());
    let pose = ecad_egui::assembly::Pose::at([-300.0, 60.0, 0.0]);
    view.set_instance_pose(2, pose).unwrap();
    let after = screen.picture(&mut view, &BTreeSet::new());
    assert_eq!(before.differs(&after, 3), 0);
}

/// PV-FIELD-24.4, PV-V3D-4.11
#[test]
fn a_cut_face_is_solid_and_its_hatch_stands_out_from_it() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let light = |[r, g, b]: [u8; 3]| (u32::from(r) + u32::from(g) + u32::from(b)) / 3;
    let mut faces = Vec::new();
    // The second half of each is see-through.
    for (gray, is_light) in [(0.85, true), (0.1, false)] {
        for alpha in [1.0, 0.4] {
            let part = block(
                "block",
                [-10.0, -10.0, 0.0],
                [10.0, 10.0, 20.0],
                [gray, gray, gray, alpha],
            );
            let mut view = cut_view(assembled(&[(&part, [0.0; 3])]), [0.0, 0.0, 10.0], 60.0);
            let picture = screen.picture(&mut view, &BTreeSet::new());
            let middle = view.project([0.0, 0.0, 10.0]).unwrap();
            let mut face: Vec<u32> = picture.around(middle, 60).into_iter().map(light).collect();
            face.sort_unstable();
            // A fifth of the face is ink.
            let ground = face[face.len() / 2];
            let ink = if is_light {
                face[face.len() / 20]
            } else {
                face[face.len() * 19 / 20]
            };
            assert!(ground.abs_diff(ink) > 60, "{gray} {alpha}: {ground} {ink}");
            assert_eq!(ink < ground, is_light, "{gray} {alpha}: {ground} {ink}");
            faces.push(picture.around(middle, 60));
        }
    }
    assert!(
        faces[0] == faces[1] && faces[2] == faces[3],
        "the face is as solid in a clear body"
    );
}

/// PV-V3D-4.12
#[test]
fn a_faded_cover_in_the_scene_of_a_board_is_seen_over_its_parts() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let board = fixture::board(2, 2);
    let mut scene = build_scene(&board, &SceneOptions::default());
    let mut cover = Mesh::new("cover", scene.materials.len());
    cover.prism(
        &[vec![
            [-15.0, -15.0],
            [15.0, -15.0],
            [15.0, 15.0],
            [-15.0, 15.0],
        ]],
        3.0,
        5.0,
    );
    scene.materials.push(Material::from_srgb_f32(
        "red",
        [1.0, 0.0, 0.0, 1.0],
        0.0,
        0.5,
    ));
    scene.meshes.push(cover);
    let data = Scene3dData::from_scene(&scene, &board, &mut NoModels);
    let part = data.meshes.iter().find(|m| m.component.is_some()).unwrap();
    let (low, high) = part.bounds;
    let middle = [0, 1].map(|k| f32::midpoint(low[k], high[k]));
    let mut view = view_of(data);
    view.camera.preset(ViewPreset::Top);
    let look = InstanceLook {
        opacity: 0.8,
        ..InstanceLook::default()
    };
    view.set_instance_look(0, look);
    let picture = screen.picture(&mut view, &BTreeSet::new());
    let seen = picture.at(view.project([middle[0], middle[1], 5.0]).unwrap());
    assert!(seen[0] > 150 && seen[1] < 60, "{seen:?}");
}

/// PV-V3D-4.12
#[test]
fn a_faded_part_covers_its_cut_face_when_that_is_behind_it() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let body = block("block", [-10.0; 3], [10.0; 3], [0.8, 0.8, 0.8, 1.0]);
    let mut board = two_sided();
    for mesh in &mut board.meshes {
        mesh.color = [0.8, 0.8, 0.8, 1.0];
    }
    for (part, distance, far) in [(body, 60.0, 60), (board, 8.0, 60)] {
        let mut view = cut_view(assembled(&[(&part, [0.0; 3])]), [0.0; 3], distance);
        let look = InstanceLook {
            opacity: 0.7,
            ..InstanceLook::default()
        };
        view.set_instance_look(1, look);
        // How much the hatch stands out, from the side that is open and from the other one.
        let [open, closed] = [-90.0, 90.0].map(|yaw| {
            view.camera.yaw = yaw;
            let picture = screen.picture(&mut view, &BTreeSet::new());
            let middle = view.project([0.0; 3]).unwrap();
            let mut face: Vec<u8> = (picture.around(middle, far).iter()).map(|p| p[1]).collect();
            face.sort_unstable();
            face[face.len() * 19 / 20] - face[face.len() / 20]
        });
        assert!(open > 40 && closed < open / 2, "{open} {closed}");
    }
}

/// PV-FIELD-24.4
#[test]
fn bodies_of_one_file_that_touch_are_hatched_their_own_way() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let gray = [0.8, 0.8, 0.8, 1.0];
    let mut meshes = Vec::new();
    for (low, high) in [(-20.0, 0.0), (0.0, 20.0)] {
        let mut mesh = Mesh::new("body", 0);
        mesh.prism(
            &[vec![[low, -10.0], [high, -10.0], [high, 10.0], [low, 10.0]]],
            0.0,
            20.0,
        );
        meshes.push((mesh, Material::from_srgb_f32("gray", gray, 0.0, 0.5)));
    }
    let mut view = cut_view(Scene3dData::from_meshes(meshes), [0.0, 0.0, 10.0], 60.0);
    let picture = screen.picture(&mut view, &BTreeSet::new());
    // Along a line of the hatch nothing changes: the way with the least difference between neighbours is
    // that of the lines.
    let way = |x: f32| {
        let at = view.project([x, 0.0, 10.0]).unwrap();
        let far = 60;
        let face = picture.around(at, far);
        let side = 2 * far + 1;
        let change = |dx: usize, up: bool| -> u32 {
            let cells = (0..side - 4).flat_map(|y| (4..side - 4).map(move |x| (x, y)));
            let step = cells.map(|(x, y)| {
                let to = if up { x + dx } else { x - dx };
                u32::from(face[y * side + x][0].abs_diff(face[(y + 3) * side + to][0]))
            });
            step.sum()
        };
        change(3, true) > change(3, false)
    };
    assert_ne!(way(-10.0), way(10.0));
}

/// PV-V3D-1.3
#[test]
fn a_browser_shows_the_same_picture_as_a_desktop() {
    let board = fixture::board(6, 4);
    let options = SceneOptions::default();
    let data = Arc::new(Scene3dData::build(&board, &options, &mut NoModels));
    let mut pictures = Vec::new();
    for api in [Api::Desktop, Api::Embedded] {
        let Some(mut screen) = Screen::new(api) else {
            return;
        };
        let mut view = Scene3dView::new(Arc::clone(&data));
        view.clip = Some(Clip::new(
            Plane::across([0.0; 3], [0.0, -1.0, 0.2]).unwrap(),
        ));
        pictures.push(screen.picture(&mut view, &BTreeSet::from([1])));
    }
    let differ = pictures[0].differs(&pictures[1], 8);
    assert!(differ < SIZE[0] * SIZE[1] / 500, "{differ}");
    let empty = pictures[0]
        .0
        .iter()
        .filter(|p| **p == pictures[0].0[0])
        .count();
    assert!(empty < SIZE[0] * SIZE[1] * 97 / 100, "something is seen");
}

/// PV-V3D-2.24: a metal part has the panels of light that metal reflects, so that its flat top differs from one
/// place to the next, and it keeps its own colour. A plastic one is the same all over.
#[test]
fn a_metal_part_reflects_and_a_plastic_one_does_not() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let gold = Color::rgb(0xe6, 0xb7, 0x54);
    let plate = |metallic| {
        let mut mesh = Mesh::new("plate", 0);
        mesh.prism(&[rectangle([-20.0, -20.0], [20.0, 20.0])], 0.0, 1.0);
        Scene3dData::from_meshes([(mesh, Material::srgb("plate", gold, metallic, 0.24))])
    };
    let mut spread = |metallic| {
        let data = plate(metallic);
        let seen = [-18.0, -9.0, 0.0, 9.0, 18.0]
            .map(|x| color_at(&mut screen, &data, ViewPreset::Iso, [x, 0.0, 1.0]));
        for [r, g, b] in seen {
            assert!(r > g && g > b, "{seen:?}");
        }
        let red = seen.map(|c| c[0]);
        red.iter().max().unwrap() - red.iter().min().unwrap()
    };
    let (metal, plastic) = (spread(0.95), spread(0.0));
    assert!(metal > plastic + 10, "{metal} and {plastic}");
}

const LIT: HighlightedMesh = HighlightedMesh {
    color: egui::Color32::from_rgb(255, 0, 0),
    presence: 1.0,
};

const GRAY: [f32; 4] = [0.6, 0.6, 0.6, 1.0];

/// A round body of 10 mm with its foot at `low`.
fn round(low: f64, high: f64, corners: usize) -> Mesh {
    let mut mesh = Mesh::new("round", 0);
    mesh.prism(&[circle([0.0; 2], 5.0, corners)], low, high);
    mesh
}

/// PV-V3D-10.2
#[test]
fn what_is_seen_through_others_is_as_strong_all_over() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let gray = || Material::from_srgb_f32("gray", GRAY, 0.0, 0.5);
    let wall = |x: f64| {
        let low = [x - 1.0, -20.0, -5.0];
        (Mesh::block("wall", low, [x + 1.0, 20.0, 25.0]), gray())
    };
    // One body in two colours, which comes as two meshes, and a pin in it.
    let pin = Mesh::block("pin", [-2.0, -2.0, 2.0], [2.0, 2.0, 11.0]);
    let bodies = [round(0.0, 6.0, 48), round(6.0, 12.0, 48), pin].map(|m| (m, gray()));
    let data = Scene3dData::from_meshes(bodies.into_iter().chain([wall(-15.0), wall(15.0)]));
    let ids: Vec<MeshId> = data.meshes[..3].iter().map(|m| m.id).collect();
    let mut view = view_of(data);
    let mut camera = view.camera;
    (camera.projection, camera.pitch) = (Projection::Parallel, 0.0);
    (camera.target, camera.distance) = ([0.0, 0.0, 6.0], 50.0);
    for yaw in [0.0_f32, 180.0] {
        camera.yaw = yaw;
        let mut picture = |through: f32, named: &[MeshId]| {
            view.restore_camera(camera);
            view.set_highlight(Some(Arc::new(MeshHighlight {
                meshes: named.iter().map(|id| (*id, LIT)).collect(),
                through,
                ..MeshHighlight::default()
            })));
            screen.picture(&mut view, &BTreeSet::new())
        };
        let (bare, seen) = (picture(0.0, &[]), picture(0.25, &ids));
        // How much of the wall is left, in hundredths: red has no green but its gloss.
        let across = [-4.0_f32, -2.5, -1.0, 1.0, 2.5, 4.0];
        for (aside, z) in across.iter().flat_map(|y| [(*y, 3.0), (*y, 9.0)]) {
            let at = view.project([0.0, aside, z]).unwrap();
            let left = u32::from(seen.at(at)[1]) * 100 / u32::from(bare.at(at)[1]);
            assert!((72..=80).contains(&left), "{left} at {yaw}, {aside}, {z}");
        }
    }
}

/// PV-V3D-10.2: a body of which each face is lit by itself is seen as one that is lit whole.
#[test]
fn many_lit_faces_are_seen_through_others_as_their_body_is() {
    for api in [Api::Desktop, Api::Embedded] {
        let Some(mut screen) = Screen::new(api) else {
            return;
        };
        let gray = || Material::from_srgb_f32("gray", GRAY, 0.0, 0.5);
        let wall = Mesh::block("wall", [-16.0, -20.0, -5.0], [-14.0, 20.0, 25.0]);
        let data = Scene3dData::from_meshes([(round(0.0, 12.0, 300), gray()), (wall, gray())]);
        let mesh = data.meshes[0].id;
        let triangles: Vec<[u32; 3]> = data.meshes[0].indices.as_chunks().0.to_vec();
        let mut view = view_of(data);
        let mut camera = view.camera;
        (camera.projection, camera.pitch) = (Projection::Parallel, 0.3);
        (camera.target, camera.distance) = ([0.0, 0.0, 6.0], 50.0);
        for yaw in [0.0_f32, 180.0] {
            camera.yaw = yaw;
            let mut picture = |surfaces| {
                view.restore_camera(camera);
                view.set_highlight(Some(Arc::new(MeshHighlight {
                    surfaces,
                    through: 0.25,
                    ..MeshHighlight::default()
                })));
                screen.picture(&mut view, &BTreeSet::new())
            };
            let lit = |triangles| HighlightedSurface {
                mesh,
                triangles,
                look: LIT,
            };
            let faces = triangles.iter().map(|t| lit(Some(t.as_slice().into())));
            let (apart, whole) = (picture(faces.collect()), picture(vec![lit(None)]));
            // The faces lie on the body where it is seen, and there alone the two may differ.
            let behind = whole.differs(&apart, 4);
            assert!(behind < 200, "{behind} at {yaw}");
        }
    }
}

fn red_pixels(screen: &mut Screen, view: &mut Scene3dView) -> usize {
    let picture = screen.picture(view, &BTreeSet::new());
    let red = picture.0.iter().filter(|[r, g, _]| *r > 90 && *g < 40);
    red.count()
}

/// PV-V3D-4.18, PV-V3D-10.2: the layers of a board lie micrometres apart. None of them may show its tint through
/// the one above it, which would do so in patches that change with the camera.
#[test]
fn a_tint_on_a_board_is_as_strong_far_away_as_near() {
    for api in [Api::Desktop, Api::Embedded] {
        let Some(mut screen) = Screen::new(api) else {
            return;
        };
        let board = Board {
            thickness: mm(1.6),
            copper_layer_count: 2,
            outlines: vec![Contour::rect(
                fixture::p(0.0, 0.0),
                fixture::p(200.0, 150.0),
            )],
            ..Board::default()
        };
        let data = Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels);
        let all: Vec<_> = (data.meshes.iter())
            .map(|m| (m.id, Arc::clone(&m.indices)))
            .collect();
        let mut view = view_of(data);
        let mut camera = view.camera;
        (camera.yaw, camera.pitch) = (-90.0, 35.0);
        let look = HighlightedMesh {
            color: egui::Color32::RED,
            presence: 0.5,
        };
        // Whole meshes, and the same triangles as faces.
        for as_faces in [false, true] {
            for distance in [150.0_f32, 250.0, 400.0, 800.0] {
                camera.distance = distance;
                let mut picture = |tinted: &[(MeshId, Arc<[u32]>)]| {
                    view.restore_camera(camera);
                    let surfaces = tinted.iter().map(|(mesh, triangles)| HighlightedSurface {
                        mesh: *mesh,
                        triangles: as_faces.then(|| Arc::clone(triangles)),
                        look,
                    });
                    view.set_highlight(Some(Arc::new(MeshHighlight {
                        surfaces: surfaces.collect(),
                        ..MeshHighlight::default()
                    })));
                    let picture = screen.picture(&mut view, &BTreeSet::new());
                    (picture, view.project(camera.target).unwrap())
                };
                let (bare, at) = picture(&[]);
                let (lit, _) = picture(&all);
                let near = |p: &screen::Picture| p.around(at, 40);
                // Half of what the mask has of green is left where one tint lies on it, and a quarter under two.
                let uneven = near(&bare).into_iter().zip(near(&lit)).filter(|(b, l)| {
                    let left = f32::from(l[1]) / f32::from(b[1]).max(1.0);
                    !(0.45..0.75).contains(&left)
                });
                let uneven = uneven.count();
                assert_eq!(uneven, 0, "{api:?}, {distance} mm, faces: {as_faces}");
            }
        }
    }
}

/// PV-V3D-10.3: a light lies over the values of a field, those of the mesh itself and those on a surface of the field.
#[test]
fn a_light_lies_over_field_values() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let data = block("block", [-5.0; 3], [5.0; 3], GRAY);
    let mesh = &data.meshes[0];
    let id = mesh.id;
    let (corners, triangles) = (mesh.positions().collect::<Vec<_>>(), &mesh.indices);
    let values = || Samples::new(vec![0.5; corners.len()]);
    let layer = || {
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        FieldLayer::new(&data, FieldInfo::default(), scale)
    };
    let (mut on_mesh, mut on_own) = (layer(), layer());
    on_mesh.on_vertices(&data, id, values()).unwrap();
    let surface = ResultSurface {
        name: "result",
        positions: &corners,
        indices: triangles,
        transform: Transform::IDENTITY,
        on: Some(id),
    };
    let samples = SurfaceSamples::Vertices(values());
    on_own.on_surface(&data, &surface, samples).unwrap();
    for field in [on_mesh, on_own] {
        let mut view = view_of(data.clone());
        view.camera.preset(ViewPreset::Top);
        view.set_fields(vec![Arc::new(field)]);
        for triangles in [None, Some(Arc::clone(triangles))] {
            let mut middle = |presence| {
                view.set_highlight(Some(Arc::new(MeshHighlight {
                    surfaces: vec![HighlightedSurface {
                        mesh: id,
                        triangles: triangles.clone(),
                        look: HighlightedMesh { presence, ..LIT },
                    }],
                    ..MeshHighlight::default()
                })));
                let picture = screen.picture(&mut view, &BTreeSet::new());
                picture.at(view.project([0.0, 0.0, 5.0]).unwrap())
            };
            let (bare, lit) = (middle(0.0), middle(0.5));
            let left = f32::from(lit[1]) / f32::from(bare[1]);
            assert!((0.45..0.65).contains(&left), "{bare:?} {lit:?}");
        }
    }
}

/// PV-V3D-2.13
#[test]
fn a_lit_face_goes_with_its_geometry_and_no_other_face_lights_up() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let body = |corners| {
        let mesh = round(0.0, 5.0, corners);
        Scene3dData::from_meshes([(mesh, Material::from_srgb_f32("gray", GRAY, 0.0, 0.5))])
    };
    let face = |data: &Scene3dData| {
        let mesh = &data.meshes[0];
        let triangles = mesh.indices.as_chunks::<3>().0.iter();
        let top = triangles.filter(|t| t.iter().all(|i| mesh.vertices[*i as usize * 6 + 2] > 4.9));
        let triangles: Vec<u32> = top.flatten().copied().collect();
        Arc::new(MeshHighlight {
            surfaces: vec![HighlightedSurface {
                mesh: mesh.id,
                triangles: Some(triangles.into()),
                look: LIT,
            }],
            ..MeshHighlight::default()
        })
    };
    let (coarse, fine, small) = (body(24), body(64), body(3));
    let (lit_coarse, lit_fine) = (face(&coarse), face(&fine));
    let mut view = view_of(coarse);
    view.set_highlight(Some(lit_coarse));
    let first = red_pixels(&mut screen, &mut view);
    assert!(first > 1000, "{first}");
    for other in [&fine, &small] {
        view.set_data(Arc::new(other.clone()));
        assert_eq!(red_pixels(&mut screen, &mut view), 0);
    }
    // The same geometry again, in buffers of its own.
    view.set_data(Arc::new(body(24)));
    assert_eq!(red_pixels(&mut screen, &mut view), first);
    view.set_data(Arc::new(fine));
    view.set_highlight(Some(lit_fine));
    assert!(red_pixels(&mut screen, &mut view) > first * 9 / 10);
}

/// PV-V3D-4.5, PV-MAT-3.6
#[test]
fn a_face_lights_up_while_materials_are_shown_and_wireframe_waits() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let data = block("block", [-5.0; 3], [5.0; 3], GRAY);
    let copper = ecad_egui::material::Material::new("cu", "Copper");
    let map = MaterialMap {
        assignments: (data.regions().iter())
            .map(|r| Assignment::new(r, &copper))
            .collect(),
        materials: vec![copper],
        ..MaterialMap::default()
    };
    let lit = HighlightedSurface {
        mesh: data.meshes[0].id,
        triangles: Some(Arc::clone(&data.meshes[0].indices)),
        look: LIT,
    };
    let mut view = view_of(data);
    view.set_materials(Some(Arc::new(map)));
    view.material_view.active = true;
    view.set_highlight(Some(Arc::new(MeshHighlight {
        surfaces: vec![lit],
        ..MeshHighlight::default()
    })));
    let faces = red_pixels(&mut screen, &mut view);
    view.wireframe = true;
    assert!(faces > 1000, "{faces}");
    assert_eq!(red_pixels(&mut screen, &mut view), faces);
}

/// PV-ASM-1.4, PV-FIELD-4.4: values that are red on one half of a plate and blue on the other.
#[test]
fn values_are_painted_where_their_board_has_moved() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    let plate = block("plate", [-8.0, -8.0, 0.0], [8.0, 8.0, 1.0], GRAY);
    let data = assembled(&[(&plate, [0.0; 3])]);
    let level = Plane::across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&level, [-8.0; 2], [8.0; 2], [17, 17], |p| {
        Reading::Value(if p[0] < 0.0 { 1.0 } else { 0.0 })
    });
    let scale = ColorScale::linear(0.0, 1.0).unwrap();
    let scale = scale.with_palette(Palette::Custom(&[[0, 0, 255], [255, 0, 0]]));
    let mut layer = FieldLayer::new(&data, FieldInfo::default(), scale);
    let plate = data.meshes[0].id;
    let mut divided = layer.clone();
    (layer.on_grid(&data, plate, &Arc::new(grid.unwrap()), 0.1)).unwrap();
    let surface = SurfaceMesh::divided(&data, plate, 1.0).unwrap();
    let values = surface.points().map(|p| if p[0] < 0.0 { 1.0 } else { 0.0 });
    let values = SurfaceSamples::Vertices(Samples::new(values.collect::<Vec<f32>>()));
    divided.on(&data, &surface, values).unwrap();
    for layer in [layer, divided] {
        stays_on_its_plate(&mut screen, view_of(data.clone()), layer);
    }
}

fn stays_on_its_plate(screen: &mut Screen, mut view: Scene3dView, layer: FieldLayer) {
    view.set_fields(vec![Arc::new(layer)]);
    view.camera.preset(ViewPreset::Top);
    view.camera.projection = Projection::Parallel;
    let mut uploads = None;
    for (x, turn) in [(0.0, 0.0), (6.0, 0.0), (-4.0, 180.0), (0.0, 0.0)] {
        let pose = ecad_egui::assembly::Pose {
            position: [x, 0.0, 0.0],
            rotation: [0.0, 0.0, turn],
        };
        view.set_instance_pose(1, pose).unwrap();
        let picture = screen.picture(&mut view, &BTreeSet::new());
        for (own, value) in [(-4.0, 1.0), (4.0, 0.0)] {
            let there = pose.transform().unwrap().point([own, 2.0, 1.0]);
            let on_screen = view.project(there.map(|v| v as f32)).unwrap();
            let seen = picture.at(on_screen);
            assert_eq!((is_red(seen), is_blue(seen)), (value > 0.5, value < 0.5));
            let probe = view.probe_at(on_screen).unwrap();
            assert_eq!(probe.reading, Reading::Value(value), "{own} in {pose:?}");
        }
        let now = view.uploads();
        assert_eq!(*uploads.get_or_insert(now), now, "a move uploads nothing");
    }
}

/// Pictures of what `show` draws, as often as it takes to have one that was kept. The first was drawn.
fn again(screen: &mut Screen, show: &mut dyn FnMut(&mut egui::Ui)) -> [screen::Picture; 4] {
    std::array::from_fn(|_| screen.picture_of(show))
}

/// How many pixels differ from the one in the corner.
fn drawn(picture: &screen::Picture) -> usize {
    let empty = screen::Picture(vec![picture.0[0]; picture.0.len()]);
    picture.differs(&empty, 8)
}

/// PV-V3D-1.8, PV-V3D-1.9
#[test]
fn a_large_scene_that_did_not_change_looks_as_it_was_drawn() {
    for api in [Api::Desktop, Api::Embedded] {
        let Some(mut screen) = Screen::new(api) else {
            return;
        };
        // A bed of 1600 pins, in one mesh.
        let mut pins = Mesh::new("pins", 0);
        for i in 0..1600 {
            let (x, y) = (f64::from(i % 40), f64::from(i / 40));
            let corner = |k: i32| {
                let (sin, cos) = (f64::from(k) / 40.0 * std::f64::consts::TAU).sin_cos();
                [x + 0.4 * cos, y + 0.4 * sin]
            };
            pins.prism(
                &[(0..40).map(corner).collect()],
                0.0,
                1.0 + f64::from(i % 7),
            );
        }
        assert!(pins.indices.len() > 200_000);
        let metal = Material::from_srgb_f32("metal", [0.8, 0.6, 0.2, 1.0], 0.0, 0.5);
        let data = Arc::new(Scene3dData::from_meshes([(pins, metal)]));
        let mut view = Scene3dView::new(Arc::clone(&data));
        let first = again(&mut screen, &mut |ui| {
            view.show(ui, &BTreeSet::new());
        });
        assert!(drawn(&first[0]) > 50_000, "{}", drawn(&first[0]));
        for picture in &first[1..] {
            assert_eq!(picture.differs(&first[0], 2), 0);
        }
        // Another place of the camera, close enough for most of the mesh to be out of view.
        view.camera.yaw += 40.0;
        view.camera.distance *= 0.3;
        let near = again(&mut screen, &mut |ui| {
            view.show(ui, &BTreeSet::new());
        });
        assert!(near[0].differs(&first[0], 8) > 50_000);
        for picture in &near[1..] {
            assert_eq!(picture.differs(&near[0], 2), 0);
        }
    }
}

/// PV-V2D-4.10, PV-V2D-4.11
#[test]
fn layers_on_the_gpu_look_the_same_when_they_are_kept_and_as_on_the_cpu() {
    for api in [Api::Desktop, Api::Embedded] {
        let Some(mut screen) = Screen::new(api) else {
            return;
        };
        let fill = |rings, color| {
            let kind = ecad_draw::LayerKind::Copper;
            let mut layer = ecad_draw::DrawLayer::new("c", "c", kind, color, true);
            layer
                .items
                .push(ecad_draw::Item::new(ecad_draw::Prim::Fill { rings }));
            layer
        };
        let ring = |x: f32, y: f32, radius: f32, n: usize| -> Vec<[f32; 2]> {
            let turn = |i: usize| i as f32 / n as f32 * std::f32::consts::TAU;
            let at = |i| [x + radius * turn(i).cos(), y + radius * turn(i).sin()];
            (0..n).map(at).collect()
        };
        // A pour with holes, and two smaller ones over it.
        let mut pour = vec![ring(50.0, 50.0, 48.0, 400)];
        for i in 0..25 {
            let (x, y) = ((i % 5) as f32, (i / 5) as f32);
            pour.push(ring(26.0 + 12.0 * x, 26.0 + 12.0 * y, 4.0, 48));
        }
        let layers = vec![
            fill(pour, ecad_draw::Rgba([200, 60, 50, 200])),
            fill(
                vec![ring(30.0, 30.0, 20.0, 300)],
                ecad_draw::Rgba([50, 90, 200, 128]),
            ),
            fill(
                vec![ring(70.0, 60.0, 15.0, 20)],
                ecad_draw::Rgba([60, 200, 90, 128]),
            ),
        ];
        let mut drawing = ecad_draw::Drawing::new(layers, ecad_draw::Rgba([20, 20, 30, 255]));
        drawing.frame = ecad_draw::Bounds::of([[0.0; 2], [100.0; 2]]);
        for (i, layer) in drawing.layers.iter_mut().enumerate() {
            layer.key = format!("layer{i}");
        }
        let drawing = Arc::new(drawing);
        let mut of = |is_gpu: bool, zoom: f32| {
            let mut view = ecad_egui::DrawingView::new(Arc::clone(&drawing));
            view.set_gpu(is_gpu);
            let mut show = |view: &mut ecad_egui::DrawingView| {
                again(&mut screen, &mut |ui| {
                    view.show(ui, &ecad_egui::Highlight::default(), &[]);
                })
            };
            if is_gpu {
                view.restore_camera(ecad_egui::Camera2d {
                    center: [1e6; 2],
                    ..ecad_egui::Camera2d::default()
                });
                show(&mut view);
                assert!(view.gpu(), "an empty viewport is not a driver failure");
                view.fit();
            }
            show(&mut view);
            view.camera.scale *= zoom;
            view.camera.center[0] += 10.0 * (zoom - 1.0);
            show(&mut view)
        };
        for zoom in [1.0, 4.0] {
            let (gpu, cpu) = (of(true, zoom), of(false, zoom));
            assert!(drawn(&gpu[0]) > 50_000, "{}", drawn(&gpu[0]));
            for picture in &gpu[1..] {
                assert_eq!(picture.differs(&gpu[0], 2), 0);
            }
            // Only the smoothing of edges is another.
            let other = gpu[3].differs(&cpu[3], 40);
            assert!(other < 6000, "{other} pixels");
        }
    }
}
