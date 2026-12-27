//! The impedance of tracks and differential pairs, from the stack-up, and the sizes for a wanted impedance.
//!
//! [`CrossSection::new`] takes the layers around one copper layer. [`CrossSection::impedance`] solves the electric
//! field around the tracks (`field`), so one method covers microstrip with solder mask, stripline off the middle,
//! several dielectrics on top of each other, and ground copper beside the track. Tracks are rectangles, losses do not
//! count, and the permittivity is that of the stack-up at every frequency.

mod field;

use std::fmt;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::board::Board;
use crate::geometry::{Contour, Coord};
use crate::layer::{Layer, StackEntry, StackMaterial};
use crate::length::delay::{DEFAULT_DIELECTRIC_CONSTANT, VACUUM_PS_PER_NM};
use crate::stackup::{DielectricKind, Stackup};
use field::{Section, Strip};

/// Permittivity assumed for solder mask that the source gives none for, as KiCad.
pub const DEFAULT_MASK_CONSTANT: f64 = 3.3;
/// Thickness assumed for a copper layer that the source gives none for: 1 oz.
const DEFAULT_FOIL: Coord = 35_000;
/// The part of the board that the pours of a layer have to cover to make it a plane.
const PLANE_PART: f64 = 0.5;
/// How near a found size brings the impedance to the wanted one.
const CLOSE: f64 = 0.000_5;
/// Steps to find a size.
const STEPS: usize = 40;

/// Why there is no impedance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImpedanceError {
    /// The stack-up does not have the layer.
    NoLayer,
    /// There is no plane above or below the layer that the current can return in.
    NoPlane,
    /// There is no dielectric between the layer and its plane.
    NoDielectric,
    /// A width or a distance is not above 0, or is over 100 mm.
    Size,
    /// The wanted impedance is not a number above 0.
    Target,
    /// No size between the limits gives it. These are the impedances at the smallest and at the greatest size, in
    /// hundredths of an ohm.
    OutOfReach([i64; 2]),
}

impl fmt::Display for ImpedanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLayer => f.write_str("the stack-up does not have this copper layer"),
            Self::NoPlane => f.write_str("there is no plane above or below the layer"),
            Self::NoDielectric => {
                f.write_str("there is no dielectric between the layer and its plane")
            }
            Self::Size => f.write_str("a width or distance has to be above 0 and at most 100 mm"),
            Self::Target => f.write_str("the impedance has to be a number above 0"),
            Self::OutOfReach([a, b]) => {
                let [a, b] = [a, b].map(|v| *v as f64 / 100.0);
                write!(
                    f,
                    "the sizes that are allowed give {:.1} to {:.1} ohms",
                    a.min(b),
                    a.max(b)
                )
            }
        }
    }
}

impl std::error::Error for ImpedanceError {}

/// The sizes of a track or of both tracks of a pair, in nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Tracks {
    /// Width of each track.
    pub width: Coord,
    /// Space between the two tracks of a pair. `None` for a single track.
    pub gap: Option<Coord>,
    /// Space from the outer edges to ground copper on the same layer. `None` when there is none near.
    pub ground: Option<Coord>,
}

/// The result for one size.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Impedance {
    /// The impedance of a single track, or the differential impedance of a pair, in ohms.
    pub ohms: f64,
    /// The common-mode impedance of a pair, in ohms.
    pub common: Option<f64>,
    /// The permittivity that the signal sees; for a pair, the differential one.
    pub permittivity: f64,
    /// The delay, in picoseconds per millimetre.
    pub ps_per_mm: f64,
}

/// The layers around a copper layer, up to the planes above and below it.
#[derive(Debug, Clone, PartialEq)]
pub struct CrossSection {
    /// The planes that count: above and below the layer.
    pub planes: [Option<Layer>; 2],
    /// A thickness or a permittivity was missing in the stack-up, and a usual value stood in.
    pub assumed: bool,
    /// Thickness of the tracks, in micrometres like all that follows.
    thickness: f64,
    /// Between the layer and the plane on one side: distance from the layer and permittivity up to there.
    near: Vec<(f64, f64)>,
    /// The same on the other side. Without a plane there, it ends in air.
    far: Vec<(f64, f64)>,
    closed: bool,
    /// Beside the tracks.
    fill: f64,
    /// Thickness and permittivity of the solder mask over tracks on the outside.
    mask: Option<(f64, f64)>,
}

