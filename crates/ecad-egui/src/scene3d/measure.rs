//! Measure mode: what the pointer picks, the value that is shown before it is taken, and the
//! dimensions that stay on the picture.

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};
use egui::{Align2, Color32, Key, Modifiers, Painter, Pos2, Rect, Stroke, vec2};
use pcb_scene3d::math::lerp;

use super::clicks::PickClicks;
use super::gizmo::box_lines;
use super::instance::joined;
use super::tool::Tool;
use super::view::Pass;
use super::{Filter, MeshId, PickKey, Remembered, Scene3dLook, Scene3dView, SceneWord};
use crate::assembly::{AssemblyError, Feature, FeatureFilter, FeatureId, Shape};
use crate::measure::{
    Anchor, Annotation, Annotations, BodyId, BodyPart, Detail, MeasureError, MeasureSession,
    MeasureStage, MeasureState, Measurement, PickFilter, Quantity, Query, Spot, Subject, stretch,
};
use crate::plate::Plate;

/// How near to the end or the middle of an edge a pick takes that place, in points.
const SPOT_REACH: f32 = 12.0;
/// Radius of the arc of an angle, in points.
const ARC: f64 = 46.0;

type Found = Result<Option<Subject>, MeasureError>;
// A point does not name its surface. Keep the feature found with the point,
// since an unrestricted second search has a different reach for edges.
type Pick = (Found, Option<FeatureId>);

/// Measuring in a view: the dimensions, and what only a pointer and a screen need.
#[derive(Default)]
pub(super) struct Measuring {
    pub dimensions: Annotations,
    last: Remembered<(PickKey, PickFilter, bool), Pick>,
    clicks: PickClicks,
    /// Where the pointer is.
    pointer: Option<Pos2>,
}

impl Measuring {
    /// Everything that was measured or found is asked for again: the names of features stay, and what
    /// they name is another shape.
    pub fn features_changed(&mut self) {
        self.dimensions.features_changed();
        self.last.forget();
    }

    /// Forgets what was under the pointer.
    pub fn forget_last(&mut self) {
        self.last.forget();
    }
}

fn suited(filter: PickFilter, quantity: Quantity) -> (PickFilter, FeatureFilter) {
    let edges_and_faces = (PickFilter::Auto, FeatureFilter::All);
    match (filter, quantity) {
        (PickFilter::Auto, Quantity::Distance | Quantity::Along(_)) => {
            (PickFilter::Points, FeatureFilter::Edges)
        }
        (PickFilter::Auto, Quantity::Area) => (PickFilter::Faces, FeatureFilter::Faces),
        (PickFilter::Auto, Quantity::Clearance | Quantity::Angle | Quantity::Radius) => {
            edges_and_faces
        }
        (PickFilter::Points | PickFilter::Edges, _) => (filter, FeatureFilter::Edges),
        (PickFilter::Faces, _) => (filter, FeatureFilter::Faces),
        (PickFilter::Axes | PickFilter::Bodies, _) => (filter, FeatureFilter::All),
        _ => edges_and_faces,
    }
}

impl Scene3dView {
    /// Turns Measure mode on or off. It is off at first, and clicks then do what they did. While it
    /// is on they pick what [`Self::measure`] asks for and select nothing. The camera moves as
    /// always. Turning it on ends a drag of a handle and align mode. Turning it off, or align mode on,
    /// drops the picks and keeps the dimensions, and is told as [`MeasureEvent::Ended`](crate::measure::MeasureEvent::Ended).
    pub fn set_measuring(&mut self, on: bool) {
        if on != self.is_measuring() {
            self.switch_to(if on {
                Tool::Measure(MeasureSession::default())
            } else {
                Tool::Select
            });
        }
    }

    /// Whether Measure mode is on.
    pub fn is_measuring(&self) -> bool {
        matches!(self.tools.on, Tool::Measure(_))
    }

