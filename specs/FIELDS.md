# Fields

Numbers that something else computed, shown on the surfaces of a board and read back. `ecad-field` says
what a sample means and has no renderer; `ecad-scene` puts samples on a scene and reads them without a view;
`ecad-egui` draws and probes in the [3D view](VIEW-3D.md) and
the [2D view](VIEW-2D.md).

Nothing here computes a field quantity, converts a unit or reads a file.

Sources: `crates/ecad-field/src/`, `crates/ecad-scene/src/field/`, and `field/`, `scene3d/fields.rs` and
`canvas/field.rs` in `crates/ecad-egui/src/`. Tests: `crates/ecad-field/tests/`,
`crates/ecad-scene/tests/fields.rs`, `crates/ecad-egui/tests/fields.rs`, the test
modules in those files, and `field-viewer --verify` for the pixels.

## PV-FIELD-1 Values

- **1.1** Places are in the scene of PV-SCN-1: millimetres, right-handed, Z up. Values are `f32`.
- **1.2** Each sample has a value or a reason for having none: masked by the host, missing, or not a
  number. 0 is a value.
- **1.3** Between samples a value is mixed only when every corner that counts has one. A gap is never
  filled. A mix lies between the least and the greatest of its corners, so a flat area keeps its value.
- **1.4** `Samples::version` differs between any two sets of samples. Views upload a set once.
- **1.5** `Grid2` has samples at equal steps in two directions, which need not be perpendicular.
  `Interpolation::Nearest` shows a cell around each sample.
- **1.6** A `Cycle` keeps what a number or the length of a vector has of the cosine and of the sine.
  `Cycle::at` gives the samples of an angle without working them out, and they read as those that
  `phasor::instant` makes. All angles share one `Samples::stamp`. `Cycle::stats` holds every moment.
- **1.8** The number of samples of a grid is bounded (LIMITS.md), not the length of a side. A renderer that
  cannot hold a long side says so itself.
- **1.9** With the feature `serde`, samples, `Grid2`, `Grid3`, `Plane`, `ColorScale`, `FrameId`, statistics, ticks,
  hot spots and profiles are written and read, with names in snake_case. A sample without a value has its
  reason and the number 0. What is read passes the checks of the constructors: data that they refuse is
  an error. A moment of a `Cycle` is written as its numbers.
- **1.10** `CellMesh` indexes 1 to 250,000 rectangular cells. Each has a world centre in
  millimetres, three right-handed orthonormal axes and three positive full lengths. The list
  position is the cell ID. Cells may differ in size and orientation. Overlapping interiors,
  invalid transforms and lengths below coordinate resolution are errors. Checking the index
  allows 256 candidate box pairs per cell on average.
- **1.11** The only association of a `CellField` is one constant sample per cell. A coordinate
  query returns the lowest cell ID on a shared boundary, even when masked. Outside the cells
  it has no ID and no value. `cell_at` lets a host read its higher precision values by the
  same ID. A field requires matching revision, sample count, finite numbers, a quantity ID,
  a name and a unit label (empty for dimensionless quantities). Vectors use world axes.
  `local_vectors` turns local values once when binding them. Arrows use those same values.
  Hosts reject unknown archive layouts before passing cells to this typed interface.
- **1.12** `CellSurface` clips scene triangles to cell boxes and `FieldPlane::cells` clips a
  section to the same boxes. Both store offsets local to the clipped pieces to retain thin layers far from
  scene zero. The original cell ID on each triangle selects its displayed
  value and its probe reading, including partial contacts. Holes have no triangles. The
  surface retains its registration and may be reused for another frame of that mesh.
  A surface on the side of a cell belongs to it, also where single precision puts the corners of the mesh a little
  outside: by up to 5 parts in 10 million of its largest coordinate, and by no more than an eighth of the thinnest side of the
  cell. Where two cells have that side, the lowest ID owns it. A section has no such allowance.
  A changed revision or placement prevents reuse. Clipping is bounded to 1,048,576 output
  triangles per surface or section and 16,777,216 clipping operations per mesh. A part of a face
  is clipped only by the cells whose boxes meet it, so a contact of one large and many small cells
  takes a number of clips that grows as their number.
- **1.13** `elements::ElementMesh` shares the spatial index, limits and section clipper of
  1.10-1.12. It accepts up to eight nodes per allowed element, in world mm. The array index
  identifies the original element. The host assigns the physical region. A tet starts at
  its reference origin with three positively oriented edges. A wedge or hex starts with the
  positive bottom ring and then corresponding top nodes. The convex sides must be planar.
  Reject invalid connectivity, overlaps, inverted or collapsed elements and maps without
  a positive Jacobian certificate. Unused coordinates must also be finite.
