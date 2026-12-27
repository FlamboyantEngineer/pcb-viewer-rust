//! Sharing independent work between a few threads.
//!
//! [`crate::build_scene`], [`crate::analysis::build`] and [`crate::contact::Assembly::check`] each use up to
//! [`threads`] threads. A host that runs several of them at once, or that may use a part of the machine only, sets
//! a bound with [`with_limit`].

use std::cell::Cell;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Most threads that work is shared between without a bound of the host. More would mostly wait for the largest
/// part.
const MOST: usize = 8;

thread_local! {
    /// The bound of [`with_limit`] for work that this thread starts.
    static LIMIT: Cell<Option<NonZeroUsize>> = const { Cell::new(None) };
}

/// How far some work is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Progress {
    /// Steps done, such as pairs of bodies or layers of a board. What was known before counts as done.
    pub done: usize,
    /// All steps.
    pub total: usize,
}

/// How many threads work started here is shared between: those of the machine, at most eight, and no more than
/// [`with_limit`] allows.
pub fn threads() -> usize {
    let most = std::thread::available_parallelism().map_or(1, usize::from);
    limited(most.min(MOST))
}

fn limited(threads: usize) -> usize {
    LIMIT
        .get()
        .map_or(threads, |limit| threads.min(limit.get()))
}

/// Does `work` with no more than `threads` threads at a time, this one among them, whatever functions of this crate
/// it calls. A bound inside another one can only be lower. Threads that `work` starts by itself have no bound.
///
/// ```
/// use std::num::NonZeroUsize;
///
/// use ecad_model::board::Board;
/// use pcb_scene3d::{SceneOptions, build_scene, jobs};
///
/// let scene = jobs::with_limit(NonZeroUsize::MIN, || {
///     build_scene(&Board::default(), &SceneOptions::default())
/// });
/// assert!(scene.meshes.is_empty());
/// ```
pub fn with_limit<T>(threads: NonZeroUsize, work: impl FnOnce() -> T) -> T {
    /// Sets the bound back, also after a panic.
    struct Before(Option<NonZeroUsize>);
    impl Drop for Before {
        fn drop(&mut self) {
            LIMIT.set(self.0);
        }
    }
    let before = Before(LIMIT.get());
    LIMIT.set(Some(before.0.map_or(threads, |own| own.min(threads))));
    work()
}

/// Calls `make` with every index in `order`, started in that order on up to `threads` threads
/// (the calling one among them) and no more than [`with_limit`] allows, and returns the results
/// sorted by index. Where a helper cannot be started, as on WebAssembly, the calling thread does
/// its share.
///
/// # Panics
/// Panics when `make` does.
pub fn run_indexed<T: Send>(
    order: &[usize],
    threads: usize,
    make: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let share = || {
        let mut out = Vec::new();
        while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
            out.push((i, make(i)));
        }
        out
    };
    // The bound is used up by these threads, so what they start in turn runs on them.
    let is_limited = LIMIT.get().is_some();
    let run = || {
        if is_limited {
            with_limit(NonZeroUsize::MIN, share)
        } else {
            share()
        }
    };
    let mut all = std::thread::scope(|scope| {
        let workers: Vec<_> = (1..limited(threads).min(order.len()))
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, run).ok())
            .collect();
        let mut all = run();
        for w in workers {
            all.extend(w.join().expect("a worker panicked"));
        }
        all
    });
    all.sort_unstable_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, t)| t).collect()
}

/// Asks a host whether to go on, and tells it how far the work is. Once it said no it is not asked again.
pub(crate) struct Watch<'a> {
    keep_going: &'a (dyn Fn(Progress) -> bool + Sync),
    done: AtomicUsize,
    total: AtomicUsize,
    is_stopped: AtomicBool,
}

impl<'a> Watch<'a> {
    pub(crate) fn new(
        keep_going: &'a (dyn Fn(Progress) -> bool + Sync),
        done: usize,
        total: usize,
    ) -> Self {
        Self {
            keep_going,
            done: AtomicUsize::new(done),
            total: AtomicUsize::new(total),
            is_stopped: AtomicBool::new(false),
        }
    }

    /// More steps to come.
    pub(crate) fn expect(&self, steps: usize) {
        self.total.fetch_add(steps, Ordering::Relaxed);
    }

    /// Whether to go on.
    pub(crate) fn go(&self) -> bool {
        let progress = Progress {
            done: self.done.load(Ordering::Relaxed),
            total: self.total.load(Ordering::Relaxed),
        };
        if !self.is_stopped.load(Ordering::Relaxed) && !(self.keep_going)(progress) {
            self.is_stopped.store(true, Ordering::Relaxed);
        }
        !self.is_stopped.load(Ordering::Relaxed)
    }

    /// Does one step, which may itself be stopped, or nothing when the host says no.
    pub(crate) fn try_step<T>(&self, make: impl FnOnce() -> Option<T>) -> Option<T> {
        let made = if self.go() { make() } else { None };
        self.done
            .fetch_add(usize::from(made.is_some()), Ordering::Relaxed);
        made
    }

    /// Does one step, or nothing when the host says no.
    pub(crate) fn step<T>(&self, make: impl FnOnce() -> T) -> Option<T> {
        self.try_step(|| Some(make()))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn results_come_in_index_order_whatever_the_job_order_and_thread_count() {
        let order = [3, 0, 4, 1, 2];
        for threads in [0, 1, 3, 20] {
            assert_eq!(
                run_indexed(&order, threads, |i| i * 10),
                [0, 10, 20, 30, 40]
            );
        }
        assert_eq!(run_indexed(&[], 4, |i| i), [] as [usize; 0]);
    }

    #[test]
    fn a_bound_holds_for_work_within_work_and_ends_with_it() {
        let order: Vec<usize> = (0..40).collect();
        let used = Mutex::new(HashSet::new());
        let note = |_| {
            let id = std::thread::current().id();
            used.lock().unwrap().insert(id);
        };
        with_limit(NonZeroUsize::MIN, || {
            assert_eq!(threads(), 1);
            run_indexed(&order, 8, |_| run_indexed(&order, 8, note));
        });
        let own = HashSet::from([std::thread::current().id()]);
        assert_eq!(*used.lock().unwrap(), own);

        // Two threads take a job each, and what they start stays on them.
        used.lock().unwrap().clear();
        let two = NonZeroUsize::new(2).unwrap();
        let both = std::sync::Barrier::new(2);
        with_limit(two, || {
            with_limit(NonZeroUsize::new(5).unwrap(), || {
                run_indexed(&[0, 1], 8, |_| {
                    both.wait();
                    run_indexed(&order, 8, note);
                });
            });
        });
        assert_eq!(used.lock().unwrap().len(), 2);
        assert_eq!(limited(8), 8, "the bound ends with the work");
        let failed = std::panic::catch_unwind(|| with_limit(two, || panic!("on purpose")));
        assert!(failed.is_err() && limited(8) == 8);
    }
}
