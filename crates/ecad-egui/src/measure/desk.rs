//! Values that take longer than a frame may: they are worked out on a thread, or a piece in each frame
//! where there is none.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::Poll;

use ecad_field::Transform;
use pcb_scene3d::math::Mat4;
use pcb_scene3d::nearest::{Nearest, Search, Soup, nearest};

use super::{Direction, MeasureError, Measurement, Measurer, Query, Subject};
use crate::assembly::{FeatureId, Features};
use crate::background::{Background, Progress, Wake};
use crate::scene3d::Scene3dData;

/// What may be worked out within a frame, in steps of a search: some 0.15 µs each on a fast machine.
const FRAME: u64 = 50_000;
/// How many steps a thread takes before it looks whether it is still wanted.
const LOOK_UP: u64 = 1_000_000;
/// For how many frames the same is asked before a frame without threads does something that alone
/// takes longer than it may: a pointer on its way elsewhere does not wait for it.
pub(crate) const REST: u32 = 10;

/// What one question may still cost, and how far its searches are. Asked again with the same one it
/// goes on where it ran out.
#[derive(Debug, Clone, Default)]
pub(crate) struct Work {
    /// Steps. `None` without a limit.
    left: Option<u64>,
    /// Whether one thing that costs more than is left is done all the same.
    is_patient: bool,
    /// The searches of the question in their order, which is the same each time.
    searches: Vec<Search>,
    /// How many of them came up since the question was asked again.
    begun: usize,
    ran_out: bool,
}

impl Work {
    fn grant(&mut self, steps: u64, is_patient: bool) {
        (self.left, self.is_patient) = (Some(steps), is_patient);
    }

    pub(super) fn begin(&mut self) {
        (self.begun, self.ran_out) = (0, false);
    }

    pub(super) fn has_run_out(&self) -> bool {
        self.ran_out
    }

    /// Takes the cost of something that cannot be done in parts. Says whether it may be done.
    pub(super) fn takes(&mut self, steps: u64) -> bool {
        let Some(left) = &mut self.left else {
            return true;
        };
        if self.ran_out || steps > *left && !self.is_patient {
            self.ran_out = true;
            return false;
        }
        self.is_patient &= steps <= *left;
        *left = left.saturating_sub(steps);
        true
    }

    /// The nearest places of two sets of triangles, each moved by a matrix.
    pub(super) fn nearest(
        &mut self,
        (a, at_a): (&Soup, &Mat4),
        (b, at_b): (&Soup, &Mat4),
    ) -> Result<Nearest, MeasureError> {
        let found = match &mut self.left {
            None => nearest(a, at_a, b, at_b),
            Some(left) => {
                if self.ran_out || *left == 0 {
                    self.ran_out = true;
                    return Err(MeasureError::Pending);
                }
                if self.searches.len() == self.begun {
                    self.searches.push(Search::default());
                }
                let search = self.searches.get_mut(self.begun);
                self.begun += 1;
                match search.map(|s| s.go_on((a, at_a), (b, at_b), left)) {
                    Some(Poll::Ready(found)) => found,
                    Some(Poll::Pending) | None => {
                        self.ran_out = true;
                        return Err(MeasureError::Pending);
                    }
                }
            }
        };
        found.ok_or(MeasureError::NoGeometry)
    }
}

/// All that a value depends on beside its query, for each of its subjects: the instance, its geometry
/// and its place, and how many meshes the subject has there.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Stamp(Vec<(u32, Option<u64>, Transform, usize)>);

impl Stamp {
    pub fn of(scene: &Scene3dData, query: &Query) -> Self {
        let feature = |id: &FeatureId| {
            let is_there = scene.mesh(id.mesh).is_some();
            (id.mesh.instance, usize::from(is_there))
        };
        let subject = |subject: &Subject| match subject {
            Subject::Point(anchor) => (anchor.instance, 1),
            Subject::Spot(id, _) | Subject::Feature(id) | Subject::Axis(id) => feature(id),
            Subject::Body(id) => (id.instance, id.meshes(scene).count()),
        };
        let direction = match &query.quantity {
            super::Quantity::Along(Direction::Feature(id)) => Some(feature(id)),
            _ => None,
        };
        let all = query.subjects.iter().map(subject).chain(direction);
        let known = all.map(|(instance, meshes)| {
            let place = scene.instance_transform(instance);
            (instance, scene.instance_revision(instance), place, meshes)
        });
        Self(known.collect())
    }
}

/// A question that did not fit into the frame in which it came up.
#[derive(Debug)]
struct Errand {
    id: u64,
    query: Query,
    stamp: Stamp,
    work: Work,
    result: Option<Result<Measurement, MeasureError>>,
    /// Whether it was asked for since the last turn.
    is_asked: bool,
    /// Whether the steps of a whole frame are not enough.
    is_large: bool,
    /// Frames spent on it.
    turns: u32,
}

/// What a thread hands back: beside the value all that it had to find for it.
struct Outcome {
    result: Result<Measurement, MeasureError>,
    work: Work,
    measurer: Measurer,
    features: Features,
}

