//! The JSON form of a drawing (feature `serde`), where the derived one would not do.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

use crate::{Image, Owner, Rgba};

/// `#rrggbbaa`, as CSS reads it.
impl Serialize for Rgba {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let [r, g, b, a] = self.0;
        serializer.collect_str(&format_args!("#{r:02x}{g:02x}{b:02x}{a:02x}"))
    }
}

/// The bytes are base64 text.
impl Serialize for Image {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut data = String::new();
        self.write_base64(&mut data);
        let mut image = serializer.serialize_struct("Image", 2)?;
        image.serialize_field("mime", &self.mime)?;
        image.serialize_field("data", &data)?;
        image.end()
    }
}

/// A map in the order of its owners, so that one drawing always gives the same text.
pub(crate) fn in_order<V: Serialize, S: Serializer>(
    map: &HashMap<Owner, V>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    map.iter().collect::<BTreeMap<_, _>>().serialize(serializer)
}

/// A set in the order of its owners.
pub(crate) fn set_in_order<S: Serializer>(
    set: &HashSet<Owner>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    set.iter().collect::<BTreeSet<_>>().serialize(serializer)
}
