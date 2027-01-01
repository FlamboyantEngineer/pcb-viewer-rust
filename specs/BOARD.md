# Board model

`ecad_model::board::Board`: everything on one printed circuit board. Units, frames, polarity and
layer numbers are in [CONVENTIONS.md](CONVENTIONS.md). Track lengths are in [LENGTHS.md](LENGTHS.md).

Sources: `crates/ecad-model/src/{board,footprint,layer,outline,geometry}.rs`. Tests: the test modules in those
files and `crates/ecad-model/tests`.

## PV-BOARD-1 Board and stack-up

- **1.1** `Board::thickness` is the finished thickness: the sum of copper, dielectric, adhesive,
  stiffener and solder mask layers. Silkscreen and paste do not count. Without a stack-up it is the
  source's value or `DEFAULT_BOARD_THICKNESS`, 1.6 mm.
- **1.2** `Board::stackup` lists the physical layers from top to bottom. An entry has a material, a
  thickness, a source name, and where known a logical layer, a colour, a relative permittivity and a
  loss tangent. The list may be empty.
- **1.3** `Board::copper_layer_count` is the number of copper layers. `Board::copper_layers()` lists
  them from the top and treats a count of 0 as 1.
- **1.4** `Board::layers` lists the logical layers in use, with source names and colours, in display
  order.
- **1.5** `Board::stack_regions` holds areas with a stack of their own, such as a flexible tail. Its
  `top` and `bottom` are heights of the structural faces, measured from the midplane of the primary
  board, positive toward the top. A uniform board has none.
- **1.6** `mask_color`, `silkscreen_color` and `finish` are set only when the source names them.
- **1.7** `Board::layer_named` finds a layer by its name in the source, its key or a common alias, in this order and in any case,
  and only one that the board has. An exact source name wins. `Board::layer_name` gives the source's name, or the key,
  and always leads back to the layer. `Board::source_layer_name` gives only the source's name, from the layer list
  or else the stack-up; the 2D and 3D views use it before words of their own.
- **1.8** `Board::new(copper_layers)` is an empty board with these layers and 1.6 mm. `Board::default()` has no thickness and
  no bottom copper. `Net`, `Track`, `Via`, `Zone`, `Graphic`, `BoardText`, `Text` and `NetLabel` have a `new` with what the
  thing cannot be without.

- **1.9** `Board::layer_pairs` lists layers that are the two sides of one thing only in this design, such as paired mechanical
  layers. `LayerInfo::function` says what a layer is for in the words of the source, such as `Vcut,Top` or `ROUT`,
  where the `Layer` does not say it.

## PV-BOARD-2 Outline

- **2.1** `Board::outlines` holds closed outlines, `Board::cutouts` the holes in them. Several
  outlines are a panel or several boards. An outline inside a cut-out is solid again.
- **2.2** `outline::assemble` builds closed contours from loose lines and arcs. Ends within
  `outline::DEFAULT_TOLERANCE` (10 µm) meet. Where loops meet at a point, or a line joins them, each
  closes on its own, whatever the drawing order. A segment given twice serves the loop on either side
  of it (boards that share an edge) and is otherwise used once. Bézier edges become chords within
  1 µm. Pieces that do not close are returned as open chains, not dropped silently, and
  `outline::assemble_counted` tells how many closed shapes were left out for having no area.
- **2.3** Contours nest by even and odd depth: depth 0, 2, … are outlines, 1, 3, … cut-outs. A contour
  is inside a larger one when any of its vertices is, more than 10 µm from the edge, so a notch flush
  with an edge or over it is a cut-out, and boards that only touch are separate outlines. Of two boards
  that overlap by more, the smaller reads as a cut-out.
- **2.4** `outline::board_regions` pairs each outline with the cut-outs directly inside it; a cut-out
  across the edge between two outlines belongs to both. A cut-out in no outline is a notch of every
  outline whose box it meets, except one that it surrounds: that board stays whole. A notch removes only
  what lies in the outline. `outline::board_polygons` gives the same as polygons, and every picture
  and the 3D scene draw this area.
