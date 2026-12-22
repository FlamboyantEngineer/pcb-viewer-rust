//! Sharing independent work between a few threads.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Calls `make` with every index in `order`, started in that order on up to `threads` threads
/// (the calling one among them), and returns the results sorted by index. Where a helper
/// cannot be started, as on WebAssembly, the calling thread does its share.
///
/// # Panics
/// Panics when `make` does.
pub fn run_indexed<T: Send>(
    order: &[usize],
    threads: usize,
    make: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let run = || {
        let mut out = Vec::new();
        while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
            out.push((i, make(i)));
        }
        out
    };
    let mut all = std::thread::scope(|scope| {
        let workers: Vec<_> = (1..threads.min(order.len()))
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

#[cfg(test)]
mod tests {
    use super::run_indexed;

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
}
