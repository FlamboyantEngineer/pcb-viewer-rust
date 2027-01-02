# Clearance and creepage between nets

The shortest ways between the copper of two nets of a board, in 3D, and on request with the packages on the board and with
housings and other boards around it.

Sources: `crates/pcb-scene3d/src/spacing.rs` and `spacing/`, `crates/ecad-scene/src/spacing.rs`,
`crates/ecad-egui/src/route.rs`. Tests: `crates/pcb-scene3d/tests/spacing.rs`, `spacing_bodies.rs` and
`spacing_by_trying.rs`, `crates/ecad-scene/tests/spacing.rs`, `crates/ecad-egui/tests/routes.rs`.

## PV-SPACE-1 Use

- **1.1** `SpacingFinder::new(board, &SpacingOptions)` prepares a board and `between(a, b)` gives the `Spacing` of two
  nets. It is `None` for a net and itself and for a net that is not there.
- **1.2** `gap` is the straight distance between the copper of the two, on any layers and through anything. `clearance` is the
  shortest way through air. `creepage` is the shortest way over the surface of the board. No one of them is longer than
  the next.
- **1.3** `SpacingPath` has the length and the corners from the first net to the second: x and y in board millimetres, and
  the height above the middle of the board. The length is that of the line through the corners. `layers` names
  the copper at each end, `None` for the wall of a hole or an edge.
- **1.4** Copper that touches or overlaps has a length of 0. Clearance and creepage have it too where the copper comes to a face
  or runs into the plating of an open hole, also of one that ends inside the board.
- **1.5** A length is as exact as the outlines: curves are chords within `tolerance`, 0.001 mm by default.
- **1.6** A finder keeps the copper of the four nets asked for last, and `Surroundings` the last two ends with their
  triangles, so that a list of nets against the same one puts that together once. Neither changes an answer. A finder
  borrows its board, which cannot change meanwhile: a changed board needs a new finder. `add_board` and `add_body` forget
  the ends that are kept.
- **1.7** `SpacingFinder::stop_by`, `Surroundings::stop_by` and `spacing_until` take a flag. A search ends soon after another thread sets it, and its
  answer is `None` or to be thrown away.

## PV-SPACE-2 What counts

- **2.1** The copper of a net is what its pads, tracks, vias, poured zones, graphics and plated edges leave on the
  finished board, with the walls of its plated holes. Copper on a wall counts at every height that it covers, so a plated
  edge is as far from inner copper beside it as the two are along the wall.
- **2.2** Heights are those of the stack-up. A face is where the laminate ends: the thickness of the outer foil is not added
  to a way. `SpacingNote::AssumedHeights` tells when the stack-up lacks some. A board without an outline ends at the box around
  what is on it, with `NoOutline`.
- **2.3** Copper inside the board has a gap only, unless it shows in the wall of a hole or at an edge. The hole may end inside
  the board.
- **2.4** Copper of other nets, or of none, counts as bare surface. `SpacingPath::over` names the nets that a creepage path runs
  over or touches, even when the path is a single point. Edge plating counts only where the path meets it within its layer
  span. A face without a copper layer has none to name.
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
  IEC 60664-1 has it for its distance X. The default is 0, which follows every wall. Wider openings stay as they are but for
  their inner corners, and a greater width never makes a way longer. The width is that of the opening and not the distance of the
  copper. A way along a wall crosses a narrow part at any height too: along an edge it goes straight over the mouth of a
  notch, also on its way between copper in the walls of two openings. What stays open is what a disc of that width can reach,
  and each opening is looked at by itself.
- **3.7** Between boards that do not hang together there is a clearance and no creepage.
- **3.8** The way found is the shortest there is, not the first good one. The search looks at the possible ways in the order of
  the least they can cost. Copper in a wall counts however narrow it is.
- **3.9** Copper that shows in the walls of two openings, or at an edge and in an opening, has ways up one wall, over a face and
  down the other, also by a third opening. Such ways, and those of 3.10, come from the search on triangles of 5.6. That
  search is left out where the copper of the other net is farther from each place where inner copper shows, seen from above,
  than the way that is known already is long.
- **3.10** A hole that ends inside the board has a wall and a floor. Creepage goes down, over the floor and up where that is shorter
  than around, also over the step of a hole with two widths. Air goes straight over it. One that meets no other
  opening and is at least as deep as a quarter of its round, such as a blind via, cannot shorten a way. It is searched only
  where it opens inner copper of the two nets.

## PV-SPACE-4 On the picture

- **4.1** `Route` is a way with a colour and a label. `DrawingView::routes` and `Scene3dView::routes` draw them over everything
  else, with a dot at each end.
- **4.2** What runs on the side of the board that is not seen is dashed, and the
  dashes go on around its corners. A ring marks where a way leaves a face.
- **4.3** The label is beside the middle of the way. Labels make room for each other and lie over the lines of all
  ways. A way that is wholly out of the
  picture has none.
