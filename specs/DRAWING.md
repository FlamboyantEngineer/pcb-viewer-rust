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
- **1.3** A primitive is a fill (an outline and holes, 1.9), a stroke (round caps and joins), a
  circle, a text or an image.
- **1.4** An `Item` has a colour, an `Owner` (pad, track, via, zone, component, hole, graphic, text,
  symbol, pin, wire, label and so on), a net, and flags for clear items (PV-CONV-7.2), lettering and keep-outs.
- **1.5** Curves become chords within 5 µm; an arc uses 16 to 720 steps per turn, an ellipse 48 to
  720, a Bézier 24 to 720. The round ends of a stroke have at least 12 per turn.
- **1.6** A hairline (width 0) has a nominal width of 0.05 mm.
- **1.7** Dashed lines are cut into strokes: a dash of 11 line widths, a dot of 0.2, a gap of 4. A line
  that would need more than 20 000 marks is drawn solid. A line thinner than 0.1 mm has the dashes
  of one 0.1 mm wide.
- **1.8** `Drawing::mirrored` says that the view is from below. Coordinates stay in board coordinates;
  the renderer flips the picture.
- **1.9** A fill covers the points its outline (the first ring) winds around a non-zero number of
  times, less every point that a hole (any further ring) winds around. So both lobes of an outline
  that crosses itself are filled, holes that overlap or repeat remove their area once, and a hole
  outside the outline removes and adds nothing. The drawings of boards and shapes hold such polygons
  as separate simple fills, for which every fill rule gives the same picture;
  `tess::resolve_fill` does the same for other rings.
- **1.10** `Owner` is a type of `ecad-model`, so that an analysis can answer for what is drawn.
  `Owner::net` and `Owner::component` give the net and the component behind a board owner: the
  component of a pad, track, via, hole, zone, graphic or text that is part of a footprint. An index the board
  does not have, and an owner on a sheet, give `None`.
- **1.11** With the feature `images`, `Image::pixels` reads an embedded PNG, JPEG or BMP, told by its
  bytes and not by its stated type, and makes it smaller than a side the caller names. An image
  over 8192 pixels a side or 64 MiB, a damaged one and any other format give `None`.
- **1.12** An `Owner` is written as its kind and indices, `pad-12` or `pin-3-7`, and reads back from that text.
- **1.13** `Drawing::new(layers, background)` makes a drawing of layers the host filled, framed by their items. The other
  fields are empty.
- **1.14** `DrawLayer::grid` is a grid behind a layer, inside the frame, with every tenth line stronger. It is
  counted from its `origin`, or from the top left corner of the frame, as on paper. Its `color` is that of the
  strong lines; the others have 45 % of its opacity. A sheet has the grid that its file shows.

## PV-DRAW-2 Boards

- **2.1** `board_drawing(board, &BoardOptions)` draws a board seen from `side`, top by default, with a
  margin of 2 mm around it.
- **2.2** From back to front: silkscreen, fabrication, courtyard, paste and mask of the far side; the
  copper, far side first; mask, paste, courtyard, fabrication and silkscreen of the near side; other
  layers; the outline; the plated edges (PV-DRAW-9); the holes; the ratsnest (PV-RAT-2), when asked for.
- **2.3** Layers without items are left out, except copper.
- **2.4** Visible by default: copper, silkscreen, outline and holes. When the board has no silkscreen
  graphics on either side, the near side's fabrication layer is shown too.
- **2.5** Copper that is not on the near side is drawn with alpha 170 of 255 (`BoardColors::rear_copper_alpha`).
- **2.6** Within a copper layer the order is zones, tracks, graphics, pads, vias, text.
- **2.7** The colour of a layer is the one in `BoardColors::layers`, or else that of the source unless
  `source_layers` is off, or else that of the built-in palette.
- **2.8** A zone without copper and a keep-out are drawn as dashed hairline outlines.
- **2.9** An antipad is cleared by the rule of fills (1.9). On a negative plane it reaches `Board::plane_clearance` beyond
  the hole, or 0.508 mm (20 mil) where the source sets none. It is one value for the board: rules for single nets or holes are not in the model. Where two plane areas overlap, the higher priority wins, then the area inside the other, then
  the later one.
- **2.10** Items are clipped to the stack regions that contain their layer. Via lands, texts and
  dots (strokes without length) are kept or left out whole, by their centre. Flexible regions have
  their own substrate colour.
- **2.11** Every item in the `holes` layer has the pad, via or hole of the board as its owner, which also says the copper
  layers it goes through.
