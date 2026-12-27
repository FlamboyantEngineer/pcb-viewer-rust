# Contacts, gaps and overlaps

Which bodies of an assembly touch, nearly touch or are in the same place, and where. Everything here
follows from geometry. Whether parts are soldered, glued or connected is for the host to say, and
so are materials, approval and saving.

Sources: `crates/pcb-scene3d/src/contact.rs` and `contact/`, `crates/ecad-scene/src/contact.rs`,
`crates/ecad-egui/src/contact.rs` and `contact/`. Tests: `crates/pcb-scene3d/tests/contact.rs`,
`crates/ecad-scene/tests/scene.rs`, `crates/ecad-egui/tests/contact.rs`,
`examples/contact-viewer/src/`. Lengths are millimetres. Distances come from [MEASURE.md](MEASURE.md).

## PV-CONTACT-1 The geometry of a body

- **1.1** `Geometry` is the triangles of one body in its own frame, in `f64`. Copies of a part share one.
  No triangle with an area, an index past the end and a coordinate that is not finite are errors.
- **1.2** `Validity` says whether the triangles bound a volume. `Closed`: every edge joins triangles that
  agree on the inside. `Rewound`: the edges join, but some triangles were wound the other way; the inside is
  then where a line has crossed the surface an odd number of times. `Open`: some edges have one side only,
  and there is no inside. A corner of one triangle on the edge of another joins them. A solid that was wound
  inside out, alone or beside others in one body, has its material on the inside all the same; what lies
  within a solid is a void when it is wound against it.
- **1.3** `with_faces` takes a number for every triangle, such as the face of a STEP file, and results name
  these numbers as `Surface::Supplied`. Without them, triangles that join at less than 30 degrees are one
  surface, `Surface::Inferred`, with a number that holds for this geometry only.
- **1.4** Seams between triangles are not surfaces: a face has one patch however it was cut into triangles.
- **1.5** How far the true surface may lie from the triangles is estimated from the angle between neighbours
  on one surface, and is 0 on flat ones. `with_deviation` replaces the estimate by what the host knows, also
  for faces that are named afterwards.
- **1.6** `from_meshes` and `from_parts` join meshes, each moved by a matrix that may scale and mirror.
  `ecad_egui::contact::geometry_of` takes the geometry of a body from meshes of a scene.
- **1.7** `ecad_egui::contact::bodies_of` gives the bodies of a scene: each component, and for each instance
  what belongs to no component. Of a board that is the laminate; copper, mask, silkscreen, paste and what is in
  the holes lie on it as sheets and are left out, known by the layer of their meshes. A body of which nothing
  is left is given with the reason. Bodies and parts of bodies that nothing is drawn of are none, such as those with a
  material that is wholly clear.

## PV-CONTACT-2 Classes

- **2.1** `Settings::touch` (0.001 mm) covers rounding, and `Settings::gap` (0.1 mm) is the tolerance of the
  user. `touch` is at least 0.0001 mm and `gap` no smaller than `touch`.
- **2.2** The class of a pair is one of these:

  | Class | Holds when |
  | --- | --- |
  | `Separated` | the surfaces are farther apart than `gap`, and neither body lies in the material of the other |
  | `WithinTolerance` | they are apart by more than `touch` and at most `gap`; nothing is said to touch |
  | `Touching` | they come within `touch`, and no material deeper than `touch` is in both |
  | `Overlapping` | material of both is in the same place |
  | `Unresolved` | the geometry does not allow an answer; `reason` says why |

- **2.3** Boxes that overlap are never a contact by themselves. A body in the void of another one is
  apart from it, one in its material overlaps it, whether or not surfaces cross.
- **2.4** `Reason::OpenSurface`: a body without an inside comes within `touch` of the other, lies within its
  material, or has it within its box. Distance and contacts are still given.
- **2.5** `Reason::Approximation`: round surfaces cross by no more than their triangles may be off, such as
  those of a pin in a hole of its own size. Only the surfaces that take part count, not a coarser one elsewhere
  on the same body.
