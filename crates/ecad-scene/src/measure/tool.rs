//! The state of Measure mode and the dimensions, without a window: what was picked, what that makes and
//! which values are out of date.

use std::sync::Arc;

use super::desk::{Desk, Stamp};
use super::{
    Annotation, MeasureError, MeasureEvent, MeasureSettings, MeasureState, Measurement, Measurer,
    PickFilter, Quantity, Query, Subject,
};
use crate::assembly::{FeatureId, Features};
use crate::background::Wake;
use crate::scene3d::Scene3dData;

/// What the tool works on.
#[doc(hidden)]
pub struct Site<'a> {
    pub scene: &'a Arc<Scene3dData>,
    pub features: &'a mut Features,
    pub settings: &'a MeasureSettings,
}

#[derive(Debug)]
struct Preview {
    query: Query,
    /// The generation of the scene for which `stamp` was last compared.
    generation: u64,
    stamp: Stamp,
    result: Result<Measurement, MeasureError>,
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
    preview: Option<Preview>,
}

/// What a dimension was worked out for.
#[derive(Debug)]
struct Made {
    /// `None` when it has to be worked out whatever the scene is.
    stamp: Option<Stamp>,
    /// Whether a click made it whose value is still to be told.
    is_awaited: bool,
}

/// The state of measuring. The dimensions stay when Measure mode is turned off.
#[doc(hidden)]
#[derive(Default)]
pub struct Tool {
    desk: Desk,
    session: Option<Session>,
    annotations: Vec<Annotation>,
    /// One for each of `annotations`.
    made: Vec<Made>,
    last_id: u64,
    /// The generation of the scene that the dimensions were compared with.
    known_for: Option<u64>,
    pub events: Vec<MeasureEvent>,
}

fn prompt(quantity: Quantity, filter: PickFilter, picks: usize) -> &'static str {
    let is_first = picks == 0;
    match (filter, quantity) {
        (PickFilter::Auto, Quantity::Distance) if is_first => "Pick the first point",
        (PickFilter::Auto, Quantity::Distance) => "Pick the second point",
        (PickFilter::Auto, Quantity::Along(_)) if is_first => "Pick where the distance begins",
        (PickFilter::Auto, Quantity::Along(_)) => "Pick where the distance ends",
        (PickFilter::Auto, Quantity::Clearance) if is_first => "Pick a corner, an edge or a face",
        (PickFilter::Auto, Quantity::Clearance) => "Pick what to measure to",
        (PickFilter::Auto, Quantity::Angle) if is_first => {
            "Pick a straight edge, a flat face or an axis"
        }
        (PickFilter::Auto, Quantity::Angle) => "Pick the other side of the angle",
        (PickFilter::Auto, Quantity::Radius) => "Pick a round edge or wall",
        (PickFilter::Edges, Quantity::Radius) => "Pick a round edge",
        (PickFilter::Faces, Quantity::Radius) => "Pick a round wall",
        (PickFilter::Auto | PickFilter::Faces, Quantity::Area) if !is_first => {
            "Pick more faces, or press Enter to finish"
        }
        (PickFilter::Points, _) if is_first => "Pick a point",
        (PickFilter::Points, _) => "Now pick a point",
        (PickFilter::Edges, _) if is_first => "Pick an edge",
        (PickFilter::Edges, _) => "Now pick an edge",
        (PickFilter::Auto | PickFilter::Faces, _) if is_first => "Pick a face",
        (PickFilter::Auto | PickFilter::Faces, _) => "Now pick a face",
        (PickFilter::Axes, _) if is_first => "Pick a straight edge, or a round edge or wall",
        (PickFilter::Axes, _) => "Now pick a straight edge, or a round edge or wall",
        (PickFilter::Bodies, _) if is_first => "Pick a part",
        (PickFilter::Bodies, _) => "Now pick a part",
    }
}

#[doc(hidden)]
impl Tool {
    pub fn set_on(&mut self, on: bool) {
        if !on {
            self.session = None;
        } else if self.session.is_none() {
            self.session = Some(Session::default());
        }
    }

