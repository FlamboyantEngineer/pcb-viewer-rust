//! Serde helpers shared by the model types.
//!
//! - [`angle`] / [`angle3`]: an `f64` that may be non-finite. JSON has no NaN or infinity, so a
//!   finite value is written as a number and a non-finite one as the string `"NaN"`, `"inf"` or
//!   `"-inf"`; reading accepts those strings, numbers, and `null` (written by versions before
//!   round 1), which reads as 0.
//! - [`bytes`] / [`shared_bytes`]: binary payloads as standard base64 text (RFC 4648, with
//!   padding). A missing key reads as empty, as earlier versions left payloads out.
//! - Older layouts that still read: [`VariantRepr`], [`HoleRepr`], [`ViaRepr`], [`keepout`].

pub(crate) mod components;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::board::{Drill, Hole, KeepOut, Via, ViaMask, ViaProtection};
use crate::geometry::{Coord, Point};
use crate::layer::{Layer, LayerSpan};
use crate::{Variant, VariantPart};

/// An `f64` in the serde form of [`angle`].
#[derive(Clone, Copy)]
pub(crate) struct Angle(pub f64);

impl Serialize for Angle {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let v = self.0;
        if v.is_finite() {
            s.serialize_f64(v)
        } else if v.is_nan() {
            s.serialize_str("NaN")
        } else if v > 0.0 {
            s.serialize_str("inf")
        } else {
            s.serialize_str("-inf")
        }
    }
}

impl<'de> Deserialize<'de> for Angle {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'v> Visitor<'v> for V {
            type Value = Angle;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a number, \"NaN\", \"inf\", \"-inf\" or null")
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Angle, E> {
                Ok(Angle(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Angle, E> {
                Ok(Angle(v as f64))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Angle, E> {
                Ok(Angle(v as f64))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Angle, E> {
                match v.trim().to_ascii_lowercase().as_str() {
                    "nan" => Ok(Angle(f64::NAN)),
                    "inf" | "+inf" | "infinity" | "+infinity" => Ok(Angle(f64::INFINITY)),
                    "-inf" | "-infinity" => Ok(Angle(f64::NEG_INFINITY)),
                    other => other
                        .parse()
                        .map(Angle)
                        .map_err(|_| E::invalid_value(de::Unexpected::Str(v), &self)),
                }
            }
            fn visit_unit<E: de::Error>(self) -> Result<Angle, E> {
                Ok(Angle(0.0))
            }
            fn visit_none<E: de::Error>(self) -> Result<Angle, E> {
                Ok(Angle(0.0))
            }
            fn visit_some<D: Deserializer<'v>>(self, d: D) -> Result<Angle, D::Error> {
                Angle::deserialize(d)
            }
        }
        d.deserialize_any(V)
    }
}

/// `#[serde(with)]` for an `f64` that may be non-finite: see the module docs.
pub(crate) mod angle {
    use super::{Angle, Deserialize, Deserializer, Serialize, Serializer};

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde passes fields by reference"
    )]
    pub fn serialize<S: Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
        Angle(*value).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(Angle::deserialize(d)?.0)
    }
}

/// Serde default of a ratio that is 1 when absent (text line spacing, image opacity).
pub(crate) fn one() -> f64 {
    1.0
}

/// Serde default of a flag that is set when absent.
pub(crate) fn yes() -> bool {
    true
}

/// Skips a ratio that holds its default of 1, so older readers' output is unchanged.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    clippy::float_cmp,
    reason = "serde passes fields by reference; the default is exact"
)]
pub(crate) fn is_one(v: &f64) -> bool {
    *v == 1.0
}

/// Skips an angle or length that holds its default of 0.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes fields by reference"
)]
pub(crate) fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Skips an integer length that holds its default of 0.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes fields by reference"
)]
pub(crate) fn is_zero_coord(v: &Coord) -> bool {
    *v == 0
}

