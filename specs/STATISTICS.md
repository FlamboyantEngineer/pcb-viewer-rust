# Board statistics

`ecad_model::statistics` (feature `statistics`) gives what a board house asks about a board: areas of copper, exposed
copper, solder mask and silkscreen, the drill list, the holes to plug, the finished thickness and the layers of the build.

Sources: `crates/ecad-model/src/statistics.rs` and `statistics/`. Tests: `crates/ecad-model/tests/statistics/summary.rs`,
`statistics_consistency.rs` and `crates/ecad-draw/tests/text_graphics.rs`.

A figure that the source does not give is `None`, never 0.

## PV-STAT-1 Areas

- **1.1** `BoardStatistics::board_mm2` is the area inside the outlines and outside the cut-outs, with drilled holes counted
  as board. It is `None` without an outline.
- **1.2** The copper of a layer is the union of its tracks, arcs, zone fills, pads, via lands and graphics, so copper that
  overlaps counts once. What lies off the board does not count. Without an outline everything counts.
- **1.3** Graphics apply in their order: a clear one takes away what was drawn before it, and nothing later.
  What is drawn is compared only with the clear graphics near it and after it, so artwork that turns from dark to clear at
  every object takes no longer than other artwork.
- **1.4** Drilled holes are taken out of every area at their drill size, on the layers that they pass. The thickness of the
  plating does not count. A cap keeps the copper of the two end layers whole: the outermost ones of the span that the board
  has at the hole. With `StatisticsOptions::subtract_holes` off the areas are those of the artwork.
- **1.5** A negative plane is the board, or its zones, less what is drawn on it, its antipads (PV-CONV-7.4) and the holes.
  Without an outline and without zones it has no edge and its surface is `None`.
- **1.6** What is not measured as it is drawn is in `BoardStatistics::notes`, one entry for each layer and code, with the
  number of objects:

  | Code | What |
  | --- | --- |
  | `model.statistics.text` | Text, which has no area without a font. `ecad_draw::lettering::with_drawn_text` turns it into graphics first (PV-FONT-1.9) |
  | `model.statistics.unfilled-zone` | A zone without a stored fill |
  | `model.statistics.no-width` | A line without a width |
  | `model.statistics.inverted-layer` | A mask or silkscreen drawn the other way round on a board without an outline. It is `None` |
  | `model.statistics.line-style` | A dashed line, which counts as a continuous one, or the figures at the ends of a line |

- **1.7** An area of the board with a stack of its own that lacks a layer has no copper and no board on that layer, also
  on a board without an outline.
- **1.8** Each `Surface` has the covered area and its inverse, `uncovered_mm2`: the rest of the face it lies on. For copper
  the face is the drilled board; for mask, exposed copper and silkscreen it also has the mask that spans holes. With
  `subtract_holes` off it is the board. The inverse is `None` without an outline.
- **1.9** A chord is at most `StatisticsOptions::tolerance` (1 µm) from its curve, and round pads, holes and line ends have
  the exact area of their circle.

## PV-STAT-2 Solder mask, exposed copper and silkscreen

- **2.1** The openings of a solder mask are the graphics on its layer with those of pads and vias. The mask is the rest of
  the board.
- **2.2** Exposed copper is the outer copper, less the holes, inside the openings. It includes open vias and
  copper that a drawing opens, not only pads. It is `None` where the copper is (1.5), and 0 on a side without a copper
  layer.
- **2.3** Mask spans a plated hole that no opening shows, and a hole that is filled, plugged or covered. It does not span
  an unplated hole.
- **2.4** `StatisticsOptions::inverted` names mask and silkscreen layers that are drawn the other way round. Without an
  outline nothing bounds what they cover, so they are `None`.
- **2.5** Silkscreen is the ink on the board, less the holes. Ink over a mask opening counts, though many board houses
  clip it.
- **2.6** A mask or silkscreen layer that the source lacks gives `None`. One with nothing on it gives 0 for silkscreen and
  full cover for mask.
- **2.7** An area with a stack of its own that lists no solder mask on a side has none there when the stack of the board
  lists one. Its copper is exposed. When the stack of the board lists no solder mask, all of the board has the mask of the
  artwork.

## PV-STAT-3 Drill list

