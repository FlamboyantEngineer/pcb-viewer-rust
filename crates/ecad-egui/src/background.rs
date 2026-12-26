//! One piece of work on a thread of its own, for what would hold up a frame.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Is called from the thread when there is something to fetch: a view asks for a new frame in it.
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

/// What a thread leaves behind.
#[derive(Debug)]
struct Outbox<T> {
    result: Option<T>,
    has_ended: bool,
}

/// How far a piece of work is.
#[derive(Debug)]
pub(crate) enum Progress<T> {
    Running,
    /// It ended. `None` when it broke off by a panic.
    Ended(Option<T>),
}

/// Work on a thread. Dropping it asks the thread to stop and forgets the result.
#[derive(Debug)]
pub(crate) struct Background<T> {
    outbox: Arc<Mutex<Outbox<T>>>,
    stop: Arc<AtomicBool>,
}

/// Says that the thread is over, however it ended.
struct Ending<T> {
    outbox: Arc<Mutex<Outbox<T>>>,
    wake: Wake,
}

impl<T> Drop for Ending<T> {
    fn drop(&mut self) {
        let mut outbox = self.outbox.lock().unwrap_or_else(PoisonError::into_inner);
        outbox.has_ended = true;
        drop(outbox);
        (self.wake)();
    }
}

impl<T: Send + 'static> Background<T> {
    /// Starts a thread. The work looks at the flag now and then and gives up when it is set. `None`
    /// where there are no threads, as on the web.
    pub fn start(
        name: &str,
        work: impl FnOnce(&AtomicBool) -> T + Send + 'static,
        wake: Wake,
    ) -> Option<Self> {
        let outbox = Arc::new(Mutex::new(Outbox {
            result: None,
            has_ended: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (into, stopped) = (Arc::clone(&outbox), Arc::clone(&stop));
        let run = move || {
            let ending = Ending { outbox: into, wake };
            let result = work(&stopped);
            let mut outbox = ending.outbox.lock().unwrap_or_else(PoisonError::into_inner);
            outbox.result = Some(result);
        };
        let thread = std::thread::Builder::new().name(name.into());
        thread.spawn(run).ok()?;
        Some(Self { outbox, stop })
    }
}

impl<T> Background<T> {
    /// Asks the work to give up. What it has by then can still be fetched.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// Fetches the result once it is there.
    pub fn fetch(&self) -> Progress<T> {
        let mut outbox = self.outbox.lock().unwrap_or_else(PoisonError::into_inner);
        if outbox.has_ended {
            Progress::Ended(outbox.result.take())
        } else {
            Progress::Running
        }
    }
}

impl<T> Drop for Background<T> {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_result_is_there_once_the_view_is_woken_also_after_a_stop_or_a_panic() {
        let (say, heard) = channel();
        let wake: Wake = Arc::new(move || say.send(()).unwrap());
        let until_stopped = |stop: &AtomicBool| {
            while !stop.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            7
        };
        let work = Background::start("a", until_stopped, Arc::clone(&wake)).unwrap();
        assert!(matches!(work.fetch(), Progress::Running));
        work.stop();
        heard.recv().unwrap();
        assert!(matches!(work.fetch(), Progress::Ended(Some(7))));
        let broken: Background<u32> = Background::start(
            "b",
            // Without a message in the output of the tests.
            |_| std::panic::resume_unwind(Box::new(())),
            wake,
        )
        .unwrap();
        heard.recv().unwrap();
        assert!(matches!(broken.fetch(), Progress::Ended(None)));
    }
}
