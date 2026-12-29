//! All detailed statistics of a board together, and their options.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::{Measurements, StatisticsOptions};
use crate::Board;

/// What [`DetailedStatistics`] looks for, and how finely.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct DetailOptions {
    /// The step between two samples along a boundary, millimetres. The narrowest places are found between samples too.
    /// The default is 0.1, also for a value that is not above 0.
    pub sample_mm: f64,
    /// Widths and gaps above this are not measured, millimetres. One of exactly this is. The default is 5, also for a
    /// value that is not above 0.
    pub reach_mm: f64,
    /// The sides of the square windows for local values, millimetres. The defaults are 5 and 25.
    pub windows_mm: Vec<f64>,
    /// A window counts when the board fills at least this share of it, percent. The default is 25.
    pub window_board_percent: f64,
    /// Where the intervals for widths, gaps and rings start, micrometres.
    pub width_intervals_um: Vec<f64>,
    /// Where the intervals for the pitch of pads start, millimetres.
    pub pitch_intervals_mm: Vec<f64>,
    /// How far apart the centres of two successive vias of a staggered chain may be, millimetres. Vias that copper joins
    /// further away are routing, not a chain. The default is 1.
    pub stagger_reach_mm: f64,
    /// Whether a material without a stated density gets the published one of
    /// [`StackEntry::known_material`](crate::layer::StackEntry::known_material). Such a mass is an estimate and is marked as
    /// one. The default is `false`. A surface finish has the density of its kind in any case.
    pub typical_materials: bool,
    /// Whether a surface finish without a thickness gets the usual one of its kind,
    /// [`SurfaceFinish::nominal_thickness`](crate::stackup::SurfaceFinish::nominal_thickness). It is a rough figure, and
    /// totals with it are assumed. The default is `false`.
    pub nominal_finish_thickness: bool,
}

impl Default for DetailOptions {
    fn default() -> Self {
        Self {
            sample_mm: 0.1,
            reach_mm: 5.0,
            windows_mm: vec![5.0, 25.0],
            window_board_percent: 25.0,
            width_intervals_um: vec![
                0.0, 50.0, 75.0, 100.0, 125.0, 150.0, 200.0, 250.0, 300.0, 400.0, 500.0, 1000.0,
                2000.0,
            ],
            pitch_intervals_mm: vec![0.0, 0.3, 0.4, 0.5, 0.65, 0.8, 1.0, 1.27, 2.0, 2.54, 5.0],
            stagger_reach_mm: 1.0,
            typical_materials: false,
            nominal_finish_thickness: false,
        }
    }
}

impl DetailOptions {
    /// [`sample_mm`](Self::sample_mm), at least a micrometre. The default stands for a value that is not above 0.
    pub(super) fn sample(&self) -> f64 {
        let usable = Some(self.sample_mm).filter(|s| s.is_finite() && *s > 0.0);
        usable.unwrap_or(0.1).max(1e-3)
    }

    /// [`reach_mm`](Self::reach_mm), at most a metre. The default stands for a value that is not above 0.
    pub(super) fn stated_reach(&self) -> f64 {
        let usable = Some(self.reach_mm).filter(|r| *r > 0.0);
        usable.unwrap_or(5.0).min(1000.0)
    }

    /// How far to search: 0.25 µm beyond the reach, or a millionth of it. The corners of the areas of a board of half a
    /// metre are rounded to as much, and that must not decide whether a value of exactly the reach is found.
    pub(super) fn reach(&self) -> f64 {
        let reach = self.stated_reach();
        reach + (reach * 1e-6).max(2.5e-4)
    }
}

/// Everything beyond [`BoardStatistics`](super::BoardStatistics). To measure only some of it, make a [`Measurements`] and
/// call the method of the same name.
///
/// What the source does not tell is `None`, and the notes of each part say why.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct DetailedStatistics {
    /// The outline of the board: sizes, contours, corners, necks and centre.
    pub profile: super::profile::ProfileStatistics,
    /// How the copper of each layer is spread over pieces, and how long its boundary is.
    pub copper: super::copper::CopperStatistics,
    /// Local copper coverage and the balance of opposing layers.
    pub density: super::density::DensityStatistics,
    /// Holes, slots and vias: kinds, sizes, depths, walls and spacing.
    pub drilling: super::drilling::DrillingStatistics,
    /// Widths of conductors and copper, and clearances.
    pub conductors: super::conductors::ConductorStatistics,
    /// Annular rings and antipads.
    pub rings: super::rings::RingStatistics,
    /// How vias are closed, and vias in pads.
    pub protection: super::protection::ProtectionStatistics,
    /// Openings and webs of the solder mask.
    pub mask: super::mask::MaskStatistics,
    /// The silkscreen: strokes, texts, clearances and overlaps.
    pub legend: super::legend::LegendStatistics,
    /// Thickness, symmetry and data of the stack-up.
    pub construction: super::construction::ConstructionStatistics,
    /// Via spans, stacked and staggered vias.
    pub spans: super::spans::ViaSpanStatistics,
    /// Material quantities, mass, inertia and heat capacity.
    pub mass: super::mass::MassStatistics,
    /// Copper, lengths and test access of each net.
    pub networks: super::networks::NetworkStatistics,
    /// Pads by kind, shape and size, and their pitch.
    pub pads: super::pads::PadStatistics,
    /// Openings of the paste stencil and what they cover.
    pub paste: super::paste::PasteStatistics,
}

