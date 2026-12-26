//! Measure mode: what the pointer picks, the value that is shown before it is taken, and the
//! dimensions that stay on the picture.

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};
use egui::{Color32, FontId, Key, Modifiers, Painter, Pos2, Rect, Response, Stroke, Ui, vec2};

use super::edit::FeatureFilter;
use super::gizmo::box_lines;
use super::instance::joined;
use super::{Filter, MeshId, PickKey, Remembered, Scene3dView};
use crate::assembly::{Feature, FeatureId, LengthUnit, Shape};
use crate::measure::{
    Anchor, BodyId, BodyPart, Detail, MeasureError, Measurement, Measurer, Quantity, Query, Spot,
    Subject, stretch,
};

/// How near to the end or the middle of an edge a pick takes that place, in points.
const SPOT_REACH: f32 = 12.0;
/// Radius of the arc of an angle, in points.
const ARC: f64 = 46.0;

const DIMENSION: Color32 = Color32::from_rgb(0xff, 0xd1, 0x66);
const PREVIEW: Color32 = Color32::from_rgb(0xff, 0xf0, 0x8a);
const PICKED: Color32 = Color32::from_rgb(0x36, 0xd6, 0xe7);
const GROUND: Color32 = Color32::from_black_alpha(200);

/// What the pointer finds in Measure mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[non_exhaustive]
pub enum PickFilter {
    /// What suits the quantity: points for distances, faces for areas, corners, edges and faces for
    /// clearances, edges and faces else.
    #[default]
    Auto,
    /// Ends and middles of straight edges, middles of round ones, and places on a surface.
    Points,
    /// Edges.
    Edges,
    /// Faces.
    Faces,
    /// The endless line along a straight edge, or through the middle of a round edge or wall.
    Axes,
    /// Whole bodies: a component, a board or a part.
    Bodies,
}

/// What Measure mode measures. A host may change it at any time; picks that do not suit another
/// quantity are dropped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasureSettings {
    /// What is measured next.
    pub quantity: Quantity,
    /// What the pointer finds.
    pub filter: PickFilter,
    /// The unit of what is written on the screen. Values are always in millimetres and degrees.
    pub unit: LengthUnit,
}

impl Default for MeasureSettings {
    fn default() -> Self {
        Self {
            quantity: Quantity::Distance,
            filter: PickFilter::Auto,
            unit: LengthUnit::Mm,
        }
    }
}

/// What happened in Measure mode.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MeasureEvent {
    /// A click picked this. Picks a host makes itself are not told back to it.
    Picked(Subject),
    /// A click or a scene that changed left something out. Earlier picks that still hold stay.
    Refused(MeasureError),
    /// Enough was picked. The dimension stays on the picture and the next picks begin another one.
    Measured {
        /// [`Annotation::id`].
        id: u64,
        /// The value.
        measurement: Measurement,
    },
    /// Escape dropped the picks.
    Cancelled,
}

/// A dimension on the picture. It follows the instances it measures.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Annotation {
    /// Names it in this view.
    pub id: u64,
    /// What it measures. A host that keeps dimensions saves this.
    pub query: Query,
    /// The value in the scene as it is now, or why there is none any more.
    pub result: Result<Measurement, MeasureError>,
}

/// The measurement under way.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MeasureState {
    /// What was picked, in order.
    pub picks: Vec<Subject>,
    /// What a click at the pointer would pick.
    pub hovered: Option<Subject>,
    /// The value with what is under the pointer, or of the faces picked so far.
    pub preview: Option<Measurement>,
    /// Why the last pick was refused, or why what is under the pointer cannot be picked.
    pub problem: Option<MeasureError>,
    /// What to do next, for a person.
    pub prompt: &'static str,
}

#[derive(Debug, Default)]
struct Session {
    quantity: Option<Quantity>,
    picks: Vec<Subject>,
    hovered: Option<Subject>,
    /// Of what is under the pointer.
    problem: Option<MeasureError>,
    /// Of the last pick, until the next one.
    refused: Option<MeasureError>,
    preview: Option<(Query, u64, Result<Measurement, MeasureError>)>,
}

