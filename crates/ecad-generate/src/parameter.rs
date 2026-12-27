//! The description of parameters, and values checked against it.

use ecad_model::Diagnostic;

use crate::values::{Value, Values};

/// One thing to choose about a part.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct Parameter {
    /// The name in files and tool calls, in lower case with underscores. It does not change.
    pub id: &'static str,
    /// The name people read.
    pub label: &'static str,
    /// What it does and what to look out for, empty when the label says it all.
    pub help: &'static str,
    /// The heading it stands under, empty for none.
    pub group: &'static str,
    /// What values it takes.
    pub kind: Kind,
    /// The value it has when nobody chose one.
    pub default: Value,
    /// Few users change it, so a form can keep it out of the way.
    pub advanced: bool,
    /// It matters only then, and a form can hide it otherwise.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub when: Option<When>,
}

/// The values a parameter takes.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "type"))]
#[non_exhaustive]
pub enum Kind {
    /// A number.
    Number {
        /// Its unit, empty without one.
        unit: &'static str,
        /// The least value.
        min: Option<f64>,
        /// The largest value.
        max: Option<f64>,
    },
    /// A whole number.
    Count {
        /// The least value.
        min: u32,
        /// The largest value.
        max: u32,
    },
    /// Yes or no.
    Flag,
    /// One of a list.
    Choice {
        /// What there is to choose from.
        options: Vec<Choice>,
    },
    /// A text.
    Text,
    /// Rows that each have a value for all `columns`.
    List {
        /// What one row is, such as `layer`.
        row: &'static str,
        /// The parameters of a row. Their conditions look at the same row.
        columns: Vec<Parameter>,
        /// The least number of rows.
        min: usize,
        /// The largest number of rows.
        max: usize,
    },
}

/// One option of [`Kind::Choice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Choice {
    /// The value.
    pub id: &'static str,
    /// The name people read.
    pub label: &'static str,
}

/// The value another parameter has to have.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct When {
    /// The other parameter.
    pub id: &'static str,
    /// Its value.
    pub is: Value,
}

impl Parameter {
    fn new(id: &'static str, label: &'static str, kind: Kind, default: Value) -> Self {
        Self {
            id,
            label,
            help: "",
            group: "",
            kind,
            default,
            advanced: false,
            when: None,
        }
    }

    /// A number of any size.
    pub fn number(id: &'static str, label: &'static str, default: f64, unit: &'static str) -> Self {
        let kind = Kind::Number {
            unit,
            min: None,
            max: None,
        };
        Self::new(id, label, kind, default.into())
    }

    /// A whole number from `min` to `max`.
    pub fn count(
        id: &'static str,
        label: &'static str,
        default: u32,
        [min, max]: [u32; 2],
    ) -> Self {
        Self::new(id, label, Kind::Count { min, max }, default.into())
    }

    /// A yes or no.
    pub fn flag(id: &'static str, label: &'static str, default: bool) -> Self {
        Self::new(id, label, Kind::Flag, default.into())
    }

    /// One of `options`, which are ids with labels.
    pub fn choice(
        id: &'static str,
        label: &'static str,
        default: &str,
        options: &[(&'static str, &'static str)],
    ) -> Self {
        let options = options.iter().map(|&(id, label)| Choice { id, label });
        let kind = Kind::Choice {
            options: options.collect(),
        };
        Self::new(id, label, kind, default.into())
    }

    /// A text.
    pub fn text(id: &'static str, label: &'static str, default: &str) -> Self {
        Self::new(id, label, Kind::Text, default.into())
    }

    /// From `min` to `max` rows. `row` says what one is.
    pub fn list(
        id: &'static str,
        label: &'static str,
        row: &'static str,
        columns: Vec<Self>,
        [min, max]: [usize; 2],
        default: Vec<Values>,
    ) -> Self {
        let kind = Kind::List {
            row,
            columns,
            min,
            max,
        };
        Self::new(id, label, kind, default.into())
    }

    /// Limits a number. Other kinds stay as they are.
    #[must_use]
    pub fn range(mut self, least: f64, most: f64) -> Self {
        if let Kind::Number { min, max, .. } = &mut self.kind {
            (*min, *max) = (Some(least), Some(most));
        }
        self
    }

    /// Adds what it does.
    #[must_use]
    pub fn help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }

    /// Puts it under a heading.
    #[must_use]
    pub fn group(mut self, group: &'static str) -> Self {
        self.group = group;
        self
    }

    /// Marks it as one that few users change.
    #[must_use]
    pub fn advanced(mut self) -> Self {
        self.advanced = true;
        self
    }

    /// It matters only when the parameter `id` has the value `is`.
    #[must_use]
    pub fn when(mut self, id: &'static str, is: impl Into<Value>) -> Self {
        self.when = Some(When { id, is: is.into() });
        self
    }

    /// Whether it matters with `values`, where a parameter without one has the default of `parameters`.
    pub fn matters(&self, parameters: &[Self], values: &Values) -> bool {
        self.when.as_ref().is_none_or(|when| {
            let default = || parameters.iter().find(|p| p.id == when.id);
            let other = values.get(when.id);
            other.or_else(|| Some(&default()?.default)) == Some(&when.is)
        })
    }
}

