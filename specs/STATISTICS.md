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
- **2.4** `StatisticsOptions::inverted` names mask and silkscreen layers that are drawn the other way round.
- **2.5** Silkscreen is the ink on the board, less the holes. Ink over a mask opening counts, though many board houses
  clip it.
- **2.6** A mask or silkscreen layer that the source lacks gives `None`. One with nothing on it gives 0 for silkscreen and
  full cover for mask.

## PV-STAT-3 Drill list

- **3.1** `drills` counts the holes of pads, vias and the board by diameter, slot length, plating and layer span, with the
  objects they belong to. Plated holes come first, then through holes before others, then by size. A slot no longer than it
  is wide is a round hole.
- **3.2** Two equal holes at one place count once.
- **3.3** Slots of one width whose lengths differ by 2 µm or less are one row, because drill files round the ends of a
  turned slot.

## PV-STAT-4 Holes to plug

- **4.1** `to_plug` lists the holes that the source says are filled or plugged, on one side or both (PV-BOARD, via
  protection). Tented, covered and capped holes are not among them.
- **4.2** The depth of a hole goes from the outer face of its first copper layer to that of its last, from the stack-up. A
  through hole on a board without one has the board thickness; a blind or buried one has none.
- **4.3** The volume is the drilled area times the depth, without the plating. The total is `None` when one depth is unknown.
- **4.4** `to_plug` is `None` when the source says of no hole how it is closed. That is not the same as nothing to plug.

## PV-STAT-5 Thickness and build

- **5.1** The finished thickness is that of the stack-up over copper and mask when all its layers have a thickness, else
  `Board::thickness`, else 1.6 mm. `ThicknessSource` says which.
- **5.2** `build` lists the layers from top to bottom with thickness, material and figures. Copper beside a core is
  `CladCopper`; other copper is `Foil`. A dielectric is a `Core` or a `Prepreg` when the source says so, else `Dielectric`.
- **5.3** `Build::assumed` tells a stack that was made up from the thickness and the number of copper layers.

## PV-STAT-6 Saved

- **6.1** With the feature `serde` the statistics are saved and read back as JSON.

## Checked with

13 KiCad demo boards of two and four layers (KiCad 7.0.11) were compared with their own Gerber and drill files as
`gerber-tools` reads them: every area of a layer agreed within 0.3 %, and all drill lists were the same. Four of the boards and an
Altium one were also compared with a count of pixels, which agreed within 0.5 %.
