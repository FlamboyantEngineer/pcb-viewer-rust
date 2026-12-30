//! Measure mode and the dimensions, without a window: what was picked, what that makes and which values
//! are out of date.

use std::sync::Arc;

use super::desk::{Desk, Stamp};
use super::{
    Annotation, MeasureError, MeasureEvent, MeasurePrompt, MeasureSettings, MeasureState,
    Measurement, Measurer, PickFilter, Quantity, Query, Subject,
};
use crate::assembly::{FeatureId, Features};
use crate::background::Wake;
use crate::scene3d::Scene3dData;

/// What a [`MeasureSession`] works on: the scene, the settings and where the values go.
pub struct MeasureStage<'a> {
    #[doc(hidden)]
    pub scene: &'a Arc<Scene3dData>,
    #[doc(hidden)]
    pub features: &'a mut Features,
    #[doc(hidden)]
    pub settings: &'a MeasureSettings,
    #[doc(hidden)]
    pub dimensions: &'a mut Annotations,
}

impl<'a> MeasureStage<'a> {
    /// `features` and `dimensions` keep what was found and measured, so give the same ones each time. The
    /// settings can be others each time.
    pub fn new(
        scene: &'a Arc<Scene3dData>,
        features: &'a mut Features,
        settings: &'a MeasureSettings,
        dimensions: &'a mut Annotations,
    ) -> Self {
        Self {
            scene,
            features,
            settings,
            dimensions,
        }
    }

    fn accepts(&mut self, subject: &Subject) -> Result<(), MeasureError> {
        let quantity = self.settings.quantity;
        (self.dimensions.desk.measurer).accepts(self.scene, self.features, quantity, subject)
    }

    fn ask(&mut self, query: &Query, stamp: &Stamp) -> Result<Measurement, MeasureError> {
        (self.dimensions.desk).ask(self.scene, self.features, query, stamp)
    }

    /// Brings the dimensions and the picks of the session up to date with the scene and the settings. A
    /// dimension is measured again only when an instance of its subjects is another one or elsewhere.
    #[doc(hidden)]
    pub fn refresh(&mut self, mut session: Option<&mut MeasureSession>) {
        let generation = self.scene.generation();
        let is_new_scene = self.dimensions.known_for != Some(generation);
        if is_new_scene {
            self.dimensions.known_for = Some(generation);
            self.dimensions.desk.measurer.retain(self.scene);
        }
        let failed = (self.dimensions).measure_again((self.scene, self.features), is_new_scene);
        if let Some(session) = session.as_deref_mut().filter(|_| failed.is_some()) {
            session.refuse(failed);
        }
        let Annotations { desk, all, .. } = &mut *self.dimensions;
        let held = all.iter().flat_map(|a| &a.query.subjects);
        let picks = session.iter().flat_map(|s| &s.picks);
        (desk.measurer).trim(self.scene, self.features, held.chain(picks));
        if let Some(session) = session {
            session.check_picks(self, is_new_scene);
            session.size_up(self);
        }
    }

    /// Whether it is known how far a point on a feature may be off. That takes long for a large one.
    #[doc(hidden)]
    pub fn knows_slack(&mut self, id: FeatureId) -> bool {
        // An area needs all that is asked for here.
        let query = Query::new(Quantity::Area, [Subject::Feature(id)]);
        let stamp = Stamp::of(self.scene, &query);
        self.ask(&query, &stamp) != Err(MeasureError::Pending)
    }
}

#[derive(Debug)]
struct Preview {
    query: Query,
    /// The generation of the scene for which `stamp` was last compared.
    generation: u64,
    stamp: Stamp,
    result: Result<Measurement, MeasureError>,
}

impl Preview {
    fn new(stage: &mut MeasureStage<'_>, query: Query) -> Self {
        let stamp = Stamp::of(stage.scene, &query);
        let result = stage.ask(&query, &stamp);
        Self {
            query,
            generation: stage.scene.generation(),
            stamp,
            result,
        }
    }

    /// A pending question must be asked each frame or the desk drops it.
    fn refresh(&mut self, stage: &mut MeasureStage<'_>) {
        let mut ask = self.result == Err(MeasureError::Pending);
        if self.generation != stage.scene.generation() {
            self.generation = stage.scene.generation();
            let stamp = Stamp::of(stage.scene, &self.query);
            ask |= self.stamp != stamp;
            self.stamp = stamp;
        }
        if ask {
            self.result = stage.ask(&self.query, &self.stamp);
        }
    }
}

/// What a dimension was worked out for.
#[derive(Debug)]
struct Made {
    /// `None` when it has to be worked out whatever the scene is.
    stamp: Option<Stamp>,
    /// Whether a click made it whose value is still to be told.
    is_awaited: bool,
}

/// The dimensions of a scene and their values. They follow what they measure and stay when a
/// [`MeasureSession`] ends.
#[derive(Default)]
pub struct Annotations {
    desk: Desk,
    all: Vec<Annotation>,
    /// One for each of `all`.
    made: Vec<Made>,
    last_id: u64,
    /// The generation of the scene that the dimensions were compared with.
    known_for: Option<u64>,
    #[doc(hidden)]
    pub events: Vec<MeasureEvent>,
}

