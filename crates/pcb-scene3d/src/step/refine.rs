//! Finishes written into a STEP file, and marks taken out of it. See [`crate::refine`].

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::parts::paint;
use super::source::Source;
use super::surgery::{exchange, holders, listed};
use super::text::{Draft, Name, real};
use super::{Index, ModelError, as_f64, exchange as file, predefined};
use crate::Material;
use crate::refine::{Finish, NO_COLOR, RefineError, color_of, key_of};

/// A mark by the entities that it is made of.
pub(crate) struct Removal {
    pub id: String,
    pub faces: BTreeSet<u64>,
    /// The faces that it stands on, each with the edges of the outline around it.
    pub hosts: Vec<(u64, BTreeSet<u64>)>,
}

/// The text of a file without some marks and with finishes for some colours.
pub(crate) fn refined(
    source: &Source,
    marks: &[Removal],
    finishes: &BTreeMap<String, &'static Finish>,
    areas: &[(u64, &'static Finish)],
) -> Result<String, RefineError> {
    let text = colored(source, finishes)?;
    let text = covered(source, text, areas)?;
    if marks.is_empty() {
        return Ok(text);
    }
    let mut draft = draft(&text)?;
    // A mark can be within another one.
    let all: BTreeSet<u64> = marks.iter().flat_map(|m| m.faces.iter().copied()).collect();
    for mark in marks {
        remove(source, &mut draft, mark, &all)
            .map_err(|why| RefineError::Fixed(mark.id.clone(), why))?;
    }
    Ok(draft.finish())
}

fn draft(text: &str) -> Result<Draft<'_>, RefineError> {
    Draft::new(text).ok_or(RefineError::Model(ModelError::Damaged))
}

fn remove(
    source: &Source,
    draft: &mut Draft,
    mark: &Removal,
    all: &BTreeSet<u64>,
) -> Result<(), String> {
    let mut gone = BTreeSet::new();
    for (host, edges) in mark.hosts.iter().filter(|(host, _)| !all.contains(host)) {
        let bounds = draft.names_in(*host).into_iter().filter(|b| {
            draft.kind(*b).ends_with("FACE_BOUND") || draft.kind(*b) == "FACE_OUTER_BOUND"
        });
        let around = |b: &u64| draft.closure(&[*b], &HashMap::default());
        let bound = bounds.into_iter().find(|b| !around(b).is_disjoint(edges));
        let bound = bound.ok_or_else(|| format!("face #{host} has no outline of its own there"))?;
        draft.rename(*host, |n| if n == bound { Name::Drop } else { Name::Keep });
        gone.insert(bound);
    }
    let mut shells: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for face in &mark.faces {
        // One that went with another mark is no longer there.
        if draft.kind(*face).is_empty() {
            continue;
        }
        if let Some(known) = source.faces().get(face) {
            shells.entry(known.shell).or_default().insert(*face);
        }
    }
    for (shell, faces) in shells {
        let known = &source.shells()[&shell];
        let left = known.faces.iter().filter(|f| !draft.kind(**f).is_empty());
        if left.clone().any(|f| !faces.contains(f)) {
            let named: BTreeSet<u64> = faces.iter().map(|f| listed(draft, *f)).collect();
            exchange(draft, shell, &named, None, &[]);
            gone.extend(named);
            gone.extend(faces);
        } else if source.bodies()[&known.body].shells.len() == 1 {
            for place in holders(draft, known.body) {
                exchange(draft, place, &BTreeSet::from([known.body]), None, &[]);
            }
            gone.insert(known.body);
        } else {
            return Err(format!("it is all of shell #{shell} of a body with others"));
        }
    }
    draft.remove(&gone).map_err(|user| {
        let kind = draft.kind(user);
        format!("#{user} {kind} still needs it")
    })
}

/// Rewrites the colours that are named, wherever they are used, and gives one to the surfaces
/// without a colour when [`NO_COLOR`] is.
fn colored(
    source: &Source,
    finishes: &BTreeMap<String, &'static Finish>,
) -> Result<String, RefineError> {
    let text = source.text();
    if finishes.is_empty() {
        return Ok(text.to_owned());
    }
    let mut left: BTreeSet<&String> = finishes.keys().collect();
    let mut draft = draft(text)?;
    let entities = file::read(text).ok_or(ModelError::Damaged)?;
    let index = Index::new(&entities);
    for (id, records) in &index.records {
        // A complex one has more to it than a colour.
        let [record] = records[..] else { continue };
        let a = super::args(record);
        let color = match record.name.as_str() {
            "COLOUR_RGB" => {
                let v: Vec<f64> = a.iter().skip(1).filter_map(as_f64).collect();
                let [r, g, b, ..] = v[..] else { continue };
                [r, g, b].map(|v| v as f32)
            }
            "DRAUGHTING_PRE_DEFINED_COLOUR" => {
                let Some(super::Parameter::String(name)) = a.first() else {
                    continue;
                };
                let Some(color) = predefined(name) else {
                    continue;
                };
                color
            }
            _ => continue,
        };
        let [r, g, b] = color;
        let key = key_of(color_of(&Material::from_srgb_f32(
            "",
            [r, g, b, 1.0],
            0.0,
            0.5,
        )));
        if let Some(finish) = finishes.get(&key) {
            left.remove(&key);
            draft.set(*id, format!("#{id}={};", rgb(finish)));
        }
    }
    let bare = left.take(&NO_COLOR.to_owned());
    if let Some(key) = left.first() {
        return Err(RefineError::NoColor((*key).clone()));
    }
    let text = draft.finish();
    let Some(finish) = bare.and_then(|key| finishes.get(key)) else {
        return Ok(text);
    };
    let faces = source.faces().iter().filter(|(_, f)| f.color.is_none());
    let faces: Vec<u64> = faces.map(|(id, _)| *id).collect();
    if faces.is_empty() {
        return Err(RefineError::NoColor(NO_COLOR.to_owned()));
    }
    paint(&text, &[(&faces, rgb(finish), 1.0)]).ok_or(RefineError::Model(ModelError::Damaged))
}

/// Gives some faces a finish, as clear as they are.
fn covered(
    source: &Source,
    text: String,
    areas: &[(u64, &'static Finish)],
) -> Result<String, RefineError> {
    if areas.is_empty() {
        return Ok(text);
    }
    let mut groups: BTreeMap<(&str, u32), (&Finish, Vec<u64>)> = BTreeMap::new();
    for &(face, finish) in areas {
        let color = source.faces().get(&face).and_then(|f| f.color);
        let alpha = color.map_or(1.0, |c| c[3]);
        let group = groups.entry((finish.id, alpha.to_bits()));
        group.or_insert((finish, Vec::new())).1.push(face);
    }
    let colors = groups
        .iter()
        .map(|((_, alpha), (finish, faces))| (&faces[..], rgb(finish), f32::from_bits(*alpha)));
    let colors: Vec<_> = colors.collect();
    paint(&text, &colors).ok_or(RefineError::Model(ModelError::Damaged))
}

fn rgb(finish: &Finish) -> String {
    let c = finish.color;
    let [r, g, b] = [c.r, c.g, c.b].map(|v| real((f64::from(v) / 255.0 * 1e6).round() / 1e6));
    format!("COLOUR_RGB('{}',{r},{g},{b})", finish.id)
}
