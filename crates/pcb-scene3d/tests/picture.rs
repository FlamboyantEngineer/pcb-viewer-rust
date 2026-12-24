//! Pictures of models drawn without a graphics card (PV-SCN-6).
#![allow(missing_docs, reason = "a test file has no public items to document")]

use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat, ModelSource};
use ecad_model::geometry::{Color, Contour, Point, mm};
use pcb_scene3d::loaders::{EmbeddedModels, LoadedModel, ModelError, ModelLoader};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::picture::{MAX_SIZE, MAX_TRIANGLES, Picture, PictureError, View, render};

const RED: Color = Color::rgb(220, 20, 20);
const BLUE: Color = Color::rgb(20, 20, 220);
const BACKGROUND: [u8; 3] = [236, 238, 241];

/// A box on the board, `half` its width, between two heights.
fn body(color: Color, half: f64, from: f64, to: f64) -> Model3d {
    let corner = Point::from_mm(half, half);
    Model3d {
        source: ModelSource::Extruded {
            outline: Contour::rect(Point::from_mm(-half, -half), corner),
            standoff: mm(from),
            height: mm(to - from),
            color: Some(color),
        },
        format: ModelFormat::Extruded,
        ..Model3d::from_path("")
    }
}

fn board(models: Vec<Model3d>) -> Board {
    let corner = Point::from_mm(10.0, 10.0);
    Board {
        thickness: mm(1.6),
        outlines: vec![Contour::rect(Point::from_mm(-10.0, -10.0), corner)],
        components: vec![Component {
            models,
            ..Component::default()
        }],
        ..Board::default()
    }
}

const TOP: View = View {
    turn: 0.0,
    tilt: 0.0,
    board: false,
};
const BOTTOM: View = View { tilt: 180.0, ..TOP };

fn at(p: &Picture, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * p.width + x) * 4) as usize;
    [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2]]
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 100 && g < 80 && b < 80
}

fn is_blue([r, g, b]: [u8; 3]) -> bool {
    b > 100 && r < 80 && g < 80
}

/// PV-SCN-6.1
#[test]
fn a_model_fills_the_picture_and_the_board_is_drawn_around_it() {
    let b = board(vec![body(RED, 1.0, 0.0, 1.0)]);
    let views = [TOP, View { board: true, ..TOP }];
    let picture = render(&b, &mut EmbeddedModels, &views, 100).unwrap();
    assert_eq!((picture.width, picture.height), (200, 100));
    assert_eq!(picture.rgba.len(), 200 * 100 * 4);
    for x in [8, 50, 92, 150] {
        assert!(
            is_red(at(&picture, x, 50)),
            "{x}: {:?}",
            at(&picture, x, 50)
        );
    }
    assert_eq!(at(&picture, 2, 2), BACKGROUND);
    assert_ne!(at(&picture, 102, 2), BACKGROUND, "the board");
}

/// PV-SCN-6.2
#[test]
fn the_nearer_body_hides_the_farther_one_from_each_side() {
    let b = board(vec![body(BLUE, 1.0, 2.0, 3.0), body(RED, 1.0, 0.0, 1.0)]);
    let picture = render(&b, &mut EmbeddedModels, &[TOP, BOTTOM], 60).unwrap();
    assert!(is_blue(at(&picture, 30, 30)), "from above");
    assert!(is_red(at(&picture, 90, 30)), "from below");
    let front = View { tilt: -90.0, ..TOP };
    let picture = render(&b, &mut EmbeddedModels, &[front], 60).unwrap();
    assert!(is_blue(at(&picture, 30, 8)) && is_red(at(&picture, 30, 52)));
}

/// PV-SCN-6.2
#[test]
fn a_clear_body_lets_the_one_behind_it_through_and_an_invisible_one_is_not_drawn() {
    let glass = |opacity| Model3d {
        opacity,
        ..body(BLUE, 1.0, 2.0, 3.0)
    };
    let red = body(RED, 1.0, 0.0, 1.0);
    let middle = |models| {
        let picture = render(&board(models), &mut EmbeddedModels, &[TOP], 40).unwrap();
        at(&picture, 20, 20)
    };
    let mixed = middle(vec![glass(0.5), red.clone()]);
    assert!(mixed[0] > 80 && mixed[2] > 80, "{mixed:?}");
    assert_eq!(
        middle(vec![glass(0.0), red.clone()]),
        middle(vec![red.clone()])
    );
    let hidden = Model3d {
        visible: false,
        ..body(BLUE, 1.0, 2.0, 3.0)
    };
    assert_eq!(middle(vec![hidden, red.clone()]), middle(vec![red]));
}