fn micrometres(v: Coord) -> f64 {
    v as f64 / 1_000.0
}

/// Dielectrics from a copper layer outwards.
struct Side {
    slabs: Vec<(f64, f64)>,
    plane: Option<Layer>,
    prepreg: bool,
    mask: Option<(f64, f64)>,
    assumed: bool,
}

impl Side {
    fn read<'a>(rows: impl Iterator<Item = &'a StackEntry>, planes: &[Layer]) -> Self {
        let mut side = Self {
            slabs: Vec::new(),
            plane: None,
            prepreg: false,
            mask: None,
            assumed: false,
        };
        let mut depth = 0.0;
        for row in rows {
            let thickness = micrometres(row.thickness.max(0));
            let known = row
                .dielectric_constant
                .filter(|v| (1.0..=1000.0).contains(v));
            match row.material {
                StackMaterial::Copper => {
                    if let Some(layer) = row.layer.filter(|layer| planes.contains(layer)) {
                        side.plane = Some(layer);
                        break;
                    }
                    // Tracks of another layer: the dielectric goes on around them.
                    if let Some(last) = side.slabs.last_mut() {
                        depth += thickness;
                        last.0 = depth;
                    }
                }
                StackMaterial::Dielectric | StackMaterial::Adhesive | StackMaterial::Stiffener => {
                    if thickness <= 0.0 {
                        continue;
                    }
                    if side.slabs.is_empty() {
                        side.prepreg = row.kind == Some(DielectricKind::Prepreg);
                    }
                    side.assumed |= known.is_none();
                    depth += thickness;
                    side.slabs
                        .push((depth, known.unwrap_or(DEFAULT_DIELECTRIC_CONSTANT)));
                }
                StackMaterial::SolderMask | StackMaterial::Coverlay => {
                    if thickness <= 0.0 {
                        continue;
                    }
                    side.assumed |= known.is_none();
                    let constant = known.unwrap_or(DEFAULT_MASK_CONSTANT);
                    if side.slabs.is_empty() {
                        side.mask = Some((thickness, constant));
                        break;
                    }
                    depth += thickness;
                    side.slabs.push((depth, constant));
                }
                StackMaterial::Silkscreen | StackMaterial::SolderPaste => {}
            }
        }
        side
    }
}

impl CrossSection {
    /// The layers around `layer`. `planes` are the layers that the current can return in, such as
    /// [`Board::plane_layers`]; the nearest on each side counts.
    ///
    /// # Errors
    ///
    /// When the stack-up does not have the layer, or no plane with a dielectric between.
    pub fn new(stack: &Stackup, layer: Layer, planes: &[Layer]) -> Result<Self, ImpedanceError> {
        let rows: Vec<&StackEntry> = stack.layers.iter().map(|l| &l.entry).collect();
        let foil =
            |row: &&StackEntry| row.material == StackMaterial::Copper && row.layer == Some(layer);
        let at = rows.iter().position(foil).ok_or(ImpedanceError::NoLayer)?;
        let above = Side::read(rows[..at].iter().rev().copied(), planes);
        let below = Side::read(rows[at + 1..].iter().copied(), planes);
        let planes = [above.plane, below.plane];
        let own = rows[at].thickness;
        let assumed = stack.assumed || own <= 0 || above.assumed || below.assumed;
        // The side with a plane is below in the calculation.
        let (near, far) = if below.plane.is_some() {
            (below, above)
        } else {
            (above, below)
        };
        if near.plane.is_none() {
            return Err(ImpedanceError::NoPlane);
        }
        let closed = far.plane.is_some();
        let (Some(first), true) = (near.slabs.first(), !closed || !far.slabs.is_empty()) else {
            return Err(ImpedanceError::NoDielectric);
        };
        // Prepreg flows between the tracks, a core does not.
        let fill = match far.slabs.first() {
            Some(other) if near.prepreg == far.prepreg => f64::midpoint(first.1, other.1),
            Some(other) if far.prepreg => other.1,
            Some(_) => first.1,
            None => 1.0,
        };
        Ok(Self {
            planes,
            assumed,
            thickness: micrometres(if own > 0 { own } else { DEFAULT_FOIL }),
            near: near.slabs,
            far: far.slabs,
            closed,
            fill,
            mask: far.mask,
        })
    }

