//! From the text of a STEP file to records that are safe to hand to the geometry kernel.
//!
//! The exchange parser and the kernel unwrap, recurse and allocate by what they read. A panic
//! can be caught where panics unwind, which they do not do on wasm; a stack overflow or a
//! failed allocation can be caught nowhere. So hostile text and records are refused here.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use truck_stepio::r#in::ruststep::ast::{DataSection, EntityInstance, Parameter, Record};

use super::{args, as_f64, refs};

/// Deepest parenthesis nesting read. Entity records nest three or four deep (a complex
/// entity, a list of lists of points); the exchange parser recurses once per level and
/// overflows the stack a few thousand levels down.
const MAX_NESTING: usize = 64;

/// Most digits of an integer read: any such number fits `i64`, which the parser unwraps.
const MAX_INTEGER_DIGITS: usize = 18;

/// Most digits of an exponent read; `f64` needs three.
const MAX_EXPONENT_DIGITS: usize = 4;

/// Length of a line of the text given to the parser, before it is broken at the next place
/// that allows it. The parser pads its error message to the column of a mistake, and a width
/// over 65 535 panics.
const LINE: usize = 1000;

/// Longest word outside strings (a keyword, a number); longer ones could not be broken.
const MAX_WORD: usize = 4096;

#[cfg(test)]
thread_local! {
    /// How many files this thread has read.
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reads the first data section of an exchange file.
pub(super) fn read(text: &str) -> Option<DataSection> {
    #[cfg(test)]
    READS.with(|n| n.set(n.get() + 1));
    let text = plain_text(text)?;
    // `plain_text` keeps out what is known to make the parser panic; this is a second defence.
    let parse = || truck_stepio::r#in::ruststep::parser::parse(&text).ok();
    let exchange = catch_unwind(AssertUnwindSafe(parse)).ok()??;
    exchange.data.into_iter().next()
}

/// Rewrites an exchange file into the form the parser reads, which is stricter than
/// ISO 10303-21, or refuses it:
/// - what stands before the first keyword (a byte order mark, white space, comments) and after
///   the end marker goes, and comments and runs of white space become one blank;
/// - doubled quotes inside strings (`'it''s'`) become typographic ones;
/// - an empty list and a binary literal (`"0FF"`), which the parser does not know, become `$`;
/// - long lines are broken.
///
/// `None` for parentheses that nest too deep, numbers the parser cannot hold, overlong words,
/// and a string or comment without an end.
fn plain_text(text: &str) -> Option<String> {
    let bytes = text.strip_prefix('\u{feff}').unwrap_or(text).as_bytes();
    let mut out = Writer {
        text: Vec::with_capacity(bytes.len()),
        ..Writer::default()
    };
    let mut depth = 0usize;
    // The last two bytes that are not blanks, and where the last one stands in `out`.
    let (mut before, mut last, mut last_at) = (0u8, 0u8, 0usize);
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2 + find(&bytes[i + 2..], b"*/")? + 2;
                out.blank(b' ');
                continue;
            }
            b if b.is_ascii_whitespace() => {
                out.blank(if b == b'\n' { b'\n' } else { b' ' });
                i += 1;
                continue;
            }
            _ => {}
        }
        let at = out.text.len();
        match b {
            b'\'' => {
                out.text.push(b);
                i += 1;
                loop {
                    let end = find(&bytes[i..], b"'")?;
                    out.text.extend_from_slice(&bytes[i..i + end]);
                    i += end + 1;
                    if bytes.get(i) != Some(&b'\'') {
                        break;
                    }
                    out.text.extend_from_slice("\u{2019}".as_bytes());
                    i += 1;
                }
                out.text.push(b);
                out.word_ends();
            }
            b'"' => {
                i += 1 + find(&bytes[i + 1..], b"\"")? + 1;
                out.text.push(b'$');
                out.word_ends();
            }
            b')' if last == b'(' && matches!(before, b'(' | b',') => {
                depth = depth.saturating_sub(1);
                out.text.truncate(last_at);
                out.text.push(b'$');
                (before, last) = (before, b'$');
                i += 1;
                continue;
            }
            b'(' | b')' | b',' | b';' | b'=' => {
                match b {
                    b'(' => depth += 1,
                    b')' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                if depth > MAX_NESTING {
                    return None;
                }
                i += 1;
                out.text.push(b);
                if b == b';' && out.text.ends_with(b"END-ISO-10303-21;") {
                    break;
                }
                out.word_ends();
            }
            _ => {
                let end = word_end(bytes, i);
                if end - i > MAX_WORD || !numbers_fit(&bytes[i..], end - i) {
                    return None;
                }
                out.text.extend_from_slice(&bytes[i..end]);
                i = end;
            }
        }
        (before, last, last_at) = (last, b, at);
    }
    String::from_utf8(out.text).ok()
}