impl std::fmt::Debug for Annotations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(&self.all).finish()
    }
}

impl Annotations {
    /// All of them. The value of one is [`MeasureError::Pending`] while it takes longer than a frame may,
    /// until [`Self::settle`] or a later frame of a view.
    pub fn all(&self) -> &[Annotation] {
        &self.all
    }

    /// Adds one, and gives its number.
    pub fn add(&mut self, scene: &Scene3dData, measurement: Measurement) -> u64 {
        let stamp = Stamp::of(scene, &measurement.query);
        self.push(measurement.query.clone(), Ok(measurement), Some(stamp))
    }

    /// Puts back one that was saved, by its [`Annotation::query`], and gives its number. Its value is
    /// [`MeasureError::Pending`] until [`Self::settle`] or the next frame of a view. Without all of its parts it
    /// has none, and gets it once they are in the scene.
    ///
    /// The instances are those of the scene by their numbers. A part with another revision than the saved one
    /// makes it [`MeasureError::Stale`] until [`Self::rebind`].
    pub fn restore(&mut self, query: Query) -> u64 {
        let id = self.push(query, Err(MeasureError::Pending), None);
        self.known_for = None;
        id
    }

    /// Says that an instance has the geometry that the dimensions were made for, though its revision is
    /// another: all that name it take the one it has now. Call it for the parts of a loaded scene, and for one that
    /// comes later when it is there. Tells whether there was one to change.
    ///
    /// Only the caller knows whether it is so ([`Query::rebound`]).
    pub fn rebind(&mut self, scene: &Scene3dData, instance: u32) -> bool {
        let Some(now) = scene.instance_revision(instance) else {
            return false;
        };
        let mut is_changed = false;
        for (annotation, made) in self.all.iter_mut().zip(&mut self.made) {
            let query = &annotation.query;
            let bound = query.renamed(|of, was| Some((of, if of == instance { now } else { was })));
            if let Some(bound) = bound.filter(|bound| bound != query) {
                annotation.query = bound;
                made.stamp = None;
                is_changed = true;
            }
        }
        if is_changed {
            self.known_for = None;
        }
        is_changed
    }

    fn push(
        &mut self,
        query: Query,
        result: Result<Measurement, MeasureError>,
        stamp: Option<Stamp>,
    ) -> u64 {
        self.last_id += 1;
        self.made.push(Made {
            stamp,
            is_awaited: false,
        });
        self.all.push(Annotation {
            id: self.last_id,
            query,
            result,
            earlier: None,
        });
        self.last_id
    }

    /// Removes one. Tells whether it was there.
    pub fn remove(&mut self, id: u64) -> bool {
        let Some(place) = self.all.iter().position(|a| a.id == id) else {
            return false;
        };
        self.all.remove(place);
        self.made.remove(place);
        true
    }

    /// Removes all.
    pub fn clear(&mut self) {
        self.all.clear();
        self.made.clear();
    }

    /// Brings all of them up to date with a scene, and waits for the values that are pending. A click that
    /// waited for its value has its [`MeasureEvent::Measured`] or [`MeasureEvent::Refused`] then.
    pub fn settle(&mut self, scene: &Arc<Scene3dData>, features: &mut Features) {
        self.measure_again((scene, features), true);
        let mut failed = Vec::new();
        for place in 0..self.all.len() {
            let annotation = &self.all[place];
            if annotation.result == Err(MeasureError::Pending) {
                let result = (self.desk.measurer).measure(scene, features, &annotation.query);
                failed.extend(self.answer(place, result));
            }
        }
        self.refuse(failed);
        // Nothing is asked for any more.
        self.desk.forget();
    }

    /// The value of a query now, however long it takes.
    #[doc(hidden)]
    pub fn measure(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        query: &Query,
    ) -> Result<Measurement, MeasureError> {
        (self.desk.measurer).measure(scene, features, query)
    }

    #[doc(hidden)]
    pub fn measurer(&mut self) -> &mut Measurer {
        &mut self.desk.measurer
    }

    /// The names of features stay, and what they name is another shape: everything that was measured is
    /// asked for again.
    #[doc(hidden)]
    pub fn features_changed(&mut self) {
        self.known_for = None;
        self.desk.forget();
        for made in &mut self.made {
            made.stamp = None;
        }
    }

    /// Begins a frame: takes the values that are ready and goes on with the others, on a thread where there
    /// are threads. [`MeasureSession::refresh`] then puts the values in place. `wake` is called when the thread
    /// has one. A value that is not asked for between two turns, by a refresh or by the pointer, is dropped.
    pub fn turn(&mut self, scene: &Arc<Scene3dData>, features: &mut Features, wake: &Wake) {
        self.desk.turn(scene, features, wake);
    }

    /// Whether the next frame has something to do that no thread does, so that nothing calls for it.
    pub fn wants_frame(&self) -> bool {
        self.desk.wants_frame()
    }

    /// What a [`MeasureSession`] dropped or refused on its own since the last call.
    pub fn take_events(&mut self) -> Vec<MeasureEvent> {
        std::mem::take(&mut self.events)
    }

