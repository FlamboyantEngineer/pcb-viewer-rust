//! What an edited model is checked for.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use super::EditError;
use super::model::{Model, Totals, body_totals, is_closed, triangles_of, volume_from};
use super::overlap::{Skin, open_sides};
use super::reason::Inferred;
use crate::feature::Feature;
use crate::loaders::ModelError;
use crate::math::{Mat4, apply};
use crate::step::TOLERANCE_MM;
use crate::step::source::{BodyKind, Bounds, Face, Source, bounds, distance};
use crate::step::surgery::{Edited, pieces};

/// What a [`Check`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum CheckKind {
    /// The bytes read back with the bodies the edit was to give.
    Reimport,
    /// Nothing changed outside the target.
    Unrelated,
    /// Every edge of a solid has a face on both sides, and each of its shells is one piece.
    Closed,
    /// All faces of a solid look outward.
    Orientation,
    /// Every face can be drawn.
    Drawn,
    /// The drawn faces of a solid leave no gap.
    Watertight,
    /// No new face passes through another one of its body, or lies on it back to back.
    Crossing,
    /// No body reaches into another.
    Overlap,
    /// The volume is that of before, where the edit should keep it.
    Volume,
    /// The size is plausible against the model before.
    Size,
    /// What the file said about parts that are gone.
    Remarks,
}

impl CheckKind {
    /// A stable name, the one in the serde form, such as `reimport`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Reimport => "reimport",
            Self::Unrelated => "unrelated",
            Self::Closed => "closed",
            Self::Orientation => "orientation",
            Self::Drawn => "drawn",
            Self::Watertight => "watertight",
            Self::Crossing => "crossing",
            Self::Overlap => "overlap",
            Self::Volume => "volume",
            Self::Size => "size",
            Self::Remarks => "remarks",
        }
    }
}

/// How a check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum State {
    /// Nothing wrong.
    Passed,
    /// Something to look at that does not prevent accepting.
    Warning,
    /// A mistake: the candidate cannot be accepted.
    Failed,
    /// Could not be told; the message says why.
    NotChecked,
}

impl State {
    /// A stable name, the one in the serde form, such as `passed`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Warning => "warning",
            Self::Failed => "failed",
            Self::NotChecked => "not_checked",
        }
    }
}

/// One thing that was looked at.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Check {
    /// What.
    pub kind: CheckKind,
    /// How it ended.
    pub state: State,
    /// For a person or an agent to act on.
    pub message: String,
    /// The features of the edited model it is about; of the active one for [`CheckKind::Unrelated`].
    pub features: Vec<Feature>,
    /// The tolerance it was made with, millimetres.
    pub tolerance_mm: Option<f64>,
}

/// The outcome of an edit.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Report {
    /// The checks.
    pub checks: Vec<Check>,
    /// The active model.
    pub before: Totals,
    /// The edited one.
    pub after: Totals,
    /// The bodies of the edited model that the edit changed or added.
    pub bodies: Vec<u64>,
    /// What was chosen by the edit. All other geometry is from the file or from the caller.
    pub inferred: Vec<Inferred>,
}

impl Report {
    /// Whether no check failed.
    pub fn is_acceptable(&self) -> bool {
        self.checks.iter().all(|c| c.state != State::Failed)
    }

    /// How a check ended; the worst when it was made for several bodies.
    pub fn state(&self, kind: CheckKind) -> Option<State> {
        let states = self.checks.iter().filter(|c| c.kind == kind);
        let worst = [
            State::Failed,
            State::NotChecked,
            State::Warning,
            State::Passed,
        ];
        states
            .map(|c| c.state)
            .min_by_key(|s| worst.iter().position(|w| w == s))
    }
}

/// How deep geometry may reach into other geometry before it counts: twice what the triangles may
/// be off their surfaces.
const DEPTH_MM: f64 = 2.0 * TOLERANCE_MM;

/// How far apart corners of triangles may be that count as one.
const JOINT_MM: f64 = 1e-4;

struct Checks(Vec<Check>);

impl Checks {
    fn add(&mut self, kind: CheckKind, state: State, message: impl Into<String>) -> &mut Check {
        let at = self.0.len();
        self.0.push(Check {
            kind,
            state,
            message: message.into(),
            features: Vec::new(),
            tolerance_mm: None,
        });
        &mut self.0[at]
    }
}

