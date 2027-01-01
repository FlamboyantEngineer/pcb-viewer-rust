//! From the lines of an IGES file to its entities and their parameters.
//!
//! The file is a stack of 80 column cards: a letter in column 73 names the section (`S`tart,
//! `G`lobal, `D`irectory, `P`arameter, `T`erminate). An entity has two directory cards of ten fields
//! of eight columns, and a run of parameter cards. Entities name each other by the number of their
//! first directory card.

use std::cell::Cell;

use crate::loaders::{ModelError, is_iges};

/// The columns before the section letter, and those of them that hold parameters.
const BODY: usize = 72;
const PARAMETERS: usize = 64;

/// How often the parameter cards may be read, all entities counted: entities can claim the same cards.
const MAX_PASSES: usize = 8;

/// Values that may be read from the cards, those of cards that several entities claim each time. They take 24 bytes each.
/// A file of the largest size that is read has fewer, unless it is made of delimiters to take all memory.
const MAX_VALUES: usize = 32_000_000;

/// A value between two delimiters.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Value {
    /// Nothing, for which the standard has a default.
    Default,
    Number(f64),
    Text(String),
}

/// The directory entry of an entity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Entry {
    pub kind: i64,
    pub form: i64,
    /// The entity 124 that places it, 0 for none.
    pub matrix: i64,
    /// A colour number, or with a minus sign the entity 314.
    pub color: i64,
    pub is_hidden: bool,
    /// Its first parameter card, from 0, and how many there are.
    pub cards: (usize, usize),
}

#[derive(Debug)]
pub(super) struct File {
    pub global: Vec<Value>,
    entries: Vec<Entry>,
    parameters: Vec<[u8; PARAMETERS]>,
    delimiters: Delimiters,
    /// Cards that may still be read.
    budget: Cell<usize>,
    /// Values that may still be read. `None` once there were more.
    left: Cell<Option<usize>>,
}

#[derive(Debug, Clone, Copy)]
struct Delimiters {
    value: u8,
    record: u8,
}

/// The lines of a file that are not blank.
fn cards(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes
        .split(|b| matches!(b, b'\n' | b'\r'))
        .filter(|l| !l.trim_ascii().is_empty())
}

/// A number in a field of its own, 0 when the field is blank.
fn whole(field: &[u8]) -> Option<i64> {
    let text = str::from_utf8(field.trim_ascii()).ok()?;
    if text.is_empty() {
        return Some(0);
    }
    text.parse().ok()
}

impl File {
    pub(super) fn read(bytes: &[u8]) -> Result<Self, ModelError> {
        Self::read_within(bytes, MAX_VALUES)
    }

    fn read_within(bytes: &[u8], values: usize) -> Result<Self, ModelError> {
        if !is_iges(bytes) {
            // The compressed form has a `C` there, the binary form no cards at all.
            let is_compressed = cards(bytes).next().and_then(|c| c.get(BODY)) == Some(&b'C');
            return Err(if is_compressed {
                ModelError::Unsupported
            } else {
                ModelError::Damaged
            });
        }
        let mut global = Vec::new();
        let mut directory = Vec::new();
        let mut parameters = Vec::new();
        for card in cards(bytes) {
            let Some(section) = card.get(BODY) else {
                continue;
            };
            match section {
                b'G' => global.extend_from_slice(card.get(..BODY).unwrap_or_default()),
                b'D' => directory.push(card),
                b'P' => {
                    let body = card.first_chunk::<PARAMETERS>();
                    parameters.push(*body.ok_or(ModelError::Damaged)?);
                }
                b'T' => break,
                _ => {}
            }
        }
        let delimiters = Delimiters::of(&global);
        let entries = directory.chunks(2).map(|pair| match pair {
            [a, b] => Entry::read(a, b),
            _ => None,
        });
        let entries: Option<Vec<_>> = entries.collect();
        let mut file = Self {
            global: Vec::new(),
            entries: entries.ok_or(ModelError::Damaged)?,
            budget: Cell::new(parameters.len().saturating_mul(MAX_PASSES)),
            parameters,
            delimiters,
            left: Cell::new(Some(values)),
        };
        let global = file.values(&global);
        file.check()?;
        file.global = global.ok_or(ModelError::Damaged)?;
        Ok(file)
    }

