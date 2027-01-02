//! From the text of a STEP file to its records, and whether their splines can be built.
//!
//! The text is read in one pass (ISO 10303-21, clear text encoding). Hostile text is refused
//! here: a stack overflow or a failed allocation can be caught nowhere, and a panic not on wasm.
//!
//! # Source
//!
//! Stands in place of the crate `ruststep` 0.4.0 (Apache-2.0, see THIRD-PARTY.md), whose grammar
//! it follows: `src/parser/token.rs` for words, numbers and names, `src/parser/exchange/` for
//! parameters, records and sections, and `src/ast/` for the records themselves.

use std::borrow::Cow;

use super::{args, as_f64};
use crate::loaders::ModelError;

/// An entity of the data section. Its words are those of the text, which holds many: each on its own would take as long
/// to put away as the rest of the file takes to read.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum EntityInstance<'a> {
    /// `#1=PLANE('',#2);`
    Simple { id: u64, record: Record<'a> },
    /// `#1=(A(1) B(2));`
    Complex { id: u64, records: Vec<Record<'a>> },
}

/// A keyword and what stands in its parentheses.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Record<'a> {
    pub name: Cow<'a, str>,
    pub args: Vec<Parameter<'a>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Parameter<'a> {
    /// `$` and `*`, and what nothing here reads: an empty list, a binary literal (`"0FF"`), the
    /// name of a constant (`#PI`) and of a value (`@1`).
    NotProvided,
    Integer(i64),
    Real(f64),
    /// Between its quotes, with a doubled quote as a typographic one.
    String(Cow<'a, str>),
    /// `.T.` without its dots.
    Enumeration(Cow<'a, str>),
    /// `#1`.
    Ref(u64),
    /// Never empty.
    List(Vec<Self>),
    /// The value of `LENGTH_MEASURE(1.)`.
    Typed(Box<Self>),
}

impl EntityInstance<'_> {
    /// The entity without the text that it was read from.
    pub(super) fn into_owned(self) -> EntityInstance<'static> {
        match self {
            Self::Simple { id, record } => EntityInstance::Simple {
                id,
                record: record.into_owned(),
            },
            Self::Complex { id, records } => EntityInstance::Complex {
                id,
                records: records.into_iter().map(Record::into_owned).collect(),
            },
        }
    }
}

impl Record<'_> {
    fn into_owned(self) -> Record<'static> {
        Record {
            name: Cow::Owned(self.name.into_owned()),
            args: self.args.into_iter().map(Parameter::into_owned).collect(),
        }
    }
}

impl Parameter<'_> {
    fn into_owned(self) -> Parameter<'static> {
        match self {
            Self::NotProvided => Parameter::NotProvided,
            Self::Integer(v) => Parameter::Integer(v),
            Self::Real(v) => Parameter::Real(v),
            Self::String(text) => Parameter::String(Cow::Owned(text.into_owned())),
            Self::Enumeration(word) => Parameter::Enumeration(Cow::Owned(word.into_owned())),
            Self::Ref(id) => Parameter::Ref(id),
            Self::List(list) => {
                Parameter::List(list.into_iter().map(Parameter::into_owned).collect())
            }
            Self::Typed(value) => Parameter::Typed(Box::new(value.into_owned())),
        }
    }
}

/// Deepest parenthesis nesting read, one stack frame each. Entity records nest three or four deep
/// (a complex entity, a list of lists of points).
const MAX_NESTING: usize = 64;

/// Parameters that one file may have, lists among them; a record counts as two. They take 32 bytes each, and the
/// names and lists more. A file of the largest size that is read has fewer, unless it is made of single digits to take
/// all memory.
const MAX_PARAMETERS: usize = 48_000_000;

