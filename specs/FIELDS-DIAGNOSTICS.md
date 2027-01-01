# Looking at the data of a field

The triangles and samples behind a picture, the places without a value, the samples that stand out,
the values along a line and pictures that can be taken again. The calculations are in `ecad-field` and
`ecad-scene` and need no view, so they can run on another thread. `ecad-egui` draws the results in
[the 3D view](VIEW-3D.md).

Sources: `crates/ecad-field/src/` (`gaps.rs`, `hotspot.rs`, `profile.rs`),
`crates/ecad-scene/src/field/` (`diagnostics.rs`, `inspection.rs`, `places.rs`, `profile.rs`) and
`crates/ecad-egui/src/` (`field/gap_list.rs`, `field/edges.rs`, `field/profile_plot.rs`,
`scene3d/samples.rs`, `scene3d/profile.rs`). Tests: the test modules in those files,
`crates/ecad-scene/tests/fields.rs` and `crates/ecad-egui/tests/diagnostics.rs`.

A sample is a number the host gave: at a vertex, for a triangle, for a cell or at a point of a grid.
Places are in the scene, in millimetres with Z up.

## PV-FIELD-45 Edges of the triangles

- **45.1** `Inspect::edges` draws the edges of the triangles that carry the values. An edge is as wide
  near as far, and has a dark rim so that it is seen on every colour.
- **45.2** An edge is hidden where its surface is, ends at the clip and is drawn in 3D, in 2D and in the
  section view.
- **45.3** Where triangles are only a few pixels large, their edges fade instead of covering the
  colours.
- **45.4** Neither edges nor `Inspect::only_gaps` change what a probe reads.
- **45.5** `Scene3dView::wireframe` is something else: the lines of the parts, seen through everything.

## PV-FIELD-46 Marks of samples

- **46.1** `SampleMarks` has a mark at the place of each sample of a layer or a plane: a vertex, the
  middle of a triangle or a cell, a point of a grid.
- **46.2** There are at most `MarkChoice::most` marks. `left_out` and `note` say how many samples have
  none. Of a grid every so many rows and columns are left. Where very few marks are allowed, there can be
  none.
- **46.3** Of a grid only the samples that count on a surface have a mark there: those whose cell the
  surface touches.
- **46.4** A mark goes with its mesh when that is hidden, and with a clip that cuts it. Marks of another
  field or frame than the view has are not shown.
- **46.5** `MarkChoice` picks samples without a value, or those near a place.
- **46.6** A mark has the colour of its value or the sign of the reason to have none. `mark_at` and
  `Scene3dEvents::mark` name the sample and give its value as the host gave it.
- **46.7** Marks that do not change are uploaded once and ask for no frame. Those of all bodies are drawn
  together.
- **46.8** A mark is hidden by what is before it, also by a surface close above its own while the whole
  board is in view. On its own surface it is seen, at a low angle perhaps in part. Marks on the wall of a
  hole do not show through the board.
- **46.9** `LayerPlaces` keeps where the samples of a layer lie. Marks, gaps and hotspots of the next frame
  are read from it without a look at the triangles. It is refused for a layer whose samples lie
  elsewhere.

## PV-FIELD-47 Places without a value

- **47.1** `Inspect::only_gaps` leaves out the values and shows each place without one by its reason.
  Missing data, which is otherwise not drawn, is striped blue.
- **47.2** `FieldLayer::gaps` and `FieldPlane::gaps` list regions: samples side by side without a value
  for the same reason, also where the triangles do not share vertices. The largest come first.
- **47.3** A region has its number of samples, its box, and as its place the sample nearest to its
  middle.
- **47.4** The list has at most as many regions as asked for and says how many more there are.

## PV-FIELD-48 Samples that stand out

- **48.1** `FieldLayer::hotspots` and `FieldPlane::hotspots` give the highest, the lowest or the largest
  samples with their exact value, place, unit and number. Two are at least the separation apart.
- **48.2** A sample of a grid counts only where the surface is. Given the scene shown, samples on hidden
  layers do not count.
  Samples that two grids share at different places count at both.
- **48.3** `Scene3dView::hotspots` marks them with a diamond. One that something hides is an empty
  outline. One on a hidden layer or in front of the clip is not shown.

