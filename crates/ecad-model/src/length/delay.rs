//! Propagation delay estimates from the stack-up.
//!
//! A signal travels at `c / sqrt(Er_eff)`. Per copper layer:
//!
//! - an outer layer (no copper on one side) is a **microstrip**: `Er_eff` from the
//!   Hammerstad–Jensen formula with the track width `w`, the dielectric height `h` to the
//!   next copper layer and that dielectric's permittivity `Er`:
//!   `(Er + 1) / 2 + (Er − 1) / 2 · (1 + 12 h / w)^−½` (plus `0.04 (1 − w/h)²` when `w < h`).
//!   The solder mask over it is ignored, which makes the estimate a little fast (a few %);
//! - an inner layer is a **stripline**: `Er_eff` is the thickness-weighted permittivity of the
//!   dielectrics between the neighbouring copper layers;
//! - a via barrel uses the thickness-weighted permittivity of the dielectrics it crosses
//!   (approximated by the whole board's);
//! - a pad-to-die length without its own delay uses the board's mean permittivity.
//!
//! Dielectrics without a permittivity count as [`DEFAULT_DIELECTRIC_CONSTANT`] (FR-4), and the
//! model says so in [`DelayModel::assumed`].

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use std::collections::HashMap;

use crate::board::{Board, Pad};
use crate::geometry::Coord;
use crate::layer::{DEFAULT_BOARD_THICKNESS, Layer, StackEntry};

/// Permittivity assumed for a dielectric the source gives none for (FR-4 core, as KiCad).
pub const DEFAULT_DIELECTRIC_CONSTANT: f64 = 4.5;

/// Vacuum delay, picoseconds per nanometre (1 / c).
pub const VACUUM_PS_PER_NM: f64 = 1.0 / 299_792.458;

/// How a track on a layer is modelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum TraceStructure {
    /// Outer layer over one dielectric.
    Microstrip,
    /// Inner layer between two dielectrics.
    Stripline,
}

/// The delay model of one copper layer.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LayerDelay {
    /// Copper layer.
    pub layer: Layer,
    /// Microstrip or stripline.
    pub structure: TraceStructure,
    /// Permittivity of the dielectric next to the layer (thickness-weighted for a stripline).
    pub dielectric_constant: f64,
    /// Dielectric height to the nearest other copper layer, nanometres.
    pub height: Coord,
    /// Delay of a 0.2 mm wide track, picoseconds per millimetre, for reference (only
    /// microstrip delay depends on the width).
    pub ps_per_mm: f64,
}

/// Per-layer delay figures for a board, stored in [`super::Lengths::delay`].
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DelayModel {
    /// Copper layers, in stack order.
    pub layers: Vec<LayerDelay>,
    /// Via barrel delay, picoseconds per millimetre.
    pub via_ps_per_mm: f64,
    /// Delay used for a pad-to-die length that has no delay of its own, picoseconds per
    /// millimetre.
    pub die_ps_per_mm: f64,
    /// `true` when some dielectric had no permittivity, or the stack-up was missing, and
    /// [`DEFAULT_DIELECTRIC_CONSTANT`] or an even layer spacing stood in.
    pub assumed: bool,
}

