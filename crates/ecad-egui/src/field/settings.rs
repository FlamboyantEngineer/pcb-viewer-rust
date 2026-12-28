//! Host-owned display options for a single quantity.

use ecad_field::{ColorScale, FieldError, Mapping, Palette, Stats};
use egui::Ui;
use rusty_components::{
    Button, Decimal, Density, LabelLayout, NumberField, PropertyRow, SegmentedChoice, Select, Size,
};

/// A scale editor for one quantity. Keep it across frames, and use the same returned
/// scale on every surface, plane, vector and legend that displays this quantity.
/// Only the host chooses the statistics, their scope and the units.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScaleSettings {
    active: Options,
    draft: Option<Options>,
}

#[derive(Clone, Debug, PartialEq)]
struct Options {
    manual: bool,
    mode: Mapping,
    low: Option<f32>,
    high: Option<f32>,
    palette: Palette,
    opacity: Option<f32>,
    contours: bool,
    interval: Option<f32>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            manual: false,
            mode: Mapping::Linear,
            low: None,
            high: None,
            palette: Palette::default(),
            opacity: Some(1.0),
            contours: false,
            interval: None,
        }
    }
}

impl Options {
    fn resolve(&self, stats: &Stats, unit: &str) -> Result<Option<ColorScale>, FieldError> {
        let base = if self.manual {
            let low = || self.low.ok_or(FieldError::Range);
            let high = || self.high.ok_or(FieldError::Range);
            match self.mode {
                Mapping::Linear => ColorScale::linear(low()?, high()?)?,
                Mapping::Log => ColorScale::log(low()?, high()?)?,
                Mapping::Symmetric => ColorScale::symmetric(high()?)?,
                Mapping::Cyclic { period } => ColorScale::cyclic(low()?, period)?,
            }
        } else if let Some(auto) = ColorScale::automatic(self.mode, stats)? {
            auto
        } else {
            return Ok(None);
        };
        let spacing = if self.contours {
            Some(self.interval.ok_or(FieldError::Range)?)
        } else {
            None
        };
        let scale = base
            .with_palette(self.palette)
            .with_unit(unit)
            .with_opacity(self.opacity.ok_or(FieldError::Range)?)?
            .with_isolines(spacing)?;
        Ok((stats.valid > 0).then_some(scale))
    }

    fn controls(&mut self, ui: &mut Ui, stats: &Stats, scope: &str) -> bool {
        let before = self.manual;
        ui.add(
            SegmentedChoice::new(&mut self.manual, [(false, "Auto"), (true, "Manual")])
                .label("Range")
                .size(Size::Sm),
        );
        if !before
            && self.manual
            && let Some((lo, hi)) = stats.range(self.mode)
        {
            self.low = Some(lo);
            self.high = Some(hi);
        }
        if !self.manual {
            ui.small(format!("Auto range: {scope}"));
        }

        let previous = self.mode;
        let cyclic = if matches!(previous, Mapping::Cyclic { .. }) {
            previous
        } else {
            // The period belongs to the quantity. Keep the draft invalid until it is given.
            Mapping::Cyclic { period: 0.0 }
        };
        choose(
            ui,
            "Mode",
            &mut self.mode,
            [
                (Mapping::Linear, "Linear"),
                (Mapping::Log, "Logarithmic"),
                (Mapping::Symmetric, "Symmetric"),
                (cyclic, "Cyclic"),
            ],
        );
        if previous != self.mode {
            self.palette = match self.mode {
                Mapping::Linear | Mapping::Log => Palette::Viridis,
                Mapping::Symmetric => Palette::Diverging,
                Mapping::Cyclic { .. } => Palette::Cyclic,
            };
        }
        let mut valid = true;
        if let Mapping::Cyclic { period } = &mut self.mode {
            let mut value = (*period != 0.0).then_some(*period);
            valid &= number(ui, "Period", &mut value);
            *period = value.unwrap_or_default();
        }
        if self.manual {
            match self.mode {
                Mapping::Linear | Mapping::Log => {
                    valid &= number(ui, "Minimum", &mut self.low);
                    valid &= number(ui, "Maximum", &mut self.high);
                }
                Mapping::Cyclic { .. } => valid &= number(ui, "Start", &mut self.low),
                Mapping::Symmetric => valid &= number(ui, "Limit (±)", &mut self.high),
            }
        }
        choose(
            ui,
            "Palette",
            &mut self.palette,
            Palette::ALL.map(|p| {
                (
                    p,
                    match p {
                        Palette::Viridis => "Viridis",
                        Palette::Magma => "Magma",
                        Palette::Diverging => "Diverging",
                        Palette::Cyclic => "Cyclic",
                        Palette::Custom(_) => "Custom",
                    },
                )
            }),
        );
        valid &= number(ui, "Opacity (0–1)", &mut self.opacity);
        choose(
            ui,
            "Contours",
            &mut self.contours,
            [(false, "Off"), (true, "On")],
        );
        if self.contours {
            let label = if self.mode == Mapping::Log {
                "Per decade"
            } else {
                "Interval"
            };
            valid &= number(ui, label, &mut self.interval);
        }
        valid
    }
}

