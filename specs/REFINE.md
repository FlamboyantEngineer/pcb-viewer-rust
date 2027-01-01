# Refining supplied models

How a model that somebody else made gets the look of real materials, and loses the maker names, part
numbers and watermarks on it. The caller first asks what is there, lets a person or a program decide, and
then has a new file written. Nothing here needs a view.

Sources: `crates/pcb-scene3d/src/refine/` and `step/refine.rs`. Tests: `crates/pcb-scene3d/tests/refine.rs` and
the test modules in the sources. Runnable examples are `modelrefine.rs` and `modelpieces.rs`
in `crates/pcb-scene3d/examples/`.

| Format | Survey | Written as |
| --- | --- | --- |
| STEP, also compressed (feature `step`) | yes | the same text with other colours and without the marks, not compressed |
| IGES, also compressed (feature `step`) | yes | the STEP file made from it ([IGES.md](IGES.md)), also without a choice |
| VRML 2, also compressed | yes | one shape for each material, with the same triangles, not compressed |
| STL | yes, and its pieces | not written: it has no colours |

## PV-REFINE-1 Finishes

- **1.1** `FINISHES` lists metals and standard plastics, each with an id, a name and a colour that no other one
  has. Plastics have the number of the RAL Classic colour where they stand for one; their values are
  approximations for a screen.
- **1.2** `suggest` takes a gray for shiny metal, also one that leans to blue as in CAD programs. Dark grays (below
  a lightness of 35) are black or dark gray plastic, and near white is white plastic.
- **1.3** An orange tone, from copper over orange to light gold, is gold.
- **1.4** Any other colour is the plastic that looks most alike, by the CIE94 difference.
- **1.5** What can be seen through is plastic.
- **1.6** `matte-tin` is electroplated tin that was not melted: light, slightly warm and the least shiny of the metals.
  `suggest` never gives it, as a colour alone does not tell it from shiny metal.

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
  for removal, and most of them are not listed at all. Nor are loose pieces recommended that go more than 0.05 mm into the
  face that they lie on, and the pockets that such pieces fill: terminals without leads are held so. Some files have
  only the side of a terminal that is seen, so that pockets that are covered on the side that faces the board (-Z) are not
  recommended either.
- **3.4** A single shallow piece with an outline of more than six corners is a sign. It is recommended when it is
  beside writing that is recommended, as a logo is, and otherwise only listed. The same bytes give the same ids.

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
  back before it is given out. With finishes by colour alone a STEP file is parsed for that and not cut into triangles, so
  one that gives no triangles is refused when it is shown.
- **4.8** A STEP file keeps the characters it is written in.
- **4.9** A gzip file inside a gzip file is `ModelError::Unsupported`, as for every other reader.

## PV-REFINE-5 Pieces

For a model that has one colour, or the wrong ones: which body, volume or face is made of what.

- **5.1** `pieces` lists the bodies (`1`, `2`, …), the volumes that stand out of a flat face of one, such as pins
  (`1.1`, `1.2`, …), and the faces of each (`f1`, `f2`, … through the whole model). In a STEP file the parts are those
  of `step::parts`. In a triangle model a body is what hangs together; where more than
  two faces meet in one edge two bodies touch, and the shapes of the file tell them apart. A face is what makes up one flat or
  smooth surface. What is cut into a face belongs to its body. The same bytes give the same pieces, to the last digit of
  the angles between them.
- **5.2** `Pieces::find` reads `1`, `1.*`, `1.2-1.9`, `*`, `f12`, `f12-f40` and several of them with commas. `Pieces::names` writes
  a choice as short as that.
- **5.3** `Pieces::select` finds faces by the piece they are in, a box, the way they face, their shape, area and colour.
- **5.4** `Pieces::spread` goes on from some faces over smooth edges, or up to the inside corners, which gives a whole
  pin where it is joined with the body. A bend is no corner, and a seam between two faces in one plane ends it too.
- **5.5** `Choices::areas` gives pieces a finish. A later area goes over an earlier one, and all of them over the
  finishes by colour.
- **5.6** Nothing but the material changes: a STEP face gets a style of its own and is as clear as before, and
  triangles move to a shape of that material. A face that a mark was on is closed with its finish.
- **5.7** A piece or finish that is not there is an error, and nothing is written.
- **5.8** `Pieces::place` moves all of it into another frame, such as that of a footprint.
- **5.9** `picture::draw_pieces` (feature `picture`) draws the faces in given colours with a line between them, and
  says which face is at each pixel.
- **5.10** `Pieces::alike` adds the faces of the same form and size, also turned by quarters: all pins from one. Of a piece
  that has less than half of these faces none is added.

The names belong to the bytes that they were read from. A file written with other materials can have others.

## Known gaps

- Letters that are joined with each other, as in script, are one piece, and those that break the edge of a
  face are not found.
- Words of one or two letters are only listed.
- Writing that is a picture on a surface is not in these formats.
