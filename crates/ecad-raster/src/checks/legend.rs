//! The colours of the check pictures and what each means.

use std::fmt;

use super::Request;
use crate::HEAT_LEGEND;

/// Red, green and blue.
type Rgb = [u8; 3];

/// Colours of the check pictures, by default for a dark ground. Margins and distances are
/// painted in the colours of [`HEAT_LEGEND`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase", default))]
pub struct CheckColors {
    /// Around the board.
    pub background: Rgb,
    /// Around the board where a distance to its edge is shown, and around the masks of a
    /// comparison.
    pub outside: Rgb,
    /// The bare board.
    pub board: Rgb,
    /// The reference plane.
    pub plane: Rgb,
    /// Copper that the check is not about.
    pub other_copper: Rgb,
    /// Pads, vias and pours of the signal nets.
    pub own_copper: Rgb,
    /// Trace without plane under it.
    pub uncovered: Rgb,
    /// Rings on splits of the plane.
    pub split: Rgb,
    /// Rings on holes in the plane.
    pub void: Rgb,
    /// Rings on layer changes and their return vias.
    pub stitch: Rgb,
    /// Copper of the upper layer, or what only mask A has.
    pub first: Rgb,
    /// Copper of the lower layer, or what only mask B has.
    pub second: Rgb,
    /// What both have.
    pub both: Rgb,
    /// Copper of the upper layer whose net was not asked for.
    pub first_other: Rgb,
    /// Copper of the lower layer whose net was not asked for.
    pub second_other: Rgb,
    /// Copper where none should be.
    pub hit: Rgb,
    /// Courtyards and the outlines of keep-outs.
    pub outline: Rgb,
    /// The areas of keep-outs.
    pub keepout: Rgb,
}

impl Default for CheckColors {
    fn default() -> Self {
        Self {
            background: [16, 20, 24],
            outside: [0, 0, 0],
            board: [30, 38, 34],
            plane: [78, 84, 92],
            other_copper: [46, 50, 56],
            own_copper: [160, 166, 172],
            uncovered: [255, 0, 255],
            split: [255, 255, 255],
            void: [255, 230, 0],
            stitch: [0, 230, 255],
            first: [200, 60, 60],
            second: [60, 110, 220],
            both: [255, 255, 255],
            first_other: [100, 30, 30],
            second_other: [30, 55, 110],
            hit: [255, 40, 40],
            outline: [240, 220, 60],
            keepout: [70, 60, 20],
        }
    }
}

/// What a colour of a check picture stands for. Its text is a few words in English.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
#[non_exhaustive]
pub enum Meaning {
    /// Half of a trace whose plane ends at its edge: the start of the heat scale.
    NoMargin,
    /// Half of a trace whose plane reaches `heat_scale_mm` past it or more: the end of the scale.
    FullMargin,
    /// Trace without plane under it.
    Uncovered,
    /// Split of the plane.
    Split,
    /// Hole in the plane.
    Void,
    /// Layer change and its return via.
    LayerChange,
    /// Reference plane.
    ReferencePlane,
    /// Copper of the upper layer.
    UpperCopper,
    /// Copper of the lower layer.
    LowerCopper,
    /// Copper over copper of another net.
    CoupledCopper,
    /// Copper of the upper layer whose net was not asked for.
    OtherUpperCopper,
    /// Copper of the lower layer whose net was not asked for.
    OtherLowerCopper,
    /// Copper at the board edge: the start of the heat scale.
    AtEdge,
    /// Copper `heat_scale_mm` or more from the board edge: the end of the scale.
    FarFromEdge,
    /// Bare board.
    BareBoard,
    /// Outside the board.
    OutsideBoard,
    /// Courtyard.
    Courtyard,
    /// Copper under a courtyard.
    CopperUnderCourtyard,
    /// Keep-out.
    KeepOut,
    /// Copper that a keep-out forbids.
    ForbiddenCopper,
    /// Copper that is no finding.
    OtherCopper,
    /// Only in mask A.
    OnlyA,
    /// Only in mask B.
    OnlyB,
    /// In both masks.
    Both,
}