#[cfg(test)]
thread_local! {
    /// How many files this thread has read.
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many parameters there are, with those in lists.
pub(super) fn size(args: &[Parameter]) -> usize {
    let sizes = args.iter().map(|p| match p {
        Parameter::List(list) => 1 + size(list),
        Parameter::Typed(value) => 1 + size(std::slice::from_ref(value)),
        Parameter::NotProvided
        | Parameter::Integer(_)
        | Parameter::Real(_)
        | Parameter::String(_)
        | Parameter::Enumeration(_)
        | Parameter::Ref(_) => 1,
    });
    sizes.sum()
}

/// Reads the data sections of an exchange file. A byte order mark, white space and comments
/// may stand before its first keyword; the header is stepped over unread.
///
/// Fails with [`ModelError::Damaged`] without that keyword, and with [`ModelError::DamagedAt`] where the
/// text breaks the grammar, for parentheses that nest deeper than [`MAX_NESTING`], and for an integer
/// over 64 bits. With more than [`MAX_PARAMETERS`] it is [`ModelError::TooLarge`].
pub(super) fn read(text: &str) -> Result<Vec<EntityInstance<'_>>, ModelError> {
    read_within(text, MAX_PARAMETERS)
}

fn read_within(text: &str, parameters: usize) -> Result<Vec<EntityInstance<'_>>, ModelError> {
    #[cfg(test)]
    READS.with(|n| n.set(n.get() + 1));
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader {
        left: parameters,
        ..Reader::new(text, 0)
    };
    reader.mark("ISO-10303-21;").ok_or(ModelError::Damaged)?;
    reader.data().ok_or_else(|| {
        if reader.is_full {
            return ModelError::TooLarge("numbers");
        }
        ModelError::DamagedAt {
            line: reader.line(),
        }
    })
}

/// Where the reading of a text stands.
struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    /// Parameters that may still be read.
    left: usize,
    /// Whether there were more.
    is_full: bool,
    /// The parameters so far of the lists that are open.
    open: Vec<Parameter<'a>>,
}

/// Where `FILE_NAME` starts, ignoring mentions in the description and comments. The apparent end of a
/// damaged header can itself be part of a sound name, so check the arguments in the original text.
pub(super) fn broken_name(file: &str, header: &str) -> Option<usize> {
    let mut reader = Reader::new(header, 0);
    let word = b"FILE_NAME";
    reader.through(word)?;
    let mut name = Reader::new(file, reader.at);
    if name.peek()? != b'(' || name.list(MAX_NESTING).is_some() {
        return None;
    }
    reader.at.checked_sub(word.len())
}

/// Where the header ends even if a quote is missing. Skip comments before the next word only once.
pub(super) fn header_end(file: &str) -> Option<usize> {
    let mut reader = Reader::new(file, 0);
    let end = "ENDSEC;";
    loop {
        let at = reader.at + file.get(reader.at..)?.find(end)?;
        reader.at = at + end.len();
        if reader.peek()? == b'D'
            && reader.run(is_word) == b"DATA"
            && matches!(reader.peek()?, b';' | b'(')
        {
            return Some(at);
        }
    }
}

/// The arguments of `FILE_SCHEMA`, ignoring mentions inside comments and quoted file names.
pub(super) struct Schema {
    pub span: std::ops::Range<usize>,
    pub is_ap242: bool,
}

pub(super) fn schema(header: &str) -> Option<Schema> {
    let mut reader = Reader::new(header, 0);
    reader.through(b"FILE_SCHEMA")?;
    let start = reader.at;
    let args = reader.list(MAX_NESTING)?;
    let names = match args.as_slice() {
        [Parameter::List(names)] => names.as_slice(),
        other => other,
    };
    let is_ap242 = names.iter().any(|name| {
        matches!(name, Parameter::String(s)
            if s.trim_start().get(..6).is_some_and(|start| start.eq_ignore_ascii_case("AP242_")))
    });
    Some(Schema {
        span: start..reader.at,
        is_ap242,
    })
}

/// A named data section declares the schemas it uses a second time.
pub(super) fn data_arguments(file: &str, after_schema: usize) -> Option<std::ops::Range<usize>> {
    let mut reader = Reader::new(file, after_schema);
    reader.through(b"DATA")?;
    let start = reader.at;
    reader.list(MAX_NESTING)?;
    Some(start..reader.at)
}

