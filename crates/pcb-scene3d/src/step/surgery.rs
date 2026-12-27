//! Edits of the exact geometry of a STEP file: closing a hole, sewing in other faces, cutting a
//! body in two, putting other bodies in, and taking a part out as a file of its own.
//!
//! Each works on the text ([`Draft`]), so that what it does not touch stays as written, and checks
//! only what it needs to know where to cut. Whether the outcome is sound is told by reading it
//! again (`crate::edit`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::source::{
    BodyKind, Coedge, Flat, Frame, OpenLoop, SEW_MM, Shape, Source, Surface, Vec3, distance, half,
    plane_through,
};
use super::text::{Draft, Name, last_name, real, string};
use super::{Index, TOLERANCE_MM};
use crate::edit::EditError;
use crate::feature::Feature;
use crate::loaders::ModelError;
use crate::math::{Mat4, apply, cross, dot, sub};
use crate::nearest::between_segments;

/// What an edit made.
#[derive(Default)]
pub(crate) struct Edited {
    /// The new file.
    pub text: String,
    /// The bodies of the new file that it changed or added.
    pub bodies: BTreeSet<u64>,
    /// The faces of the new file that were not in the old one.
    pub faces: BTreeSet<u64>,
    /// Whether these bodies came as they are from outside.
    pub is_given: bool,
    /// What became several.
    pub split: BTreeMap<Feature, Vec<Feature>>,
    /// What was chosen here, rather than read or given.
    pub inferred: Vec<String>,
    /// Remarks in the file about what is gone.
    pub lost: Vec<(u64, String)>,
}

fn draft(source: &Source) -> Result<Draft<'_>, EditError> {
    Draft::new(source.text()).ok_or_else(|| {
        EditError::Unsupported("two entities of the file have the same number".to_owned())
    })
}

fn needed_by(draft: &Draft, user: u64) -> EditError {
    EditError::Unsupported(format!(
        "#{user} {} still needs what would be removed",
        draft.kind(user)
    ))
}

fn boundary(message: impl Into<String>, edges: impl IntoIterator<Item = u64>) -> EditError {
    EditError::Boundary {
        message: message.into(),
        edges: edges.into_iter().collect(),
        gap_mm: None,
    }
}

/// The entity by which a shell names a face.
pub(super) fn listed(draft: &Draft, face: u64) -> u64 {
    let users = draft.users(face);
    let oriented = users
        .into_iter()
        .find(|u| draft.kind(*u) == "ORIENTED_FACE");
    oriented.unwrap_or(face)
}

/// Puts entities into a list in place of others, or behind `last` when it takes none out.
pub(super) fn exchange(
    draft: &mut Draft,
    list: u64,
    out: &BTreeSet<u64>,
    last: Option<u64>,
    new: &[u64],
) {
    let mut left = Some(new.to_vec());
    draft.rename(list, |n| {
        if out.contains(&n) {
            left.take().map_or(Name::Drop, Name::Be)
        } else if out.is_empty() && last == Some(n) {
            let new = left.take().unwrap_or_default();
            Name::Be([vec![n], new].concat())
        } else {
            Name::Keep
        }
    });
}

/// The representations that list an item.
pub(super) fn holders(draft: &Draft, item: u64) -> Vec<u64> {
    let mut users = draft.users(item);
    users.retain(|u| {
        let kind = draft.kind(*u);
        kind.ends_with("SHAPE_REPRESENTATION") || kind == "REPRESENTATION"
    });
    users
}

/// Gives an item the look of another one, unless that has none of its own.
fn style_like(draft: &mut Draft, like: u64, item: u64) -> bool {
    let styles = draft.styles_of(like);
    for style in &styles {
        let new = draft.plain_style(*style, |n| {
            if n == like {
                Name::Be(vec![item])
            } else {
                Name::Keep
            }
        });
        let new = draft.add(&new);
        for list in draft.users(*style) {
            if draft.kind(list) == "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION" {
                exchange(draft, list, &BTreeSet::new(), Some(*style), &[new]);
            }
        }
    }
    !styles.is_empty()
}

/// A flat face to be: its outer loop and the loops of its holes.
struct Cap {
    plane: Frame,
    loops: Vec<OpenLoop>,
}

/// The points along a loop.
fn line_of(source: &Source, shape: &Shape, edges: &[Coedge]) -> Vec<Vec3> {
    let mut out: Vec<Vec3> = Vec::new();
    for e in edges {
        let mut points = source.chords(shape, e.edge);
        if !e.forward {
            points.reverse();
        }
        let skip = usize::from(!out.is_empty());
        out.extend(points.into_iter().skip(skip));
    }
    out
}

