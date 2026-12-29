//! One colour scale for overlays, surfaces, sections and legends.
//!
//! A renderer draws the same colours on the GPU from [`ColorScale::coefficients`] and
//! [`Palette::table`].

use crate::{FieldError, Palette, Reading, Validity};

/// Bounds and values up to here keep every coefficient an ordinary `f32`. A GPU may turn a smaller
/// gain than that of this range into 0.
const LIMIT: f32 = 4e37;
/// Turns to each side within which the fraction of a turn is known to 1/256.
const TURNS: f32 = 65_536.0;
/// More lines than this in one scale could not be told apart.
const MAX_ISOLINES: f64 = 1000.0;

/// How a value becomes a position.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Mapping {
    /// In proportion.
    Linear,
    /// In proportion to the logarithm. A value that is not positive has no position.
    Log,
    /// In proportion, with 0 in the middle.
    Symmetric,
    /// A phase, which repeats.
    Cyclic {
        /// The value of a full turn, such as 360 for degrees.
        period: f32,
    },
}

impl Mapping {
    /// The colours of a scale that names none.
    #[must_use]
    pub fn palette(self) -> Palette {
        match self {
            Self::Linear | Self::Log => Palette::Viridis,
            Self::Symmetric => Palette::Diverging,
            Self::Cyclic { .. } => Palette::Cyclic,
        }
    }
}

/// Where a value lies on a scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Position {
    /// Inside the bounds, from 0 to 1.
    At(f32),
    /// Below the lower bound.
    Below,
    /// Above the upper bound.
    Above,
    /// 0 or negative, on a logarithmic scale.
    NotPositive,
    /// Not a number.
    NotFinite,
}

/// How a reading is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// A value inside the bounds, in sRGB.
    Color([u8; 3]),
    /// A value below the bounds, with the colour of the lower end. Drawn with a pattern, so that it
    /// is told from a value at the bound.
    Below([u8; 3]),
    /// A value above the bounds, with the colour of the upper end. Drawn as [`Self::Below`].
    Above([u8; 3]),
    /// A value that a logarithm does not have.
    NotPositive,
    /// Excluded by the host.
    Masked,
    /// The value given is not a number.
    NotFinite,
    /// Nothing was computed there.
    Missing,
}

/// What a shader needs to place a value. In GLSL:
///
/// ```glsl
/// if (log_scale && v <= 0.0) { /* not positive */ }
/// else if (v < low) { /* below */ }
/// else if (v > high) { /* above */ }
/// else {
///     float f = log_scale ? log(v) : v;
///     float x = (f - offset) * gain;
///     float t = wrap ? x - floor(x) : clamp(x, 0.0, 1.0);
///     // With isoline_gain > 0, a line lies where this is a whole number:
///     float level = f * isoline_gain;
/// }
/// ```
///
/// Values without a number or that do not count are sorted out before, by their validity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coefficients {
    /// Whether the natural logarithm of the value is taken first.
    pub log: bool,
    /// Whether the position repeats.
    pub wrap: bool,
    /// Subtracted from the value or its logarithm.
    pub offset: f32,
    /// Multiplies the difference.
    pub gain: f32,
    /// Values below are out of range.
    pub low: f32,
    /// Values above are out of range.
    pub high: f32,
    /// Multiplies the value or its logarithm to count isolines. 0 without isolines.
    pub isoline_gain: f32,
}

/// A mark on a legend.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Tick {
    /// The value, inside the bounds.
    pub value: f32,
    /// Where it lies, from 0 to 1.
    pub position: f32,
    /// The value as text, without the unit.
    pub label: String,
}

/// Bounds, mapping and colours for the values of one quantity. The bounds do not follow the data,
/// so fields that share a scale can be compared.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "crate::json::RawScale"))]
pub struct ColorScale {
    lo: f32,
    hi: f32,
    mapping: Mapping,
    palette: Palette,
    unit: String,
    opacity: f32,
    isolines: Option<f32>,
    coefficients: Coefficients,
}

impl ColorScale {
    /// A scale in proportion to the value, with [`Palette::Viridis`].
    ///
    /// # Errors
    /// [`FieldError::Range`] unless `lo < hi` and both are finite and within ±4e37.
    pub fn linear(lo: f32, hi: f32) -> Result<Self, FieldError> {
        Self::build(Mapping::Linear, lo, hi)
    }

    /// A scale in proportion to the logarithm of the value, with [`Palette::Viridis`].
    ///
    /// # Errors
    /// [`FieldError::Range`] unless `0 < lo < hi` and both are finite and within 1.2e-38 to 4e37.
    pub fn log(lo: f32, hi: f32) -> Result<Self, FieldError> {
        Self::build(Mapping::Log, lo, hi)
    }

    /// A scale from `-limit` to `limit`, with [`Palette::Diverging`].
    ///
    /// # Errors
    /// [`FieldError::Range`] unless the limit is positive and within 4e37.
    pub fn symmetric(limit: f32) -> Result<Self, FieldError> {
        Self::build(Mapping::Symmetric, -limit, limit)
    }

