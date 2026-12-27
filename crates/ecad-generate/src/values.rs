//! Values of parameters.

use std::collections::BTreeMap;

/// The value of one parameter.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum Value {
    /// Yes or no.
    Flag(bool),
    /// A number, also for whole numbers.
    Number(f64),
    /// A text, or the id of a choice.
    Text(String),
    /// Rows with values of their own.
    List(Vec<Values>),
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Flag(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<u32> for Value {
    fn from(value: u32) -> Self {
        Self::Number(f64::from(value))
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<Vec<Values>> for Value {
    fn from(value: Vec<Values>) -> Self {
        Self::List(value)
    }
}

/// Values by the id of their parameter.
///
/// The `read_` functions change `into` when there is a value of that kind, so that a generator starts from its defaults.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct Values(BTreeMap<String, Value>);

impl Values {
    /// Sets one value.
    pub fn set(&mut self, id: impl Into<String>, value: impl Into<Value>) {
        self.0.insert(id.into(), value.into());
    }

    /// The same values with one more, to write several in a row.
    #[must_use]
    pub fn with(mut self, id: impl Into<String>, value: impl Into<Value>) -> Self {
        self.set(id, value);
        self
    }

    /// Takes a value away, which gives the parameter its default.
    pub fn remove(&mut self, id: &str) -> Option<Value> {
        self.0.remove(id)
    }

    /// The value of a parameter.
    pub fn get(&self, id: &str) -> Option<&Value> {
        self.0.get(id)
    }

    /// All values, by id.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(id, value)| (id.as_str(), value))
    }

    /// Reads a number.
    pub fn read_number(&self, id: &str, into: &mut f64) {
        if let Some(Value::Number(value)) = self.get(id) {
            *into = *value;
        }
    }

    /// Reads a whole number. One that is negative or too large becomes the nearest there is.
    pub fn read_count(&self, id: &str, into: &mut u32) {
        if let Some(Value::Number(value)) = self.get(id) {
            *into = value.round() as u32;
        }
    }

    /// Reads a yes or no.
    pub fn read_flag(&self, id: &str, into: &mut bool) {
        if let Some(Value::Flag(value)) = self.get(id) {
            *into = *value;
        }
    }

    /// Reads a text.
    pub fn read_text(&self, id: &str, into: &mut String) {
        if let Some(Value::Text(value)) = self.get(id) {
            into.clone_from(value);
        }
    }

    /// The text or the id of the choice.
    pub fn text(&self, id: &str) -> Option<&str> {
        match self.get(id) {
            Some(Value::Text(value)) => Some(value),
            _ => None,
        }
    }

    /// The rows of a list, none when there is no list.
    pub fn rows(&self, id: &str) -> &[Self] {
        match self.get(id) {
            Some(Value::List(rows)) => rows,
            _ => &[],
        }
    }
}

impl FromIterator<(String, Value)> for Values {
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(values: I) -> Self {
        Self(values.into_iter().collect())
    }
}