pub(crate) mod angle3 {
    use super::{Angle, Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(value: &[f64; 3], s: S) -> Result<S::Ok, S::Error> {
        value.map(Angle).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[f64; 3], D::Error> {
        Ok(<[Angle; 3]>::deserialize(d)?.map(|a| a.0))
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub(crate) fn encode_base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Decodes standard base64; padding is optional, ASCII whitespace is skipped. `None` for other
/// characters and for a length that no payload encodes to.
pub(crate) fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut padded = false;
    for c in text.bytes() {
        if c.is_ascii_whitespace() {
            continue;
        }
        if c == b'=' {
            padded = true;
            continue;
        }
        if padded {
            return None;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    // One character left over holds no whole byte: the text was cut off.
    (bits < 6).then_some(out)
}

fn decode<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let text = Option::<String>::deserialize(d)?.unwrap_or_default();
    decode_base64(&text).ok_or_else(|| de::Error::custom("invalid base64 payload"))
}

/// `#[serde(with)]` for a `Vec<u8>` payload written as base64 text.
pub(crate) mod bytes {
    use super::{Deserializer, Serializer, encode_base64};

    pub fn serialize<S: Serializer>(value: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode_base64(value))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        super::decode(d)
    }
}

/// `#[serde(with)]` for an `Arc<[u8]>` payload written as base64 text.
///
/// Each sharer writes its own copy. Reading interns equal payloads, so placements that
/// shared one buffer when written share one again after reading.
pub(crate) mod shared_bytes {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::sync::Weak;

    use super::{Arc, Deserializer, Serializer, encode_base64};

    /// Payloads read on this thread and still alive, by length and hash.
    type Interned = HashMap<(usize, u64), Vec<Weak<[u8]>>>;

    thread_local! {
        static INTERNED: RefCell<(Interned, usize)> = RefCell::new((HashMap::new(), 64));
    }

    pub fn serialize<S: Serializer>(value: &Arc<[u8]>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode_base64(value))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<[u8]>, D::Error> {
        Ok(intern(super::decode(d)?))
    }

    /// The live buffer equal to `bytes` read earlier on this thread, or a new one.
    pub(crate) fn intern(bytes: Vec<u8>) -> Arc<[u8]> {
        if bytes.is_empty() {
            return bytes.into();
        }
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let key = (bytes.len(), hasher.finish());
        INTERNED.with_borrow_mut(|(map, limit)| {
            let list = map.entry(key).or_default();
            list.retain(|w| w.strong_count() > 0);
            if let Some(found) = list
                .iter()
                .filter_map(Weak::upgrade)
                .find(|a| **a == *bytes)
            {
                return found;
            }
            let shared: Arc<[u8]> = bytes.into();
            list.push(Arc::downgrade(&shared));
            // Forget dropped payloads once the table has doubled since the last sweep.
            if map.len() > *limit {
                map.retain(|_, l| {
                    l.retain(|w| w.strong_count() > 0);
                    !l.is_empty()
                });
                *limit = (map.len() * 2).max(64);
            }
            shared
        })
    }
}

/// [`Variant`] as written now, or with the `not_fitted` / `overrides` keys of earlier versions.
#[derive(Deserialize)]
pub(crate) struct VariantRepr {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    parts: BTreeMap<String, VariantPart>,
    #[serde(default)]
    not_fitted: BTreeSet<String>,
    #[serde(default)]
    overrides: BTreeMap<String, BTreeMap<String, String>>,
}

impl From<VariantRepr> for Variant {
    fn from(r: VariantRepr) -> Self {
        let mut v = Variant {
            name: r.name,
            description: r.description,
            parts: r.parts,
        };
        for d in r.not_fitted {
            v.part_mut(&d).dnp = Some(true);
        }
        for (d, fields) in r.overrides {
            v.part_mut(&d).fields.extend(fields);
        }
        v
    }
}

/// [`Hole`] as written now, or with the `rotation` key of earlier versions (added to the
/// drill's slot rotation).
#[derive(Deserialize)]
pub(crate) struct HoleRepr {
    position: Point,
    drill: Drill,
    #[serde(default, with = "angle")]
    rotation: f64,
    #[serde(default)]
    span: Option<LayerSpan>,
    #[serde(default)]
    protection: ViaProtection,
    #[serde(default)]
    component: Option<usize>,
    #[serde(default)]
    id: Option<String>,
}

impl From<HoleRepr> for Hole {
    fn from(r: HoleRepr) -> Self {
        let mut drill = r.drill;
        drill.slot_rotation += r.rotation;
        Hole {
            position: r.position,
            drill,
            span: r.span,
            protection: r.protection,
            component: r.component,
            id: r.id,
        }
    }
}

/// [`Via`] as written now, or with the `tented: [bool; 2]` key of earlier versions (an open
/// side becomes an opening of the via's land diameter).
#[derive(Deserialize)]
pub(crate) struct ViaRepr {
    position: Point,
    diameter: Coord,
    drill: Coord,
    span: LayerSpan,
    #[serde(default)]
    net: Option<usize>,
    #[serde(default)]
    mask: Option<[ViaMask; 2]>,
    #[serde(default)]
    tented: Option<[bool; 2]>,
    #[serde(default)]
    layer_diameters: Vec<(Layer, Coord)>,
    #[serde(default)]
    protection: ViaProtection,
    #[serde(default)]
    component: Option<usize>,
    #[serde(default)]
    id: Option<String>,
}

impl From<ViaRepr> for Via {
    fn from(r: ViaRepr) -> Self {
        let mask = r.mask.unwrap_or_else(|| {
            r.tented.unwrap_or_default().map(|covered| {
                if covered {
                    ViaMask::Covered
                } else {
                    ViaMask::Open {
                        diameter: r.diameter,
                    }
                }
            })
        });
        Via {
            position: r.position,
            diameter: r.diameter,
            drill: r.drill,
            span: r.span,
            net: r.net,
            mask,
            layer_diameters: r.layer_diameters,
            protection: r.protection,
            component: r.component,
            id: r.id,
        }
    }
}

/// `deserialize_with` for `Option<KeepOut>` that also reads the `bool` of earlier versions
/// (`true` = [`KeepOut::ALL`], `false` = `None`).
pub(crate) mod keepout {
    use super::{Deserialize, Deserializer, KeepOut};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Flag(bool),
        Rules(KeepOut),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<KeepOut>, D::Error> {
        Ok(match Option::<Repr>::deserialize(d)? {
            None | Some(Repr::Flag(false)) => None,
            Some(Repr::Flag(true)) => Some(KeepOut::ALL),
            Some(Repr::Rules(k)) => Some(k),
        })
    }
}

/// `deserialize_with` for a pad's `Option<LayerSpan>` that maps a span with a non-copper end
/// (the `LayerSpan::NONE` sentinel of earlier versions, `drill`..`drill`) to `None`.
pub(crate) fn copper_span<'de, D: Deserializer<'de>>(d: D) -> Result<Option<LayerSpan>, D::Error> {
    Ok(Option::<LayerSpan>::deserialize(d)?.filter(|s| s.from.is_copper() && s.to.is_copper()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_every_length() {
        let data: Vec<u8> = (0..=255u8).collect();
        for n in 0..10 {
            let enc = encode_base64(&data[..n]);
            assert_eq!(enc.len() % 4, 0);
            assert_eq!(decode_base64(&enc).as_deref(), Some(&data[..n]));
        }
        assert_eq!(encode_base64(b"Man"), "TWFu");
        assert_eq!(encode_base64(b"Ma"), "TWE=");
        assert_eq!(encode_base64(b"M"), "TQ==");
        assert_eq!(decode_base64("TW E=\n").as_deref(), Some(&b"Ma"[..]));
        assert_eq!(decode_base64("T!"), None);
        // A payload cut off after one character of a group is an error, not a shorter payload.
        assert_eq!(decode_base64("TWFuT"), None);
        assert_eq!(decode_base64("T==="), None);
        assert_eq!(decode_base64("TWE").as_deref(), Some(&b"Ma"[..]));
        let enc = encode_base64(&data);
        assert_eq!(decode_base64(&enc).as_deref(), Some(&data[..]));
    }
}
