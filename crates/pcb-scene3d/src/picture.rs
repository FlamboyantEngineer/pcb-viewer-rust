//! Pictures of a board with its models, drawn on the processor: for a program without a window
//! or a graphics card.
//!
//! The picture is of the models: they fill it, and the board is drawn around them as far as it
//! fits. For a picture of the board itself use `ecad-raster`.

use ecad_model::Board;

use crate::loaders::{LoadedModel, ModelError, ModelKey, ModelLoader};
use crate::math::{Mat4, apply, cross, dot, mul, normalize, rotate_x, rotate_z, sub};
use crate::mesh::Mesh;
use crate::refine::Pieces;
use crate::{Material, SceneOptions, build_scene};

/// Most pixels along one side of a view.
pub const MAX_SIZE: u32 = 4096;
/// Most views in one picture.
pub const MAX_VIEWS: usize = 8;
/// Most triangles of the models and the board together.
pub const MAX_TRIANGLES: usize = 10_000_000;

/// The part of a view that the models fill along their longer side.
const FILL: f64 = 0.88;
const BACKGROUND: [u8; 3] = [236, 238, 241];

/// A direction to look from, without perspective.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Degrees the board is turned about Z, counter-clockwise seen from the top.
    pub turn: f64,
    /// Degrees the board is then tilted back about the horizontal: 0 looks straight at the top,
    /// −90 at the front edge and ±180 at the bottom.
    pub tilt: f64,
    /// Draw the board too. Without it the undersides of the parts can be seen.
    pub board: bool,
}

/// A picture with 8 bits per channel, rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Pixels across, all views together.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Red, green, blue and an opaque alpha for each pixel.
    pub rgba: Vec<u8>,
}

/// Why there is no picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PictureError {
    /// No model of the board could be drawn. Gives the first reason a model was refused for, if
    /// the board has a visible model.
    NoModel(Option<ModelError>),
    /// No view, more than [`MAX_VIEWS`], or a size of 0 or above [`MAX_SIZE`].
    Size,
    /// More than [`MAX_TRIANGLES`].
    Triangles,
}

impl std::fmt::Display for PictureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoModel(None) => f.write_str("the board has no 3D model to draw"),
            Self::NoModel(Some(why)) => write!(f, "no 3D model can be drawn: {why}"),
            Self::Size => write!(
                f,
                "a picture has 1 to {MAX_VIEWS} views of 1 to {MAX_SIZE} pixels"
            ),
            Self::Triangles => write!(f, "the models have more than {MAX_TRIANGLES} triangles"),
        }
    }
}

impl std::error::Error for PictureError {}

/// A triangle in the scene with its linear colour and opacity.
struct Triangle {
    corners: [[f64; 3]; 3],
    color: [f32; 4],
    is_metal: bool,
    /// The number of what it belongs to, for [`draw_pieces`].
    id: u32,
}

fn collect(
    out: &mut Vec<Triangle>,
    mesh: &Mesh,
    materials: &[Material],
    place: Option<&Mat4>,
    opacity: f32,
) -> Result<(), PictureError> {
    let material = materials.get(mesh.material);
    let mut color = material.map_or([0.5, 0.5, 0.5, 1.0], |m| m.color);
    let is_metal = material.is_some_and(|m| m.metallic > 0.5);
    color[3] *= opacity;
    // A fully transparent model is not seen.
    if color[3].is_nan() || color[3] <= 0.0 {
        return Ok(());
    }
    if out.len() + mesh.triangle_count() > MAX_TRIANGLES {
        return Err(PictureError::Triangles);
    }
    for face in mesh.indices.as_chunks::<3>().0 {
        let corner = |i: u32| {
            let p = mesh.positions.get(i as usize)?.map(f64::from);
            let p = place.map_or(p, |m| apply(m, p));
            p.iter().all(|v| v.is_finite()).then_some(p)
        };
        if let [Some(a), Some(b), Some(c)] = face.map(corner) {
            let corners = [a, b, c];
            out.push(Triangle {
                corners,
                color,
                is_metal,
                id: 0,
            });
        }
    }
    Ok(())
}