pub(super) fn report(
    active: &Model,
    model: &Model,
    edited: Option<&Edited>,
    targets: &BTreeSet<u64>,
    stop: &AtomicBool,
) -> Result<Report, EditError> {
    let before = active.totals().map_err(EditError::Damaged)?;
    let after = model.totals().map_err(EditError::Reimport)?;
    let mut checks = Checks(Vec::new());
    let mut out = Report {
        checks: Vec::new(),
        before,
        after,
        bodies: Vec::new(),
        inferred: edited.map_or_else(Vec::new, |e| e.inferred.clone()),
    };
    let Some(new) = model.source() else {
        checks.add(CheckKind::Reimport, State::Passed, "the file reads");
        size(&mut checks, &before, &after, false);
        checks.add(
            CheckKind::Closed,
            State::NotChecked,
            "the file has triangles alone, so that solids cannot be told",
        );
        out.checks = checks.0;
        return Ok(out);
    };
    let bodies: BTreeSet<u64> = edited.map_or_else(
        || new.bodies().keys().copied().collect(),
        |e| e.bodies.clone(),
    );
    out.bodies = bodies.iter().copied().collect();
    let missing: Vec<Feature> = bodies
        .iter()
        .filter(|b| !new.bodies().contains_key(b))
        .map(|b| Feature::Body(*b))
        .collect();
    if missing.is_empty() {
        let message = format!("the file reads back with {} bodies", new.bodies().len());
        checks.add(CheckKind::Reimport, State::Passed, message);
    } else {
        let message = "bodies of the edit are not in the file that was written";
        checks
            .add(CheckKind::Reimport, State::Failed, message)
            .features = missing;
    }
    if let (Some(edited), Some(old)) = (edited, active.source()) {
        unrelated(&mut checks, old, new, edited, targets);
        for (id, kind) in &edited.lost {
            let message = format!("#{id} {kind} was about a part that is gone, and went with it");
            checks.add(CheckKind::Remarks, State::Warning, message);
        }
        if !edited.split.is_empty() {
            volume(&mut checks, old, new, targets, &bodies).map_err(EditError::Reimport)?;
        }
    }
    let all_faces: BTreeSet<u64> = new.faces().keys().copied().collect();
    let old = active.source();
    let change = Change {
        new_faces: edited.map_or(&all_faces, |e| &e.faces),
        is_given: edited.is_none_or(|e| e.is_given),
        old: old.filter(|_| edited.is_some()),
        was_inside_out: old.is_some_and(|old| {
            let mut targets = targets.iter();
            targets.any(|b| body_totals(old, *b).is_ok_and(|t| t.volume.is_some_and(|v| v <= 0.0)))
        }),
    };
    let mut skins = Skins(BTreeMap::new());
    for &body in bodies.iter().filter(|b| new.bodies().contains_key(b)) {
        if stop.load(Ordering::Relaxed) {
            return Err(EditError::Cancelled);
        }
        check_body(&mut checks, new, body, &change, &mut skins).map_err(EditError::Reimport)?;
    }
    overlaps(
        &mut checks,
        new,
        &bodies,
        edited.is_some(),
        &mut skins,
        stop,
    )?;
    let keeps_size =
        edited.is_some_and(|e| !e.split.is_empty() || e.bodies.iter().all(|b| targets.contains(b)));
    size(&mut checks, &before, &after, keeps_size);
    out.checks = checks.0;
    Ok(out)
}

fn size(checks: &mut Checks, before: &Totals, after: &Totals, keeps: bool) {
    let long = |b: Bounds| distance(b.0, b.1);
    let (old, new) = (long(before.bounds), long(after.bounds));
    let text = |b: Bounds| {
        let [x, y, z]: [f64; 3] = std::array::from_fn(|k| b.1[k] - b.0[k]);
        format!("{x:.3} x {y:.3} x {z:.3} mm")
    };
    let (was, is) = (text(before.bounds), text(after.bounds));
    let grew = (0..3).any(|k| {
        after.bounds.0[k] < before.bounds.0[k] - DEPTH_MM
            || after.bounds.1[k] > before.bounds.1[k] + DEPTH_MM
    });
    let ratio = new / old;
    let check = if !(0.2..=5.0).contains(&ratio) {
        checks.add(
            CheckKind::Size,
            State::Warning,
            format!("the model was {was} and is {is}; is its unit right?"),
        )
    } else if keeps && grew {
        checks.add(
            CheckKind::Size,
            State::Warning,
            format!("the model reaches further than before: it was {was} and is {is}"),
        )
    } else {
        let message = format!("the model was {was} and is {is}");
        checks.add(CheckKind::Size, State::Passed, message)
    };
    check.tolerance_mm = Some(DEPTH_MM);
}

