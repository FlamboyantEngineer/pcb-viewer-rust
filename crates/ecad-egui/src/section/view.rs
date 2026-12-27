//! What lies in a plane, drawn flat and to scale.

use std::sync::{Arc, Mutex};

use ecad_field::geometry::{V3, add, dot, scaled};
use ecad_field::{ColorScale, Ink, Plane, Reading, number, plane_box};
use egui::{
    Align2, Color32, FontId, Galley, Mesh, Painter, PointerButton, Pos2, Rect, Response, Sense,
    Shape, Stroke, TextureHandle, TextureOptions, Ui, pos2, vec2,
};

use super::faces::FaceGpu;
use super::raster;
use crate::assembly::LengthUnit;
use crate::camera::Camera2d;
use crate::field::gpu::{FieldGpu, paint_flat};
use crate::field::pick::{Bound, Candidate, Picker, bind_planes, probe};
use crate::field::{FieldPlane, Pin, Probe, pins};
use crate::navigation::{self, Keys, NavigationScheme, let_go_at};
use crate::scene3d::cut::{Cutter, Placed, Rank, muted};
use crate::scene3d::{CpuMesh, MeshId, Scene3dData, Scene3dLook, SceneWord};
use crate::words::decimals;

/// Corners nearer than this on the screen are drawn as one, in points.
const DETAIL: f32 = 0.5;
/// How far a pin may lie beside the plane and still be shown, in millimetres.
const BESIDE: f64 = 0.02;
/// From where a probe looks at the plane, in millimetres in front of it.
pub(super) const AWAY: f64 = 50.0;

/// The colours of X, Y and Z at first, lighter than in a scene, as they lie on a dark ground.
const AXES: [Color32; 3] = [
    Color32::from_rgb(0xff, 0x6b, 0x5e),
    Color32::from_rgb(0x6f, 0xd9, 0x6f),
    Color32::from_rgb(0x74, 0xa8, 0xff),
];

/// What a [`SectionView`] shows.
#[derive(Debug, Clone, Copy)]
pub struct Section<'a> {
    /// The scene that is cut. Give the filtered one to leave out what the 3D view does.
    pub scene: &'a Arc<Scene3dData>,
    /// Where it is cut. It is seen from the side its normal points to.
    pub plane: &'a Plane,
    /// Values in the same plane. Those of another plane are not shown.
    pub field: Option<&'a Arc<FieldPlane>>,
    /// Probes that stay, such as those of the 3D view. The ones in the plane are shown.
    pub pins: &'a [Pin],
}

/// What happened in the section view this frame.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct SectionEvents {
    /// The point of the scene under the pointer.
    pub pointer: Option<V3>,
    /// The values there, or the cut face of a body where no field is, as the 3D view gives them.
    pub probe: Option<Probe>,
    /// The same where the view was clicked.
    pub probe_clicked: Option<Probe>,
    /// Whether it was clicked at all.
    pub clicked: bool,
    /// The pin that was clicked, by its place in [`Section::pins`].
    pub pin_clicked: Option<usize>,
}

/// The section as it was last drawn, kept while nothing changes.
#[derive(Default)]
struct Picture {
    made_for: Option<(Plane, Camera2d, Rect, u64, [bool; 2])>,
    /// Only on a machine that cannot draw them from buffers.
    faces: Vec<Shape>,
    /// The values, on such a machine too.
    values: Option<TextureHandle>,
    lines: Vec<Shape>,
    /// The values of lines and where they stand. They are laid out in every frame: what egui lays
    /// out is good only until it builds its fonts again.
    labels: Vec<(Rect, String)>,
}

