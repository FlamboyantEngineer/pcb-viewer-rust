//! The ways into a design tool, and the whole round through one.

use std::collections::BTreeSet;

use ecad_model::Diagnostic;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::after::changed_after;
use crate::merge::{Allowed, detached, merge_with};
use crate::{Area, Change, Conflict, Detached, ItemId, Reason, Snapshot, Violation};

/// What a [`Target`] can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[expect(
    clippy::exhaustive_structs,
    reason = "a target outside this crate builds it field by field"
)]
pub struct Access {
    /// It sees changes in the open tool that are not saved yet. A file does not: they have to be saved first,
    /// and the tool has to load the file again afterwards.
    pub unsaved_changes: bool,
    /// A burst is one step of the tool's undo.
    pub undo: bool,
    /// Pours are filled again after a burst. When not, the user has to do it.
    pub refills_pours: bool,
    /// [`Target::errors`] runs the tool's own rule check.
    pub checks: bool,
}

/// What [`Target::apply`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Applied {
    /// The ids of the new tracks and vias, in the order of the changes that add them.
    pub added: Vec<ItemId>,
    /// What the user should know, such as a detail that could not be written, with codes of the target.
    #[cfg_attr(feature = "serde", serde(default))]
    pub diagnostics: Vec<Diagnostic>,
}

/// Why [`Target::apply`] did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError<E> {
    /// The board is no longer the expected one. Nothing was changed.
    Changed,
    /// Another error.
    Failed(E),
}

impl<E> From<E> for ApplyError<E> {
    fn from(e: E) -> Self {
        Self::Failed(e)
    }
}

impl<E: std::fmt::Display> std::fmt::Display for ApplyError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed => f.write_str("the board was changed meanwhile"),
            Self::Failed(e) => e.fmt(f),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for ApplyError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Changed => None,
            Self::Failed(e) => Some(e),
        }
    }
}

/// A board somewhere: in a file, or open in a tool with an API. Everything else in this crate works the same for
/// each of them.
pub trait Target {
    /// What can go wrong.
    type Error;

    /// What this target can do.
    fn access(&self) -> Access;

    /// The board as it is now.
    ///
    /// # Errors
    /// When it cannot be read.
    fn read(&mut self) -> Result<Snapshot, Self::Error>;

    /// Makes all changes in one step, or none.
    ///
    /// `expected` is the board the changes are for. A target reads its board again right before it writes, and
    /// refuses with [`ApplyError::Changed`] when the [content](Snapshot::content) differs. Differences that
    /// are not in the content, such as those of an autosave, are none.
    ///
    /// # Errors
    /// As above, or when the board cannot be written.
    fn apply(
        &mut self,
        title: &str,
        expected: &Snapshot,
        changes: &[Change],
    ) -> Result<Applied, ApplyError<Self::Error>>;

    /// The changes that this target cannot make on `board`, by their places in the list, each with the reason for the
    /// user, such as a footprint that turns only by quarter turns. They become conflicts, and the rest of the
    /// burst goes on. What is not known before writing is an error of [`Target::apply`].
    fn unsupported(&mut self, _board: &Snapshot, _changes: &[Change]) -> Vec<(usize, String)> {
        Vec::new()
    }

    /// The board that the last [`Target::apply`] left, when the target knows it anyway. It saves [`run`] another
    /// [`Target::read`].
    fn written(&mut self) -> Option<Snapshot> {
        None
    }

    /// The errors of the tool's own rule check, one text for each that is the same every time. `None`
    /// when there is no such check.
    ///
    /// # Errors
    /// When the check cannot run.
    fn errors(&mut self) -> Result<Option<Vec<String>>, Self::Error> {
        Ok(None)
    }
}

/// What [`run`] does with the tool's own rule check, [`Target::errors`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ToolCheck {
    /// Takes everything back when it finds errors that were not there before.
    #[default]
    TakeBack,
    /// Leaves the changes, with the new errors in the report.
    Report,
    /// Does not run it: it can take minutes.
    Skip,
}

/// How [`run`] works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The name of the undo step.
    pub title: String,
    /// How many times to plan again what does not fit.
    pub rounds: usize,
    /// What to do with the tool's own check.
    pub tool_check: ToolCheck,
    /// Nets, by name, whose new copper goes together or not at all, such as the two of a differential pair.
    pub bonded: Vec<Vec<String>>,
}

impl Default for Options {
    /// "Bulk edit", three rounds, and back when the check finds new errors.
    fn default() -> Self {
        Self {
            title: "Bulk edit".to_owned(),
            rounds: 3,
            tool_check: ToolCheck::TakeBack,
            bonded: Vec::new(),
        }
    }
}

