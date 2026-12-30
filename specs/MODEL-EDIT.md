# Repairing component models

How a caller reads a component model piece by piece, gives other geometry back, and makes the
outcome the active model once it has been checked. A caller can be a person with a CAD program, a tool or
an agent. Nothing here needs a view.

Sources: `crates/pcb-scene3d/src/{edit,feature}.rs`, `edit/`, `step/{source,text,surgery}.rs` (feature
`step`), and `crates/ecad-scene/src/scene3d/replace.rs`. Tests: `crates/pcb-scene3d/tests/edit.rs`,
`crates/ecad-egui/tests/replace.rs` and the test modules in the sources. A runnable example is
`crates/pcb-scene3d/examples/modeledit.rs`.

| Format | Read in parts | Edit in parts | Replace whole | Written as |
| --- | --- | --- | --- | --- |
| STEP, also compressed | yes | yes | yes | STEP, not compressed after an edit in parts |
| IGES, also compressed | yes | yes | yes | the STEP file made from it when it is opened ([IGES.md](IGES.md)) |
| VRML, STL | inventory and triangles | no | yes | the bytes that were given |

## PV-REPAIR-1 Names and coordinates

- **1.1** An `Editor` holds the active model of one placed component. What several components share is the
  file they were opened from: an edit of one gives new bytes and leaves the others with theirs.
- **1.2** A `Revision` names the contents of a file and depends on its bytes alone. A `Feature` is a body, a
  shell, a face or an edge by its number in the file, and belongs to one revision. A `FeatureRef` has
  both, with the placement of the body where the file is an assembly. Which component or instance is
  meant is for the host to say.
- **1.3** An edit in parts changes the text of the file only where it has to. Everything else keeps its
  bytes: surfaces, names, comments, numbers, and text in the characters of an old writer.
- **1.4** Coordinates are in millimetres, whatever the unit of the file. Points of a body are in its own
  frame; `Body::placements` moves them to the frame of the model, which is the one that a loader gives.
  Bounds and written parts are in the frame of the model. The place of the component on the board is not
  part of it.

## PV-REPAIR-2 Reading

- **2.1** `Model::inventory` lists the bodies with kind, closedness, colour, placements and sizes, the
  products of the assembly, what the format can do, and findings, without geometry. A body is a
  `Solid`, a `Surface` or `Triangles`. `inferred_groups` are guesses from the form, never from the file.
- **2.2** Findings tell apart: edges without a second face in a solid (`MissingFace`), the end of an open
  surface (`OpenBoundary`), shells that were never sewn (`Unsewn`), an inner outline with walls around it
  (`Opening`), a face that is in the file and cannot be cut into triangles (`NotDrawn`), and entities
  that are missing or not read (`Unresolved`). A face whose outline is not said in full, such as an edge without its
  direction, is not read either, and it is not drawn. A gap in the triangles is never taken for a hole. Two holes
  that touch in a corner are two. A flat face that has no width between the chords of
  its edges is drawn as nothing, and is no finding; no flat face is drawn beyond its edges.
- **2.3** `Model::faces_in` gives the ids of the faces that reach into a box with their surface, so that a
  region becomes exact ids before anything is edited.
- **2.4** `Model::fetch` gives faces with their surface, loops, edges, direction and colour, at most as many
  as asked for, with the number still to come. The faces beside them come apart, as `context`, and the
  holes they border as `open_loops`. An edge gives its context only.
- **2.5** `Model::step_of` writes bodies or faces as a STEP file of their own, with their ids and exact
  surfaces, where they stand in the model. `Model::meshes_of` gives their triangles, one mesh per face.
- **2.6** A file is parsed and cut into triangles once for the inventory, the checks and the first
  `Model::meshes`. A later call of that one reads the bytes again, so that a model keeps no second copy.
- **2.7** `Model::read` tells a file of an unknown format by its contents. `Model::read_with` takes the unit of a file of
  triangles, and an `Editor` made from that model keeps it for a `ReplaceModel`. The tolerance of STEP curves is always the
  usual one, on which the checks count.
- **2.8** With the feature `serde` all of an `Inventory` and of what is fetched can be saved and read. Names are in snake case
  (`missing_face`), and `name` of a plain enumeration gives the same. A surface or a curve has its name in `kind`. A feature is
  its text (`face #12`), which `Feature` parses.
- **2.9** A body that an AP242 file has as triangles alone (PV-MOD-3.15) is a body of the kind `Triangles`. Its faces are listed and
  recoloured, and not edited in parts; `ReplaceModel` works. A compressed file is edited unpacked.

## PV-REPAIR-3 Edits

- **3.1** An `Edit` names its revision, its ids and one operation: `Close`, `Patch`, `Split`,
  `ReplaceBodies` or `ReplaceModel`. `Editor::stage` works on a copy.
- **3.2** An edit is refused, with the ids and distances to act on, when its revision is not the active one,
  when an id does not exist, when the unit is not the one it declares or not the one of the body, when
  it names one of several placements of a body in the file, when it leaves a choice open, or when its
  edges do not meet the model. Units are not converted. With no edges named, the candidates are told and none is
  taken.
