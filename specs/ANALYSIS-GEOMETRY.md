# Solids for analysis

A board as closed bodies with their nets, dimensions and origins, for a program that computes
something from them. The scene of [SCENE.md](SCENE.md) is for pictures and stays separate.

Sources: `crates/pcb-scene3d/src/analysis.rs`, `analysis/` and `edges.rs`. Tests:
`crates/pcb-scene3d/tests/analysis.rs`. [The analysis viewer](../examples/analysis-viewer/README.md)
shows and prints them. What readers have to give: [plating-readers.md](../docs/plating-readers.md).

## PV-SOLID-1 Use

- **1.1** `analysis::build(board, &AnalysisOptions)` gives the solids, their contacts, the conductors and
  the findings. Coordinates are those of the scene (PV-SCN-1), in `f64` millimetres.
- **1.2** `AnalysisOptions::tolerance` is the largest distance of a chord from its arc, 1 µm by default,
  with at most 720 sides for a circle. It is independent of `SceneOptions::tolerance`. Chords lie inside
  the arc: a hole of 1 mm has about 0.3 % less area at the default. A smaller tolerance comes closer.
  The round ends and joints of tracks and strokes keep it too.
- **1.3** The caller owns materials, what conducts, boundary conditions and meshing. The triangles of
  `Solid::mesh` are a closed surface to show and to measure. Their quality is not checked for a solver.
- **1.4** `analysis::build_while` reports its `Progress` and stops when the answer is no; it then gives `None`. What it
  gives otherwise is the same as from `build`. The copper of a net is cut only by the clear artwork that meets it.

## PV-SOLID-2 Bodies

- **2.1** Every point inside the board is in one solid at most. The solids fill the finished board, less its
  holes and what lies beside the outer copper.
- **2.2** A solid is one prism with vertical walls: `rings`, an outline and its holes, from `bottom` to `top`.
  What changes with depth is several solids that touch. A cross-section holds, from the first that claims
  it: open holes, copper on hole walls, copper on edges, foil, then dielectric.
- **2.3** `Solid::mesh` is closed, its normals point outwards, and it encloses `Solid::volume()`.
- **2.4** `Solid::area` is the area of the cross-section in mm², and `Solid::area_in` the part of it within a box, such as
  the copper of one foil under a part.
- **2.5** Whether a point is in an outline follows the even-odd rule of `plane2d::ring_contains`. A point exactly on an edge
  is on one side of it by rounding, on the same one as in the calculations of 2D outlines.

## PV-SOLID-3 Constructions

- **3.1** Foil has the height of its row of the stack-up. Copper of a net that is not connected on a layer
  is several solids, told apart by `SolidId::piece`.
- **3.2** The wall of a plated hole is a tube around the finished hole, over the span of the hole. Where the
  edge of the board or another hole opens it, the wall is open too. A plated hole cut open by the edge
  is a castellation: it is taken as plated before it was cut, so its cut has no copper of its own. The
  border of a stack region is no edge: a hole on it is whole, with a part of its wall in each section.
- **3.3** A plated edge (PV-BOARD-12.1) is a band inside the contour, as thick as the copper, between the
  outer faces of the copper layers of its span. It is never made from a net, a pad, a hole or copper that reaches
  the edge. Where it turns a corner of a cut-out, it is round on the outside. In a stack region with one
  layer of its span it has the height of that layer, unless it goes through the whole board.
- **3.4** Only what is an edge of the finished board is plated. The rest of the contour stays bare.
- **3.5** Copper of another net keeps the clearance it was drawn with. Nothing is added to join two nets,
  also when a plated edge runs along them. A negative plane has its gaps (PV-CONV-7.4).
- **3.6** The fill of a hole is inside its wall and between its caps. A cap is copper on the outer end of the
  hole, inside the wall. A plug fills the third of the hole at its side. Holes on top of each other, such as
  stacked microvias, share only the copper layer between them: the first in the board has it, and the other
  is closed over the rest of its depth. An open hole that runs into a closed one stays open.
- **3.7** An unplated hole has no wall.
- **3.8** A stack region has solids of its own, at its own heights. Copper that goes on across the border
  touches over the height the two share.
- **3.9** A side that has no copper (PV-SCN-2.5) gets no foil and no finding about one.

## PV-SOLID-4 Names

- **4.1** `SolidId` names the stack region, the part and the piece. It is unique in a board and reads as
  `foil/top_copper/net:1#0`, `wall/via:0#0` or `edge/0#0`.
