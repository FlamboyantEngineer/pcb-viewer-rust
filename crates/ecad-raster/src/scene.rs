//! A board and its 3D models seen by a parallel camera, drawn without a GPU (feature
//! `scene3d`).

use ecad_model::Board;
use pcb_scene3d::loaders::ModelLoader;
use pcb_scene3d::math::{Mat4, apply, cross, dot, mul, normalize, rotate_x, rotate_z, sub};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, Scene};

use crate::frame::{MAX_PIXELS, MAX_SIDE};
use crate::{Error, Image, Result};

/// Most triangles of a scene that is drawn.
pub const MAX_TRIANGLES: usize = 10_000_000;

/// Behind the scene: a light grey.
const BACKGROUND: [u8; 4] = [236, 238, 241, 255];

/// Share of a view that the models fill along their longer side.
const FILL: f64 = 0.88;

/// From where a scene is seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneView {
    /// Turn of the board about its vertical axis, degrees counter-clockwise from above.
    pub yaw: f64,
    /// Tilt after that about the horizontal axis of the picture, degrees: 0 looks straight down,
    /// -90 from the front and -180 straight up from below.
    pub pitch: f64,
    /// Draw the board under the models.
    pub board: bool,
}

struct Triangle {
    points: [[f64; 3]; 3],
    /// Linear light.
    color: [f32; 3],
    alpha: f32,
}

#[derive(Default)]
struct Triangles(Vec<Triangle>);

impl Triangles {
    /// Adds `mesh`, placed by `at`, with the alpha of its material times `opacity`.
    fn add(
        &mut self,
        mesh: &Mesh,
        materials: &[Material],
        at: Option<&Mat4>,
        opacity: f32,
    ) -> Result<()> {
        if self.0.len() + mesh.triangle_count() > MAX_TRIANGLES {
            return Err(Error::new(
                "scene_too_large",
                format!("The scene has more than {MAX_TRIANGLES} triangles"),
            ));
        }
        let [r, g, b, a] = materials
            .get(mesh.material)
            .map_or([0.5, 0.5, 0.5, 1.0], |m| m.color);
        let alpha = a * opacity;
        if alpha.is_nan() || alpha <= 0.0 {
            return Ok(());
        }
        let point = |i: u32| {
            let p = mesh.positions.get(i as usize)?.map(f64::from);
            let p = at.map_or(p, |m| apply(m, p));
            p.iter().all(|v| v.is_finite()).then_some(p)
        };
        self.0
            .extend(mesh.indices.as_chunks::<3>().0.iter().filter_map(|t| {
                Some(Triangle {
                    points: [point(t[0])?, point(t[1])?, point(t[2])?],
                    color: [r, g, b],
                    alpha: alpha.min(1.0),
                })
            }));
        Ok(())
    }
}

