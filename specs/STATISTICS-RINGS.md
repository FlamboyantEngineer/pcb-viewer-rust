# Annular rings and antipads

`Measurements::rings` (feature `statistics`) measures the copper around every hole on every copper layer that it passes:
the annular ring in an identified land, the margin in other copper, and the clearance where there is no copper.

Sources: `crates/ecad-model/src/statistics/rings.rs`. Tests: `crates/ecad-model/tests/statistics/rings.rs`.

Distances are in micrometres to 0.1 µm, and offsets too. Places are points of the board. Holes have the diameter that the
model gives, drilled or finished as the source has it, except in the figures of 15.16. The plating of the wall does not
count.

## PV-STAT-15 Annular rings, margins and antipads

- **15.1** `RingStatistics::holes` has one row for each hole of a pad, via or the board and each copper layer in its span,
  layer by layer. An area in `Board::stack_regions` that lacks a layer has no copper there, so a hole in it has no row for
  that layer. `RingStatistics::layers` sums up each copper layer, also one that no hole passes.
- **15.2** The land of a hole is that of its own pad or via, and the largest where several objects describe it. When that has
  none on the layer, and for a hole of the board,
  it is the land that the centre of the hole is in: a pad, a via or a land in `Board::fabrication`. Of several it is the
  one whose function suits the hole: that of a via for a via, and for a lead or a mechanical hole one that is neither for
  a via nor for the surface (`SurfaceMount`, `Bga`, `Fiducial`). Lands without a function come next, and then the others.
  Of equal ones it is the one whose centre is nearest to that of the hole, and then the smallest for a via and the largest
  for any other hole. So a via in the middle of a pad keeps its own land. The function decides nothing for a hole without
  a known use. The land is the shape as drawn, before drilling, without tracks, teardrops and fills that join it.
  Artwork can draw the land of a hole as a ring. A cavity in it that a hole through the layer takes away as a whole, at its
  nominal size or that before plating, within the tolerance of the areas, is then part of the land, here and in all other
  statistics of lands. A cavity that is larger than the hole stays one: the hole does not meet the copper (15.6), and in a
  recorded land it finds none.
- **15.3** `offset_um` goes from the centre of the hole to the centre of area of its land, in X and Y of the board.
  `radial_offset_um` is its length.
- **15.4** The axis of a round hole is its centre, and that of a slot the line between the centres of its two round ends. The
  wall is every place at half the diameter from the axis.
- **15.5** With the whole axis in the land, `min_ring_um` is the distance from the axis to the edge of the land less half the
  diameter. `max_ring_um` is the greatest distance from the wall to a place of the edge of the land, such as a corner of a
  square one.
- **15.6** With an end of the axis outside the land, `min_ring_um` is what is left of 0 after taking away the distance from
  that end to the land and half the diameter; the end furthest out counts. So below 0 it is how far the wall leaves the land.
  It is a partial breakout when that is more than twice the tolerance of the areas (2 µm). It is a complete one, without
  a `max_ring_um`, when the hole does not meet the land or nothing of the land reaches past the wall.
- **15.7** There is no land where the source removed it: a via or a layer of a pad with a land no larger than its hole, and
  the land of an unplated hole that is no larger than it. A negative plane has no lands, because what is drawn on it is taken
  away.
- **15.8** A hole without a land whose wall meets finished copper is `Indeterminate`. `margin_um` is the distance from its wall
  to the nearest edge of the finished copper, which can be that of another hole or of the board. It is 0 where the copper
  does not go all the way round.
- **15.9** A hole without a land that meets no copper is `NoLand`. `antipad_um` is the distance from its wall to the nearest
  finished copper of the layer. Copper up to 1 µm from its curve is measured by its chords.
- **15.10** Each layer has the spread of the radial offsets and of those in X and in Y with their sign, the narrowest and
  widest rings, the margins and the clearances, and the narrowest rings, margins and clearances in the intervals of
  `DetailOptions::width_intervals_um`. Breakouts count with their value below 0, so they are in the first interval.
- **15.11** Margins and clearances above `DetailOptions::reach_mm` are `None`, and `margins_beyond_reach` and
  `antipads_beyond_reach` count them. Rings have no limit.
- **15.12** `places` has the place on the wall and the place on the copper that a figure was measured between. Each layer has
  its least ring, margin and clearance with these places, and `breakouts_um` has every breakout.
- **15.13** The notes say what is unknown:

  | Code | What |
  | --- | --- |
  | `model.statistics.no-identified-land` | Holes in copper that is no identified land, counted once for each layer |
  | `model.statistics.plane-without-edge` | Holes in a negative plane without an outline, which has no known copper. They count as indeterminate |
  | `model.statistics.hole-beyond-reach` | Margins and clearances beyond the reach |
  | `model.statistics.finished-size` | Holes of unknown finished size (15.16), counted once for each layer |
  | `model.statistics.drilled-size` | Holes of unknown size before plating (15.16), counted once for each layer |
  | `model.statistics.back-drill-span` | Holes under a back drill of unknown layers or plating (15.18), counted once for each layer |
  | `model.statistics.hole-span` | Holes of unknown layers without a land (15.19), counted once for each layer |

- **15.14** With the feature `serde` the statistics are saved and read back as JSON.
- **15.15** A back drill (PV-STAT-13.12) takes the wall and the land of the plated hole away on its layers. The plated
  hole has no row there and counts in `LayerRings::back_drilled`. The back drill itself has no row on any layer.
- **15.16** `HoleRing::basis` and `LayerRings::bases` say what the nominal diameters are. `finished` and `drilled`, of a hole
  and of a layer, have the rings, margins and clearances from the finished opening and from the hole before plating, which is
  the outer boundary of a barrel, as far as these sizes are known (PV-STAT-13.5, 13.15). The state, the breakout and the
  copper itself stay those at nominal size. A margin or a clearance is 0 where the boundary reaches the copper. An unknown
  size has no distances, and `BoundaryRings::unknown` counts it. `HoleRing::owners` has every object that describes the
  hole (PV-STAT-3.4).
- **15.17** `margin_completeness` and `antipad_completeness` (PV-STAT-7.10) count holes. The holes in a plane without an
  edge are unknown in both. Antipads have no pair on a layer without copper. The distances from the finished opening and from
  the hole before plating go up to the reach from their own boundary. `RingDistances::completeness` says what that of one
  hole is worth, and the two fields of `BoundaryRings` those of a layer, with holes of unknown size as unknown.
- **15.18** Under a back drill of unknown layers, or a wider hole of unknown plating (13.23), nobody knows on which layers a
  plated hole still has its wall and land. It has no row, and `LayerRings::maybe_back_drilled` counts it on each of these
  layers. It is unknown in `margin_completeness` and `antipad_completeness`, of the layer and of both boundaries, unless the
  layer has no copper.
- **15.19** Nobody knows whether a hole of unknown span (13.2) passes a layer on which it has no identified land. It has no
  row there, and no margin and no clearance. `LayerRings::unknown_span` counts it, and it is unknown as in 15.18.
