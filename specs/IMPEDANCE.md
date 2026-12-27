# Impedance

`ecad_model::impedance` calculates the impedance of tracks and differential pairs from the stack-up, and the width or
gap for a wanted impedance.

Sources: `crates/ecad-model/src/impedance/`. Tests: `crates/ecad-model/src/impedance/tests.rs`.

## PV-IMP-1 Calculation

- **1.1** `CrossSection::impedance` solves the electrostatic field in a plane across the tracks and takes the impedance from the
  capacitance with the materials and with air. For thin tracks it agrees within 0.5 % with the exact formulas for a
  stripline, alone and as a pair, and within 0.8 % with that of Hammerstad and Jensen for a microstrip.
- **1.2** The nearest of the given planes above and below the layer count. Copper layers in between that are no planes
  count as dielectric. A board seen from below gives the same as from above.
- **1.3** Solder mask or coverlay lies over the surface and over the tracks with its full thickness. The thickness of the tracks counts.
- **1.4** `Tracks::ground` adds ground copper beside the tracks on their layer.
- **1.5** A pair has the differential impedance, twice that of one track with the other at the opposite voltage, and the
  common-mode one, half of that of one track with the other at the same voltage. The delay of a pair is the
  differential one.
- **1.6** A missing permittivity counts as 4.5, that of solder mask as 3.3, and a copper layer without a thickness as
  35 µm. `assumed` says so, also for a stack-up that the file does not have.
- **1.7** A layer that the stack-up does not have, a layer without a plane or without a dielectric, and sizes that are not above 0
  or over 100 mm are errors.
- **1.8** Beside an inner track is the material of the prepreg, or the mean of both sides when none or both are prepreg.
- **1.9** Tracks are rectangles: the slant from etching does not count. Neither do losses, roughness and the change of the permittivity
  with frequency. A board maker's own numbers come first.

## PV-IMP-2 Sizes

- **2.1** `width_for` and `gap_for` find the size between two limits that gives an impedance within 0.05 %, or to the nanometre.
- **2.2** When no size between the limits does, the error has the impedances at both limits.

## PV-IMP-3 Planes

- **3.1** `Board::plane_layers` has the negative planes and the layers whose pours with a net cover at least half of the board.