    /// Measures what is pending or out of date. Gives the reason when the value of a click cannot be had.
    fn measure_again(
        &mut self,
        (scene, features): (&Arc<Scene3dData>, &mut Features),
        is_new_scene: bool,
    ) -> Option<MeasureError> {
        let mut failed = Vec::new();
        for place in 0..self.all.len() {
            let (annotation, made) = (&self.all[place], &mut self.made[place]);
            let is_pending = annotation.result == Err(MeasureError::Pending);
            if !is_new_scene && !is_pending {
                continue;
            }
            let stamp = Stamp::of(scene, &annotation.query);
            if !is_pending && made.stamp.as_ref() == Some(&stamp) {
                continue;
            }
            let result = (self.desk).ask(scene, features, &annotation.query, &stamp);
            made.stamp = Some(stamp);
            failed.extend(self.answer(place, result));
        }
        self.refuse(failed)
    }

    /// Gives a dimension its value and tells a click that waits for it. The number of the dimension and the
    /// reason come back when such a click has to be refused.
    fn answer(
        &mut self,
        place: usize,
        result: Result<Measurement, MeasureError>,
    ) -> Option<(u64, MeasureError)> {
        let (annotation, made) = (&mut self.all[place], &mut self.made[place]);
        let mut refused = None;
        if result == Err(MeasureError::Pending) {
            if annotation.result != result {
                annotation.earlier = annotation.result.clone().ok();
            }
        } else {
            annotation.earlier = None;
            match (&result, std::mem::take(&mut made.is_awaited)) {
                (Ok(measurement), true) => self.events.push(MeasureEvent::Measured {
                    id: annotation.id,
                    measurement: measurement.clone(),
                }),
                (Err(problem), true) => refused = Some((annotation.id, *problem)),
                (_, false) => {}
            }
        }
        annotation.result = result;
        refused
    }

    /// Refuses the clicks that made these dimensions, as it would have been done at once. Gives the last reason.
    fn refuse(&mut self, failed: Vec<(u64, MeasureError)>) -> Option<MeasureError> {
        let last = failed.last().map(|(_, problem)| *problem);
        for (id, problem) in failed {
            self.remove(id);
            self.events.push(MeasureEvent::Refused(problem));
        }
        last
    }

    /// Tells the host what the user completed or could not.
    #[doc(hidden)]
    pub fn tell(&mut self, picked: Result<Option<u64>, MeasureError>) {
        match picked {
            Ok(None) => {}
            Ok(Some(id)) => {
                let mut all = self.all.iter().zip(&mut self.made);
                let Some((annotation, made)) = all.find(|(a, _)| a.id == id) else {
                    return;
                };
                match &annotation.result {
                    Ok(measurement) => self.events.push(MeasureEvent::Measured {
                        id,
                        measurement: measurement.clone(),
                    }),
                    Err(_) => made.is_awaited = true,
                }
            }
            Err(problem) => self.events.push(MeasureEvent::Refused(problem)),
        }
    }
}

/// Measuring one thing after the other. Measure mode of `Scene3dView` is made of
/// these steps, and a program without a window can take them too.
///
/// ```
/// # use std::sync::Arc;
/// # use ecad_scene::Scene3dData;
/// # use ecad_scene::assembly::Features;
/// use ecad_scene::measure::{
///     Annotations, MeasureError, MeasureSession, MeasureSettings, MeasureStage, Quantity, Subject,
/// };
///
/// /// The least distance of two subjects, kept as a dimension.
/// fn clearance(
///     scene: &Arc<Scene3dData>,
///     dimensions: &mut Annotations,
///     subjects: [Subject; 2],
/// ) -> Result<f64, MeasureError> {
///     let mut settings = MeasureSettings::default();
///     settings.quantity = Quantity::Clearance;
///     let mut features = Features::default();
///     let mut stage = MeasureStage::new(scene, &mut features, &settings, dimensions);
///     let mut session = MeasureSession::default();
///     for subject in subjects {
///         session.pick(&mut stage, subject)?;
///     }
///     // Between large bodies the value takes a while.
///     dimensions.settle(scene, &mut features);
///     let last = dimensions.all().last().ok_or(MeasureError::Count)?;
///     Ok(last.result.clone()?.value)
/// }
/// ```
///
/// A window does not wait. In each frame it takes a turn, hands on what the pointer does and brings the
/// dimensions up to date. Its next frame is wanted at once while [`Annotations::wants_frame`], and otherwise
/// when `wake` was called:
///
/// ```
/// # use std::sync::Arc;
/// # use ecad_scene::{Scene3dData, Wake};
/// # use ecad_scene::assembly::Features;
/// use ecad_scene::measure::{
///     Annotations, MeasureEvent, MeasureSession, MeasureSettings, MeasureStage, Subject,
/// };
///
/// struct Tool {
///     features: Features,
///     settings: MeasureSettings,
///     dimensions: Annotations,
///     session: MeasureSession,
/// }
///
/// impl Tool {
///     /// `found` is what the pointer is on.
///     fn frame(
///         &mut self,
///         scene: &Arc<Scene3dData>,
///         found: Option<Subject>,
///         is_click: bool,
///         wake: &Wake,
///     ) -> Vec<MeasureEvent> {
///         let (features, dimensions) = (&mut self.features, &mut self.dimensions);
///         dimensions.turn(scene, features, wake);
///         let mut stage = MeasureStage::new(scene, features, &self.settings, dimensions);
///         match found {
///             Some(subject) if is_click => self.session.click(&mut stage, Ok(subject)),
///             _ => self.session.hover(&mut stage, Ok(found)),
///         }
///         self.session.refresh(&mut stage);
///         self.dimensions.take_events()
///     }
/// }
/// ```
#[derive(Debug, Default)]
pub struct MeasureSession {
    quantity: Option<Quantity>,
    picks: Vec<Subject>,
    hovered: Option<Subject>,
    /// Of what is under the pointer.
    problem: Option<MeasureError>,
    /// Of the last pick, until the next one.
    refused: Option<MeasureError>,
    preview: Option<Preview>,
    /// The face or edge that a point is on which was picked last.
    surface: Option<FeatureId>,
    /// Of the last pick. A session is small while there is none.
    radius: Option<Box<Preview>>,
}