    /// What measuring works on, and the session while Measure mode is on.
    fn measure_stage(&mut self) -> (Option<&mut MeasureSession>, MeasureStage<'_>) {
        let tools = &mut self.tools;
        let (features, dimensions) = (&mut tools.finder.features, &mut tools.measuring.dimensions);
        let stage = MeasureStage::new(&self.data, features, &self.measure, dimensions);
        let session = match &mut tools.on {
            Tool::Measure(session) => Some(session),
            Tool::Select | Tool::Align(_) => None,
        };
        (session, stage)
    }

    /// Measures without a click, whether Measure mode is on and whether the subjects are shown or
    /// not. Nothing is put on the picture. The call waits for the value, which for bodies of many
    /// triangles can take seconds: a host with threads asks a [`Measurer`](crate::measure::Measurer)
    /// of its own on one of them.
    ///
    /// # Errors
    /// Those of [`Measurer::measure`](crate::measure::Measurer::measure).
    pub fn measure_now(&mut self, query: &Query) -> Result<Measurement, MeasureError> {
        let features = &mut self.tools.finder.features;
        (self.tools.measuring.dimensions).measure(&self.data, features, query)
    }

    /// The dimensions on the picture, with values for the scene of the last frame. One that takes long
    /// to measure again is [`MeasureError::Pending`] meanwhile and has [`Annotation::earlier`].
    pub fn annotations(&self) -> &[Annotation] {
        self.tools.measuring.dimensions.all()
    }

    /// Puts a dimension on the picture and gives its number. It waits for the value as
    /// [`Self::measure_now`] does.
    ///
    /// # Errors
    /// Those of [`Measurer::measure`](crate::measure::Measurer::measure). Nothing is added then.
    pub fn annotate(&mut self, query: &Query) -> Result<u64, MeasureError> {
        let measurement = self.measure_now(query)?;
        let dimensions = &mut self.tools.measuring.dimensions;
        Ok(dimensions.add(&self.data, measurement))
    }

    /// Puts back a dimension that was saved, by its [`Annotation::query`], and gives its number. It does not wait:
    /// the value comes with the next frame or a later one. While a part of it is not in the scene it has none and is not drawn,
    /// and it gets its value once the part is there.
    ///
    /// The numbers of the instances are those of this scene. Where revisions are not the host's own
    /// ([`Scene3dData::with_revision`](super::Scene3dData::with_revision)) a part has another one after loading:
    /// call [`Self::rebind_annotations`] then for each part whose geometry is the one that was saved.
    pub fn restore_annotation(&mut self, query: Query) -> u64 {
        self.tools.measuring.dimensions.restore(query)
    }

    /// Says that an instance has the geometry that the dimensions were made for, though its revision is
    /// another, as after loading it again: those that are [`MeasureError::Stale`] for it have their values
    /// again. Tells whether there was one to change.
    pub fn rebind_annotations(&mut self, instance: u32) -> bool {
        let dimensions = &mut self.tools.measuring.dimensions;
        dimensions.rebind(&self.data, instance)
    }

    /// Takes a dimension from the picture. Tells whether there was one.
    pub fn remove_annotation(&mut self, id: u64) -> bool {
        self.tools.measuring.dimensions.remove(id)
    }

    /// Takes all dimensions from the picture.
    pub fn clear_annotations(&mut self) {
        self.tools.measuring.dimensions.clear();
    }

    /// The measurement under way: what was picked, what comes next and the value so far. `None`
    /// while Measure mode is off.
    pub fn measure_state(&self) -> Option<MeasureState> {
        match &self.tools.on {
            Tool::Measure(session) => Some(session.state(&self.measure)),
            Tool::Select | Tool::Align(_) => None,
        }
    }

    /// Picks a subject, as a click on it does, also one that is hidden. With enough of them the
    /// dimension is put on the picture and its number returned. Its value is
    /// [`MeasureError::Pending`] for some frames when it takes long. For an area each face is added, and
    /// one that was picked before is taken out again, until [`Self::finish_measuring`].
    ///
    /// # Errors
    /// [`MeasureError::Off`] and those of [`Measurer::measure`](crate::measure::Measurer::measure).
    /// What was picked before stays.
    pub fn measure_pick(&mut self, subject: Subject) -> Result<Option<u64>, MeasureError> {
        let (session, mut stage) = self.measure_stage();
        let session = session.ok_or(MeasureError::Off)?;
        session.pick(&mut stage, subject)
    }