type Found = Result<Option<Subject>, MeasureError>;

/// How near two clicks are to be a double click, in points.
const SAME_PLACE: f32 = 6.0;

/// The state of measuring. The dimensions stay when Measure mode is turned off.
#[derive(Default)]
pub(super) struct Measuring {
    measurer: Measurer,
    session: Option<Session>,
    annotations: Vec<Annotation>,
    last_id: u64,
    /// The generation of the scene that the annotations were worked out for.
    known_for: Option<u64>,
    last: Remembered<(PickKey, PickFilter, bool), Found>,
    /// Where the last click was.
    clicked: Option<Pos2>,
    pub events: Vec<MeasureEvent>,
}

impl Measuring {
    /// Everything that was measured or found is asked for again: the names of features stay, and what
    /// they name is another shape.
    pub fn features_changed(&mut self) {
        self.known_for = None;
        self.last.forget();
        if let Some(session) = &mut self.session {
            session.preview = None;
        }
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
    }
}

fn prompt(quantity: Quantity, picks: usize) -> &'static str {
    match (quantity, picks) {
        (Quantity::Distance, 0) => "Pick the first point",
        (Quantity::Distance, _) => "Pick the second point",
        (Quantity::Along(_), 0) => "Pick where the distance begins",
        (Quantity::Along(_), _) => "Pick where the distance ends",
        (Quantity::Clearance, 0) => "Pick a corner, an edge or a face",
        (Quantity::Clearance, _) => "Pick what to measure to",
        (Quantity::Angle, 0) => "Pick a straight edge, a flat face or an axis",
        (Quantity::Angle, _) => "Pick the other side of the angle",
        (Quantity::Radius, _) => "Pick a round edge or wall",
        (Quantity::Area, 0) => "Pick a face",
        (Quantity::Area, _) => "Pick more faces, or press Enter to finish",
    }
}

impl Scene3dView {
    /// Turns Measure mode on or off. It is off at first, and clicks then do what they did. While it
    /// is on they pick what [`Self::measure`] asks for and select nothing. The camera moves as
    /// always, and handles and alignments of assembly editing come first. Turning it off drops the
    /// picks and keeps the dimensions.
    pub fn set_measuring(&mut self, on: bool) {
        if !on {
            self.measuring.session = None;
        } else if self.measuring.session.is_none() {
            self.measuring.session = Some(Session::default());
        }
    }

    /// Whether Measure mode is on.
    pub fn is_measuring(&self) -> bool {
        self.measuring.session.is_some()
    }

    /// Measures without a click, whether Measure mode is on and whether the subjects are shown or
    /// not. Nothing is put on the picture.
    ///
    /// # Errors
    /// Those of [`Measurer::measure`].
    pub fn measure_now(&mut self, query: &Query) -> Result<Measurement, MeasureError> {
        let features = &mut self.finder.features;
        (self.measuring.measurer).measure(&self.data, features, query)
    }

    /// The dimensions on the picture, with values for the scene of the last frame.
    pub fn annotations(&self) -> &[Annotation] {
        &self.measuring.annotations
    }

    /// Puts a dimension on the picture and gives its number.
    ///
    /// # Errors
    /// Those of [`Measurer::measure`]. Nothing is added then.
    pub fn annotate(&mut self, query: &Query) -> Result<u64, MeasureError> {
        let measurement = self.measure_now(query)?;
        Ok(self.keep(measurement))
    }

    fn keep(&mut self, measurement: Measurement) -> u64 {
        self.measuring.last_id += 1;
        let id = self.measuring.last_id;
        self.measuring.annotations.push(Annotation {
            id,
            query: measurement.query.clone(),
            result: Ok(measurement),
        });
        id
    }