- **2.12** `Board::outlines` and `cutouts` give the filled board area, `Drawing::substrate`. The outline
  layer shows the graphics on `Layer::BoardOutline`; without such graphics there is no outline line.
- **2.13** An open hole is dark when plated and cyan, KiCad's colour, when not: without copper around it a dark
  hole would not show on a dark board. A closed hole is grey-beige when filled, copper-coloured when filled and
  capped, and dark grey-brown when only plugged (`board::hole_color`). Mask over a hole does not change it.
- **2.14** `Drawing::seen_from(board, &options)` turns a drawing into what `board_drawing` gives with
  these options, such as the other side. The layers change order, colour and default visibility;
  their items are neither made again nor copied.
  Its colours become those of the options, which the holes, the pad labels and the areas under the layers follow.
  The ratsnest stays as it was drawn.
- **2.15** `DrawLayer::layer` is the board layer a drawing layer shows, `None` for the holes, the ratsnest,
  the pad labels and a sheet; `Drawing::layer_of` finds it. `DrawLayer::is_chosen` says whether a picture
  of some layers shows it: the holes follow their own switch, and without a choice the layers
  visible by default are shown. A layer has the name the source gives it (PV-BOARD-1.7), or words
  such as `Top copper`.
- **2.16** `Drawing::physical_order(board)` lists the layers from the top face down, the same from
  either side: the stackup, then `Board::layers`, each in the order of the source, then the rest,
  the holes last.
- **2.17** `BoardOptions::colors` (`BoardColors`, by default `BoardColors::kicad()`) holds every colour of a board
  drawing except those of the ratsnest: background, board area, flexible areas, layers, plated edges, the five kinds of holes and the
  text on pads with its rim. Alpha 0 paints nothing. Text keeps a colour of its own from the source.

## PV-DRAW-3 Sheets

- **3.1** `sheet_drawing(sheet, &theme)` draws one sheet, `sheet_drawing_in` the same for one sheet
  instance, with its designators, units and page number. The designator of a part with several units
  ends in the unit's letters: A to Z, then AA, AB and so on. `${REFERENCE}` in a KiCad symbol's
  fields and text boxes is the designator in that instance.
- **3.2** `SheetTheme::kicad()` and `SheetTheme::altium()` set colours, line widths, frame, power
  symbols and label shapes after the two tools. `SheetTheme::for_format` picks one.
- **3.3** Lines are 0.1524 mm (KiCad) or 0.254 mm (Altium) unless the item says otherwise; buses are twice
  as wide.
- **3.4** A frame is drawn only when the paper size is known and `SheetTheme::page_frame` is on (it is). In both styles
  `Sheet::frame` can leave out the border or the title block and set the colour. Without a frame the paper is still the
  area to frame. The Altium frame has 4 × 4 zones by default.
  A sheet in the KiCad style gets this library's own frame:
  - a double border, 10 and 12 mm inside the paper, with a tick between its lines every 50 mm from
    the top left corner;
  - columns numbered from the left, rows lettered from the top. The label stands in the
    middle of its zone. The last zone takes what is left; below 5 mm it has no label;
  - a title block 100 mm wide in the lower right corner: a table with a caption and a value in each
    cell. From the bottom its rows are file, revision, size and page; sheet path and date; the title;
    then the company and up to nine comments (`Note`), each only when it is set;
  - the size is the ISO or ANSI name of the paper, `User` for any other. The page is the number, or
    `2 / 5` when the number of sheets is known;
  - a value too long for its cell is written smaller (line breaks and tabs count as spaces), and rows
    that do not fit the page are left out;
  - a line of the border is left out when the paper has no room for it, and with the inner one the
    zones and the title block.
- **3.5** Altium special strings (`=Title`, `=SheetNumber` and others) are resolved from the title block
  and the sheet's file name. One that names nothing is drawn as it is, in grey. They and Altium's
  title block take the canonical key (`title`) before the source's own parameter (`Title`), and the
  page number of the sheet instance.
- **3.6** A part that is not populated is greyed and crossed out in red when `SheetTheme::mark_unfitted` is on, as in
  the KiCad look. The Altium look has it off.
- **3.7** Compile masks are drawn as a translucent area over their content.
- **3.8** Label parameters, harness connectors, text boxes, hyperlinks and images are drawn too. A
  hyperlink is underlined over the width of its text, at any angle.