    /// A scale that repeats, with [`Palette::Cyclic`]. `start` is the value at position 0. Values
    /// more than 65536 periods away from it are out of range: a phase is no longer known there.
    ///
    /// # Errors
    /// [`FieldError::Range`] unless both are finite and within ±4e37, the period is positive and
    /// `start` is within 65536 periods of 0.
    pub fn cyclic(start: f32, period: f32) -> Result<Self, FieldError> {
        if start.abs() > TURNS * period {
            return Err(FieldError::Range);
        }
        Self::build(Mapping::Cyclic { period }, start, start + period)
    }

    /// A scale with the bounds of [`Stats::range`]. `None` when the data has no value to show.
    ///
    /// # Errors
    /// [`FieldError::Range`] when the period of a cyclic mapping is not usable.
    pub fn automatic(mapping: Mapping, stats: &Stats) -> Result<Option<Self>, FieldError> {
        if let Mapping::Cyclic { period } = mapping {
            let scale = Self::cyclic(0.0, period)?;
            return Ok((stats.valid > 0).then_some(scale));
        }
        stats
            .range(mapping)
            .map(|(lo, hi)| Self::build(mapping, lo, hi))
            .transpose()
    }

    fn build(mapping: Mapping, lo: f32, hi: f32) -> Result<Self, FieldError> {
        let log = mapping == Mapping::Log;
        let within = lo.abs() <= LIMIT && hi.abs() <= LIMIT && lo < hi;
        if !within || (log && lo < f32::MIN_POSITIVE) {
            return Err(FieldError::Range);
        }
        let f = |v: f32| if log { v.ln() } else { v };
        let offset = f(lo);
        let (wrap, span) = match mapping {
            Mapping::Cyclic { period } => (true, period),
            Mapping::Linear | Mapping::Log | Mapping::Symmetric => (false, f(hi) - offset),
        };
        if !(f32::MIN_POSITIVE..=2.0 * LIMIT).contains(&span) {
            return Err(FieldError::Range);
        }
        let mut gain = 1.0 / span;
        // Rounding must not leave the upper bound short of 1.
        if span * gain < 1.0 {
            gain = gain.next_up();
        }
        let (low, high) = if wrap {
            let reach = (TURNS * span).min(LIMIT);
            (lo - reach, lo + reach)
        } else {
            (lo, hi)
        };
        Ok(Self {
            lo,
            hi,
            mapping,
            palette: mapping.palette(),
            unit: String::new(),
            opacity: 1.0,
            isolines: None,
            coefficients: Coefficients {
                log,
                wrap,
                offset,
                gain,
                low,
                high,
                isoline_gain: 0.0,
            },
        })
    }

    /// With other colours. A cyclic mapping shows a jump at each turn with any palette but
    /// [`Palette::Cyclic`].
    #[must_use]
    pub fn with_palette(mut self, palette: Palette) -> Self {
        self.palette = palette;
        self
    }