fn is_inside(plane: &Frame, outline: &[Vec3], p: Vec3) -> bool {
    let y = cross(plane.axis, plane.reference);
    let flat = |p: Vec3| {
        let d = sub(p, plane.origin);
        [dot(d, plane.reference), dot(d, y)]
    };
    let p = flat(p);
    let mut inside = false;
    for pair in outline.windows(2) {
        let (a, b) = (flat(pair[0]), flat(pair[1]));
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

/// A point of `line` that is not on `outline`, where being inside means something.
fn point_off(line: &[Vec3], outline: &[Vec3]) -> Option<Vec3> {
    let middles = line.windows(2).map(|p| half(p[0], p[1]));
    let mut points = line.iter().copied().chain(middles);
    points.find(|p| {
        outline.windows(2).all(|side| {
            let (_, near) = between_segments((*p, *p), (side[0], side[1]));
            distance(*p, near) > SEW_MM
        })
    })
}

/// A loop that has its place among the caps.
struct Placed {
    plane: Frame,
    outline: Vec<Vec3>,
    cap: usize,
    is_hole: bool,
}

/// The flat faces that close some loops: each loop on its own, or as a hole of the one around it.
/// What stands in a hole is a face again.
fn caps(source: &Source, shape: &Shape, loops: Vec<OpenLoop>) -> Result<Vec<Cap>, EditError> {
    let mut found = Vec::new();
    for open in loops {
        let ids: Vec<u64> = open.edges.iter().map(|e| e.edge).collect();
        if !open.is_closed {
            return Err(boundary("these edges do not close a loop", ids));
        }
        let line = line_of(source, shape, &open.edges);
        let Some(Flat { frame, off, area }) = plane_through(&line) else {
            return Err(boundary("these edges enclose no area", ids));
        };
        if off > SEW_MM {
            return Err(EditError::Boundary {
                message: "these edges do not lie in a plane; give the face as STEP".to_owned(),
                edges: ids,
                gap_mm: Some(off),
            });
        }
        found.push((area, frame, line, open));
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut caps: Vec<Cap> = Vec::new();
    let mut placed: Vec<Placed> = Vec::new();
    for (_, plane, outline, open) in found {
        let is_around = |other: &&Placed| {
            let off = outline
                .iter()
                .map(|p| dot(sub(*p, other.plane.origin), other.plane.axis).abs());
            off.fold(0.0, f64::max) <= SEW_MM
                && point_off(&outline, &other.outline)
                    .is_some_and(|p| is_inside(&other.plane, &other.outline, p))
        };
        // The smallest one around it is the one it lies in.
        let around = placed.iter().rev().find(is_around);
        let (cap, is_hole) = match around.filter(|a| !a.is_hole) {
            Some(around) if dot(around.plane.axis, plane.axis) < 0.0 => (around.cap, true),
            Some(_) => {
                return Err(boundary(
                    "one loop lies in another and runs the same way, so that neither is a hole",
                    open.edges.iter().map(|e| e.edge),
                ));
            }
            None => (caps.len(), false),
        };
        if is_hole {
            caps[cap].loops.push(open);
        } else {
            caps.push(Cap {
                plane,
                loops: vec![open],
            });
        }
        placed.push(Placed {
            plane,
            outline,
            cap,
            is_hole,
        });
    }
    Ok(caps)
}

/// Writes a flat face. `edge` gives the entity for each edge, and `is_turned` is that of the shell.
fn write_cap(
    draft: &mut Draft,
    cap: &Cap,
    mm_per_unit: f64,
    is_turned: bool,
    edge: impl Fn(u64) -> u64,
) -> u64 {
    let triple = |kind: &str, v: Vec3| {
        let [x, y, z] = v.map(real);
        format!("{kind}('',({x},{y},{z}))")
    };
    let sign = if is_turned { -1.0 } else { 1.0 };
    let origin = cap.plane.origin.map(|v| v / mm_per_unit);
    let origin = draft.add(&triple("CARTESIAN_POINT", origin));
    let axis = draft.add(&triple("DIRECTION", cap.plane.axis.map(|v| v * sign)));
    let across = draft.add(&triple("DIRECTION", cap.plane.reference));
    let frame = draft.add(&format!(
        "AXIS2_PLACEMENT_3D('',#{origin},#{axis},#{across})"
    ));
    let plane = draft.add(&format!("PLANE('',#{frame})"));
    let mut bounds = Vec::new();
    for (i, open) in cap.loops.iter().enumerate() {
        let mut edges: Vec<Coedge> = open.edges.clone();
        if is_turned {
            edges.reverse();
        }
        let mut named = Vec::new();
        for e in edges {
            let sense = if e.forward == is_turned { "F" } else { "T" };
            let id = edge(e.edge);
            let o = draft.add(&format!("ORIENTED_EDGE('',*,*,#{id},.{sense}.)"));
            named.push(format!("#{o}"));
        }
        let around = draft.add(&format!("EDGE_LOOP('',({}))", named.join(",")));
        let kind = if i == 0 {
            "FACE_OUTER_BOUND"
        } else {
            "FACE_BOUND"
        };
        let bound = draft.add(&format!("{kind}('',#{around},.T.)"));
        bounds.push(format!("#{bound}"));
    }
    draft.add(&format!(
        "ADVANCED_FACE('',({}),#{plane},.T.)",
        bounds.join(",")
    ))
}

fn cap_note(cap: &Cap) -> String {
    let [x, y, z] = cap.plane.origin;
    let [a, b, c] = cap.plane.axis;
    format!(
        "flat face through ({x:.4}, {y:.4}, {z:.4}) mm facing ({a:.4}, {b:.4}, {c:.4}), fitted to \
         the edges around it"
    )
}

/// The loops to fill in a shell: all of those that `edges` names, or that removing `gone` opens.
fn loops_to_fill(
    source: &Source,
    shell: u64,
    gone: &BTreeSet<u64>,
    edges: &BTreeSet<u64>,
) -> Result<Vec<OpenLoop>, EditError> {
    let all = source.open_loops_without(shell, gone);
    let freed: BTreeSet<u64> = gone
        .iter()
        .filter_map(|f| source.faces().get(f))
        .flat_map(|f| f.edges().map(|e| e.edge))
        .collect();
    if edges.is_empty() && gone.is_empty() {
        let candidates = all
            .iter()
            .map(|l| l.edges.iter().map(|e| e.edge).collect())
            .collect();
        return Err(EditError::Ambiguous {
            message: "name the edges of the hole to close".to_owned(),
            candidates,
        });
    }
    let wanted = if edges.is_empty() { &freed } else { edges };
    let mut left: BTreeSet<u64> = edges.clone();
    let mut out = Vec::new();
    for open in all {
        let own: Vec<u64> = open.edges.iter().map(|e| e.edge).collect();
        if !own.iter().any(|e| wanted.contains(e)) {
            continue;
        }
        let missing: Vec<u64> = own.iter().filter(|e| !left.contains(e)).copied().collect();
        if !edges.is_empty() && !missing.is_empty() {
            return Err(boundary("the hole has these edges too", missing));
        }
        for e in own {
            left.remove(&e);
        }
        out.push(open);
    }
    if !left.is_empty() {
        return Err(boundary(
            "these edges have a face on both sides, or are not in the shell",
            left,
        ));
    }
    if out.is_empty() {
        return Err(boundary("there is no hole here", freed));
    }
    Ok(out)
}

/// The faces to take out of a shell, and the shell. All are of one shell.
fn shell_of(
    source: &Source,
    gone: &BTreeSet<u64>,
    edges: &BTreeSet<u64>,
) -> Result<u64, EditError> {
    let of_faces = gone.iter().map(|f| source.faces().get(f).map(|f| f.shell));
    let of_edges = edges.iter().map(|e| {
        let faces = source.faces_of(Feature::Edge(*e));
        faces
            .first()
            .and_then(|f| source.faces().get(f))
            .map(|f| f.shell)
    });
    let shells: BTreeSet<Option<u64>> = of_faces.chain(of_edges).collect();
    match shells.iter().collect::<Vec<_>>()[..] {
        [Some(shell)] => Ok(*shell),
        [] => Err(EditError::Ambiguous {
            message: "name faces to replace, or the edges of a hole".to_owned(),
            candidates: Vec::new(),
        }),
        _ => Err(boundary(
            "the faces and edges are not all of one shell",
            edges.iter().copied(),
        )),
    }
}

/// The name of an entity as the file writes it, without its quotes.
fn name_of(statement: &str) -> String {
    let Some((_, rest)) = statement.split_once('\'') else {
        return String::new();
    };
    let mut end = 0;
    while let Some(at) = rest[end..].find('\'') {
        end += at;
        if !rest[end + 1..].starts_with('\'') {
            break;
        }
        end += 2;
    }
    rest[..end].to_owned()
}

/// Exchanges faces of a shell, and makes a solid of a surface model that becomes closed.
fn exchange_faces(
    draft: &mut Draft,
    source: &Source,
    shell: u64,
    gone: &BTreeSet<u64>,
    new: &[u64],
    is_closed: bool,
) -> Result<bool, EditError> {
    let read = &source.shells()[&shell];
    let out: BTreeSet<u64> = gone.iter().map(|f| listed(draft, *f)).collect();
    let last = read.faces.last().map(|f| listed(draft, *f));
    exchange(draft, shell, &out, last, new);
    let roots: BTreeSet<u64> = out.union(gone).copied().collect();
    draft
        .remove(&roots)
        .map_err(|user| needed_by(draft, user))?;
    let body = read.body;
    let is_model = draft.kind(body) == "SHELL_BASED_SURFACE_MODEL" && draft.users(shell) == [body];
    let is_only = source.bodies()[&body].shells.len() == 1;
    if !is_closed || !is_model || !is_only || draft.kind(shell) != "OPEN_SHELL" {
        return Ok(false);
    }
    draft.become_a(shell, "CLOSED_SHELL");
    let name = name_of(draft.statement(body));
    draft.set(
        body,
        format!("#{body}=MANIFOLD_SOLID_BREP('{name}',#{shell});"),
    );
    for holder in holders(draft, body) {
        if draft.kind(holder) == "MANIFOLD_SURFACE_SHAPE_REPRESENTATION" {
            draft.become_a(holder, "ADVANCED_BREP_SHAPE_REPRESENTATION");
        }
    }
    Ok(true)
}

/// Whether a shell has a face on both sides of each edge once some loops are filled.
fn closes(source: &Source, shell: u64, gone: &BTreeSet<u64>, filled: &[OpenLoop]) -> bool {
    let filled: BTreeSet<u64> = filled
        .iter()
        .flat_map(|l| l.edges.iter().map(|e| e.edge))
        .collect();
    let uses = source.uses(shell, gone);
    (uses.iter()).all(|(e, u)| u.len() + usize::from(filled.contains(e)) == 2)
}

const MADE_SOLID: &str = "the surface model is closed now and was made a solid";

/// Closes holes with flat faces: those with the given edges, or the ones that removing `gone` makes.
pub(crate) fn close(
    source: &Source,
    shape: &Shape,
    gone: &BTreeSet<u64>,
    edges: &BTreeSet<u64>,
) -> Result<Edited, EditError> {
    let shell = shell_of(source, gone, edges)?;
    let loops = loops_to_fill(source, shell, gone, edges)?;
    let is_closed = closes(source, shell, gone, &loops);
    let caps = caps(source, shape, loops)?;
    let mut draft = draft(source)?;
    let read = &source.shells()[&shell];
    let body = &source.bodies()[&read.body];
    let mut new = Vec::new();
    for cap in &caps {
        let face = write_cap(&mut draft, cap, body.mm_per_unit, read.is_turned, |e| e);
        let beside = cap.loops[0].edges.first().map(|e| e.edge);
        style_of_neighbour(&mut draft, source, gone, beside, face);
        new.push(face);
    }
    let made = exchange_faces(&mut draft, source, shell, gone, &new, is_closed)?;
    let mut inferred: Vec<String> = caps.iter().map(cap_note).collect();
    inferred.extend(made.then(|| MADE_SOLID.to_owned()));
    Ok(Edited {
        text: draft.finish(),
        bodies: BTreeSet::from([read.body]),
        faces: new.into_iter().collect(),
        inferred,
        lost: draft.lost,
        ..Edited::default()
    })
}

/// Colours a new face like the one it replaces or, without one, the one beside it.
fn style_of_neighbour(
    draft: &mut Draft,
    source: &Source,
    gone: &BTreeSet<u64>,
    edge: Option<u64>,
    face: u64,
) {
    let beside = edge.map_or_else(Vec::new, |e| source.faces_of(Feature::Edge(e)));
    let like = gone.iter().chain(&beside).copied().collect::<Vec<_>>();
    for like in like {
        if style_like(draft, like, face) {
            return;
        }
    }
}

/// Points at even distances along a line, from its start to its end.
fn along(line: &[Vec3]) -> [Vec3; 5] {
    let length: f64 = line.windows(2).map(|p| distance(p[0], p[1])).sum();
    std::array::from_fn(|k| {
        let mut left = length * k as f64 / 4.0;
        for pair in line.windows(2) {
            let step = distance(pair[0], pair[1]);
            if left <= step && step > 0.0 {
                let t = left / step;
                return std::array::from_fn(|i| pair[0][i] + t * (pair[1][i] - pair[0][i]));
            }
            left -= step;
        }
        line.last().copied().unwrap_or_default()
    })
}

/// How far apart two lines are, and whether they are closest in the same direction.
fn apart(one: &[Vec3], other: &[Vec3]) -> (f64, bool) {
    let (a, b) = (along(one), along(other));
    let most = |pairs: &mut dyn Iterator<Item = (&Vec3, &Vec3)>| {
        pairs.map(|(a, b)| distance(*a, *b)).fold(0.0, f64::max)
    };
    let same = most(&mut a.iter().zip(&b));
    let turned = most(&mut a.iter().zip(b.iter().rev()));
    (same.min(turned), same <= turned)
}

/// Sews the faces of another file into a shell, in place of `gone` or into the hole with `edges`.
pub(crate) fn sew(
    source: &Source,
    shape: &Shape,
    (gone, edges): (&BTreeSet<u64>, &BTreeSet<u64>),
    (patch, patch_shape): (&Source, &Shape),
) -> Result<Edited, EditError> {
    let shell = shell_of(source, gone, edges)?;
    let loops = loops_to_fill(source, shell, gone, edges)?;
    let [patch_shell] = patch.shells().keys().copied().collect::<Vec<_>>()[..] else {
        return Err(EditError::Unsupported(
            "the patch has to be the faces of one shell".to_owned(),
        ));
    };
    let is_closed = closes(source, shell, gone, &loops);
    // The needed edges with their direction, and the line of each.
    let mut needed: BTreeMap<u64, bool> = BTreeMap::new();
    for e in loops.iter().flat_map(|l| &l.edges) {
        needed.insert(e.edge, e.forward);
    }
    let lines: BTreeMap<u64, Vec<Vec3>> = needed
        .keys()
        .map(|e| (*e, source.chords(shape, *e)))
        .collect();
    let mut known: HashMap<u64, u64> = HashMap::new();
    let mut reversed = BTreeSet::new();
    let mut wrong_way = 0;
    let mut taken = BTreeSet::new();
    for e in patch.open_loops(patch_shell).iter().flat_map(|l| &l.edges) {
        let line = patch.chords(patch_shape, e.edge);
        let nearest = lines
            .iter()
            .filter(|(id, _)| !taken.contains(*id))
            .map(|(id, other)| (apart(&line, other), *id))
            .min_by(|a, b| a.0.0.total_cmp(&b.0.0));
        // Both lines are chords of their curves.
        let allowed = if line.len() > 2 {
            2.0 * TOLERANCE_MM
        } else {
            SEW_MM
        };
        let Some(((_, same), id)) = nearest.filter(|((gap, _), _)| *gap <= allowed) else {
            return Err(EditError::Boundary {
                message: format!(
                    "edge #{} of the patch meets no edge of the hole; the nearest one is named",
                    e.edge
                ),
                edges: nearest.map(|(_, id)| id).into_iter().collect(),
                gap_mm: nearest.map(|((gap, _), _)| gap),
            });
        };
        taken.insert(id);
        known.insert(e.edge, id);
        if !same {
            reversed.insert(e.edge);
        }
        let (own, theirs) = (
            patch.edges()[&e.edge].vertices,
            source.edges()[&id].vertices,
        );
        known.insert(own[0], theirs[usize::from(!same)]);
        known.insert(own[1], theirs[usize::from(same)]);
        // `open_loops` gives the direction that the other side needs.
        if (e.forward != same) != needed[&id] {
            wrong_way += 1;
        }
    }
    let unmet: Vec<u64> = needed
        .keys()
        .filter(|e| !taken.contains(e))
        .copied()
        .collect();
    if !unmet.is_empty() {
        return Err(boundary("the patch does not reach these edges", unmet));
    }
    if wrong_way > 0 {
        return Err(boundary(
            "the outside of the patch faces into the body; turn its faces over",
            taken,
        ));
    }
    let from = donor(patch)?;
    same_angles(source, patch)?;
    let mut draft = draft(source)?;
    let faces: Vec<u64> = patch.shells()[&patch_shell].faces.clone();
    let named: Vec<u64> = faces.iter().map(|f| listed(&from, *f)).collect();
    let read = &source.shells()[&shell];
    // The look of the whole patch, for faces without one of their own.
    let sewn = &patch.shells()[&patch_shell];
    let whole = [sewn.body, patch_shell]
        .map(|of| from.styles_of(of))
        .into_iter()
        .find(|styles| !styles.is_empty());
    let mut looks = Vec::new();
    for face in faces.iter().filter(|f| from.styles_of(**f).is_empty()) {
        looks.extend(whole.iter().flatten().map(|style| (*style, *face)));
    }
    let ids = import(&mut draft, &from, &named, &known, &looks, read.body);
    for (old, new) in &ids {
        if from.kind(*old) == "ORIENTED_EDGE" {
            let edge = from.closure(&[*old], &HashMap::new());
            if edge.iter().any(|e| reversed.contains(e)) {
                turn_over(&mut draft, *new);
            }
        }
    }
    let new: Vec<u64> = faces.iter().map(|f| ids[f]).collect();
    for (old, face) in faces.iter().zip(&new) {
        if patch.faces()[old].color.is_none() {
            style_of_neighbour(
                &mut draft,
                source,
                gone,
                needed.keys().next().copied(),
                *face,
            );
        }
    }
    let mut named: Vec<u64> = named.iter().map(|f| ids[f]).collect();
    // The outside of the patch is that of the body, whichever way each shell is used.
    if read.is_turned != sewn.is_turned {
        for face in &mut named {
            *face = turned_face(&mut draft, *face);
        }
    }
    let made = exchange_faces(&mut draft, source, shell, gone, &named, is_closed)?;
    Ok(Edited {
        text: draft.finish(),
        bodies: BTreeSet::from([read.body]),
        faces: new.into_iter().collect(),
        inferred: made.then(|| MADE_SOLID.to_owned()).into_iter().collect(),
        lost: draft.lost,
        ..Edited::default()
    })
}

/// Turns an `ORIENTED_EDGE` or `ORIENTED_FACE` over.
fn turn_over(draft: &mut Draft, id: u64) {
    let text = draft.statement(id);
    let turned = [(".T.", ".F."), (".F.", ".T.")]
        .into_iter()
        .filter_map(|(from, to)| text.rfind(from).map(|at| (at, to)))
        .max_by_key(|(at, _)| *at);
    if let Some((at, to)) = turned {
        let mut text = text.to_owned();
        text.replace_range(at..at + 3, to);
        draft.set(id, text);
    }
}

/// What a shell names for a face that it has with its other side out. `listed` is what named it.
fn turned_face(draft: &mut Draft, listed: u64) -> u64 {
    if draft.kind(listed) == "ORIENTED_FACE" {
        turn_over(draft, listed);
        return listed;
    }
    draft.add(&format!("ORIENTED_FACE('',*,#{listed},.F.)"))
}

fn donor(source: &Source) -> Result<Draft<'_>, EditError> {
    Draft::new(source.text()).ok_or(EditError::Damaged(ModelError::Damaged))
}

/// Brings entities of another file in with what they are made of and how they look. `looks` has
/// more styles, each with the entity that it is to be for.
fn import(
    draft: &mut Draft,
    from: &Draft,
    roots: &[u64],
    known: &HashMap<u64, u64>,
    looks: &[(u64, u64)],
    beside: u64,
) -> HashMap<u64, u64> {
    let mut ids = from.closure(roots, known);
    let own = ids.iter().flat_map(|id| {
        let styles = from.styles_of(*id).into_iter();
        styles.map(|style| (style, *id))
    });
    let styles: Vec<(u64, u64)> = own.chain(looks.iter().copied()).collect();
    // All that the styles use but what they are for and what they go over.
    let mut parts = Vec::new();
    for (style, _) in &styles {
        from.plain_style(*style, |n| {
            parts.push(n);
            Name::Keep
        });
    }
    let of: BTreeSet<u64> = styles
        .iter()
        .filter_map(|(s, _)| from.subject(*s))
        .collect();
    parts.retain(|n| !of.contains(n));
    ids.extend(from.closure(&parts, known));
    let to = draft.import(from, &ids, known);
    let mut list = Vec::new();
    for (style, item) in styles {
        let of = from.subject(style);
        let new = from.plain_style(style, |n| {
            let n = if Some(n) == of { item } else { n };
            to.get(&n).map_or(Name::Drop, |n| Name::Be(vec![*n]))
        });
        list.push(format!("#{}", draft.add(&new)));
    }
    let context = holders(draft, beside)
        .first()
        .and_then(|h| last_name(draft.statement(*h)));
    if let Some(context) = context.filter(|_| !list.is_empty()) {
        draft.add(&format!(
            "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({}),#{context})",
            list.join(",")
        ));
    }
    to
}

/// Cones carry their angle in the unit of their file, which is not converted.
fn same_angles(source: &Source, other: &Source) -> Result<(), EditError> {
    let has_cone =
        |s: &Source| (s.faces().values()).any(|f| matches!(f.surface, Surface::Cone { .. }));
    if !has_cone(other) {
        return Ok(());
    }
    if source.is_in_degrees() == other.is_in_degrees() {
        return Ok(());
    }
    Err(EditError::Unsupported(
        "the geometry has cones and measures angles in another unit than the file".to_owned(),
    ))
}

/// Cuts a body along closed loops of its edges, and closes what comes apart with the same flat
/// faces on both sides. `names` gives the bodies names, each by one of its faces.
pub(crate) fn split(
    source: &Source,
    shape: &Shape,
    body: u64,
    cut: &BTreeSet<u64>,
    names: &[(u64, String)],
) -> Result<Edited, EditError> {
    let unsupported = |why: &str| Err(EditError::Unsupported(why.to_owned()));
    let read = &source.bodies()[&body];
    if cut.is_empty() {
        let groups = source.inferred_groups().map_err(EditError::Damaged)?;
        let own = groups.into_iter().filter(|g| g.body == body);
        return Err(EditError::Ambiguous {
            message: "name the edges to cut along; where the form suggests a cut it is listed, \
                      but nothing in the file confirms it"
                .to_owned(),
            candidates: own.map(|g| g.boundary).collect(),
        });
    }
    let [shell] = read.shells[..] else {
        return unsupported("a body with voids cannot be split");
    };
    let is_plain = read.kind == BodyKind::Solid && !source.shells()[&shell].is_turned;
    if !is_plain || !closes(source, shell, &BTreeSet::new(), &[]) {
        return unsupported("only a closed solid can be split; close its holes first");
    }
    let uses = source.uses(shell, &BTreeSet::new());
    let strange: Vec<u64> = cut
        .iter()
        .filter(|e| !uses.contains_key(e))
        .copied()
        .collect();
    if !strange.is_empty() {
        return Err(boundary("these edges are not of the body", strange));
    }
    let faces: BTreeSet<u64> = source.shells()[&shell].faces.iter().copied().collect();
    for (face, _) in names {
        if !faces.contains(face) {
            return Err(EditError::NotFound(vec![Feature::Face(*face)]));
        }
    }
    let caps_of = |side: &BTreeSet<u64>| {
        let others = faces.difference(side).copied().collect();
        caps(source, shape, source.open_loops_without(shell, &others))
    };
    let (kept, freed) = sides(pieces(source, shell, &uses, cut), &uses, cut, caps_of)?;
    let mut out = Edited {
        bodies: BTreeSet::from([body]),
        ..Edited::default()
    };
    let mut draft = draft(source)?;
    let written = name_of(draft.statement(body));
    let name = |side: &BTreeSet<u64>| {
        let given = names.iter().find(|(f, _)| side.contains(f));
        given.map_or_else(|| written.clone(), |(_, name)| string(name))
    };
    let mut put_caps = |draft: &mut Draft, side: &BTreeSet<u64>, own: &HashMap<u64, u64>| {
        let mut made = Vec::new();
        for cap in caps_of(side)? {
            let edge = |e: u64| own.get(&e).copied().unwrap_or(e);
            let face = write_cap(draft, &cap, read.mm_per_unit, false, edge);
            let beside = cap.loops[0].edges.first().map(|e| &uses[&e.edge]);
            let beside = beside.and_then(|u| u.iter().find(|(f, _)| side.contains(f)));
            if let Some((beside, _)) = beside {
                style_like(draft, *beside, face);
            }
            if side != &kept {
                out.inferred.push(cap_note(&cap));
            }
            out.faces.insert(face);
            made.push(face);
        }
        Ok::<_, EditError>(made)
    };
    let mut apart: BTreeMap<Feature, Vec<Feature>> = BTreeMap::new();
    let mut gone = BTreeSet::new();
    let mut new_bodies = Vec::new();
    for side in &freed {
        let own = own_edges(&mut draft, source, side, cut);
        let made = put_caps(&mut draft, side, &own)?;
        let listed: BTreeSet<u64> = side.iter().map(|f| listed(&draft, *f)).collect();
        let members: Vec<String> = (listed.iter().chain(&made))
            .map(|f| format!("#{f}"))
            .collect();
        gone.extend(listed);
        let new_shell = draft.add(&format!("CLOSED_SHELL('',({}))", members.join(",")));
        let new = draft.add(&format!(
            "MANIFOLD_SOLID_BREP('{}',#{new_shell})",
            name(side)
        ));
        style_like(&mut draft, body, new);
        new_bodies.push(new);
        let mut add = |of: Feature, new: Feature| {
            apart.entry(of).or_insert_with(|| vec![of]).push(new);
        };
        add(Feature::Body(body), Feature::Body(new));
        add(Feature::Shell(shell), Feature::Shell(new_shell));
        for edge in cut.iter().filter(|e| own.contains_key(e)) {
            add(Feature::Edge(*edge), Feature::Edge(own[edge]));
        }
    }
    let made = put_caps(&mut draft, &kept, &HashMap::new())?;
    exchange(&mut draft, shell, &gone, None, &made);
    draft.set(
        body,
        format!("#{body}=MANIFOLD_SOLID_BREP('{}',#{shell});", name(&kept)),
    );
    for holder in holders(&draft, body) {
        exchange(
            &mut draft,
            holder,
            &BTreeSet::new(),
            Some(body),
            &new_bodies,
        );
    }
    out.bodies.extend(new_bodies);
    out.split = apart;
    out.text = draft.finish();
    out.lost = draft.lost;
    Ok(out)
}

/// Gives a side of a cut edges and corners of its own. Returns the new entity for each.
fn own_edges(
    draft: &mut Draft,
    source: &Source,
    side: &BTreeSet<u64>,
    cut: &BTreeSet<u64>,
) -> HashMap<u64, u64> {
    let edges = side.iter().flat_map(|f| source.faces()[f].edges());
    let (on_cut, others): (BTreeSet<u64>, BTreeSet<u64>) =
        edges.map(|e| e.edge).partition(|e| cut.contains(e));
    let mut copies: HashMap<u64, u64> = HashMap::new();
    for edge in &on_cut {
        for vertex in source.edges()[edge].vertices {
            copies
                .entry(vertex)
                .or_insert_with(|| draft.copy(vertex, |_| Name::Keep));
        }
    }
    let own_name = |copies: &HashMap<u64, u64>, n: u64| {
        copies.get(&n).map_or(Name::Keep, |c| Name::Be(vec![*c]))
    };
    for edge in on_cut {
        let copy = draft.copy(edge, |n| own_name(&copies, n));
        copies.insert(edge, copy);
    }
    for edge in others {
        let touches = |v: &u64| copies.contains_key(v);
        if source.edges()[&edge].vertices.iter().any(touches) {
            draft.rename(edge, |n| own_name(&copies, n));
        }
    }
    let of_faces = draft.closure(&side.iter().copied().collect::<Vec<_>>(), &HashMap::new());
    for id in of_faces {
        if draft.kind(id) == "ORIENTED_EDGE" {
            draft.rename(id, |n| own_name(&copies, n));
        }
    }
    copies
}

type Faces = BTreeSet<u64>;

/// The faces that keep the body of a cut, and those of each new body. One piece has a side of every
/// edge of the cut. The others stand on it, and only those that one new face joins are one thing.
fn sides(
    pieces: Vec<Faces>,
    uses: &BTreeMap<u64, Vec<(u64, bool)>>,
    cut: &BTreeSet<u64>,
    caps_of: impl Fn(&Faces) -> Result<Vec<Cap>, EditError>,
) -> Result<(Faces, Vec<Faces>), EditError> {
    let borders = |piece: &Faces| {
        cut.iter()
            .all(|e| uses[e].iter().filter(|(f, _)| piece.contains(f)).count() == 1)
    };
    let middle = match (pieces.iter().filter(|p| borders(p)).count(), pieces.len()) {
        (1, _) => pieces.iter().position(borders),
        (2, 2) => Some(usize::from(pieces[0].len() > pieces[1].len())),
        _ => None,
    };
    let Some(middle) = middle else {
        return Err(boundary(
            "the body stays in one piece, or falls into pieces that do not meet along the whole \
             cut",
            cut.iter().copied(),
        ));
    };
    let mut others = pieces;
    let middle = others.remove(middle);
    for cap in caps_of(&others.iter().flatten().copied().collect())? {
        let edges: BTreeSet<u64> = cap
            .loops
            .iter()
            .flat_map(|l| &l.edges)
            .map(|e| e.edge)
            .collect();
        let touches = |piece: &mut Faces| {
            let mut users = edges.iter().flat_map(|e| &uses[e]);
            users.any(|(f, _)| piece.contains(f))
        };
        let joined: Faces = others.extract_if(.., touches).flatten().collect();
        others.push(joined);
    }
    others.sort_by_key(|piece| piece.first().copied());
    Ok(match <[Faces; 1]>::try_from(others) {
        Ok([other]) => (other, vec![middle]),
        // The one that the others stood on is still the body.
        Err(others) => (middle, others),
    })
}

/// The faces of a shell that hang together when it is cut along some edges.
pub(crate) fn pieces(
    source: &Source,
    shell: u64,
    uses: &BTreeMap<u64, Vec<(u64, bool)>>,
    cut: &BTreeSet<u64>,
) -> Vec<BTreeSet<u64>> {
    let mut left: BTreeSet<u64> = source.shells()[&shell].faces.iter().copied().collect();
    let mut out = Vec::new();
    while let Some(first) = left.pop_first() {
        let mut piece = BTreeSet::from([first]);
        let mut open = vec![first];
        while let Some(face) = open.pop() {
            for e in source.faces()[&face].edges() {
                if cut.contains(&e.edge) {
                    continue;
                }
                for (other, _) in &uses[&e.edge] {
                    if left.remove(other) {
                        piece.insert(*other);
                        open.push(*other);
                    }
                }
            }
        }
        out.push(piece);
    }
    out
}

/// Puts the bodies of another file in place of some of this one.
pub(crate) fn replace(
    source: &Source,
    bodies: &BTreeSet<u64>,
    with: &Source,
) -> Result<Edited, EditError> {
    same_angles(source, with)?;
    let mut draft = draft(source)?;
    let from = donor(with)?;
    let Some(first) = bodies.first().copied() else {
        return Err(EditError::Ambiguous {
            message: "name the bodies to replace".to_owned(),
            candidates: Vec::new(),
        });
    };
    let places = holders(&draft, first);
    if bodies.iter().any(|b| holders(&draft, *b) != places) || places.is_empty() {
        return Err(EditError::Unsupported(
            "the bodies are not in one part of the assembly; replace them one by one".to_owned(),
        ));
    }
    let roots: Vec<u64> = with.bodies().keys().copied().collect();
    let ids = import(&mut draft, &from, &roots, &HashMap::new(), &[], first);
    let new: Vec<u64> = roots.iter().map(|b| ids[b]).collect();
    for (old, body) in roots.iter().zip(&new) {
        let is_plain =
            (with.faces_of(Feature::Body(*old)).iter()).all(|f| with.faces()[f].color.is_none());
        if is_plain {
            style_like(&mut draft, first, *body);
        }
    }
    for place in places {
        exchange(&mut draft, place, bodies, None, &new);
    }
    draft
        .remove(bodies)
        .map_err(|user| needed_by(&draft, user))?;
    Ok(Edited {
        text: draft.finish(),
        bodies: new.into_iter().collect(),
        faces: with.faces().keys().map(|f| ids[f]).collect(),
        is_given: true,
        lost: draft.lost,
        ..Edited::default()
    })
}

/// A file with some bodies, whole or as the given faces of them, and nothing else. What is in it
/// has the ids and the place it has in the source.
pub(crate) fn extract(
    source: &Source,
    whole: &BTreeSet<u64>,
    faces: &BTreeSet<u64>,
) -> Result<String, EditError> {
    let mut draft = draft(source)?;
    let gone: BTreeSet<u64> = (source.bodies().keys().copied())
        .filter(|body| !whole.contains(body))
        .collect();
    // What stands for the bodies that go, in each list of them.
    let mut places: BTreeMap<u64, HashMap<u64, u64>> = BTreeMap::new();
    for &body in &gone {
        let mut named = Vec::new();
        for id in &source.bodies()[&body].shells {
            let shell = &source.shells()[id];
            for face in shell.faces.iter().filter(|f| faces.contains(f)) {
                let face = listed(&draft, *face);
                named.push(if shell.is_turned {
                    turned_face(&mut draft, face)
                } else {
                    face
                });
            }
        }
        for place in holders(&draft, body) {
            places.entry(place).or_default();
        }
        if named.is_empty() {
            continue;
        }
        let named: Vec<String> = named.iter().map(|f| format!("#{f}")).collect();
        let shell = draft.add(&format!("OPEN_SHELL('',({}))", named.join(",")));
        let name = name_of(draft.statement(body));
        let model = format!("SHELL_BASED_SURFACE_MODEL('{name}',(#{shell}))");
        let model = draft.add(&model);
        let looks = [&[body][..], &source.bodies()[&body].shells].concat();
        for of in looks {
            if style_like(&mut draft, of, model) {
                break;
            }
        }
        for place in holders(&draft, body) {
            places.entry(place).or_default().insert(body, model);
        }
    }
    for (place, new) in places {
        if !new.is_empty() && draft.kind(place) == "ADVANCED_BREP_SHAPE_REPRESENTATION" {
            draft.become_a(place, "SHAPE_REPRESENTATION");
        }
        draft.rename(place, |n| match new.get(&n) {
            Some(new) => Name::Be(vec![*new]),
            None if gone.contains(&n) => Name::Drop,
            None => Name::Keep,
        });
    }
    draft
        .remove(&gone)
        .map_err(|user| needed_by(&draft, user))?;
    Ok(draft.finish())
}

/// Whether an entity of this kind is somewhere, or points somewhere.
fn is_placed(kind: &str) -> bool {
    matches!(
        kind,
        "CARTESIAN_POINT" | "DIRECTION" | "AXIS1_PLACEMENT" | "AXIS2_PLACEMENT_3D"
    )
}

/// The file with its bodies moved by some placements in millimetres. `way_of` has the place of that of
/// each body in `ways`.
pub(crate) fn moved(
    source: &Source,
    ways: &[Mat4],
    way_of: &BTreeMap<u64, usize>,
) -> Result<String, EditError> {
    source
        .with_records(|index| moved_with(source, index, ways, way_of))
        .map_err(EditError::Damaged)?
}

fn moved_with(
    source: &Source,
    index: &Index,
    ways: &[Mat4],
    way_of: &BTreeMap<u64, usize>,
) -> Result<String, EditError> {
    let mut draft = donor(source)?;
    // The first body that has each entity.
    let mut owners: BTreeMap<u64, u64> = BTreeMap::new();
    for &body in way_of.keys() {
        for id in draft.closure(&[body], &HashMap::new()) {
            let owner = *owners.entry(id).or_insert(body);
            if way_of[&owner] != way_of[&body] && is_placed(&draft.kind(id)) {
                return Err(EditError::Unsupported(format!(
                    "bodies #{owner} and #{body} of the geometry share #{id} and stand apart; \
                     give them one by one"
                )));
            }
        }
    }
    for (id, body) in owners {
        let by = &ways[way_of[&body]];
        let scale = source.bodies()[&body].mm_per_unit;
        let mut turn = *by;
        turn[12..15].fill(0.0);
        let triple = |kind: &str, v: Vec3| {
            let [x, y, z] = v.map(real);
            format!("{kind}('',({x},{y},{z}))")
        };
        match draft.kind(id).as_str() {
            kind @ ("CARTESIAN_POINT" | "DIRECTION") => {
                let Some(v) = index.triple(id) else { continue };
                let v = if kind == "DIRECTION" {
                    apply(&turn, v)
                } else {
                    apply(by, v.map(|c| c * scale)).map(|c| c / scale)
                };
                draft.set(id, format!("#{id}={};", triple(kind, v)));
            }
            // Directions left out stand for those of the axes, which turn too.
            "AXIS2_PLACEMENT_3D" => {
                let m = index.axis(id, 1.0);
                let origin = index.record(id, "AXIS2_PLACEMENT_3D").map(super::args);
                let Some(origin) = origin.and_then(|a| super::as_ref(a.get(1)?)) else {
                    continue;
                };
                let axis = apply(&turn, [m[8], m[9], m[10]]);
                let across = apply(&turn, [m[0], m[1], m[2]]);
                let axis = draft.add(&triple("DIRECTION", axis));
                let across = draft.add(&triple("DIRECTION", across));
                let entity = format!("#{id}=AXIS2_PLACEMENT_3D('',#{origin},#{axis},#{across});");
                draft.set(id, entity);
            }
            "AXIS1_PLACEMENT" if draft.statement(id).contains('$') => {
                return Err(EditError::Unsupported(format!(
                    "#{id} of the geometry leaves out its axis; give the geometry in the frame of \
                     the body"
                )));
            }
            _ => {}
        }
    }
    Ok(draft.finish())
}