impl<'a> Reader<'a> {
    fn new(text: &'a str, at: usize) -> Self {
        Self {
            text: text.as_bytes(),
            at,
            left: MAX_PARAMETERS,
            is_full: false,
            open: Vec::new(),
        }
    }

    /// Counts what is kept in memory.
    fn keep(&mut self, parameters: usize) -> Option<()> {
        let left = self.left.checked_sub(parameters);
        self.is_full |= left.is_none();
        self.left = left?;
        Some(())
    }

    /// The entities of all data sections, from behind the first keyword of the file.
    fn data(&mut self) -> Option<Vec<EntityInstance<'a>>> {
        self.through(b"DATA")?;
        let mut out = Vec::new();
        loop {
            if self.peek()? == b'(' {
                self.list(MAX_NESTING)?;
            }
            self.need(b';')?;
            while self.eat(b'#') {
                out.push(self.entity()?);
            }
            self.mark("ENDSEC;")?;
            // What else may follow is not read, sound or not.
            if self.mark("DATA").is_none() {
                return Some(out);
            }
        }
    }

    /// The line where the reading stands, from 1.
    fn line(&self) -> u32 {
        let read = self.text.get(..self.at).unwrap_or(self.text);
        let ends = read.split(|b| *b == b'\n').count() - 1;
        u32::try_from(ends).unwrap_or(u32::MAX).saturating_add(1)
    }

    /// Steps through the header up to and including a keyword.
    fn through(&mut self, keyword: &[u8]) -> Option<()> {
        loop {
            match self.peek()? {
                b'\'' => {
                    self.string()?;
                }
                b if is_word(b) => {
                    if self.run(is_word) == keyword {
                        return Some(());
                    }
                }
                _ => self.at += 1,
            }
        }
    }

    /// An entity from behind its `#`.
    fn entity(&mut self) -> Option<EntityInstance<'a>> {
        let id = self.id()?;
        self.need(b'=')?;
        let entity = if self.eat(b'(') {
            let mut records = Vec::new();
            while !self.eat(b')') {
                records.push(self.record()?);
            }
            EntityInstance::Complex { id, records }
        } else {
            let record = self.record()?;
            EntityInstance::Simple { id, record }
        };
        self.need(b';')?;
        Some(entity)
    }

    fn record(&mut self) -> Option<Record<'a>> {
        self.keep(2)?;
        Some(Record {
            name: self.keyword()?.into(),
            args: self.list(MAX_NESTING)?,
        })
    }

    fn list(&mut self, depth: usize) -> Option<Vec<Parameter<'a>>> {
        let depth = depth.checked_sub(1)?;
        self.need(b'(')?;
        if self.eat(b')') {
            return Some(Vec::new());
        }
        let start = self.open.len();
        loop {
            let parameter = self.parameter(depth)?;
            self.open.push(parameter);
            if !self.eat(b',') {
                break;
            }
        }
        self.need(b')')?;
        // With room for no more than it has: there are many lists, and most are short.
        Some(self.open.drain(start..).collect())
    }

    fn parameter(&mut self, depth: usize) -> Option<Parameter<'a>> {
        self.keep(1)?;
        Some(match self.peek()? {
            b'$' | b'*' => {
                self.at += 1;
                Parameter::NotProvided
            }
            b'#' => {
                self.at += 1;
                self.name()?
            }
            b'@' => {
                self.at += 1;
                self.name()?;
                Parameter::NotProvided
            }
            b'\'' => Parameter::String(self.string()?),
            b'"' => {
                self.at += 1;
                self.run(|b| b != b'"');
                self.need(b'"')?;
                Parameter::NotProvided
            }
            b'.' if !self.text.get(self.at + 1).is_some_and(u8::is_ascii_digit) => {
                self.at += 1;
                let value = self.keyword()?;
                self.need(b'.')?;
                Parameter::Enumeration(value.into())
            }
            b'(' => match self.list(depth)? {
                list if list.is_empty() => Parameter::NotProvided,
                list => Parameter::List(list),
            },
            b'0'..=b'9' | b'+' | b'-' | b'.' => self.number()?,
            _ => {
                self.keyword()?;
                let depth = depth.checked_sub(1)?;
                self.need(b'(')?;
                let value = self.parameter(depth)?;
                self.need(b')')?;
                Parameter::Typed(Box::new(value))
            }
        })
    }

    /// What a name says from behind its `#` or `@`: a number, or nothing for a constant.
    fn name(&mut self) -> Option<Parameter<'a>> {
        if self.text.get(self.at)?.is_ascii_digit() {
            return self.id().map(Parameter::Ref);
        }
        self.keyword()?;
        Some(Parameter::NotProvided)
    }

    fn id(&mut self) -> Option<u64> {
        let digits = self.run(|b| b.is_ascii_digit());
        let value = digits.iter().try_fold(0_u64, |sum, b| {
            sum.checked_mul(10)?.checked_add(u64::from(b - b'0'))
        });
        value.filter(|_| !digits.is_empty())
    }

    /// A keyword, also one of a user (`!NAME`).
    fn keyword(&mut self) -> Option<&'a str> {
        self.eat(b'!');
        self.peek()?;
        let word = self.run(is_word);
        let starts = word.first().is_some_and(|b| !b.is_ascii_digit());
        str::from_utf8(word).ok().filter(|_| starts)
    }

    fn string(&mut self) -> Option<Cow<'a, str>> {
        self.need(b'\'')?;
        let mut out = Cow::Borrowed("");
        loop {
            // Quotes are ASCII, so that a cut at one leaves whole characters.
            out += str::from_utf8(self.run(|b| b != b'\'')).ok()?;
            self.text.get(self.at)?;
            self.at += 1;
            if self.text.get(self.at) != Some(&b'\'') {
                return Some(out);
            }
            self.at += 1;
            out += "\u{2019}";
        }
    }

    /// An integer, or a real, which has a point or an exponent. Blanks around the signs are read, as `ruststep` does,
    /// and so are the small `e`, a number without a digit before its point and an exponent without a point, which some
    /// programs write.
    fn number(&mut self) -> Option<Parameter<'a>> {
        let start = self.at;
        let mut is_spaced = self.sign()?;
        let whole = self.digits();
        let has_point = self.text.get(self.at) == Some(&b'.');
        if has_point {
            self.at += 1;
            if self.digits() + whole == 0 {
                return None;
            }
        } else if whole == 0 {
            return None;
        }
        let has_exponent = matches!(self.text.get(self.at), Some(b'E' | b'e'));
        if has_exponent {
            self.at += 1;
            let sign = self.at;
            self.peek()?;
            is_spaced |= self.at > sign;
            is_spaced |= self.sign()?;
            if self.digits() == 0 {
                return None;
            }
        }
        let text = str::from_utf8(self.text.get(start..self.at)?).ok()?;
        let text = if is_spaced {
            // Comments can stand there too.
            Cow::Owned(unspaced(text))
        } else {
            Cow::Borrowed(text)
        };
        if has_point || has_exponent {
            text.parse().ok().map(Parameter::Real)
        } else {
            text.parse().ok().map(Parameter::Integer)
        }
    }

    /// Steps over a sign, if there is one, and the blanks after it. Whether there were some.
    fn sign(&mut self) -> Option<bool> {
        if !matches!(self.peek()?, b'-' | b'+') {
            return Some(false);
        }
        self.at += 1;
        let behind = self.at;
        self.peek()?;
        Some(self.at > behind)
    }

    /// Steps over digits. How many there are.
    fn digits(&mut self) -> usize {
        self.run(|b| b.is_ascii_digit()).len()
    }

    /// The bytes from here on that `keep` takes, stepped over.
    fn run(&mut self, keep: impl Fn(u8) -> bool) -> &'a [u8] {
        let rest = self.text.get(self.at..).unwrap_or_default();
        let end = rest.iter().position(|b| !keep(*b)).unwrap_or(rest.len());
        self.at += end;
        rest.get(..end).unwrap_or_default()
    }

    /// Steps over white space and comments. The next byte; `None` at the end of the text and in a
    /// comment without an end.
    fn peek(&mut self) -> Option<u8> {
        loop {
            self.run(|b| b.is_ascii_whitespace());
            let rest = self.text.get(self.at..)?;
            let Some(comment) = rest.strip_prefix(b"/*") else {
                return rest.first().copied();
            };
            self.at += 4 + comment.windows(2).position(|w| w == b"*/")?;
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        let is_next = self.peek() == Some(b);
        self.at += usize::from(is_next);
        is_next
    }

    fn need(&mut self, b: u8) -> Option<()> {
        self.eat(b).then_some(())
    }

    /// Steps over a word that must stand here.
    fn mark(&mut self, word: &str) -> Option<()> {
        self.peek()?;
        let rest = self.text.get(self.at..)?;
        rest.starts_with(word.as_bytes()).then_some(())?;
        self.at += word.len();
        Some(())
    }
}