- **2.5** `Board::bbox()` is the box of the outlines. A board without an outline takes the box of all
  its geometry, with an estimate for visible text; hidden text does not count. A board without
  geometry has an empty box. A contour without segments never counts, and a zone counts with its
  outline and its fill.
- **2.6** `Board::bbox_of` is the box around the copper of some parts and nets, and the positions of
  the parts, for looking at them. A footprint contributes its pads, tracks, vias, copper graphics and copper zones
  even when they have no net. Ancillary artwork, keep-outs and graphics that erase copper do not count.
  It is empty when the board has none of them.
- **2.7** `Outlines::open` has the two ends of each open chain, where a view can mark the gap.

## PV-BOARD-3 Nets

- **3.1** `Board::nets` is the only net list. `NetId` is an index into it.
- **3.2** `Board::net_by_name` and `Board::intern_net` scan the list. `NetInterner` does the same in
  constant time for readers. The first of two nets with one name wins, and an empty name gives `None`.
  `intern_net` has no `None` to give: for an empty name it stores nothing and returns `NetId::MAX`,
  which is no index into `nets`.
- **3.3** `Net::class` is the net class name, when the source has one. A net in several classes has them all in `classes`, the
  most important first, and that one in `class`. `all_classes` and `in_class` look at both fields.
- **3.4** `Board::diff_pairs` are pairs the source defines (`ValueSource::File`) or pairs found from
  net names (`ValueSource::Inferred`, see [LENGTHS.md](LENGTHS.md)).
- **3.5** `Board::test_points` are the pins that a fabrication data set names without a pad, with their part, net and place.
  Vias are not listed.

## PV-BOARD-4 Components

- **4.1** A `Component` has a designator, a value, a footprint name without library prefix, the
  library, a position, a rotation and a side.
- **4.2** `properties` keeps the source's own keys. `description` and `datasheet` in lower case are
  set as well when the source has these facts.
- **4.3** `do_not_populate`, `exclude_from_bom` and `board_only` are independent flags. A
  `board_only` part has no schematic symbol on purpose.
- **4.4** `uid` links the part to `SchSymbol::uid`, when the source has such a link; otherwise it is
  the part's own identifier. Placements of a sheet that is used several times can share one.
- **4.5** `height` is the body height, when the source states one.
- **4.6** `models` may hold several 3D models. A source is a path with its variables left in, the
  bytes of an embedded file (shared between placements), or an extruded outline.
- **4.7** `ModelFormat::from_path` recognises `step`, `stp`, `p21`, `stpz`, `stepz`, `stpa`, `igs`, `iges`, `wrl`,
  `vrml`, `wrz`, `gltf`, `glb`, `stl` and `obj` extensions without regard to case. A final `.gz` is passed over.
  `ModelFormat::split_name` keeps a trailing `.gz` with the format extension when renaming a model.
  Other names, including bare `step` and `step.gz`, give `Unknown`. What can be drawn
  is in [MODELS.md](MODELS.md).
- **4.8** `models` are the simplified models that show the part. `analysis_models` are detailed ones of
  the same part for analysis, such as one with its lead frame and die, in the same frame. `models_of`
  gives the set a `ModelSet` names, and the models for rendering where a component has no others.
- **4.9** `Component::id` and `Pad::id` are the source's own ids of the item, different for each and the same after a move or a
  new designator. A reader that has none leaves them empty. `Track`, `Via`, `Zone`, `Graphic`, `BoardText` and `Hole`
  have one too.
- **4.10** `exclude_from_position` marks a part that a file for a placement machine leaves out.
- **4.11** `net_ties` groups pads, by number, that copper of the part joins on purpose although each has a net of its own, such
  as the two ends of a printed coil. Pads of different groups are not joined.

## PV-BOARD-5 Pads

- **5.1** `PadShape` is one of circle, rectangle, oval, rounded rectangle, chamfered rectangle,
  octagon, trapezoid or custom polygons.
- **5.2** A circle uses the larger of width and height. An octagon cuts each corner by a quarter of the
  shorter side.
