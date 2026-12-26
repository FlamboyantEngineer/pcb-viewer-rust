//! Loading the models of a board while it is shown.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, PoisonError};

use ecad_model::Board;
use ecad_model::board::Model3d;
use pcb_scene3d::Scene;
use pcb_scene3d::loaders::ModelError;

use super::cache::PreparedModel;
use super::progressive::{Limit, Progress, Snapshot};
use super::{Scene3dData, Scene3dView};

/// How much one call adds when models load between frames, counted in vertices: a few milliseconds.
const PER_CALL: Limit = Limit::Work(1_000_000);

/// Loads the models of a board in the background and brings them into a view.
///
/// ```no_run
/// # use std::sync::Arc;
/// # use ecad_egui::{ModelStream, Scene3dData, Scene3dView};
/// # use pcb_scene3d::loaders::{LoadedModel, ModelError};
/// # fn decode(_: &ecad_model::board::Model3d) -> Result<LoadedModel, ModelError> { Err(ModelError::Unknown) }
/// # fn start(ctx: &egui::Context, board: Arc<ecad_model::Board>) {
/// let mut scene = pcb_scene3d::build_scene(&board, &Default::default());
/// scene.repeated_models_first(&board);
/// let bare = Arc::new(Scene3dData::board_only(&scene));
/// let mut view = Scene3dView::new(Arc::clone(&bare));
/// let repaint = ctx.clone();
/// let mut models = ModelStream::start(
///     bare,
///     Arc::new(scene),
///     board,
///     3,
///     |model, _stop| decode(model),
///     move || repaint.request_repaint(),
/// );
/// // In each frame, before the view is shown:
/// models.update(&mut view);
/// if let Some((done, total)) = models.progress() { /* show it */ }
/// # }
/// ```
///
/// Dropping the stream stops it: no further model is decoded, and the flag that running decoders
/// were given is set.
pub struct ModelStream {
    work: Work,
    done: usize,
    total: usize,
    stop: Arc<AtomicBool>,
}

enum Work {
    #[cfg(not(target_arch = "wasm32"))]
    Thread(Arc<Mutex<Outbox>>),
    /// Makes the next snapshot in the call.
    Steps(Box<dyn FnMut() -> Option<Snapshot> + Send>),
    Finished,
}

/// What a thread leaves for the view.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Outbox {
    /// The last snapshot that was not taken yet.
    newest: Option<Snapshot>,
    /// Nothing more will come.
    ended: bool,
}

impl std::fmt::Debug for ModelStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelStream")
            .field("progress", &self.progress())
            .finish_non_exhaustive()
    }
}

impl Drop for ModelStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl ModelStream {
    /// Starts to load the models of `scene`, which was built from `board`, onto `data`, its
    /// [`Scene3dData::board_only`].
    ///
    /// Up to `threads` models are decoded at the same time on threads of their own. With 0, on the
    /// web and where the system gives no thread, each [`Self::poll`] decodes the models of at
    /// most one component instead, and adds what is known already for a few milliseconds.
    ///
    /// `board` can be anything that gives the board, such as a wrapper around the `Arc` of a whole
    /// design, so that the board need not be copied. `decode` turns a model into meshes, or into a
    /// [`PreparedModel`] from a [`super::ModelCache`]; it is called once for each distinct model
    /// and can prepare what it needs, such as finding the files, in its first call. A decoder that
    /// takes long looks at the flag it is given and gives up when it is set. `wake` is called
    /// whenever [`Self::poll`] has something new or wants to be called again: request a repaint in
    /// it.
    pub fn start<M: Into<PreparedModel>>(
        data: Arc<Scene3dData>,
        scene: Arc<Scene>,
        board: impl AsRef<Board> + Send + Sync + 'static,
        threads: usize,
        decode: impl Fn(&Model3d, &AtomicBool) -> Result<M, ModelError> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let total = scene.components.len();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let decode = move |model: &Model3d| {
            if stopped.load(Ordering::Acquire) {
                return Err(ModelError::Unknown);
            }
            decode(model, &stopped).map(Into::into)
        };
        // Shared, so that the work is still here when the system refuses a thread.
        let job = Arc::new((scene, board, decode, wake));
        #[cfg(not(target_arch = "wasm32"))]
        if threads > 0
            && let Some(work) = spawn(&data, &job, threads, &stop)
        {
            return Self {
                work,
                done: 0,
                total,
                stop,
            };
        }
        #[cfg(target_arch = "wasm32")]
        let _ = threads; // There are none on the web.
        let mut progress = None;
        let steps = move || {
            let (scene, board, decode, wake) = &*job;
            let board = board.as_ref();
            let progress =
                progress.get_or_insert_with(|| Progress::new(Arc::clone(&data), scene, board));
            let next = progress.advance(scene, board, &mut |m| decode(m), PER_CALL);
            if next.is_some() {
                wake();
            }
            next
        };
        Self {
            work: Work::Steps(Box::new(steps)),
            done: 0,
            total,
            stop,
        }
    }

