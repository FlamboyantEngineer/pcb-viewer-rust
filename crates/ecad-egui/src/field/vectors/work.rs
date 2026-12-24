//! Tracing beside the drawing of frames.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ecad_field::trace::TraceJob;
use ecad_field::{StreamLines, VectorSource};

/// Steps traced in one frame where there is one thread only: some milliseconds.
const STEPS: usize = 4_000;

type Sliced = Box<dyn FnMut() -> Option<StreamLines> + Send>;

enum Running {
    /// On a thread, which looks at the flag before every step.
    Thread(Arc<AtomicBool>, Receiver<StreamLines>),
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

impl Drop for TraceWork {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl TraceWork {
    /// Starts a job in place of the one that runs. `ctx` is asked for a frame when the lines are
    /// there.
    pub fn start<S>(&mut self, ctx: &egui::Context, job: TraceJob<S>)
    where
        S: VectorSource + Send + 'static,
    {
        self.cancel();
        // The thread takes the job out, so that it is still here when no thread can be made.
        let job = Arc::new(std::sync::Mutex::new(Some(job)));
        let (stop, (done, lines)) = (Arc::new(AtomicBool::new(false)), channel());
        let (waiting, stopped, taken) = (ctx.clone(), Arc::clone(&stop), Arc::clone(&job));
        let run = move || {
            let Some(mut job) = taken.lock().ok().and_then(|mut j| j.take()) else {
                return;
            };
            let going = || !stopped.load(Ordering::Relaxed);
            while job.step(&going) {}
            // Nobody waits for the lines of a job that was given up.
            if going() && done.send(job.finish()).is_ok() {
                waiting.request_repaint();
            }
        };
        // The web has no threads and says so here.
        let thread = std::thread::Builder::new().name("field lines".into());
        if thread.spawn(run).is_ok() {
            self.running = Some(Running::Thread(stop, lines));
            return;
        }
        if let Some(job) = job.lock().ok().and_then(|mut j| j.take()) {
            self.start_slices(ctx, job);
        }
    }

    /// As [`Self::start`], in slices on this thread also where there are others.
    pub fn start_slices<S>(&mut self, ctx: &egui::Context, job: TraceJob<S>)
    where
        S: VectorSource + Send + 'static,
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
        if let Some(Running::Thread(stop, _)) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// Whether lines are still to come.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The lines, once, in the first frame they are there. Call it in every frame.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<StreamLines> {
        let (made, over) = match self.running.as_mut()? {
            Running::Thread(_, lines) => match lines.try_recv() {
                Ok(lines) => (Some(lines), true),
                Err(TryRecvError::Empty) => (None, false),
                // The field panicked in the thread. There will be no lines.
                Err(TryRecvError::Disconnected) => (None, true),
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
