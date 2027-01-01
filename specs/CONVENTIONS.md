# Model conventions

The rules every value in `ecad-model` follows. Readers convert to them, and every crate that draws,
measures or exports relies on them. The other specifications link here instead of repeating them.

Sources: `crates/ecad-model/src/{geometry,layer,board,schematic}.rs`. Tests: the test modules in
those files, `crates/pcb-scene3d/tests/scene.rs` for component frames in 3D and
`crates/ecad-draw/tests/board_text.rs` for text.

## PV-CONV-1 Units and axes

- **1.1** Every length and coordinate is a `Coord`, an `i64` in nanometres. `mm(x)` and `mil(x)`
  convert and round to the nearest nanometre. 1 mil is `NM_PER_MIL`, 25 400 nm.
  `Point::lerp` preserves both endpoints exactly. A whole number of quarter turns keeps exact
  integer coordinates when they fit, and stops at the coordinate bounds otherwise. An empty
  bounding box meets no other box.
- **1.2** Board X points right and board Y points up, seen from the top of the board. Sheet Y points
  up too. A reader of a format whose Y points down negates Y.
- **1.3** Every angle is in degrees, counter-clockwise, in that Y-up frame.
- **1.4** The model does not move the origin. The board origin is where the source puts it, and
  coordinates may be negative. A sheet keeps its origin too; `Sheet::paper_origin` is the lower
  left corner of the paper.
- **1.5** Points are absolute. Pads, tracks, graphics and text are stored flat, in board
  coordinates; symbol graphics and pins in sheet coordinates. A primitive of a footprint names its
  part in `component`. A consumer never applies the footprint's transform to them again.
- **1.6** Points stay in board coordinates on both sides. A bottom-side pad, its rotation and its
  drill are where they are, seen through the board from the top. A view from below mirrors the
  whole picture, not single items.
- **1.7** Values with other units say so in their name or documentation: delays end in `_ps`,
  opacity and ratios are fractions, 3D model units are millimetres (PV-CONV-3).
- **1.8** `Shape::arc_through` makes an arc from its start, middle and end, and `Shape::start_mid_end` gives them back,
  to the nanometres of the points.
- **1.9** `SourceFormat::y_down` says whether the source tool shows Y pointing down, which only KiCad does. A reader
  of another tool says it in `SourceInfo::y_down`, which wins. `DesignFrame`
  (`Design::frame`) turns points and boxes of the model into the tool's millimetres and back; a box keeps its lower
  corner first. No other code decides about the direction of Y.
- **1.10** A `Color` is text as `#rrggbb`, and `hex_alpha` adds two digits for the alpha when it is not opaque. It reads (`FromStr`)
  `#rgb`, `#rrggbb` and `#rrggbbaa` in any case, and nothing else.

## PV-CONV-2 Component frame

- **2.1** `Component::position` is the placement origin and `Component::rotation` its angle,
  counter-clockwise as seen from the top, on both sides. Readers store it in `[0, 360)`.
- **2.2** On the top side the frame is `T(position) · Rz(rotation)`. A footprint point `(x, y)`, as
  drawn in the library with Y up, lies at `position + Rz(rotation) · (x, y)`.
- **2.3** On the bottom side the frame is `T(position) · Rz(rotation) · Rx(180°)`. The same point
  lies at `position + Rz(rotation) · (x, −y)`: the part is first flipped about its own X axis,
  then turned.
- **2.4** `Component::local_to_board` and `Component::board_to_local` are the only definition of
  2.2 and 2.3 in code.
- **2.5** Example: a bottom part at (10, 0) mm with rotation 90° has its footprint point (1, 2) mm
  at (12, 1) mm. The same part on the top has it at (8, 1) mm.
- **2.6** A reader whose format stores another angle for bottom parts converts it to 2.3.

## PV-CONV-3 3D model frame

- **3.1** A `Model3d` sits in the component frame of PV-CONV-2, raised to the surface of the
  component's side. Z points away from the board: up on the top side, down on the bottom side.
- **3.2** The bottom frame is a proper rotation (determinant +1). Models are turned over, never
  mirrored.
- **3.3** Inside that frame the model's transform is
  `translate(offset) · Rz · Ry · Rx · scale`: scale first, then X, Y and Z rotation, then offset.
- **3.4** `offset` is in nanometres, `rotation` in degrees about X, Y and Z. A model file's units
  are taken as millimetres before `scale`.
- **3.5** `ModelSource::Extruded` differs: its outline is in board coordinates, already placed.
  `standoff` and `height` are the distances of its lower and upper face from the board surface,
  growing away from the board on the component's side.

## PV-CONV-4 Pads and holes

- **4.1** `Pad::position` is the centre of the copper shape, not of the hole.
- **4.2** `Pad::rotation` is the pad's angle on the board. The component's rotation is already in
  it. Readers store it in `[0, 360)`. No further mirroring applies to a bottom pad.
- **4.3** The hole centre is `position + rotate(drill.offset, rotation)`. `drill.offset` is in the
  pad's own unrotated frame.
- **4.4** `drill.slot_rotation` is relative to the pad for a pad's drill, and a board angle for a
  free `Hole`.
- **4.5** `PadCopper::offset`, custom pad polygons and named corners (top-left and so on) are in the
  pad's own unrotated, Y-up frame.

## PV-CONV-5 Text

- **5.1** `Text::position` is the anchor. `h_align` and `v_align` say which point of the text box
  sits there.
- **5.2** `Text::rotation` is the angle the text is drawn at, about the anchor. Readers resolve
  rules such as keep-upright into this angle. A consumer draws it as is.