- **3.3** What a removed part alone used goes with it, and so do its colours and the notes that hide it.
  What something else still uses stays, and an entity that needs the part stops the edit: no edit leaves
  the name of an entity that is gone. A face that had a colour over that of its body keeps it without the
  body.
- **3.4** `Close` puts flat faces on closed, flat loops of open edges, and uses these very edges. A loop
  within another becomes a hole of its face, and one within a hole a face again. A new face has the colour of the one it replaces, or of one
  beside it. A loop that is not flat within 0.001 mm needs a `Patch`. A surface model that becomes closed
  becomes a solid.
- **3.5** `Patch` sews the faces of another STEP file in. Every open edge of the patch has to lie on an edge of
  the hole, within 0.001 mm for straight edges and 0.02 mm for others, and none may be left over. The faces then use
  the edges of the model. The file can be a compressed one. A patch that faces inward is refused. Its colours come with it, also one that it
  has as a whole. The wall of a void takes a patch like any other face.
- **3.6** `Split` cuts a closed solid along edges that the caller names, and closes both sides with
  the same flat faces. What then hangs together is a solid of its own: a cut around the feet of two posts
  gives three. Each part has its own edges and corners, and the material of the solid.
- **3.7** `ReplaceBodies` puts any number of bodies in place of any number of them in one part of the assembly. A
  body without a colour gets that of the first one it replaces. Bodies that an assembly places come in
  where it puts them. One that it places several times is refused, unless the target stands in as many
  places, and so are two that share geometry and stand apart.
  Names from outside are written in ASCII with the control directives of ISO 10303-21, so that they fit
  in a file of any alphabet.
- **3.8** `ReplaceModel` takes a file of any format that a loader reads, and keeps its bytes.
- **3.9** Why an edit is refused is data: `Missing` for a choice that is left open, `Mismatch` for edges that do not meet and
  `Obstacle` for what cannot be edited, each with a sentence as its text. An `EditError` is saved with its name in `kind` and
  the rest in `details`.

## PV-REPAIR-4 Checks

- **4.1** A `Candidate` is read back from the bytes that would be saved, and only that is checked and
  shown. `Report` lists what was looked at, with the state, the ids and the tolerance. What could not be
  told is `NotChecked`, never `Passed`.
- **4.2** `Editor::accept` makes a candidate active in one step. It refuses one with a failed check and
  one that was made for a model that is no longer active. Dropping a candidate discards it.
- **4.3** After an error, a failed check or a stop the active model is the same object as before.
- **4.4** The checks are: the bytes read back; nothing changed outside the target; solids closed, each shell
  in one piece, and facing outward; new faces drawn; triangles without gaps; no face through or flat against another of its body; no
  body in another; the same volume after a split; a plausible size. What the edit chose is listed in
  `inferred`: each flat face with its id, its plane and how far the edges are off it, and a surface model that was made a solid. A face that does not draw, crosses another or faces the wrong way fails when `Close`, `Patch` or
  `Split` made it. What a given body or file, or the model before, already had is a warning.
- **4.5** Bodies that touch do not overlap. Those that reach more than 0.02 mm into each other fail when
  both come from the edit, and warn when one was there before or the whole file was given.
- **4.6** With the feature `serde` a `Report` and a `Mapping` can be saved and read. A `Fate` has its name in `kind` and a list of
  `features`, which is left out when it is empty.

## PV-REPAIR-5 After accepting

- **5.1** `Accepted` has the new revision, the bytes and a `Mapping` with the fate of every feature of the
  model before.
- **5.2** After `Close`, `Patch` and `Split` it is exact: kept under its id, split into several, replaced by
  new faces, or deleted.
- **5.3** Geometry from outside has ids of its own. A feature is `Matched` when just one new feature has its place,
  size and form, else `Unresolved` with those that could be meant. A host asks before it binds these.

## PV-REPAIR-6 In the 3D view

- **6.1** `Scene3dData::with_model` gives the scene with another model in one component of one board.
  Placements, all other components and their buffers stay, also those with the same model. Bounds, picking
  and the revision of the scene follow the new geometry.
- **6.2** A preview shows `Candidate::model().meshes()`, which is what a loader makes of the bytes, so it is
  the model that was checked. The camera and the selection of components stay.

## Known limits

- `Close` and `Split` make flat faces only. A curved one comes from a CAD program or a library as STEP.
- `Split` needs edges where the parts meet. Where they are flush and no edge runs between them, give the
  separate solids to `ReplaceBodies`. A solid with voids is not split.
- A solid that is still open after `ReplaceModel` or `ReplaceBodies` fails; one that an edit left as open as it was only warns.
- The volume of a body whose triangles leave gaps is an estimate.
- Crossing and overlap are tested on triangles, and a body within another at up to 256 places. A
  watertight result is one of the triangles; the exact surfaces are tested only where they meet in edges.
- The mapping of 5.3 compares boxes and kinds of surface. It is a help, not a proof.