- **3.1** `drills` counts the holes of pads, vias and the board by diameter, slot length, plating and layer span, with the
  objects they belong to. Plated holes come first, then through holes before others, then by size. A slot no longer than it
  is wide is a round hole.
- **3.2** The records of one opening count once (3.4). A span from the bottom up is the same as the one from the top down,
  which is the one that is given.
- **3.3** Slots of one width whose lengths differ by 2 µm or less are one row, because drill files round the ends of a
  turned slot. The row has the middle one of their lengths.
- **3.4** A pad, a via and a hole of the board describe one opening when both ends of its axis are within 3 µm along X and Y,
  in either order, both are round or both slots, and their spans are equal. So a slot from its other end is the same one, and
  slots that cross in one box are two. Spans that differ are different holes. A hole of unknown span is the only other one at
  its place, and a hole of its own beside several. On a board of two copper layers every span is known. An unplated hole with
  the span of a plated one is the same opening, however much wider it is, and the two contradict each other. Two holes are no
  part of that one: a back drill that a record names, and an unplated hole that is more than 4 µm wider where the span of
  either is unknown, because it may be a back drill. `holes` names the first object of each hole, a pad before a via before a
  hole of the board, and `others` the rest. What they contradict each other in is that of PV-STAT-13.13, and in the notes.
  A hole of contradictory plating is in a plated row.

## PV-STAT-4 Holes to plug

- **4.1** `to_plug` lists the holes that the source says are filled or plugged, on one side or both (PV-BOARD, via
  protection). Tented, covered and capped holes are not among them. `owners` has every
  object that describes the hole.
- **4.2** The depth of a hole goes from the outer face of its first copper layer to that of its last, from the stack-up.
  It is that of PV-STAT-13.6 where the source gives one. Else it is an estimate: the sum with the usual thicknesses that
  the reader put, or for a through hole the estimate of 5.4. A sum that lacks a layer (5.5) is no depth. A blind or
  buried hole on a board without a stack-up has none.
- **4.3** The volume is the room in the hole: the drilled area times the depth, without the plating, the caps and back
  drills. What fills a finished hole is in PV-STAT-16.6. The total is `None` when one depth is unknown.
- **4.4** `to_plug` is `None` when the source says of no hole how it is closed. That is not the same as nothing to plug.
- **4.5** `PlugHole::provenance` says how the depth is known: assumed when it is an estimate or when the reader only
  took the span of the hole for granted. `HolesToPlug::volume_mm3` has estimates in it, and its provenance is that of
  the weakest hole. `known_volume_mm3` adds up the holes whose depth is stated or inferred, `estimated_volume_mm3` the
  others with a depth, and `unknown_depth` counts those without (`model.statistics.plug-depth`).

## PV-STAT-5 Thickness and build

- **5.1** The finished thickness, over copper and mask, is that of the stack-up when the source gives all its structural
  layers, else the declared one (19.7), else an estimate (5.4). `ThicknessSource` says which: `Stackup`, `Board` or
  `Assumed`. An estimate and a sum that lacks a layer are `Assumed`, also where the reader put them in
  `Board::thickness`. A solder mask without a thickness is left out and counted in `layers_without_thickness`, and so is
  one whose thickness the reader put. That puts no doubt on the structural layers. Every sum of thicknesses is bounded as
  that of `Stackup::thickness`, whatever a file says of a layer.
- **5.2** `build` lists the layers from top to bottom with thickness, material and figures. Copper beside a core is
  `CladCopper`; other copper is `Foil`. A dielectric is a `Core` or a `Prepreg` when the source says so, else
  `Dielectric`. The build is shown as the model has it, and `BuildLayer::thickness_provenance` tells the thicknesses
  that the reader put.
- **5.3** `Build::assumed` tells a stack that was made up from the thickness and the number of copper layers.
- **5.4** `FinishedThickness` has beside its value, each by itself: `declared`, the thickness that the source declares;
  `stackup`, the sum of a complete stack-up; and `estimate`. The estimate is the sum with the thicknesses in
  `FabricationData::assumed_layers`, solder masks included, or on a board that declares none `Board::thickness`, or 1.6
  mm. There is none with a complete stack-up. `provenance` and `declared_provenance` say how the value and the declared
  one are known.