/// Whether two faces are the same but for the numbers of their edges, and the shell they are in.
fn same_face((old, a): (&Source, &Face), (new, b): (&Source, &Face)) -> bool {
    a.surface == b.surface
        && a.is_along_normal == b.is_along_normal
        && a.color == b.color
        && a.loops.len() == b.loops.len()
        && a.loops.iter().zip(&b.loops).all(|(a, b)| {
            a.is_outer == b.is_outer
                && a.edges.len() == b.edges.len()
                && a.edges.iter().zip(&b.edges).all(|(a, b)| {
                    let (x, y) = (old.edges().get(&a.edge), new.edges().get(&b.edge));
                    let same = x
                        .zip(y)
                        .is_some_and(|(x, y)| (x.ends, &x.curve) == (y.ends, &y.curve));
                    a.forward == b.forward && same
                })
        })
}

fn unrelated(
    checks: &mut Checks,
    old: &Source,
    new: &Source,
    edited: &Edited,
    targets: &BTreeSet<u64>,
) {
    let mut wrong: Vec<Feature> = Vec::new();
    for (id, body) in old.bodies().iter().filter(|(id, _)| !targets.contains(id)) {
        if new.bodies().get(id) != Some(body) {
            wrong.push(Feature::Body(*id));
        }
    }
    let expected = |id: &u64| edited.bodies.contains(id) || old.bodies().contains_key(id);
    let strange = new.bodies().keys().filter(|id| !expected(id));
    wrong.extend(strange.map(|id| Feature::Body(*id)));
    // The faces that a target keeps are those that are still there.
    for (id, face) in old.faces() {
        let of_target = old
            .body_of(Feature::Face(*id))
            .is_some_and(|b| targets.contains(&b));
        let same = match new.faces().get(id) {
            Some(now) => same_face((old, face), (new, now)),
            None => of_target,
        };
        if !same {
            wrong.push(Feature::Face(*id));
        }
    }
    let products = |s: &Source| -> Vec<_> {
        let all = s.products().iter();
        all.map(|(id, p)| (*id, p.name.clone(), p.children.clone()))
            .collect()
    };
    let same_assembly = products(old) == products(new);
    if wrong.is_empty() && same_assembly {
        let message = "bodies, faces, colours and places outside the target are as before";
        checks.add(CheckKind::Unrelated, State::Passed, message);
    } else {
        let message = if same_assembly {
            "something changed outside the target"
        } else {
            "the assembly of the file changed"
        };
        checks
            .add(CheckKind::Unrelated, State::Failed, message)
            .features = wrong;
    }
}

fn volume(
    checks: &mut Checks,
    old: &Source,
    new: &Source,
    before: &BTreeSet<u64>,
    after: &BTreeSet<u64>,
) -> Result<(), ModelError> {
    // Where the triangles leave a gap a sum depends on the point it is taken from, so that all are
    // taken from one.
    let first = before.first().map(|b| body_totals(old, *b)).transpose()?;
    let from = first.map_or([0.0; 3], |t| t.bounds.0);
    let sum = |source: &Source, bodies: &BTreeSet<u64>| {
        let mut sum = Some(0.0);
        for body in bodies.iter().filter(|b| source.bodies().contains_key(b)) {
            let own = volume_from(source, *body, from)?;
            sum = sum.zip(own).map(|(a, b)| a + b);
        }
        Ok::<_, ModelError>(sum)
    };
    let (Some(was), Some(is)) = (sum(old, before)?, sum(new, after)?) else {
        let message = "a body is not closed or not wholly drawn, so that it has no volume";
        checks.add(CheckKind::Volume, State::NotChecked, message);
        return Ok(());
    };
    let state = if (was - is).abs() <= 1e-6 * was.abs() {
        State::Passed
    } else {
        State::Failed
    };
    let message = format!("the bodies had {was:.6} mm³ together and have {is:.6} mm³");
    checks.add(CheckKind::Volume, state, message);
    Ok(())
}

/// The bodies as they are drawn, made when they are first compared.
struct Skins(BTreeMap<u64, Skin>);

impl Skins {
    fn add(&mut self, source: &Source, body: u64) -> Result<(), ModelError> {
        if let Entry::Vacant(place) = self.0.entry(body) {
            place.insert(Skin::new(&triangles_of(source, body)?));
        }
        Ok(())
    }
}

/// What is to be held against an edit.
struct Change<'a> {
    new_faces: &'a BTreeSet<u64>,
    /// Whether the new faces came as a body or a file of its own. What is wrong with them was so
    /// before the edit.
    is_given: bool,
    /// The model before, when it has something to do with this one.
    old: Option<&'a Source>,
    was_inside_out: bool,
}