/// A number without the blanks and comments in it.
fn unspaced(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, behind)) = rest.split_once("/*") {
        out.push_str(before);
        rest = behind.split_once("*/").map_or("", |(_, behind)| behind);
    }
    out.push_str(rest);
    out.retain(|c| !c.is_ascii_whitespace());
    out
}

fn is_word(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'
}

/// Whether the splines of the file can be built, see [`spline_is_sound`].
pub(super) fn geometry_is_sound(entities: &[EntityInstance]) -> bool {
    records(entities).all(|(r, simple)| spline_is_sound(r, simple))
}

/// Every record, and whether it is an entity of its own rather than a part of a complex one.
fn records<'a>(entities: &'a [EntityInstance]) -> impl Iterator<Item = (&'a Record<'a>, bool)> {
    entities.iter().flat_map(|e| {
        let (records, simple) = match e {
            EntityInstance::Simple { record, .. } => (std::slice::from_ref(record), true),
            EntityInstance::Complex { records, .. } => (&records[..], false),
        };
        records.iter().map(move |r| (r, simple))
    })
}

/// Largest spline degree and knot multiplicity read. A multiplicity is at most the degree plus
/// one, and real degrees are far below this; one knot is made per unit
/// of either.
const MAX_MULTIPLICITY: i64 = 64;