/// What [`run`] did, or would do.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Report {
    /// The changes that are on the board now, or would be after a [`preview`]. Empty when they were taken back.
    pub applied: Vec<Change>,
    /// The ids of the new tracks and vias in `applied`.
    pub added: Vec<ItemId>,
    /// What did not fit in the end. The changes are those in `left_out`, by their places there.
    pub conflicts: Vec<Conflict>,
    /// The changes of `conflicts`.
    pub left_out: Vec<Change>,
    /// See [`Merge::detached`](crate::Merge::detached).
    pub detached: Vec<Detached>,
    /// See [`Merge::warnings`](crate::Merge::warnings). The changes are those in `applied`, by their places there.
    pub warnings: Vec<Violation>,
    /// The areas that someone else changed between planning and applying.
    pub changed_meanwhile: Vec<Area>,
    /// The areas that someone else changed after the burst, before this report, such as during the tool's own check. A
    /// next plan has to look at [`Report::board`] there.
    #[cfg_attr(feature = "serde", serde(default))]
    pub changed_after: Vec<Area>,
    /// The board as it was read last, for the next plan: after the burst, after it was taken back, or as nothing
    /// was done to it. `None` when it could not be read after a burst.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub board: Option<Snapshot>,
    /// The board right after the burst, before the tool's own check: only what the burst made and what somebody did at the
    /// same moment. `None` when no check ran, since [`Report::board`] is that board then, or when it could not be read.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub written: Option<Snapshot>,
    /// How many times something was planned again.
    pub rounds: usize,
    /// Errors of the tool's own check that were not there before.
    pub new_errors: Vec<String>,
    /// Whether the changes were taken back because of `new_errors`.
    pub taken_back: bool,
    /// What the user should know: what the target reports of the burst ([`Applied::diagnostics`]), and
    /// `edit.not-taken-back` or `edit.taken-back-differs` when the burst could not be undone or not wholly.
    #[cfg_attr(feature = "serde", serde(default))]
    pub diagnostics: Vec<Diagnostic>,
}

/// Why [`run`] stopped. Unless it says otherwise, nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunError<E> {
    /// The target failed.
    Target(E),
    /// The board kept changing. Try again when it is quiet.
    Busy,
    /// The caller of [`run_with`] said so.
    Stopped,
    /// The changes are on the board, and what came after them failed: the check, or taking them back.
    AfterApplying(E),
}

impl<E: std::fmt::Display> std::fmt::Display for RunError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Target(e) => e.fmt(f),
            Self::Busy => f.write_str("the board kept changing; try again when it is quiet"),
            Self::Stopped => f.write_str("stopped before anything was changed"),
            Self::AfterApplying(e) => write!(f, "the changes are on the board, but then: {e}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for RunError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Target(e) | Self::AfterApplying(e) => Some(e),
            Self::Busy | Self::Stopped => None,
        }
    }
}

/// How many times the board may change between reading and applying.
const TRIES: usize = 5;

/// What does not fit so far, with its changes.
#[derive(Default)]
struct Open(Vec<(Conflict, Vec<Change>)>);

impl Open {
    /// Takes the conflicts of a merge of `all`.
    fn add(&mut self, conflicts: Vec<Conflict>, all: &[Change]) {
        for conflict in conflicts {
            let changes = conflict.changes.iter().map(|&i| all[i].clone()).collect();
            self.0.push((conflict, changes));
        }
    }

    /// The conflicts, and the list that their places count in.
    fn list(&self) -> (Vec<Conflict>, Vec<Change>) {
        let mut list = Vec::new();
        let conflicts = self.0.iter().map(|(conflict, changes)| {
            let mut conflict = conflict.clone();
            if let Reason::Blocked { violations } = &mut conflict.reason {
                for violation in violations {
                    let own = conflict.changes.iter();
                    let own = own.take_while(|i| **i != violation.change).count();
                    violation.change = list.len() + own;
                }
            }
            conflict.changes = (list.len()..list.len() + changes.len()).collect();
            list.extend_from_slice(changes);
            conflict
        });
        (conflicts.collect(), list)
    }

    /// Drops the conflicts that `again` has new changes for.
    fn answered(&mut self, again: &[Change], on: &Snapshot) {
        let owners = crate::merge::owners(again, on);
        let mut nameless = owners.iter().filter(|o| o.is_none()).count();
        self.0.retain(|(conflict, _)| {
            let named = |kind: &'static str, name: &Option<String>| {
                let name = name.as_ref().map(|name| (kind, name.clone()));
                name.is_some() && owners.contains(&name)
            };
            if conflict.net.is_some() || conflict.component.is_some() {
                return !named("net", &conflict.net) && !named("part", &conflict.component_id);
            }
            // One change for each: nothing tells which one it is for.
            let answered = nameless > 0;
            nameless -= usize::from(answered);
            !answered
        });
    }
}

