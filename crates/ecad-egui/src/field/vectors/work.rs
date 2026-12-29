//! Tracing beside the drawing of frames.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ecad_field::trace::TraceJob;
use ecad_field::{StreamLines, Volume};

use crate::background::{Background, Progress};

/// Steps traced in one frame where there is one thread only: some milliseconds.
const STEPS: usize = 4_000;

type Sliced = Box<dyn FnMut() -> Option<StreamLines> + Send>;

enum Running {
    /// On a thread, which has no lines when it was stopped.
    Thread(Background<Option<StreamLines>>),
    /// In this thread, a slice for each [`TraceWork::poll`].
    Slices(Sliced),
}

/// Traces lines without holding up the frames: on a thread, or on the web in slices between frames.
/// It has one job at most. A new one ends the one before, whose lines never arrive, however late it
/// notices.
///
/// ```
/// use ecad_egui::field::vectors::TraceWork;
/// use ecad_field::trace::{TraceJob, from_fn};
/// use ecad_field::{Reading, SnapshotKey, Tracing};
///
/// let ctx = egui::Context::default();
/// let mut work = TraceWork::default();
/// let field = from_fn(([-5.0; 3], [5.0; 3]), 0.5, |_| Reading::Value([1.0, 0.0, 0.0]));
/// let seeds = vec![[0.0; 3]];
/// let job = TraceJob::new(field, seeds, Tracing::default(), SnapshotKey::default())?;
/// work.start(&ctx, job);
/// // Then in every frame:
/// let lines = loop {
///     if let Some(lines) = work.poll(&ctx) {
///         break lines;
///     }
/// #   std::thread::yield_now();
/// };
/// assert_eq!(lines.lines.len(), 1);
/// # Ok::<(), ecad_field::FieldError>(())
/// ```
#[derive(Default)]
pub struct TraceWork {
    running: Option<Running>,
}

impl std::fmt::Debug for TraceWork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraceWork")
            .field("running", &self.is_running())
            .finish()
    }
}

impl TraceWork {
    /// Starts a job in place of the one that runs. `ctx` is asked for a frame when it ends, also when
    /// it fails and there are no lines.
    pub fn start<S>(&mut self, ctx: &egui::Context, job: TraceJob<S>)
    where
        S: Volume<[f32; 3]> + 'static,
    {
        self.cancel();
        // The thread takes the job out, so that it is still here when no thread can be made.
        let job = Arc::new(Mutex::new(Some(job)));
        let (waiting, taken) = (ctx.clone(), Arc::clone(&job));
        let thread = Background::start(
            "field lines",
            move |stop| {
                let mut job = taken.lock().ok()?.take()?;
                let going = || !stop.load(Ordering::Relaxed);
                while job.step(&going) {}
                // Nobody waits for the lines of a job that was given up.
                going().then(|| job.finish())
            },
            Arc::new(move || waiting.request_repaint()),
        );
        // The web has no threads and says so here.
        if let Some(thread) = thread {
            self.running = Some(Running::Thread(thread));
            return;
        }
        if let Some(job) = job.lock().ok().and_then(|mut j| j.take()) {
            self.start_slices(ctx, job);
        }
    }

    /// As [`Self::start`], in slices on this thread also where there are others.
    pub fn start_slices<S>(&mut self, ctx: &egui::Context, job: TraceJob<S>)
    where
        S: Volume<[f32; 3]> + 'static,
    {
        self.cancel();
        let mut left = Some(job);
        self.running = Some(Running::Slices(Box::new(move || {
            let steps = AtomicUsize::new(0);
            let count = || {
                steps.fetch_add(1, Ordering::Relaxed);
                true
            };
            let job = left.as_mut()?;
            while job.step(&count) {
                if steps.load(Ordering::Relaxed) >= STEPS {
                    return None;
                }
            }
            left.take().map(TraceJob::finish)
        })));
        ctx.request_repaint();
    }

    /// Gives up the job that runs. Its lines are dropped.
    pub fn cancel(&mut self) {
        self.running = None;
    }

    /// Whether lines are still to come.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The lines, once, in the first frame they are there. Call it in every frame.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<StreamLines> {
        let (made, over) = match self.running.as_mut()? {
            Running::Thread(thread) => match thread.fetch() {
                Progress::Running => (None, false),
                // There are no lines when the field panicked.
                Progress::Ended(made) => (made.flatten(), true),
            },
            Running::Slices(slice) => {
                let made = slice();
                let over = made.is_some();
                if !over {
                    ctx.request_repaint();
                }
                (made, over)
            }
        };
        if over {
            self.running = None;
        }
        made
    }
}