impl ScaleSettings {
    /// Start with the exact bounds and style of an existing scale in manual mode.
    pub fn from_scale(scale: &ColorScale) -> Self {
        let (lo, hi) = scale.range();
        Self {
            active: Options {
                manual: true,
                mode: scale.mapping(),
                low: Some(lo),
                high: Some(hi),
                palette: scale.palette(),
                opacity: Some(scale.opacity()),
                contours: scale.isolines().is_some(),
                interval: scale.isolines(),
            },
            draft: None,
        }
    }

    /// Whether the accepted range follows the statistics supplied by the host.
    /// Save this alongside the resolved scale so reopening a view keeps its range policy.
    #[must_use]
    pub const fn is_automatic(&self) -> bool {
        !self.active.manual
    }

    /// Restore the style and mapping of a saved scale with bounds from the next
    /// statistics scope. For fixed bounds use [`Self::from_scale`].
    #[must_use]
    pub fn automatic_like(scale: &ColorScale) -> Self {
        let mut settings = Self::from_scale(scale);
        settings.active.manual = false;
        settings
    }

    /// Resolve the last accepted options. `Ok(None)` means there is no displayable
    /// data. Manual limits stay fixed even when a new frame changes the statistics.
    ///
    /// # Errors
    /// A frame whose automatic limits cannot support the chosen contour interval.
    pub fn scale(&self, stats: &Stats, unit: &str) -> Result<Option<ColorScale>, FieldError> {
        self.active.resolve(stats, unit)
    }

    /// Edit in the host's Properties. `scope` describes what the statistics cover,
    /// such as "All frames" or "Current frame". Returns true on accepted changes only.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        title: &str,
        unit: &str,
        stats: &Stats,
        scope: &str,
    ) -> bool {
        let mut draft = self.draft.take().unwrap_or_else(|| self.active.clone());
        let valid = draft.controls(ui, stats, scope);
        let reset = ui
            .add(Button::new("Reset to auto").size(Size::Sm))
            .clicked();
        if reset {
            draft = Options {
                mode: self.active.mode,
                palette: self.active.palette,
                ..Options::default()
            };
        }
        let changed = match self.apply(draft, stats, reset || valid, reset) {
            Ok(changed) => changed,
            Err(reason) => {
                ui.colored_label(ui.visuals().error_fg_color, reason);
                false
            }
        };
        match self.scale(stats, unit) {
            Ok(Some(scale)) => {
                let width = ui.available_width();
                ui.add(
                    super::legend::key(title, &scale, 5)
                        .horizontal()
                        .size(width, 68.0),
                );
            }
            Ok(None) => {
                ui.label("No data");
            }
            Err(_) => {
                ui.label("Contour interval is too small for this frame.");
            }
        }
        changed
    }

    fn apply(
        &mut self,
        options: Options,
        stats: &Stats,
        valid: bool,
        reset: bool,
    ) -> Result<bool, &'static str> {
        let error = if reset {
            None
        } else if !valid {
            Some("Enter a number for each setting.")
        } else {
            match options.resolve(stats, "") {
                Ok(Some(_)) => None,
                Ok(None) if options == self.active => None,
                Ok(None) => Some("No usable samples for this mode."),
                Err(_) if !options.opacity.is_some_and(|v| (0.0..=1.0).contains(&v)) => {
                    Some("Opacity must be between 0 and 1.")
                }
                Err(_) if options.mode == Mapping::Log => Some(
                    "Logarithmic limits and spacing must be positive. Minimum must be below maximum.",
                ),
                Err(_) if matches!(options.mode, Mapping::Cyclic { .. }) => {
                    Some("Enter a positive period and valid contour spacing.")
                }
                Err(_) => {
                    Some("Check the limits and contour spacing. Minimum must be below maximum.")
                }
            }
        };
        if let Some(reason) = error {
            self.draft = Some(options);
            return Err(reason);
        }
        self.draft = None;
        let changed = self.active != options;
        self.active = options;
        Ok(changed)
    }
}

fn choose<T: Clone + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    options: impl IntoIterator<Item = (T, &'static str)>,
) {
    PropertyRow::new(label).show(ui, |ui| {
        ui.add(
            Select::new(value, options)
                .label(label)
                .size(Size::Sm)
                .width(ui.available_width()),
        );
    });
}