/// A plan on its way to a board that keeps changing.
struct Planning<'o> {
    /// The board the changes are for by now.
    base: Snapshot,
    changes: Vec<Change>,
    /// What the first plan had on its own board stays allowed, and nothing else: a planner that gives the
    /// same changes again does not make them fit.
    allowed: Allowed,
    open: Open,
    changed: BTreeSet<Area>,
    options: &'o Options,
    report: Report,
}

impl<'o> Planning<'o> {
    fn new(base: &Snapshot, changes: Vec<Change>, options: &'o Options) -> Self {
        Self {
            allowed: Allowed::of(base, &changes),
            base: base.clone(),
            changes,
            open: Open::default(),
            changed: BTreeSet::new(),
            options,
            report: Report::default(),
        }
    }

    /// The changes that fit on the board as it is `now`, after planning again what does not. The report has
    /// all the rest.
    fn fit<T: Target + ?Sized>(
        &mut self,
        target: &mut T,
        now: &Snapshot,
        plan_again: &mut impl FnMut(&Snapshot, &[Conflict]) -> Vec<Change>,
    ) -> Vec<Change> {
        let (allowed, bonded) = (&self.allowed, &self.options.bonded);
        let (open, report) = (&mut self.open, &mut self.report);
        let mut refused = |changes: &[Change]| target.unsupported(now, changes);
        let differences = now.content().differences(&self.base.content());
        self.changed.extend(differences.iter().map(|d| d.area));
        let (base, changes) = (&self.base, &self.changes);
        let (merged, mut kept) = merge_with(base, now, changes, allowed, bonded, &mut refused);
        let (mut fitting, mut warnings) = (merged.changes, merged.warnings);
        open.add(merged.conflicts, changes);
        while !open.0.is_empty() && report.rounds < self.options.rounds {
            let Ok(so_far) = now.with(&fitting) else {
                break;
            };
            let again = plan_again(&so_far, &open.list().0);
            if again.is_empty() {
                break;
            }
            report.rounds += 1;
            open.answered(&again, now);
            fitting.extend(again);
            // Planned on this very board: only its own mistakes can be conflicts now.
            let (merged, places) = merge_with(now, now, &fitting, allowed, bonded, &mut refused);
            open.add(merged.conflicts, &fitting);
            (fitting, warnings, kept) = (merged.changes, merged.warnings, places);
        }
        for warning in &mut warnings {
            warning.change = kept.binary_search(&warning.change).unwrap_or_default();
        }
        report.warnings = warnings;
        report.changed_meanwhile = self.changed.iter().copied().collect();
        (report.conflicts, report.left_out) = open.list();
        report.detached = detached(now, &fitting, &report.conflicts);
        fitting
    }
}

/// Puts `changes`, planned on `base`, on the target's board as it is by now.
///
/// `plan_again` gets the board with everything that fits, and what does not. It gives new changes for
/// that board, such as other routes for the nets in conflict, or none to leave them out. Its board has no
/// ids for what is not on the target yet. A conflict that it has no changes for stays one, and comes again in
/// the next round.
///
/// # Errors
/// See [`RunError`].
pub fn run<T: Target + ?Sized>(
    target: &mut T,
    base: &Snapshot,
    changes: Vec<Change>,
    options: &Options,
    plan_again: impl FnMut(&Snapshot, &[Conflict]) -> Vec<Change>,
) -> Result<Report, RunError<T::Error>> {
    run_with(target, base, changes, options, plan_again, &|| true)
}

/// [`run`], which stops with [`RunError::Stopped`] when `go_on` says no. It is asked before the tool's own check and right
/// before the burst, so that nothing is on the board then. After the burst it is not asked: what the check does not like
/// is taken back in any case.
///
/// # Errors
/// See [`RunError`].
pub fn run_with<T: Target + ?Sized>(
    target: &mut T,
    base: &Snapshot,
    changes: Vec<Change>,
    options: &Options,
    mut plan_again: impl FnMut(&Snapshot, &[Conflict]) -> Vec<Change>,
    go_on: &dyn Fn() -> bool,
) -> Result<Report, RunError<T::Error>> {
    let mut plan = Planning::new(base, changes, options);
    for _ in 0..TRIES {
        let now = target.read().map_err(RunError::Target)?;
        let fitting = plan.fit(target, &now, &mut plan_again);
        if fitting.is_empty() {
            plan.report.board = Some(now);
            return Ok(plan.report);
        }
        // Errors that someone else made while this was at work are not from the burst.
        let mut errors_before = None;
        if options.tool_check != ToolCheck::Skip {
            if !go_on() {
                return Err(RunError::Stopped);
            }
            errors_before = target.errors().map_err(RunError::Target)?;
        }
        if !go_on() {
            return Err(RunError::Stopped);
        }
        match target.apply(&options.title, &now, &fitting) {
            Ok(applied) => {
                let mut report = plan.report;
                report.applied = fitting;
                report.added = applied.added;
                report.diagnostics = applied.diagnostics;
                return finish(target, &now, options, errors_before, report)
                    .map_err(RunError::AfterApplying);
            }
            Err(ApplyError::Failed(e)) => return Err(RunError::Target(e)),
            Err(ApplyError::Changed) => {
                plan.base = now;
                plan.changes = fitting;
            }
        }
    }
    Err(RunError::Busy)
}