    /// With the unit of the values, as text for the legend. Nothing is converted.
    #[must_use]
    pub fn with_unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }

    /// With an opacity from 0 to 1.
    ///
    /// # Errors
    /// [`FieldError::Range`] outside of that.
    pub fn with_opacity(mut self, opacity: f32) -> Result<Self, FieldError> {
        if !(0.0..=1.0).contains(&opacity) {
            return Err(FieldError::Range);
        }
        self.opacity = opacity;
        Ok(self)
    }

    /// With lines of equal value, or without. The number is the interval between two lines, in the
    /// unit of the values and counted from 0. On a logarithmic scale it is the number of lines per
    /// decade, counted from the value 1.
    ///
    /// # Errors
    /// [`FieldError::Range`] when it is not positive or gives more than 1000 lines on the scale.
    pub fn with_isolines(mut self, isolines: Option<f32>) -> Result<Self, FieldError> {
        let gain = match isolines {
            None => 0.0,
            Some(n) if self.coefficients.log => n / std::f32::consts::LN_10,
            Some(interval) => 1.0 / interval,
        };
        let lines = f64::from(gain) / f64::from(self.coefficients.gain);
        if isolines.is_some() && !(gain >= f32::MIN_POSITIVE && lines <= MAX_ISOLINES) {
            return Err(FieldError::Range);
        }
        self.isolines = isolines;
        self.coefficients.isoline_gain = gain;
        Ok(self)
    }

    /// The bounds. On a cyclic scale one turn from its start.
    #[must_use]
    pub fn range(&self) -> (f32, f32) {
        (self.lo, self.hi)
    }

    /// How a value becomes a position.
    #[must_use]
    pub fn mapping(&self) -> Mapping {
        self.mapping
    }

    /// The colours.
    #[must_use]
    pub fn palette(&self) -> Palette {
        self.palette
    }

    /// The unit of the values.
    #[must_use]
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// The opacity, from 0 to 1.
    #[must_use]
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// What [`Self::with_isolines`] set.
    #[must_use]
    pub fn isolines(&self) -> Option<f32> {
        self.isolines
    }

    /// The values with a line of [`Self::isolines`], rising, within the bounds. None when there
    /// are more than `most`.
    #[must_use]
    pub fn isoline_levels(&self, most: usize) -> Vec<f32> {
        let gain = f64::from(self.coefficients.isoline_gain);
        if gain <= 0.0 {
            return Vec::new();
        }
        let log = self.coefficients.log;
        let count = |v: f32| {
            let v = f64::from(v);
            (if log { v.ln() } else { v }) * gain
        };
        let [low, high] = [self.lo, self.hi].map(count);
        // A bound that is a level is not to miss it by rounding, neither its own nor that of the gain.
        let slack = |n: f64| 1e-6 + n.abs() * 2.0 * f64::from(f32::EPSILON);
        let (first, last) = (
            (low - slack(low)).ceil() as i64,
            (high + slack(high)).floor() as i64,
        );
        if last < first || (last - first) as u64 >= most as u64 {
            return Vec::new();
        }
        let value = |n: i64| {
            let v = n as f64 / gain;
            ((if log { v.exp() } else { v }) as f32).clamp(self.lo, self.hi)
        };
        (first..=last).map(value).collect()
    }

    /// The numbers that place a value, for a shader.
    #[must_use]
    pub fn coefficients(&self) -> Coefficients {
        self.coefficients
    }

    /// A value that is past a bound by no more than a millionth is at the bound: interpolation and
    /// arithmetic in single precision leave that much. `settled` of `colors.glsl` in `ecad-egui` is
    /// the same.
    fn settled(&self, value: f32) -> f32 {
        let c = &self.coefficients;
        let (low, high) = (c.low.abs(), c.high.abs());
        // Far below the upper bound of a logarithmic scale a value still counts.
        let [low, high] = if c.log {
            [low, high]
        } else {
            [low.max(high); 2]
        }
        .map(|v| 1e-6 * v);
        if value < c.low && value >= c.low - low {
            c.low
        } else if value > c.high && value <= c.high + high {
            c.high
        } else {
            value
        }
    }

    /// Where a value lies, by the formula of [`Coefficients`]. The bounds lie at exactly 0 and 1, and
    /// so does what is past them by no more than a millionth. On a cyclic scale both lie at 0.
    #[must_use]
    pub fn position(&self, value: f32) -> Position {
        let c = &self.coefficients;
        if !value.is_finite() {
            return Position::NotFinite;
        }
        if c.log && value <= 0.0 {
            return Position::NotPositive;
        }
        let value = self.settled(value);
        if value < c.low {
            return Position::Below;
        }
        if value > c.high {
            return Position::Above;
        }
        let f = if c.log { value.ln() } else { value };
        let x = (f - c.offset) * c.gain;
        Position::At(if c.wrap {
            x - x.floor()
        } else {
            x.clamp(0.0, 1.0)
        })
    }

    /// How a reading is drawn. [`Self::opacity`] is not applied.
    #[must_use]
    pub fn paint(&self, reading: Reading) -> Ink {
        let value = match reading {
            Reading::Value(v) => v,
            Reading::None(Validity::Masked) => return Ink::Masked,
            Reading::None(Validity::NotFinite) => return Ink::NotFinite,
            // `Valid` is no reason to have no value, so it says nothing more than `Missing`.
            Reading::None(Validity::Missing | Validity::Valid) => return Ink::Missing,
        };
        match self.position(value) {
            Position::At(t) => Ink::Color(self.palette.color(t)),
            Position::Below => Ink::Below(self.palette.color(0.0)),
            Position::Above => Ink::Above(self.palette.color(1.0)),
            Position::NotPositive => Ink::NotPositive,
            Position::NotFinite => Ink::NotFinite,
        }
    }

    /// Marks for a legend, in ascending order: about `count` of them, at least two and at most 51.
    /// Linear and symmetric scales have steps of 1, 2 or 5 times a power of ten. Logarithmic scales
    /// have decades, with 2 and 5 between them where there is room, and linear steps when the bounds
    /// hold fewer than two of those. Cyclic scales have quarter turns, or half turns below a count
    /// of 5.
    #[must_use]
    pub fn ticks(&self, count: usize) -> Vec<Tick> {
        let count = count.clamp(1, 50);
        match self.mapping {
            Mapping::Linear | Mapping::Symmetric => self.linear_ticks(count),
            Mapping::Log => self.log_ticks(count),
            Mapping::Cyclic { period } => {
                let parts: &[f32] = if count < 5 {
                    &[0.0, 0.5, 1.0]
                } else {
                    &[0.0, 0.25, 0.5, 0.75, 1.0]
                };
                parts
                    .iter()
                    .map(|&position| {
                        let value = (self.lo + position * period).min(self.hi);
                        Tick {
                            value,
                            position,
                            label: number(value),
                        }
                    })
                    .collect()
            }
        }
    }

    fn linear_ticks(&self, count: usize) -> Vec<Tick> {
        let mut marks = self.steps(count);
        // A coarse step can miss the bounds. One mark alone does not show how large a step is.
        for finer in [2, 4, 8] {
            if marks.len() >= 2 {
                break;
            }
            marks = self.steps(count * finer);
        }
        let shared = marks.iter().filter_map(Decimal::magnitude).max();
        self.ticks_at(&marks, shared)
    }

    /// The multiples of 1, 2 or 5 times a power of ten inside the bounds, at most `count + 1`.
    fn steps(&self, count: usize) -> Vec<Decimal> {
        let (lo, hi) = (f64::from(self.lo), f64::from(self.hi));
        let raw = (hi - lo) / count as f64;
        let mut exponent = raw.log10().floor() as i32;
        // Bounds such as 100.3 are rounded, so a step that should fit exactly may miss by a little.
        let factor: i64 = match raw / 10_f64.powi(exponent) {
            m if m <= 1.001 => 1,
            m if m <= 2.002 => 2,
            m if m <= 5.005 => 5,
            _ => {
                exponent += 1;
                1
            }
        };
        let step = factor as f64 * 10_f64.powi(exponent);
        // One more at each end, as the quotients are rounded. Those outside are dropped.
        let (first, last) = (
            (lo / step).ceil() as i64 - 1,
            (hi / step).floor() as i64 + 1,
        );
        (first..=last)
            .map(|n| Decimal {
                digits: n * factor,
                exponent,
            })
            .filter(|d| self.contains(d.value()))
            .collect()
    }

    fn log_ticks(&self, count: usize) -> Vec<Tick> {
        let decade = |v: f32| v.log10().floor() as i32;
        let (first, last) = (decade(self.lo) - 1, decade(self.hi) + 1);
        let marks = |factors: &[i64]| -> Vec<Decimal> {
            (first..=last)
                .flat_map(|exponent| {
                    factors
                        .iter()
                        .map(move |&digits| Decimal { digits, exponent })
                })
                .filter(|d| self.contains(d.value()))
                .collect()
        };
        let (fine, decades) = (marks(&[1, 2, 5]), marks(&[1]));
        if fine.len() < 2 {
            return self.linear_ticks(count);
        }
        if fine.len() <= count || decades.len() < 2 {
            return self.ticks_at(&fine, None);
        }
        // Counted from the decade of 1, so that marks stay when the bounds change. At least two stay.
        let stride = decades.len().div_ceil(count.max(2)).min(decades.len() / 2) as i32;
        let kept: Vec<_> = decades
            .into_iter()
            .filter(|d| d.exponent.rem_euclid(stride) == 0)
            .collect();
        self.ticks_at(&kept, None)
    }

    fn contains(&self, value: f32) -> bool {
        (self.lo..=self.hi).contains(&value)
    }

    /// `shared` is the power of ten that all labels use when they need one.
    fn ticks_at(&self, marks: &[Decimal], shared: Option<i32>) -> Vec<Tick> {
        let mut ticks: Vec<Tick> = Vec::with_capacity(marks.len());
        for mark in marks {
            let value = mark.value();
            // Steps finer than an `f32` give the same value twice.
            if ticks.last().is_some_and(|t| t.value >= value) {
                continue;
            }
            if let Position::At(position) = self.position(value) {
                ticks.push(Tick {
                    value,
                    position,
                    label: mark.label(shared),
                });
            }
        }
        ticks
    }
}