impl DetailedStatistics {
    /// The detailed statistics of a finished board.
    pub fn of(board: &Board) -> Self {
        Measurements::new(board, &StatisticsOptions::default()).details(&DetailOptions::default())
    }
}

impl Measurements<'_> {
    /// All detailed statistics.
    pub fn details(&self, options: &DetailOptions) -> DetailedStatistics {
        DetailedStatistics {
            profile: self.profile(options),
            copper: self.copper(options),
            density: self.density(options),
            drilling: self.drilling(options),
            conductors: self.conductors(options),
            rings: self.rings(options),
            protection: self.protection(options),
            mask: self.mask(options),
            legend: self.legend(options),
            construction: self.construction(options),
            spans: self.spans(options),
            mass: self.mass(options),
            networks: self.networks(options),
            pads: self.pads(options),
            paste: self.paste(options),
        }
    }

    /// The outline of the board: sizes, contours, corners, necks and centre.
    pub fn profile(&self, options: &DetailOptions) -> super::profile::ProfileStatistics {
        super::profile::ProfileStatistics::of(self, options)
    }

    /// How the copper of each layer is spread over pieces, and how long its boundary is.
    pub fn copper(&self, options: &DetailOptions) -> super::copper::CopperStatistics {
        super::copper::CopperStatistics::of(self, options)
    }

    /// Local copper coverage and the balance of opposing layers.
    pub fn density(&self, options: &DetailOptions) -> super::density::DensityStatistics {
        super::density::DensityStatistics::of(self, options)
    }

    /// Holes, slots and vias: kinds, sizes, depths, walls and spacing.
    pub fn drilling(&self, options: &DetailOptions) -> super::drilling::DrillingStatistics {
        super::drilling::DrillingStatistics::of(self, options)
    }

    /// Widths of conductors and copper, and clearances.
    pub fn conductors(&self, options: &DetailOptions) -> super::conductors::ConductorStatistics {
        super::conductors::ConductorStatistics::of(self, options)
    }

    /// Annular rings and antipads.
    pub fn rings(&self, options: &DetailOptions) -> super::rings::RingStatistics {
        super::rings::RingStatistics::of(self, options)
    }

    /// How vias are closed, and vias in pads.
    pub fn protection(&self, options: &DetailOptions) -> super::protection::ProtectionStatistics {
        super::protection::ProtectionStatistics::of(self, options)
    }

    /// Openings and webs of the solder mask.
    pub fn mask(&self, options: &DetailOptions) -> super::mask::MaskStatistics {
        super::mask::MaskStatistics::of(self, options)
    }

    /// The silkscreen: strokes, texts, clearances and overlaps.
    pub fn legend(&self, options: &DetailOptions) -> super::legend::LegendStatistics {
        super::legend::LegendStatistics::of(self, options)
    }

    /// Thickness, symmetry and data of the stack-up.
    pub fn construction(
        &self,
        options: &DetailOptions,
    ) -> super::construction::ConstructionStatistics {
        super::construction::ConstructionStatistics::of(self, options)
    }

    /// Via spans, stacked and staggered vias.
    pub fn spans(&self, options: &DetailOptions) -> super::spans::ViaSpanStatistics {
        super::spans::ViaSpanStatistics::of(self, options)
    }

    /// Material quantities, mass, inertia and heat capacity.
    pub fn mass(&self, options: &DetailOptions) -> super::mass::MassStatistics {
        super::mass::MassStatistics::of(self, options)
    }

    /// Copper, lengths and test access of each net.
    pub fn networks(&self, options: &DetailOptions) -> super::networks::NetworkStatistics {
        super::networks::NetworkStatistics::of(self, options)
    }

    /// Pads by kind, shape and size, and their pitch.
    pub fn pads(&self, options: &DetailOptions) -> super::pads::PadStatistics {
        super::pads::PadStatistics::of(self, options)
    }

    /// Openings of the paste stencil and what they cover.
    pub fn paste(&self, options: &DetailOptions) -> super::paste::PasteStatistics {
        super::paste::PasteStatistics::of(self, options)
    }

    /// The paste on each face alone. That is what [`Self::paste`] says of it, for a small part of the work.
    pub fn paste_surfaces(&self) -> super::paste::PasteSurfaces {
        super::paste::PasteSurfaces::of(self)
    }
}