    /// Takes a dimension from the picture. Tells whether there was one.
    pub fn remove_annotation(&mut self, id: u64) -> bool {
        let before = self.measuring.annotations.len();
        self.measuring.annotations.retain(|a| a.id != id);
        self.measuring.annotations.len() != before
    }

    /// Takes all dimensions from the picture.
    pub fn clear_annotations(&mut self) {
        self.measuring.annotations.clear();
    }

    /// The measurement under way: what was picked, what comes next and the value so far. `None`
    /// while Measure mode is off.
    pub fn measure_state(&self) -> Option<MeasureState> {
        let session = self.measuring.session.as_ref()?;
        let preview = session
            .preview
            .as_ref()
            .and_then(|(_, _, r)| r.as_ref().ok());
        Some(MeasureState {
            picks: session.picks.clone(),
            hovered: session.hovered,
            preview: preview.cloned(),
            problem: session.problem.or(session.refused),
            prompt: prompt(self.measure.quantity, session.picks.len()),
        })
    }

    /// Picks a subject, as a click on it does, also one that is hidden. With enough of them the
    /// dimension is put on the picture and its number returned. For an area each face is added, and
    /// one that was picked before is taken out again, until [`Self::finish_measuring`].
    ///
    /// # Errors
    /// [`MeasureError::Off`] and those of [`Measurer::measure`]. What was picked before stays.
    pub fn measure_pick(&mut self, subject: Subject) -> Result<Option<u64>, MeasureError> {
        self.sort_out();
        let picked = self.try_pick_subject(subject);
        if let Some(session) = &mut self.measuring.session {
            session.refused = picked.as_ref().err().copied();
        }
        picked
    }

    fn try_pick_subject(&mut self, subject: Subject) -> Result<Option<u64>, MeasureError> {
        let quantity = self.measure.quantity;
        let picks = match &mut self.measuring.session {
            None => return Err(MeasureError::Off),
            Some(session) => &mut session.picks,
        };
        if quantity == Quantity::Area {
            let before = picks.len();
            picks.retain(|p| *p != subject);
            if picks.len() == before {
                self.accepts(&subject)?;
                self.push(subject);
            }
            return Ok(None);
        }
        let mut subjects = picks.clone();
        self.accepts(&subject)?;
        subjects.push(subject);
        if subjects.len() < quantity.subjects().0 {
            self.push(subject);
            return Ok(None);
        }
        let id = self.annotate(&Query::new(quantity, subjects))?;
        self.drop_picks();
        Ok(Some(id))
    }

    fn push(&mut self, subject: Subject) {
        if let Some(session) = &mut self.measuring.session {
            session.picks.push(subject);
        }
    }

    fn drop_picks(&mut self) {
        if let Some(session) = &mut self.measuring.session {
            session.picks.clear();
            session.preview = None;
            session.refused = None;
        }
    }

    fn accepts(&mut self, subject: &Subject) -> Result<(), MeasureError> {
        let (quantity, features) = (self.measure.quantity, &mut self.finder.features);
        (self.measuring.measurer).accepts(&self.data, features, quantity, subject)
    }

    /// Ends the choice of faces and puts their area on the picture.
    ///
    /// # Errors
    /// [`MeasureError::Off`], [`MeasureError::Count`] when too little was picked, and those of
    /// [`Measurer::measure`].
    pub fn finish_measuring(&mut self) -> Result<u64, MeasureError> {
        self.sort_out();
        let session = self.measuring.session.as_ref().ok_or(MeasureError::Off)?;
        let query = Query::new(self.measure.quantity, session.picks.iter().copied());
        let id = self.annotate(&query)?;
        self.drop_picks();
        Ok(id)
    }

    /// Drops the picks, as Escape does. The dimensions stay. Tells whether there were any picks.
    pub fn cancel_measuring(&mut self) -> bool {
        let session = self.measuring.session.as_ref();
        let had_some = session.is_some_and(|s| !s.picks.is_empty());
        self.drop_picks();
        had_some
    }