/// The text under construction.
#[derive(Default)]
struct Writer {
    text: Vec<u8>,
    /// Where its last line starts.
    line: usize,
}

impl Writer {
    /// Adds a blank, unless there is one already or nothing before it.
    fn blank(&mut self, b: u8) {
        if self.text.last().is_some_and(|l| !l.is_ascii_whitespace()) {
            self.text.push(b);
            if b == b'\n' {
                self.line = self.text.len();
            }
        }
        self.word_ends();
    }

    /// Breaks a long line here, between two words.
    fn word_ends(&mut self) {
        if self.text.len() - self.line.min(self.text.len()) > LINE {
            self.text.push(b'\n');
            self.line = self.text.len();
        }
    }
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|w| w == what)
}

/// Where the word at `start` ends: before a blank, a comment or a character with a meaning of
/// its own.
fn word_end(bytes: &[u8], start: usize) -> usize {
    let rest = &bytes[start..];
    let end = (1..rest.len()).find(|&k| {
        rest[k].is_ascii_whitespace()
            || matches!(rest[k], b'\'' | b'"' | b'(' | b')' | b',' | b';' | b'=')
            || rest[k..].starts_with(b"/*")
    });
    start + end.unwrap_or(rest.len())
}

/// Whether the parser can hold the numbers of a word of `length` bytes at the start of `rest`.
/// The digits of entity names and keywords are no numbers.
fn numbers_fit(rest: &[u8], length: usize) -> bool {
    let word = &rest[..length];
    let digits = |from: &[u8]| from.iter().take_while(|b| b.is_ascii_digit()).count();
    let significant = |from: &[u8], count: usize| {
        count - from[..count].iter().take_while(|b| **b == b'0').count()
    };
    let start = word.iter().take_while(|b| matches!(b, b'+' | b'-')).count();
    // A real without digits before its point is not one the parser reads.
    let whole = digits(&word[start..]);
    if whole == 0 {
        return true;
    }
    let after = start + whole;
    if word.get(after) != Some(&b'.') {
        return significant(&word[start..], whole) <= MAX_INTEGER_DIGITS;
    }
    let after = after + 1 + digits(&word[after + 1..]);
    if word.get(after) != Some(&b'E') {
        return true;
    }
    // The parser takes blanks (here also comments) around the sign of an exponent.
    let blanks = |from: usize| {
        let mut at = from;
        loop {
            match rest.get(at) {
                Some(b) if b.is_ascii_whitespace() => at += 1,
                Some(b'/') if rest.get(at + 1) == Some(&b'*') => {
                    match find(&rest[at + 2..], b"*/") {
                        Some(end) => at += end + 4,
                        None => return at,
                    }
                }
                _ => return at,
            }
        }
    };
    let mut at = blanks(after + 1);
    if matches!(rest.get(at), Some(b'+' | b'-')) {
        at = blanks(at + 1);
    }
    let rest = &rest[at.min(rest.len())..];
    significant(rest, digits(rest)) <= MAX_EXPONENT_DIGITS
}

/// Whether the kernel can convert the curves and surfaces of the file without recursing or
/// allocating without a bound.
pub(super) fn geometry_is_sound(entities: &[EntityInstance]) -> bool {
    records(entities).all(|(r, simple)| spline_is_sound(r, simple)) && references_end(entities)
}

/// Every record, and whether it is an entity of its own rather than a part of a complex one.
fn records(entities: &[EntityInstance]) -> impl Iterator<Item = (&Record, bool)> {
    entities.iter().flat_map(|e| {
        let (records, simple) = match e {
            EntityInstance::Simple { record, .. } => (std::slice::from_ref(record), true),
            EntityInstance::Complex { subsuper, .. } => (&subsuper.0[..], false),
        };
        records.iter().map(move |r| (r, simple))
    })
}