/// Draws `scene`, which `build_scene` made of `board`, once for each of `views`, side by side
/// from left to right, each `size` pixels wide and high and fitted to the models. `loader` reads
/// the models that are not generated; a model it does not give is left out, as are hidden ones.
///
/// # Errors
///
/// Fails with `no_models` when no model can be shown, with `invalid_request` without a view or
/// pixels, with `image_too_large` over [`MAX_PIXELS`] and with `scene_too_large` over
/// [`MAX_TRIANGLES`].
pub fn render_scene(
    board: &Board,
    scene: &Scene,
    loader: &mut dyn ModelLoader,
    views: &[SceneView],
    size: u32,
) -> Result<Image> {
    if views.is_empty() {
        return Err(Error::invalid("views", "is empty; name at least one"));
    }
    if size == 0 {
        return Err(Error::invalid("size", "must be at least 1 pixel"));
    }
    let width = u64::from(size) * views.len() as u64;
    if width > u64::from(MAX_SIDE) || width * u64::from(size) > MAX_PIXELS {
        return Err(Error::new(
            "image_too_large",
            format!(
                "{} views of {size}×{size} px are too large; lower the size",
                views.len()
            ),
        ));
    }
    let mut body = Triangles::default();
    if views.iter().any(|v| v.board) {
        for mesh in &scene.meshes {
            body.add(mesh, &scene.materials, None, 1.0)?;
        }
    }
    let mut models = Triangles::default();
    for node in &scene.components {
        for m in &node.models {
            let place = mul(&node.transform, &m.transform);
            if let Some(mesh) = &m.generated {
                models.add(mesh, &scene.materials, Some(&place), 1.0)?;
                continue;
            }
            let source = board
                .components
                .get(node.component)
                .and_then(|c| c.models.get(m.model));
            if let Some(loaded) = source.and_then(|s| loader.load(s)) {
                for mesh in &loaded.meshes {
                    models.add(mesh, &loaded.materials, Some(&place), m.opacity)?;
                }
            }
        }
    }
    let mut bounds = [[f64::MAX; 3], [f64::MIN; 3]];
    for p in models.0.iter().flat_map(|t| &t.points) {
        for (k, v) in p.iter().enumerate() {
            bounds[0][k] = bounds[0][k].min(*v);
            bounds[1][k] = bounds[1][k].max(*v);
        }
    }
    if models.0.is_empty() {
        return Err(Error::new("no_models", "No 3D model of the board reads"));
    }
    let drawn: Vec<Vec<[u8; 4]>> = views
        .iter()
        .map(|v| {
            let mut canvas = Canvas::new(size);
            let body = v.board.then_some(&body);
            canvas.draw(body.into_iter().chain([&models]), v, &bounds);
            canvas.pixels
        })
        .collect();
    let row = size as usize;
    let rgba = (0..row)
        .flat_map(|y| drawn.iter().flat_map(move |v| &v[y * row..(y + 1) * row]))
        .flatten()
        .copied()
        .collect();
    Ok(Image {
        width: width as u32,
        height: size,
        rgba,
    })
}

/// One view: its pixels and how near the nearest surface on each is.
struct Canvas {
    size: usize,
    pixels: Vec<[u8; 4]>,
    depth: Vec<f64>,
}

impl Canvas {
    fn new(size: u32) -> Self {
        let size = size as usize;
        Self {
            size,
            pixels: vec![BACKGROUND; size * size],
            depth: vec![f64::MIN; size * size],
        }
    }

