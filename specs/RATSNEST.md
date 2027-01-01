# Ratsnest

The lines between copper of one net that is not joined yet. Neither KiCad nor Altium Designer stores them: both work
them out from the nets and the copper, and so does `ecad_model::ratsnest`. `ecad-draw` makes layers of them and
`ecad-egui` shows them at one width at any zoom.

Sources: `crates/ecad-model/src/ratsnest/`, `crates/ecad-draw/src/board/ratsnest.rs`,
`crates/ecad-egui/src/canvas/ratsnest.rs`. Tests: `crates/ecad-model/src/ratsnest/tests.rs`,
`crates/ecad-draw/tests/ratsnest.rs`, `crates/ecad-egui/tests/ratsnest.rs`.

## PV-RAT-1 Missing connections

- **1.1** `Ratsnest::of(board).open` holds the lines of least total length that join all pieces of copper of each net: one
  less than there are pieces. Among lines of one length the lower coordinates win, so the order of the objects in the
  board does not matter. Lines are sorted by net.
- **1.2** Copper of one net on one layer that touches, or is at most 1 µm apart, is one piece. Lines run between the centres
  of pads and vias, the ends of tracks and arcs, and the corners of pours and graphics.
- **1.3** A via joins the copper layers of its span and a pad with a plated hole those that it has copper on. The lands of a
  pad without a plated hole are pieces of their own.
- **1.4** Each island of a pour is a piece. A piece made of nothing but pours misses no connection. On a negative plane a zone
  without a fill is copper as far as its outline, less the splits of other nets that win over it. What is left of the zones of
  one net there makes pieces: a split from edge to edge parts a zone, and zones that meet beside a split hang together. Copper
  that is no wider than 1 µm, or that meets in a corner only, joins nothing, and a zone of which nothing is left is no piece.
  A hole joins the piece at its centre when the zone that wins there has its net, so a hole that is drawn with an antipad
  joins nothing. Lines to such a piece end at those corners of its zones that are on it. Other objects there, which are gaps
  in the copper, join nothing.
  A plane whose zones cross too often to be cut ([limits](LIMITS.md)) is not: each zone there is one piece, and a hole joins
  the zone that wins at its centre. Then zones of one net that only meet on the plane have a line between them, and a split
  from edge to edge has none across it.
- **1.5** Graphics on copper with a net are copper: their line, and the area inside when filled. The edge of a
  circle or an ellipse is where `Shape::lines` has it, at most 1 µm from the curve.
- **1.6** Pads of one `Jumper` on one net hang together. `Ratsnest::jumpers` holds a line from each of them to the next when
  the jumper is `drawn`.
- **1.7** A net without copper has no line, and copper without a net is left out. Copper on two layers that ends at one place
  without a via gives a line whose ends are one point.
- **1.8** A `Connection` names what each end is on, `from_owner` and `to_owner`. Of several objects of one piece at a point it
  is the pad, then the track, the via, the zone and the graphic, each the first in the board.
- **1.9** `copper_islands` lists the pieces of each net with all objects on them, those made of nothing but pours too. A zone
  with several islands, or a pad whose lands are pieces of their own, can be in several.
- **1.10** With the feature `serde` the lines and the pieces are JSON.

## PV-RAT-2 Layers

- **2.1** `BoardOptions::ratsnest` adds the layers `ratsnest` and `jumpers` over all others but the pad labels, each when it has
  lines. It is off by default, so captures and SVG have no ratsnest unless asked.
- **2.2** `RatsnestLines::Straight` draws a line from end to end. `Curved` draws a cubic curve whose two control points are one,
  beside the middle by a tenth of the length: to the left as seen with Y down, as KiCad draws it. Jumpers are always
  curved, as Altium Designer draws them.
- **2.3** A line without length is a cross of 0.4 mm.
- **2.4** A line has the colour that `Board::net_display` has for its net, or else the cyan of KiCad's default theme, at an
  opacity of 0.7 instead of 0.35. Lines of hidden
  nets are left out. With `all_hidden` the layer is there and is not visible by default.
- **2.5** A line carries its net and has no owner, so it is not picked.

## PV-RAT-3 In the 2D view

- **3.1** Lines are 1.25 screen points wide at any zoom.
- **3.2** While nets are highlighted, their lines are wider and brighter and the others have half their opacity.
- **3.3** `DrawingView::ratsnest_lines` bends or straightens the lines without a new drawing. `None` keeps those of the drawing. Jumpers
  and crosses do not change. It is a preference of the host: the legend has no button for it and `ViewState` does not keep it.

## Known gaps

- Altium's net topologies other than the shortest (daisy chain, starburst) and its From-Tos are not followed.
- Altium draws a connection between layers in the colours of both; here it has the colour of its net.
- KiCad can limit the ratsnest to visible layers, and colour copper by net. Neither is done.