- **5.5** `partial` is the sum of the layers that the source gives when others lack a thickness. When a layer has none
  at all and `Board::thickness` is the sum of the others, within 1 µm, it is neither declared nor an estimate: it is the
  value, assumed, and `estimate` is `None`.
- **5.6** Two copper layers that follow each other in the stack-up with no dielectric, film or cover between them show that
  the source leaves one out. `missing_dielectrics` counts these places. The stack-up is then not complete, so its sum is
  `partial` and not `stackup`. Two rows of one copper layer, such as a foil and its plating, lack nothing. They are
  one layer with the sum of their thicknesses: for the depth of a hole (13.6), the moment (12.9), the copper of a net (22.5)
  and what lies on and beside it (21.4, 21.10).

## PV-STAT-6 Saved

- **6.1** With the feature `serde` the statistics are saved and read back as JSON.
- **6.2** A file from before a field was there is read. Its provenances are then `Unavailable`, also beside a value, and its
  counts of what is unknown are 0, such as `HolesToPlug::unknown_depth` beside a hole without a depth.

## PV-STAT-7 Shared measures

The detailed statistics use these. Their lengths are in millimetres or micrometres, as the name of the field says.

- **7.1** A `Distribution` has the number of its values, their extremes, mean, standard deviation and percentiles. A
  percentile lies between two values in proportion. With weights, such as lengths, it is the first value up to which that
  share of the weight lies. It is `None` without a value.
- **7.2** An `Interval` holds the values from its start up to and without its end. Smaller ones are in the first interval,
  and the last has no end.
- **7.3** The perimeter, the centre and the pieces of an area count its outer boundary and its holes. Areas that touch are
  one piece.
- **7.4** A clearance is the shortest way between two areas, corners included. It is 0 where they touch or overlap, or one
  lies in the other.
- **7.5** The width of an area at a place of its boundary is the diameter of the largest circle inside it that touches the
  boundary there; the width of a gap is the same on the other side. There is a sample every `DetailOptions::sample_mm`, in the
  middle of every edge and at every corner that stands out into what is measured, and the narrowest place of a stretch is found
  between samples. A corner that turns by 15 to 30 degrees can read up to 4 % wide. A place where the
  boundary turns towards itself, as at the end of a track, has no width. Nothing above `reach_mm` is measured (7.11).
  The boundary across a place is where it stops the circle, up to 30 degrees from the place opposite. So two sides up to 30
  degrees out of parallel face each other, and the sides of a wider corner do not. An angle of exactly a limit counts as at
  it, whatever the rounding of its coordinates makes of it. A taper is measured down to its narrow
  end, where the circle touches both sides and the end: it is wider there than the end is long, by 9 % for sides 10 degrees
  out of parallel and up to 30 % for 30 degrees. That place is found within 1 % of its width. Sides more than 8 degrees out of
  parallel that run together into a point have no width, because it would only tell how near to the point the place is.
- **7.6** Local values are taken over cells of one size that start at the lower left corner of the board.
- **7.7** A `DetailOptions::sample_mm` or `reach_mm` that is not above 0 has its default, a step is at least 1 µm and the reach at
  most 1 m.
- **7.8** `Board::fabrication` (PV-BOARD-13) has what the source states of lands, holes and the thickness. What it does not state
  is unknown in the statistics, and the notes of the part say so.
- **7.9** `Provenance` says how a figure is known: `Stated` by the source or worked out from what it states, `Inferred` by the
  reader, `Assumed` where the usual value stands in, so that the figure is an estimate, or `Unavailable`, without a value. The
  weakest input decides.
- **7.10** `Completeness` stands beside each minimum and distribution of a search that ends at `reach_mm`. `state` is:
  - `Exact`: the minimum was found within the reach, whatever else is beyond it
  - `LowerBound`: nothing is within the reach, so the minimum is above it. A value beside it was found further away, and a
    smaller one can lie between the reach and it
  - `NoPair`: there is nothing to measure between, such as one piece of copper or a board without cut-outs
  - `MissingGeometry`: what the measurement needs is unknown, such as an outline, a net or the edge of a plane
  - `Unrecorded`: statistics that were saved before this was

  `reach_mm` is the reach that was used, and `measured`, `beyond_reach` and `unknown` count what has a value, what has
  nothing within the reach and what is left out as unknown. `is_complete` holds when the last two are 0; else the
  distribution lacks values. One that has nothing to measure to is beyond reach when others have something. The state is
  about what is known, so an `Exact` minimum with `unknown` above 0 is that of the known part.