    /// Whether all values that were asked for so far could be read within the limit.
    pub(super) fn check(&self) -> Result<(), ModelError> {
        let left = self.left.get();
        left.map(|_| ()).ok_or(ModelError::TooLarge("numbers"))
    }

    /// The entities by their numbers, in the order of the file.
    pub(super) fn entries(&self) -> impl Iterator<Item = (i64, &Entry)> {
        (1..).step_by(2).zip(&self.entries)
    }

    pub(super) fn entry(&self, number: i64) -> Option<&Entry> {
        let place = usize::try_from(number).ok()?.checked_sub(1)?;
        self.entries.get(place / 2)
    }

    /// The parameters of an entity behind its kind. `None` when they do not read or were read too
    /// often.
    pub(super) fn parameters(&self, entry: &Entry) -> Option<Vec<Value>> {
        let (first, count) = entry.cards;
        self.budget.set(self.budget.get().checked_sub(count)?);
        let cards = self.parameters.get(first..first.checked_add(count)?)?;
        let mut values = self.values(cards.as_flattened())?;
        // The cards begin with the kind again.
        if values.is_empty() || values.remove(0) != Value::Number(entry.kind as f64) {
            return None;
        }
        Some(values)
    }

    /// The values of a record, up to its end.
    fn values(&self, text: &[u8]) -> Option<Vec<Value>> {
        let Delimiters { value, record } = self.delimiters;
        let mut out = Vec::new();
        let mut rest = text;
        loop {
            rest = rest.trim_ascii_start();
            if rest.is_empty() {
                return Some(out);
            }
            self.left.set(self.left.get()?.checked_sub(1));
            self.left.get()?;
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 && rest.get(digits) == Some(&b'H') {
                let count = usize::try_from(whole(rest.get(..digits)?)?).ok()?;
                let (string, behind) = rest.get(digits + 1..)?.split_at_checked(count)?;
                out.push(Value::Text(
                    string.iter().map(|b| char::from(*b)).collect::<String>(),
                ));
                rest = behind.trim_ascii_start();
                match rest.split_first() {
                    Some((b, behind)) if *b == value => rest = behind,
                    Some((b, _)) if *b == record => return Some(out),
                    None => return Some(out),
                    Some(_) => return None,
                }
                continue;
            }
            let end = rest.iter().position(|b| *b == value || *b == record);
            let word = rest.get(..end.unwrap_or(rest.len()))?;
            out.push(read_value(word)?);
            match end {
                Some(end) if rest.get(end) == Some(&value) => rest = rest.get(end + 1..)?,
                _ => return Some(out),
            }
        }
    }
}

impl Delimiters {
    /// The first two values of the global section, each `1H` and the character or nothing for the
    /// usual one.
    fn of(global: &[u8]) -> Self {
        let mut text = global.trim_ascii_start();
        let mut take = |usual: u8, end: Option<u8>| {
            if let Some([own, behind @ ..]) = text.strip_prefix(b"1H") {
                text = behind;
                let end = end.unwrap_or(*own);
                text = text.strip_prefix(&[end]).unwrap_or(text);
                return *own;
            }
            text = text.get(1..).unwrap_or_default();
            usual
        };
        let value = take(b',', None);
        let record = take(b';', Some(value));
        Self { value, record }
    }
}

fn read_value(word: &[u8]) -> Option<Value> {
    // A blank inside a number, where a card ends too early, means nothing.
    let text: String = word
        .iter()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| match b {
            b'D' | b'd' => 'E',
            b => char::from(*b),
        })
        .collect();
    if text.is_empty() {
        return Some(Value::Default);
    }
    let number: f64 = text.parse().ok()?;
    number.is_finite().then_some(Value::Number(number))
}