- **4.2** `Solid::origins` gives the pads, vias, holes, tracks, zones, graphics, texts, plated edges or
  stack-up rows it comes from, by index in the board.
- **4.3** The same board gives the same ids and the same `Analysis::revision` in every run. Ids do not
  depend on where a host places the board: a host with several placements keeps its number of the
  placement beside the id. Turning the board in its own coordinates keeps the ids: pieces are ordered by
  their first object, then volume, height and place along the first edge of the outline.
- **4.4** An edit that moves indices, or that joins or splits copper, changes ids. `Analysis::revision`
  changes with the solids.

## PV-SOLID-5 Contacts and conductors

- **5.1** Two solids are in contact when they share a face of more than 1e-7 mm². Faces up to 1e-5 mm apart
  are the same face, which covers the rounding of the polygon operations. Contacts are found from the
  finished surfaces and never from net names.
- **5.2** Contacts are listed with their area, for copper and fills. Those of dielectrics are left out.
- **5.3** A conductor is every conducting solid that contacts join. A net in two conductors is not
  joined on the board. A fill conducts only when the board says so.
- **5.4** Copper of several nets that overlaps is built once, for the net with the smallest index, and reported. A
  conductor of several nets is reported as well: it is a net tie or a short circuit.

## PV-SOLID-6 Findings

- **6.1** Each value that the board does not give is a `Finding` with the value used, and the solids made with it
  have `ValueSource::Estimate`. Defaults: foil 35 µm, hole walls, caps and edges 20 µm. Without a stack-up
  the dielectric takes what the foils and the default solder mask leave of the board thickness. A cap is at
  most a quarter of its hole; one that is thinned to that is named and is an estimate too.
- **6.2** Data that is missing, ambiguous or not usable is named with its index and the reason, and what
  depends on it is left out: a plated edge that is not on its contour, whose end the contour passes twice, or
  whose layers do not exist; a via without a drill; a zone without a fill; a track or a line without a width.
- **6.3** `Finding::severity()` tells what was assumed, is missing, is not built, or contradicts itself. `Finding`,
  `Severity` and `Role` have a `name()`, which is the name in the JSON form and stays the same. `Severity` and `Role`
  are written as words for people. `Finding::origins` and `Finding::layer` say what it is about.
- **6.4** An empty or damaged board gives fewer solids and more findings. It does not panic.
- **6.5** An outline that encloses no area is named by its index. When none encloses anything, the board is the box around
  its content (PV-SCN-3.19).

## PV-SOLID-7 Views

- **7.1** `Analysis::scene(view)` has one mesh for each solid, in their order and named by their id, coloured by
  role, by conductor, or by whether its thickness was given or assumed.
- **7.2** It has the origin and thickness of the scene for pictures. The faces of dielectrics are drawn
  2 µm inside the solid, so that they do not flicker through the copper they touch.
- **7.3** `Analysis::solid_scene(id)` is one solid in the same frame, for highlighting it over the others.
- **7.4** `Analysis::scene_with` takes a colour for each solid from the host. The mesh of a solid is on the `SceneLayer`
  of its part, so a layer list switches it.

## PV-SOLID-8 Analysis without the board

- **8.1** `Analysis::snapshot` gives all of an analysis as plain data and `AnalysisSnapshot::restore` the same analysis
  again: solids, ids, origins, contacts, conductors, findings and revision. The feature `serde` writes and reads it.
  An index into the board stays that index, so a host that asks for more than names keeps the board too.
- **8.2** `restore` refuses another `AnalysisSnapshot::SCHEMA`, which is 2, a number that is not finite, a solid that encloses nothing,
  solids that are not sorted by ids of their own, a contact of a solid that is not there, conductors that are not those of
  the contacts, and solids that are not those of the revision. The `SnapshotError` says which.
  `SnapshotError::Revision` is also what a reader gets that rounds numbers: JSON has to be read with
  `float_roundtrip` (PV-JSON-1.6).
- **8.3** Parts, roles, origins and findings are objects with their name in `kind` and named fields, and names are snake case.

## Known gaps

- Solder mask, silkscreen, paste, surface finish and components are not built. A finding says so.
- Walls are vertical and foils have sharp edges: no etch taper, no roughness, no tapered laser via, no dimple in a cap.
- The fill between inner copper is resin of the height of that copper, without regard to the prepreg it came from.
- Plating over the pads of an edge (a wrap onto the faces) is not built. The band ends at the outer faces.
- The finished thickness of outer copper is one value. Foil and what was plated on it are not told apart.