/// Draws the models of `board`, loaded once each, in every view beside each other from left to
/// right. Each view is `size` pixels wide and high and has the same scale rule: the models fill
/// it. Hidden models and parts that are not fitted are left out, as in [`build_scene`].
///
/// To keep a board from naming files on this computer use [`crate::loaders::EmbeddedModels`].
///
/// # Errors
///
/// When there is no model to draw, or the picture or the models would be too large.
pub fn render(
    board: &Board,
    loader: &mut dyn ModelLoader,
    views: &[View],
    size: u32,
) -> Result<Picture, PictureError> {
    if !(1..=MAX_SIZE).contains(&size) || !(1..=MAX_VIEWS).contains(&views.len()) {
        return Err(PictureError::Size);
    }
    let options = SceneOptions {
        placeholders: false,
        ..SceneOptions::default()
    };
    let scene = build_scene(board, &options);
    let mut models = Vec::new();
    let mut refused = None;
    let mut loaded: std::collections::HashMap<ModelKey<'_>, Result<LoadedModel, ModelError>> =
        std::collections::HashMap::new();
    for node in &scene.components {
        for m in &node.models {
            let place = mul(&node.transform, &m.transform);
            if let Some(body) = &m.generated {
                collect(&mut models, body, &scene.materials, Some(&place), 1.0)?;
                continue;
            }
            let part = board.components.get(node.component);
            let Some(model) = part.and_then(|c| c.models_of(scene.model_set).get(m.model)) else {
                continue;
            };
            let Some(key) = ModelKey::new(model) else {
                continue;
            };
            match loaded.entry(key).or_insert_with(|| loader.try_load(model)) {
                Ok(file) => {
                    for mesh in &file.meshes {
                        collect(&mut models, mesh, &file.materials, Some(&place), m.opacity)?;
                    }
                }
                Err(why) => refused = refused.or(Some(*why)),
            }
        }
    }
    if models.is_empty() {
        return Err(PictureError::NoModel(refused));
    }
    let mut around = Vec::new();
    if views.iter().any(|v| v.board) {
        for mesh in &scene.meshes {
            collect(&mut around, mesh, &scene.materials, None, 1.0)?;
        }
    }
    let width = size * views.len() as u32;
    let mut canvas = Canvas {
        left: 0,
        size: size as usize,
        width: width as usize,
        colors: vec![linear(BACKGROUND); (width * size) as usize],
        depth: vec![f64::MIN; (width * size) as usize],
        ids: Vec::new(),
    };
    for (i, view) in views.iter().enumerate() {
        canvas.left = i * canvas.size;
        let around: &[Triangle] = if view.board { &around } else { &[] };
        canvas.draw(view, &models, around, None);
    }
    Ok(canvas.picture())
}

/// How [`draw_pieces`] shows a face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shade {
    /// Its colour.
    pub color: [u8; 3],
    /// Whether it shines as metal does.
    pub is_metal: bool,
}

/// A picture of the pieces of a model, with the face at each pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiecesPicture {
    /// The picture, with a dark line where two faces meet.
    pub picture: Picture,
    /// For each pixel, rows from the top, the number of the face as in its name: 12 for `f12`, and 0
    /// where there is none.
    pub faces: Vec<u32>,
}

impl PiecesPicture {
    /// The place in [`Pieces::faces`] of what is seen at a pixel, from the top left corner.
    pub fn face_at(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.picture.width {
            return None;
        }
        let at = (y as usize) * (self.picture.width as usize) + x as usize;
        (*self.faces.get(at)?).checked_sub(1).map(|f| f as usize)
    }
}

/// Draws the faces of a model from one side, `size` pixels wide and high. [`View::board`] has no meaning
/// here. `shades` has one for each face. The model fills the picture, or with `around` the box
/// between these two corners does.
///
/// # Errors
///
/// When there is nothing to draw, or the picture or the model would be too large.
pub fn draw_pieces(
    pieces: &Pieces,
    shades: &[Shade],
    view: &View,
    size: u32,
    around: Option<[[f64; 3]; 2]>,
) -> Result<PiecesPicture, PictureError> {
    if !(1..=MAX_SIZE).contains(&size) {
        return Err(PictureError::Size);
    }
    let mut models = Vec::new();
    for (i, face) in pieces.faces.iter().enumerate() {
        let shade = shades.get(i).copied().unwrap_or(Shade {
            color: [150; 3],
            is_metal: false,
        });
        let [r, g, b] = linear(shade.color).map(|v| v as f32);
        if models.len() + face.triangles.len() > MAX_TRIANGLES {
            return Err(PictureError::Triangles);
        }
        models.extend(face.triangles.iter().map(|corners| Triangle {
            corners: *corners,
            color: [r, g, b, 1.0],
            is_metal: shade.is_metal,
            id: i as u32 + 1,
        }));
    }
    if models.is_empty() {
        return Err(PictureError::NoModel(None));
    }
    let count = (size as usize).pow(2);
    let mut canvas = Canvas {
        left: 0,
        size: size as usize,
        width: size as usize,
        colors: vec![linear(BACKGROUND); count],
        depth: vec![f64::MIN; count],
        ids: vec![0; count],
    };
    canvas.draw(view, &models, &[], around);
    canvas.outline();
    Ok(PiecesPicture {
        picture: canvas.picture(),
        faces: canvas.ids,
    })
}

const GAMMA: f64 = 2.2;

fn linear(color: [u8; 3]) -> [f64; 3] {
    color.map(|v| (f64::from(v) / 255.0).powf(GAMMA))
}

/// The picture while it is drawn: colours in linear light and the height nearest the eye.
struct Canvas {
    /// Where the view being drawn starts.
    left: usize,
    size: usize,
    width: usize,
    colors: Vec<[f64; 3]>,
    depth: Vec<f64>,
    /// What is seen at each pixel, when somebody asks.
    ids: Vec<u32>,
}