/// A 2D view of a section in millimetres, with pan and zoom. Keep it between frames. Moving the
/// plane along its normal keeps what is in view; another direction fits it anew.
pub struct SectionView {
    /// Pan and zoom, in the coordinates of the plane.
    pub camera: Camera2d,
    /// Background colour.
    pub background: Color32,
    /// What the mouse buttons and the wheel do, as in the view of a drawing.
    pub navigation: NavigationScheme,
    /// The unit of the bar and of the title.
    pub unit: LengthUnit,
    /// Colours and words of what is written over the section: the axes, the ink, the ground and [`SceneWord`].
    /// Give it the [`look`](crate::Scene3dView::look) of the 3D view beside it to have both alike.
    pub look: Scene3dLook,
    axes: Option<[V3; 2]>,
    cutter: Cutter,
    bodies: Arc<Vec<Placed>>,
    /// The scene and the plane that `bodies` is complete for.
    cut_for: Option<(SceneKey, Plane)>,
    /// Rises with the bodies and the field.
    serial: u64,
    field: Option<(Arc<FieldPlane>, Arc<ColorScale>)>,
    bound: Arc<Vec<Bound>>,
    /// The scene and the field that `bound` was made for.
    bound_for: Option<SceneKey>,
    gpu: Arc<Mutex<FieldGpu>>,
    faces: Arc<Mutex<FaceGpu>>,
    picker: Picker,
    picture: Picture,
}

impl std::fmt::Debug for SectionView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SectionView")
            .field("camera", &self.camera)
            .field("bodies", &self.bodies.len())
            .finish_non_exhaustive()
    }
}

impl Default for SectionView {
    fn default() -> Self {
        Self {
            camera: Camera2d::default(),
            background: Color32::from_rgb(0x1b, 0x1e, 0x24),
            navigation: NavigationScheme::default(),
            unit: LengthUnit::default(),
            look: Scene3dLook {
                axes: AXES,
                ..Scene3dLook::default()
            },
            axes: None,
            cutter: Cutter::default(),
            bodies: Arc::default(),
            cut_for: None,
            serial: 0,
            field: None,
            bound: Arc::default(),
            bound_for: None,
            gpu: Arc::default(),
            faces: Arc::default(),
            picker: Picker::default(),
            picture: Picture::default(),
        }
    }
}

fn single(p: [f64; 2]) -> [f32; 2] {
    p.map(|v| v as f32)
}

/// A scene and its state. It can be changed in place, as when an instance is moved, and another one can
/// be made where it was; both change the generation. A list of meshes edited by hand keeps that.
type SceneKey = (usize, u64);

fn identity(scene: &Arc<Scene3dData>) -> SceneKey {
    (Arc::as_ptr(scene).addr(), scene.generation())
}

/// The insides of the bodies that are cut, the lowest first.
fn faces(bodies: &[Placed]) -> impl Iterator<Item = &CpuMesh> + Clone {
    bodies.iter().filter_map(|(_, cut)| cut.cap.as_ref())
}

/// The values, when they lie in the plane.
fn shown_field<'a>(section: &Section<'a>) -> Option<&'a Arc<FieldPlane>> {
    section.field.filter(|f| f.lies_in(section.plane))
}

impl SectionView {
    /// Frames the section on the next frame.
    pub fn fit(&mut self) {
        self.axes = None;
    }

    /// Goes to a camera saved before, without fitting on the next frame. `plane` is the one it is
    /// for.
    pub fn restore_camera(&mut self, camera: Camera2d, plane: &Plane) {
        self.camera = camera;
        self.axes = Some([plane.u(), plane.v()]);
    }

    /// Whether the values cannot be drawn from buffers on this machine. egui then gets a picture of
    /// them, in places some points wide, so a host has nothing to do. The lines of equal value are on
    /// it where [`FieldPlane::contours`] has them. Known after the first frame with a field.
    pub fn field_unavailable(&self) -> bool {
        self.gpu.lock().is_ok_and(|g| g.is_unavailable())
    }

