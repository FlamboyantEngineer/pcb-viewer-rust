# Display lists

`ecad-draw` turns a board or a sheet into a `Drawing`: flat primitives in layers, each tagged with
the item it came from. `ecad-svg`, `ecad-raster`, `ecad-egui` and part of `pcb-scene3d` draw from
it, so they show the same shapes. Model rules are in [CONVENTIONS.md](CONVENTIONS.md), text in
[FONTS.md](FONTS.md).

Sources: `crates/ecad-draw/src/`. Tests: `crates/ecad-draw/tests/`, mainly `draw.rs`,
`layer_coverage.rs`, `sheet_artwork.rs` and `selection.rs`.

## PV-DRAW-1 The list

- **1.1** Coordinates are `f32` millimetres with Y up, in board or sheet coordinates.
- **1.2** `Drawing::layers` runs from back to front. Within a layer, items are in drawing order.
- **1.3** A primitive is a fill (even-odd rings), a stroke (round caps and joins), a circle, a text or an
  image.
- **1.4** An `Item` has a colour, an `Owner` (pad, track, via, zone, component, symbol, pin, wire,
  label and so on), a net, and flags for clear items (PV-CONV-7.2), lettering and keep-outs.
- **1.5** Curves become chords within 5 µm; an arc uses 12 to 720 steps per turn.
- **1.6** A hairline (width 0) has a nominal width of 0.05 mm.
- **1.7** Dashed lines are cut into strokes: a dash of 11 line widths, a dot of 0.2, a gap of 4. A line
  that would need more than 20 000 marks is drawn solid.
- **1.8** `Drawing::mirrored` says that the view is from below. Coordinates stay in board coordinates;
  the renderer flips the picture.

## PV-DRAW-2 Boards

- **2.1** `board_drawing(board, &BoardOptions)` draws a board seen from `side`, top by default, with a
  margin of 2 mm around it.
- **2.2** From back to front: silkscreen, fabrication, courtyard, paste and mask of the far side; the
  copper, far side first; mask, paste, courtyard, fabrication and silkscreen of the near side; other
  layers; the outline; the holes.
- **2.3** Layers without items are left out, except copper.
- **2.4** Visible by default: copper, silkscreen, outline and holes. When the board has no silkscreen
  graphics on either side, the near side's fabrication layer is shown too.
- **2.5** Copper that is not on the near side is drawn with alpha 170 of 255.
- **2.6** Within a copper layer the order is zones, tracks, graphics, pads, vias, text.
- **2.7** A layer colour from the source wins over the built-in palette.
- **2.8** A zone without copper and a keep-out are drawn as dashed hairline outlines.
- **2.9** On a negative plane the antipad is 0.508 mm (20 mil) wide, since the model has no value for
  it. Where two plane areas overlap, the higher priority wins, then the area inside the other, then
  the later one.
- **2.10** Items are clipped to the stack regions that contain their layer. Flexible regions have
  their own substrate colour.
- **2.11** `board_drawing_with_drill_spans` also returns the copper span of each item in the `holes`
  layer.
- **2.12** `Board::outlines` and `cutouts` give the filled board area, `Drawing::substrate`. The outline
  layer shows the graphics on `Layer::BoardOutline`; without such graphics there is no outline line.

## PV-DRAW-3 Sheets

- **3.1** `sheet_drawing(sheet, &theme)` draws one sheet, `sheet_drawing_in` the same for one sheet
  instance, with its designators, units and page number.
- **3.2** `SheetTheme::kicad()` and `SheetTheme::altium()` set colours, line widths, frame, power
  symbols and label shapes after the two tools. `SheetTheme::for_format` picks one.
- **3.3** Lines are 0.1524 mm (KiCad) or 0.254 mm (Altium) unless the item says otherwise; buses are twice
  as wide.
- **3.4** A frame is drawn only when the paper size is known. The KiCad frame has zones of 50 mm and a
  108 × 32 mm title block; the Altium frame has 4 × 4 zones by default. A KiCad zone's label stands
  25 mm into the zone, also in a last, partial one, and is left out when that is outside the frame.
  The title block names ISO and ANSI sizes and calls any other `User`, as KiCad does.
- **3.5** Altium special strings (`=Title`, `=SheetNumber` and others) are resolved from the title block
  and the sheet's file name. One that names nothing is drawn as it is, in grey.
- **3.6** In the KiCad style a part that is not populated is greyed and crossed out in red.
- **3.7** Compile masks are drawn as a translucent area over their content.
- **3.8** Label parameters, harness connectors, text boxes, hyperlinks and images are drawn too.

## PV-DRAW-4 Picking

- **4.1** `Drawing::hit(point, tolerance, visible)` lists the owners at a point, best first: pins,
  pads, sheet entries and fields; labels and vias; tracks and wires; components and symbols; zones;
  sheet symbols. Within a group the smallest comes first.
- **4.2** Fields and pads are hit only inside their shape, without tolerance.
- **4.3** Items of a hidden layer, and pads and parts of the far side, are not picked.
- **4.4** A component is hit inside its courtyard, or its silkscreen or fabrication outline when it has
  none, and on its pads.
- **4.5** `intersecting` lists what a selection box touches.

## PV-DRAW-5 Triangles

- **5.1** `tess::Mesh2` holds the triangles of a layer for a GPU, with fills by the even-odd rule.
- **5.2** `needs_coverage_mesh` tells when overlapping translucent items must be drawn as one coat.

## Known gaps

- Solder mask is drawn as openings, not as a film.
- Mirrored outline-font text is mirrored in SVG and captures, not in the egui view
  ([VIEW-2D.md](VIEW-2D.md)).
