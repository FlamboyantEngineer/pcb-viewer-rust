//! Pictures of a board with its models, of one model or of bodies from anywhere, drawn on the
//! processor: for a program without a window or a graphics card.
//!
//! [`render`] draws the models of a board: they fill the picture, and the board is drawn around them as
//! far as it fits. For a picture of the board itself use `ecad-raster`. [`render_model`] draws one model
//! file, and [`render_bodies`] what a host has.

use ecad_model::Board;

use crate::loaders::{FailedModel, LoadedModel, ModelError, ModelKey, ModelLoader};
use crate::math::{IDENTITY, Mat4, apply, cross, dot, mul, normalize, rotate_x, rotate_z, sub};
use crate::mesh::Mesh;
use crate::refine::Pieces;
use crate::{Material, SceneOptions, build_scene, finite_or, linear_to_srgb, srgb_to_linear};

/// Most pixels along one side of a view.
pub const MAX_SIZE: u32 = 4096;
/// Most views in one picture.
pub const MAX_VIEWS: usize = 8;
/// Most triangles of the models and the board together.
pub const MAX_TRIANGLES: usize = 10_000_000;

/// The part of a view that the models fill along their longer side.
const FILL: f64 = 0.88;
/// The light gray that a picture has behind it unless told otherwise.
pub const BACKGROUND: [u8; 4] = [236, 238, 241, 255];

/// How [`render`] draws a board.
#[derive(Debug, Clone)]
pub struct PictureOptions {
    /// Which parts and models are shown. By default without placeholders, so that a part without a model
    /// is left out, as are those that are not fitted.
    pub scene: SceneOptions,
    /// What is behind all, sRGB with its opacity. [`BACKGROUND`] by default; `[0; 4]` leaves it clear.
    pub background: [u8; 4],
}

impl Default for PictureOptions {
    fn default() -> Self {
        Self {
            scene: SceneOptions {
                placeholders: false,
                ..SceneOptions::default()
            },
            background: BACKGROUND,
        }
    }
}

/// A direction to look from, without perspective.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Degrees the board is turned about Z, counter-clockwise seen from the top.
    pub turn: f64,
    /// Degrees the board is then tilted back about the horizontal: 0 looks straight at the top,
    /// −90 at the front edge and ±180 at the bottom.
    pub tilt: f64,
    /// Draw the board too. Without it the undersides of the parts can be seen. Of other bodies these are
    /// the ones that are [`Body::is_around`].
    pub board: bool,
}

/// A picture with 8 bits per channel, rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Pixels across, all views together.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Red, green, blue and alpha for each pixel. The alpha is 255 on an opaque background; the colours are
    /// not multiplied with it.
    pub rgba: Vec<u8>,
    /// The models of the board that could not be drawn, each place of one.
    pub failed: Vec<FailedModel>,
}

/// A body for [`render_bodies`].
#[derive(Debug, Clone, Copy)]
pub struct Body<'a> {
    /// Vertices.
    pub positions: &'a [[f32; 3]],
    /// Three for each triangle. One with a vertex that is not there is left out.
    pub indices: &'a [u32],
    /// Where it stands.
    pub place: &'a Mat4,
    /// Linear RGBA colour.
    pub color: [f32; 4],
    /// Metalness in `[0, 1]`: above a half it shines as metal does.
    pub metallic: f32,
    /// Whether it is what the others stand on: it does not count for the scale, and only a [`View::board`]
    /// shows it.
    pub is_around: bool,
}

impl<'a> Body<'a> {
    /// A mesh with its material; gray without one.
    pub fn of(mesh: &'a Mesh, materials: &[Material], place: &'a Mat4) -> Self {
        let material = materials.get(mesh.material);
        Self {
            positions: &mesh.positions,
            indices: &mesh.indices,
            place,
            color: material.map_or([0.5, 0.5, 0.5, 1.0], |m| m.color),
            metallic: material.map_or(0.0, |m| m.metallic),
            is_around: false,
        }
    }
}

/// Why there is no picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PictureError {
    /// Nothing can be drawn: the board has no visible model, or the first of them was refused for this
    /// reason, or the bodies have no triangle.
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