    pub fn is_on(&self) -> bool {
        self.session.is_some()
    }

    pub fn has_picks(&self) -> bool {
        self.session.as_ref().is_some_and(|s| !s.picks.is_empty())
    }

    /// The names of features stay, and what they name is another shape: everything that was measured is
    /// asked for again.
    pub fn features_changed(&mut self) {
        self.known_for = None;
        self.desk.forget();
        for made in &mut self.made {
            made.stamp = None;
        }
        if let Some(session) = &mut self.session {
            session.preview = None;
        }
    }

    /// Begins a frame: takes the values that are ready and goes on with the others.
    pub fn turn(&mut self, site: &mut Site<'_>, wake: &Wake) {
        self.desk.turn(site.scene, site.features, wake);
    }

    /// Whether the next frame has something to do that no thread does.
    pub fn wants_frame(&self) -> bool {
        self.desk.wants_frame()
    }

    /// The value of a query now, however long it takes.
    pub fn measure(
        &mut self,
        site: &mut Site<'_>,
        query: &Query,
    ) -> Result<Measurement, MeasureError> {
        (self.desk.measurer).measure(site.scene, site.features, query)
    }

    pub fn measurer(&mut self) -> &mut Measurer {
        &mut self.desk.measurer
    }

    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    /// Puts a dimension on the picture.
    pub fn keep(&mut self, scene: &Scene3dData, measurement: Measurement) -> u64 {
        let stamp = Stamp::of(scene, &measurement.query);
        self.add(measurement.query.clone(), Ok(measurement), stamp)
    }

    fn add(
        &mut self,
        query: Query,
        result: Result<Measurement, MeasureError>,
        stamp: Stamp,
    ) -> u64 {
        self.last_id += 1;
        self.made.push(Made {
            stamp: Some(stamp),
            is_awaited: false,
        });
        self.annotations.push(Annotation {
            id: self.last_id,
            query,
            result,
            earlier: None,
        });
        self.last_id
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let Some(place) = self.annotations.iter().position(|a| a.id == id) else {
            return false;
        };
        self.annotations.remove(place);
        self.made.remove(place);
        true
    }

    pub fn clear(&mut self) {
        self.annotations.clear();
        self.made.clear();
    }

    pub fn state(&self, settings: &MeasureSettings) -> Option<MeasureState> {
        let session = self.session.as_ref()?;
        let preview = session.preview.as_ref().map(|p| &p.result);
        Some(MeasureState {
            picks: session.picks.clone(),
            hovered: session.hovered,
            preview: preview.and_then(|r| r.as_ref().ok()).cloned(),
            is_pending: matches!(preview, Some(Err(MeasureError::Pending))),
            problem: session.problem.or(session.refused),
            prompt: prompt(settings.quantity, settings.filter, session.picks.len()),
        })
    }

    /// Takes a subject. The number is that of the dimension it completed, whose value may be pending.
    pub fn pick(
        &mut self,
        site: &mut Site<'_>,
        subject: Subject,
    ) -> Result<Option<u64>, MeasureError> {
        let picked = self.try_pick(site, subject);
        self.refuse(picked.as_ref().err().copied());
        picked
    }

    /// Remembers why the last pick was not taken.
    fn refuse(&mut self, problem: Option<MeasureError>) {
        if let Some(session) = &mut self.session {
            // What is pending is so for some frames only.
            session.refused = problem.filter(|p| *p != MeasureError::Pending);
        }
    }

    fn try_pick(
        &mut self,
        site: &mut Site<'_>,
        subject: Subject,
    ) -> Result<Option<u64>, MeasureError> {
        let quantity = site.settings.quantity;
        let session = self.session.as_mut().ok_or(MeasureError::Off)?;
        if quantity == Quantity::Area {
            let before = session.picks.len();
            session.picks.retain(|p| *p != subject);
            if session.picks.len() == before {
                self.accepts(site, &subject)?;
                self.push(subject);
            }
            return Ok(None);
        }
        let mut subjects = session.picks.clone();
        self.accepts(site, &subject)?;
        subjects.push(subject);
        if subjects.len() < quantity.subjects().0 {
            self.push(subject);
            return Ok(None);
        }
        self.complete(site, Query::new(quantity, subjects))
            .map(Some)
    }