    /// The bodies the plane cuts, by the names of their meshes, without repeats.
    pub fn bodies(&self, scene: &Scene3dData) -> Vec<MeshId> {
        let cut = self.bodies.iter().filter_map(|(i, _)| scene.meshes.get(*i));
        let mut out: Vec<MeshId> = cut.map(|m| m.id).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    fn frame(&mut self, rect: Rect, section: &Section<'_>) {
        let (low, high) = section.scene.bounds;
        let scene = [low, high].map(|c| c.map(f64::from));
        let mut out = ecad_draw::Bounds::EMPTY;
        let field = shown_field(section);
        let boxes = [
            plane_box(scene, section.plane),
            field.map(|f| f.extent(section.plane)),
        ];
        for (from, to) in boxes.into_iter().flatten() {
            out.include(single(from));
            out.include(single(to));
        }
        self.camera = Camera2d::default();
        // Room for the names of the axes and the bar.
        self.camera
            .fit(rect.shrink(rect.width().min(rect.height()) * 0.08), &out);
        self.axes = Some([section.plane.u(), section.plane.v()]);
    }

    /// Cuts and binds what is new. Returns whether there is more to do in the next frame.
    fn update(&mut self, section: &Section<'_>) -> bool {
        let scene = identity(section.scene);
        let field = shown_field(section);
        let same = match (&self.field, field) {
            (Some((a, _)), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        let cut = self.cut_for == Some((scene, *section.plane));
        if !same || self.bound_for != Some(scene) {
            self.field = field.map(|f| {
                // The lines that `Contours` has are drawn from it, with their values.
                let scale = f.scale().clone();
                let plain = scale.clone().with_isolines(None);
                let scale = match f.contours() {
                    Some(_) => plain.unwrap_or(scale),
                    None => scale,
                };
                (Arc::clone(f), Arc::new(scale))
            });
            let planes: Vec<_> = field.into_iter().cloned().collect();
            self.bound = Arc::new(bind_planes(section.scene, &planes));
            self.bound_for = Some(scene);
            self.serial += 1;
        }
        if cut && same {
            return false;
        }
        let mut complete = true;
        if !cut {
            let (bodies, all) = self.cutter.cut(section.scene, section.plane);
            (self.bodies, complete) = (Arc::new(bodies), all);
            self.cut_for = complete.then_some((scene, *section.plane));
            self.serial += 1;
        }
        let faces = faces(&self.bodies);
        let own = self.bound.iter().filter_map(|b| b.surface(section.scene));
        self.picker.retain(faces.chain(own));
        !complete
    }

    fn to_screen(&self, rect: Rect, p: [f64; 2]) -> Pos2 {
        self.camera.to_screen(rect, single(p))
    }

    /// What is at a point of the plane: the values, else the cut face.
    /// In coordinates of the plane, by what the last frame showed.
    pub fn probe_at(&mut self, section: &Section<'_>, at: [f64; 2]) -> Option<Probe> {
        let n = section.plane.normal();
        let from = add(section.plane.point(at), scaled(n, AWAY));
        let faces = faces(&self.bodies);
        let faces = faces.map(|mesh| Candidate {
            mesh,
            clip: None,
            cut_face: true,
            parts: Vec::new(),
        });
        let field = self.bound.iter().filter_map(|b| {
            Some(Candidate {
                mesh: b.surface(section.scene)?,
                clip: None,
                cut_face: false,
                parts: vec![b],
            })
        });
        let hit = probe(&mut self.picker, faces.chain(field), from, scaled(n, -1.0));
        hit.map(|(_, probe)| probe.within(section.scene))
    }

    /// Draws the section filling the available space.
    pub fn show(&mut self, ui: &mut Ui, section: &Section<'_>) -> SectionEvents {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let mut events = SectionEvents::default();
        if rect.width() < 2.0 || rect.height() < 2.0 {
            return events;
        }
        let [u, v] = [section.plane.u(), section.plane.v()];
        let turned = |[a, b]: [V3; 2]| dot(a, u) < 1.0 - 1e-9 || dot(b, v) < 1.0 - 1e-9;
        let keys = navigation::keys(&response);
        if keys.as_ref().is_some_and(|k| k.fit) || self.axes.is_none_or(turned) {
            self.frame(rect, section);
        }
        self.navigate(rect, &response, keys);
        if self.update(section) {
            ui.ctx().request_repaint();
        }
        let place = |view: &Self, p: Pos2| view.camera.to_world(rect, p).map(f64::from);
        if let Some(p) = response.hover_pos().filter(|_| !response.dragged()) {
            let at = place(self, p);
            events.pointer = Some(section.plane.point(at));
            events.probe = self.probe_at(section, at);
        }
        let pins = self.pins(rect, section);
        if response.clicked()
            && let Some(p) = let_go_at(&response, PointerButton::Primary)
        {
            response.request_focus();
            events.clicked = true;
            events.probe_clicked = self.probe_at(section, place(self, p));
            let near = pins.iter().rev().find(|(_, at)| at.distance(p) <= 8.0);
            events.pin_clicked = near.map(|(i, _)| *i);
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, self.background);
        self.draw(ui, rect, section);
        painter.extend(self.picture.faces.iter().cloned());
        self.paint_faces(&painter, rect, section);
        self.paint_field(&painter, rect, section);
        if let Some(values) = &self.picture.values {
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(values.id(), rect, whole, Color32::WHITE);
        }
        painter.extend(self.picture.lines.iter().cloned());
        for (place, text) in &self.picture.labels {
            painter.extend(label(
                *place,
                small(&painter, text.clone(), &self.look),
                &self.look,
                170,
            ));
        }
        for (i, at) in pins {
            let pin = &section.pins[i];
            let scale = (self.field.as_ref())
                .filter(|(f, _)| Some(f.info()) == pin.probe.field.as_ref())
                .map(|(f, _)| f.scale());
            let pin = (pin, pins::text(pin, self.look.translate));
            pins::paint(&painter, rect, at, pin, scale, true, pins::Look::Pin);
        }
        paint_axes(&painter, rect, section.plane, &self.look);
        paint_bar(&painter, rect, self.camera.scale, self.unit, &self.look);
        self.paint_title(&painter, rect, section.plane);
        events
    }

    fn navigate(&mut self, rect: Rect, response: &Response, keys: Option<Keys>) {
        let camera = &mut self.camera;
        if response.contains_pointer()
            && let Some(at) = response.hover_pos()
        {
            navigation::wheel_flat(camera, rect, (&response.ctx, at), self.navigation);
        }
        if let Some(keys) = keys {
            camera.pan(keys.pan);
            navigation::zoom_flat(camera, rect, rect.center(), keys.zoom);
        }
        navigation::drag_flat(camera, rect, response, self.navigation);
    }

    /// The pins in the plane, and where they are.
    fn pins(&self, rect: Rect, section: &Section<'_>) -> Vec<(usize, Pos2)> {
        let plane = section.plane;
        let near = section.pins.iter().enumerate();
        near.filter(|(_, pin)| plane.distance(pin.probe.world).abs() <= BESIDE)
            .map(|(i, pin)| (i, self.to_screen(rect, plane.project(pin.probe.world))))
            .filter(|(_, at)| rect.contains(*at))
            .collect()
    }

    /// Makes the shapes of the bodies and the lines of equal value, when they are not those of the
    /// last frame.
    fn draw(&mut self, ui: &Ui, rect: Rect, section: &Section<'_>) {
        let flat_faces = self.faces.lock().is_ok_and(|g| g.is_refused());
        let no_buffers = self.field.is_some() && self.field_unavailable();
        let flat = [flat_faces, no_buffers];
        let now = (*section.plane, self.camera, rect, self.serial, flat);
        if self.picture.made_for == Some(now) {
            return;
        }
        let mut picture = Picture {
            made_for: Some(now),
            ..Picture::default()
        };
        for (i, cut) in &*self.bodies {
            let Some(mesh) = section.scene.meshes.get(*i) else {
                continue;
            };
            if let Some(cap) = cut.cap.as_ref().filter(|_| flat_faces) {
                let color = rgb(muted(cap.color));
                let mut face = Mesh::default();
                for p in cap.positions() {
                    // They are in coordinates of the plane.
                    face.colored_vertex(self.camera.to_screen(rect, [p[0], p[1]]), color);
                }
                face.indices.extend_from_slice(&cap.indices);
                picture.faces.push(Shape::mesh(face));
            }
            // Its own colour, light enough to be seen on the background and on the values.
            let own = mesh.color.map(|v| 0.35 + 0.65 * v);
            let coating = cut.rank == Rank::Coating;
            for line in &cut.lines {
                let points = self.shorten(rect, line.points.iter().copied());
                if points.len() < 2 {
                    continue;
                }
                let widths: &[(f32, Color32)] = if coating {
                    &[(1.0, rgb(own))]
                } else {
                    &[(2.6, Color32::from_black_alpha(150)), (1.2, rgb(own))]
                };
                for &(width, color) in widths {
                    let stroke = Stroke::new(width, color);
                    picture.lines.push(if line.closed {
                        Shape::closed_line(points.clone(), stroke)
                    } else {
                        Shape::line(points.clone(), stroke)
                    });
                }
            }
        }
        if let Some((_, scale)) = self.field.as_ref().filter(|_| no_buffers) {
            let (camera, plane) = (self.camera, section.plane);
            let place = |[x, y]: [f32; 2]| {
                let at = rect.min + vec2(x, y) * rect.size();
                plane.point(camera.to_world(rect, at).map(f64::from))
            };
            let (picker, up) = (&mut self.picker, plane.normal());
            let values =
                raster::picture(section.scene, &self.bound, scale, picker, rect, up, place);
            let how = TextureOptions::NEAREST;
            picture.values = Some(ui.ctx().load_texture("section-values", values, how));
        }
        if let Some((field, _)) = &self.field {
            self.draw_contours(ui, rect, section.plane, field, &mut picture);
        }
        self.picture = picture;
    }

    /// A line on the screen without corners too near to tell apart. Empty outside the view.
    fn shorten(&self, rect: Rect, line: impl ExactSizeIterator<Item = [f64; 2]>) -> Vec<Pos2> {
        let mut bounds = Rect::NOTHING;
        let mut out: Vec<Pos2> = Vec::with_capacity(line.len());
        let last = line.len().saturating_sub(1);
        for (i, p) in line.enumerate() {
            let at = self.to_screen(rect, p);
            bounds.extend_with(at);
            if i == 0 || i == last || out.last().is_none_or(|q| q.distance(at) >= DETAIL) {
                out.push(at);
            }
        }
        if bounds.expand(2.0).intersects(rect) {
            out
        } else {
            Vec::new()
        }
    }

    fn draw_contours(
        &self,
        ui: &Ui,
        rect: Rect,
        plane: &Plane,
        field: &FieldPlane,
        out: &mut Picture,
    ) {
        let Some(contours) = field.contours() else {
            return;
        };
        for line in &contours.lines {
            // The field has axes of its own in the same plane.
            let points = line.points.iter().map(|p| plane.project(*p));
            let points = self.shorten(rect, points);
            if points.len() < 2 {
                continue;
            }
            // Dark on light colours and light on dark ones, as in the 3D view.
            let light = match field.scale().paint(Reading::Value(line.level)) {
                Ink::Color([r, g, b]) => {
                    0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)
                }
                _ => 255.0,
            };
            let ink = if light > 115.0 {
                Color32::from_black_alpha(170)
            } else {
                Color32::from_white_alpha(170)
            };
            let long: f32 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
            if long > 70.0
                && let Some(at) = halfway(&points, long)
            {
                let text = number(line.level);
                let size = small(ui.painter(), text.clone(), &self.look).size();
                let place = Rect::from_center_size(at, size + vec2(4.0, 1.0));
                if rect.shrink(4.0).contains_rect(place)
                    && (out.labels.iter()).all(|(r, _)| !r.expand(6.0).intersects(place))
                {
                    out.labels.push((place, text));
                }
            }
            out.lines.push(if line.closed {
                Shape::closed_line(points, Stroke::new(1.0, ink))
            } else {
                Shape::line(points, Stroke::new(1.0, ink))
            });
        }
    }

    fn paint_faces(&self, painter: &Painter, rect: Rect, section: &Section<'_>) {
        let vp = view_proj(&self.camera, rect, section.plane);
        let (bodies, gpu) = (Arc::clone(&self.bodies), Arc::clone(&self.faces));
        let ctx = painter.ctx().clone();
        let paint = egui_glow::CallbackFn::new(move |_, painter| {
            let Ok(mut gpu) = gpu.lock() else {
                return;
            };
            crate::scene3d::free_orphans(painter.gl());
            let was_refused = gpu.is_refused();
            gpu.paint(painter.gl(), faces(&bodies), &vp);
            if gpu.is_refused() != was_refused {
                ctx.request_repaint();
            }
        });
        painter.add(egui::PaintCallback {
            rect,
            callback: Arc::new(paint),
        });
    }

    fn paint_field(&self, painter: &Painter, rect: Rect, section: &Section<'_>) {
        let Some((_, scale)) = &self.field else {
            return;
        };
        let vp = view_proj(&self.camera, rect, section.plane);
        let order = (0..self.bound.len()).collect();
        let bound = (&self.bound, order);
        let scale = Some(Arc::clone(scale));
        paint_flat(painter, rect, &self.gpu, section.scene, bound, scale, vp);
    }
}

fn rgb([r, g, b, _]: [f32; 4]) -> Color32 {
    let [r, g, b] = [r, g, b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The point half the way along a line of this length.
fn halfway(points: &[Pos2], long: f32) -> Option<Pos2> {
    let mut left = long / 2.0;
    for pair in points.windows(2) {
        let step = pair[0].distance(pair[1]);
        if step >= left && step > 0.0 {
            return Some(pair[0] + (pair[1] - pair[0]) * (left / step));
        }
        left -= step;
    }
    None
}

/// The value of a line, laid out.
fn small(painter: &Painter, text: String, look: &Scene3dLook) -> Arc<Galley> {
    painter.layout_no_wrap(text, FontId::proportional(10.0), look.ink)
}

fn label(place: Rect, text: Arc<Galley>, look: &Scene3dLook, dark: u8) -> [Shape; 2] {
    let at = place.center() - text.size() / 2.0;
    [
        Shape::rect_filled(place, 2.0, look.under(dark)),
        Shape::galley(at, text, look.ink),
    ]
}

/// From the scene to normalised device coordinates. Every point is seen along the normal.
fn view_proj(camera: &Camera2d, rect: Rect, plane: &Plane) -> [f32; 16] {
    let k = 2.0 * f64::from(camera.scale);
    let rows = [
        (plane.u(), camera.center[0], k / f64::from(rect.width())),
        (plane.v(), camera.center[1], k / f64::from(rect.height())),
    ];
    let mut m = [0.0; 16];
    for (row, (axis, center, gain)) in rows.into_iter().enumerate() {
        for i in 0..3 {
            m[4 * i + row] = (axis[i] * gain) as f32;
        }
        m[12 + row] = ((-dot(axis, plane.origin()) - f64::from(center)) * gain) as f32;
    }
    m[15] = 1.0;
    m
}

/// The axes of the scene as they lie in the plane.
fn paint_axes(painter: &Painter, rect: Rect, plane: &Plane, look: &Scene3dLook) {
    const LONG: f32 = 30.0;
    let start = rect.left_bottom() + vec2(46.0, -46.0);
    let axes = [
        ("X", [1.0, 0.0, 0.0]),
        ("Y", [0.0, 1.0, 0.0]),
        ("Z", [0.0, 0.0, 1.0]),
    ];
    painter.circle_filled(start, 38.0, look.under(110));
    for ((name, axis), color) in axes.into_iter().zip(look.axes) {
        let way = vec2(dot(plane.u(), axis) as f32, -dot(plane.v(), axis) as f32);
        // One that points at the eye has nowhere to go.
        if way.length() < 0.15 {
            continue;
        }
        painter.arrow(start, way * LONG * 0.75, Stroke::new(1.8, color));
        let font = FontId::proportional(12.0);
        painter.text(start + way * LONG, Align2::CENTER_CENTER, name, font, color);
    }
}

/// A bar of a round length.
pub(crate) fn paint_bar(
    painter: &Painter,
    rect: Rect,
    scale: f32,
    unit: LengthUnit,
    look: &Scene3dLook,
) {
    let scale = scale * unit.to_mm(1.0) as f32;
    let most = (rect.width() * 0.3).min(140.0) / scale;
    if !(most.is_finite() && most > 0.0) {
        return;
    }
    let power = 10_f32.powf(most.log10().floor());
    let long = [5.0, 2.0, 1.0].map(|k| k * power);
    let long = long.into_iter().find(|l| *l <= most).unwrap_or(power);
    let text = if long < 0.1 && unit == LengthUnit::Mm {
        format!("{} µm", number(long * 1e3))
    } else {
        format!("{} {}", number(long), unit.symbol())
    };
    let end = rect.right_bottom() + vec2(-14.0, -14.0);
    let start = end - vec2(long * scale, 0.0);
    let back = Rect::from_min_max(start + vec2(-6.0, -20.0), end + vec2(6.0, 7.0));
    painter.rect_filled(back, 3.0, look.under(140));
    let stroke = Stroke::new(1.5, look.ink);
    painter.line_segment([start, end], stroke);
    for x in [start.x, end.x] {
        painter.line_segment([pos2(x, end.y - 4.0), pos2(x, end.y + 4.0)], stroke);
    }
    let at = pos2(f32::midpoint(start.x, end.x), end.y - 5.0);
    painter.text(
        at,
        Align2::CENTER_BOTTOM,
        text,
        FontId::proportional(11.0),
        look.ink,
    );
}

impl SectionView {
    /// Where the plane is and from where it is seen.
    fn paint_title(&self, painter: &Painter, rect: Rect, plane: &Plane) {
        let n = plane.normal();
        let digits = decimals(self.unit, 3);
        let length = |mm: f64| format!("{:.digits$} {}", self.unit.from_mm(mm), self.unit.symbol());
        let main = (0..3).find(|k| n[*k].abs() > 1.0 - 1e-9);
        let text = if let Some(k) = main {
            let axis = ["x", "y", "z"][k];
            let side = if n[k] > 0.0 { '+' } else { '-' };
            let at = length(plane.origin()[k]);
            let (from, name) = (self.look.word(SceneWord::SeenFrom), axis.to_uppercase());
            format!("{axis} = {at}, {from} {side}{name}")
        } else {
            let far = length(dot(plane.origin(), n));
            let ([x, y, z], along) = (n, self.look.word(SceneWord::AlongDirection));
            format!("{far} {along} ({x:.3}, {y:.3}, {z:.3})")
        };
        let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), self.look.ink);
        let place = Rect::from_min_size(rect.min + vec2(8.0, 8.0), galley.size() + vec2(10.0, 6.0));
        painter.extend(label(place, galley, &self.look, 140));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_values_are_drawn_where_the_outlines_are() {
        let rect = Rect::from_min_size(pos2(30.0, 10.0), vec2(400.0, 300.0));
        let camera = Camera2d {
            center: [2.0, -1.0],
            scale: 12.0,
            mirrored: false,
        };
        let plane = Plane::across([1.0, 2.0, 3.0], [0.3, -0.5, 0.8]).unwrap();
        let m = view_proj(&camera, rect, &plane);
        for at in [[0.0, 0.0], [4.0, -3.0], [-7.5, 6.0]] {
            let p = plane.point(at).map(|v| v as f32);
            let ndc = [0, 1].map(|r| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]);
            let half = vec2(rect.width(), -rect.height()) / 2.0;
            let screen = rect.center() + vec2(ndc[0], ndc[1]) * half;
            let outline = camera.to_screen(rect, single(at));
            assert!(screen.distance(outline) < 1e-2, "{screen:?} {outline:?}");
        }
    }

    #[test]
    fn a_label_sits_half_the_way_along_its_line() {
        let points = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 30.0)];
        assert_eq!(halfway(&points, 40.0), Some(pos2(10.0, 10.0)));
        assert_eq!(halfway(&points[..1], 0.0), None);
    }