fn collect(out: &mut Vec<Triangle>, body: &Body, limit: usize) -> Result<(), PictureError> {
    let color = body.color;
    let is_metal = body.metallic > 0.5;
    // A fully transparent model is not seen.
    if color[3].is_nan() || color[3] <= 0.0 {
        return Ok(());
    }
    if out.len() + body.indices.len() / 3 > limit {
        return Err(PictureError::Triangles);
    }
    for face in body.indices.as_chunks::<3>().0 {
        let corner = |i: u32| {
            let p = body.positions.get(i as usize)?.map(f64::from);
            let p = apply(body.place, p);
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
/// it. Hidden models and parts that are not fitted are left out, unless the options show them, as in
/// [`build_scene`]. [`Picture::failed`] names the models that are missing in the picture.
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
    options: &PictureOptions,
) -> Result<Picture, PictureError> {
    check_size(views, size)?;
    let scene = build_scene(board, &options.scene);
    let mut models = Vec::new();
    let mut failed: Vec<FailedModel> = Vec::new();
    let mut loaded: std::collections::HashMap<ModelKey<'_>, Result<LoadedModel, ModelError>> =
        std::collections::HashMap::new();
    for node in &scene.components {
        let before = models.len();
        for m in &node.models {
            let place = mul(&node.transform, &m.transform);
            if let Some(body) = &m.generated {
                collect(
                    &mut models,
                    &Body::of(body, &scene.materials, &place),
                    MAX_TRIANGLES,
                )?;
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
                        let mut body = Body::of(mesh, &file.materials, &place);
                        body.color[3] *= m.opacity;
                        collect(&mut models, &body, MAX_TRIANGLES)?;
                    }
                }
                Err(why) => failed.push(FailedModel {
                    component: node.component,
                    path: key.name().to_owned(),
                    error: *why,
                }),
            }
        }
        if models.len() == before
            && let Some(shown) = &node.placeholder
        {
            let body = Body::of(shown, &scene.materials, &node.transform);
            collect(&mut models, &body, MAX_TRIANGLES)?;
        }
    }
    if models.is_empty() {
        return Err(PictureError::NoModel(failed.first().map(|f| f.error)));
    }
    let mut around = Vec::new();
    if views.iter().any(|v| v.board) {
        for mesh in &scene.meshes {
            let body = Body::of(mesh, &scene.materials, &IDENTITY);
            collect(&mut around, &body, MAX_TRIANGLES - models.len())?;
        }
    }
    let mut picture = draw(&models, &around, views, size, options.background);
    picture.failed = failed;
    Ok(picture)
}

/// Draws one model, such as a file that [`read_bytes`](crate::loaders::read_bytes) has read, as [`render`]
/// draws those of a board.
///
/// # Errors
///
/// When there is nothing to draw, or the picture or the model would be too large.
pub fn render_model(
    model: &LoadedModel,
    views: &[View],
    size: u32,
    background: [u8; 4],
) -> Result<Picture, PictureError> {
    let bodies = model.meshes.iter();
    let bodies = bodies.map(|mesh| Body::of(mesh, &model.materials, &IDENTITY));
    render_bodies(bodies, views, size, background)
}

/// Draws bodies from anywhere, in millimetres with Z up, as [`render`] draws those of a board. When all are
/// [`Body::is_around`] they fill the picture themselves.
///
/// # Errors
///
/// When there is nothing to draw, or the picture or the bodies would be too large.
pub fn render_bodies<'a>(
    bodies: impl IntoIterator<Item = Body<'a>>,
    views: &[View],
    size: u32,
    background: [u8; 4],
) -> Result<Picture, PictureError> {
    check_size(views, size)?;
    let board = views.iter().any(|v| v.board);
    let (models, around) = collect_bodies(bodies, board, MAX_TRIANGLES)?;
    Ok(draw(&models, &around, views, size, background))
}