    /// Makes a dimension of the picks.
    fn complete(&mut self, site: &mut Site<'_>, query: Query) -> Result<u64, MeasureError> {
        let stamp = Stamp::of(site.scene, &query);
        // The preview has most often the value already.
        let preview = self.session.as_ref().and_then(|s| s.preview.as_ref());
        let known = preview.filter(|p| p.query == query && p.stamp == stamp);
        let result = match known.map(|p| p.result.clone()) {
            None | Some(Err(MeasureError::Pending)) => {
                (self.desk).ask(site.scene, site.features, &query, &stamp)
            }
            Some(result) => result,
        };
        if let Err(problem) = &result
            && *problem != MeasureError::Pending
        {
            return Err(*problem);
        }
        let id = self.add(query, result, stamp);
        self.drop_picks();
        Ok(id)
    }

    fn push(&mut self, subject: Subject) {
        if let Some(session) = &mut self.session {
            session.picks.push(subject);
        }
    }

    fn drop_picks(&mut self) {
        if let Some(session) = &mut self.session {
            session.picks.clear();
            session.preview = None;
            session.refused = None;
        }
    }

    pub fn accepts(&mut self, site: &mut Site<'_>, subject: &Subject) -> Result<(), MeasureError> {
        let quantity = site.settings.quantity;
        (self.desk.measurer).accepts(site.scene, site.features, quantity, subject)
    }

    pub fn finish(&mut self, site: &mut Site<'_>) -> Result<u64, MeasureError> {
        let quantity = site.settings.quantity;
        let session = self.session.as_ref().ok_or(MeasureError::Off)?;
        let count = session.picks.len();
        let query = Query::new(quantity, session.picks.iter().copied());
        let (least, most) = quantity.subjects();
        if !(least..=most).contains(&count) {
            return Err(MeasureError::Count);
        }
        self.complete(site, query)
    }

    pub fn cancel(&mut self) -> bool {
        let had_some = self.has_picks();
        self.drop_picks();
        had_some
    }

    /// Brings picks and dimensions up to date with the scene and the settings. A dimension is measured
    /// again only when an instance of its subjects is another one or elsewhere.
    pub fn sort_out(&mut self, site: &mut Site<'_>) {
        let generation = site.scene.generation();
        let is_new_scene = self.known_for != Some(generation);
        if is_new_scene {
            self.known_for = Some(generation);
            self.desk.measurer.retain(site.scene);
        }
        self.measure_again(site, is_new_scene);
        let dimensions = self.annotations.iter().flat_map(|a| &a.query.subjects);
        let picks = self.session.iter().flat_map(|s| &s.picks);
        let held = dimensions.chain(picks);
        (self.desk.measurer).trim(site.scene, site.features, held);
        self.check_picks(site, is_new_scene);
    }

    fn measure_again(&mut self, site: &mut Site<'_>, is_new_scene: bool) {
        let mut failed = Vec::new();
        for (annotation, made) in self.annotations.iter_mut().zip(&mut self.made) {
            let is_pending = annotation.result == Err(MeasureError::Pending);
            if !is_new_scene && !is_pending {
                continue;
            }
            let stamp = Stamp::of(site.scene, &annotation.query);
            if !is_pending && made.stamp.as_ref() == Some(&stamp) {
                continue;
            }
            let result = (self.desk).ask(site.scene, site.features, &annotation.query, &stamp);
            made.stamp = Some(stamp);
            match (&result, std::mem::take(&mut made.is_awaited)) {
                (Err(MeasureError::Pending), is_awaited) => {
                    made.is_awaited = is_awaited;
                    if !is_pending {
                        annotation.earlier = annotation.result.clone().ok();
                    }
                }
                (Ok(measurement), true) => {
                    self.events.push(MeasureEvent::Measured {
                        id: annotation.id,
                        measurement: measurement.clone(),
                    });
                }
                // The click that made it is refused as it would have been at once.
                (Err(problem), true) => failed.push((annotation.id, *problem)),
                (_, false) => {}
            }
            annotation.result = result;
            if annotation.result != Err(MeasureError::Pending) {
                annotation.earlier = None;
            }
        }
        for (id, problem) in failed {
            self.remove(id);
            self.refuse(Some(problem));
            self.events.push(MeasureEvent::Refused(problem));
        }
    }