/// What [`run`] would do now, without doing it: the same reading, merging and planning again.
///
/// [`Report::applied`] has the changes that would be made, and `added` is empty. What only shows afterwards, such as
/// the errors of the tool's own check, is not in it.
///
/// # Errors
/// When the board cannot be read.
pub fn preview<T: Target + ?Sized>(
    target: &mut T,
    base: &Snapshot,
    changes: Vec<Change>,
    options: &Options,
    mut plan_again: impl FnMut(&Snapshot, &[Conflict]) -> Vec<Change>,
) -> Result<Report, T::Error> {
    let now = target.read()?;
    let mut plan = Planning::new(base, changes, options);
    plan.report.applied = plan.fit(target, &now, &mut plan_again);
    plan.report.board = Some(now);
    Ok(plan.report)
}

/// Checks the board after a burst.
fn finish<T: Target + ?Sized>(
    target: &mut T,
    before: &Snapshot,
    options: &Options,
    errors_before: Option<Vec<String>>,
    mut report: Report,
) -> Result<Report, T::Error> {
    // A check takes its time, and the user works on.
    if errors_before.is_some() {
        report.written = target.written().or_else(|| target.read().ok());
    }
    let errors = match options.tool_check {
        ToolCheck::TakeBack | ToolCheck::Report => target.errors()?,
        ToolCheck::Skip => None,
    };
    let checked = errors.is_some();
    if let (Some(mut known), Some(errors)) = (errors_before, errors) {
        report.new_errors = errors;
        report.new_errors.retain(|error| {
            let old = known.iter().position(|k| k == error);
            old.map(|i| known.swap_remove(i)).is_none()
        });
    }
    if !report.new_errors.is_empty() && options.tool_check == ToolCheck::TakeBack {
        return take_back(target, before, options, report);
    }
    let written = if checked { None } else { target.written() };
    // The changes are made: a board that cannot be read now is no failure.
    if let Some(after) = written.or_else(|| target.read().ok()) {
        report.leave_on(before, after);
    }
    Ok(report)
}

impl Report {
    /// Ends with the burst on the board, which was read as `after`.
    fn leave_on(&mut self, before: &Snapshot, after: Snapshot) {
        self.changed_after = changed_after(before, &self.applied, &after);
        self.board = Some(after);
    }
}

fn not_taken_back(why: &str) -> Diagnostic {
    Diagnostic::warning("edit.not-taken-back", format!("not taken back: {why}"))
}

/// Takes a burst back that the tool's own check does not like.
fn take_back<T: Target + ?Sized>(
    target: &mut T,
    before: &Snapshot,
    options: &Options,
    mut report: Report,
) -> Result<Report, T::Error> {
    let after = target.read()?;
    let back = match before.inverse(&report.applied, &report.added) {
        Ok(back) => back,
        Err(e) => {
            report.diagnostics.push(not_taken_back(&e.to_string()));
            report.leave_on(before, after);
            return Ok(report);
        }
    };
    let title = format!("Take back: {}", options.title);
    match target.apply(&title, &after, &back) {
        Ok(_) => {
            report.applied.clear();
            report.added.clear();
            report.warnings.clear();
            report.detached.clear();
            report.taken_back = true;
            let now = target.read()?;
            let left = now.content().differences(&before.content());
            if !left.is_empty() {
                let left: Vec<&str> = left.iter().map(|d| d.area.as_str()).collect();
                let text = format!("taken back, but not all is as before: {}", left.join(", "));
                let note = Diagnostic::warning("edit.taken-back-differs", text);
                let note = left.into_iter().fold(note, Diagnostic::about);
                report.diagnostics.push(note);
            }
            report.board = Some(now);
        }
        Err(ApplyError::Changed) => {
            let note = not_taken_back("the board was changed again in the meantime");
            report.diagnostics.push(note);
            // What is known already is no reason to fail when the board cannot be read once more.
            report.leave_on(before, target.read().unwrap_or(after));
        }
        Err(ApplyError::Failed(e)) => return Err(e),
    }
    Ok(report)
}