- **2.6** `separation` is the least distance between the surfaces, 0 where they meet, with the point on each
  body (`witness`) and the surfaces these are on. `uncertainty` is how far round surfaces may put it off, as far
  as they face the other body, and `is_certain` whether the class is the same over that range. A round fit
  beside a flat face that is nearer counts too.
- **2.7** Turning and moving both bodies together does not change the answer.

## PV-CONTACT-3 Where bodies touch

- **3.1** Contacts are listed for touching and unresolved pairs, areas first. Each names the surface of
  either body, its revision and one triangle that takes part.
- **3.2** `Face` has the area shared by two surfaces, in mm², and convex pieces that make it up. The faces
  look at each other within half a degree, and two round ones within half the angle between their facets.
  `Contact::triangles` gives the pieces as triangles.
- **3.3** `Line` has a length and straight segments; a strip narrower than `touch` is a line, each strip by itself.
  `Point` is a place shorter than 20 times `touch`, and pieces of lines no farther apart than that are joined.
  Where the surfaces of an unresolved pair cross, the line in which they do is listed.
- **3.4** Lines and points at the border of an area are part of it and not listed again, and so are pieces
  beside a longer line.
- **3.5** An area without pieces is 0, never -0.

## PV-CONTACT-4 What is in both bodies

- **4.1** `Overlap::thickness` is the diameter of the largest ball found in the material of both, and
  `Overlap::at` its middle. The search is not exhaustive: there may be a thicker place.
- **4.2** `Overlap::volume` is an estimate on a grid, laid around the overlap however large the bodies are.
  The grids along three axes count by how many columns met it, and `spread` is how far they disagree: the quality
  of the estimate, and no bound of the error. An overlap too thin for the grid has no volume and not 0.
- **4.3** `Overlap::crossing` is the line in which the surfaces cross, in at most 20,000 pieces. It is empty
  for a body that lies within the other.

## PV-CONTACT-5 Assemblies

- **5.1** An `Assembly` holds bodies under numbers of the host, each with a revision of its geometry and a
  placement that turns and moves. A matrix that scales or mirrors is refused: it belongs in the geometry.
  A part in a nested assembly has the product of the placements around it.
- **5.2** `check` computes the pairs asked for whose boxes come within `gap` and counts the others asked for in
  `separated_by_box`. The report is in the order of the numbers and the same for any number of threads.
- **5.3** `check` calls back with its progress. When the answer is no, it stops, names the pairs not done in
  `pending`, and the next check goes on with them.
- **5.4** Results stay until a body of the pair is moved, replaced or removed. Another `gap` classes the
  known distances again and computes only pairs that came near; another `touch` computes all again.
- **5.5** `replace` needs another revision. `is_current` and `triangles` refuse a `SurfaceRef` of a body that is
  gone or has another revision, with the reason in `Stale`.
- **5.6** `insert_unavailable` adds a body without geometry. The report names it with the reason, and lists the
  revision and the validity of all the others.
- **5.7** `check_pair` gives the same for two bodies as an assembly, whatever their groups and the scope.
- **5.8** `set_group` puts bodies in a group, such as those of one board or one subassembly. Pairs within a group
  are not looked at; a body in no group is checked with all others. `Scope::Group` asks only for the pairs of one
  group with what is outside it. `Report::left_out` counts the pairs not asked for, and `is_left_out` tells
  whether one is among them: nothing is said about it, also not that it is separated.
- **5.9** Another group or scope drops no results: what was known is not computed again when it is asked for.
- **5.10** `Report::worst_first` orders the pairs for a reader: by class as in `Class::WORST_FIRST` (overlaps,
  unresolved pairs, contacts, small gaps, pairs that are apart), overlaps from the thickest, contacts from the largest and
  the others from the smallest distance. Pairs that are equal in this stay in the order of their numbers.
- **5.11** With the feature `serde` a report and what is in it are written and read in the form of PV-JSON-1.
  `Class::name` and `Reason::name` are the names in it; written as text both are words for people.

## PV-CONTACT-6 In the 3D view

