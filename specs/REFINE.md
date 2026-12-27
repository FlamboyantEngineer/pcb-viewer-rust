# Refining supplied models

How a model that somebody else made gets the look of real materials, and loses the maker names, part
numbers and watermarks on it. The caller first asks what is there, lets a person or a program decide, and
then has a new file written. Nothing here needs a view.

Sources: `crates/pcb-scene3d/src/refine/` and `step/refine.rs`. Tests: `crates/pcb-scene3d/tests/refine.rs` and
the test modules in the sources. A runnable example is `crates/pcb-scene3d/examples/modelrefine.rs`.

| Format | Survey | Written as |
| --- | --- | --- |
| STEP, also compressed (feature `step`) | yes | the same text with other colours and without the marks, not compressed |
| VRML 2, also compressed | yes | one shape for each material, with the same triangles, not compressed |
| STL | yes | not written: it has no colours |

## PV-REFINE-1 Finishes

- **1.1** `FINISHES` lists metals and standard plastics, each with an id, a name and a colour that no other one
  has. Plastics have the number of the RAL Classic colour where they stand for one; their values are
  approximations for a screen.
- **1.2** `suggest` takes a gray for shiny metal, also one that leans to blue as in CAD programs. Dark grays (below
  a lightness of 35) are black or dark gray plastic, and near white is white plastic.
- **1.3** An orange tone, from copper over orange to light gold, is gold.
- **1.4** Any other colour is the plastic that looks most alike, by the CIE94 difference.
- **1.5** What can be seen through is plastic.

## PV-REFINE-2 Colours

- **2.1** `survey` gives each colour of the model once, the most used one first, with its share of the surface, the
  finish that it has already and the suggested one.
- **2.2** Surfaces without a colour in a STEP file are listed under the key `none`. They are not part of
  `Survey::recommended`: that the file says nothing does not make them metal.
- **2.3** The key of any other colour is `#rrggbb`.

## PV-REFINE-3 Marks

- **3.1** Writing is found by its form alone: at least three pieces in a row, of about one height, close together,
  shallow, and differing from each other. The pieces stand out of a face, are cut into it, are outlined
  on it, or lie loose on it. Dots and hyphens among them belong to it. Each row is a mark of its own.
- **3.2** A row can run in any direction in steps of 15 degrees, and around a round body as far as its letters face
  about the same way.
- **3.3** Size alone never makes a mark. Pieces that look alike, rectangles, circles, plus signs, groups of one or
  two letters (`ON`, pin numbers), deep pieces, and loose pieces that lie on nothing are not recommended
  for removal, and most of them are not listed at all.
- **3.4** A single shallow piece with an outline of more than six corners is a sign. It is recommended when it is
  beside writing, as a logo is, and otherwise only listed. The same bytes give the same ids.

## PV-REFINE-4 Writing the file

- **4.1** `refine` does what `Choices` name and nothing else. Without a choice the bytes come back as they are.
- **4.2** In a STEP file a finish changes the entities of that colour alone: `COLOUR_RGB` gets the id of the finish as
  its name, and its colour.
- **4.3** The readers know a finish again by that name, in VRML by the name of the `Material`. Other programs show its
  colour. Refining once more changes nothing.
- **4.4** A finish for `none` gives the surfaces without a colour one.
- **4.5** Where a mark was, the face below it is closed: in STEP the outline goes from the face, so that its surface
  is whole and exact, and among triangles the hole is filled in the plane of the face.
- **4.6** Only the marks that are named go. The ids of those left can be others in the new file.
- **4.7** A colour, finish or mark that is not there is an error, and nothing is written. What was written is read
  back before it is given out.
- **4.8** A STEP file keeps the characters it is written in.

## Known gaps

- Letters that are joined with each other, as in script, are one piece, and those that break the edge of a
  face are not found.
- Words of one or two letters are only listed.
- Writing that is a picture on a surface is not in these formats.