/// The labels of the parameters at `paths`, such as [`Diagnostic::items`] has them: `Layers` for `layers[2].turns`.
/// Each is there once. A path that is none of a parameter is left out.
pub fn labels<'a>(
    parameters: &[Parameter],
    paths: impl IntoIterator<Item = &'a str>,
) -> Vec<&'static str> {
    let mut labels = Vec::new();
    for path in paths {
        let id = path.split(['[', '.']).next().unwrap_or(path);
        let found = parameters.iter().find(|p| p.id == id).map(|p| p.label);
        labels.extend(found.filter(|label| !labels.contains(label)));
    }
    labels
}

fn problem(code: &str, path: &str, message: String) -> Diagnostic {
    Diagnostic::error(format!("generate.{code}"), message).about(path)
}

/// The values of `parameters`; `at` is the path of the row they are in.
pub(crate) fn resolve(
    parameters: &[Parameter],
    given: &Values,
    at: &str,
    problems: &mut Vec<Diagnostic>,
) -> Values {
    for (id, _) in given.iter() {
        if !parameters.iter().any(|p| p.id == id) {
            let known: Vec<_> = parameters.iter().map(|p| p.id).collect();
            let message = format!(
                "There is no parameter {at}{id}. There are {}.",
                known.join(", ")
            );
            problems.push(problem("unknown-parameter", &format!("{at}{id}"), message));
        }
    }
    let pairs = parameters.iter().map(|p| {
        let path = format!("{at}{}", p.id);
        let value = given.get(p.id).unwrap_or(&p.default);
        (p.id.to_owned(), checked(p, value, &path, problems))
    });
    pairs.collect()
}

/// The value, in a list with the defaults of all columns. Reports one that does not fit.
fn checked(
    parameter: &Parameter,
    value: &Value,
    path: &str,
    problems: &mut Vec<Diagnostic>,
) -> Value {
    let label = parameter.label;
    let wanted = match (&parameter.kind, value) {
        (Kind::Number { unit, min, max }, Value::Number(n)) => {
            let low = min.is_some_and(|min| *n < min);
            let high = max.is_some_and(|max| *n > max);
            if low || high || !n.is_finite() {
                let range = match (min, max) {
                    (Some(min), Some(max)) => format!("from {min} to {max}"),
                    (Some(min), None) => format!("at least {min}"),
                    (None, Some(max)) => format!("at most {max}"),
                    (None, None) => "a finite number".to_owned(),
                };
                let message = format!("{label} is {n} {unit}. It has to be {range}.");
                problems.push(problem("out-of-range", path, message.replace(" .", ".")));
            }
            return value.clone();
        }
        (Kind::Count { min, max }, Value::Number(n)) => {
            let fits = (f64::from(*min)..=f64::from(*max)).contains(n);
            if !fits || n.fract() != 0.0 {
                let message =
                    format!("{label} is {n}. It has to be a whole number from {min} to {max}.");
                problems.push(problem("out-of-range", path, message));
            }
            return value.clone();
        }
        (Kind::Flag, Value::Flag(_)) | (Kind::Text, Value::Text(_)) => return value.clone(),
        (Kind::Choice { options }, Value::Text(id)) => {
            if !options.iter().any(|o| o.id == id) {
                let known: Vec<_> = options.iter().map(|o| o.id).collect();
                let message = format!("{label} is {id}. It has to be one of {}.", known.join(", "));
                problems.push(problem("unknown-choice", path, message));
            }
            return value.clone();
        }
        (
            Kind::List {
                columns,
                min,
                max,
                row,
            },
            Value::List(rows),
        ) => {
            if !(*min..=*max).contains(&rows.len()) {
                let message = format!(
                    "{label} has {} rows. It has to have {min} to {max}, one for each {row}.",
                    rows.len()
                );
                problems.push(problem("list-length", path, message));
            }
            let rows = rows.iter().enumerate();
            let rows = rows.map(|(i, r)| resolve(columns, r, &format!("{path}[{i}]."), problems));
            return Value::List(rows.collect());
        }
        (Kind::Number { .. } | Kind::Count { .. }, _) => "a number",
        (Kind::Flag, _) => "true or false",
        (Kind::Choice { .. } | Kind::Text, _) => "a text",
        (Kind::List { .. }, _) => "a list",
    };
    problems.push(problem(
        "wrong-type",
        path,
        format!("{label} has to be {wanted}."),
    ));
    parameter.default.clone()
}
