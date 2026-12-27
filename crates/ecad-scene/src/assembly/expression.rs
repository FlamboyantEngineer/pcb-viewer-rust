//! Lengths and angles that a person types as a sum, a product or with units, such as `2in + 3mm`.
//!
//! ```
//! use ecad_scene::assembly::LengthUnit;
//! use ecad_scene::assembly::expression::{ExpressionErrorKind, angle, length};
//!
//! // Millimetres; what has no unit is in the one given.
//! assert_eq!(length("1in + 3", LengthUnit::Mm).ok(), Some(28.4));
//! assert_eq!(angle("90 / 4").ok(), Some(22.5));
//! let error = length("2 miles", LengthUnit::Mm).unwrap_err();
//! assert_eq!((error.at, error.kind), (2, ExpressionErrorKind::Unexpected("miles".into())));
//! ```

use std::fmt;

use super::LengthUnit;

/// How deep brackets and signs can go.
const DEEPEST: usize = 32;

/// Why a text is no length or angle. [`Display`](fmt::Display) says it for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExpressionError {
    /// Where in the text, in bytes.
    pub at: usize,
    /// What is wrong there.
    pub kind: ExpressionErrorKind,
    example: &'static str,
}

/// What is wrong with a typed length or angle.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExpressionErrorKind {
    /// This is no number, sign or unit, or not in this place. Holds its first characters.
    Unexpected(String),
    /// The text ends where a number has to follow.
    Unfinished,
    /// A bracket is not closed.
    Unclosed,
    /// There are too many brackets or signs inside each other.
    TooDeep,
    /// Something is divided by zero.
    DividedByZero,
    /// A number without a unit is divided by one with a unit.
    DividedByUnit,
    /// Both sides of a product have a unit.
    UnitTwice,
    /// The result is too large.
    NotFinite,
}

impl fmt::Display for ExpressionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let example = self.example;
        match &self.kind {
            ExpressionErrorKind::Unexpected(word) => {
                write!(f, "\"{word}\" is not understood. Example: {example}")
            }
            ExpressionErrorKind::Unfinished => {
                write!(f, "Something is missing at the end. Example: {example}")
            }
            ExpressionErrorKind::Unclosed => f.write_str("A bracket is not closed"),
            ExpressionErrorKind::TooDeep => f.write_str("This has too many brackets or signs"),
            ExpressionErrorKind::DividedByZero => f.write_str("This divides by zero"),
            ExpressionErrorKind::DividedByUnit => {
                f.write_str("A number cannot be divided by one with a unit")
            }
            ExpressionErrorKind::UnitTwice => {
                f.write_str("Only one side of a product can have a unit")
            }
            ExpressionErrorKind::NotFinite => f.write_str("This is no number"),
        }
    }
}

impl std::error::Error for ExpressionError {}

/// A number, or an amount in millimetres or degrees.
#[derive(Clone, Copy)]
enum Value {
    Plain(f64),
    Amount(f64),
    /// So many of a unit, as it was typed, and how much one of them is.
    Typed(f64, f64),
}

impl Value {
    /// The same without how it was typed.
    fn settled(self) -> Self {
        match self {
            Self::Typed(number, one) => Self::Amount(number * one),
            Self::Plain(_) | Self::Amount(_) => self,
        }
    }
}

/// What is typed: how the units are called, and how much one of each is.
struct Kind {
    units: &'static [(&'static str, f64)],
    /// How much a number without a unit stands for.
    own: f64,
    example: &'static str,
}

const LENGTHS: &[(&str, f64)] = &[
    ("mm", 1.0),
    ("cm", 10.0),
    ("m", 1000.0),
    ("um", 0.001),
    ("µm", 0.001),
    ("μm", 0.001),
    ("in", 25.4),
    ("inch", 25.4),
    ("inches", 25.4),
    ("\"", 25.4),
    ("”", 25.4),
    ("″", 25.4),
    ("mil", 0.0254),
    ("mils", 0.0254),
    ("thou", 0.0254),
    ("ft", 304.8),
];

const ANGLES: &[(&str, f64)] = &[
    ("°", 1.0),
    ("deg", 1.0),
    ("rad", 180.0 / std::f64::consts::PI),
];

/// The length that `text` spells, in millimetres. A number without a unit is in `unit`.
///
/// # Errors
/// [`ExpressionError`] when it is none.
pub fn length(text: &str, unit: LengthUnit) -> Result<f64, ExpressionError> {
    let kind = Kind {
        units: LENGTHS,
        own: unit.to_mm(1.0),
        example: "2in + 3mm",
    };
    kind.read(text)
}

/// The angle that `text` spells, in degrees.
///
/// # Errors
/// [`ExpressionError`] when it is none.
pub fn angle(text: &str) -> Result<f64, ExpressionError> {
    let kind = Kind {
        units: ANGLES,
        own: 1.0,
        example: "90 / 4",
    };
    kind.read(text)
}