    /// PV-FIELD-27.9
    #[test]
    fn egui_gets_a_picture_of_the_values_only_where_buffers_cannot_draw_them() {
        let scene = Arc::new(Scene3dData::default());
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        let value = |p: V3| Reading::Value(p[0] as f32);
        let grid = ecad_field::Grid2::over(&plane, [0.0; 2], [4.0; 2], [5; 2], value).unwrap();
        let scale = ColorScale::linear(0.0, 4.0).unwrap();
        let info = ecad_field::FieldInfo::default();
        let field = FieldPlane::grid(&scene, info, scale, &Arc::new(grid)).unwrap();
        let field = Arc::new(field);
        let (ctx, mut view) = (egui::Context::default(), SectionView::default());
        let frame = |view: &mut SectionView| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let section = Section {
                    scene: &scene,
                    plane: &plane,
                    field: Some(&field),
                    pins: &[],
                };
                view.show(ui, &section);
            });
            let id = view.picture.values.as_ref().map(TextureHandle::id);
            let made = out
                .textures_delta
                .set
                .iter()
                .filter(|(i, _)| Some(*i) == id.as_ref());
            let made = made.count();
            out.textures_delta.clear();
            (id, made)
        };
        assert_eq!(frame(&mut view), (None, 0));
        view.gpu.lock().unwrap().refused = 1;
        let (id, made) = frame(&mut view);
        assert!(id.is_some() && made == 1);
        // The same view needs no other one, and a moved one does.
        assert_eq!(frame(&mut view), (id, 0));
        view.camera.pan(vec2(5.0, 0.0));
        let (moved, made) = frame(&mut view);
        assert!(moved.is_some() && moved != id && made == 1);
    }
}