    /// What a click at a point of the last frame would pick, with the quantity and the filter of
    /// [`Self::measure`]. Only what is shown is found. Works with Measure mode off too.
    ///
    /// # Errors
    /// Why the surface there has nothing to pick.
    pub fn subject_at(&mut self, at: Pos2) -> Result<Option<Subject>, MeasureError> {
        let (rect, _) = self.last;
        if !rect.contains(at) {
            return Ok(None);
        }
        let shown = self.filter();
        self.subject_under(rect, &shown, at)
    }

    /// Brings picks and dimensions up to date with the scene and the settings.
    pub(super) fn sort_out(&mut self) {
        let quantity = self.measure.quantity;
        let generation = self.data.generation;
        let is_new_scene = self.measuring.known_for != Some(generation);
        if is_new_scene {
            self.measuring.known_for = Some(generation);
            self.measuring.measurer.retain(&self.data);
            let mut all = std::mem::take(&mut self.measuring.annotations);
            for annotation in &mut all {
                annotation.result = self.measure_now(&annotation.query);
            }
            self.measuring.annotations = all;
        }
        let measuring = &mut self.measuring;
        let dimensions = measuring.annotations.iter().flat_map(|a| &a.query.subjects);
        let picks = measuring.session.iter().flat_map(|s| &s.picks);
        let held = dimensions.chain(picks);
        (measuring.measurer).trim(&self.data, &mut self.finder.features, held);
        let Some(session) = &mut self.measuring.session else {
            return;
        };
        let is_other = session.quantity != Some(quantity);
        session.quantity = Some(quantity);
        if !is_other && !is_new_scene || session.picks.is_empty() {
            return;
        }
        let picks = std::mem::take(&mut session.picks);
        let mut problem = None;
        for pick in picks.into_iter().take(quantity.subjects().1) {
            match self.accepts(&pick) {
                Ok(()) => self.push(pick),
                Err(e) => problem = Some(e),
            }
        }
        if let (Some(problem), Some(session)) = (problem, &mut self.measuring.session) {
            session.refused = Some(problem);
            self.measuring.events.push(MeasureEvent::Refused(problem));
        }
        let is_complete = (self.measuring.session.as_ref())
            .is_some_and(|s| quantity != Quantity::Area && s.picks.len() >= quantity.subjects().0);
        if is_complete {
            // A choice of faces does not become a radius on its own.
            self.drop_picks();
        }
    }