    /// Ends the choice of faces and puts their area on the picture.
    ///
    /// # Errors
    /// [`MeasureError::Off`], [`MeasureError::Count`] when too little was picked, and those of
    /// [`Measurer::measure`](crate::measure::Measurer::measure).
    pub fn finish_measuring(&mut self) -> Result<u64, MeasureError> {
        let (session, mut stage) = self.measure_stage();
        let session = session.ok_or(MeasureError::Off)?;
        session.finish(&mut stage)
    }

    /// Drops the picks, as Escape does. The dimensions stay. Tells whether there were any picks.
    pub fn cancel_measuring(&mut self) -> bool {
        let (session, _) = self.measure_stage();
        session.is_some_and(MeasureSession::cancel)
    }

    /// What a click at a point of the last frame would pick, with the quantity and the filter of
    /// [`Self::measure`]. Only what is shown is found. Works with Measure mode off too.
    ///
    /// # Errors
    /// Why the surface there has nothing to pick. [`MeasureError::Pending`] while the faces and edges
    /// of a large part are looked for, which goes on in each frame of the view in which this is asked.
    pub fn subject_at(&mut self, at: Pos2) -> Result<Option<Subject>, MeasureError> {
        let Some((rect, shown)) = self.last_at(at) else {
            return Ok(None);
        };
        self.subject_under(rect, &shown, at).0
    }

    /// Brings picks and dimensions up to date with the scene and the settings.
    pub(super) fn sort_out(&mut self) {
        let (session, mut stage) = self.measure_stage();
        stage.refresh(session);
    }