/// Answers questions at once when they are cheap, and otherwise in a later frame. A question that is
/// not asked again in a frame is dropped.
pub(super) struct Desk {
    pub measurer: Measurer,
    waiting: Vec<Errand>,
    last_id: u64,
    /// The one errand that a thread runs.
    thread: Option<(u64, Background<Outcome>)>,
    has_threads: bool,
    /// Steps left in this frame.
    left: u64,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            measurer: Measurer::default(),
            waiting: Vec::new(),
            last_id: 0,
            thread: None,
            has_threads: true,
            left: FRAME,
        }
    }
}

impl Desk {
    /// The value of a query, or [`MeasureError::Pending`] until it is known.
    pub fn ask(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        query: &Query,
        stamp: &Stamp,
    ) -> Result<Measurement, MeasureError> {
        let same = |e: &&mut Errand| e.query == *query && e.stamp == *stamp;
        if let Some(errand) = self.waiting.iter_mut().find(same) {
            errand.is_asked = true;
            return errand.result.clone().unwrap_or(Err(MeasureError::Pending));
        }
        let mut work = Work::default();
        let is_large = self.left == FRAME;
        work.grant(self.left, false);
        let result = (self.measurer).measure_within(scene, features, query, &mut work);
        self.left = work.left.unwrap_or_default();
        if result == Err(MeasureError::Pending) {
            self.last_id += 1;
            self.waiting.push(Errand {
                id: self.last_id,
                query: query.clone(),
                stamp: stamp.clone(),
                work,
                result: None,
                is_asked: true,
                is_large,
                turns: 0,
            });
        }
        result
    }

    /// Begins a frame: takes what is ready and goes on with the rest.
    pub fn turn(&mut self, scene: &Arc<Scene3dData>, features: &mut Features, wake: &Wake) {
        self.left = FRAME;
        (self.waiting).retain_mut(|errand| std::mem::take(&mut errand.is_asked));
        self.fetch(scene, features);
        let busy = self.thread.as_ref().map(|(id, _)| *id);
        for errand in &mut self.waiting {
            if errand.result.is_some() || errand.is_large || busy == Some(errand.id) {
                continue;
            }
            let is_all = self.left == FRAME;
            errand.work.grant(self.left, false);
            let (query, work) = (&errand.query, &mut errand.work);
            let result = (self.measurer).measure_within(scene, features, query, work);
            self.left = work.left.unwrap_or_default();
            if result == Err(MeasureError::Pending) {
                errand.is_large = is_all;
                break;
            }
            errand.result = Some(result);
        }
        if busy.is_none() {
            self.go_on(scene, features, wake);
        }
    }

    /// Takes what the thread has, also what it found for a question that nobody asks any more.
    fn fetch(&mut self, scene: &Scene3dData, features: &mut Features) {
        let Some((id, thread)) = &self.thread else {
            return;
        };
        let errand = self.waiting.iter_mut().find(|e| e.id == *id);
        if errand.is_none() {
            thread.stop();
        }
        let outcome = match thread.fetch() {
            Progress::Running => return,
            Progress::Ended(outcome) => outcome,
        };
        self.thread = None;
        let Some(outcome) = outcome else {
            // It broke off. Here the fault shows as it does in any call.
            self.has_threads = false;
            return;
        };
        features.absorb(scene, outcome.features);
        self.measurer.absorb(scene, outcome.measurer);
        if let Some(errand) = errand {
            errand.work = outcome.work;
            let is_done = outcome.result != Err(MeasureError::Pending);
            errand.result = is_done.then_some(outcome.result);
        }
    }

    /// Hands the first large question to a thread, or works on it here for a frame.
    fn go_on(&mut self, scene: &Arc<Scene3dData>, features: &mut Features, wake: &Wake) {
        let is_next = |e: &&mut Errand| e.result.is_none() && e.is_large;
        let Some(errand) = self.waiting.iter_mut().find(is_next) else {
            return;
        };
        if self.has_threads {
            let (scene, query) = (Arc::clone(scene), errand.query.clone());
            let (mut features, mut measurer) = (features.clone(), self.measurer.clone());
            let mut work = errand.work.clone();
            let run = move |stop: &std::sync::atomic::AtomicBool| loop {
                work.grant(LOOK_UP, true);
                let result = measurer.measure_within(&scene, &mut features, &query, &mut work);
                if result != Err(MeasureError::Pending) || stop.load(Ordering::Acquire) {
                    return Outcome {
                        result,
                        work,
                        measurer,
                        features,
                    };
                }
            };
            if let Some(thread) = Background::start("measure", run, Arc::clone(wake)) {
                self.thread = Some((errand.id, thread));
                return;
            }
            self.has_threads = false;
        }
        errand.turns += 1;
        errand.work.grant(self.left, errand.turns > REST);
        let (query, work) = (&errand.query, &mut errand.work);
        let result = (self.measurer).measure_within(scene, features, query, work);
        self.left = work.left.unwrap_or_default();
        errand.result = (result != Err(MeasureError::Pending)).then_some(result);
    }

    /// Whether there is work that waits for the next frame and not for a thread.
    pub fn wants_frame(&self) -> bool {
        self.thread.is_none() && self.waiting.iter().any(|e| e.result.is_none())
    }

    /// Drops all questions: what they name is something else now.
    pub fn forget(&mut self) {
        self.waiting.clear();
    }

    #[cfg(test)]
    pub fn without_threads(&mut self) {
        self.has_threads = false;
    }
}