    fn subject_under(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Found {
        let (filter, features) = suited(self.measure.filter, self.measure.quantity);
        let has_corners =
            (self.measure.filter, self.measure.quantity) == (PickFilter::Auto, Quantity::Clearance);
        let key = (self.solid_key(rect, shown, at), filter, has_corners);
        if let Some(found) = self.measuring.last.get(&key) {
            return found;
        }
        let found = match filter {
            PickFilter::Points => self.point_under(rect, shown, at),
            PickFilter::Bodies => Ok(self.body_under(rect, shown, at)),
            PickFilter::Axes => (self.feature_under(rect, shown, at, features))
                .map(|f| {
                    let has_axis = |f: &Feature| !matches!(f.shape, Shape::Plane { .. });
                    f.filter(has_axis).map(|f| Subject::Axis(f.id))
                })
                .map_err(MeasureError::from),
            PickFilter::Auto | PickFilter::Edges | PickFilter::Faces => (self
                .feature_under(rect, shown, at, features))
            .map(|f| {
                let feature = f?;
                let corner = if has_corners {
                    self.corner_near(&feature, at)
                } else {
                    None
                };
                Some(corner.map_or(Subject::Feature(feature.id), |spot| {
                    Subject::Spot(feature.id, spot)
                }))
            })
            .map_err(MeasureError::from),
        };
        self.measuring.last.put(key, found)
    }

    /// The end of a straight edge that is meant by a point of the screen. An edge that is short on the
    /// screen keeps its middle half for itself.
    fn corner_near(&self, edge: &Feature, at: Pos2) -> Option<Spot> {
        let [from, to] =
            [Spot::Start, Spot::End].map(|s| s.of(&edge.shape).and_then(|p| self.seen(p)));
        let (from, to) = (from?, to?);
        let reach = SPOT_REACH.min(from.distance(to) / 4.0);
        let (far, spot) = if from.distance(at) <= to.distance(at) {
            (from.distance(at), Spot::Start)
        } else {
            (to.distance(at), Spot::End)
        };
        (far <= reach).then_some(spot)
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
    fn point_under(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Found {
        let edge = self.feature_under(rect, shown, at, FeatureFilter::Edges)?;
        if let Some(edge) = edge {
            if matches!(edge.shape, Shape::Circle { .. }) {
                return Ok(Some(Subject::Spot(edge.id, Spot::Center)));
            }
            let spots = [Spot::Start, Spot::End, Spot::Middle];
            let near = spots.into_iter().filter_map(|spot| {
                let far = self.seen(spot.of(&edge.shape)?)?.distance(at);
                (far <= SPOT_REACH).then_some((far, spot))
            });
            if let Some((_, spot)) = near.min_by(|a, b| a.0.total_cmp(&b.0)) {
                return Ok(Some(Subject::Spot(edge.id, spot)));
            }
            if let Some(on) = self.place_on(&edge, at) {
                return Ok(self.anchored(edge.id.mesh, on, Some(edge.id), false));
            }
        }
        let Some(hit) = self.solid(rect, shown, at) else {
            return Ok(None);
        };
        let Some(mesh) = hit.mesh else {
            return Ok(None);
        };
        let face = self.feature_under(rect, shown, at, FeatureFilter::Faces);
        let face = face.ok().flatten().map(|f| f.id);
        Ok(self.anchored(mesh, hit.world, face, !hit.cut_face))
    }

    /// A point of the scene fixed to the instance of a mesh. It is on a feature, or else on the surface of
    /// the mesh or on a cut through it.
    fn anchored(
        &mut self,
        mesh: MeshId,
        at: V3,
        on: Option<FeatureId>,
        is_surface: bool,
    ) -> Option<Subject> {
        let (data, features) = (&self.data, &mut self.finder.features);
        let measurer = &mut self.measuring.measurer;
        let slack = on.and_then(|id| measurer.slack(data, features, id));
        let slack = slack.or_else(|| {
            let mesh = data.mesh(mesh).filter(|_| is_surface)?;
            Some(measurer.mesh_slack(data, features, mesh))
        });
        // The rounding of single precision where it is in the scene, brought into the instance.
        let largest = at.iter().fold(1.0_f64, |m, v| m.max(v.abs()));
        let back = data.instance_transform(mesh.instance).inverse();
        let rounded = largest * 4.0 * f64::from(f32::EPSILON) * stretch(&back);
        let anchor = Anchor::new(data, mesh.instance, at)?;
        Some(Subject::Point(Anchor {
            tolerance: slack.unwrap_or(0.0).max(rounded),
            ..anchor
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

    /// What the pointer and the keys do in Measure mode, once the camera is where it is in this frame.
    pub(super) fn measure_pointer(
        &mut self,
        ui: &Ui,
        rect: Rect,
        shown: &Filter,
        response: &Response,
    ) {
        if !self.is_measuring() || self.is_aligning() {
            return;
        }
        let has_picks = |v: &Self| {
            let session = v.measuring.session.as_ref();
            session.is_some_and(|s| !s.picks.is_empty())
        };
        if has_picks(self) && !ui.ctx().text_edit_focused() {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.cancel_measuring();
                self.measuring.events.push(MeasureEvent::Cancelled);
            } else if self.measure.quantity == Quantity::Area
                && response.has_focus()
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
            {
                let done = self.finish_measuring();
                self.tell(done.map(Some));
            }
        }
        let mut clicked = response
            .interact_pointer_pos()
            .filter(|_| response.clicked());
        if let Some(at) = clicked {
            // The second click of two at one place is none of its own. Two in quick succession at
            // different places pick two things.
            let before = self.measuring.clicked.replace(at);
            let is_same = before.is_some_and(|before| before.distance(at) < SAME_PLACE);
            if response.double_clicked() && is_same {
                clicked = None;
            }
        }
        let at = response.hover_pos().filter(|_| !response.dragged());
        let found = at
            .or(clicked)
            .map_or(Ok(None), |p| self.subject_under(rect, shown, p));
        if clicked.is_some() {
            match found {
                Ok(Some(subject)) => {
                    let picked = self.measure_pick(subject);
                    if picked.is_ok() {
                        self.measuring.events.push(MeasureEvent::Picked(subject));
                    }
                    self.tell(picked);
                }
                Err(problem) => {
                    if let Some(session) = &mut self.measuring.session {
                        session.refused = Some(problem);
                    }
                    self.tell(Err(problem));
                }
                // Beside everything: a click that means nothing.
                Ok(None) => {}
            }
        }
        let usable = match found {
            Ok(Some(subject)) => self.accepts(&subject).map(|()| Some(subject)),
            other => other,
        };
        if let Some(session) = &mut self.measuring.session {
            session.hovered = usable.ok().flatten();
            session.problem = usable.err();
        }
        self.work_out_preview();
    }

    fn tell(&mut self, picked: Result<Option<u64>, MeasureError>) {
        match picked {
            Ok(None) => {}
            Ok(Some(id)) => {
                let done = self.measuring.annotations.iter().find(|a| a.id == id);
                if let Some(Ok(measurement)) = done.map(|a| a.result.clone()) {
                    let event = MeasureEvent::Measured { id, measurement };
                    self.measuring.events.push(event);
                }
            }
            Err(problem) => self.measuring.events.push(MeasureEvent::Refused(problem)),
        }
    }

    /// Works out the value with what is under the pointer.
    fn work_out_preview(&mut self) {
        let Some(session) = &self.measuring.session else {
            return;
        };
        let quantity = self.measure.quantity;
        let mut subjects = session.picks.clone();
        subjects.extend(session.hovered.filter(|h| !subjects.contains(h)));
        let query = Query::new(quantity, subjects);
        let generation = self.data.generation;
        if let Some((last, with, _)) = &session.preview
            && (last, *with) == (&query, generation)
        {
            return;
        }
        let preview = (query.subjects.len() >= quantity.subjects().0).then(|| {
            let result = self.measure_now(&query);
            (query, generation, result)
        });
        if let Some(session) = &mut self.measuring.session {
            session.preview = preview;
        }
    }

    /// Draws the dimensions, the picks and the value under way over the scene.
    pub(super) fn paint_measurements(&mut self, painter: &Painter, rect: Rect) {
        let mut labels = Vec::new();
        let annotations = std::mem::take(&mut self.measuring.annotations);
        for annotation in &annotations {
            if let Ok(measurement) = &annotation.result {
                self.paint_dimension(painter, rect, measurement, DIMENSION, &mut labels);
            }
        }
        self.measuring.annotations = annotations;
        if self.is_aligning() {
            return;
        }
        let Some(session) = &self.measuring.session else {
            return;
        };
        let (picks, hovered) = (session.picks.clone(), session.hovered);
        // Right after the last pick the pointer is still there and would give the same once more.
        let is_drawn = |q: &Query| self.measuring.annotations.iter().any(|a| a.query == *q);
        let preview = session
            .preview
            .as_ref()
            .filter(|(query, _, _)| !is_drawn(query))
            .and_then(|(_, _, r)| r.clone().ok());
        for pick in &picks {
            self.paint_subject(painter, pick, PICKED);
        }
        if let Some(hovered) = hovered.filter(|h| !picks.contains(h)) {
            self.paint_subject(painter, &hovered, PREVIEW);
        }
        if let Some(measurement) = preview {
            self.paint_dimension(painter, rect, &measurement, PREVIEW, &mut labels);
        }
    }

    fn segment(&self, painter: &Painter, a: V3, b: V3, width: f32, color: Color32) {
        if let (Some(a), Some(b)) = (self.seen(a), self.seen(b)) {
            painter.line_segment([a, b], Stroke::new(width + 2.0, GROUND));
            painter.line_segment([a, b], Stroke::new(width, color));
        }
    }

    fn dot(&self, painter: &Painter, p: V3, color: Color32) {
        if let Some(at) = self.seen(p) {
            painter.circle(at, 4.0, color, Stroke::new(1.5, GROUND));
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
                let spot = match (subject, feature.shape) {
                    (Subject::Spot(_, spot), shape) => spot.of(&shape),
                    (
                        Subject::Axis(_),
                        Shape::Circle {
                            center: point,
                            axis,
                            radius,
                        }
                        | Shape::Cylinder {
                            point,
                            axis,
                            radius,
                        },
                    ) => {
                        let reach = scaled(axis, radius * 3.0);
                        let ends = (sub(point, reach), add(point, reach));
                        self.segment(painter, ends.0, ends.1, 1.5, color);
                        return;
                    }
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
        }
    }

    fn paint_dimension(
        &self,
        painter: &Painter,
        rect: Rect,
        measurement: &Measurement,
        color: Color32,
        labels: &mut Vec<Rect>,
    ) {
        let unit = self.measure.unit;
        let mut text = measurement.text(unit);
        let line = |a: V3, b: V3, width: f32| {
            self.segment(painter, a, b, width, color);
            self.dot(painter, a, color);
            self.dot(painter, b, color);
            Some(scaled(add(a, b), 0.5))
        };
        let at = match &measurement.detail {
            Detail::Length {
                from,
                to,
                touches,
                round,
            } => {
                let at = line(*from, *to, 1.8);
                // Along one direction the parts say nothing more.
                let has_parts = !matches!(measurement.query.quantity, Quantity::Along(_));
                if *touches {
                    text += "\ntouching or crossing";
                } else if let Some(parts) = measurement.components_text(unit).filter(|_| has_parts)
                {
                    text = format!("{text}\n{parts}");
                }
                if let Some(round) = round {
                    text = format!("{text}\n{}", round.text(unit));
                    line(round.from, round.to, 0.8);
                }
                at
            }
            Detail::Angle {
                from,
                corner: Some(corner),
                to,
            } => self.paint_arc(painter, rect, [*from, *corner, *to], color),
            Detail::Angle {
                from,
                corner: None,
                to,
            } => line(*from, *to, 1.8),
            Detail::Radius { center, rim } => line(*center, *rim, 1.8),
            Detail::Area { places } => {
                for p in places {
                    self.dot(painter, *p, color);
                }
                places.first().copied()
            }
        };
        if let Some(at) = at.and_then(|p| self.seen(p)) {
            write(painter, rect, at, &text, color, labels);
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

/// Text on a dark ground beside a point, within the view and clear of the labels before it.
fn write(
    painter: &Painter,
    rect: Rect,
    at: Pos2,
    text: &str,
    color: Color32,
    labels: &mut Vec<Rect>,
) {
    let text = painter.layout_no_wrap(text.to_owned(), FontId::proportional(13.0), Color32::WHITE);
    let room = text.size() + vec2(12.0, 8.0);
    let most = (rect.max - room).max(rect.min);
    let place = |at: Pos2| Rect::from_min_size(at.clamp(rect.min, most), room);
    let mut label = place(at + vec2(10.0, -room.y - 8.0));
    for _ in 0..labels.len() {
        let Some(other) = labels.iter().find(|l| l.intersects(label)) else {
            break;
        };
        label = place(label.min + vec2(0.0, other.bottom() + 3.0 - label.top()));
    }
    painter.rect(
        label,
        4.0,
        GROUND,
        Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
    painter.galley(label.min + vec2(6.0, 4.0), text, Color32::WHITE);
    labels.push(label);
}