/// `digits` times ten to the power of `exponent`: a decimal number without rounding.
#[derive(Debug, Clone, Copy)]
struct Decimal {
    digits: i64,
    exponent: i32,
}

impl Decimal {
    /// The nearest `f32`. Reading the text rounds once, a product of powers would do so twice.
    fn value(&self) -> f32 {
        format!("{}e{}", self.digits, self.exponent)
            .parse()
            .unwrap_or(f32::NAN)
    }

    /// The power of ten of the first digit. 0 has none.
    fn magnitude(&self) -> Option<i32> {
        let n = self.digits.unsigned_abs().checked_ilog10()?;
        i32::try_from(n).ok().map(|n| n + self.exponent)
    }

    /// Plain from 0.001 to below a million, else with a power of ten.
    fn label(&self, shared: Option<i32>) -> String {
        let Some(own) = self.magnitude() else {
            return "0".to_owned();
        };
        let power = shared.unwrap_or(own);
        if (-3..6).contains(&power) {
            return self.plain(self.exponent);
        }
        format!("{}e{power}", self.plain(self.exponent - power))
    }

    /// The digits with the point where `exponent` puts it, without zeros that say nothing.
    fn plain(&self, exponent: i32) -> String {
        let sign = if self.digits < 0 { "-" } else { "" };
        let digits = self.digits.unsigned_abs().to_string();
        let shift = exponent.unsigned_abs() as usize;
        if exponent >= 0 {
            return format!("{sign}{digits}{}", "0".repeat(shift));
        }
        let padded = format!("{digits:0>width$}", width = shift + 1);
        let (whole, part) = padded.split_at(padded.len() - shift);
        let part = part.trim_end_matches('0');
        let point = if part.is_empty() { "" } else { "." };
        format!("{sign}{whole}{point}{part}")
    }
}

/// A value as text with up to six digits, in the notation of the tick labels: for the ends of a
/// legend. For a value to be copied or compared use the number itself.
#[must_use]
pub fn number(value: f32) -> String {
    let text = format!("{value:.5e}");
    let parsed = text.split_once('e').and_then(|(mantissa, exponent)| {
        Some(Decimal {
            digits: mantissa.replace('.', "").parse().ok()?,
            exponent: exponent.parse::<i32>().ok()? - 5,
        })
    });
    // Infinity and not a number have no exponent and are written as they are.
    parsed.map_or(text, |d| d.label(None))
}

/// The value furthest from 0, and where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Peak {
    /// Which set of readings, in the order in which they were joined.
    pub set: usize,
    /// The index in that set.
    pub index: usize,
    /// The value with its sign.
    pub value: f32,
}