    /// Whether the layer has a plane on both sides.
    pub fn is_stripline(&self) -> bool {
        self.closed
    }

    /// The distance to the nearest plane, in nanometres.
    pub fn height(&self) -> Coord {
        let end = |slabs: &[(f64, f64)]| slabs.last().map_or(f64::INFINITY, |slab| slab.0);
        let far = if self.closed {
            end(&self.far)
        } else {
            f64::INFINITY
        };
        (end(&self.near).min(far) * 1_000.0).round() as Coord
    }

    /// The impedance of tracks on this layer.
    ///
    /// # Errors
    ///
    /// [`ImpedanceError::Size`] for a width or a distance that is not above 0 or over 100 mm.
    pub fn impedance(&self, tracks: &Tracks) -> Result<Impedance, ImpedanceError> {
        let sizes = [Some(tracks.width), tracks.gap, tracks.ground];
        if sizes
            .into_iter()
            .flatten()
            .any(|v| !(1..=100_000_000).contains(&v))
        {
            return Err(ImpedanceError::Size);
        }
        let width = micrometres(tracks.width);
        let inner = tracks
            .gap
            .map_or(-width / 2.0, |gap| micrometres(gap) / 2.0);
        let mut strips = vec![Strip {
            from: inner,
            to: inner + width,
            ground: false,
        }];
        if let Some(ground) = tracks.ground {
            let from = inner + width + micrometres(ground);
            strips.push(Strip {
                from,
                to: from + 10.0 * (width + micrometres(self.height())),
                ground: true,
            });
        }
        // A single track is cut in the middle, so half of it is in the section.
        let share = if tracks.gap.is_some() { 1.0 } else { 2.0 };
        let solve = |wall: bool| {
            let mut found = self.section(&strips, wall);
            found.filled *= share;
            found.empty *= share;
            found
        };
        let main = solve(tracks.gap.is_some());
        let permittivity = main.permittivity();
        Ok(Impedance {
            ohms: main.ohms() * if tracks.gap.is_some() { 2.0 } else { 1.0 },
            common: tracks.gap.map(|_| solve(false).ohms() / 2.0),
            permittivity,
            ps_per_mm: permittivity.sqrt() * VACUUM_PS_PER_NM * 1e6,
        })
    }

    fn section(&self, strips: &[Strip], wall: bool) -> field::Capacitance {
        let thickness = self.thickness;
        let bottom = -self.near.last().map_or(0.0, |slab| slab.0);
        let top = self.far.last().map_or(0.0, |slab| slab.0) + thickness;
        let mut levels: Vec<f64> = self.near.iter().map(|slab| -slab.0).collect();
        levels.extend(self.far.iter().map(|slab| slab.0 + thickness));
        let mut sides = Vec::new();
        if let Some((mask, _)) = self.mask {
            levels.extend([mask, mask + thickness]);
            sides.extend(strips.iter().flat_map(|s| [s.from - mask, s.to + mask]));
        }
        let within = |slabs: &[(f64, f64)], depth: f64| {
            slabs.iter().find(|slab| depth < slab.0).map(|slab| slab.1)
        };
        let permittivity = |x: f64, y: f64| {
            if y < 0.0 {
                return within(&self.near, -y).unwrap_or(1.0);
            }
            if let Some((mask, constant)) = self.mask {
                let over = |s: &Strip| s.from - mask < x && x < s.to + mask;
                let covered = y < mask || y < mask + thickness && strips.iter().any(over);
                return if covered { constant } else { 1.0 };
            }
            if y < thickness {
                return self.fill;
            }
            within(&self.far, y - thickness).unwrap_or(1.0)
        };
        Section {
            strips,
            thickness,
            bottom,
            top: self.closed.then_some(top),
            levels: &levels,
            sides: &sides,
            permittivity: &permittivity,
            wall,
        }
        .capacitance()
    }