    /// Drops the picks that no longer hold, or that do not suit the quantity.
    fn check_picks(&mut self, site: &mut Site<'_>, is_new_scene: bool) {
        let quantity = site.settings.quantity;
        let Some(session) = &mut self.session else {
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
            match self.accepts(site, &pick) {
                Ok(()) => self.push(pick),
                Err(e) => problem = Some(e),
            }
        }
        if let Some(problem) = problem {
            self.refuse(Some(problem));
            self.events.push(MeasureEvent::Refused(problem));
        }
        let is_complete = (self.session.as_ref())
            .is_some_and(|s| quantity != Quantity::Area && s.picks.len() >= quantity.subjects().0);
        if is_complete {
            // A choice of faces does not become a radius on its own.
            self.drop_picks();
        }
    }

    /// What a click does with the subject that it found, and what the host is told of it.
    pub fn click(&mut self, site: &mut Site<'_>, found: Result<Subject, MeasureError>) {
        let subject = match found {
            Ok(subject) => subject,
            Err(problem) => {
                self.refuse(Some(problem));
                self.events.push(MeasureEvent::Refused(problem));
                return;
            }
        };
        let was_picked = site.settings.quantity == Quantity::Area
            && (self.session.as_ref()).is_some_and(|s| s.picks.contains(&subject));
        let picked = self.pick(site, subject);
        if picked.is_ok() {
            self.events.push(if was_picked {
                MeasureEvent::Dropped(subject)
            } else {
                MeasureEvent::Picked(subject)
            });
        }
        self.tell(picked);
    }

