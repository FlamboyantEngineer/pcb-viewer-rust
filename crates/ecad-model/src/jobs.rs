//! Sharing independent work between a few threads.
//!
//! Work that is started with [`run`] or [`run_indexed`] uses up to [`threads`] threads. A host that runs several pieces
//! of such work at once, or that may use a part of the machine only, sets a bound with [`with_limit`]. In a browser all
//! of it runs on the calling thread.

use std::cell::Cell;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Most threads that work is shared between without a bound of the host. More would mostly wait for the largest
/// part.
const MOST: usize = 8;

thread_local! {
    /// The bound of [`with_limit`] for work that this thread starts.
    static LIMIT: Cell<Option<NonZeroUsize>> = const { Cell::new(None) };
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

/// Does `work` with no more than `threads` threads at a time, this one among them, whatever it
/// calls that shares its work here. A bound inside another one can only be lower. Threads that `work` starts by itself have no bound.
///
/// ```
/// use std::num::NonZeroUsize;
///
/// use ecad_model::jobs;
///
/// let squares = jobs::with_limit(NonZeroUsize::MIN, || jobs::run(4, |i| i * i));
/// assert_eq!(squares, [0, 1, 4, 9]);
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

/// `make(0..count)`, in index order, on up to [`threads`] threads, so the whole takes about as long as its slowest part
/// instead of the sum of its parts.
///
/// # Panics
/// Panics when `make` does.
pub fn run<T: Send>(count: usize, make: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let order: Vec<_> = (0..count).collect();
    run_indexed(&order, threads(), make)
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