impl MeasureSession {
    #[doc(hidden)]
    pub fn has_picks(&self) -> bool {
        !self.picks.is_empty()
    }

    #[doc(hidden)]
    pub fn features_changed(&mut self) {
        self.preview = None;
        self.radius = None;
    }

    /// What was picked, what comes next and the value so far.
    pub fn state(&self, settings: &MeasureSettings) -> MeasureState {
        let preview = self.preview.as_ref().map(|p| &p.result);
        MeasureState {
            picks: self.picks.clone(),
            hovered: self.hovered,
            preview: preview.and_then(|r| r.as_ref().ok()).cloned(),
            is_pending: matches!(preview, Some(Err(MeasureError::Pending))),
            radius: self.radius().cloned(),
            problem: self.problem.or(self.refused),
            prompt: prompt(settings.quantity, settings.filter, self.picks.len()),
        }
    }

    fn radius(&self) -> Option<&Measurement> {
        self.radius.as_ref().and_then(|p| p.result.as_ref().ok())
    }

    /// Takes a subject. The number is that of the dimension it completed, whose value may be
    /// [`MeasureError::Pending`]. For an area each face is added, and one that was picked before is taken
    /// out again, until [`Self::finish`].
    ///
    /// # Errors
    /// Those of [`Measurer::measure`]. What was picked before stays.
    pub fn pick(
        &mut self,
        stage: &mut MeasureStage<'_>,
        subject: Subject,
    ) -> Result<Option<u64>, MeasureError> {
        self.refresh(stage);
        self.pick_on(stage, subject, None)
    }

    fn pick_on(
        &mut self,
        stage: &mut MeasureStage<'_>,
        subject: Subject,
        surface: Option<FeatureId>,
    ) -> Result<Option<u64>, MeasureError> {
        let picked = self.try_pick(stage, subject);
        self.refuse(picked.as_ref().err().copied());
        if picked.is_ok() {
            self.surface = surface;
            self.size_up(stage);
        }
        picked
    }

    /// Remembers why the last pick was not taken.
    fn refuse(&mut self, problem: Option<MeasureError>) {
        // What is pending is so for some frames only.
        self.refused = problem.filter(|p| *p != MeasureError::Pending);
    }

    fn try_pick(
        &mut self,
        stage: &mut MeasureStage<'_>,
        subject: Subject,
    ) -> Result<Option<u64>, MeasureError> {
        let quantity = stage.settings.quantity;
        if quantity == Quantity::Area {
            let before = self.picks.len();
            self.picks.retain(|p| *p != subject);
            if self.picks.len() == before {
                stage.accepts(&subject)?;
                self.picks.push(subject);
            }
            return Ok(None);
        }
        stage.accepts(&subject)?;
        if self.picks.len() + 1 < quantity.subjects().0 {
            self.picks.push(subject);
            return Ok(None);
        }
        let subjects = self.picks.iter().copied().chain([subject]);
        self.complete(stage, Query::new(quantity, subjects))
            .map(Some)
    }

    /// Makes a dimension of the picks.
    fn complete(
        &mut self,
        stage: &mut MeasureStage<'_>,
        query: Query,
    ) -> Result<u64, MeasureError> {
        let stamp = Stamp::of(stage.scene, &query);
        // The preview has most often the value already.
        let preview = self.preview.as_ref();
        let known = preview.filter(|p| p.query == query && p.stamp == stamp);
        let result = match known.map(|p| p.result.clone()) {
            None | Some(Err(MeasureError::Pending)) => stage.ask(&query, &stamp),
            Some(result) => result,
        };
        if let Err(problem) = &result
            && *problem != MeasureError::Pending
        {
            return Err(*problem);
        }
        let id = stage.dimensions.push(query, result, Some(stamp));
        self.drop_picks();
        Ok(id)
    }

    fn drop_picks(&mut self) {
        self.picks.clear();
        self.preview = None;
        self.surface = None;
        self.radius = None;
        self.refused = None;
    }

    /// Ends the choice of faces and makes a dimension of their area.
    ///
    /// # Errors
    /// [`MeasureError::Count`] when too little was picked, and those of [`Measurer::measure`].
    pub fn finish(&mut self, stage: &mut MeasureStage<'_>) -> Result<u64, MeasureError> {
        self.refresh(stage);
        let quantity = stage.settings.quantity;
        let (least, most) = quantity.subjects();
        if !(least..=most).contains(&self.picks.len()) {
            return Err(MeasureError::Count);
        }
        self.complete(stage, Query::new(quantity, self.picks.iter().copied()))
    }

