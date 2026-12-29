# Board statistics

`ecad_model::statistics` (feature `statistics`) gives what a board house asks about a board: areas of copper, exposed
copper, solder mask and silkscreen, the drill list, the holes to plug, the finished thickness and the layers of the build.

Sources: `crates/ecad-model/src/statistics.rs` and `statistics/`. Tests: `crates/ecad-model/tests/statistics.rs`,
`crates/ecad-draw/tests/text_graphics.rs`.

A figure that the source does not give is `None`, never 0.

## PV-STAT-1 Areas

- **1.1** `BoardStatistics::board_mm2` is the area inside the outlines and outside the cut-outs, with drilled holes counted
  as board. It is `None` without an outline.
- **1.2** The copper of a layer is the union of its tracks, arcs, zone fills, pads, via lands and graphics, so copper that
  overlaps counts once. What lies off the board does not count. Without an outline everything counts.
- **1.3** Graphics apply in their order: a clear one takes away what was drawn before it, and nothing later.
- **1.4** Drilled holes are taken out of every area at their drill size, on the layers that they pass. The thickness of
  the plating does not count. A cap keeps the copper of the two end layers whole. With
  `StatisticsOptions::subtract_holes` off the areas are those of the artwork.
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

- **1.7** An area of the board with a stack of its own that lacks a layer has no copper and no board on that layer.
- **1.8** Each `Surface` has the covered area and its inverse, `uncovered_mm2`: the rest of the face it lies on. For copper
  the face is the drilled board; for mask, exposed copper and silkscreen it also has the mask that spans holes. With
  `subtract_holes` off it is the board. The inverse is `None` without an outline.
- **1.9** A chord is at most `StatisticsOptions::tolerance` (1 µm) from its curve, and round pads, holes and line ends have
  the exact area of their circle.

## PV-STAT-2 Solder mask, exposed copper and silkscreen

- **2.1** The openings of a solder mask are the graphics on its layer with those of pads and vias. The mask is the rest of
  the board.
- **2.2** Exposed copper is the outer copper, less the holes, inside the openings. It includes open vias and
  copper that a drawing opens, not only pads.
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
- **3.2** Two equal holes at one place count once. A span from the bottom up is the same as the one from the top down,
  which is the one that is given.
- **3.3** Slots of one width whose lengths differ by 2 µm or less are one row, because drill files round the ends of a
  turned slot.

## PV-STAT-4 Holes to plug

- **4.1** `to_plug` lists the holes that the source says are filled or plugged, on one side or both (PV-BOARD, via
  protection). Tented, covered and capped holes are not among them.
- **4.2** The depth of a hole goes from the outer face of its first copper layer to that of its last, from the stack-up. A
  through hole on a board without one has the board thickness; a blind or buried one has none. In an area with a stack of its
  own it is that of PV-STAT-13.6.
- **4.3** The volume is the drilled area times the depth, without the plating. The total is `None` when one depth is unknown.
- **4.4** `to_plug` is `None` when the source says of no hole how it is closed. That is not the same as nothing to plug.

## PV-STAT-5 Thickness and build

- **5.1** The finished thickness is that of the stack-up over copper and mask when all its layers have a thickness, else
  `Board::thickness`, else 1.6 mm. `ThicknessSource` says which. `BoardStatistics` shows the build as the model has it, so
  here and in 4.2 and 5.2 the thicknesses in `FabricationData::assumed_layers` count as they are. In the detailed statistics
  they are unknown.
- **5.2** `build` lists the layers from top to bottom with thickness, material and figures. Copper beside a core is
  `CladCopper`; other copper is `Foil`. A dielectric is a `Core` or a `Prepreg` when the source says so, else `Dielectric`.
- **5.3** `Build::assumed` tells a stack that was made up from the thickness and the number of copper layers.

## PV-STAT-6 Saved

- **6.1** With the feature `serde` the statistics are saved and read back as JSON.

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
  boundary turns towards itself, as at the end of a track, has no width. Nothing is measured from `reach_mm` on.
  The boundary across a place is where it stops the circle, up to 30 degrees from the place opposite. So two sides up to 30
  degrees out of parallel face each other, and the sides of a wider corner do not. A taper is measured down to its narrow
  end, where the circle touches both sides and the end: it is wider there than the end is long, by 9 % for sides 10 degrees
  out of parallel and up to 30 % for 30 degrees. That place is found within 1 % of its width. Sides more than 8 degrees out of
  parallel that run together into a point have no width, because it would only tell how near to the point the place is.
- **7.6** Local values are taken over cells of one size that start at the lower left corner of the board.
- **7.7** A `DetailOptions::sample_mm` or `reach_mm` that is not above 0 has its default, a step is at least 1 µm and the reach at
  most 1 m.
- **7.8** `Board::fabrication` (PV-BOARD-13) has what the source states of lands, holes and the thickness. What it does not state
  is unknown in the statistics, and the notes of the part say so.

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