    /// The board with all models loaded so far, when there are more than the last time. Call it in
    /// each frame.
    pub fn poll(&mut self) -> Option<Arc<Scene3dData>> {
        let next = match &mut self.work {
            #[cfg(not(target_arch = "wasm32"))]
            Work::Thread(outbox) => {
                let mut outbox = outbox.lock().unwrap_or_else(PoisonError::into_inner);
                let next = outbox.newest.take();
                if next.is_none() && !outbox.ended {
                    return None;
                }
                next
            }
            Work::Steps(step) => step(),
            Work::Finished => return None,
        };
        let Some((data, done, total)) = next else {
            // The worker ended early.
            self.work = Work::Finished;
            return None;
        };
        self.done = done;
        if done >= total {
            self.work = Work::Finished;
        }
        Some(data)
    }

    /// [`Self::poll`] into a view, which keeps its camera and layers. Returns whether the view has
    /// something new.
    pub fn update(&mut self, view: &mut Scene3dView) -> bool {
        self.poll().map(|data| view.set_data(data)).is_some()
    }

    /// How many components of how many are complete. `None` when nothing more will come.
    pub fn progress(&self) -> Option<(usize, usize)> {
        match self.work {
            Work::Finished => None,
            #[cfg(not(target_arch = "wasm32"))]
            Work::Thread(_) => Some((self.done, self.total)),
            Work::Steps(_) => Some((self.done, self.total)),
        }
    }
}

/// Starts the thread that hands out the work. `None` when the system refuses it.
#[cfg(not(target_arch = "wasm32"))]
fn spawn<B, D, W>(
    data: &Arc<Scene3dData>,
    job: &Arc<(Arc<Scene>, B, D, W)>,
    threads: usize,
    stop: &Arc<AtomicBool>,
) -> Option<Work>
where
    B: AsRef<Board> + Send + Sync + 'static,
    D: Fn(&Model3d) -> Result<PreparedModel, ModelError> + Send + Sync + 'static,
    W: Fn() + Send + Sync + 'static,
{
    let outbox = Arc::new(Mutex::new(Outbox::default()));
    let (data, job) = (Arc::clone(data), Arc::clone(job));
    let (slot, stop) = (Arc::clone(&outbox), Arc::clone(stop));
    let run = move || {
        let (scene, board, decode, wake) = &*job;
        let slot = || slot.lock().unwrap_or_else(PoisonError::into_inner);
        let publish = |data, done, total| {
            if stop.load(Ordering::Acquire) {
                return false;
            }
            slot().newest = Some((data, done, total));
            wake();
            true
        };
        let load = || data.decode_parallel(scene, board.as_ref(), threads, decode, publish);
        // A scene of another board ends the thread early. The view must hear of it, or it would
        // wait for the rest forever.
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(load));
        slot().ended = true;
        if ended.is_err() {
            wake();
        }
    };
    let thread = std::thread::Builder::new().name("board-models".into());
    thread.spawn(run).ok()?;
    Some(Work::Thread(outbox))
}