- **1.14** `ElementField` has one constant sample per element or one sample per numerical
  node with linear tet, wedge or trilinear hex shape functions. A point must pass the
  outward plane and inverse reference map tests. A missing active sample makes the result
  unavailable. Vector values are in world axes. A read retains the parent element ID.
- **1.15** Distinct node IDs remain independent at the same world coordinates. A shared
  point has one nodal value only where the contributing node IDs and weights agree.
  Otherwise, and on a boundary between element constants, the result has no sample or
  value until an explicit side or visibility filter leaves one trace. The host owns the
  mesh generator, contact law, solver and archive.

## PV-FIELD-2 Colour scale

- **2.1** One `ColorScale` colours the 3D view, the 2D view and the legend. Its bounds do not follow
  the data, so views that share it can be compared.
- **2.2** The mapping is linear, logarithmic, symmetric about 0 or cyclic. The bounds lie at exactly 0
  and 1; those of a cyclic scale are the same colour.
- **2.3** `ColorScale::automatic` holds every value of a `Stats`. A constant field gets a range around
  its value. Without a value there is no scale. `Stats::union` joins layers and frames. For a `Cycle` it
  holds every moment, except on a logarithmic scale those of a number that gets to 0 or of a length
  under a thousandth of its own greatest.
- **2.4** A value out of range has the colour of the end it passed, with a pattern. Not positive on a
  logarithmic scale, masked and not a number have patterns of their own. A missing value is not drawn.
  A value past a bound by no more than a millionth, as interpolation leaves it, is at the bound.
- **2.5** Isolines are counted from 0, or as lines for each decade. A bound that is a level has its line,
  also far from 0.
- **2.6** Viridis, Magma, a diverging and a cyclic palette are built in. `Palette::Custom` takes the colours of
  a host, in equal steps. The text of a review does not hold them (PV-FIELD-44.4). As JSON they are written
  and not read.
- **2.7** `color_legend` shows the bar, ticks, unit, isolines and each special case that the data has,
  for a `Cycle` at any moment. A legend that is asked to be too low for the names of these cases is as
  high as they need, and as wide as its longest text. `color_strip` (feature `legend`) is the same key lying down,
  for a narrow view.
- **2.8** `color_legend`, `vector_legend`, `gap_list` and `profile_plot` write the words of the host (`FieldWord`, PV-V3D-4.17),
  and the last two write lengths in the unit they are given.

- **2.9** With the `legend` feature, `ScaleSettings` edits a host-owned scale in Properties.
  Automatic bounds use the named statistics scope. Manual bounds stay fixed across frames.
  Hosts can save the accepted range policy alongside the resolved scale. Restoring automatic bounds
  applies the same mapping, palette, opacity and contour spacing to new statistics.
  Both the preview and the legend use the same sampled palette, tick positions and isolines.
- **2.10** Invalid edits leave the last accepted scale intact. A logarithmic range requires
  positive bounds, a symmetric range a positive limit, a cyclic range a positive period.
  Without usable data the editor names that state. Reset restores automatic bounds.

## PV-FIELD-3 Layers

- **3.1** A `FieldLayer` is made for one revision of a scene. Data for another revision, a mesh that is
  not in the scene, a wrong number of samples and an index outside are refused, and nothing of the
  refused data is kept.
- **3.2** Samples belong to a mesh by its `MeshId`, never by its place in a list, its size or its
  position.
- **3.3** `on_vertices` mixes over each triangle, `on_triangles` and `on_cells` give flat colours,
  `on_grid` reads a grid at each point no farther than `reach` from it. The grid goes along with the instance of the
  mesh (PV-ASM-1.4).
- **3.4** `SurfaceMesh::new` takes a mesh of the host with its own triangles and a transform. With `on` it
  is shown and hidden with that mesh. It is made once: layers that put samples `on` it share its
  triangles. `on_surface` does both for a surface that is used once.
- **3.5** `FieldInfo` has the field, its name, its unit and its frame. A frame is matched by every bit of
  its index, time, frequency and phase.
- **3.6** `SurfaceMesh::divided` divides the large triangles of a body until no edge is longer than a step, so
  that `on` can give every side values of its own. Triangles beside each other are divided at the
  same points. Long, thin triangles, as between the holes of a board, get pieces by their length and not by its square: the
  number stays within a few times area / step² + length of all edges / step. More than 4 million are refused (`Size`).
  It is made once and shared by the layers of all frames. It goes along with the
  instance of its mesh (PV-ASM-1.4).