impl Change<'_> {
    /// The grade of a defect, by whether it is one of a new face.
    fn grade(&self, is_new: bool) -> State {
        if is_new && !self.is_given {
            State::Failed
        } else {
            State::Warning
        }
    }
}

/// The checks of one body that the edit changed.
fn check_body(
    checks: &mut Checks,
    source: &Source,
    body: u64,
    change: &Change,
    skins: &mut Skins,
) -> Result<(), ModelError> {
    let read = &source.bodies()[&body];
    let name = Feature::Body(body);
    let is_solid = read.kind == BodyKind::Solid;
    // In how many pieces a shell is.
    let parts = |of: &Source, shell: u64| {
        let whole = BTreeSet::new();
        pieces(of, shell, &of.uses(shell, &whole), &whole).len()
    };
    let is_new = |face: &u64| change.new_faces.contains(face);
    let mut fell_apart = None;
    let mut open = Vec::new();
    let mut turned = Vec::new();
    let mut is_turned_by_edit = false;
    for shell in &read.shells {
        let old = change.old.filter(|o| o.shells().contains_key(shell));
        let before = old.map(|o| o.uses(*shell, &BTreeSet::new()));
        let count = parts(source, *shell);
        if is_solid && count > 1 {
            fell_apart = Some(change.grade(count > old.map_or(1, |o| parts(o, *shell))));
        }
        for (edge, uses) in source.uses(*shell, &BTreeSet::new()) {
            match uses[..] {
                [(_, a), (_, b)] if a != b => {}
                [(a, _), (b, _)] => {
                    is_turned_by_edit |= is_new(&a) || is_new(&b);
                    turned.push(Feature::Edge(edge));
                }
                _ => {
                    let was = before.as_ref().and_then(|b| b.get(&edge));
                    let was_open = was.is_some_and(|u| u.len() == uses.len());
                    open.push((was_open, Feature::Edge(edge)));
                }
            }
        }
    }
    let opened = |(was, _): &(bool, Feature)| !was;
    let (state, message) = if let Some(state) = fell_apart.filter(|_| open.is_empty()) {
        (
            state,
            format!("{name} has a shell of several pieces that do not hang together"),
        )
    } else if open.is_empty() {
        (
            State::Passed,
            format!("{name} has faces on both sides of every edge"),
        )
    } else if !is_solid {
        (
            State::Warning,
            format!("{name} is an open surface with {} open edges", open.len()),
        )
    } else if open.iter().any(opened) {
        (
            State::Failed,
            format!("{name} is not closed: {} edges are open", open.len()),
        )
    } else {
        (
            State::Warning,
            format!(
                "{name} still has {} edges that were open before",
                open.len()
            ),
        )
    };
    let was_open = !open.is_empty();
    checks.add(CheckKind::Closed, state, message).features =
        open.into_iter().map(|(_, e)| e).collect();
    let triangles = triangles_of(source, body)?;
    let totals = body_totals(source, body)?;
    let inside_out = totals.volume.is_some_and(|v| v <= 0.0);
    let (state, message) = match (turned.is_empty(), inside_out) {
        (false, _) => (
            change.grade(is_turned_by_edit),
            format!("faces of {name} disagree on where outside is"),
        ),
        (true, true) => (
            change.grade(!change.was_inside_out),
            format!("{name} is inside out"),
        ),
        (true, false) if is_solid && totals.volume.is_none() => (
            State::NotChecked,
            format!("faces of {name} agree with each other; it has no volume to tell outside by"),
        ),
        (true, false) => (State::Passed, format!("faces of {name} look outward")),
    };
    checks.add(CheckKind::Orientation, state, message).features = turned;
    let faces = source.faces_of(name);
    let mut not_drawn = faces;
    not_drawn.retain(|f| source.is_drawn(*f) == Ok(false));
    let (state, message) = match (not_drawn.len(), not_drawn.iter().any(is_new)) {
        (0, _) => (State::Passed, format!("every face of {name} can be drawn")),
        (n, true) => (
            change.grade(true),
            format!("{n} faces of {name} cannot be cut into triangles"),
        ),
        (n, false) => (
            change.grade(false),
            format!("{n} faces of {name} could not be cut into triangles before either"),
        ),
    };
    let check = checks.add(CheckKind::Drawn, state, message);
    check.features = not_drawn.iter().map(|f| Feature::Face(*f)).collect();
    check.tolerance_mm = Some(TOLERANCE_MM);
    if is_solid && !was_open && not_drawn.is_empty() {
        let gaps = open_sides(triangles.iter().map(|(_, t)| *t), JOINT_MM);
        let (state, message) = if gaps == 0 {
            (
                State::Passed,
                format!("the triangles of {name} leave no gap"),
            )
        } else {
            (
                State::Warning,
                format!("{gaps} sides of triangles of {name} meet no other, though its edges do"),
            )
        };
        checks
            .add(CheckKind::Watertight, state, message)
            .tolerance_mm = Some(JOINT_MM);
    }
    skins.add(source, body)?;
    let skin = &skins.0[&body];
    let (state, message, pair) = if let Some((a, b)) = skin.crossing(change.new_faces, DEPTH_MM) {
        (
            change.grade(true),
            format!("faces #{a} and #{b} pass through each other"),
            vec![a, b],
        )
    } else if let Some((a, b)) = skin.back_to_back(change.new_faces, JOINT_MM) {
        (
            change.grade(true),
            format!("{name} has no thickness between two faces that lie on each other"),
            vec![a, b],
        )
    } else {
        (
            State::Passed,
            format!("no new face of {name} crosses another"),
            Vec::new(),
        )
    };
    let check = checks.add(CheckKind::Crossing, state, message);
    check.features = pair.into_iter().map(Feature::Face).collect();
    check.tolerance_mm = Some(DEPTH_MM);
    Ok(())
}