- **7.11** The reach is inclusive everywhere: a value of exactly `reach_mm` is measured. Rounding of corners does not
  decide it, so a value up to 0.25 µm, or a millionth of the reach, above it is measured too.
- **7.12** These have a `Completeness`. All other distances are looked for as far as needed, so no reach cuts them: the
  profile (10.7, 10.8), spacing and clearances of openings, ink and apertures (17.5, 17.9, 18.4, 18.6, 24.3), rings (15.5)
  and pads.

  | Figure | Field | Counts |
  | --- | --- | --- |
  | Each `Spread` of a copper layer (14.15) | `completeness` | Samples, conductors, necks, pieces or holes |
  | The smallest of all layers (14.15) | `ConductorStatistics::limit_completeness` | The same, and unknown layers |
  | Margins (15.8) | `LayerRings::margin_completeness` | Holes |
  | Antipad clearances (15.9) | `LayerRings::antipad_completeness` | Holes |
  | Both from another boundary (15.17) | `BoundaryRings::margin_completeness`, `antipad_completeness` | Holes |
  | The same of one hole (15.17) | `RingDistances::completeness` | The hole |
  | Clearances of back drills (13.22) | `copper_completeness`, `hole_completeness`, `edge_completeness` | Back drills |
  | Widths of openings and mask webs (17.3, 17.4) | `WidthSpread::completeness` | Samples |
  | Widths of ink (18.3) | `WidthSpread::completeness` | Samples |
  | Widths of paste apertures (24.3) | `WidthSpread::completeness` | Samples |
  | Clearance of a net (22.8) | `NetStatistics::clearance_completeness` | Layers |

- **7.13** Copper layers and the two sides are measured on up to 8 threads, no more than `jobs::with_limit` allows around the
  call, and on one in a browser. The figures, places and notes are the same for any number of threads.
- **7.14** Every width and distance in micrometres is rounded to 0.1 µm, about as near as chords lie to their curves, so
  it is the same in every part and a width of 150 µm is in the interval that starts there. Whether two things touch, and
  what is within the reach, is decided before that. Thicknesses are as the source gives them.

## Detailed statistics

`DetailedStatistics::of` measures everything below. `Measurements` has a method for each part, and works out each area once
for all of them.

| Requirements | File | What |
| --- | --- | --- |
| PV-STAT-10 | [STATISTICS-PROFILE.md](STATISTICS-PROFILE.md) | Outline: sizes, contours, corners, necks and centre |
| PV-STAT-11 | [STATISTICS-COPPER.md](STATISTICS-COPPER.md) | Copper cover, boundaries, pieces and islands |
| PV-STAT-12 | [STATISTICS-DENSITY.md](STATISTICS-DENSITY.md) | Local copper cover and balance of opposing layers |
| PV-STAT-13 | [STATISTICS-DRILLING.md](STATISTICS-DRILLING.md) | Holes, slots and vias: kinds, finished sizes, depths, walls, spacing |
| PV-STAT-14 | [STATISTICS-CONDUCTORS.md](STATISTICS-CONDUCTORS.md) | Widths of conductors and copper, clearances |
| PV-STAT-15 | [STATISTICS-RINGS.md](STATISTICS-RINGS.md) | Annular rings and antipads |
| PV-STAT-16 | [STATISTICS-PROTECTION.md](STATISTICS-PROTECTION.md) | How vias are closed, and vias in pads |
| PV-STAT-17 | [STATISTICS-MASK.md](STATISTICS-MASK.md) | Openings and webs of the solder mask |
| PV-STAT-18 | [STATISTICS-LEGEND.md](STATISTICS-LEGEND.md) | Strokes, texts and clearances of the silkscreen |
| PV-STAT-19 | [STATISTICS-CONSTRUCTION.md](STATISTICS-CONSTRUCTION.md) | Thickness, symmetry and data of the stack-up |
| PV-STAT-20 | [STATISTICS-SPANS.md](STATISTICS-SPANS.md) | Via spans, stacked and staggered vias |
| PV-STAT-21 | [STATISTICS-MASS.md](STATISTICS-MASS.md) | Material quantities, mass, inertia and heat capacity |
| PV-STAT-22 | [STATISTICS-NETWORKS.md](STATISTICS-NETWORKS.md) | Copper, lengths and test access of nets |
| PV-STAT-23 | [STATISTICS-PADS.md](STATISTICS-PADS.md) | Pads by kind, shape and size, and their pitch |
| PV-STAT-24 | [STATISTICS-PASTE.md](STATISTICS-PASTE.md) | Openings of the paste artwork and what they cover |