fn collect_bodies<'a>(
    bodies: impl IntoIterator<Item = Body<'a>>,
    board: bool,
    limit: usize,
) -> Result<(Vec<Triangle>, Vec<Triangle>), PictureError> {
    let (mut models, mut around) = (Vec::new(), Vec::new());
    let mut fallback = Ok(());
    for body in bodies {
        if body.is_around {
            if board {
                collect(&mut around, &body, limit - models.len())?;
            } else if models.is_empty() && fallback.is_ok() {
                // A hidden board only needs to fit if there is no model to draw.
                fallback = collect(&mut around, &body, limit);
            }
        } else {
            let available = if board { limit - around.len() } else { limit };
            collect(&mut models, &body, available)?;
            if !board && !models.is_empty() && !around.is_empty() {
                around = Vec::new();
            }
        }
    }
    if models.is_empty() {
        fallback?;
        // A board alone fills the picture.
        std::mem::swap(&mut models, &mut around);
    }
    if models.is_empty() {
        return Err(PictureError::NoModel(None));
    }
    Ok((models, around))
}

fn check_size(views: &[View], size: u32) -> Result<(), PictureError> {
    let fits = (1..=MAX_SIZE).contains(&size) && (1..=MAX_VIEWS).contains(&views.len());
    fits.then_some(()).ok_or(PictureError::Size)
}

fn draw(
    models: &[Triangle],
    around: &[Triangle],
    views: &[View],
    size: u32,
    background: [u8; 4],
) -> Picture {
    // Only the final bytes need room for all views at once.
    let mut picture = Picture::blank(size, views.len());
    let mut canvas = Canvas::new(size, background);
    for (i, view) in views.iter().enumerate() {
        if i > 0 {
            canvas.colors.fill(linear(background));
            canvas.depth.fill(f64::MIN);
        }
        let around = if view.board { around } else { &[] };
        canvas.draw(view, models, around, None);
        canvas.write(&mut picture, i);
    }
    picture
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
        if x >= self.picture.width || y >= self.picture.height {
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
        let [r, g, b] = shade.color;
        let [r, g, b, _] = linear([r, g, b, 255]).map(|v| v as f32);
        if models.len() + face.triangles.len() > MAX_TRIANGLES {
            return Err(PictureError::Triangles);
        }
        let finite = face
            .triangles
            .iter()
            .filter(|corners| corners.iter().flatten().all(|v| v.is_finite()));
        models.extend(finite.map(|&corners| Triangle {
            corners,
            color: [r, g, b, 1.0],
            is_metal: shade.is_metal,
            id: i as u32 + 1,
        }));
    }
    if models.is_empty() {
        return Err(PictureError::NoModel(None));
    }
    let mut canvas = Canvas::new(size, BACKGROUND);
    canvas.ids.resize(canvas.colors.len(), 0);
    canvas.draw(view, &models, &[], around);
    canvas.outline();
    let mut picture = Picture::blank(size, 1);
    canvas.write(&mut picture, 0);
    Ok(PiecesPicture {
        picture,
        faces: canvas.ids,
    })
}

impl Picture {
    fn blank(size: u32, views: usize) -> Self {
        let width = size * views as u32;
        Self {
            width,
            height: size,
            rgba: vec![0; (width * size * 4) as usize],
            failed: Vec::new(),
        }
    }
}

/// In linear light, multiplied with the opacity.
fn linear([r, g, b, alpha]: [u8; 4]) -> [f64; 4] {
    let alpha = f64::from(alpha) / 255.0;
    let [r, g, b] = [r, g, b].map(|v| f64::from(srgb_to_linear(f32::from(v) / 255.0)) * alpha);
    [r, g, b, alpha]
}

/// The picture while it is drawn: colours as [`linear`] gives them and the height nearest the eye.
struct Canvas {
    size: usize,
    colors: Vec<[f64; 4]>,
    depth: Vec<f64>,
    /// What is seen at each pixel, when somebody asks.
    ids: Vec<u32>,
}

impl Canvas {
    fn new(size: u32, background: [u8; 4]) -> Self {
        let count = (size * size) as usize;
        Self {
            size: size as usize,
            colors: vec![linear(background); count],
            depth: vec![f64::MIN; count],
            ids: Vec::new(),
        }
    }