    fn subject_under(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Pick {
        let (filter, features) = suited(self.measure.filter, self.measure.quantity);
        let has_corners =
            (self.measure.filter, self.measure.quantity) == (PickFilter::Auto, Quantity::Clearance);
        let key = (self.solid_key(rect, shown, at), filter, has_corners);
        // Also when the answer is remembered: a part that was too large for it may still be wanted.
        self.tools.finder.keep_on();
        if let Some(found) = self.tools.measuring.last.get(&key) {
            return found;
        }
        let mut surface = None;
        let found = match filter {
            PickFilter::Points => self.point_under(rect, shown, at, &mut surface),
            PickFilter::Bodies => Ok(self.body_under(rect, shown, at)),
            PickFilter::Axes => (self.feature_under(rect, shown, at, features))
                .map(|f| {
                    let has_axis = |f: &Feature| !matches!(f.shape, Shape::Plane { .. });
                    f.filter(has_axis).map(|f| Subject::Axis(f.id))
                })
                .map_err(MeasureError::from),
            _ => (self.feature_under(rect, shown, at, features))
                .map(|f| {
                    let feature = f?;
                    let corner = (has_corners)
                        .then(|| self.corner_near(rect, shown, &feature, at))
                        .flatten();
                    Some(corner.map_or(Subject::Feature(feature.id), |spot| {
                        Subject::Spot(feature.id, spot)
                    }))
                })
                .map_err(MeasureError::from),
        };
        if found == Err(MeasureError::Pending) {
            return (found, None);
        }
        self.tools.measuring.last.put(key, (found, surface))
    }

    /// The end of a straight edge that is meant by a point of the screen, if it can be seen there. An
    /// edge that is short on the screen keeps its middle half for itself.
    fn corner_near(
        &mut self,
        rect: Rect,
        shown: &Filter,
        edge: &Feature,
        at: Pos2,
    ) -> Option<Spot> {
        let Shape::Line { from, to } = edge.shape else {
            return None;
        };
        // An end behind the eye does not take the other one away.
        let [a, b] = self.project_segment([from, to])?;
        let reach = SPOT_REACH.min(a.distance(b) / 4.0);
        self.spot_near(rect, shown, edge, at, (reach, &[Spot::Start, Spot::End]))
    }

    /// The nearest of some places of an edge that is within reach of a point of the screen and can be
    /// seen.
    fn spot_near(
        &mut self,
        rect: Rect,
        shown: &Filter,
        edge: &Feature,
        at: Pos2,
        (reach, spots): (f32, &[Spot]),
    ) -> Option<Spot> {
        let near = spots.iter().filter_map(|spot| {
            let place = spot.of(&edge.shape)?;
            let far = self.seen(place)?.distance(at);
            (far <= reach).then_some((far, *spot, place))
        });
        let (_, spot, place) = near.min_by(|a, b| a.0.total_cmp(&b.0))?;
        self.is_place_seen(rect, shown, edge.id, place)
            .then_some(spot)
    }

    fn body_under(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Subject> {
        let mesh = self.solid(rect, shown, at)?.mesh?;
        let mut own = self.data.meshes.iter().map(|m| m.id);
        let part = match mesh.component {
            Some(component) => BodyPart::Component(component),
            None if own.any(|id| id.instance == mesh.instance && id.component.is_some()) => {
                BodyPart::Board
            }
            None => BodyPart::Whole,
        };
        BodyId::part(&self.data, mesh.instance, part).map(Subject::Body)
    }

    /// A place of an edge that is near, or the point of the surface.
    fn point_under(
        &mut self,
        rect: Rect,
        shown: &Filter,
        at: Pos2,
        surface: &mut Option<FeatureId>,
    ) -> Found {
        let edge = self.feature_under(rect, shown, at, FeatureFilter::Edges)?;
        if let Some(edge) = edge {
            if matches!(edge.shape, Shape::Circle { .. }) {
                return Ok(Some(Subject::Spot(edge.id, Spot::Center)));
            }
            let spots = [Spot::Start, Spot::End, Spot::Middle];
            if let Some(spot) = self.spot_near(rect, shown, &edge, at, (SPOT_REACH, &spots)) {
                return Ok(Some(Subject::Spot(edge.id, spot)));
            }
            if let Some(on) = self.place_on(&edge, at) {
                *surface = Some(edge.id);
                return self.anchored(edge.id.mesh, on, *surface, false);
            }
        }
        let Some(hit) = self.solid(rect, shown, at) else {
            return Ok(None);
        };
        let Some(mesh) = hit.mesh else {
            return Ok(None);
        };
        let face = self.feature_under(rect, shown, at, FeatureFilter::Faces);
        if let Err(AssemblyError::Pending) = face {
            return Err(MeasureError::Pending);
        }
        *surface = face.ok().flatten().map(|f| f.id);
        self.anchored(mesh, hit.world, *surface, !hit.cut_face)
    }

    /// A point of the scene fixed to the instance of a mesh. It is on a feature, or else on the surface of
    /// the mesh or on a cut through it.
    fn anchored(&mut self, mesh: MeshId, at: V3, on: Option<FeatureId>, is_surface: bool) -> Found {
        let (_, mut stage) = self.measure_stage();
        if on.is_some_and(|id| !stage.knows_slack(id)) {
            return Err(MeasureError::Pending);
        }
        let (measurer, data, features) = (stage.dimensions.measurer(), stage.scene, stage.features);
        let slack = on.and_then(|id| measurer.slack(data, features, id));
        let slack = slack.or_else(|| {
            let mesh = data.mesh(mesh).filter(|_| is_surface)?;
            Some(measurer.mesh_slack(data, features, mesh))
        });
        // The rounding of single precision where it is in the scene, brought into the instance.
        let largest = at.iter().fold(1.0_f64, |m, v| m.max(v.abs()));
        let back = data.instance_transform(mesh.instance).inverse();
        let rounded = largest * 4.0 * f64::from(f32::EPSILON) * stretch(&back);
        let anchor = Anchor::new(data, mesh.instance, at);
        Ok(anchor.map(|anchor| {
            Subject::Point(Anchor {
                tolerance: slack.unwrap_or(0.0).max(rounded),
                ..anchor
            })
        }))
    }

    /// The place of an edge nearest to a point of the screen.
    fn place_on(&mut self, edge: &Feature, at: Pos2) -> Option<V3> {
        let drawn = self.drawn(edge.id);
        let place = self.data.instance_transform(edge.id.mesh.instance);
        let places = drawn
            .lines
            .iter()
            .filter_map(|l| self.nearest_on(l, &place, at));
        let nearest = places.min_by(|a, b| a.0.total_cmp(&b.0));
        nearest.map(|(_, on)| on)
    }

    /// What the pointer and Enter do in Measure mode, once the camera is where it is in this frame.
    pub(super) fn measure_pointer(&mut self, pass: &Pass<'_>) {
        let (ui, response) = (pass.ui, &pass.response);
        let has_picks = matches!(&self.tools.on, Tool::Measure(session) if session.has_picks());
        if has_picks
            && self.measure.quantity == Quantity::Area
            && response.has_focus()
            && !ui.ctx().text_edit_focused()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            let done = self.finish_measuring();
            self.tools.measuring.dimensions.tell(done.map(Some));
        }
        let clicks = &mut self.tools.measuring.clicks;
        let clicked = (pass.clicked_at()).filter(|at| clicks.take(*at, response));
        let at = pass.resting_at();
        self.tools.measuring.pointer = at;
        let (found, surface) = clicked.or(at).map_or((Ok(None), None), |p| {
            self.subject_under(pass.rect, &pass.filter, p)
        });
        if clicked.is_some() && matches!(found, Ok(None) | Err(MeasureError::Pending)) {
            self.tools.measuring.clicks.forget();
        }
        let (Some(session), mut stage) = self.measure_stage() else {
            return;
        };
        // One beside everything means nothing.
        if let Some(found) = found.transpose().filter(|_| clicked.is_some()) {
            session.click_on(&mut stage, found, surface);
        }
        session.hover(&mut stage, found);
    }

    fn shows_dimension(&self, query: &Query) -> bool {
        query.subjects.iter().all(|s| self.shows_subject(s))
    }

    /// Draws the dimensions, the picks and the value under way over the scene, and all their texts over all
    /// their lines.
    pub(super) fn paint_measurements(&mut self, painter: &Painter, rect: Rect) {
        let mut labels = Labels::default();
        self.paint_measured(painter, rect, &mut labels);
        for plate in labels.plates {
            plate.paint(painter);
        }
    }

    fn paint_measured(&mut self, painter: &Painter, rect: Rect, labels: &mut Labels) {
        let look = self.look;
        for annotation in self.annotations() {
            // Between parts of which one is hidden it would end in nothing.
            if !self.shows_dimension(&annotation.query) {
                continue;
            }
            match (&annotation.result, &annotation.earlier) {
                (Ok(measurement), _) => {
                    self.paint_dimension(painter, rect, measurement, look.dimension, labels);
                }
                (Err(MeasureError::Pending), Some(earlier)) => {
                    self.paint_earlier(painter, rect, earlier, labels);
                }
                (Err(_), _) => {}
            }
        }
        let Tool::Measure(session) = &self.tools.on else {
            return;
        };
        let under_way = session.picture(self.annotations());
        let (picks, hovered) = (under_way.picks.to_vec(), under_way.hovered);
        let preview = under_way.preview.map(Result::<&_, _>::cloned);
        let radius = under_way.radius.cloned();
        let mut all_shown = true;
        for pick in &picks {
            if self.shows_subject(pick) {
                self.paint_subject(painter, pick, look.picked);
            } else {
                all_shown = false;
            }
        }
        if let Some(radius) = radius
            && self.shows_dimension(&radius.query)
        {
            self.paint_dimension(painter, rect, &radius, look.picked, labels);
        }
        if let Some(hovered) = hovered {
            self.paint_subject(painter, &hovered, look.hovered);
        }
        if !all_shown {
            return;
        }
        match (preview, self.tools.measuring.pointer) {
            (Some(Ok(measurement)), _) => {
                self.paint_dimension(painter, rect, &measurement, look.hovered, labels);
            }
            (Some(Err(MeasureError::Pending)), Some(at)) => {
                write(
                    painter,
                    &look,
                    at,
                    look.word(SceneWord::Pending).into(),
                    look.hovered,
                    labels,
                );
            }
            (Some(Err(_)) | None, _) => {}
        }
    }

    /// A dimension that something large has moved away from: where and what it was, and that this is not
    /// what it is now.
    fn paint_earlier(
        &self,
        painter: &Painter,
        rect: Rect,
        earlier: &Measurement,
        labels: &mut Labels,
    ) {
        let look = &self.look;
        let color = look.dimension.gamma_multiply(0.45);
        let at = self.paint_lines(painter, rect, earlier, color);
        if let Some(at) = at.and_then(|p| self.seen(p)) {
            let [was, pending] = [SceneWord::Earlier, SceneWord::Pending].map(|w| look.word(w));
            let text = format!("{was} {}\n{pending}", earlier.text(self.unit));
            write(painter, look, at, text, color, labels);
        }
    }

    fn segment(&self, painter: &Painter, a: V3, b: V3, width: f32, color: Color32) {
        if let Some([a, b]) = self.project_segment([a, b]) {
            painter.line_segment([a, b], Stroke::new(width + 2.0, self.look.under(200)));
            painter.line_segment([a, b], Stroke::new(width, color));
        }
    }

    fn dot(&self, painter: &Painter, p: V3, color: Color32) {
        if let Some(at) = self.seen(p) {
            painter.circle(at, 4.0, color, Stroke::new(1.5, self.look.under(200)));
        }
    }

    fn paint_subject(&mut self, painter: &Painter, subject: &Subject, color: Color32) {
        match subject {
            Subject::Point(anchor) => {
                let place = self.data.instance_transform(anchor.instance);
                self.dot(painter, place.point(anchor.at), color);
            }
            Subject::Feature(id) | Subject::Axis(id) | Subject::Spot(id, _) => {
                let Ok(feature) = self.feature(*id) else {
                    return;
                };
                self.paint_feature(painter, &feature, color);
                let round = feature.shape.axis().zip(feature.shape.radius());
                if let (Subject::Axis(_), Some(((point, axis), radius))) = (subject, round) {
                    let reach = scaled(axis, radius * 3.0);
                    let ends = (sub(point, reach), add(point, reach));
                    self.segment(painter, ends.0, ends.1, 1.5, color);
                    return;
                }
                let spot = match subject {
                    Subject::Spot(_, spot) => spot.of(&feature.shape),
                    _ => None,
                };
                if let Some(spot) = spot {
                    self.dot(painter, spot, color);
                }
            }
            Subject::Body(body) => {
                let around = joined(body.meshes(&self.data).map(|m| &m.bounds));
                if around.0[0] > around.1[0] {
                    return;
                }
                let (low, high) = (around.0.map(f64::from), around.1.map(f64::from));
                for [a, b] in box_lines(|p| p, low, high) {
                    self.segment(painter, a, b, 1.0, color);
                }
            }
            _ => {}
        }
    }

    fn paint_dimension(
        &self,
        painter: &Painter,
        rect: Rect,
        measurement: &Measurement,
        color: Color32,
        labels: &mut Labels,
    ) {
        let (look, unit) = (&self.look, self.unit);
        let mut text = measurement.text(unit);
        if let Detail::Length { touches, round, .. } = &measurement.detail {
            // Along one direction the parts say nothing more.
            let has_parts = !matches!(measurement.query.quantity, Quantity::Along(_));
            if *touches {
                text = format!("{text}\n{}", look.word(SceneWord::Touching));
            } else if let Some(parts) = measurement.components_text(unit).filter(|_| has_parts) {
                text = format!("{text}\n{parts}");
            }
            if let Some(round) = round {
                let kind = look.word(SceneWord::Round(round.kind));
                text = format!("{text}\n{kind} {}", round.value_text(unit));
            }
        }
        if let Some(radius) = measurement.radius_text(unit) {
            text = format!("{text}\n{radius}");
        }
        let at = self.paint_lines(painter, rect, measurement, color);
        if let Some(at) = at.and_then(|p| self.seen(p)) {
            write(painter, look, at, text, color, labels);
        }
    }

    /// The lines of a dimension. Gives the place for the text, when one of them is in the picture.
    fn paint_lines(
        &self,
        painter: &Painter,
        rect: Rect,
        measurement: &Measurement,
        color: Color32,
    ) -> Option<V3> {
        let line = |a: V3, b: V3, width: f32| {
            self.segment(painter, a, b, width, color);
            self.dot(painter, a, color);
            self.dot(painter, b, color);
            // The middle of what is in the picture: an end may be behind the eye.
            let (_, [from, to]) = self.project_part([a, b])?;
            Some(lerp(a, b, f64::midpoint(from, to)))
        };
        match &measurement.detail {
            Detail::Length {
                from, to, round, ..
            } => {
                let at = line(*from, *to, 1.8);
                if let Some(round) = round {
                    line(round.from, round.to, 0.8);
                }
                at
            }
            Detail::Angle {
                from,
                corner: Some(corner),
                to,
                ..
            } => self.paint_arc(painter, rect, [*from, *corner, *to], color),
            Detail::Angle {
                from,
                corner: None,
                to,
                ..
            } => line(*from, *to, 1.8),
            Detail::Radius { center, rim, .. } => line(*center, *rim, 1.8),
            Detail::Area { places, .. } => {
                for p in places {
                    self.dot(painter, *p, color);
                }
                places.first().copied()
            }
            _ => None,
        }
    }

    /// The two sides of an angle and the arc between them, as large on the screen at any zoom. Gives
    /// the place for the text.
    fn paint_arc(
        &self,
        painter: &Painter,
        rect: Rect,
        [a, corner, b]: [V3; 3],
        color: Color32,
    ) -> Option<V3> {
        self.segment(painter, corner, a, 1.4, color);
        self.segment(painter, corner, b, 1.4, color);
        let (grain, _) = self.grain_at(rect, corner)?;
        let reach = length(sub(a, corner)).min(length(sub(b, corner)));
        let radius = (grain * ARC).min(reach);
        let u = unit(sub(a, corner))?;
        let to = unit(sub(b, corner))?;
        let v = unit(sub(to, scaled(u, dot(to, u))))?;
        let whole = length(cross(u, to)).atan2(dot(u, to));
        let on = |t: f64| {
            let (sine, cosine) = (whole * t).sin_cos();
            add(
                corner,
                scaled(add(scaled(u, cosine), scaled(v, sine)), radius),
            )
        };
        for i in 0..24 {
            let step = |i: i32| on(f64::from(i) / 24.0);
            self.segment(painter, step(i), step(i + 1), 1.8, color);
        }
        Some(on(0.5))
    }
}

/// The texts beside dimensions. They are drawn after the last line, which would strike through them.
#[derive(Default)]
struct Labels {
    plates: Vec<Plate>,
    /// Where they are.
    taken: Vec<Rect>,
}

/// Adds text on a plate beside a point, within the view and clear of the labels before it.
fn write(
    painter: &Painter,
    look: &Scene3dLook,
    at: Pos2,
    text: String,
    color: Color32,
    labels: &mut Labels,
) {
    let (text, beside) = ((text, look.text_size), at + vec2(10.0, -8.0));
    let plate = Plate::new(painter, text, look.plate(), Align2::LEFT_BOTTOM, beside)
        .clear_of(&mut labels.taken, painter.clip_rect())
        .edged(color);
    labels.plates.push(plate);
}