- **3.9** In the KiCad style a global label is a flag around its text, starting at the anchor and
  running the way the label's angle says. With letters of height `h`:
  - the margin around the text is `0.375 h`;
  - the box is as long as the text, two margins and a pen, and reaches `h / 2`, a margin and a pen to
    either side of its axis. The pen is the one PV-FONT-1.2 gives for the text;
  - the length of stroke text is its advance width less a fifth of a glyph width, plus three pens;
    outline text counts with its advance width;
  - a nose, `h / 2` and a margin long, is put on the end at the anchor (input), on the far end
    (output) or on both (bidirectional, tri-state); other shapes have none;
  - the text begins one margin after the anchor, `0.75 h` further when there is a nose there, and is
    centred `0.0715 h` below the axis. It is upright: horizontal, or reading upwards on a vertical
    flag.
- **3.10** In the KiCad style, text above or below a pin is anchored 0.3556 mm (14 mil)
  from the pin centre line. This matches KiCad 11 SVG plots with the default 6 mil line.
- **3.11** In the KiCad style a stacked pin (PV-SCH-4.7) shows its numbers as KiCad 10 and 11 do:
  - all of them in brackets on one line, if that is no longer than the pin or 1.27 mm, or the list is one range;
  - else one below the other, 1.3 text heights apart, between two braces. The column is above the pin, left of a
    vertical one, and changes sides with a mirrored symbol. Below a name on the pin it stays below;
  - or, as the symbol asks, the lowest number alone, with an icon of three bars, with the icon and the
    count in smaller figures, or the icon alone. A line longer than the pin moves toward its free end;
  - the icon is also drawn beside the pin name when the symbol asks for it.
- **3.12** In the Altium style a pin with `pad_numbers` shows those pads, separated by a comma and a space, in
  place of its number. Past them, toward the free end of the pin, comes its own number in grey, in
  parentheses and 0.6 times as high, with the tops of both lines level. Measured on a picture of Altium's
  symbol editor.
- **3.13** `symbol_drawing(symbol, unit, &theme)` draws one unit of a library symbol as on a sheet without paper, or
  gives `None` for a unit it does not have. Its pins are `Owner::Pin` of symbol 0.
- **3.14** In the KiCad style the first visible pin of several in one place (PV-SCH-4.10) writes all their
  numbers, and a pin with several `pad_numbers` writes those pads, on one line separated by commas. KiCad itself
  shows one number there. A line longer than the pin is written smaller, down to 0.6 of the height, and the
  rest runs past the free end, not into the body. More than 8 numbers and ranges are the lowest number, the
  icon of a stack and the count.
- **3.15** A probe of a circuit simulation (PV-SCH-7.5) is a flag whose tip is on its point, with the sign of what it
  measures (`V`, `I`, `P`, `V+`, `V-`) inside and its name and value beside it. It has its own colour, or blue for
  voltages, red for currents and violet for powers. An inactive one is faded toward the paper of its sheet. Its owner is `Owner::Probe`.

## PV-DRAW-4 Picking

- **4.1** `Drawing::hit(point, tolerance, visible)` lists the owners at a point, best first: pins,
  pads, sheet entries and fields; labels, probes, vias and holes; tracks and wires; components and symbols;
  zones; graphics and texts of a board; sheet symbols. Within a group the smallest comes first.
- **4.2** Fields and pads are hit only inside their shape, without tolerance.
- **4.3** Items of a hidden layer, parts of the far side and pads that are only on the far side are not picked. A pad
  with a hole or with copper on the side in view is, whichever side its part is on.
- **4.4** A component is hit inside its courtyard, or its silkscreen or fabrication outline when it has
  none, and on its pads.
- **4.5** `intersecting` lists what a selection box touches, `enclosed_in` what lies wholly inside one.
- **4.6** `Owner::kind` is the kind of an object and `OwnerKinds` a set of kinds. A view that lets a
  person choose what can be picked takes the first owner of a hit that `OwnerKinds::allow`s, for the
  pointer and for a click alike.
- **4.7** `Bounds::around` is the box around several owners, for framing them.
- **4.8** A hole of the board, and a graphic or text that is part of no footprint, are owners of their own. Artwork of a
  footprint is picked as its component. Texts, graphics, junctions, no-connects and buses of a sheet have no owner.

## PV-DRAW-5 Triangles

- **5.1** `tess::Mesh2` holds the triangles of a layer for a GPU, with fills by the rule of 1.9. In the one
  coat of a layer, ink lies over all that was drawn before it, whatever its colour.
- **5.2** `needs_coverage_mesh` tells when overlapping translucent items must be drawn as one coat.
- **5.3** What reaches further than 1 km from the origin, or is not finite, has no triangles, and the rest of its layer
  has.