impl DelayModel {
    /// Builds the model from the board's stack-up.
    pub fn from_board(board: &Board) -> Self {
        let copper = board.copper_layers();
        let mut assumed;
        // Thickness of a run of stack rows, the same times its permittivity, and whether a
        // permittivity was missing.
        let run = |rows: &[StackEntry]| {
            rows.iter()
                .filter(|row| row.material.structural() && row.thickness > 0)
                .fold((0.0, 0.0, false), |(t, te, missing), row| {
                    let h = row.thickness as f64;
                    let er = row
                        .dielectric_constant
                        .filter(|v| *v >= 1.0 && (h * *v).is_finite());
                    (
                        t + h,
                        te + h * er.unwrap_or(DEFAULT_DIELECTRIC_CONSTANT),
                        missing || er.is_none(),
                    )
                })
        };
        // Only dielectric runs between actual foils affect delay. A cover
        // film or reinforcement outside the stack needs no assumed Er.
        // A single foil lies on the thicker of the two sides.
        let runs: Option<Vec<(f64, f64, bool)>> = match super::stackup_foils(board, &copper) {
            Some(foils) if foils.len() >= 2 => Some(
                foils
                    .windows(2)
                    .map(|w| run(&board.stackup[w[0] + 1..w[1]]))
                    .collect(),
            ),
            Some(foils) => foils.first().and_then(|&foil| {
                let (above, below) = (run(&board.stackup[..foil]), run(&board.stackup[foil + 1..]));
                let side = if above.0 > below.0 { above } else { below };
                (side.0 > 0.0).then(|| vec![side])
            }),
            None => None,
        };
        let gaps: Vec<(f64, f64)> = if let Some(runs) = runs {
            assumed = runs.iter().any(|run| run.2);
            runs.into_iter().map(|(t, te, _)| (t, te)).collect()
        } else {
            assumed = true;
            let thickness = if board.thickness > 0 {
                board.thickness
            } else {
                DEFAULT_BOARD_THICKNESS
            } as f64;
            let n = copper.len().max(2) - 1;
            vec![
                (
                    thickness / n as f64,
                    thickness / n as f64 * DEFAULT_DIELECTRIC_CONSTANT
                );
                n
            ]
        };
        let mut mean = |g: &[(f64, f64)]| {
            let (t, te) = g.iter().fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
            if t > 0.0 && te.is_finite() {
                te / t
            } else {
                assumed = true;
                DEFAULT_DIELECTRIC_CONSTANT
            }
        };
        let board_er = mean(&gaps);
        let n = copper.len();
        let layers = copper
            .iter()
            .enumerate()
            .map(|(i, &layer)| {
                let above = i.checked_sub(1).and_then(|k| gaps.get(k)).copied();
                let below = gaps.get(i).copied();
                let (structure, er, h) = match (above, below) {
                    (Some(a), Some(b)) if n > 2 && i > 0 && i + 1 < n => {
                        (TraceStructure::Stripline, mean(&[a, b]), a.0.min(b.0))
                    }
                    (_, Some(g)) | (Some(g), None) => (TraceStructure::Microstrip, mean(&[g]), g.0),
                    (None, None) => (TraceStructure::Microstrip, board_er, 0.0),
                };
                let mut d = LayerDelay {
                    layer,
                    structure,
                    dielectric_constant: er,
                    height: h.round() as Coord,
                    ps_per_mm: 0.0,
                };
                d.ps_per_mm = d.ps_per_nm(200_000) * 1e6;
                d
            })
            .collect();
        let per_mm = |er: f64| er.sqrt() * VACUUM_PS_PER_NM * 1e6;
        DelayModel {
            layers,
            via_ps_per_mm: per_mm(board_er),
            die_ps_per_mm: per_mm(board_er),
            assumed,
        }
    }

    /// Delay of a track of `width` on `layer`, picoseconds per nanometre.
    pub fn track_ps_per_nm(&self, layer: Layer, width: Coord) -> f64 {
        self.layers
            .iter()
            .find(|l| l.layer == layer)
            .map_or(self.via_ps_per_mm * 1e-6, |l| l.ps_per_nm(width))
    }

    /// Via barrel delay, picoseconds per nanometre.
    pub fn via_ps_per_nm(&self) -> f64 {
        self.via_ps_per_mm * 1e-6
    }

    /// Pad-to-die length and delay of a pad: its own delay when given, else estimated.
    pub fn die(&self, pad: &Pad) -> (Coord, f64) {
        pad.die.as_ref().map_or((0, 0.0), |d| {
            (
                d.length,
                d.delay_ps
                    .unwrap_or(d.length as f64 * self.die_ps_per_mm * 1e-6),
            )
        })
    }
}

impl LayerDelay {
    /// Delay of a track of `width`, picoseconds per nanometre.
    pub fn ps_per_nm(&self, width: Coord) -> f64 {
        let er = self.dielectric_constant;
        let eff = match self.structure {
            TraceStructure::Stripline => er,
            TraceStructure::Microstrip => {
                let mean = f64::midpoint(er, 1.0);
                if self.height <= 0 || width <= 0 {
                    mean
                } else {
                    let u = width as f64 / self.height as f64;
                    let mut e = mean + (er - 1.0) / 2.0 / (1.0 + 12.0 / u).sqrt();
                    if u < 1.0 {
                        e += (er - 1.0) / 2.0 * 0.04 * (1.0 - u) * (1.0 - u);
                    }
                    e
                }
            }
        };
        eff.sqrt() * VACUUM_PS_PER_NM
    }
}

/// Copper layer heights keyed by layer, for barrels.
pub(crate) fn heights_map(heights: &[(Layer, f64)]) -> HashMap<Layer, f64> {
    heights.iter().copied().collect()
}