/// What one or more sets of readings hold. Only values that count enter the bounds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Stats {
    /// Sets of readings that went in.
    pub sets: usize,
    /// The smallest and the largest value.
    pub bounds: Option<(f32, f32)>,
    /// The smallest value above 0.
    pub smallest_positive: Option<f32>,
    /// The least that numbers which swing get to, 0 at least, where that is below
    /// [`Self::smallest_positive`]. Only a [`Cycle`](crate::Cycle) has it. On a logarithmic scale they
    /// are out of range at some moments.
    pub swings_down_to: Option<f32>,
    /// The value furthest from 0, the first of equals.
    pub peak: Option<Peak>,
    /// Values that count.
    pub valid: usize,
    /// Those of them that are 0 or negative.
    pub non_positive: usize,
    /// Readings excluded by the host.
    pub masked: usize,
    /// Readings where nothing was computed.
    pub missing: usize,
    /// Readings whose value is not a number.
    pub not_finite: usize,
}

impl Stats {
    /// The statistics of one set, such as `samples.iter()`.
    pub fn of(readings: impl IntoIterator<Item = Reading>) -> Self {
        let mut s = Self {
            sets: 1,
            ..Self::default()
        };
        for (index, reading) in readings.into_iter().enumerate() {
            match reading {
                Reading::Value(v) if v.is_finite() => s.add(index, v),
                Reading::Value(_) | Reading::None(Validity::NotFinite) => s.not_finite += 1,
                Reading::None(Validity::Masked) => s.masked += 1,
                Reading::None(Validity::Missing | Validity::Valid) => s.missing += 1,
            }
        }
        s
    }

    fn add(&mut self, index: usize, value: f32) {
        self.valid += 1;
        let (lo, hi) = self.bounds.unwrap_or((value, value));
        self.bounds = Some((lo.min(value), hi.max(value)));
        if value > 0.0 {
            let least = self.smallest_positive.unwrap_or(value);
            self.smallest_positive = Some(least.min(value));
        } else {
            self.non_positive += 1;
        }
        if self.peak.is_none_or(|p| value.abs() > p.value.abs()) {
            self.peak = Some(Peak {
                set: 0,
                index,
                value,
            });
        }
    }