impl Kind {
    fn read(&self, text: &str) -> Result<f64, ExpressionError> {
        let mut rest = Rest {
            text: text.trim_start(),
            length: text.len(),
            kind: self,
            depth: 0,
        };
        let value = rest.sum()?;
        if !rest.text.is_empty() {
            return Err(rest.unexpected());
        }
        let amount = self.amount(value);
        if amount.is_finite() {
            Ok(amount)
        } else {
            Err(rest.error(0, ExpressionErrorKind::NotFinite))
        }
    }

    fn amount(&self, value: Value) -> f64 {
        match value {
            Value::Plain(number) => number * self.own,
            Value::Amount(amount) => amount,
            Value::Typed(number, one) => number * one,
        }
    }
}

/// What is still to be read.
struct Rest<'a> {
    text: &'a str,
    /// How long the whole text is.
    length: usize,
    kind: &'a Kind,
    depth: usize,
}

impl Rest<'_> {
    fn skip(&mut self, bytes: usize) {
        self.text = self.text.get(bytes..).unwrap_or_default().trim_start();
    }

    /// Takes the next sign when it is one of `signs`.
    fn take(&mut self, signs: &[char]) -> Option<char> {
        let next = self.text.chars().next().filter(|c| signs.contains(c))?;
        self.skip(next.len_utf8());
        Some(next)
    }

    fn at(&self) -> usize {
        self.length - self.text.len()
    }

    fn error(&self, at: usize, kind: ExpressionErrorKind) -> ExpressionError {
        ExpressionError {
            at,
            kind,
            example: self.kind.example,
        }
    }

    fn unexpected(&self) -> ExpressionError {
        let word: String = (self.text.chars())
            .take_while(|c| !c.is_whitespace())
            .take(12)
            .collect();
        let kind = if word.is_empty() {
            ExpressionErrorKind::Unfinished
        } else {
            ExpressionErrorKind::Unexpected(word)
        };
        self.error(self.at(), kind)
    }

    fn sum(&mut self) -> Result<Value, ExpressionError> {
        let mut sum = self.product()?;
        while let Some(sign) = self.take(&['+', '-', '−', '–']) {
            let next = self.product()?;
            let by = if sign == '+' { 1.0 } else { -1.0 };
            sum = match (sum, next) {
                (Value::Plain(a), Value::Plain(b)) => Value::Plain(b.mul_add(by, a)),
                (a, b) => Value::Amount(by.mul_add(self.kind.amount(b), self.kind.amount(a))),
            };
        }
        Ok(sum)
    }

    fn product(&mut self) -> Result<Value, ExpressionError> {
        let mut product = self.signed()?;
        while let Some(sign) = self.take(&['*', '×', '·', '/', '÷']) {
            let at = self.at();
            let next = self.signed()?;
            product =
                if matches!(sign, '/' | '÷') {
                    // 3/4in are three quarters of an inch.
                    if let (Value::Plain(a), Value::Typed(b, one)) = (product, next)
                        && b != 0.0
                    {
                        product = Value::Amount(a / b * one);
                        continue;
                    }
                    match (product.settled(), next.settled()) {
                        (_, Value::Plain(0.0) | Value::Amount(0.0)) => {
                            return Err(self.error(at, ExpressionErrorKind::DividedByZero));
                        }
                        (Value::Plain(a), Value::Plain(b))
                        | (Value::Amount(a), Value::Amount(b)) => Value::Plain(a / b),
                        (Value::Amount(a), Value::Plain(b)) => Value::Amount(a / b),
                        (Value::Plain(_), Value::Amount(_))
                        | (Value::Typed(..), _)
                        | (_, Value::Typed(..)) => {
                            return Err(self.error(at, ExpressionErrorKind::DividedByUnit));
                        }
                    }
                } else {
                    match (product.settled(), next.settled()) {
                        (Value::Plain(a), Value::Plain(b)) => Value::Plain(a * b),
                        (Value::Amount(a), Value::Plain(b))
                        | (Value::Plain(a), Value::Amount(b)) => Value::Amount(a * b),
                        (Value::Amount(_), Value::Amount(_))
                        | (Value::Typed(..), _)
                        | (_, Value::Typed(..)) => {
                            return Err(self.error(at, ExpressionErrorKind::UnitTwice));
                        }
                    }
                };
        }
        Ok(product)
    }

    fn signed(&mut self) -> Result<Value, ExpressionError> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(self.error(self.at(), ExpressionErrorKind::TooDeep));
        }
        let value = if let Some(sign) = self.take(&['+', '-', '−', '–']) {
            match self.signed()? {
                value if sign == '+' => value,
                Value::Plain(a) => Value::Plain(-a),
                Value::Amount(a) => Value::Amount(-a),
                Value::Typed(number, one) => Value::Typed(-number, one),
            }
        } else if self.text.starts_with('(') {
            let at = self.at();
            self.skip(1);
            let value = self.sum()?;
            if self.take(&[')']).is_none() {
                return Err(self.error(at, ExpressionErrorKind::Unclosed));
            }
            self.with_unit(value)?
        } else {
            let value = self.number()?;
            self.with_unit(value)?
        };
        self.depth -= 1;
        Ok(value)
    }

    fn number(&mut self) -> Result<Value, ExpressionError> {
        let end = (self.text)
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(self.text.len());
        let digits = self.text.get(..end).unwrap_or_default();
        let number = digits.parse().map_err(|_| self.unexpected())?;
        self.skip(end);
        Ok(Value::Plain(number))
    }

    /// `value` with the unit that follows it, if one does.
    fn with_unit(&mut self, value: Value) -> Result<Value, ExpressionError> {
        let is_mark = |c: char| matches!(c, '"' | '”' | '″' | '°');
        let end = match self.text.chars().next() {
            Some(c) if is_mark(c) => c.len_utf8(),
            Some(_) | None => (self.text)
                .find(|c: char| !c.is_alphabetic())
                .unwrap_or(self.text.len()),
        };
        let word = self.text.get(..end).unwrap_or_default();
        if word.is_empty() {
            return Ok(value);
        }
        let known = (self.kind.units.iter()).find(|(name, _)| *name == word.to_lowercase());
        match (known, value) {
            (Some((_, one)), Value::Plain(number)) => {
                self.skip(end);
                Ok(Value::Typed(number, *one))
            }
            (None, _) | (Some(_), Value::Amount(_) | Value::Typed(..)) => Err(self.unexpected()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mm(text: &str) -> f64 {
        length(text, LengthUnit::Mm).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn near(found: f64, expected: f64) {
        assert!((found - expected).abs() < 1e-9, "{found} {expected}");
    }

    #[test]
    fn an_error_says_where_it_is() {
        // PV-ASM-2.7
        let error = |text: &str| {
            let error = length(text, LengthUnit::Mm).unwrap_err();
            (error.at, error.kind)
        };
        let unexpected = |word: &str| ExpressionErrorKind::Unexpected(word.into());
        assert_eq!(error("  2in + é3"), (8, unexpected("é3")));
        assert_eq!(error("2in +"), (5, ExpressionErrorKind::Unfinished));
        assert_eq!(error("1 + (2in "), (4, ExpressionErrorKind::Unclosed));
        assert_eq!(error("4 / 0"), (4, ExpressionErrorKind::DividedByZero));
        assert_eq!(error("1in * 2in"), (6, ExpressionErrorKind::UnitTwice));
    }

    #[test]
    fn units_can_be_mixed() {
        // PV-ASM-2.7
        near(mm("1in"), 25.4);
        near(mm("2in+3mm"), 53.8);
        near(mm(" 2 IN - 100 mil "), 48.26);
        near(mm("1\" + 0.5 cm"), 30.4);
        near(mm("-(1in + 1mm) / 2"), -13.2);
        near(mm("(1 + 1)in"), 50.8);
        near(mm("3 * 2.5mm + 250um"), 7.75);
        near(mm("1ft / 12"), 25.4);
        near(mm("10 - 2 - 3"), 5.0);
        near(mm("2 + 3 × 4"), 14.0);
        near(mm("6in / 2in"), 3.0);
        near(mm("3/4in"), 19.05);
        near(mm("1 + 1/2in"), 13.7);
    }

    #[test]
    fn a_number_without_a_unit_is_in_that_of_the_scene() {
        near(length("2in+3", LengthUnit::Mm).unwrap(), 53.8);
        near(length("1mm+1", LengthUnit::Inch).unwrap(), 26.4);
        near(length("50*2", LengthUnit::Mil).unwrap(), 2.54);
    }

    #[test]
    fn angles_are_in_degrees() {
        near(angle("90/4").unwrap(), 22.5);
        near(angle("45° + 15deg").unwrap(), 60.0);
        near(angle("3.141592653589793 rad").unwrap(), 180.0);
        assert!(angle("1in").is_err());
    }

    #[test]
    fn what_cannot_be_read_is_said() {
        let why = |text: &str| length(text, LengthUnit::Mm).unwrap_err().to_string();
        assert!(
            why("2in+").contains("missing at the end"),
            "{}",
            why("2in+")
        );
        assert!(why("2 miles").contains("\"miles\""), "{}", why("2 miles"));
        assert!(why("1in 2").contains("\"2\""));
        assert!(why("1in mm").contains("\"mm\""));
        assert!(why("(1in").contains("bracket"));
        assert!(why("1/0").contains("zero"));
        assert!(why("1in*1in").contains("unit"));
        assert!(why("1/(1in+1mm)").contains("unit"));
        assert!(why("1.2.3").contains("not understood"));
        assert!(why("").contains("missing"));
        assert!(why(&"(".repeat(100_000)).contains("too many"));
        assert!(why(&"9".repeat(400)).contains("no number"));
    }
}
