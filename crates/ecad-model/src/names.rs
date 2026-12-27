//! Text for the variants of the model's enumerations: names that stay the same, for files and tools, and words for
//! people.

use crate::board::{LengthRuleKind, PadShape, ValueSource};
use crate::length::{SkipReason, TraceStructure};
use crate::{Severity, SourceFormat};

impl Severity {
    /// A stable name, the one in the serde form: `info`, `warning` or `error`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

impl SourceFormat {
    /// A stable name, the one in the serde form, such as `ki_cad`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KiCad => "ki_cad",
            Self::Altium => "altium",
            Self::Gerber => "gerber",
            Self::OdbPlusPlus => "odb_plus_plus",
            Self::OrCad => "orcad",
            Self::Eagle => "eagle",
            Self::Pads => "pads",
            Self::Other => "other",
        }
    }
}

impl ValueSource {
    /// A stable name, the one in the serde form, such as `datasheet`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Datasheet => "datasheet",
            Self::Estimate => "estimate",
            Self::Inferred => "inferred",
        }
    }
}

impl LengthRuleKind {
    /// A stable name, the one in the serde form, such as `matched`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Length => "length",
            Self::Matched => "matched",
            Self::Skew => "skew",
            Self::Delay => "delay",
        }
    }
}

impl SkipReason {
    /// A stable name, the one in the serde form: `power` or `too_many_pads`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Power => "power",
            Self::TooManyPads => "too_many_pads",
        }
    }
}

impl TraceStructure {
    /// A stable name, the one in the serde form: `microstrip` or `stripline`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Microstrip => "microstrip",
            Self::Stripline => "stripline",
        }
    }
}

impl PadShape {
    /// A stable name, the `kind` in the serde form, such as `round_rect`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Circle => "circle",
            Self::Rect => "rect",
            Self::Oval => "oval",
            Self::RoundRect { .. } => "round_rect",
            Self::Chamfered { .. } => "chamfered",
            Self::Octagon => "octagon",
            Self::Trapezoid { .. } => "trapezoid",
            Self::Custom { .. } => "custom",
        }
    }

    /// The word for people, such as `Rounded`.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Circle => "Circle",
            Self::Rect => "Rectangle",
            Self::Oval => "Oval",
            Self::RoundRect { .. } => "Rounded",
            Self::Chamfered { .. } => "Chamfered",
            Self::Octagon => "Octagon",
            Self::Trapezoid { .. } => "Trapezoid",
            Self::Custom { .. } => "Custom",
        }
    }
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;
    use crate::board::Ipc4761;
    use crate::geometry::Size;

    fn name(value: &impl serde::Serialize) -> String {
        let json = serde_json::to_value(value).unwrap();
        let kind = json.get("kind").unwrap_or(&json);
        kind.as_str().unwrap().to_owned()
    }

    #[test]
    fn names_are_those_of_the_serde_form() {
        // PV-JSON-1.7
        for v in [Severity::Info, Severity::Warning, Severity::Error] {
            assert_eq!(v.as_str(), name(&v));
        }
        for v in [
            SourceFormat::KiCad,
            SourceFormat::Altium,
            SourceFormat::Gerber,
            SourceFormat::OdbPlusPlus,
            SourceFormat::OrCad,
            SourceFormat::Eagle,
            SourceFormat::Pads,
            SourceFormat::Other,
        ] {
            assert_eq!(v.as_str(), name(&v));
        }
        for v in [
            ValueSource::File,
            ValueSource::Datasheet,
            ValueSource::Estimate,
            ValueSource::Inferred,
        ] {
            assert_eq!(v.as_str(), name(&v));
        }
        for v in [
            LengthRuleKind::Length,
            LengthRuleKind::Matched,
            LengthRuleKind::Skew,
            LengthRuleKind::Delay,
        ] {
            assert_eq!(v.as_str(), name(&v));
        }
        for v in [SkipReason::Power, SkipReason::TooManyPads] {
            assert_eq!(v.as_str(), name(&v));
        }
        for v in Ipc4761::ALL {
            assert_eq!(v.name(), name(&v));
        }
        for v in [TraceStructure::Microstrip, TraceStructure::Stripline] {
            assert_eq!(v.as_str(), name(&v));
        }
    }

    #[test]
    fn every_pad_shape_has_a_name_and_a_word_of_its_own() {
        // PV-JSON-1.7
        let shapes = [
            PadShape::Circle,
            PadShape::Rect,
            PadShape::Oval,
            PadShape::RoundRect { corner_radius: 1 },
            PadShape::Chamfered {
                chamfer: 1,
                corners: [true; 4],
                corner_radius: 0,
            },
            PadShape::Octagon,
            PadShape::Trapezoid {
                delta: Size::new(1, 0),
            },
            PadShape::Custom {
                polygons: Vec::new(),
            },
        ];
        let mut words = std::collections::BTreeSet::new();
        for shape in &shapes {
            assert_eq!(shape.as_str(), name(shape));
            words.insert(shape.label());
        }
        assert_eq!(words.len(), shapes.len());
    }
}