    /// Both together, for one scale over several layers, frames or fields. The sets of `other`
    /// are numbered after those of `self`.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        fn either<T>(a: Option<T>, b: Option<T>, both: impl FnOnce(T, T) -> T) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(both(a, b)),
                (a, b) => a.or(b),
            }
        }
        let later = other.peak.map(|p| Peak {
            set: p.set + self.sets,
            ..p
        });
        Self {
            sets: self.sets + other.sets,
            bounds: either(self.bounds, other.bounds, |a, b| {
                (a.0.min(b.0), a.1.max(b.1))
            }),
            smallest_positive: either(self.smallest_positive, other.smallest_positive, f32::min),
            swings_down_to: either(self.swings_down_to, other.swings_down_to, f32::min),
            peak: either(self.peak, later, |a, b| {
                if b.value.abs() > a.value.abs() { b } else { a }
            }),
            valid: self.valid + other.valid,
            non_positive: self.non_positive + other.non_positive,
            masked: self.masked + other.masked,
            missing: self.missing + other.missing,
            not_finite: self.not_finite + other.not_finite,
        }
    }

    /// Bounds that hold every value the mapping can show. `None` when there is no such value: an
    /// empty field, or one without a positive value for [`Mapping::Log`].
    ///
    /// Equal values get room around them: a tenth of the value to each side, or ±1 around 0, and
    /// half a decade to each side for a logarithm. A cyclic mapping always gives 0 to its period, so
    /// that a phase has the same colour in every field. Bounds end at ±4e37 and, for a logarithm, at
    /// 1.2e-38. Values beyond that are out of range.
    #[must_use]
    pub fn range(&self, mapping: Mapping) -> Option<(f32, f32)> {
        let (min, max) = self.bounds?;
        let (min, max) = (min.clamp(-LIMIT, LIMIT), max.clamp(-LIMIT, LIMIT));
        match mapping {
            Mapping::Linear => {
                if max - min >= f32::MIN_POSITIVE {
                    return Some((min, max));
                }
                let room = if max == 0.0 && min == 0.0 {
                    1.0
                } else {
                    (max.abs() * 0.1).max(f32::MIN_POSITIVE)
                };
                Some(((min - room).max(-LIMIT), (max + room).min(LIMIT)))
            }
            Mapping::Log => {
                let lo = self.smallest_positive?.clamp(f32::MIN_POSITIVE, LIMIT);
                let hi = max.max(lo);
                if hi.ln() > lo.ln() {
                    return Some((lo, hi));
                }
                let half = 10_f32.sqrt();
                Some(((lo / half).max(f32::MIN_POSITIVE), (hi * half).min(LIMIT)))
            }
            Mapping::Symmetric => {
                let limit = max.abs().max(min.abs());
                let limit = if limit == 0.0 {
                    1.0
                } else {
                    limit.max(f32::MIN_POSITIVE)
                };
                Some((-limit, limit))
            }
            Mapping::Cyclic { period } => Some((0.0, period)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Samples;

    fn stats(values: &[f32]) -> Stats {
        Stats::of(Samples::new(values.to_vec()).iter())
    }

    fn automatic(mapping: Mapping, values: &[f32]) -> Option<ColorScale> {
        ColorScale::automatic(mapping, &stats(values)).unwrap()
    }

    fn at(scale: &ColorScale, value: f32) -> f32 {
        match scale.position(value) {
            Position::At(t) => t,
            other => panic!("{value} is {other:?}"),
        }
    }

    fn labels(scale: &ColorScale, count: usize) -> Vec<String> {
        scale.ticks(count).into_iter().map(|t| t.label).collect()
    }

    const TURN: Mapping = Mapping::Cyclic { period: 360.0 };

    /// PV-FIELD-2.5
    #[test]
    fn a_line_at_a_bound_far_from_zero_is_there() {
        for base in [100.0_f32, 317.0, 1000.0, 5000.0] {
            for (step, count) in [(0.05_f32, 9_u8), (0.1, 7), (0.2, 12), (0.3, 10)] {
                // A bound that is a level itself, as near as an f32 can be.
                let first = (f64::from(base) / f64::from(step)).round();
                let level = |n: u8| ((first + f64::from(n)) * f64::from(step)) as f32;
                let scale = ColorScale::linear(level(0), level(count)).unwrap();
                let scale = scale.with_isolines(Some(step)).unwrap();
                let levels = scale.isoline_levels(60);
                assert_eq!(levels.len(), usize::from(count) + 1, "{base} {step}");
                for level in levels {
                    at(&scale, level);
                }
            }
        }
        let scale = ColorScale::linear(100.0, 100.7).unwrap();
        let scale = scale.with_isolines(Some(0.1)).unwrap();
        assert_eq!(scale.isoline_levels(60).len(), 8);
        let between = ColorScale::linear(100.03, 100.67).unwrap();
        let between = between.with_isolines(Some(0.1)).unwrap();
        assert_eq!(between.isoline_levels(60).len(), 6);
    }

    #[test]
    fn positions_follow_the_mapping() {
        let s = ColorScale::linear(-10.0, 30.0).unwrap();
        assert!((at(&s, 0.0) - 0.25).abs() < 1e-6);
        assert_eq!(s.position(-10.1), Position::Below);
        assert_eq!(s.position(30.1), Position::Above);
        assert_eq!(s.position(f32::NAN), Position::NotFinite);

        let s = ColorScale::log(0.01, 100.0).unwrap();
        assert!((at(&s, 1.0) - 0.5).abs() < 1e-6);
        assert!((at(&s, 10.0) - 0.75).abs() < 1e-6);
        assert_eq!(s.position(0.0), Position::NotPositive);
        assert_eq!(s.position(-5.0), Position::NotPositive);
        assert_eq!(s.position(0.001), Position::Below);

        let s = ColorScale::symmetric(4.0).unwrap();
        assert!((at(&s, 0.0) - 0.5).abs() < 1e-6);
        assert!((at(&s, -2.0) - 0.25).abs() < 1e-6);

        let s = ColorScale::cyclic(-180.0, 360.0).unwrap();
        for (v, t) in [
            (0.0, 0.5),
            (-180.0, 0.0),
            (180.0, 0.0),
            (-270.0, 0.75),
            (810.0, 0.75),
        ] {
            assert!((at(&s, v) - t).abs() < 1e-5, "{v}");
        }
        assert_eq!(s.position(1e30), Position::Above);
    }

    #[test]
    fn bounds_lie_at_exactly_0_and_1() {
        let mut pairs = vec![(-3e37, 4e37), (1.0, 1.0_f32.next_up()), (0.0, 2e-38)];
        for i in 1..2000_u16 {
            let x = f32::from(i);
            pairs.push((x * 0.1, x * 0.1 + x * x * 0.03));
        }
        for (lo, hi) in pairs {
            let s = ColorScale::linear(lo, hi).unwrap();
            assert_eq!((at(&s, lo), at(&s, hi)), (0.0, 1.0), "{lo} {hi}");
            if lo > 0.0 && hi.ln() > lo.ln() {
                let s = ColorScale::log(lo, hi).unwrap();
                assert_eq!((at(&s, lo), at(&s, hi)), (0.0, 1.0), "log {lo} {hi}");
            }
        }
    }

    #[test]
    fn unusable_bounds_are_refused() {
        let bad = Some(FieldError::Range);
        for (lo, hi) in [
            (1.0, 1.0),
            (2.0, 1.0),
            (f32::NAN, 1.0),
            (0.0, f32::INFINITY),
            (f32::MIN, f32::MAX),
            (0.0, 1e-40),
        ] {
            assert_eq!(ColorScale::linear(lo, hi).err(), bad, "{lo} {hi}");
        }
        assert_eq!(ColorScale::log(0.0, 1.0).err(), bad);
        assert_eq!(ColorScale::log(-1.0, 1.0).err(), bad);
        for limit in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(ColorScale::symmetric(limit).err(), bad, "{limit}");
            assert_eq!(ColorScale::cyclic(0.0, limit).err(), bad, "{limit}");
        }
        assert_eq!(ColorScale::cyclic(1e9, 1.0).err(), bad);
        assert_eq!(ColorScale::cyclic(f32::NAN, 1.0).err(), bad);
        let s = ColorScale::linear(0.0, 1.0).unwrap();
        for x in [-0.1, 1.1, f32::NAN] {
            assert_eq!(s.clone().with_opacity(x).err(), bad);
        }
        for x in [0.0, -1.0, f32::NAN, f32::INFINITY, 1e-6] {
            assert_eq!(s.clone().with_isolines(Some(x)).err(), bad, "{x}");
        }
    }

    #[test]
    fn every_reading_has_its_own_ink() {
        let s = ColorScale::log(1.0, 100.0).unwrap();
        let p = Palette::Viridis;
        let ink = |v| s.paint(Reading::Value(v));
        assert_eq!(ink(1.0), Ink::Color(p.color(0.0)));
        assert_eq!(ink(0.5), Ink::Below(p.color(0.0)));
        assert_eq!(ink(100.0), Ink::Color(p.color(1.0)));
        assert_eq!(ink(101.0), Ink::Above(p.color(1.0)));
        assert_eq!(ink(0.0), Ink::NotPositive);
        assert_eq!(ink(f32::INFINITY), Ink::NotFinite);
        for (why, ink) in [
            (Validity::Masked, Ink::Masked),
            (Validity::Missing, Ink::Missing),
            (Validity::NotFinite, Ink::NotFinite),
        ] {
            assert_eq!(s.paint(Reading::None(why)), ink);
        }
        let zero = ColorScale::linear(0.0, 1.0)
            .unwrap()
            .paint(Reading::Value(0.0));
        assert_eq!(zero, Ink::Color(p.color(0.0)));
    }

    /// PV-FIELD-2.4
    #[test]
    fn what_rounding_moves_past_a_bound_is_still_at_it() {
        let s = ColorScale::linear(0.0, 3.3).unwrap();
        assert_eq!(s.position(3.300_000_2), Position::At(1.0));
        assert_eq!(s.position(-1e-6), Position::At(0.0));
        assert_eq!(s.position(3.300_01), Position::Above);
        assert_eq!(s.position(-1e-5), Position::Below);
        let s = ColorScale::log(1e-6, 1e6).unwrap();
        assert_eq!(s.position(1e6 + 0.5), Position::At(1.0));
        assert_eq!(s.position(9e-7), Position::Below);
        assert_eq!(s.position(0.0), Position::NotPositive);
    }

    #[test]
    fn isolines_lie_at_whole_levels() {
        let level = |s: &ColorScale, v: f32| {
            let c = s.coefficients();
            (if c.log { v.ln() } else { v }) * c.isoline_gain
        };
        let s = ColorScale::linear(0.0, 10.0).unwrap();
        assert_eq!(s.coefficients().isoline_gain, 0.0);
        let s = s.with_isolines(Some(2.5)).unwrap();
        assert!((level(&s, 7.5) - 3.0).abs() < 1e-5);
        let s = ColorScale::log(1.0, 1e4).unwrap();
        let s = s.with_isolines(Some(2.0)).unwrap();
        assert!((level(&s, 1000.0) - 6.0).abs() < 1e-5);
        assert_eq!(s.isolines(), Some(2.0));
    }

    #[test]
    fn statistics_count_each_kind_and_join() {
        let a = Samples::with_validity(
            vec![-3.0, 0.0, 2.0, 99.0, 98.0, f32::NAN],
            [
                [Validity::Valid; 3],
                [Validity::Masked, Validity::Missing, Validity::Valid],
            ]
            .concat(),
        )
        .unwrap();
        let a = Stats::of(a.iter());
        assert_eq!(a.bounds, Some((-3.0, 2.0)));
        assert_eq!(a.smallest_positive, Some(2.0));
        assert_eq!((a.valid, a.non_positive), (3, 2));
        assert_eq!((a.masked, a.missing, a.not_finite), (1, 1, 1));
        let peak = |set, index, value| Some(Peak { set, index, value });
        assert_eq!(a.peak, peak(0, 0, -3.0));

        let all = a.union(stats(&[])).union(stats(&[0.5, 7.0, -7.0]));
        assert_eq!((all.sets, all.valid), (3, 6));
        assert_eq!(all.bounds, Some((-7.0, 7.0)));
        assert_eq!(all.smallest_positive, Some(0.5));
        assert_eq!(all.peak, peak(2, 1, 7.0));
        assert_eq!(stats(&[]).union(a).bounds, a.bounds);
    }

    #[test]
    fn a_field_without_a_value_has_no_scale() {
        let gap = Stats::of([Reading::None(Validity::Masked); 3]);
        for m in [Mapping::Linear, Mapping::Log, Mapping::Symmetric, TURN] {
            assert_eq!(gap.range(m), None);
            assert_eq!(ColorScale::automatic(m, &gap), Ok(None));
        }
        assert_eq!(automatic(Mapping::Log, &[-1.0, -2.0, 0.0]), None);
        let endless = Mapping::Cyclic { period: 0.0 };
        assert_eq!(
            ColorScale::automatic(endless, &stats(&[1.0])),
            Err(FieldError::Range)
        );
    }

    #[test]
    fn a_constant_field_lies_in_the_middle_of_its_scale() {
        for c in [0.0, 5.0, -5.0, 1e-30, 1e30, -1e-40] {
            for m in [Mapping::Linear, Mapping::Log] {
                if m == Mapping::Log && c <= 0.0 {
                    continue;
                }
                let s = automatic(m, &[c, c]).unwrap();
                assert!((at(&s, c) - 0.5).abs() < 0.01, "{c} {m:?}");
            }
        }
        assert_eq!(stats(&[0.0]).range(Mapping::Symmetric), Some((-1.0, 1.0)));
        assert_eq!(stats(&[-2.0]).range(Mapping::Symmetric), Some((-2.0, 2.0)));
        assert_eq!(stats(&[-2.0]).range(TURN), Some((0.0, 360.0)));
    }

    #[test]
    fn every_finite_field_gets_a_scale_with_ordered_ticks() {
        let values = [
            f32::MIN,
            -1e30,
            -7.3,
            -1e-20,
            -1e-45,
            0.0,
            1e-45,
            3e-38,
            1e-20,
            0.013,
            1.0,
            1.000_000_1,
            123.4,
            16_777_216.0,
            1e30,
            f32::MAX,
        ];
        for a in values {
            for b in values {
                for m in [Mapping::Linear, Mapping::Log, Mapping::Symmetric, TURN] {
                    let Some(s) = automatic(m, &[a, b]) else {
                        assert!(m == Mapping::Log && a <= 0.0 && b <= 0.0);
                        continue;
                    };
                    let c = s.coefficients();
                    assert!(c.gain.is_normal() && c.offset.is_finite(), "{c:?}");
                    let (lo, hi) = s.range();
                    for count in [0, 1, 2, 5, 9, 1000] {
                        let ticks = s.ticks(count);
                        let what = format!("{a:e} {b:e} {m:?} {count}: {ticks:?}");
                        assert!(ticks.len() >= 2, "{what}");
                        assert!(ticks.len() <= count.clamp(4, 50) + 1, "{what}");
                        for t in &ticks {
                            assert!(t.value >= lo && t.value <= hi, "{what}");
                            assert!((0.0..=1.0).contains(&t.position), "{what}");
                        }
                        for w in ticks.windows(2) {
                            assert!(w[0].value < w[1].value, "{what}");
                            assert!(w[0].position <= w[1].position, "{what}");
                            assert_ne!(w[0].label, w[1].label, "{what}");
                        }
                        if m == Mapping::Symmetric {
                            assert!(ticks.iter().any(|t| t.value == 0.0), "{what}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn labels_carry_the_digits_they_need() {
        let linear = |lo, hi, n| labels(&ColorScale::linear(lo, hi).unwrap(), n);
        assert_eq!(linear(0.0, 1.0, 5), ["0", "0.2", "0.4", "0.6", "0.8", "1"]);
        assert_eq!(linear(0.0, 1.0, 2), ["0", "0.5", "1"]);
        assert_eq!(linear(18.0, 97.0, 4), ["20", "40", "60", "80"]);
        assert_eq!(
            linear(0.0, 2e-9, 4),
            ["0", "0.5e-9", "1e-9", "1.5e-9", "2e-9"]
        );
        assert_eq!(linear(0.0, 3e7, 3), ["0", "1e7", "2e7", "3e7"]);
        assert_eq!(linear(100.0, 100.3, 3), ["100", "100.1", "100.2", "100.3"]);
        let s = ColorScale::symmetric(0.05).unwrap();
        assert_eq!(labels(&s, 2), ["-0.05", "0", "0.05"]);

        let log = |lo, hi, n| labels(&ColorScale::log(lo, hi).unwrap(), n);
        assert_eq!(log(1.0, 100.0, 7), ["1", "2", "5", "10", "20", "50", "100"]);
        assert_eq!(
            log(1e-4, 10.0, 6),
            ["1e-4", "0.001", "0.01", "0.1", "1", "10"]
        );
        assert_eq!(
            log(1e-12, 1e12, 5),
            ["1e-10", "1e-5", "1", "100000", "1e10"]
        );
        assert_eq!(log(3.0, 4.0, 2), ["3", "3.5", "4"]);

        let phase = |start, period, n| labels(&ColorScale::cyclic(start, period).unwrap(), n);
        assert_eq!(phase(-180.0, 360.0, 5), ["-180", "-90", "0", "90", "180"]);
        assert_eq!(
            phase(0.0, std::f32::consts::TAU, 3),
            ["0", "3.14159", "6.28319"]
        );

        for (v, text) in [
            (0.0, "0"),
            (-0.0, "0"),
            (-1.5, "-1.5"),
            (999_999.0, "999999"),
            (1e6, "1e6"),
            (0.001, "0.001"),
            (-2.5e-7, "-2.5e-7"),
            (f32::INFINITY, "inf"),
        ] {
            assert_eq!(number(v), text);
        }
    }

    #[test]
    fn the_levels_of_isolines_are_whole_steps_within_the_bounds() {
        let near = |got: Vec<f32>, want: &[f32]| {
            assert_eq!(got.len(), want.len(), "{got:?}");
            for (a, b) in got.iter().zip(want) {
                assert!((a - b).abs() <= b.abs() * 1e-5, "{got:?}");
            }
        };
        let scale = ColorScale::linear(-1.0, 1.2).unwrap();
        assert_eq!(scale.isoline_levels(10), [] as [f32; 0]);
        let scale = scale.with_isolines(Some(0.5)).unwrap();
        near(scale.isoline_levels(10), &[-1.0, -0.5, 0.0, 0.5, 1.0]);
        near(scale.isoline_levels(5), &[-1.0, -0.5, 0.0, 0.5, 1.0]);
        assert_eq!(scale.isoline_levels(4), [] as [f32; 0]);
        let log = ColorScale::log(0.1, 100.0).unwrap();
        let log = log.with_isolines(Some(1.0)).unwrap();
        near(log.isoline_levels(10), &[0.1, 1.0, 10.0, 100.0]);
    }
}
