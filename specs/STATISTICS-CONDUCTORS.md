# Statistics of conductor widths and copper clearances

`Measurements::conductors` (feature `statistics`) gives for each copper layer how wide the conductors and the copper are,
and how far copper is from other copper, the edge of the board and holes.

Sources: `crates/ecad-model/src/statistics/conductors.rs`, `edges.rs`, `pieces.rs` and `strokes.rs`. Tests:
`crates/ecad-model/tests/statistics_conductors.rs` and those in `edges.rs` and `figures.rs`.

Each measurement is a `Spread`: a distribution (PV-STAT-7.1) in micrometres, the smallest value with its layer, both ends
and the objects there, the values by interval (PV-STAT-7.2, `DetailOptions::width_intervals_um`), and the number of
objects without a value. `limits` has the smallest of each over all layers.

## PV-STAT-14 Conductor widths and clearances

- **14.1** `nominal` is the width of the pen of the conductors of PV-STAT-11.6. `None` where no conductor can be told.
- **14.2** Its distribution counts the length: mean, deviation and percentiles are those of all length, a percentile being
  the first width up to which that share of the length lies. `count` is the number of tracks and lines. The weight of an
  interval is the length in it, millimetres, with its percent.
- **14.3** `width` is how wide the finished copper is (PV-STAT-7.5): the diameter of the largest circle in the copper that
  touches its boundary at a place and the boundary across from there. There is a sample every `sample_mm`, and each has the
  weight of one step of boundary, so both sides of a track count. Copper that tapers has a width where its sides are up to 30
  degrees out of parallel. A plated hole that lies wholly in copper counts as
  copper, because its wall conducts: the ring around it is an annular ring and no conductor. The web beside an unplated
  hole is measured.
- **14.4** `neck` has one value for each neck, the width at its narrowest place. Along the boundary, a neck is a stretch
  that starts and ends where the copper is at least 1.45 times as wide as at its narrowest place. Where tracks of one
  width meet, the width is up to 1.25 times theirs, so a junction ends no neck. Stretches that face each other are one
  neck, and so are the branches of a track. A track of one width with no wider copper at its ends has none.
- **14.5** `piece_width` has for each connected piece of copper (PV-STAT-11.3) its narrowest width. Its intervals are the
  number of features by width.
- **14.6** `gap` is measured as `width`, in the space outside the copper: between two pieces, and across a slot or notch of
  one. A drilled hole that lies wholly in copper is no gap.
- **14.7** `piece_gap` has for each piece the shortest way to any other piece of the layer. It is exact. Its intervals are
  the number of features by spacing.
- **14.8** `net_clearance` has for each sample along the boundary of a piece with a known net the shortest way to a piece of
  other known nets. The smallest value is the exact shortest way between two such pieces. A piece has the nets of all
  objects in it, and pieces that share a net have no clearance, so a net tie or a short joins its nets. Copper without a net
  is left out and noted. `None` on a layer where no copper has a known net.
- **14.9** `to_edge` and `to_cutout` have for each piece the shortest way to an outer outline of the board and to the
  outline of a cut-out. 0 is copper that reaches it. `None` without an outline. On a board without cut-outs every piece is
  beyond reach of one.
- **14.10** `to_unplated_hole` has for each unplated hole or slot on the layer the shortest way from its wall to any copper.
- **14.11** `to_plated_hole` has for each plated hole on the layer the shortest way from its wall, at drill size, to copper
  that does not belong to it. With both nets known, that is copper of another net. Else it is copper that no copper and no
  plated hole on any layer joins to what the hole touches.
- **14.12** The net of a hole is that of its pad or via, or else that of the copper that its wall touches on any layer. A
  hole without a net that touches no copper, or whose plating the source does not tell, is in neither of the two:
  `undecided_holes` counts it on each layer.
- **14.13** Nothing is measured from `reach_mm` on: such a piece, hole or sample of `net_clearance` is in `beyond_reach`.
  Values are rounded to 10 nm. Cracks and slivers in one piece that are narrower than `StatisticsOptions::tolerance` come
  from rounding and are left out. The smallest value of a distribution is that of all places looked at: the samples, the
  middle of every edge and every corner that stands out. So a neck shorter than a step is found. From a corner that turns by
  30 degrees or more the smallest width is exact; between two curves it is within the error of their chords.
- **14.14** With the feature `serde` the statistics are saved and read back as JSON.

`notes` has the codes of PV-STAT-11.7 and 11.8 for the conductors, `no-outline` and `endless-plane`, and:

| Code | What |
| --- | --- |
| `model.statistics.copper-without-net` | Pieces without a known net on a layer, counted (14.8) |
| `model.statistics.hole-undecided` | Holes that are in no clearance, counted once for each layer (14.12) |