/// PV-SCN-6.3
#[test]
fn a_file_is_loaded_once_and_a_refused_one_says_why() {
    struct Counting(usize);
    impl ModelLoader for Counting {
        fn load(&mut self, model: &Model3d) -> Option<LoadedModel> {
            self.0 += 1;
            EmbeddedModels.load(model)
        }
    }
    let stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex -1 -1 0\nvertex 1 -1 0\n\
        vertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
    let file = |data: &[u8]| Model3d {
        source: ModelSource::Embedded {
            name: "m.stl".into(),
            data: data.into(),
        },
        ..Model3d::from_path("m.stl")
    };
    let mut loader = Counting(0);
    let two = board(vec![file(stl), file(stl)]);
    let picture = render(&two, &mut loader, &[TOP], 40).unwrap();
    assert_eq!(loader.0, 1);
    assert_ne!(at(&picture, 20, 24), BACKGROUND);

    let refused = |b: &Board| render(b, &mut EmbeddedModels, &[TOP], 40).unwrap_err();
    let damaged = refused(&board(vec![file(b"solid nothing")]));
    assert_eq!(damaged, PictureError::NoModel(Some(ModelError::Damaged)));
    let elsewhere = refused(&board(vec![Model3d::from_path("/etc/part.stl")]));
    assert_eq!(elsewhere, PictureError::NoModel(Some(ModelError::NotFound)));
    assert_eq!(refused(&board(Vec::new())), PictureError::NoModel(None));
}

/// A loader whose models are one triangle each, with a corner at `far`, repeated `times`.
struct Triangles {
    far: f32,
    times: usize,
}

impl ModelLoader for Triangles {
    fn load(&mut self, _: &Model3d) -> Option<LoadedModel> {
        let mut mesh = Mesh::new("model", 0);
        for p in [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [0.0, self.far, 1.0]] {
            mesh.positions.push(p);
            mesh.normals.push([0.0, 0.0, 1.0]);
        }
        mesh.indices = [0, 1, 2].repeat(self.times);
        Some(LoadedModel {
            meshes: vec![mesh],
            materials: Vec::new(),
        })
    }
}

/// PV-SCN-6.2: a damaged corner costs its triangle and not the rest of the picture.
#[test]
fn a_triangle_without_a_place_is_left_out() {
    let picture = |far, models: &[Model3d]| {
        let b = board(models.to_vec());
        render(&b, &mut Triangles { far, times: 1 }, &[TOP], 40)
    };
    let file = Model3d::from_path("part.stl");
    assert!(picture(1.0, std::slice::from_ref(&file)).is_ok());
    for far in [f32::NAN, f32::INFINITY] {
        let alone = picture(far, std::slice::from_ref(&file));
        assert_eq!(alone, Err(PictureError::NoModel(None)));
        let beside = [body(RED, 1.0, 0.0, 1.0), file.clone()];
        assert_eq!(picture(far, &beside), picture(far, &beside[..1]), "{far}");
    }
}

/// PV-SCN-6.4
#[test]
fn models_with_too_many_triangles_are_refused() {
    let b = board(vec![Model3d::from_path("part.stl"); 3]);
    let mut loader = Triangles {
        far: 1.0,
        times: MAX_TRIANGLES / 2,
    };
    let refused = render(&b, &mut loader, &[TOP], 10);
    assert_eq!(refused, Err(PictureError::Triangles));
}

/// PV-SCN-6.4
#[test]
fn a_picture_that_would_be_too_large_is_refused() {
    let b = board(vec![body(RED, 1.0, 0.0, 1.0)]);
    for (views, size) in [
        (&[TOP][..], 0),
        (&[TOP], MAX_SIZE + 1),
        (&[], 10),
        (&[TOP; 9], 10),
    ] {
        let refused = render(&b, &mut EmbeddedModels, views, size);
        assert_eq!(refused, Err(PictureError::Size));
    }
}