fn number(ui: &mut Ui, label: &str, value: &mut Option<f32>) -> bool {
    PropertyRow::new(label)
        .show(ui, |ui| {
            let mut typed: Option<Decimal> = value.and_then(|v| v.to_string().parse().ok());
            let response = NumberField::new(label, &mut typed)
                .label_layout(LabelLayout::ControlOnly)
                .density(Density::Compact)
                .size(Size::Sm)
                .width(ui.available_width())
                .show(ui);
            if response.response.changed() {
                *value = typed.and_then(|v| v.to_string().parse().ok());
            }
            !response.validation.is_invalid() && value.is_some_and(f32::is_finite)
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_field::Reading;

    fn stats(values: &[f32]) -> Stats {
        Stats::of(values.iter().copied().map(Reading::Value))
    }

    // PV-FIELD-2.9
    #[test]
    fn automatic_follows_the_scope_and_manual_follows_the_quantity() {
        let first = stats(&[1.0, 3.0]);
        let second = stats(&[4.0, 9.0]);
        let automatic = ScaleSettings::default();
        assert_eq!(
            automatic.scale(&first, "V").unwrap().unwrap().range(),
            (1.0, 3.0)
        );
        assert_eq!(
            automatic
                .scale(&first.union(second), "V")
                .unwrap()
                .unwrap()
                .range(),
            (1.0, 9.0)
        );
        assert_eq!(automatic.scale(&Stats::default(), "V").unwrap(), None);
        let constant = automatic.scale(&stats(&[3.0]), "V").unwrap().unwrap();
        assert!(constant.range().0 < 3.0 && constant.range().1 > 3.0);
        for scale in [
            ColorScale::linear(1.0, 2.0).unwrap(),
            ColorScale::log(1.0, 2.0).unwrap(),
            ColorScale::symmetric(2.0).unwrap(),
            ColorScale::cyclic(-180.0, 360.0).unwrap(),
        ] {
            let scale = scale
                .with_unit("V")
                .with_opacity(0.5)
                .unwrap()
                .with_isolines(Some(1.0))
                .unwrap();
            let settings = ScaleSettings::from_scale(&scale);
            for frame in [first, second] {
                assert_eq!(settings.scale(&frame, "V").unwrap().as_ref(), Some(&scale));
            }
            assert_eq!(settings.scale(&Stats::default(), "V").unwrap(), None);
        }
    }

    // PV-FIELD-2.9
    #[test]
    fn restored_range_policy_survives_identical_initial_bounds() {
        let original = ColorScale::linear(1., 3.)
            .unwrap()
            .with_palette(Palette::Diverging)
            .with_opacity(0.65)
            .unwrap()
            .with_isolines(Some(0.5))
            .unwrap()
            .with_unit("V");
        let auto = ScaleSettings::automatic_like(&original);
        let manual = ScaleSettings::from_scale(&original);
        assert!(auto.is_automatic());
        assert!(!manual.is_automatic());
        let initial = stats(&[1., 3.]);
        assert_eq!(
            auto.scale(&initial, "V").unwrap(),
            manual.scale(&initial, "V").unwrap()
        );
        let other = stats(&[4., 9.]);
        let next = auto.scale(&other, "V").unwrap().unwrap();
        assert_eq!(next.range(), (4., 9.));
        assert_eq!(next.palette(), original.palette());
        assert_eq!(next.opacity(), original.opacity());
        assert_eq!(next.isolines(), original.isolines());
        assert_eq!(manual.scale(&other, "V").unwrap(), Some(original));
    }

    // PV-FIELD-2.10
    #[test]
    fn invalid_drafts_keep_the_previous_scale() {
        let data = stats(&[-1.0, 2.0]);
        let mut settings = ScaleSettings::default();
        let original = settings.scale(&data, "A").unwrap();
        let mut draft = Options {
            manual: true,
            low: Some(0.0),
            high: Some(10.0),
            mode: Mapping::Log,
            ..Options::default()
        };
        for mode in [
            Mapping::Log,
            Mapping::Cyclic { period: -1.0 },
            Mapping::Cyclic { period: 0.0 },
        ] {
            draft.mode = mode;
            assert!(settings.apply(draft.clone(), &data, true, false).is_err());
            assert_eq!(settings.scale(&data, "A").unwrap(), original);
        }
        draft.mode = Mapping::Linear;
        for (lo, hi) in [(1.0, 1.0), (2.0, 1.0), (f32::NAN, 0.0)] {
            draft.low = Some(lo);
            draft.high = Some(hi);
            assert!(settings.apply(draft.clone(), &data, true, false).is_err());
            assert_eq!(settings.scale(&data, "A").unwrap(), original);
        }
        draft.low = Some(-5.0);
        draft.high = Some(5.0);
        assert!(settings.apply(draft, &data, true, false).unwrap());
        assert_eq!(
            settings.scale(&data, "A").unwrap().unwrap().range(),
            (-5.0, 5.0)
        );
        assert!(
            settings
                .apply(Options::default(), &data, true, true)
                .unwrap()
        );
        assert_eq!(settings.scale(&data, "A").unwrap(), original);
    }
}