- **5.3** Chamfered corners are listed top left, top right, bottom left, bottom right. Corners that
  are not cut take `corner_radius`. A cut without length, or a side that two cuts leave none of, is not in the outline.
- **5.4** A trapezoid with a positive `delta.width` has the longer side at −X; with a positive
  `delta.height`, at −Y. The longer side has size + delta, the shorter one size − delta.
- **5.5** `layer_overrides` replaces shape, size and offset on single copper layers.
- **5.6** `Pad::copper_on(layer)` gives the copper on a layer: `None` outside the pad's span, and
  `None` when the hole is not plated and the land does not reach past it.
- **5.7** Kinds are SMD, plated through-hole, non-plated and connector. The default is SMD.
- **5.8** `Pad::default()` is a round pad of size 0 on all copper layers.
- **5.9** `die` adds a length and delay inside the package, with its origin (`ValueSource`).
- **5.10** `Board::pads_named` gives all pads of a part with one number, in the order of `Board::pads`.

- **5.11** `function` is the name of the pin that the pad is for, when the board says it.

## PV-BOARD-6 Mask and paste

- **6.1** `mask` and `paste` say per side whether there is an opening. `mask_margin` and
  `paste_margin` are effective values after inheritance; `None` counts as 0.
- **6.2** The paste opening along each pad axis is
  `size + 2 · (paste_margin + round(size · paste_margin_ratio))`.
- **6.3** `mask_geometry(side)` is the shape of the mask opening before the margin. A plated hole
  keeps the opening of its full pad where the outer land was removed.
- **6.4** A margin moves every edge by the same distance. Corner radii grow with it; chamfers and
  octagon cuts grow by `margin · (2 − √2)`. A shape that shrinks to nothing has no polygon. A
  corner that turns by more than 120° is clipped at twice the margin as it grows. With
  different margins along X and Y a trapezoid keeps its slant, and its short side ends at 0.
- **6.5** Custom pads grow piece by piece with mitred corners. A shrinking margin on overlapping
  pieces is an approximation. A piece that reaches a hole through a slit without width counts as
  an outline with that hole, so the slit stays closed.

## PV-BOARD-7 Tracks, vias and holes

- **7.1** A `Track` is a shape with a width on one layer: a line or an arc.
- **7.2** A `Via` has a diameter, a drill, a span and a net. `layer_diameters` overrides the diameter
  on single layers. A land exists on a layer only when it is larger than the drill.
- **7.3** `Via::mask` is `Covered` or `Open { diameter }` per side.
- **7.4** A `Hole` is a drill without pad. Its `span` is `None` for a hole through the board.
- **7.5** A slot has `slot_length` (end to end) and `slot_rotation`; the drill diameter is its width.
- **7.6** `Via::protection` says what closes the hole besides the mask artwork: `filled`, `capped`,
  and per side `plugged` and `covered`. Tenting stays in `mask`. For a blind or buried via the sides
  are the ends of its span. `Hole::protection` is the same for the holes of fabrication files.
- **7.7** `Via::ipc4761()` names the type of IPC-4761 (`Ia` to `VII`). `None` stands for an open via
  and for a mix without a type, such as a cap without a fill. Mask over a plugged or filled via does
  not change its type. `ViaProtection::from_ipc4761` goes the other way; a one-sided type needs the
  side.
- **7.8** `Hole::bare_pad()` gives an unplated hole through the board as an unplated pad without
  copper: a circle or, for a slot, an oval of the hole's size and direction, open to the mask on both
  sides. That is how a footprint library holds one. A hole that is plated, ends inside the board or
  has no diameter has none.

- **7.9** `Via::component` and `Hole::component` name the part that a via or a hole of a footprint belongs to.

## PV-BOARD-8 Zones

- **8.1** `Zone::outline` and `holes` are the drawn boundary, `fill` the poured copper as polygons.
  The model never computes a pour: a zone without `fill` has no copper, except on a negative plane
  (PV-CONV-7.4).