/// Largest spline degree and knot multiplicity read. A multiplicity is at most the degree plus
/// one, and real degrees are far below this; the geometry kernel makes one knot per unit of
/// either and reads a negative one as `usize::MAX`.
const MAX_MULTIPLICITY: i64 = 64;

/// Whether a record that is or belongs to a B-spline can be handed to the geometry kernel,
/// which unwraps, indexes and allocates by what it reads:
/// - each degree is in `1..=MAX_MULTIPLICITY` and below the number of control points;
/// - there are as many multiplicities as knots, each in `1..=MAX_MULTIPLICITY`, the knots
///   finite and non-decreasing;
/// - a rational spline has weights.
fn spline_is_sound(record: &Record, simple: bool) -> bool {
    let a = args(record);
    let name = record.name.as_str();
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

/// Longest chain of curves and surfaces defined by others; real ones are about five long.
const MAX_CHAIN: usize = 32;

/// Most curves and surfaces one of them may stand for. The kernel copies a definition for
/// every reference to it, so repeated references multiply.
const MAX_DEFINITION: usize = 256;

/// Records of curves and surfaces that are defined by other curves and surfaces.
const DERIVED: [&str; 6] = [
    "SURFACE_CURVE",
    "SEAM_CURVE",
    "PCURVE",
    "DEFINITIONAL_REPRESENTATION",
    "SURFACE_OF_LINEAR_EXTRUSION",
    "SURFACE_OF_REVOLUTION",
];

/// Whether the definition of every curve and surface ends. The kernel resolves references by
/// recursion: one that comes back to itself overflows the stack.
fn references_end(entities: &[EntityInstance]) -> bool {
    // The kernel keeps every kind of record an id names, so all of them count.
    let mut uses: HashMap<u64, Vec<u64>> = HashMap::new();
    for entity in entities {
        if let EntityInstance::Simple { id, record } = entity
            && DERIVED.contains(&record.name.as_str())
        {
            refs(&record.parameter, uses.entry(*id).or_default());
        }
    }
    // (length of the longest chain, number of definitions) of each one, itself included.
    let mut sizes: HashMap<u64, (usize, usize)> = HashMap::new();
    for &start in uses.keys() {
        // Depth first, a definition before what uses it. A chain that is too long, as a cycle
        // is, ends the search.
        let mut path = vec![(start, 0usize, (1usize, 1usize))];
        while let Some((id, next, size)) = path.last_mut() {
            if sizes.contains_key(id) {
                path.pop();
                continue;
            }
            let Some(used) = uses[id].get(*next) else {
                sizes.insert(*id, *size);
                path.pop();
                continue;
            };
            if !uses.contains_key(used) {
                *next += 1;
            } else if let Some(&(chain, count)) = sizes.get(used) {
                *next += 1;
                *size = (size.0.max(chain + 1), size.1 + count);
                if size.0 > MAX_CHAIN || size.1 > MAX_DEFINITION {
                    return false;
                }
            } else {
                let used = *used;
                if path.len() >= MAX_CHAIN {
                    return false;
                }
                path.push((used, 0, (1, 1)));
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Option<String> {
        plain_text(text)
    }

    /// S6-4: parentheses count outside strings and comments only.
    #[test]
    fn nesting_is_counted_outside_strings_and_comments() {
        let nested = |n: usize| format!("#1=A({}1{});", "(".repeat(n), ")".repeat(n));
        assert!(plain(&nested(MAX_NESTING - 1)).is_some());
        assert!(plain(&nested(MAX_NESTING)).is_none());
        let deep = "(".repeat(100);
        assert!(plain(&format!("#1 = A('{deep}it''s', /* {deep} */ 1);")).is_some());
        assert!(plain(&format!("#1 = A('it''s', {deep}1);")).is_none());
        // Nothing hides behind a string or comment without an end.
        assert!(plain("#1 = A('(((").is_none());
        assert!(plain("#1 = A(/* (((").is_none());
    }

    #[test]
    fn the_text_is_put_into_the_form_the_parser_reads() {
        for (text, want) in [
            ("\u{feff} \r\n/* it's */ ISO", "ISO"),
            (
                "A( /* the maker's */ '', 'it''s' );",
                "A( '', 'it\u{2019}s' );",
            ),
            ("A('''');", "A('\u{2019}');"),
            ("A(());", "A($);"),
            ("A( 1 , ( /* none */ ) , 2);", "A( 1 , $ , 2);"),
            ("A(\"0FF\",B(),(()));", "A($,B(),($));"),
            ("(A() B());", "(A() B());"),
            ("A();", "A();"),
            ("END-ISO-10303-21; 'left over", "END-ISO-10303-21;"),
            ("A('END-ISO-10303-21;');B", "A('END-ISO-10303-21;');B"),
        ] {
            assert_eq!(plain(text).as_deref(), Some(want), "{text}");
        }
    }

    /// SM8-13: numbers the parser unwraps into `i64`.
    #[test]
    fn numbers_the_parser_cannot_hold_are_refused() {
        for good in [
            "999999999999999999",
            "-000000000000000000000001",
            "99999999999999999999.",
            "0.12345678901234567890123",
            "1.E+0308",
            "1.E - 9999",
            "#18446744073709551615",
            "A12345678901234567890123",
            ".T12345678901234567890123.",
            "'99999999999999999999'",
        ] {
            assert!(plain(&format!("A({good});")).is_some(), "{good}");
        }
        for bad in [
            "99999999999999999999",
            "-9223372036854775809",
            "1.E99999999999999999999",
            "1.5E - 99999999999999999999",
            "1.E /* x */ + /* y */ 99999999999999999999",
        ] {
            assert!(plain(&format!("A({bad});")).is_none(), "{bad}");
        }
    }

    #[test]
    fn no_line_of_the_text_stays_long() {
        let long = format!(
            "A({}'x');{}",
            "1.5,".repeat(50_000),
            "B('');".repeat(50_000)
        );
        let text = plain(&long).unwrap();
        let longest = text.lines().map(str::len).max();
        assert!(longest.is_some_and(|l| l < LINE + 10), "{longest:?}");
        assert_eq!(text.replace('\n', ""), long);
        assert!(plain(&"A".repeat(MAX_WORD + 1)).is_none());
    }

    fn entities(data: &str) -> Vec<EntityInstance> {
        let text = format!(
            "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');\
             FILE_NAME('a','',(''),(''),'','','');FILE_SCHEMA(('A'));ENDSEC;\
             DATA;{data}ENDSEC;END-ISO-10303-21;"
        );
        read(&text).unwrap_or_else(|| panic!("{data}")).entities
    }

    /// SM8-12: the kernel makes a knot per unit of the degree before it looks at the points.
    #[test]
    fn spline_degrees_and_weights_are_checked() {
        let sound = |data: &str| geometry_is_sound(&entities(data));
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

    /// SM8-11: definitions that never end, or multiply.
    #[test]
    fn definitions_that_do_not_end_are_refused() {
        let sound = |data: &str| geometry_is_sound(&entities(data));
        assert!(sound(
            "#1=SURFACE_CURVE('',#2,(#3,#3),.CURVE_3D.);#2=LINE('',#8,#9);#3=PCURVE('',#4,#5);#4=PLANE('',#7);#5=DEFINITIONAL_REPRESENTATION('',(#2),#6);"
        ));
        assert!(!sound("#1=SURFACE_CURVE('',#1,(#3),.CURVE_3D.);"));
        // Through a swept surface; and under an id that a later record names again.
        let cycle = "#1=SURFACE_OF_REVOLUTION('',#2,#9);#2=SURFACE_CURVE('',$,(#3),.PCURVE_S1.);#3=PCURVE('',#1,#5);";
        assert!(!sound(cycle));
        assert!(!sound(&format!("{cycle}#1=PLANE('',#9);")));
        let chain = |links: usize, each: &str| {
            let link = |i: usize| {
                let used = vec![format!("#{}", i + 1); each.len()].join(",");
                format!("#{i}=SURFACE_CURVE('',$,({used}),.PCURVE_S1.);")
            };
            (1..=links).map(link).collect::<String>()
        };
        assert!(sound(&chain(MAX_CHAIN, "1")));
        assert!(!sound(&chain(MAX_CHAIN + 1, "1")));
        assert!(!sound(&chain(100_000, "1")));
        assert!(sound(&chain(7, "11")));
        assert!(!sound(&chain(30, "11")));
    }
}