- **6.1** `ContactPanel` lists the pairs of a report in the order of 5.10. It lists all, and lays out those in view.
- **6.2** `ecad_scene::contact::ContactFilter` leaves out pairs by class, body, gap and thickness of the overlap. The largest gap
  holds for small gaps and for pairs that are apart, not for those that touch or are unresolved. Pairs that are
  apart are left out until asked for. `ContactFilter::list` and
  `describe`, a pair in words, need no window. A picked pair stays picked while a filter hides it.
- **6.3** A click on a row picks the pair; a second one, or **Focus**, asks the host to bring it into view.
  Below the list are the numbers of the pair, the pairs not checked yet, and how many bodies are
  open or without geometry, with their names in a list that opens. A picked pair without a result is not
  checked yet, not in the assembly, without geometry, left out of the check or not near, and the panel says which.
- **6.4** `PairLook::highlight` gives the two bodies their own colours and fades the others, for
  `Scene3dView::set_highlight`. It holds for every surface, a board with its copper and mask too, and for
  cut faces. Clicks and probes find the two bodies, also through what is faded. The scene stays as it is: its
  layers and materials go on, and nothing is uploaded again.
- **6.5** `PairLook::paint` draws areas, lines, points, the crossing of an overlap, or the shortest way with its
  length, over the scene and through what is in front. What goes past the eye or the borders of the view is
  cut there, and the length stays within the view. `PairLook::focus` moves the camera there and keeps its
  direction.
- **6.6** What is drawn has no part in what is checked: a hidden body stays in the report.
- **6.7** `ContactPanel::unit` and `PairLook::unit` choose what is written in: millimetres, inches or mils.
  Lengths and areas have the digits that count, as in [MEASURE.md](MEASURE.md).
- **6.8** `ecad_scene::contact::clearances` checks a whole scene in one call, without a window: each body with those
  of other instances, where they are now. It gives the report and the names of the bodies as for measuring;
  `Clearances::body` turns a number of the report into such a name. Bodies
  without usable geometry are in the report with the reason. Bodies of one instance are not checked with each other.
  Copies of a part share their geometry within a call.
- **6.9** `ClearanceChecker` does the same for a scene that is checked again and again, as after each move. It keeps the
  geometry of the bodies and what is known of each pair, and looks only at what is new, was moved or has other
  buffers. What is gone from the scene is let go. The answers are those of a check from nothing.
- **6.10** With the feature `serde` the `Clearances` of a scene are written, with the report in the form of
  5.11.
- **6.11** All that the panel writes is a `ContactWord` that the host can put into its language (PV-V3D-4.17), the result of a pair
  with its numbers as well.

## PV-CONTACT-7 Size

`crates/pcb-scene3d/examples/contacts.rs` builds boards with holes, pins and round parts and checks them.
Figures of 2026-12-25 with 4 threads of a virtual machine that others use too, release build:

| Bodies | Triangles | Pairs near, of all | Check | After one body moved | Unresolved | Memory |
| --- | --- | --- | --- | --- | --- | --- |
| 201 | 172,224 | 253 of 20,100 | 0.2 s | 4 ms | 2 | 19 MB |
| 2,052 | 1,763,168 | 2,684 of 2.1 million | 2.5 s | 6 ms | 24 | 88 MB |
| 10,008 | 8,610,352 | 12,968 of 50 million | 12 s | 13 ms | 104 | 347 MB |

- **7.1** `check` uses up to 8 threads, no more than `jobs::with_limit` allows around the call, and one in a browser, where the host calls `check_some` with each frame
  until the report is finished. It ends after asking a number of times whether to go on, without a clock. When
  no pair was done in one call, the next gets twice as much, so that a large pair ends too.
- **7.2** Results that stay are shared by the assembly and its reports and not copied.

## PV-CONTACT-8 Limits

- **8.1** The answers are about the triangles given. What a coarse mesh leaves out is not known, beyond the
  estimate of 1.5.
- **8.2** A body whose own surface crosses itself is not detected. Where shells of one body overlap, an area
  may count twice.
- **8.3** The measuring of one overlap, unlike the search for contacts, cannot be stopped halfway.
- **8.4** More than 4,000 pieces of lines in one pair: the longest are kept.