- **5.4** The mesh of a layer takes a stroke as one area where its pen is much wider than its chords are long, so that
  a curve with a very wide pen does not hold up the view. The area is the same.
- **5.5** The triangles of one coat do not lie over each other by more than the rounding of their corners, so that
  translucent ink has one shade: an area is divided in double precision, and the corners are rounded to single precision after it.
- **5.6** An area with more than 512 holes is cut in parts before it is divided into triangles, in 2D and in 3D alike
  (`tess::triangulated`), since the time for one part rises faster than the number of its holes. The area is the same.

## PV-DRAW-6 Line endings

- **6.1** An open graphic (line, arc, polyline, Bézier) can carry a figure at either end. Closed
  shapes and outlines that are not stroked have none. The size along and across the line is given;
  when only one is, the other equals it; when none is, both are five line widths.
- **6.2** The figure sits on the original end point and is turned to the direction in which the shape
  leaves there: the exact tangent of an arc, the end segment of a line or polyline, and for a Bézier
  the direction from the point one covered length (6.5) back on the curve. An open arrow looks its
  whole length back.
- **6.3** Figures: an arrow is a filled triangle with its tip on the end point; an open arrow is the
  two sides of that triangle that meet at the tip; a circle is a filled ellipse and a square a filled
  rectangle, both centred on the end point.
- **6.4** With a pen of its own a closed figure is outlined with that pen as well as filled. An open
  arrow is stroked with its own pen, or else with the line's. Figures are never dashed.
- **6.5** The line stops where the figure covers it: the whole length of an arrow, half that of a
  circle or square, nothing for an open arrow, less half the figure's own pen. A line shorter than
  what its two figures cover is not drawn. A polyline gives up at most its first and last segment.

## PV-DRAW-7 Pad labels

- **7.1** `board::pad_labels(board, layer)` places the number and net of each pad with copper on a layer:
  in the middle of that copper, turned and offset with the pad. In free-form copper and trapezoids it
  is the point farthest from the edges. A negative plane has no pad lands to label. A label is
  omitted where its centre falls in a region without that foil.
- **7.2** A pad without a number has no label. A thermal via or other small pad needs no label when
  the label centre on that layer lies in a larger pad of the same number and component.
- **7.3** `PadLabel::lines` gives the lines that fit between a smallest and a largest font size: the
  number, and the net below it where both fit. The net drops out first. An empty size range or a
  maximum of zero gives no lines.
- **7.4** `BoardOptions::pad_labels` (off) writes the numbers, or numbers and nets, of the side in view in
  the layer `pad_labels` over all others: in `BoardColors::label` (white) with a rim (black), readable from that side, and not
  pickable.

## PV-DRAW-8 Stack-up from the side

- **8.1** `stackup::side_view(stack, vias, options)` draws the layers of a `Stackup` one below the other. A core has a
  diagonal hatch and a prepreg a dashed line. Copper, coatings and the finish have their own colours, or those of the source. A bare
  pad at the left shows the finish on both sides. `layer_color` gives the colour of a layer, for a list beside the picture.
- **8.2** A thick layer is higher than a thin one, but all are high enough for a line of text. With `true_scale` the heights
  are in the ratio of the thicknesses, and the text beside them is moved apart and joined to its layer by a line.
- **8.3** Each make of vias (PV-BOARD-11.5) goes from its first to its last copper layer, with its plating, fill, cap, plugs,
  lands and mask openings. A micro via narrows and stops on the copper it reaches. Below it are its kind, copper layers,
  hole, land, protection and count.
- **8.4** The table has a column for each thing that at least one layer has. Below it are the total thickness, the
  finish, the plating and the build options. Its texts, and those below the vias, are the ones of PV-BOARD-11.9. Columns are as wide as their letters are drawn, and a line break in a text of
  the source becomes a space.
- **8.5** With `typical`, gaps in the table are filled with the figures of `StackOptions::materials` and published ones, in italics and with a note that
  they are not from the design.
- **8.6** At most `max_vias` makes of vias are drawn, and a note counts the others.
- **8.7** A layer is owned by `Owner::StackLayer` with its index in the stack-up, in the picture and in the table. A make of
  vias is owned by `Owner::Via` with one via of it.
- **8.8** With `compact` the picture is just as wide as asked for, from 24 units, whatever is in it, so that a narrow pane has text of a size
  that it chooses. Each layer has one line, with its name at the left, shortened to a third of the width, and its thickness at
  the right. Below a via are its kind and its copper layers. Vias that do not fit side by side are counted in a note.