    /// Drops the picks. Tells whether there were any.
    pub fn cancel(&mut self) -> bool {
        let had_some = self.has_picks();
        self.drop_picks();
        had_some
    }

    /// Brings the picks and the dimensions up to date with the scene and the settings. Every step begins
    /// with it. Picks that no longer hold, or that do not suit the quantity, are dropped.
    pub fn refresh(&mut self, stage: &mut MeasureStage<'_>) {
        stage.refresh(Some(self));
    }

    fn check_picks(&mut self, stage: &mut MeasureStage<'_>, is_new_scene: bool) {
        let quantity = stage.settings.quantity;
        let is_other = self.quantity != Some(quantity);
        self.quantity = Some(quantity);
        if !is_other && !is_new_scene || self.picks.is_empty() {
            return;
        }
        let picks = std::mem::take(&mut self.picks);
        let mut problem = None;
        for pick in picks.into_iter().take(quantity.subjects().1) {
            match stage.accepts(&pick) {
                Ok(()) => self.picks.push(pick),
                Err(e) => problem = Some(e),
            }
        }
        if let Some(problem) = problem {
            self.refuse(Some(problem));
            stage.dimensions.events.push(MeasureEvent::Refused(problem));
        }
        if quantity != Quantity::Area && self.picks.len() >= quantity.subjects().0 {
            // A choice of faces does not become a radius on its own.
            self.drop_picks();
        }
    }

    /// Takes a click on the subject that was found there, or why there is none. It does what [`Self::pick`]
    /// does, and [`Annotations::take_events`] then has what came of it, now or in a later frame.
    pub fn click(&mut self, stage: &mut MeasureStage<'_>, found: Result<Subject, MeasureError>) {
        self.click_on(stage, found, None);
    }

    /// The same with the face or edge that a [`Subject::Point`] was found on, which the point does not name.
    /// If that is round, [`MeasureState::radius`] has its radius.
    pub fn click_on(
        &mut self,
        stage: &mut MeasureStage<'_>,
        found: Result<Subject, MeasureError>,
        surface: Option<FeatureId>,
    ) {
        self.refresh(stage);
        let subject = match found {
            Ok(subject) => subject,
            Err(problem) => {
                self.refuse(Some(problem));
                stage.dimensions.events.push(MeasureEvent::Refused(problem));
                return;
            }
        };
        let was_picked = stage.settings.quantity == Quantity::Area && self.picks.contains(&subject);
        let picked = self.pick_on(stage, subject, surface);
        if picked.is_ok() {
            stage.dimensions.events.push(if was_picked {
                MeasureEvent::Dropped(subject)
            } else {
                MeasureEvent::Picked(subject)
            });
        }
        stage.dimensions.tell(picked);
    }

    /// Takes what is under the pointer, or why it cannot be picked, and works out the value with it.
    /// [`Self::state`] and [`Self::picture`] have both.
    pub fn hover(
        &mut self,
        stage: &mut MeasureStage<'_>,
        found: Result<Option<Subject>, MeasureError>,
    ) {
        let usable = match found {
            Ok(Some(subject)) => stage.accepts(&subject).map(|()| Some(subject)),
            other => other,
        };
        self.hovered = usable.ok().flatten();
        self.problem = usable.err();
        let quantity = stage.settings.quantity;
        let extra = self.hovered.filter(|h| !self.picks.contains(h));
        if self.picks.len() + usize::from(extra.is_some()) < quantity.subjects().0 {
            self.preview = None;
            return;
        }
        let subjects = self.picks.iter().copied().chain(extra);
        if let Some(preview) = &mut self.preview
            && preview.query.quantity == quantity
            && preview.query.subjects.iter().copied().eq(subjects.clone())
        {
            preview.refresh(stage);
        } else {
            self.preview = Some(Preview::new(stage, Query::new(quantity, subjects)));
        }
    }

    /// Works out how wide the last pick is, if it is round.
    fn size_up(&mut self, stage: &mut MeasureStage<'_>) {
        let round = self.picks.last().and_then(|pick| match pick {
            Subject::Feature(id) | Subject::Axis(id) | Subject::Spot(id, _) => Some(*id),
            Subject::Point(_) => self.surface,
            Subject::Body(_) => None,
        });
        let Some(id) = round else {
            self.radius = None;
            return;
        };
        let subjects = [Subject::Feature(id)];
        if let Some(radius) = &mut self.radius
            && radius.query.subjects == subjects
        {
            radius.refresh(stage);
        } else {
            let query = Query::new(Quantity::Radius, subjects);
            self.radius = Some(Box::new(Preview::new(stage, query)));
        }
    }

