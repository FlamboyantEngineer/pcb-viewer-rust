# STEP export

How `pcb-scene3d` writes boards and component models as one STEP file (AP214 or AP242) for CAD programs, from the plain shape of
a board to all of its copper.

Sources: `crates/pcb-scene3d/src/export.rs` and `export/` (feature `step`). Tests: `crates/pcb-scene3d/tests/export.rs` and
the test modules in the sources.

## PV-EXPORT-1 The assembly

- **1.1** `export::StepAssembly` puts parts at places and in groups, which can be in each other. A board is a group with the
  part `Board` and its components, which have their designators as names. Lengths are millimetres.
- **1.2** A STEP file goes in as it is: its surfaces, colours, names and own assembly stay. An IGES file is converted
  ([IGES.md](IGES.md)). Without a stated format the contents tell it. A file with the same bytes is there once,
  however often it is placed.
- **1.3** A component stands where the scene has it ([SCENE.md](SCENE.md)). Components that are not populated and models that
  are hidden are left out, and so are the components in `hidden_components`. `is_bare_board_hidden` leaves out the board.
- **1.4** VRML and STL models, extruded bodies and models that are scaled or mirrored become flat faces, one for each triangle.
  Triangles that share edges are one body, a solid where they close. Each keeps its colour.
- **1.5** Text outside of ASCII is written as the exchange format has it.
- **1.6** A model that cannot be added is returned with its component and the reason. The rest is written. One whose
  entity ids leave no room for others is too large.
- **1.7** `StepAssembly::is_empty` is true until a part is placed at any level of the assembly.
  Loading a model or adding an empty group leaves the assembly empty.
- **1.8** `StepAssembly::protocol` chooses between `Protocol::Ap214`, the default, and `Protocol::Ap242`. The shapes and colours
  are the same. A file with a part that came from an AP242 file is always AP242, since the older one has no triangles.
  This includes an AP242 part within an archive with an older assembly header. The schema declaration sets the protocol,
  regardless of the product name. Tessellated shapes with accuracy parameters can also stand alone as parts.
  `archive::pack_step` compresses the file (PV-MOD-9.5).

## PV-EXPORT-2 The board

- **2.1** `Copper::None` gives one body for each stack of the board, which is one for a board without flexible parts. It is
  as thick as the board with its mask.
- **2.2** The origin and the axes are those of the scene: Z = 0 is the middle of the board.
- **2.3** `Copper::Outer` adds the copper of the two faces, each piece as a body with the name of its layer. The board below
  is then as thick as its laminate. The mask is a colour, not a body. Writing on the board is not exported.
- **2.4** Corners that lie on one circle become an arc again, so that a hole is a cylinder and not a prism. A circle with
  fewer than 15 sides stays a polygon.
- **2.5** `Copper::All` gives the solids of [ANALYSIS-GEOMETRY.md](ANALYSIS-GEOMETRY.md): laminate, copper of all layers by net, walls
  of holes, caps, fills and plated edges. They touch and do not overlap.
- **2.6** Parts of an area narrower than 0.001 mm are left out, and an arc that would meet another side keeps its chords, so
  that the bodies are valid solids.
- **2.7** The walls of copper, and of laminate beside it, stay within 0.01 mm of the outline, the default tolerance of the 3D
  view. Runs of short lines and flat arcs become one line, and polygons that near a circle become arcs. Holes,
  the plain board and lines longer than 0.2 mm stay exact. A side that would meet another one keeps its corners.

## PV-EXPORT-3 Holes

- **3.1** `HoleFilter` chooses the holes: `mounting`, `pads`, `vias`, and `vias_larger_than` for the vias above a diameter
  where `vias` is off. The default has none and `HoleFilter::ALL` has all. A hole that is not chosen is closed.
- **3.2** `smallest` closes every hole below a diameter, whatever its kind. A slot counts by its narrow side.
- **3.3** It applies in each copper mode. With all copper, the wall and the filling of a closed hole are gone too.
- **3.4** A hole without plating is a mounting hole. So is a plated one of 2 mm and more in a pad that belongs to no component, or
  to one whose pads all have one number. A plated hole on its own is a mounting hole from 2 mm, a via up to 0.5 mm,
  and that of a pad between them.
- **3.5** In a board without copper or with outer copper, a hole counts where it goes through and is not filled or capped.

## PV-EXPORT-4 Colours

- **4.1** Every body has the colours of the scene, in each mode. The two faces of the board have the colour of the mask, and its
  sides that of the laminate. A side without a mask is laminate too.
- **4.2** A colour is written as sRGB.
- **4.3** Outer copper that the mask leaves open has the colour of the finish. What the mask covers is a body of its
  own, in the lighter green, or other mask colour, of covered copper.