/// Whether bodies that changed reach into others. Between two of an edit that is a mistake; with a
/// body that was there before, or in a file as it was given, it may be meant.
fn overlaps(
    checks: &mut Checks,
    source: &Source,
    changed: &BTreeSet<u64>,
    is_edit: bool,
    skins: &mut Skins,
    stop: &AtomicBool,
) -> Result<(), EditError> {
    struct Placed<'a> {
        body: u64,
        at: &'a Mat4,
        around: Bounds,
        is_closed: bool,
    }
    let mut placed = Vec::new();
    for (&id, body) in source.bodies() {
        let own = triangles_of(source, id).map_err(EditError::Reimport)?;
        let is_closed = body.kind == BodyKind::Solid && is_closed(source, id);
        for at in &body.placements {
            let corners = own.iter().flat_map(|(_, t)| *t).map(|p| apply(at, p));
            if let Some(around) = bounds(corners) {
                placed.push(Placed {
                    body: id,
                    at,
                    around,
                    is_closed,
                });
            }
        }
    }
    placed.sort_by(|a, b| a.around.0[0].total_cmp(&b.around.0[0]));
    // Pairs that both came from the edit, and all others.
    let mut found: [BTreeSet<(u64, u64)>; 2] = Default::default();
    for (i, a) in placed.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Err(EditError::Cancelled);
        }
        let before_end = |b: &&Placed| b.around.0[0] < a.around.1[0] - DEPTH_MM;
        for b in placed[i + 1..].iter().take_while(before_end) {
            let (one, other) = (changed.contains(&a.body), changed.contains(&b.body));
            let apart = (0..3).any(|k| {
                a.around.0[k] >= b.around.1[k] - DEPTH_MM
                    || b.around.0[k] >= a.around.1[k] - DEPTH_MM
            });
            if !(one || other) || apart {
                continue;
            }
            for body in [a.body, b.body] {
                skins.add(source, body).map_err(EditError::Reimport)?;
            }
            let (skin, beside) = (&skins.0[&a.body], &skins.0[&b.body]);
            let there = (beside, b.at, b.is_closed);
            if skin.shares_room(a.at, a.is_closed, there, DEPTH_MM) {
                let is_mistake = one && other && is_edit;
                let pair = (a.body.min(b.body), a.body.max(b.body));
                found[usize::from(!is_mistake)].insert(pair);
            }
        }
    }
    let is_clear = found.iter().all(BTreeSet::is_empty);
    for (pairs, state) in found.iter().zip([State::Failed, State::Warning]) {
        let Some((a, b)) = pairs.first() else {
            continue;
        };
        let more = match pairs.len() - 1 {
            0 => String::new(),
            n => format!(", and {n} more pairs do"),
        };
        let message = format!("bodies #{a} and #{b} share room{more}");
        let check = checks.add(CheckKind::Overlap, state, message);
        let bodies: BTreeSet<u64> = pairs.iter().flat_map(|(a, b)| [*a, *b]).collect();
        check.features = bodies.into_iter().map(Feature::Body).collect();
        check.tolerance_mm = Some(DEPTH_MM);
    }
    if is_clear {
        let message = "no changed body reaches into another";
        checks
            .add(CheckKind::Overlap, State::Passed, message)
            .tolerance_mm = Some(DEPTH_MM);
    }
    Ok(())
}