    /// What there is to draw beside the `dimensions` ([`Annotations::all`]).
    pub fn picture(&self, dimensions: &[Annotation]) -> MeasurePicture<'_> {
        // Right after the last pick the pointer is still there and would give the same once more.
        let is_drawn = |q: &Query| dimensions.iter().any(|a| a.query == *q);
        let preview = self.preview.as_ref().filter(|p| !is_drawn(&p.query));
        MeasurePicture {
            picks: &self.picks,
            hovered: self.hovered.filter(|h| !self.picks.contains(h)),
            preview: preview.map(|p| p.result.as_ref().map_err(|e| *e)),
            radius: self.radius().filter(|m| !is_drawn(&m.query)),
        }
    }
}

/// What is drawn of a measurement under way ([`MeasureSession::picture`]).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct MeasurePicture<'a> {
    /// What was picked, in order.
    pub picks: &'a [Subject],
    /// What is under the pointer, unless it was picked.
    pub hovered: Option<Subject>,
    /// The value with what is under the pointer, or why there is none. `None` with too few subjects for one,
    /// and when a dimension shows the same.
    pub preview: Option<Result<&'a Measurement, MeasureError>>,
    /// [`MeasureState::radius`], unless a dimension shows the same.
    pub radius: Option<&'a Measurement>,
}