- **5.3** `TextStyle::mirrored` is final too: the glyphs run right to left on the page, about the
  anchor. Readers set it for bottom-side text that the source mirrors.
- **5.4** `TextStyle::height` is the size of the font in the source's terms. With
  `TextMetrics::KiCad` it is the text size, with `TextMetrics::Altium` the height of a capital.
- **5.5** `TextStyle::metrics` picks the glyph widths and the anchor rules of the source tool, so
  text covers the same area as there. See [FONTS.md](FONTS.md).
- **5.6** `line_spacing` multiplies the font's line pitch. Values that are not finite or not
  positive count as 1. `fit_width`, when positive, squeezes or stretches the text to that width.
- **5.7** `TextStyle::default()` is 1.27 mm high, left and bottom aligned, with KiCad metrics.

## PV-CONV-6 Layers

- **6.1** `Layer::Copper(0)` is the top copper and `Layer::BOTTOM_COPPER` (`Copper(255)`) the bottom
  copper, whatever the number of layers. Inner layers are `Copper(1)`, `Copper(2)` and so on, from
  the top.
- **6.2** A `LayerSpan` contains both of its ends and everything between them.
  `LayerSpan::THROUGH` is all copper. A span with an end that is not copper contains nothing.
- **6.3** `Pad::copper == None` means the pad has no copper on any layer.
- **6.4** Sided layers (silkscreen, mask, paste, fabrication, courtyard, adhesive) carry
  `Side::Top` or `Side::Bottom`.
- **6.5** `Layer::Mechanical(n)` counts from 1 as the source does; `Mechanical(0)` is KiCad's
  margin layer. `Layer::User(0..=3)` are KiCad's drawing, comment, Eco1 and Eco2 layers, further
  numbers are user layers.
- **6.6** A keep-out zone on `Layer::KeepOut` applies to every copper layer. Artwork on that layer is
  drawing only.
- **6.7** `Layer::key()` gives a stable name for use in files and SVG: `top_copper`,
  `inner1_copper`, `bottom_copper`, `top_silkscreen`, `board_outline`, `mechanical1`, `user1`,
  `keep_out`, `drill` and so on.
- **6.8** A `[T; 2]` indexed by side is always `[top, bottom]`.
- **6.9** A layer's key parses back to the layer (`FromStr`), in any case. A text that is no exact key is an error.
- **6.10** `Layer::from_alias` knows KiCad's fixed names, Altium's default names, the extensions of Protel fabrication files and
  short words such as `top`. It says nothing about a board.

## PV-CONV-7 Polarity

- **7.1** Items on a copper, silkscreen or drawing layer add material.
- **7.2** A `Graphic` with `clear` set removes material: only what was drawn before it on the same
  layer, in the order of `Board::graphics`. What comes after it is drawn normally.
- **7.3** A copper layer is negative only when `Board::negative_planes` lists it. Layer names carry
  no polarity.
- **7.4** On a negative layer the copper is the union of its zone outlines (the board area when there is
  none), less the tracks, arcs, fills, graphics and texts on the layer, less an antipad around every
  through pad and via of another net. A text takes away what it would draw on another layer: its letters, or the
  plate of a knockout text, whose letters stay copper. Where no face has the letters of an outline font, a view and a
  picture of pixels cut them out in the stroke font, or as `?` for a character that a face lacks; in SVG the letters are
  `<text>` for the fonts of the reader, and those of a knockout are strokes or `?`.
- **7.5** `Pad::mask` and `ViaMask::Open` describe openings: `true` or `Open` means the solder mask
  is open there. Graphics on a solder mask layer are openings too.
- **7.6** A keep-out (`keepout: Some(..)` on a zone or graphic) is never copper.

## PV-CONV-8 Strokes and fills

- **8.1** `Stroke::width` above 0 is that width; 0 is a hairline, the thinnest visible line; below 0
  the shape has no stroke.
- **8.2** Tracks and strokes have round ends and round joins.
- **8.3** `PathSegment::Arc::sweep` and `Shape::Arc::sweep` are signed: positive turns
  counter-clockwise. A contour is closed; its last point joins its first. A sweep beyond 360° counts
  as a full turn. An arc through three points whose ends are equal is the full circle on the diameter
  from there to the middle point.
- **8.4** Curves become chords only when drawn. `flatten(tolerance)` keeps the chords within
  `tolerance` nanometres of the curve, with 1 to 720 steps per arc. A tolerance that is not positive
  counts as 1 nm. Bounding boxes are those of the true curves; a contour without segments has none.
- **8.5** An outline's direction carries no meaning. Holes are given as holes.

## PV-CONV-9 Missing values

- **9.1** "No net" is `None`. A net never has an empty name.
- **9.2** Optional values are `None` when the source does not say; the field's documentation gives
  the value a consumer then uses. A missing mask or paste margin counts as 0.
- **9.3** Readers do not store numbers that are not finite. Consumers still tolerate them: a
  non-finite angle draws as 0 and a non-finite scale as 1 in the 3D scene. The helpers of
  `ecad_model::geometry` and `outline` count such an angle as 0 too, but an arc with one has no extent.
- **9.4** What a reader cannot represent it reports as a `Diagnostic`, with a code of the form
  `format.document.name` (`kicad.pcb.unsupported-item`), a severity and a message.

## PV-CONV-10 Diagnostics

- **10.1** A `Diagnostic` is made by `error`, `warning` or `info` with a code and a message, a whole sentence. The file, the
  line, the items, the layer, the place and the count go into fields of their own as well (`in_file`, `on_line`, `about`,
  `on_layer`, `at`, `times`), as far as they are known. No program needs to take a message apart.
- **10.2** The place is in model coordinates. In JSON the fields are left out when empty.