/// Whether the knots of a record that is or belongs to a B-spline can be made, by whose numbers the
/// geometry library indexes and allocates:
/// - each degree is in `1..=MAX_MULTIPLICITY` and below the number of control points;
/// - there are as many multiplicities as knots, each in `1..=MAX_MULTIPLICITY`, the knots
///   finite and non-decreasing;
/// - a rational spline has weights.
fn spline_is_sound(record: &Record, simple: bool) -> bool {
    let a = args(record);
    let name = &*record.name;
    // Argument positions of the first degree (the control points follow the last one) and of
    // (multiplicities, knots), per parameter direction.
    let first = usize::from(simple);
    let (degrees, knots): (usize, &[(usize, usize)]) = match (name, simple) {
        ("B_SPLINE_CURVE_WITH_KNOTS", true) => (1, &[(6, 7)]),
        ("B_SPLINE_CURVE_WITH_KNOTS", false) => (0, &[(0, 1)]),
        ("B_SPLINE_SURFACE_WITH_KNOTS", true) => (2, &[(8, 10), (9, 11)]),
        ("B_SPLINE_SURFACE_WITH_KNOTS", false) => (0, &[(0, 2), (1, 3)]),
        ("BEZIER_CURVE" | "UNIFORM_CURVE" | "QUASI_UNIFORM_CURVE", true)
        | ("B_SPLINE_CURVE", false) => (1, &[]),
        ("BEZIER_SURFACE" | "UNIFORM_SURFACE" | "QUASI_UNIFORM_SURFACE", true)
        | ("B_SPLINE_SURFACE", false) => (2, &[]),
        ("RATIONAL_B_SPLINE_CURVE" | "RATIONAL_B_SPLINE_SURFACE", false) => {
            return matches!(a.first(), Some(Parameter::List(w)) if !w.is_empty());
        }
        _ => return true,
    };
    let points = match (degrees, a.get(first + degrees)) {
        (0, _) => Vec::new(),
        (1, Some(Parameter::List(points))) => vec![points.len()],
        (2, Some(Parameter::List(rows))) => {
            let row = |r: &Parameter| match r {
                Parameter::List(points) => points.len(),
                _ => 0,
            };
            vec![rows.len(), rows.iter().map(row).min().unwrap_or(0)]
        }
        _ => return false,
    };
    let degrees_ok = points.iter().enumerate().all(|(k, &points)| {
        matches!(a.get(first + k), Some(Parameter::Integer(d))
            if (1..=MAX_MULTIPLICITY).contains(d) && (*d as usize) < points)
    });
    degrees_ok
        && knots
            .iter()
            .all(|&(m, k)| knot_list_is_sound(a.get(m), a.get(k)))
}

