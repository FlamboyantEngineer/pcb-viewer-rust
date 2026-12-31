//! Strict reading of the JSON text that a design tool keeps.

use std::collections::BTreeSet;
use std::fmt;
use std::io;

use serde::de::{DeserializeOwned, Error as _, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use super::value::MAX_TEXT;

/// Longest reason in bytes. The JSON reader repeats text of the design in some of its own.
const MAX_REASON: usize = 200;

/// Without an exponent a decimal needs over 320 leading zeros to underflow a double.
const SHORT_DECIMAL: usize = 320;

/// Reads `text`. Beside what is no JSON it refuses text over the limit, a member that is there twice and a number too
/// small for a double: each of them would lose something that was written.
pub(super) fn json<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    if text.len() > MAX_TEXT {
        return Err(too_long());
    }
    if text.trim_start().starts_with(['{', '[']) {
        serde_json::from_str::<Once>(text).map_err(|e| cut(&e))?;
    }
    let value = serde_json::from_str(text).map_err(|e| cut(&e))?;
    if (text.len() > SHORT_DECIMAL || text.contains(['e', 'E'])) && vanishes(text) {
        return Err("a number is too small".to_owned());
    }
    Ok(value)
}

fn too_long() -> String {
    format!("it is longer than {MAX_TEXT} bytes")
}

/// The canonical spelling can grow, for example when a short exponent becomes an integer.
/// Count the encoded bytes without building a second copy of a long spectrum.
pub(super) fn check_size<T: Serialize + ?Sized>(value: &T) -> Result<(), String> {
    struct Budget(usize);
    impl io::Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(io::ErrorKind::FileTooLarge)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(MAX_TEXT), value).map_err(|e| {
        if e.io_error_kind() == Some(io::ErrorKind::FileTooLarge) {
            too_long()
        } else {
            cut(&e)
        }
    })
}

/// The reason in at most [`MAX_REASON`] bytes.
pub(super) fn cut(reason: &impl fmt::Display) -> String {
    let mut reason = reason.to_string();
    if reason.len() > MAX_REASON {
        reason.truncate(reason.floor_char_boundary(MAX_REASON - 4));
        reason.push_str(" ...");
    }
    reason
}

/// The variant with this name. JSON may also write a variant as an object, which the contract does not.
pub(super) fn word<'de, T: Deserialize<'de>, E: serde::de::Error>(name: String) -> Result<T, E> {
    T::deserialize(name.into_deserializer())
}

/// [`word`] for a member that can be missing.
pub(super) fn optional_word<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    Option::<String>::deserialize(from)?.map(word).transpose()
}

/// Whether a number other than zero reads as zero.
fn vanishes(text: &str) -> bool {
    let mut bytes = text.bytes().enumerate().peekable();
    while let Some((start, byte)) = bytes.next() {
        match byte {
            b'"' => {
                let mut escaped = false;
                for (_, byte) in bytes.by_ref() {
                    if byte == b'"' && !escaped {
                        break;
                    }
                    escaped = byte == b'\\' && !escaped;
                }
            }
            b'-' | b'0'..=b'9' => {
                // JSON has already been checked. The delimiters of a number are all ASCII.
                while bytes
                    .next_if(|(_, b)| b.is_ascii_digit() || b"+-.eE".contains(b))
                    .is_some()
                {}
                let end = bytes.peek().map_or(text.len(), |(i, _)| *i);
                let number = &text[start..end];
                let mantissa = number.split(['e', 'E']).next().unwrap_or_default();
                if (number.len() > SHORT_DECIMAL || number.len() != mantissa.len())
                    && mantissa.bytes().any(|b| matches!(b, b'1'..=b'9'))
                    && number.parse::<f64>() == Ok(0.0)
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Any JSON in which no object has a member twice.
struct Once;

impl<'de> Deserialize<'de> for Once {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Once)
    }
}

impl<'de> Visitor<'de> for Once {
    type Value = Self;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self, A::Error> {
        while items.next_element::<Once>()?.is_some() {}
        Ok(self)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Self, A::Error> {
        let mut names = BTreeSet::new();
        while let Some(name) = members.next_key::<String>()? {
            members.next_value::<Once>()?;
            if let Some(twice) = names.replace(name) {
                let why = format_args!("the member `{twice}` is there twice");
                return Err(A::Error::custom(why));
            }
        }
        Ok(self)
    }
}