- **8.2** The zone with the higher `priority` wins where zones overlap.
- **8.3** A zone with `keepout` is a keep-out. `KeepOut` says for tracks, vias, pads, pours and
  footprints whether they are restricted; `KeepOut::ALL` restricts all five.
- **8.4** `Zone::settings` keeps what the source says about the fill of this zone alone: its clearance, its least width, how
  pads join it (solid, with a gap and spokes, the same for pads with a hole only, or not at all) and what becomes of
  islands. A value that is not there is up to the rules of the board. It is for a program that fills zones: the model and
  the pictures show `fill` as it is.

## PV-BOARD-9 Graphics and text

- **9.1** A `Graphic` is a shape on any layer with a stroke and an optional fill. On copper it may
  have a net.
- **9.2** `BoardText::role` marks designators and values.
- **9.3** `knockout` text is the gap in a filled plate. `frame` gives a text box its size; the text
  position is then the corner of the frame.
- **9.4** `text_bbox` estimates a box from the text height, the glyph width and the line spacing. It
  is for framing a view, not for measuring. `Board::bbox()` adds the plate of a framed knockout.

- **9.5** `Shape::lines` gives the lines along which a shape is drawn, with curves as chords. A closed one ends where it begins.

## PV-BOARD-10 Rules and signals

- **10.1** `length_rules` keeps length, matched length, skew and delay rules with the source's scope
  expression, and the nets the reader could resolve from it.
- **10.2** `xsignals` are signals from pin to pin that may cross series parts.
- **10.3** `rules::Rules` holds the clearance, the track width and the via sizes that new copper keeps, for all nets and by net
  class, and the distances to the edge and between holes. `Rules::of` gives those for a net: of its classes, the first
  that has a rule. `NetRule::pair` has the width and the gap of differential pairs, where the source has them. A `Board`
  does not carry the rules; a reader gives them beside it.
- **10.4** `Board::jumpers` lists pads that a part joins without copper on the board, and whether the source tool shows
  the wire. `Board::net_display` holds what a person chose in the source tool about the lines of the ratsnest: colours
  of nets, hidden nets, or all of it hidden. What is drawn from them is in [RATSNEST.md](RATSNEST.md).

## PV-BOARD-11 Stack-up

- **11.1** `Board::stack()` gives the build of the board as a `Stackup`: the layers from top to bottom, the finish of both
  sides, the plating, the build options and the spans that vias can have. `StackLayer::was` is the index that a layer
  had there, and `None` for a layer that was added since: a writer goes by it to tell a changed layer from a new one.
- **11.2** Without a stack-up in the source it is `Stackup::standard` for the thickness and the number of copper layers, marked
  `assumed`, with every copper layer that the board has. Copper, mask and silkscreen have their names in `Board::layers`
  where there are any. A finish that the source only names is on both sides.
  `Stackup::thickness` sums the layers before limiting the total to the range of `Coord`.
- **11.3** `Stackup::issues` finds errors (structural layers without a thickness, a permittivity below 1, a loss tangent
  outside 0 to 1, a figure that is not a number, a coating between copper layers, two copper layers with nothing between
  them, no copper or more than the 256 layers that can be numbered) and warnings (a layer over 10 mm, an odd number of copper layers, a
  build that is not symmetric). Each has a `kind` for programs, its layer and a sentence. `check_change` refuses a change
  that brings a new error, that moves or removes an outer copper layer, that names a layer twice or one that is
  not there, or that turns copper into something else. An error does not block when the board had one of the same kind on
  the same layer before, whatever the layer is called now and wherever it moved. An error on an added layer is new.
- **11.4** After copper was added or removed, `renumber` numbers the copper layers from the top, `moved_copper` tells where
  the old ones went and `moved_span` where a via span goes. A name that is only the number of a layer (`In2.Cu`, a key such
  as `inner2_copper`, and `Inner` with a number of an added layer) gets the new number. Names that a user chose stay.
  `Board::items_on_copper` counts what is in the way of removing a layer.
