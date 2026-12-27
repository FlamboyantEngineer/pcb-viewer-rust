//! What is wrong with a stack-up, and what a change of one brings.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::{MOST_COPPER, Stackup, coating};
use crate::Severity;
use crate::geometry::Coord;
use crate::layer::{StackEntry, StackMaterial};

/// The largest thickness that is usual for one layer. What is thicker often comes from a mix-up of units.
const THICKEST: Coord = 10_000_000;

/// What is wrong with a stack-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum StackIssueKind {
    /// A layer that has to be thick is not.
    NoThickness,
    /// A layer is thicker than 10 mm.
    TooThick,
    /// The permittivity is below that of vacuum or far too high.
    Permittivity,
    /// The loss tangent is not between 0 and 1.
    LossTangent,
    /// A figure of the material is not a finite number.
    NotANumber,
    /// A coating is between copper layers.
    CoatingInside,
    /// Nothing insulates a copper layer from the one above it.
    NotInsulated,
    /// There is no copper layer.
    NoCopper,
    /// There are more copper layers than can be numbered, or than a file format has.
    TooManyCopper,
    /// The number of copper layers is odd.
    OddCopper,
    /// The build is not the same from the top as from the bottom.
    NotSymmetric,
    /// A layer says it was one that the board does not have.
    UnknownLayer,
    /// Two layers say they were the same one.
    ListedTwice,
    /// A layer turned from copper into something else, or back.
    CopperChanged,
    /// Another copper layer is on top or at the bottom than before.
    OuterMoved,
}

impl StackIssueKind {
    /// A stable name, the one in the serde form, such as `not_insulated`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoThickness => "no_thickness",
            Self::TooThick => "too_thick",
            Self::Permittivity => "permittivity",
            Self::LossTangent => "loss_tangent",
            Self::NotANumber => "not_a_number",
            Self::CoatingInside => "coating_inside",
            Self::NotInsulated => "not_insulated",
            Self::NoCopper => "no_copper",
            Self::TooManyCopper => "too_many_copper",
            Self::OddCopper => "odd_copper",
            Self::NotSymmetric => "not_symmetric",
            Self::UnknownLayer => "unknown_layer",
            Self::ListedTwice => "listed_twice",
            Self::CopperChanged => "copper_changed",
            Self::OuterMoved => "outer_moved",
        }
    }
}

/// Something about a stack-up that is wrong or worth a look.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct StackIssue {
    /// What is wrong, for a program.
    pub kind: StackIssueKind,
    /// An error cannot be built or written like this. A warning only deserves a look.
    pub severity: Severity,
    /// The layer, by index.
    pub layer: Option<usize>,
    /// What it is, for people.
    pub text: String,
}

impl StackIssue {
    pub(super) fn error(kind: StackIssueKind, layer: Option<usize>, text: String) -> Self {
        Self {
            kind,
            severity: Severity::Error,
            layer,
            text,
        }
    }

    fn warning(kind: StackIssueKind, layer: Option<usize>, text: String) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(kind, layer, text)
        }
    }

    pub(super) fn too_many_copper(count: usize, most: usize) -> Self {
        let text = format!("{count} copper layers are more than {most}");
        Self::error(StackIssueKind::TooManyCopper, None, text)
    }
}

impl Stackup {
    /// What to call a layer in a sentence.
    fn called(&self, at: usize) -> String {
        let name = self.layers.get(at).map(|l| &l.entry.name);
        let name = name.filter(|n| !n.is_empty()).cloned();
        name.unwrap_or_else(|| format!("Layer {}", at + 1))
    }

    /// Looks for what cannot be built and for what is unusual.
    pub fn issues(&self) -> Vec<StackIssue> {
        let mut out = Vec::new();
        for (i, layer) in self.layers.iter().enumerate() {
            self.look_at(i, &layer.entry, &mut out);
        }
        let copper = self.copper();
        for pair in copper.windows(2) {
            let between = &self.layers[pair[0] + 1..pair[1]];
            let insulated = between.iter().any(|l| {
                l.entry.material.structural() && l.entry.material != StackMaterial::Copper
            });
            if !insulated {
                let (above, below) = (self.called(pair[0]), self.called(pair[1]));
                out.push(StackIssue::error(
                    StackIssueKind::NotInsulated,
                    Some(pair[1]),
                    format!("Nothing insulates {above} from {below}"),
                ));
            }
        }
        match copper.len() {
            0 => out.push(StackIssue::error(
                StackIssueKind::NoCopper,
                None,
                "There is no copper layer".to_owned(),
            )),
            1 => {}
            n if n > MOST_COPPER => out.push(StackIssue::too_many_copper(n, MOST_COPPER)),
            n if n % 2 == 1 => out.push(StackIssue::warning(
                StackIssueKind::OddCopper,
                None,
                format!("{n} copper layers are an odd number"),
            )),
            _ => {}
        }
        if copper.len() > 2 && !self.symmetric() {
            let text = "The build is not symmetric about its middle, so the board can warp";
            out.push(StackIssue::warning(
                StackIssueKind::NotSymmetric,
                None,
                text.to_owned(),
            ));
        }
        out
    }