impl fmt::Display for Meaning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoMargin => "trace side without margin",
            Self::FullMargin => "trace side with the margin of the heat scale or more",
            Self::Uncovered => "uncovered trace",
            Self::Split => "split",
            Self::Void => "void",
            Self::LayerChange => "layer change and its return via",
            Self::ReferencePlane => "reference plane",
            Self::UpperCopper => "upper copper",
            Self::LowerCopper => "lower copper",
            Self::CoupledCopper => "coupled copper",
            Self::OtherUpperCopper => "upper copper of other nets",
            Self::OtherLowerCopper => "lower copper of other nets",
            Self::AtEdge => "copper at the board edge",
            Self::FarFromEdge => "copper the heat scale or more from the board edge",
            Self::BareBoard => "bare board",
            Self::OutsideBoard => "outside the board",
            Self::Courtyard => "courtyard",
            Self::CopperUnderCourtyard => "copper found under a courtyard",
            Self::KeepOut => "keep-out",
            Self::ForbiddenCopper => "copper a keep-out forbids",
            Self::OtherCopper => "other copper",
            Self::OnlyA => "only A",
            Self::OnlyB => "only B",
            Self::Both => "both",
        })
    }
}

/// One colour of a check picture. As text it is the meaning and the colour: `only A #c83c3c`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct LegendEntry {
    /// The colour, red, green and blue.
    pub color: Rgb,
    /// What it stands for.
    pub meaning: Meaning,
}

impl fmt::Display for LegendEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.color;
        write!(f, "{} #{r:02x}{g:02x}{b:02x}", self.meaning)
    }
}

/// What the colours of the pictures of `request` stand for. Between the two ends of a heat scale
/// the picture has the colours of [`HEAT_LEGEND`].
pub(super) fn legend(request: &Request, colors: &CheckColors) -> Vec<LegendEntry> {
    let [(_, near), .., (_, far)] = HEAT_LEGEND;
    let c = colors;
    let mut entries = match request {
        Request::ReturnPath(_) => vec![
            (near, Meaning::NoMargin),
            (far, Meaning::FullMargin),
            (c.uncovered, Meaning::Uncovered),
            (c.split, Meaning::Split),
            (c.void, Meaning::Void),
            (c.stitch, Meaning::LayerChange),
            (c.plane, Meaning::ReferencePlane),
        ],
        Request::Crosstalk(_) => vec![
            (c.first, Meaning::UpperCopper),
            (c.second, Meaning::LowerCopper),
            (c.both, Meaning::CoupledCopper),
        ],
        Request::Edge(_) => vec![
            (near, Meaning::AtEdge),
            (far, Meaning::FarFromEdge),
            (c.board, Meaning::BareBoard),
            (c.outside, Meaning::OutsideBoard),
        ],
        Request::Courtyards(_) => vec![
            (c.outline, Meaning::Courtyard),
            (c.hit, Meaning::CopperUnderCourtyard),
            (c.other_copper, Meaning::OtherCopper),
        ],
        Request::Keepouts(_) => vec![
            (c.outline, Meaning::KeepOut),
            (c.hit, Meaning::ForbiddenCopper),
            (c.other_copper, Meaning::OtherCopper),
        ],
        Request::Compare(_) => vec![
            (c.first, Meaning::OnlyA),
            (c.second, Meaning::OnlyB),
            (c.both, Meaning::Both),
        ],
    };
    if matches!(request, Request::Crosstalk(r) if r.nets.is_some()) {
        entries.extend([
            (c.first_other, Meaning::OtherUpperCopper),
            (c.second_other, Meaning::OtherLowerCopper),
        ]);
    }
    let entry = |(color, meaning)| LegendEntry { color, meaning };
    entries.into_iter().map(entry).collect()
}