    fn write(&self, picture: &mut Picture, view: usize) {
        let rgba = |c: &[f64; 4]| {
            let [r, g, b, alpha] = *c;
            let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            // Where nothing is there is no colour either.
            let part = if alpha > 0.0 { alpha } else { 1.0 };
            let [r, g, b] = [r, g, b].map(|v| byte(f64::from(linear_to_srgb((v / part) as f32))));
            [r, g, b, byte(alpha)]
        };
        let rows = picture.rgba.chunks_exact_mut(picture.width as usize * 4);
        for (row, pixels) in rows.zip(self.colors.chunks_exact(self.size)) {
            let bytes = &mut row[view * self.size * 4..];
            for (out, color) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
                *out = rgba(color);
            }
        }
    }

    /// Darkens the pixels where one face ends and another one begins.
    fn outline(&mut self) {
        for at in 0..self.ids.len() {
            let right = (at + 1) % self.size != 0;
            let beside = right.then(|| self.ids[at + 1]);
            let below = self.ids.get(at + self.size).copied();
            let is_edge = |other: Option<u32>| other.is_some_and(|o| o != self.ids[at]);
            if is_edge(beside) || is_edge(below) {
                let [r, g, b, alpha] = self.colors[at];
                self.colors[at] = [r * 0.25, g * 0.25, b * 0.25, alpha];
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
        let [tilt, turn] = [view.tilt, view.turn].map(|v| finite_or(v, 0.0));
        let camera = mul(&rotate_x(tilt), &rotate_z(turn));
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
        let half = normalize([light[0], light[1], light[2] + 1.0]);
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
        let whole = cross(sub(p[1], p[0]), sub(p[2], p[0]))[2];
        if whole.abs() < 1e-9 {
            return;
        }
        // Evaluate a shared edge from the same endpoint on both triangles so rounding cannot
        // leave a crack. Only the triangle whose top or left edge this is owns a pixel on it.
        let edges = [(1, 2), (2, 0), (0, 1)].map(|(a, b)| {
            let (a, b) = (p[a], p[b]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let forward = dy < 0.0 || (dy == 0.0 && dx > 0.0);
            let start = if forward { a } else { b };
            (start, dx, dy, forward == (whole > 0.0))
        });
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
                let w = edges.map(|(a, dx, dy, inclusive)| {
                    let weight = (dx * (cy - a[1]) - dy * (cx - a[0])) / whole;
                    (weight, inclusive)
                });
                if w.iter()
                    .any(|&(v, inclusive)| v < 0.0 || (v == 0.0 && !inclusive))
                {
                    continue;
                }
                let w = w.map(|(v, _)| v);
                let z = w[0] * p[0][2] + w[1] * p[1][2] + w[2] * p[2][2];
                let at = y * self.size + x;
                if z <= self.depth[at] {
                    continue;
                }
                let [r, g, b] = color;
                let over = [r, g, b, 1.0];
                if let Some(alpha) = alpha {
                    for (under, over) in self.colors[at].iter_mut().zip(over) {
                        *under += (over - *under) * alpha;
                    }
                } else {
                    self.depth[at] = z;
                    self.colors[at] = over;
                    if let Some(own) = self.ids.get_mut(at) {
                        *own = id;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-SCN-6.4
    #[test]
    fn models_and_the_board_share_one_triangle_limit_when_drawn_together() {
        let mesh = Mesh::block("part", [0.0; 3], [1.0; 3]);
        let one = mesh.indices.len() / 3;
        let model = Body::of(&mesh, &[], &IDENTITY);
        let board = Body {
            is_around: true,
            ..model
        };
        for bodies in [[model, board], [board, model]] {
            assert!(matches!(
                collect_bodies(bodies, true, 2 * one - 1),
                Err(PictureError::Triangles)
            ));
            let (models, around) = collect_bodies(bodies, true, 2 * one).unwrap();
            assert_eq!((models.len(), around.len()), (one, one));
        }
        for bodies in [[model, board, board], [board, board, model]] {
            let (models, around) = collect_bodies(bodies, false, one).unwrap();
            assert_eq!(models.len(), one);
            assert!(around.is_empty());
        }
        assert!(matches!(
            collect_bodies([board, board], false, one),
            Err(PictureError::Triangles)
        ));
    }
}