fn knot_list_is_sound(multiplicities: Option<&Parameter>, knots: Option<&Parameter>) -> bool {
    let (Some(Parameter::List(m)), Some(Parameter::List(k))) = (multiplicities, knots) else {
        return false;
    };
    if m.len() != k.len() {
        return false;
    }
    let counts_ok = m
        .iter()
        .all(|p| matches!(p, Parameter::Integer(n) if (1..=MAX_MULTIPLICITY).contains(n)));
    let mut previous = f64::NEG_INFINITY;
    let knots_ok = k.iter().all(|p| {
        as_f64(p).is_some_and(|v| {
            let ok = v.is_finite() && v >= previous;
            previous = v;
            ok
        })
    });
    counts_ok && knots_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The records of `#1` as the reader gives them.
    fn one(record: &str) -> Option<EntityInstance<'static>> {
        let text = format!("#1={record};");
        file(&text).ok()?.pop().map(EntityInstance::into_owned)
    }

    fn args_of(record: &str) -> Option<Vec<Parameter<'static>>> {
        match one(record)? {
            EntityInstance::Simple { record, .. } => Some(record.args),
            EntityInstance::Complex { .. } => None,
        }
    }

    /// S6-4: parentheses count outside strings and comments only.
    #[test]
    fn nesting_is_counted_outside_strings_and_comments() {
        let nested = |open: &str, n: usize| format!("A({}1{})", open.repeat(n), ")".repeat(n));
        for open in ["(", "B("] {
            assert!(one(&nested(open, MAX_NESTING - 1)).is_some());
            assert!(one(&nested(open, MAX_NESTING)).is_none());
            assert!(one(&nested(open, 1_000_000)).is_none());
        }
        let deep = "(".repeat(100);
        assert!(one(&format!("A('{deep}it''s', /* {deep} */ 1)")).is_some());
        assert!(one(&format!("A('it''s', {deep}1)")).is_none());
        // Nothing hides behind a string or comment without an end.
        assert!(one("A('(((").is_none());
        assert!(one("A(/* (((").is_none());
    }

    /// PV-MOD-3.6: what the grammar allows, and how it reads.
    #[test]
    fn every_kind_of_parameter_reads() {
        use Parameter::{Enumeration, Integer, List, NotProvided, Real, Ref, String, Typed};
        let text = |s: &str| String(s.to_owned().into());
        let word = |s: &str| Enumeration(s.to_owned().into());
        for (record, want) in [
            ("A()", vec![]),
            ("A( $ , * )", vec![NotProvided, NotProvided]),
            ("A((), ( /* none */ ))", vec![NotProvided, NotProvided]),
            ("A(\"0FF\",#PI,@7)", vec![NotProvided; 3]),
            (
                "A((1,(#2)))",
                vec![List(vec![Integer(1), List(vec![Ref(2)])])],
            ),
            (
                "A( /* the maker's */ '', 'it''s', '''')",
                vec![text(""), text("it\u{2019}s"), text("\u{2019}")],
            ),
            ("A('END-ISO-10303-21;')", vec![text("END-ISO-10303-21;")]),
            ("A('\u{b5}m')", vec![text("\u{b5}m")]),
            ("A(.T., .MILLI.)", vec![word("T"), word("MILLI")]),
            ("A(LENGTH_MEASURE(2.5))", vec![Typed(Box::new(Real(2.5)))]),
            (
                "A(-3,+4,-0.5,1.E3,1.5E-3)",
                vec![
                    Integer(-3),
                    Integer(4),
                    Real(-0.5),
                    Real(1000.0),
                    Real(0.0015),
                ],
            ),
            ("!A(1. , 2.E - 1)", vec![Real(1.0), Real(0.2)]),
            ("A(1.0e+0,1.5e-3)", vec![Real(1.0), Real(0.0015)]),
            // PV-MOD-3.14: what the grammar does not have, but some programs write.
            (
                "A(.5,-.25,+ .5E1,1E-3,2e+2)",
                vec![Real(0.5), Real(-0.25), Real(5.0), Real(0.001), Real(200.0)],
            ),
            ("A(- /* 7 */ 1.5E - /*8*/ 1)", vec![Real(-0.15)]),
        ] {
            assert_eq!(args_of(record), Some(want), "{record}");
        }
        let parts = match one("( A(1) B() )") {
            Some(EntityInstance::Complex { id: 1, records }) => records,
            other => panic!("{other:?}"),
        };
        let names: Vec<_> = parts.iter().map(|r| &*r.name).collect();
        assert_eq!(names, ["A", "B"]);
    }

    #[test]
    fn text_that_breaks_the_grammar_is_refused() {
        let bad = "A(1|A(1))|A(1,)|A(,1)|A 1|a(1)|1A(1)|A(.T)|A(.)|A(-.)|A(.E1)|A(1E)|A(1E-)|A(E5.)|A(1 2)|A(--1)|A(1.E)|A(#)|\
                   A(\"0FF)|(A(1)|A(1);B(2)|";
        for bad in bad.split('|') {
            assert_eq!(one(bad), None, "{bad}");
        }
    }

    /// SM8-13: numbers that do not fit their type.
    #[test]
    fn numbers_that_cannot_be_held_are_refused() {
        for good in [
            "9223372036854775807",
            "-000000000000000000000001",
            "99999999999999999999.",
            "0.12345678901234567890123",
            "1.E+0308",
            "#18446744073709551615",
            ".T12345678901234567890123.",
            "'99999999999999999999'",
        ] {
            assert!(one(&format!("A({good})")).is_some(), "{good}");
        }
        for bad in [
            "99999999999999999999",
            "-9223372036854775809",
            "#18446744073709551616",
        ] {
            assert!(one(&format!("A({bad})")).is_none(), "{bad}");
        }
    }

    /// PV-MOD-3.6: what may stand before the first keyword, in the other sections and at the end.
    #[test]
    fn sections_are_found_past_comments_and_strings() {
        for text in [
            "\u{feff} \r\n/* it's */ ISO-10303-21;HEADER;A(' DATA; ');ENDSEC;DATA;#1=B();ENDSEC;",
            "ISO-10303-21;HEADER;A();ENDSEC;ANCHOR;<a>=#1;ENDSEC;DATA('x',(''));#1=B();ENDSEC;x'",
            "ISO-10303-21;HEADER;MY_DATA();ENDSEC;DATA;#1=B();ENDSEC;SIGNATURE;#1=C(",
        ] {
            let record = Record {
                name: "B".into(),
                args: Vec::new(),
            };
            let want = vec![EntityInstance::Simple { id: 1, record }];
            assert_eq!(read(text), Ok(want), "{text}");
        }
    }

    /// PV-MOD-3.11
    #[test]
    fn every_data_section_is_read() {
        let sections = "ISO-10303-21;HEADER;A();ENDSEC;DATA('a',(''));#1=B();ENDSEC;\n\
                        /* more */ DATA('b',(''));#2=C();ENDSEC;END-ISO-10303-21;";
        let read = read(sections).unwrap();
        let names: Vec<_> = records(&read).map(|(r, _)| &*r.name).collect();
        assert_eq!(names, ["B", "C"]);
    }

    /// PV-MOD-6.3
    #[test]
    fn a_broken_file_says_in_which_line() {
        let text = "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1=B();\n#2=C(1,,2);\nENDSEC;\n";
        assert_eq!(read(text), Err(ModelError::DamagedAt { line: 6 }));
        assert_eq!(read("a letter"), Err(ModelError::Damaged));
    }

    /// PV-MOD-6.1
    #[test]
    fn a_file_with_too_many_parameters_is_refused() {
        let text = |data: &str| format!("ISO-10303-21;HEADER;ENDSEC;DATA;{data}ENDSEC;");
        let refused = Err(ModelError::TooLarge("numbers"));
        for (data, needed) in [
            ("#1=A(1,(2,3),$);", 7),
            ("#1=A(B(1));", 4),
            ("#1=(A()B(.T.));", 5),
            ("#1=A();#2=B();", 4),
        ] {
            let text = text(data);
            assert!(read_within(&text, needed).is_ok(), "{data}");
            assert_eq!(read_within(&text, needed - 1), refused, "{data}");
        }
        // A file that is broken before it is too large is that.
        let broken = text("#1=A(1,,2);#2=B(1,2,3);");
        assert_eq!(
            read_within(&broken, 4),
            Err(ModelError::DamagedAt { line: 1 })
        );
    }

    fn file(data: &str) -> Result<Vec<EntityInstance<'static>>, ModelError> {
        let text = format!(
            "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');\
             FILE_NAME('a','',(''),(''),'','','');FILE_SCHEMA(('A'));ENDSEC;\
             DATA;{data}ENDSEC;END-ISO-10303-21;"
        );
        let read = read(&text)?;
        Ok(read.into_iter().map(EntityInstance::into_owned).collect())
    }

    /// SM8-12: a knot is made per unit of the degree.
    #[test]
    fn spline_degrees_and_weights_are_checked() {
        let sound = |data: &str| geometry_is_sound(&file(data).unwrap());
        for kind in ["BEZIER_CURVE", "UNIFORM_CURVE", "QUASI_UNIFORM_CURVE"] {
            let curve = |d: &str| format!("#1={kind}('',{d},(#8,#8),.UNSPECIFIED.,.F.,.F.);");
            assert!(sound(&curve("1")));
            for degree in ["2", "0", "-1", "900000000000", "$"] {
                assert!(!sound(&curve(degree)), "{kind} {degree}");
            }
        }
        for kind in ["BEZIER_SURFACE", "UNIFORM_SURFACE", "QUASI_UNIFORM_SURFACE"] {
            let surface = |u: &str, v: &str| {
                format!("#1={kind}('',{u},{v},((#8,#8,#8),(#8,#8,#8)),.UNSPECIFIED.,.F.,.F.,.F.);")
            };
            assert!(sound(&surface("1", "2")));
            assert!(!sound(&surface("2", "2")), "{kind}");
            assert!(!sound(&surface("1", "3000000000")), "{kind}");
        }
        let rational = |degree: &str, weights: &str| {
            format!(
                "#1=(BOUNDED_CURVE() B_SPLINE_CURVE({degree},(#8,#8),.UNSPECIFIED.,.F.,.F.) \
                 CURVE() GEOMETRIC_REPRESENTATION_ITEM() RATIONAL_B_SPLINE_CURVE({weights}) \
                 REPRESENTATION_ITEM('') UNIFORM_CURVE());"
            )
        };
        assert!(sound(&rational("1", "(1.,1.)")));
        assert!(!sound(&rational("3000000000", "(1.,1.)")));
        assert!(!sound(&rational("1", "")));
        assert!(!sound(&rational("1", "()")));
    }
}