## PV-DRAW-9 A selection and highlighted nets

`ecad_draw::emphasis` has what a view paints over a drawing as triangles in millimetres, for a renderer of any kind.
[The 2D view](VIEW-2D.md) draws the same.

- **9.1** `net_coats` gives the artwork of each net on a layer in its own colours, to be painted over the dimmed layer.
  Clear items cut the artwork that was drawn before them, and no other.
- **9.2** `Selected` has the selected objects on the layers that are shown. `lifted` paints them again in lighter colours, as a
  board shows them, and `glow` with a rim of light behind lines and texts, as a sheet does. Filled areas of a sheet are left
  out of it, as they would hide what lies on them: `add_glow` and `lit_background` are for them. A through pad is drawn once, on
  the foremost layer shown, with its hole open.
- **9.3** `trace` draws a line around objects, each pad and via once.

## PV-DRAW-10 Measuring

`ecad_draw::measure` finds what a person means by a point of a drawing, for a view that measures (PV-V2D-6).

- **10.1** `Drawing::place_near` gives the nearest centre (of a pad, via, hole or circle), end, corner or middle of a
  side within a reach, and only without one of these the nearest place on a centre line or an edge, within 0.6 of the
  reach. Without any it is the point itself. A turn of 30 degrees or more is a corner; the chords of a curve have
  neither corners nor middles. The side of a line is an edge only where no other part of that line lies over it, as
  the next leg does on the inner side of a bend: there it is the side of that leg. So the edge of a curve has no gaps
  between its chords. The edge of the substrate counts too. Hidden layers, texts, pictures, the dashes of
  keep-outs and missing connections do not.
- **10.2** `Drawing::object_at` gives the object under a point: of several one on the layer that the host prefers, then
  a pad, a via or a hole before the track that ends in it, the copper of a pad or a via before its drill, then the smallest, then the one in front. A pad that is only
  on the far side goes before what is on its own layer and not before what lies over it. The tolerance only helps with
  what is thinner than it. All items of a pad, via, track, zone, hole or graphic on a layer are one object, and so is the edge of the board with its cut-outs (`BOARD_EDGE`). The artwork of a
  component is taken item by item.
- **10.3** `Drawing::gap` is the least distance between two objects from edge to edge, with the nearest points and a
  tolerance: 5 µm for each of the two that is a curve drawn as chords (1.5), and none for straight edges, round pads, vias and
  the ends of tracks. It is 0 when they touch or when one lies within the other. Of places that are equally near, as along
  parallel edges, it is one.
- **10.4** The distance is seen from above, so objects on different layers can be compared. An object that is on the
  layer of the other one too, such as a via, is measured there. A hole is not the copper around it. The board ends at its edge or at
  the middle of its outline. What clear items take away is no part of an object.
- **10.5** For another drawing of the same board, `Drawing::has_place` tells whether a place of the same kind is still
  where one was, on a layer that is shown or hidden and whatever else lies there, and `Drawing::object_again` finds the
  object that is where one was, also when its number has changed.

## Known gaps

- Solder mask is drawn as openings, not as a film.

## PV-DRAW-9 Plated edges

- **9.1** A board with plated edges has the layer `edge_plating` between the outline and the holes: a line in the colour
  of copper (`BoardColors::edge_plating`) along each plated part of a contour, with its net. It is at least 0.2 mm
  wide, because plating of some 20 µm would not be seen. Measuring takes it, like the outline, without its width.
  A board without plated edges has no such layer.
- **9.2** A picture of chosen layers has the plated edges when the outline is one of them.
- **9.3** `board::edge_plating` gives the edges that the 2D and 3D pictures show: `Board::plated_edges` where the source has them.
- **9.4** When a source says only that the edge is plated (`BuildOptions::edge_plating`), they are the parts of outlines
  and cut-outs that copper of one net reaches on the top and on the bottom, as a fabricator asks for it. Copper reaches
  the edge when it is there 0.05 mm inside. Copper without a net goes with any. Pads, vias and texts do not count, nor do
  parts shorter than 0.5 mm, including whole contours of that size. The estimate probes every chord at intervals
  up to 0.25 mm. For contours longer than 250 m the interval grows with the perimeter to bound the work.
- **9.5** When no copper reaches an edge that way, it is every outline as a whole, without the cut-outs.
- **9.6** The name of the layer and `EdgePlating::place` tell an estimate from what the source states. `Board` keeps
  only what is stated.