impl Canvas {
    fn picture(&self) -> Picture {
        let rgba = self.colors.iter().flat_map(|c| {
            let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0).powf(1.0 / GAMMA) * 255.0).round() as u8);
            [r, g, b, 255]
        });
        Picture {
            width: self.width as u32,
            height: self.size as u32,
            rgba: rgba.collect(),
        }
    }

    /// Darkens the pixels where one face ends and another one begins.
    fn outline(&mut self) {
        for at in 0..self.ids.len() {
            let right = (at + 1) % self.width != 0;
            let beside = right.then(|| self.ids[at + 1]);
            let below = self.ids.get(at + self.width).copied();
            let is_edge = |other: Option<u32>| other.is_some_and(|o| o != self.ids[at]);
            if is_edge(beside) || is_edge(below) {
                self.colors[at] = self.colors[at].map(|v| v * 0.25);
            }
        }
    }

    fn draw(
        &mut self,
        view: &View,
        models: &[Triangle],
        around: &[Triangle],
        focus: Option<[[f64; 3]; 2]>,
    ) {
        // Z points at the eye after the turn.
        let camera = mul(&rotate_x(view.tilt), &rotate_z(view.turn));
        let seen = |t: &Triangle| t.corners.map(|p| apply(&camera, p));
        let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
        let corners = focus.map(|b| {
            [0, 1, 2, 3, 4, 5, 6, 7].map(|i| {
                let corner = [0, 1, 2].map(|k| b[(i >> k) & 1][k]);
                apply(&camera, corner)
            })
        });
        let all = models.iter().filter(|_| corners.is_none()).flat_map(seen);
        for corner in corners.into_iter().flatten().chain(all) {
            for k in 0..2 {
                low[k] = low[k].min(corner[k]);
                high[k] = high[k].max(corner[k]);
            }
        }
        let span = (high[0] - low[0]).max(high[1] - low[1]).max(1e-6);
        let size = self.size as f64;
        let scale = size * FILL / span;
        let middle = [0, 1].map(|k| f64::midpoint(low[k], high[k]));
        let light = normalize([-0.35, 0.45, 0.82]);
        let mut clear = Vec::new();
        for triangle in around.iter().chain(models) {
            let eye = seen(triangle);
            let normal = cross(sub(eye[1], eye[0]), sub(eye[2], eye[0]));
            if dot(normal, normal) < 1e-18 {
                continue;
            }
            // The meshes of some files face inwards, so both sides are lit.
            let normal = normalize(normal);
            let facing = if normal[2] < 0.0 { -1.0 } else { 1.0 };
            let normal = normal.map(|v| v * facing);
            let shade = if triangle.is_metal {
                // It shows what is around: bright above, dark below, and a lamp.
                let ray = [0, 1].map(|k| 2.0 * normal[2] * normal[k]);
                let half = normalize([light[0], light[1], light[2] + 1.0]);
                0.72 + 0.3 * ray[1] - 0.12 * ray[0] + 0.75 * dot(normal, half).max(0.0).powi(24)
            } else {
                0.38 + 0.62 * dot(normal, light).max(0.0)
            };
            let [r, g, b, alpha] = triangle.color.map(f64::from);
            let color = [r, g, b].map(|v| v * shade + 0.012);
            let at = eye.map(|p| {
                [
                    (p[0] - middle[0]) * scale + size / 2.0,
                    size / 2.0 - (p[1] - middle[1]) * scale,
                    p[2],
                ]
            });
            if alpha < 0.999 {
                clear.push((at, color, alpha));
            } else {
                self.fill(&at, color, None, triangle.id);
            }
        }
        // What is seen through comes after all that is not, the farthest first.
        let height = |t: &[[f64; 3]; 3]| t[0][2] + t[1][2] + t[2][2];
        clear.sort_by(|a, b| height(&a.0).total_cmp(&height(&b.0)));
        for (at, color, alpha) in clear {
            self.fill(&at, color, Some(alpha), 0);
        }
    }

    /// Fills a triangle where nothing nearer has been drawn. One with an `alpha` is mixed with
    /// what lies behind it and hides nothing.
    fn fill(&mut self, p: &[[f64; 3]; 3], color: [f64; 3], alpha: Option<f64>, id: u32) {
        let area = |a: [f64; 3], b: [f64; 3], x: f64, y: f64| {
            (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
        };
        let whole = area(p[0], p[1], p[2][0], p[2][1]);
        if whole.abs() < 1e-9 {
            return;
        }
        // The cast stops at 0 and at the largest number.
        let range = |k: usize| {
            let low = p[0][k].min(p[1][k]).min(p[2][k]).floor() as usize;
            let high = p[0][k].max(p[1][k]).max(p[2][k]).ceil() as usize;
            low..high.saturating_add(1).min(self.size)
        };
        let columns = range(0);
        for y in range(1) {
            for x in columns.clone() {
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
                let at = y * self.width + self.left + x;
                if z <= self.depth[at] {
                    continue;
                }
                if let Some(alpha) = alpha {
                    for (under, over) in self.colors[at].iter_mut().zip(color) {
                        *under += (over - *under) * alpha;
                    }
                } else {
                    self.depth[at] = z;
                    self.colors[at] = color;
                    if let Some(own) = self.ids.get_mut(at) {
                        *own = id;
                    }
                }
            }
        }
    }
}