fn prompt(quantity: Quantity, filter: PickFilter, picks: usize) -> MeasurePrompt {
    let is_first = picks == 0;
    match (filter, quantity) {
        (PickFilter::Auto, Quantity::Distance) if is_first => MeasurePrompt::FirstPoint,
        (PickFilter::Auto, Quantity::Distance) => MeasurePrompt::SecondPoint,
        (PickFilter::Auto, Quantity::Along(_)) if is_first => MeasurePrompt::Begin,
        (PickFilter::Auto, Quantity::Along(_)) => MeasurePrompt::End,
        (PickFilter::Auto, Quantity::Clearance) if is_first => MeasurePrompt::Clearance,
        (PickFilter::Auto, Quantity::Clearance) => MeasurePrompt::ClearanceTo,
        (PickFilter::Auto, Quantity::Angle) if is_first => MeasurePrompt::Angle,
        (PickFilter::Auto, Quantity::Angle) => MeasurePrompt::AngleTo,
        (PickFilter::Auto, Quantity::Radius) => MeasurePrompt::Round,
        (PickFilter::Edges, Quantity::Radius) => MeasurePrompt::RoundEdge,
        (PickFilter::Faces, Quantity::Radius) => MeasurePrompt::RoundWall,
        (PickFilter::Auto | PickFilter::Faces, Quantity::Area) if !is_first => {
            MeasurePrompt::MoreFaces
        }
        (PickFilter::Points, _) if is_first => MeasurePrompt::Point,
        (PickFilter::Points, _) => MeasurePrompt::NextPoint,
        (PickFilter::Edges, _) if is_first => MeasurePrompt::Edge,
        (PickFilter::Edges, _) => MeasurePrompt::NextEdge,
        (PickFilter::Auto | PickFilter::Faces, _) if is_first => MeasurePrompt::Face,
        (PickFilter::Auto | PickFilter::Faces, _) => MeasurePrompt::NextFace,
        (PickFilter::Axes, _) if is_first => MeasurePrompt::Axis,
        (PickFilter::Axes, _) => MeasurePrompt::NextAxis,
        (PickFilter::Bodies, _) if is_first => MeasurePrompt::Part,
        (PickFilter::Bodies, _) => MeasurePrompt::NextPart,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::Pose;
    use crate::measure::{Anchor, BodyId};
    use pcb_scene3d::Material;
    use pcb_scene3d::mesh::Mesh;
    use std::sync::mpsc::{Receiver, channel};

    /// A wavy sheet of `2 * n * n` triangles.
    fn sheet(n: u32) -> Scene3dData {
        let mut mesh = Mesh::new("sheet", 0);
        let p = |i: u32, k: u32| {
            let [x, y] = [i, k].map(|v| f64::from(v) * 60.0 / f64::from(n));
            [x, y, (x * 0.7).sin() * (y * 0.5).cos()]
        };
        for i in 0..n {
            for k in 0..n {
                mesh.triangle(p(i, k), p(i + 1, k), p(i + 1, k + 1));
                mesh.triangle(p(i, k), p(i + 1, k + 1), p(i, k + 1));
            }
        }
        let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
        Scene3dData::from_meshes([(mesh, metal)])
    }

    /// The parts 1 and 2 are sheets one over the other, 3 is a small one beside them.
    struct Bench {
        scene: Arc<Scene3dData>,
        features: Features,
        settings: MeasureSettings,
        dimensions: Annotations,
        session: MeasureSession,
        wake: Wake,
        woken: Receiver<()>,
    }

    impl Bench {
        fn new(n: u32) -> Self {
            let mut scene = Scene3dData::default();
            let (large, small) = (sheet(n), sheet(2));
            for (i, part, z) in [(1, &large, 0.0), (2, &large, 5.0), (3, &small, 40.0)] {
                let place = Pose::at([0.0, 0.0, z]).transform().unwrap();
                scene.append(part, &place, i, 0).unwrap();
            }
            let (say, woken) = channel();
            Self {
                scene: Arc::new(scene),
                features: Features::default(),
                settings: MeasureSettings {
                    quantity: Quantity::Clearance,
                    ..MeasureSettings::default()
                },
                dimensions: Annotations::default(),
                session: MeasureSession::default(),
                // The bench may be gone when a thread that was told to stop ends.
                wake: Arc::new(move || {
                    let _ = say.send(());
                }),
                woken,
            }
        }

        fn parts(&mut self) -> (&mut MeasureSession, MeasureStage<'_>) {
            let (scene, features) = (&self.scene, &mut self.features);
            let stage = MeasureStage::new(scene, features, &self.settings, &mut self.dimensions);
            (&mut self.session, stage)
        }

        /// The value now, however long it takes.
        fn measure(&mut self, query: &Query) -> Result<Measurement, MeasureError> {
            (self.dimensions).measure(&self.scene, &mut self.features, query)
        }

        fn body(&self, instance: u32) -> Subject {
            Subject::Body(BodyId::instance(&self.scene, instance).unwrap())
        }

        fn gap(&self, a: u32, b: u32) -> Query {
            Query::new(Quantity::Clearance, [self.body(a), self.body(b)])
        }

        fn annotate(&mut self, query: &Query) {
            let measured = self.measure(query).unwrap();
            self.dimensions.add(&self.scene, measured);
        }

        fn move_to(&mut self, instance: u32, z: f64) {
            let scene = Arc::make_mut(&mut self.scene);
            (scene.set_instance_pose(instance, Pose::at([0.0, 0.0, z]))).unwrap();
        }

        fn frame(&mut self) {
            let wake = Arc::clone(&self.wake);
            (self.dimensions).turn(&self.scene, &mut self.features, &wake);
            let (session, mut stage) = self.parts();
            session.refresh(&mut stage);
        }

        /// Frames as they are asked for, until nothing is pending. Gives how many it took.
        fn settle(&mut self) -> usize {
            let mut frames = 0;
            let is_pending = |a: &Annotation| a.result == Err(MeasureError::Pending);
            while self.dimensions.all().iter().any(is_pending) {
                if !self.dimensions.wants_frame() {
                    self.woken.recv().unwrap();
                }
                self.frame();
                frames += 1;
            }
            frames
        }

        fn result(&self) -> Result<Measurement, MeasureError> {
            self.dimensions.all()[0].result.clone()
        }
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_dimension_is_measured_again_only_when_a_part_of_it_moves() {
        let mut bench = Bench::new(4);
        let gap = bench.gap(1, 2);
        bench.annotate(&gap);
        bench.frame();
        let before = (bench.dimensions.desk.measurer.asked, bench.result());
        for step in 1..6 {
            bench.move_to(3, 40.0 + f64::from(step));
            bench.frame();
        }
        assert_eq!(
            (bench.dimensions.desk.measurer.asked, bench.result()),
            before
        );
        for (step, instance) in [(1, 1), (2, 2)] {
            bench.move_to(instance, 10.0 * f64::from(instance));
            bench.frame();
            assert_eq!(bench.dimensions.desk.measurer.asked, before.0 + step);
            let now = bench.result().unwrap();
            assert_eq!(bench.measure(&gap), Ok(now));
        }
        // The same places and other shapes.
        bench.dimensions.features_changed();
        bench.frame();
        assert_eq!(bench.dimensions.desk.measurer.asked, before.0 + 3);
        // A part that is not in the scene has no value, and has it again when it is back.
        let whole = Arc::clone(&bench.scene);
        bench.scene = Arc::new(whole.filtered(|m| m.id.instance != 2));
        bench.frame();
        assert_eq!(bench.result(), Err(MeasureError::UnknownFeature));
        bench.scene = whole;
        bench.frame();
        assert!(bench.result().is_ok());
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_large_dimension_that_moved_is_pending_and_has_its_value_when_the_hand_rests() {
        for has_threads in [true, false] {
            let mut bench = Bench::new(60);
            if !has_threads {
                bench.dimensions.desk.without_threads();
            }
            let gap = bench.gap(1, 2);
            bench.annotate(&gap);
            let old = bench.result().unwrap();
            for z in [5.5, 6.0, 6.5] {
                bench.move_to(2, z);
                bench.frame();
                assert_eq!(bench.result(), Err(MeasureError::Pending));
                assert_eq!(bench.dimensions.all()[0].earlier.as_ref(), Some(&old));
            }
            let frames = bench.settle();
            assert!(has_threads || frames > 2, "in {frames} frames");
            assert_eq!(bench.dimensions.all()[0].earlier, None);
            let now = bench.result();
            assert!((now.as_ref().unwrap().value - old.value).abs() > 0.5);
            assert_eq!(now, bench.measure(&gap));
            assert!(!bench.dimensions.wants_frame());
        }
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_click_before_the_value_is_known_tells_it_later() {
        for has_threads in [true, false] {
            let mut bench = Bench::new(40);
            if !has_threads {
                bench.dimensions.desk.without_threads();
            }
            let bodies = [bench.body(1), bench.body(2)];
            let (session, mut stage) = bench.parts();
            session.click(&mut stage, Ok(bodies[0]));
            // What the pointer passes over holds nothing up either.
            session.hover(&mut stage, Ok(Some(bodies[1])));
            let state = session.state(stage.settings);
            assert!(state.is_pending && state.preview.is_none() && state.problem.is_none());
            session.click(&mut stage, Ok(bodies[1]));
            let picked = bodies.map(MeasureEvent::Picked);
            assert_eq!(bench.dimensions.take_events(), picked);
            assert_eq!(bench.result(), Err(MeasureError::Pending));
            bench.settle();
            let gap = Query::new(Quantity::Clearance, bodies);
            let measurement = bench.measure(&gap).unwrap();
            let told = MeasureEvent::Measured { id: 1, measurement };
            assert_eq!(bench.dimensions.events, [told]);
        }
    }

    /// PV-MEAS-7.9, PV-MEAS-7.12
    #[test]
    fn a_click_whose_value_is_waited_for_is_told_like_any_other() {
        let mut bench = Bench::new(40);
        let bodies = [bench.body(1), bench.body(2)];
        let click = |bench: &mut Bench| {
            let (session, mut stage) = bench.parts();
            for body in bodies {
                session.click(&mut stage, Ok(body));
            }
            assert_eq!(bench.result(), Err(MeasureError::Pending));
            bench.dimensions.take_events();
        };
        click(&mut bench);
        (bench.dimensions).settle(&bench.scene, &mut bench.features);
        let measurement = bench.result().unwrap();
        let told = MeasureEvent::Measured { id: 1, measurement };
        assert_eq!(bench.dimensions.take_events(), [told]);
        bench.frame();
        assert_eq!(bench.dimensions.take_events(), []);
        assert!(!bench.dimensions.wants_frame());

        bench.dimensions.clear();
        // Elsewhere, so that nothing is known of the pair.
        bench.move_to(2, 7.0);
        click(&mut bench);
        bench.scene = Arc::new(bench.scene.filtered(|m| m.id.instance != 2));
        (bench.dimensions).settle(&bench.scene, &mut bench.features);
        let gone = MeasureEvent::Refused(MeasureError::UnknownFeature);
        assert_eq!(bench.dimensions.take_events(), [gone]);
        assert_eq!(bench.dimensions.all(), []);
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_click_measures_where_a_part_is_now_and_not_where_the_preview_had_it() {
        let mut bench = Bench::new(4);
        let bodies = [bench.body(1), bench.body(2)];
        let (session, mut stage) = bench.parts();
        session.click(&mut stage, Ok(bodies[0]));
        session.hover(&mut stage, Ok(Some(bodies[1])));
        let shown = session.state(stage.settings).preview.unwrap();
        bench.move_to(2, 9.0);
        let (session, mut stage) = bench.parts();
        session.click(&mut stage, Ok(bodies[1]));
        let made = bench.result().unwrap();
        assert!((made.value - shown.value).abs() > 1.0);
        assert_eq!(bench.measure(&made.query), Ok(made));
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_click_whose_value_cannot_be_found_is_refused_when_that_is_known() {
        let mut bench = Bench::new(40);
        let bodies = [bench.body(1), bench.body(2)];
        let (session, mut stage) = bench.parts();
        for body in bodies {
            session.click(&mut stage, Ok(body));
        }
        bench.dimensions.events.clear();
        bench.scene = Arc::new(bench.scene.filtered(|m| m.id.instance != 2));
        bench.frame();
        bench.settle();
        assert_eq!(bench.dimensions.all(), []);
        let gone = MeasureError::UnknownFeature;
        assert_eq!(bench.dimensions.events, [MeasureEvent::Refused(gone)]);
    }

    /// PV-MEAS-7.9
    #[test]
    fn many_small_dimensions_of_one_part_are_all_there_soon_after_it_moved() {
        let mut bench = Bench::new(24);
        let gap = bench.gap(1, 3);
        for _ in 0..30 {
            bench.annotate(&gap);
        }
        for i in 0..30 {
            let at = |instance, x| Anchor::new(&bench.scene, instance, [x, 0.0, 0.0]).unwrap();
            let ends = [at(3, 0.0), at(2, f64::from(i))].map(Subject::Point);
            bench.annotate(&Query::new(Quantity::Distance, ends));
        }
        bench.move_to(3, 30.0);
        bench.frame();
        bench.settle();
        for annotation in bench.dimensions.all().to_vec() {
            assert_eq!(annotation.result, bench.measure(&annotation.query));
        }
    }

    /// PV-MEAS-7.8
    #[test]
    fn the_prompt_names_what_the_filter_finds() {
        let quantities = [Quantity::Distance, Quantity::Clearance, Quantity::Angle];
        for quantity in quantities {
            for picks in 0..2 {
                let ask = |filter| prompt(quantity, filter, picks).to_string();
                assert!(ask(PickFilter::Bodies).ends_with("ick a part"));
                assert!(ask(PickFilter::Faces).ends_with("ick a face"));
                assert!(ask(PickFilter::Edges).ends_with("ick an edge"));
                assert!(ask(PickFilter::Points).ends_with("ick a point"));
                assert!(ask(PickFilter::Axes).contains("round edge or wall"));
            }
        }
        let radius = |filter| prompt(Quantity::Radius, filter, 0);
        assert_eq!(radius(PickFilter::Faces), MeasurePrompt::RoundWall);
        let area = |picks| prompt(Quantity::Area, PickFilter::Auto, picks);
        assert_eq!(area(0), MeasurePrompt::Face);
        assert!(area(1).to_string().contains("Enter"));
    }
}