    /// Adds what is wrong with the layer at `i` alone.
    fn look_at(&self, i: usize, e: &StackEntry, out: &mut Vec<StackIssue>) {
        let name = self.called(i);
        let mut error = |kind, text: String| {
            out.push(StackIssue::error(kind, Some(i), format!("{name}{text}")));
        };
        if e.thickness < 0 || (e.material.structural() && e.thickness == 0) {
            error(StackIssueKind::NoThickness, " needs a thickness".to_owned());
        }
        let er = e.dielectric_constant;
        if er.is_some_and(|v| !(1.0..=1000.0).contains(&v)) {
            let text = ": a permittivity is at least 1".to_owned();
            error(StackIssueKind::Permittivity, text);
        }
        if e.loss_tangent.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
            let text = ": a loss tangent is between 0 and 1".to_owned();
            error(StackIssueKind::LossTangent, text);
        }
        let mut figures = e.properties.figures().into_iter();
        if figures.any(|(_, v, _)| !v.is_finite()) {
            let text = " has a figure that is not a number".to_owned();
            error(StackIssueKind::NotANumber, text);
        }
        if coating(e.material)
            && let Some((first, last)) = self.outer()
            && (first..=last).contains(&i)
        {
            let text = " is a coating between copper layers".to_owned();
            error(StackIssueKind::CoatingInside, text);
        }
        if e.thickness > THICKEST {
            out.push(StackIssue::warning(
                StackIssueKind::TooThick,
                Some(i),
                format!("{name} is thicker than 10 mm"),
            ));
        }
    }

    /// The layers that `issue` is about, each by its `place`. `None` when one of them has none.
    fn places(
        &self,
        issue: &StackIssue,
        place: impl Fn(usize) -> Option<usize>,
    ) -> Option<Vec<usize>> {
        let Some(at) = issue.layer else {
            return Some(Vec::new());
        };
        let mut out = vec![place(at)?];
        if issue.kind == StackIssueKind::NotInsulated {
            out.push(place(self.copper().into_iter().rfind(|i| *i < at)?)?);
        }
        Some(out)
    }

    /// Whether `self` can take the place of `old`, the stack-up of the same board as it is now. Errors that `old` has
    /// already, on the same layers, are none of the change.
    ///
    /// # Errors
    /// What the change breaks.
    pub fn check_change(&self, old: &Stackup) -> Result<(), Vec<StackIssue>> {
        let errors = |s: &Stackup| -> Vec<StackIssue> {
            let issues = s.issues().into_iter();
            issues.filter(|i| i.severity == Severity::Error).collect()
        };
        let known: Vec<_> = errors(old)
            .into_iter()
            .map(|i| (i.kind, old.places(&i, Some)))
            .collect();
        let was = |i: usize| self.layers.get(i)?.was;
        let mut out = errors(self);
        out.retain(|i| {
            // An error on a layer that was added is new whatever the board had before.
            let places = self.places(i, was);
            places.is_none() || !known.contains(&(i.kind, places))
        });
        let mut seen = std::collections::BTreeSet::new();
        for (at, layer) in self.layers.iter().enumerate() {
            let Some(was) = layer.was else { continue };
            let mut error = |kind, text| out.push(StackIssue::error(kind, Some(at), text));
            let Some(before) = old.layers.get(was) else {
                let text = format!("The board has no layer {was}");
                error(StackIssueKind::UnknownLayer, text);
                continue;
            };
            let name = old.called(was);
            if !seen.insert(was) {
                let text = format!("{name} is listed twice");
                error(StackIssueKind::ListedTwice, text);
            }
            let copper = |e: &StackEntry| e.material == StackMaterial::Copper;
            if copper(&before.entry) != copper(&layer.entry) {
                let text = format!(
                    "{name} cannot turn from copper into something else or back: add a new layer"
                );
                error(StackIssueKind::CopperChanged, text);
            }
        }
        // The top and the bottom have fixed numbers in every tool, and pads belong to them.
        let ends = |s: &Stackup| {
            let ends = s.outer();
            ends.map(|(a, b)| (s.layers[a].was, s.layers[b].was))
        };
        if ends(self) != ends(old) {
            let text = "The top and the bottom copper layer have to stay the outer ones";
            let kind = StackIssueKind::OuterMoved;
            out.push(StackIssue::error(kind, None, text.to_owned()));
        }
        if out.is_empty() { Ok(()) } else { Err(out) }
    }
}