- **3.7** `FieldLayer::turned` gives the layer of a `Cycle` at the phase of another frame, with the same
  scale. Samples that are not of a cycle and a frame without a phase are refused.
- **3.8** `Sampler` takes a function to any meshes: a grid for what lies flat in the board, shared by all
  layers at one height and by a copper layer with its coating, however near the next copper layer is, a divided surface for other large triangles, and else the vertices. It keeps the
  divided surfaces while the scene has the same revision, and asks for values where they are then. A mesh without points does not count for the size of a grid.
- **3.9** `FieldLayer::stats` reads the samples at the first call only. Clones and the same layer in other
  colours share the counts, and samples that are added are counted at the next call.
- **3.10** Layers, planes and `Difference` are in `ecad-scene`, which needs no user interface: a program
  without a window reads hot spots, gaps, marks, profiles and differences. `ecad_egui::field` and
  `ecad_egui::review` have the same types.

## PV-FIELD-4 Drawing

- **4.1** The colours are those of the legend, without light and shade, also on a body that is seen
  through: the body is left out where its values are, and seen where they are missing.
- **4.2** A field is drawn with the triangles of the surface it is on, at the same depth. Holes, slots,
  clearances and hidden layers stay as they are.
- **4.3** `Scene3dView::surroundings` shows the rest of the scene solid, see-through or not at all, or
  draws the field through it. Without a field it has no effect.
- **4.4** Another scale, camera or visibility uploads no samples and no mesh, and neither does a grid that
  only moved. New samples upload only themselves. The same samples under another map of cells, on
  triangles in place of cells or in rows of another length are uploaded again: what is drawn is always
  what a probe reads. Values on triangles or cells serve every mesh with that many triangles.
- **4.10** Values that are not drawn stay on the GPU while the host holds their `Samples`, so a frame
  that comes round again uploads nothing. A view keeps at most 128 MiB each of values in buffers, of
  grids and of arrows and lines that it does not draw, the least recently drawn go first. Meshes that
  are not drawn are freed. A surface beside the picture is not drawn and keeps what it has on the GPU.
- **4.11** The shader works out the phase of a `Cycle`. The amplitudes are uploaded once, and another
  angle uploads nothing.
- **4.12** Where a scale is see-through, the triangles of a surface that face away are drawn before those
  that face the eye. A closed surface looks the same in whatever order its triangles come. The 2D view
  and the section view, which have no depth, do so with every scale: of a surface with two sides they
  show the one that a probe reads.
- **4.5** A layer of another revision is not drawn and not probed until its scene is back.
- **4.6** Meshes that load later or are filtered keep the values given for them.
- **4.7** `DrawingView::set_fields` shows the layers of the 3D scene in the 2D view, from the far side of
  the board to the near one with the active layer last, under the selection. Its own layer switches
  apply.
- **4.8** Without fields both views draw what they drew before. With one, an idle view asks for no
  frame.
- **4.9** `fields_unavailable` is true when fields cannot be drawn, or one of them because its grid is
  too large for a texture. The views and the probes still work, and a view that finds it out asks for
  another frame.

## PV-FIELD-5 Probes

- **5.1** `Scene3dEvents::probe` and `ViewEvents::probe` say what is under the pointer, `probe_clicked`
  what was clicked. `probe_at` asks without the pointer.
- **5.2** A probe has the instance, mesh, layer, triangle, sample, place in the scene and in the frame
  of the mesh, field, unit, frame, value or reason for none, and whether the value was mixed.
- **5.3** The value comes from the samples by the rules of the shader, never from a colour.
- **5.4** Only what is seen is probed: a solid surface in front has the probe, without a value when no
  field is on it. See-through and hidden surroundings let it pass.
  A cut face stops a probe exactly where it is drawn solid. A model drawn as lines hides nothing,
  and a field on it is painted and probed as on its faces.
- **5.5** A linear field is read to within 2e-5 at coordinates of a small board: vertices are kept in
  single precision.
- **5.6** A `Pin` marks a probe in the view while its place is seen. One that is not in the picture is
  not clicked. `read_again` reads the same place after the samples changed, also when the surface has
  other triangles now. It gives nothing when the surface is not there any more.
- **5.7** `surface_at` and `is_visible` answer without a field too: which surface is seen at a point of
  the view, and whether a point of the scene is in the picture with nothing before it. A body with an opening hides only what
  its surfaces hide.

## Known gaps

- With `on_vertices` a field that bends within one large triangle is drawn and read as if it did not.
  Use a grid or a `Sampler` there.
- Where many surfaces of one height overlap in the 2D view, the last one drawn is seen; the 3D view
  has them at their own depths.
