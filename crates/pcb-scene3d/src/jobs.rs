//! Sharing independent work between a few threads.
//!
//! [`crate::build_scene`], [`crate::analysis::build`] and [`crate::contact::Assembly::check`] each use up to
//! [`threads`] threads. A host that runs several of them at once, or that may use a part of the machine only, sets
//! a bound with [`with_limit`].

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub use ecad_model::jobs::{run, run_indexed, threads, with_limit};

/// How far some work is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Progress {
    /// Steps done, such as pairs of bodies or layers of a board. What was known before counts as done.
    pub done: usize,
    /// All steps.
    pub total: usize,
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
