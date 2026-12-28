# Clearance and creepage between nets

The shortest ways between the copper of two nets of a board, in 3D.

Sources: `crates/pcb-scene3d/src/spacing.rs` and `spacing/`, `crates/ecad-egui/src/route.rs`. Tests:
`crates/pcb-scene3d/tests/spacing.rs`, `crates/ecad-egui/tests/routes.rs`.

## PV-SPACE-1 Use

- **1.1** `SpacingFinder::new(board, &SpacingOptions)` prepares a board and `between(a, b)` gives the `Spacing` of two
  nets. It is `None` for a net and itself and for a net that is not there.
- **1.2** `gap` is the straight distance between the copper of the two, on any layers and through anything. `clearance` is the
  shortest way through air. `creepage` is the shortest way over the surface of the board. No one of them is longer than
  the next.
- **1.3** `SpacingPath` has the length and the corners from the first net to the second: x and y in board millimetres, and
  the height above the middle of the board. The length is that of the line through the corners. `layers` names
  the copper at each end, `None` for the wall of a hole or an edge.
- **1.4** Copper that touches or overlaps has a length of 0.
- **1.5** A length is as exact as the outlines: curves are chords within `tolerance`, 0.001 mm by default.

## PV-SPACE-2 What counts

- **2.1** The copper of a net is what its pads, tracks, vias, poured zones, graphics and plated edges leave on the
  finished board, with the walls of its plated holes.
- **2.2** Heights are those of the stack-up. A face is where the laminate ends: the thickness of the outer foil is not added
  to a way. `SpacingNote::AssumedHeights` tells when the stack-up lacks some. A board without an outline ends at the box around
  what is on it, with `NoOutline`.
- **2.3** Copper inside the board has a gap only, unless it shows in the wall of a hole or at an edge.
- **2.4** Copper of other nets, or of none, counts as bare surface. `SpacingPath::over` names the nets that a creepage path runs
  over.
- **2.5** A zone without its poured copper is left out, with `ZoneWithoutFill`. Areas with a stack of their own count with the
  heights of the rest, with `StackRegions`.

## PV-SPACE-3 Ways

- **3.1** Clearance on one face is straight, also over slots and holes.
- **3.2** Creepage on one face goes around slots, cut-outs, holes and notches, and touches their corners.
- **3.3** Both go from one face to the other over an edge or through an opening. Creepage goes down the wall, slanting where that
  is shorter. Clearance goes through the air of the opening.
- **3.4** Air that has the board in its way bends around its corners.
- **3.5** An open plated hole is an opening, also one of another net. One that is filled, capped or plugged is closed.
- **3.6** `SpacingOptions::bridged` is a width: creepage crosses slots, holes and notches narrower than that in a straight line, as
  IEC 60664-1 has it for its distance X. The default is 0, which follows every wall.
- **3.7** Between boards that do not hang together there is a clearance and no creepage.
- **3.8** The way found is the shortest there is, not the first good one. The search looks at the possible ways in the order of
  the least they can cost.

## PV-SPACE-4 On the picture

- **4.1** `Route` is a way with a colour and a label. `DrawingView::routes` and `Scene3dView::routes` draw them over everything
  else, with a dot at each end.
- **4.2** What runs on the side of the board that is not seen is dashed. A ring marks where a way leaves a face.
- **4.3** The label is beside the middle of the way. Labels make room for each other.
- **4.4** In a 3D view a route lies on the board of its `instance` and goes along with it. One without a board there, or with a place
  that is not finite, is not drawn.

## Known gaps

- Solder mask, coatings, components and their leads are not there: what they add or bridge has to be judged apart.
- Copper of other nets conducts. A standard counts the parts of a way before and after it; the length given is that of the whole
  way.
- The result is geometry. Voltages, pollution degrees, material groups and the limits of a standard are the host's.
- In 3D, a way is over the picture also where a component hides it.
- Two nets at opposite corners of a board with hundreds of holes in between can take some seconds. Nets close to each other
  take well under one.