- **11.5** `Board::via_types` groups the vias by span, kind, hole, land, protection and mask, the most common first, and then
  lists the spans that the source allows and no via uses. A via is a micro via when the source lists its span as such, or
  when its hole is at most 0.15 mm wide and the layers between its ends are at most 0.25 mm thick and no
  thicker than the hole is wide. Otherwise its ends say whether it is a through, blind or buried via.
- **11.6** A dielectric can be a core or a prepreg. Every layer has the name of its material, can be locked, and holds
  the other electrical, thermal and mechanical figures of the source in `MaterialProperties`; what has no field goes into `other`
  by its own name. `StackEntry::known_material` finds published figures by the name of the material. They are never
  part of the design. `StackEntry::material_among` takes a list of a program's own materials first, by the whole name
  without regard to case, spaces and signs (`same_material`), and the published figures where those leave a gap. A figure
  that this version does not know is skipped when a board is read from JSON.
- **11.7** `Stackup::insert` adds a layer like the nearest one of its kind, with a name that is free and no glass style, and
  numbers the copper again. `Stackup::add_copper_pair` adds two copper layers around the middle, each with a dielectric. The
  board stays as thick when the thickest dielectric in the middle is thick enough and unlocked, and cores and prepregs
  keep taking turns. Adhesives and stiffeners keep their thickness. New copper is called by its place from the top:
  `In1.Cu` on a board with names of KiCad on copper, mask or silkscreen, its key in a standard build and `Inner 1`
  elsewhere. Where a name is taken it is `Inner` with the next free number from its place on. Only on a board with
  KiCad's mask or silkscreen `In1.Cu` stays all the same, because KiCad has the layer under that name whatever the user
  calls another one. A new dielectric gets the first free number. Names that differ in case, spaces and signs only are one.
  Design rules refer to the names in a file, so an `Inner 2` that was saved stays and a new pair takes the next free
  numbers: after `Inner 1` and `Inner 2` were saved, a pair between them is `Inner 3` and `Inner 4`. A KiCad board
  without a stack-up whose copper, mask and silkscreen all have names of the user looks like any other board.
  Dielectrics that were there keep their names, so the numbers of dielectrics need not be in order.
- **11.8** `StackupSupport` says what a file format stores of a layer of each material, of the finish, the plating and the build,
  how many copper layers it has and which layers can be added and removed. The crate that writes the format gives the
  value; the model has none for any format. `trimmed` gives a stack-up as it reads after it was written, `can_remove`
  why a layer has to stay, and `issues` the errors that come from the format. `Stackup::lost_in` lists the figures of
  materials that a file did not keep, by layer.
- **11.9** `table` gives what is known of the layers as columns with a title, a unit and a cell for each layer, and marks
  figures that are not from the design. `summary` describes the board and `via_notes` a make of vias, a line for each
  thing. `StackEntry::kind_label` has the words for a layer and `length_text` those for a thickness: µm below 1 mm, mm from
  there, or mil with three decimals.
- **11.13** `SurfaceFinish::kind` sorts the finish by its name as gold, tin, bare copper or unknown, for programs that
  colour it or choose a material. What it cannot tell is `FinishKind::Unknown` and not a guess.
- **11.14** `known_finishes` has a density for each common finish, and `SurfaceFinish::known_material` finds it by the name of the
  finish, or by its material where the name says nothing. It is a figure of the kind of finish and never part of the
  design. A finish of several layers has the density of those layers together, by volume, at a nominal thickness of each.
  The gold is a small part of it, except for hard gold, where the figure depends most on the thicknesses.

  | Finish | g/cm³ | From |
  | --- | --- | --- |
  | ENIG | 8.1 | 4.5 µm nickel, 0.07 µm gold |
  | ENEPIG | 8.2 | 4.5 µm nickel, 0.15 µm palladium, 0.05 µm gold |
  | Hard gold | 11.0 | 2.5 µm nickel, 0.8 µm hard gold |
  | Immersion silver | 10.5 | Silver |
  | Immersion tin | 7.3 | Tin |
  | HASL | 8.4 | Solder with 37 % lead, also when nothing says which solder |
  | Lead-free HASL | 7.3 | Tin with 0.7 % copper |
  | OSP | 1.3 | Crystals of benzimidazole (1.27); no density of the film is published |

  The layers: nickel with about 8 % phosphorus 7.9, between the 8.5 of very little phosphorus and the 7.75 of 10 to 11 %;
  plated nickel 8.9; palladium 12.0; gold 19.3; hard gold 17.5 (ASTM B488). The thicknesses lie in the ranges of the IPC
  finish specifications (IPC-4552 to 4556 and IPC-6012). `Lead-free` or `RoHS` stands for solder only in a name without
  another finish: `ENIG (RoHS)` is ENIG. A name that stands for several finishes, plain `Gold`,
  direct immersion gold and immersion nickel have no figure.