    /// Tells the host what the user completed or could not.
    pub fn tell(&mut self, picked: Result<Option<u64>, MeasureError>) {
        match picked {
            Ok(None) => {}
            Ok(Some(id)) => {
                let mut all = self.annotations.iter().zip(&mut self.made);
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

    /// Takes what is under the pointer, and works out the value with it.
    pub fn hover(&mut self, site: &mut Site<'_>, found: Result<Option<Subject>, MeasureError>) {
        let usable = match found {
            Ok(Some(subject)) => self.accepts(site, &subject).map(|()| Some(subject)),
            other => other,
        };
        let Some(session) = &mut self.session else {
            return;
        };
        session.hovered = usable.ok().flatten();
        session.problem = usable.err();
        let mut subjects = session.picks.clone();
        subjects.extend(session.hovered.filter(|h| !subjects.contains(h)));
        let query = Query::new(site.settings.quantity, subjects);
        if query.subjects.len() < query.quantity.subjects().0 {
            session.preview = None;
            return;
        }
        let generation = site.scene.generation();
        let known = (session.preview.as_mut())
            .filter(|p| p.query == query && p.result != Err(MeasureError::Pending));
        let is_known = known.is_some_and(|preview| {
            if preview.generation != generation
                && preview.stamp == Stamp::of(site.scene, &preview.query)
            {
                preview.generation = generation;
            }
            preview.generation == generation
        });
        if is_known {
            return;
        }
        let stamp = Stamp::of(site.scene, &query);
        let result = (self.desk).ask(site.scene, site.features, &query, &stamp);
        session.preview = Some(Preview {
            query,
            generation,
            stamp,
            result,
        });
    }

    /// The picks, what is under the pointer and the value with it.
    pub fn picture(&self) -> Option<Picture<'_>> {
        let session = self.session.as_ref()?;
        // Right after the last pick the pointer is still there and would give the same once more.
        let is_drawn = |q: &Query| self.annotations.iter().any(|a| a.query == *q);
        let preview = session.preview.as_ref().filter(|p| !is_drawn(&p.query));
        Some(Picture {
            picks: &session.picks,
            hovered: session.hovered.filter(|h| !session.picks.contains(h)),
            preview: preview.map(|p| p.result.as_ref().map_err(|e| *e)),
        })
    }

    /// Whether it is known how far a point on a feature may be off. That takes long for a large one.
    pub fn knows_slack(&mut self, site: &mut Site<'_>, id: FeatureId) -> bool {
        // An area needs all that is asked for here.
        let query = Query::new(Quantity::Area, [Subject::Feature(id)]);
        let stamp = Stamp::of(site.scene, &query);
        let found = (self.desk).ask(site.scene, site.features, &query, &stamp);
        found != Err(MeasureError::Pending)
    }
}

/// What is drawn of a measurement under way.
pub struct Picture<'a> {
    pub picks: &'a [Subject],
    pub hovered: Option<Subject>,
    pub preview: Option<Result<&'a Measurement, MeasureError>>,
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
        tool: Tool,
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
                tool: Tool::default(),
                // The bench may be gone when a thread that was told to stop ends.
                wake: Arc::new(move || {
                    let _ = say.send(());
                }),
                woken,
            }
        }

        fn parts(&mut self) -> (&mut Tool, Site<'_>) {
            let site = Site {
                scene: &self.scene,
                features: &mut self.features,
                settings: &self.settings,
            };
            (&mut self.tool, site)
        }

        fn body(&self, instance: u32) -> Subject {
            Subject::Body(BodyId::instance(&self.scene, instance).unwrap())
        }

        fn gap(&self, a: u32, b: u32) -> Query {
            Query::new(Quantity::Clearance, [self.body(a), self.body(b)])
        }

        fn annotate(&mut self, query: &Query) {
            let (tool, mut site) = self.parts();
            let measured = tool.measure(&mut site, query).unwrap();
            tool.keep(site.scene, measured);
        }

        fn move_to(&mut self, instance: u32, z: f64) {
            let scene = Arc::make_mut(&mut self.scene);
            (scene.set_instance_pose(instance, Pose::at([0.0, 0.0, z]))).unwrap();
        }

        fn frame(&mut self) {
            let wake = Arc::clone(&self.wake);
            let (tool, mut site) = self.parts();
            tool.turn(&mut site, &wake);
            tool.sort_out(&mut site);
        }

        /// Frames as they are asked for, until nothing is pending. Gives how many it took.
        fn settle(&mut self) -> usize {
            let mut frames = 0;
            let is_pending = |a: &Annotation| a.result == Err(MeasureError::Pending);
            while self.tool.annotations().iter().any(is_pending) {
                if !self.tool.wants_frame() {
                    self.woken.recv().unwrap();
                }
                self.frame();
                frames += 1;
            }
            frames
        }

        fn result(&self) -> Result<Measurement, MeasureError> {
            self.tool.annotations()[0].result.clone()
        }
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_dimension_is_measured_again_only_when_a_part_of_it_moves() {
        let mut bench = Bench::new(4);
        let gap = bench.gap(1, 2);
        bench.annotate(&gap);
        bench.frame();
        let before = (bench.tool.desk.measurer.asked, bench.result());
        for step in 1..6 {
            bench.move_to(3, 40.0 + f64::from(step));
            bench.frame();
        }
        assert_eq!((bench.tool.desk.measurer.asked, bench.result()), before);
        for (step, instance) in [(1, 1), (2, 2)] {
            bench.move_to(instance, 10.0 * f64::from(instance));
            bench.frame();
            assert_eq!(bench.tool.desk.measurer.asked, before.0 + step);
            let now = bench.result().unwrap();
            let (tool, mut site) = bench.parts();
            assert_eq!(tool.measure(&mut site, &gap), Ok(now));
        }
        // The same places and other shapes.
        bench.tool.features_changed();
        bench.frame();
        assert_eq!(bench.tool.desk.measurer.asked, before.0 + 3);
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
                bench.tool.desk.without_threads();
            }
            let gap = bench.gap(1, 2);
            bench.annotate(&gap);
            let old = bench.result().unwrap();
            for z in [5.5, 6.0, 6.5] {
                bench.move_to(2, z);
                bench.frame();
                assert_eq!(bench.result(), Err(MeasureError::Pending));
                assert_eq!(bench.tool.annotations()[0].earlier.as_ref(), Some(&old));
            }
            let frames = bench.settle();
            assert!(has_threads || frames > 2, "in {frames} frames");
            assert_eq!(bench.tool.annotations()[0].earlier, None);
            let now = bench.result();
            assert!((now.as_ref().unwrap().value - old.value).abs() > 0.5);
            let (tool, mut site) = bench.parts();
            assert_eq!(now, tool.measure(&mut site, &gap));
            assert!(!tool.wants_frame());
        }
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_click_before_the_value_is_known_tells_it_later() {
        for has_threads in [true, false] {
            let mut bench = Bench::new(40);
            if !has_threads {
                bench.tool.desk.without_threads();
            }
            bench.tool.set_on(true);
            let bodies = [bench.body(1), bench.body(2)];
            let (tool, mut site) = bench.parts();
            tool.click(&mut site, Ok(bodies[0]));
            // What the pointer passes over holds nothing up either.
            tool.hover(&mut site, Ok(Some(bodies[1])));
            let state = tool.state(site.settings).unwrap();
            assert!(state.is_pending && state.preview.is_none() && state.problem.is_none());
            tool.click(&mut site, Ok(bodies[1]));
            let picked = bodies.map(MeasureEvent::Picked);
            assert_eq!(std::mem::take(&mut tool.events), picked);
            assert_eq!(bench.result(), Err(MeasureError::Pending));
            bench.settle();
            let (tool, mut site) = bench.parts();
            let gap = Query::new(Quantity::Clearance, bodies);
            let measurement = tool.measure(&mut site, &gap).unwrap();
            let told = MeasureEvent::Measured { id: 1, measurement };
            assert_eq!(tool.events, [told]);
        }
    }

    /// PV-MEAS-7.9
    #[test]
    fn a_click_whose_value_cannot_be_found_is_refused_when_that_is_known() {
        let mut bench = Bench::new(40);
        bench.tool.set_on(true);
        let bodies = [bench.body(1), bench.body(2)];
        let (tool, mut site) = bench.parts();
        for body in bodies {
            tool.click(&mut site, Ok(body));
        }
        tool.events.clear();
        bench.scene = Arc::new(bench.scene.filtered(|m| m.id.instance != 2));
        bench.frame();
        bench.settle();
        assert_eq!(bench.tool.annotations(), []);
        let gone = MeasureError::UnknownFeature;
        assert_eq!(bench.tool.events, [MeasureEvent::Refused(gone)]);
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
        for annotation in bench.tool.annotations().to_vec() {
            let (tool, mut site) = bench.parts();
            assert_eq!(
                annotation.result,
                tool.measure(&mut site, &annotation.query)
            );
        }
    }

    /// PV-MEAS-7.8
    #[test]
    fn the_prompt_names_what_the_filter_finds() {
        let quantities = [Quantity::Distance, Quantity::Clearance, Quantity::Angle];
        for quantity in quantities {
            for picks in 0..2 {
                let ask = |filter| prompt(quantity, filter, picks);
                assert!(ask(PickFilter::Bodies).ends_with("ick a part"));
                assert!(ask(PickFilter::Faces).ends_with("ick a face"));
                assert!(ask(PickFilter::Edges).ends_with("ick an edge"));
                assert!(ask(PickFilter::Points).ends_with("ick a point"));
                assert!(ask(PickFilter::Axes).contains("round edge or wall"));
            }
        }
        let radius = |filter| prompt(Quantity::Radius, filter, 0);
        assert_eq!(radius(PickFilter::Faces), "Pick a round wall");
        let area = |picks| prompt(Quantity::Area, PickFilter::Auto, picks);
        assert_eq!(area(0), "Pick a face");
        assert!(area(1).contains("Enter"));
    }
}