impl Entry {
    fn read(first: &[u8], second: &[u8]) -> Option<Self> {
        let field = |card: &[u8], i: usize| whole(card.get(8 * i..8 * i + 8)?);
        // Its first two digits tell whether it is shown. Blanks are zeros.
        let status = first.get(64..BODY)?;
        let start = field(first, 1)?;
        Some(Self {
            kind: field(first, 0)?,
            form: field(second, 4)?,
            matrix: field(first, 6)?,
            color: field(second, 2)?,
            is_hidden: status.starts_with(b"01") || status.starts_with(b" 1"),
            cards: (
                usize::try_from(start - 1).unwrap_or(usize::MAX),
                usize::try_from(field(second, 3)?).ok()?,
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(body: &str, section: char, number: usize) -> String {
        format!("{body:<72}{section}{number:>7}\n")
    }

    fn file(global: &str, kind: i64, parameters: &[&str]) -> String {
        let count = parameters.len();
        let mut out = card("a file", 'S', 1);
        out += &card(global, 'G', 1);
        out += &card(
            &format!("{kind:>8}       1       0       0       0       0       0       0       0"),
            'D',
            1,
        );
        out += &card(
            &format!("{kind:>8}       0       2{count:>8}       0"),
            'D',
            2,
        );
        for (i, p) in parameters.iter().enumerate() {
            out += &card(&format!("{p:<64}{:>8}", 1), 'P', i + 1);
        }
        out + &card("S      1G      1D      2P      1", 'T', 1)
    }

    fn values(text: &str) -> Vec<Value> {
        let file = File::read(text.as_bytes()).unwrap();
        let (number, entry) = file.entries().next().unwrap();
        assert_eq!(file.entry(number), Some(entry));
        file.parameters(entry).unwrap()
    }

    /// PV-IGES-1.2
    #[test]
    fn values_read_with_the_delimiters_of_the_file() {
        use Value::{Default, Number, Text};
        let want = [
            Number(1.5),
            Number(-250.0),
            Default,
            Text("a,b;".to_owned()),
            Number(3.0),
        ];
        assert_eq!(
            values(&file(",,1Hx", 110, &["110,1.5,-2.5D2,,4Ha,b;,3;"])),
            want
        );
        let slashes = file("1H//1H#/1Hx", 110, &["110/1.5/-2.5E+02//4Ha,b;/3.#"]);
        assert_eq!(values(&slashes), want);
        // A string goes on over the end of a card, blanks and all.
        let long = format!("110,70H{}", "x".repeat(50));
        let read = values(&file(
            ",,",
            110,
            &[&long, &format!("{},2;", "y".repeat(13))],
        ));
        let text = format!("{}{}{}", "x".repeat(50), " ".repeat(7), "y".repeat(13));
        assert_eq!(read, [Text(text), Number(2.0)]);
    }

    /// PV-IGES-1.3
    #[test]
    fn what_is_no_iges_file_is_refused() {
        assert!(is_iges(file(",,", 110, &["110;"]).as_bytes()));
        for text in ["", "ISO-10303-21;", "solid x", &card("x", 'G', 1)] {
            assert!(!is_iges(text.as_bytes()), "{text}");
            assert_eq!(File::read(text.as_bytes()).err(), Some(ModelError::Damaged));
        }
        let compressed = File::read(card("", 'C', 1).as_bytes());
        assert_eq!(compressed.err(), Some(ModelError::Unsupported));
    }

    /// PV-IGES-5.1
    #[test]
    fn cards_are_not_read_without_end() {
        let text = file(",,", 110, &["110,1;"]);
        let file = File::read(text.as_bytes()).unwrap();
        let (_, entry) = file.entries().next().unwrap();
        let read = (0..100).filter(|_| file.parameters(entry).is_some());
        assert_eq!(read.count(), MAX_PASSES);
    }

    /// PV-IGES-5.1
    #[test]
    fn values_are_not_read_without_end() {
        // Two of the global section, and the kind and two more of the entity each time.
        let text = file(",,", 110, &["110,,1;"]);
        let read = |most: usize| {
            let file = File::read_within(text.as_bytes(), most)?;
            let (_, entry) = file.entries().next().unwrap();
            let read = [0; 2].map(|_| file.parameters(entry).is_some());
            file.check().map(|()| read)
        };
        let global = File::read(text.as_bytes()).unwrap().global.len();
        let refused = Err(ModelError::TooLarge("numbers"));
        assert_eq!(read(global + 6), Ok([true; 2]));
        assert_eq!(read(global + 5), refused);
        assert_eq!(read(0), refused);
    }
}