- **4.4** In a 3D view a route lies on the board of its `instance` and goes along with it. One without a board there, or with a place
  that is not finite, is not drawn.
- **4.5** `Route::in_scene` draws a way that was found in a scene, tied to the board of one instance.

## PV-SPACE-5 With bodies

- **5.1** `Surroundings` holds any number of boards, each at its place, and bodies as triangles. `between` takes two ends, each made
  of nets and bodies, and gives a `BodySpacing` with the same three lengths. With one board and no body, or with others too far
  away to matter, they are those of `SpacingFinder`. `notes` has those of every board, wherever it is.
- **5.2** A closed body is solid: air goes around it, and creepage over its surface. So is a board of any size, however little
  of it is near to the ends. Other boards also block air between nets
  of the same board. A sheet, which encloses nothing, stops air and carries creepage.
- **5.3** Surfaces no more than 0.05 mm apart touch, and creepage goes from one to the other there. A board has its copper,
  solder mask and paste over the face that ways go on, so what lies on those touches the board too. With `bridged` creepage
  also crosses gaps between bodies up to that width. A bridge over an opening can cross only the free space in it.
  A housing rib or another board in the opening still blocks both paths. The bridge width applies only to creepage.
- **5.4** What stands on a board is not glued to it. The joint is a way, as IEC 60664-1 has it for joints without cement, so a
  package never makes creepage longer than on the bare board, nor clearance longer than that. A body that is sunk into
  another one takes away the surface that it covers.
- **5.5** The bodies of an end are part of it: a way begins anywhere on them. Metal of no end counts as bare surface, and
  `BodyPath::over` names it, like copper of other nets.
- **5.6** A length is that of a way that is really there, so it is never too short by more than the joints of 5.3. On a face
  the way is straight, whatever triangles the face is divided into, and around the bends of an upright wall of a board it is
  straight when that is unrolled. Compared with the exact search and with trying all ways between places on the rims of
  boards, it is no more than 0.05 % and 0.002 mm too long, whichever end comes first. Where the places to try are too many, they
  are set farther apart.
- **5.7** `BodyPath::legs` tells for each line what it runs over: air, a board or a body. `BodyPath::layers` names the copper
  at each end, including inner layers, and is `None` for bodies and plated walls.

## PV-SPACE-6 In a scene

- **6.1** `ecad_scene::spacing::spacing` looks in a scene. An end is a net of one of its boards, or a part as a whole, such as a
  housing. It is `None` for an end that is not there, and for one end twice. A board that is given and not in the scene
  is not in the way and has no note.
- **6.2** `Included` says what else is there: `packages`, the components of the boards, and `others`, all bodies that are
  no component. Both are off by default, which leaves the boards. What an end is made of is always there. Other boards
  count with `others`.
- **6.3** With `packages`, the metal of a component on a pad of a net belongs to the net, and so do all pieces of metal that
  touch it. Metal between two nets, such as the wire of a fuse, belongs to neither.
- **6.4** Metal is what the material says. When a model has none, the pieces on its pads except the largest count as
  its leads, with `PartNote::AssumedLeads`.
- **6.5** `PartNote::NoModel` names a component that has pads or names a 3D model for rendering or analysis and
  shows none, and `NoLeads` one whose
  leads were not found on a pad of a net asked for. Components that are not fitted are not there.
- **6.6** Lengths and corners are in the millimetres of the scene, with every part where it is now.

## Known gaps

- A hole between two inner layers is closed by the layers around it and opens nothing.
- With `bridged` and another board or a body near the ends, a way that goes over those crosses narrow openings of a board at
  its faces only.
- With `bridged`, a narrow notch in an edge or a wall that an opening ending inside the board cuts into is crossed at the
  height where that opening ends, at the faces or between the two, and not on a slant past it.
- Solder mask, coatings and potting are not there: what they add or bridge has to be judged apart.
- A cemented or moulded joint, which a standard takes for solid insulation, counts as an open one.
- Grooves in a body narrower than `bridged` are not crossed. Those of a board are.
- A 3D model shows the outside of a package. Distances inside it, and those of a model that is simpler than the part, are
  not those of the part.
- Copper of other nets conducts. A standard counts the parts of a way before and after it; the length given is that of the whole
  way.
- The result is geometry. Voltages, pollution degrees, material groups and the limits of a standard are the host's.
- In 3D, a way is over the picture also where a component hides it.
- Among many bodies, or on a very large or dense board, a creepage that has another way of nearly the same length can be longer
  than 5.6 says: the last looks for such ways are made with places farther apart, and left out where those are still too many.
- Two nets at opposite corners of a board with hundreds of holes in between can take some seconds, and so can nets with a wide
  groove between them or with copper in two openings. Other nets close to each other take well under one, and about one for
  the first question about a plane of a board with ten thousand holes. With another board or a package close to both, or with
  hundreds of packages in the way, it can take some seconds more.
