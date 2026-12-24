//! Versioned payloads for boards with repeated embedded models.
//! Preserve the legacy component sequence for every other board.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::board::{Component, ModelSource};

#[derive(Serialize, Deserialize)]
struct Payload(#[serde(with = "super::shared_bytes")] Arc<[u8]>);

/// References are in component order and then model order, with the models for analysis after
/// those for rendering, counting embedded models only. Names, formats and transformations stay on the placements.
#[derive(Serialize, Deserialize)]
struct Table {
    version: u8,
    payloads: Vec<Payload>,
    references: Vec<usize>,
    placements: Vec<Component>,
}

pub(crate) fn serialize<S: Serializer>(items: &[Component], s: S) -> Result<S::Ok, S::Error> {
    if !s.is_human_readable() {
        return items.serialize(s);
    }
    let mut references = Vec::new();
    let mut payloads = Vec::new();
    let mut buffers = HashMap::new();
    let mut by_content = HashMap::new();
    for model in items.iter().flat_map(Component::all_models) {
        if let ModelSource::Embedded { data, .. } = &model.source {
            // Only hash a shared buffer once. Equal, separately allocated
            // buffers share a payload too, even if their file names differ.
            let index = buffers
                .entry((data.as_ptr(), data.len()))
                .or_insert_with(|| {
                    *by_content.entry(data.as_ref()).or_insert_with(|| {
                        let index = payloads.len();
                        payloads.push(Payload(Arc::clone(data)));
                        index
                    })
                });
            references.push(*index);
        }
    }
    if references.len() == payloads.len() {
        return items.serialize(s);
    }
    let mut placements = items.to_vec();
    for model in placements.iter_mut().flat_map(Component::all_models_mut) {
        if let ModelSource::Embedded { data, .. } = &mut model.source {
            *data = Arc::default();
        }
    }
    Table {
        version: 1,
        payloads,
        references,
        placements,
    }
    .serialize(s)
}

struct Components;

impl<'de> Visitor<'de> for Components {
    type Value = Vec<Component>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a component array or versioned embedded model table")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Vec::deserialize(de::value::SeqAccessDeserializer::new(seq))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        let Table {
            version,
            payloads,
            references,
            mut placements,
        } = Table::deserialize(de::value::MapAccessDeserializer::new(map))?;
        if version != 1 {
            return Err(de::Error::custom("unknown embedded model table version"));
        }
        let mut refs = references.into_iter();
        for model in placements.iter_mut().flat_map(Component::all_models_mut) {
            if let ModelSource::Embedded { data, .. } = &mut model.source {
                if !data.is_empty() {
                    return Err(de::Error::custom(
                        "conflicting inline and shared model bytes",
                    ));
                }
                let payload = refs
                    .next()
                    .and_then(|i| payloads.get(i))
                    .ok_or_else(|| de::Error::custom("missing or invalid model reference"))?;
                *data = Arc::clone(&payload.0);
            }
        }
        if refs.next().is_some() {
            return Err(de::Error::custom("extra embedded model reference"));
        }
        Ok(placements)
    }
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Component>, D::Error> {
    if d.is_human_readable() {
        d.deserialize_any(Components)
    } else {
        Vec::deserialize(d)
    }
}