    /// The width between `least` and `most` that gives `ohms`, with the distances of `tracks`. Its width does not
    /// matter.
    ///
    /// # Errors
    ///
    /// [`ImpedanceError::OutOfReach`] when no width between the two does, and those of [`impedance`](Self::impedance).
    pub fn width_for(
        &self,
        ohms: f64,
        tracks: &Tracks,
        [least, most]: [Coord; 2],
    ) -> Result<Coord, ImpedanceError> {
        self.size_for(ohms, [least, most], |width| Tracks { width, ..*tracks })
    }

    /// The gap of a pair between `least` and `most` that gives `ohms`, with the width of `tracks`.
    ///
    /// # Errors
    ///
    /// As [`width_for`](Self::width_for).
    pub fn gap_for(
        &self,
        ohms: f64,
        tracks: &Tracks,
        [least, most]: [Coord; 2],
    ) -> Result<Coord, ImpedanceError> {
        self.size_for(ohms, [least, most], |gap| Tracks {
            gap: Some(gap),
            ..*tracks
        })
    }

    /// The impedance rises or falls all the way between the limits, so the size is found by false position on the
    /// logarithms of both, halving where that does not come nearer.
    fn size_for(
        &self,
        ohms: f64,
        [least, most]: [Coord; 2],
        tracks: impl Fn(Coord) -> Tracks,
    ) -> Result<Coord, ImpedanceError> {
        if !ohms.is_finite() || ohms <= 0.0 {
            return Err(ImpedanceError::Target);
        }
        if least > most {
            return Err(ImpedanceError::Size);
        }
        let miss = |size: Coord| {
            Ok::<_, ImpedanceError>((self.impedance(&tracks(size))?.ohms / ohms).ln())
        };
        let (mut low, mut high) = ((least, miss(least)?), (most, miss(most)?));
        for end in [low, high] {
            if end.1.abs() < CLOSE {
                return Ok(end.0);
            }
        }
        if low.1.signum() * high.1.signum() > 0.0 {
            let hundredths = |miss: f64| (miss.exp() * ohms * 100.0).round() as i64;
            return Err(ImpedanceError::OutOfReach([
                hundredths(low.1),
                hundredths(high.1),
            ]));
        }
        for step in 0..STEPS {
            if high.0 - low.0 <= 1 {
                break;
            }
            let part = if step % 3 == 2 {
                0.5
            } else {
                low.1 / (low.1 - high.1)
            };
            let [from, to] = [low.0, high.0].map(|size| (size as f64).ln());
            let middle =
                ((from + part * (to - from)).exp().round() as Coord).clamp(low.0 + 1, high.0 - 1);
            let found = miss(middle)?;
            if found.abs() < CLOSE {
                return Ok(middle);
            }
            if found.signum() * low.1.signum() > 0.0 {
                low = (middle, found);
            } else {
                high = (middle, found);
            }
        }
        Ok(if low.1.abs() < high.1.abs() {
            low.0
        } else {
            high.0
        })
    }
}

impl Board {
    /// The copper layers that a current can return in: negative planes, and layers whose pours with a net cover at
    /// least half of the board.
    pub fn plane_layers(&self) -> Vec<Layer> {
        let area = |outline: &Contour| outline.signed_area().abs();
        let board: f64 = self.outlines.iter().map(area).sum();
        let poured = |layer: Layer| {
            let pours = self.zones.iter().filter(|zone| {
                zone.layer == layer
                    && zone.net.is_some()
                    && zone.keepout.is_none()
                    && zone.component.is_none()
            });
            pours.map(|zone| area(&zone.outline)).sum::<f64>()
        };
        let mut layers = self.copper_layers();
        layers.retain(|&layer| {
            self.negative_planes.contains(&layer)
                || board > 0.0 && poured(layer) >= PLANE_PART * board
        });
        layers
    }
}

#[cfg(test)]
mod tests;