- **11.15** `SurfaceFinish::nominal_thickness` has the usual thickness of each of these: the sum of the layers above for ENIG,
  ENEPIG and hard gold, 0.25 µm for immersion silver, 1.2 µm for immersion tin, 0.4 µm for OSP and 10 µm for both kinds of HASL. The
  last is the least certain: solder is anything from 1 to 40 µm thick.

## PV-BOARD-12 Plating

- **12.1** `plated_edges` lists the plated parts of the routed edge. `EdgeContour` names an outline or a cut-out by index, `part` the
  two ends in the direction the contour is drawn, `None` for all of it. The contour is the finished edge: the copper lies inside it.
- **12.2** Its net, span and thickness are those the source gives. A net is not derived from the copper that meets the edge.
- **12.3** A castellated hole is a plated hole that the outline cuts. The model keeps the whole hole.
- **12.4** `plating` holds the thickness of copper on hole walls, caps and edges, and whether fills conduct. `None` is
  unknown and never a default. `Plating::is_unknown()` tells that there is none of it.

## Known gaps

- One material and one thickness hold for the fills, walls and caps of the whole board. No reader sets them, or
  `plated_edges`, yet ([plating-readers.md](../docs/plating-readers.md)).
- Teardrops, dimensions and tables have no type of their own. Readers
  turn them into graphics, text and polygons.
- There is no copper pour engine and no design rule check.

## PV-BOARD-13 Fabrication records

- **13.1** `Board::fabrication` has what a source states beside the geometry: the function and the definition of a land
  (`LandRecord`), and the function, the finished diameter and the file of a hole (`HoleRecord`). An owner has at most one record of
  each kind.
- **13.2** `Evidence` tells whether the plating or the span of a hole is stated, inferred by the reader or unknown.
  `DiameterBasis` tells whether its diameter is that of the finished hole or of the drill. A hole without a record
  is as the model says: its plating and span count as stated, and its diameter is that of the finished hole.
- **13.3** `FabricationData::thickness` is the thickness that the source states, and `assumed_layers` are the layers of
  the stack-up whose thickness the reader filled in. The detailed statistics take such a thickness as unknown, and
  `Board::thickness` too when there are any, because it can be the sum with them. `BoardStatistics` uses the values and says that
  they are assumed. `drawn_texts` has the layer, place and height of each text that became graphics. `finishes` has the figures
  of the surface finish of each side, such as its density.
- **13.4** `unstated` lists the functions of lands that the reader cannot tell from others.
- **13.5** It is not saved when it is empty, and boards that were saved without it are read.

## PV-BOARD-14 Footprints

- **14.1** `Board::footprint_of` gives one part as a footprint: a board with that component at the origin, on the top side and
  not turned, and all that belongs to it. What only the placed part has stays behind: designator, value, properties, nets, pin
  names and ids. The text of an inscription stays as it is on the board.
- **14.2** `Board::place_footprint` puts such a board on another one, at a place, an angle and a side. Taken off again, it is the
  same footprint; at an angle that is no quarter turn points can be off by the rounding to a nanometre, and a rectangle
  that is drawn becomes a polygon.
- **14.3** On the bottom side mask, paste, corners, tapers, custom copper, holes, spans and texts are mirrored. An inner copper
  layer counts from the other side of the board, and `Board::layer_pairs` change places. `Board::flipped_layer` gives
  the other side of a layer; a layer without one stays.