## Checked with

13 KiCad demo boards of two and four layers (KiCad 7.0.11) were compared with their own Gerber and drill files as
`gerber-tools` reads them: every area of a layer agreed within 0.3 %, and all drill lists were the same. Four of the boards and an
Altium one were also compared with a count of pixels, which agreed within 0.5 %.

## PV-STAT-8 How the groups agree

The groups describe one board, so these hold on every board, up to rounding. `statistics_consistency.rs` tests them on a
rigid board, a rigid-flex one, one with unknown holes and thicknesses, and one without outline and stack-up, and
`statistics/rules.rs` tests the shared rules of 8.10.

- **8.1** The copper of a layer is the same in the summary, `copper`, `density` and `mass`. In `mass` the row of a layer
  lacks what lies in capped holes at the size of the source: the cap, and any wall there, is in `interconnects`. The copper
  of all nets and `anonymous_copper_mm2` are the copper of all layers. Copper that lies on two nets counts for both.
- **8.2** The values of the windows of one size, each times the drilled board in its window (12.1), add up to the copper
  of the layer and to its boundary. This needs `window_board_percent` at 0, because else some windows have no value. The
  windows of the mask are the same ones (17.10). A mean without weights differs from the whole.
- **8.3** Exposed copper is the same in the summary, `mask`, the nets with copper of no net, and the row of the surface
  finish. With `subtract_holes` off that row alone lacks the open holes (21.10). It is a part of the outer copper, and the
  copper under the mask is the rest. The face of a side is the same for
  mask, exposed copper, ink and paste. Ink as drawn is on the face, on open holes, over cut-outs, beyond the board, or on
  an area that lacks the outer copper layer.
- **8.4** A hole counts once in the drill list, `drilling`, `spans`, `protection`, `rings`, `networks` and `mass`. The
  drill list and `rows` have the back drills too, `round` and `slots` do not. `via_reach`, `spans` and `protection` have
  the same vias in the same spans. A hole that a pad and a via share is among them, and in `mass` and `networks` it is
  that of the pad. A hole without a stated use that ends inside the board is a via in all of them (16.1), unless it is
  known to be unplated.
- **8.5** Depths, sizes and ratios of `rows`, each as often as the row has holes, make the distributions. They are those
  before back drilling. The sums of room and walls have the back drilled holes after it: they are the rows of the other
  holes with the totals of `back_drilled`, and the sum of the room is less by what openings have in common (13.9).
- **8.6** Fill, caps and residual void are the capacity of the closed vias whose three parts are all known. A cap can be
  known where the room is not, because the depth is missing. `mass` has the same fill and caps, and also those of holes that
  are no vias, such as filled back drills. A total there is `None` when one part is unknown, while `protection` has the
  known sum. The caps and fill of vias that share a copper layer on one axis both count its thickness.
- **8.7** Layers with `interconnects`, fill and `plated_finish`, `materials`, and the subtotal with silkscreen and all finish
  each have the volume and mass of `finished`. The solid parts without coatings and the open room are the area of the board times its
  thickness, area by area, where the outer copper is whole; beside outer copper there is air.
- **8.8** The thickness, how it is known and the layers without one are the same in the summary, `construction` and `mass`.
  `FinishedThickness::stackup` is `structural_mm` with the solder masks whose thickness the source gives. A through hole is
  as deep as `structural_mm`, or as the declared thickness where that is unknown. What a group does not know has a note with
  the number of objects.
- **8.9** The order of the objects changes only indices, lists in the order of the board, and which of equal places is
  named. JSON keeps every value, unknown and note.
- **8.10** One rule answers a question for all groups: whether a hole is plated (13.2), whether it is a via (16.1),
  whether a land is a pad (23.3), which copper is one conductor (22.1), which lines are conductors (11.6 to 11.8), which
  windows count (12.1), which holes are one row (3.3), and where a plated edge is (21.3).