    fn draw<'t>(
        &mut self,
        scene: impl Iterator<Item = &'t Triangles>,
        view: &SceneView,
        bounds: &[[f64; 3]; 2],
    ) {
        // The scene's height is Z; the camera looks along its own negative Z.
        let camera = mul(&rotate_x(view.pitch), &rotate_z(view.yaw));
        let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
        for i in 0..8usize {
            let corner = [0, 1, 2].map(|k| bounds[i >> k & 1][k]);
            let c = apply(&camera, corner);
            for k in 0..2 {
                low[k] = low[k].min(c[k]);
                high[k] = high[k].max(c[k]);
            }
        }
        let span = (high[0] - low[0]).max(high[1] - low[1]).max(1e-6);
        let scale = self.size as f64 * FILL / span;
        let half = self.size as f64 / 2.0;
        let center = [0, 1].map(|k| f64::midpoint(low[k], high[k]));
        let light = normalize([-0.35, 0.45, 0.82]);
        // What is seen through is drawn after what is not, the farthest first.
        let mut clear: Vec<([[f64; 3]; 3], [u8; 3], f32)> = Vec::new();
        for t in scene.flat_map(|s| &s.0) {
            let eye = t.points.map(|p| apply(&camera, p));
            let normal = cross(sub(eye[1], eye[0]), sub(eye[2], eye[0]));
            if dot(normal, normal) < 1e-18 {
                continue;
            }
            // Meshes of some files face inwards, so both sides are lit.
            let mut normal = normalize(normal);
            if normal[2] < 0.0 {
                normal = normal.map(|v| -v);
            }
            let shade = 0.38 + 0.62 * dot(normal, light).max(0.0);
            let rgb = t.color.map(|v| {
                let linear = f64::from(v) * shade + 0.012;
                (linear.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8
            });
            let at = eye.map(|p| {
                [
                    (p[0] - center[0]) * scale + half,
                    half - (p[1] - center[1]) * scale,
                    p[2],
                ]
            });
            if t.alpha < 1.0 {
                clear.push((at, rgb, t.alpha));
            } else {
                self.fill(&at, rgb, 1.0);
            }
        }
        let distance = |p: &[[f64; 3]; 3]| p[0][2] + p[1][2] + p[2][2];
        clear.sort_by(|a, b| distance(&a.0).total_cmp(&distance(&b.0)));
        for (at, rgb, alpha) in clear {
            self.fill(&at, rgb, alpha);
        }
    }

    /// Fills a triangle where nothing nearer has been drawn. A see-through one hides nothing.
    fn fill(&mut self, p: &[[f64; 3]; 3], rgb: [u8; 3], alpha: f32) {
        let area = |a: [f64; 3], b: [f64; 3], x: f64, y: f64| {
            (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
        };
        let whole = area(p[0], p[1], p[2][0], p[2][1]);
        if whole.abs() < 1e-9 {
            return;
        }
        let range = |k: usize| {
            let low = p[0][k].min(p[1][k]).min(p[2][k]).floor();
            let high = p[0][k].max(p[1][k]).max(p[2][k]).ceil();
            low.max(0.0) as usize..(high.max(0.0) as usize).min(self.size)
        };
        for y in range(1) {
            for x in range(0) {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let w = [
                    area(p[1], p[2], cx, cy) / whole,
                    area(p[2], p[0], cx, cy) / whole,
                    area(p[0], p[1], cx, cy) / whole,
                ];
                if w.iter().any(|v| *v < 0.0) {
                    continue;
                }
                let z = w[0] * p[0][2] + w[1] * p[1][2] + w[2] * p[2][2];
                let i = y * self.size + x;
                if z <= self.depth[i] {
                    continue;
                }
                let under = self.pixels[i];
                let mix = |k: usize| {
                    let (over, under) = (f32::from(rgb[k]), f32::from(under[k]));
                    (under + (over - under) * alpha).round() as u8
                };
                self.pixels[i] = [mix(0), mix(1), mix(2), 255];
                if alpha >= 1.0 {
                    self.depth[i] = z;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::board::{Component, Model3d, ModelSource};
    use ecad_model::geometry::{Contour, Point};
    use pcb_scene3d::loaders::{LoadedModel, NoModels};
    use pcb_scene3d::{SceneOptions, build_scene};

    /// Cubes: each model is one of `size` millimetres in the colour of its name, on the board
    /// at (0, 0) or raised by its own size.
    struct Cubes;

    impl ModelLoader for Cubes {
        fn load(&mut self, model: &Model3d) -> Option<LoadedModel> {
            let ModelSource::Path { path: name } = &model.source else {
                return None;
            };
            let (color, half, bottom) = match name.as_str() {
                "red" => ([1.0, 0.0, 0.0, 1.0], 2.0, 0.0),
                "blue" => ([0.0, 0.0, 1.0, 1.0], 1.0, 4.0),
                "glass" => ([0.0, 0.0, 1.0, 0.5], 2.0, 6.0),
                _ => return None,
            };
            let mut mesh = Mesh::new("cube", 0);
            let ring = vec![[-half, -half], [half, -half], [half, half], [-half, half]];
            mesh.prism(&[ring], bottom, bottom + 2.0 * half);
            Some(LoadedModel {
                meshes: vec![mesh],
                materials: vec![Material {
                    name: name.clone(),
                    color,
                    metallic: 0.0,
                    roughness: 1.0,
                }],
            })
        }
    }

    fn board(models: &[&str]) -> Board {
        Board {
            outlines: vec![Contour::rect(
                Point::from_mm(-10.0, -10.0),
                Point::from_mm(10.0, 10.0),
            )],
            components: vec![Component {
                models: models.iter().map(|name| Model3d::from_path(name)).collect(),
                ..Component::default()
            }],
            ..Board::default()
        }
    }

    const ABOVE: SceneView = SceneView {
        yaw: 0.0,
        pitch: 0.0,
        board: false,
    };

    fn draw(board: &Board, views: &[SceneView]) -> Result<Image> {
        let scene = build_scene(board, &SceneOptions::default());
        render_scene(board, &scene, &mut Cubes, views, 100)
    }

    fn is(p: [u8; 4], channel: usize) -> bool {
        (0..3).all(|k| (p[k] > 150) == (k == channel))
    }

    /// PV-RAST-7.2: a cube fills its share of the picture, and the board appears when asked.
    #[test]
    fn a_model_is_fitted_to_the_view_with_or_without_the_board() {
        let b = board(&["red"]);
        let image = draw(
            &b,
            &[
                ABOVE,
                SceneView {
                    board: true,
                    ..ABOVE
                },
            ],
        )
        .unwrap();
        assert_eq!((image.width, image.height), (200, 100));
        for (x, y) in [(50, 50), (8, 8), (91, 91), (150, 50)] {
            assert!(is(image.pixel(x, y), 0), "{x} {y}: {:?}", image.pixel(x, y));
        }
        assert_eq!(image.pixel(3, 3), BACKGROUND);
        assert_ne!(image.pixel(103, 3), BACKGROUND, "the board");
    }

    /// PV-RAST-7.2: the nearer of two models hides the other, from above and from below.
    #[test]
    fn the_nearer_model_hides_the_other() {
        let below = SceneView {
            pitch: 180.0,
            ..ABOVE
        };
        let image = draw(&board(&["red", "blue"]), &[ABOVE, below]).unwrap();
        assert!(is(image.pixel(50, 50), 2), "{:?}", image.pixel(50, 50));
        assert!(is(image.pixel(15, 50), 0));
        assert!(is(image.pixel(150, 50), 0), "{:?}", image.pixel(150, 50));
        // Red is seen through a blue pane, whichever is drawn first.
        for models in [["red", "glass"], ["glass", "red"]] {
            let p = draw(&board(&models), &[ABOVE]).unwrap().pixel(50, 50);
            assert!(p[0] > 80 && p[2] > 80 && p[1] < 60, "{p:?}");
        }
    }

    /// PV-RAST-7.2: hidden models are not drawn, and no model at all is an error, not an empty
    /// picture.
    #[test]
    fn a_scene_without_a_model_to_show_is_an_error() {
        let code = |r: Result<Image>| r.unwrap_err().code;
        assert_eq!(code(draw(&board(&[]), &[ABOVE])), "no_models");
        assert_eq!(code(draw(&board(&["gone"]), &[ABOVE])), "no_models");
        let mut hidden = board(&["red"]);
        hidden.components[0].models[0].opacity = 0.0;
        assert_eq!(code(draw(&hidden, &[ABOVE])), "no_models");
        let b = board(&["red"]);
        let scene = build_scene(&b, &SceneOptions::default());
        assert_eq!(
            code(render_scene(&b, &scene, &mut NoModels, &[ABOVE], 100)),
            "no_models"
        );
        let sized =
            |views: &[SceneView], size| code(render_scene(&b, &scene, &mut Cubes, views, size));
        assert_eq!(sized(&[], 100), "invalid_request");
        assert_eq!(sized(&[ABOVE], 0), "invalid_request");
        assert_eq!(sized(&[ABOVE, ABOVE], 4096), "image_too_large");
    }
}