## PV-FIELD-49 The profile along a line

- **49.1** `FieldLayer::profile`, `FieldPlane::profile` and `Profile::of_volume` give plain data: at each
  place the distance, the point, the value or the reason to have none, and the mesh.
- **49.2** On surfaces the nearest one within `reach` is read, by the rules of the probes. A place over a
  hole or bare board has no value.
- **49.3** What the clip takes away and meshes that the scene given lacks are not read.
- **49.4** No value is made up between two places that have one.
- **49.5** For a plane the line is moved into it.
- **49.6** `profile_plot` draws the values over the distance with their unit. The curve ends at a gap,
  whose reason is written on the background, and where a phase begins its next turn on the scale. It
  gives the place under the pointer.
- **49.7** `Scene3dView::profile` draws the line, dotted where it has no value, and marks one place.
- **49.8** `Scene3dView::scale_bar` draws a length in a parallel projection. In perspective there is no one
  scale and no bar.
- **49.9** The example `field-viewer` saves beside every picture the words that take it again: the cameras,
  the field and its phase, the planes, what is shown and the size of the window.
- **49.10** `FieldLayer::profile_places` keeps where the line meets the surfaces, to read the profile of the
  next frame there.

## PV-FIELD-50 Numerical cell inspection

- **50.1** `inspection::CellTag` follows `CellMesh` order in scene mm. Hiding cells or drawing
  fewer edges leaves body, cell and local side IDs intact. Changing tags, selection or mode
  rebuilds the inspection. A different scene revision or arrangement hides the old layer.
- **50.2** Outer side outlines come from the host's six-bit mask and oriented cell axes. A
  cut uses the polygons of all visible cells intersected by the plane. Fan diagonals have no
  stroke. The lowest visible ID owns a shared patch. Holes have no polygon.
- **50.3** The surface preview carries all visible sides for depth tests and probes. At most
  `Options::limit` ordinary sides have wire edges. Selected cells or faces retain their
  outlines independently. The section is complete or returns an error.
- **50.4** A probe of the current layer gives the original body and cell, the local side on
  exterior hits and the point in mm. A different field, stale cut or occluder gives no
  inspection hit. Where a side has several contacts, the host identifies the patch.
  A local frame preserves thin cells on both exterior and section probes far from scene zero.
  A section keeps its height and the width of thin cells even when another cell lies far from the cut.
- **50.5** The default shows neutral lines. Material and region colours come from the host's
  palette. The material view exposes matching slots through `material_slots` and
  `region_colors`. An unassigned material has the masked pattern. The size legend shows longest edge
  in mm and the aspect legend shows longest divided by shortest. Counts cover visible cells.
- **50.6** A contact known only by its area and centroid has a point marker with the area in
  its label. A finding with a known point can use the same setup marker path. Neither changes
  which scene parts are visible.
- **50.7** `ElementInspection` follows 50.1-50.5 with the ordered elements of 1.13.
  The tag body equals the region and bit positions index `Connectivity::faces`.
  Exterior faces and cuts use local frames to retain thin elements far from scene zero.
  Scalar results reuse the host colour scale and count original visible samples once.
  A scale with a unit needs that of the field.
  Geometry colours use the same modes as cuboids, with actual element edge lengths.
- **50.8** Render the clipped polygons by interpolating the parent values at their
  corners over each display triangle. Preserve separate corners for separate traces.
  A coplanar cut partitions partial contacts and suppresses only the ambiguous patches.
  Isolating one side can expose its trace. Use `ElementInspection::hit` to read a
  picked value. It reconstructs the point from the parent's double precision corners
  and evaluates the element field there, even when interpolation across a rendered
  triangle would differ. The result includes parent, region and reference coordinates.
- **50.9** The `ecad-scene` example `mixed` checks the native and offline WebAssembly
  paths with identical data and camera rays, including partial coincident traces, a
  moving cut, a void, visibility and a pick with a zero outline budget.

## Known gaps

- Marks, hotspots and the line of a profile are drawn in the 3D view only.
- A surface that reaches out of its grid has no samples there. `only_gaps` shows the place, the list of
  regions does not have it.
- An edge at the rim of a surface seen from the side can be half as wide.
- A gap narrower than the spacing of a profile can fall between two places.
