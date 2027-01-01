# Arrows, surface currents and field lines

Vectors at points as arrows, lines that follow a vector field, and paths a host has.

Crates: `ecad-field` turns samples into arrows and lines, without a renderer. `ecad-scene` has
the layers of them (`ecad_scene::field::vectors`). `ecad-egui` draws and picks them
(`ecad_egui::field::vectors`). Tests: the test modules of `phasor.rs`, `arrows.rs` and
`trace.rs`, `crates/ecad-egui/tests/vectors.rs`, and `field-viewer --verify` for the pixels.

Points are in scene millimetres (PV-SCN-1). The numbers and units are those of the host; nothing here
computes a field quantity.

## PV-FIELD-30 Phasors

- **30.1** A phasor holds complex peak amplitudes of three components. The host says with `TimeSign`
  whether they belong to `exp(+jωt)` or `exp(-jωt)`.
- **30.2** `phasor::instant` gives the real vectors at an angle. For the phasor (1, -j, 0) under
  `exp(+jωt)` they point along X, Y, -X and -Y at 0°, 90°, 180° and 270°. A component that is 0 at a
  quarter turn is exactly 0.
- **30.3** The phase of an amplitude of 0 is masked, not 0. A magnitude has no phase.
- **30.4** `phasor::peak` is the greatest length over a cycle and `phasor::rms` the root mean square.

## PV-FIELD-31 Arrows

- **31.1** `arrows::on_grid` and `arrows::at_points` make arrows from samples, in the axes of the scene
  or of a `Basis`. A basis turns a vector and keeps its magnitude. The same input gives the same arrows.
- **31.2** The length shows the direction only, the magnitude in proportion, or its logarithm between
  two bounds. No arrow is longer than `longest_mm`; those cut short are counted,
  each once.
- **31.3** Arrows stand at least `spacing_mm` apart, in every direction and also on a grid whose sides
  are not perpendicular, and farther when there would be more than `most`.
- **31.4** A sample without a value gets no arrow and is counted.
- **31.5** A vector of 0 gives no arrow. It is listed apart and drawn as a dot.
- **31.6** With a surface, only the part of a vector along it is kept. The parts removed that are
  greater than allowed are counted, and the greatest is reported.
- **31.7** `Arrows::within` keeps arrows in a region. One that would leave it slides back along itself
  and keeps its length; one longer than the region is cut and counted. `Arrow::at` stays the place of
  the sample.
- **31.8** `Footprint` says where some meshes are seen from above, wherever their instances lie, and
  puts samples on their outer face: the one farther from the middle of their own board, also of a board that is
  lifted or turned over. Holes and clearances are open.

## PV-FIELD-32 Lines

- **32.1** `trace` follows the direction of a field with fourth-order Runge-Kutta steps. A step is a
  part of the local sample spacing along the line, at most half, and gets smaller where the line bends.
  Thin layers do not shorten the steps of a line that runs along them.
- **32.2** A constant field gives straight lines. The field (-y, x, 0) gives circles that close, with
  a radial drift under 0.001 mm for radii of 0.7 to 9 mm at a spacing of 1 mm.
- **32.3** A line ends at the end of the box, at a place without a value, where the magnitude is no
  greater than `near_zero`, where the field turns against itself, at its own seed, and at the limits
  of steps, length and points. `FieldLine::ends` says which.
- **32.4** For samples whose cells are known, no piece of a line passes over a place without a value.
  `Volume::stretch` looks at each cell that a straight piece crosses, with the samples that a
  probe there reads: the nearest one, or all that are mixed. A `Grid3` and a `PlaneStack` do it, and any
  `Volume` of a host that says so. A place on the border of two cells belongs to the one
  after it. The line ends before the gap, at most 1/64 of its longest step away, or where the samples
  end.
- **32.9** Of a source that answers for points only, such as `from_fn`, a line can pass through less
  than 1/16 of the local spacing without a value, as at the corner of a cell.
- **32.5** Seeds come from the host, as from a click, or from a line, a plane or a grid
  (`line_seeds`, `plane_seeds`, `grid_seeds`). How close lines lie follows from the seeds only.
- **32.6** `TraceJob` traces one line for each step. Done in steps it gives the lines of `trace`.
- **32.7** `TraceWork` runs a job on a thread, or in slices between frames where there are no threads.
  A new job ends the one before, whose lines are dropped however late they come. A job that fails, as by a panic of the
  field, ends without lines, and a frame is asked for in which `poll` finds that out.
- **32.8** `StreamLines::supplied` takes paths of the host. They are never named field lines.

## PV-FIELD-33 Snapshots

- **33.1** Every layer has a `SnapshotKey`: the field, and the frame with its time, frequency and
  phase. The host gives each layer to a view together with the key of what it shows now.
- **33.2** A layer whose key differs is neither drawn nor picked. `outdated_vectors` lists it.
- **33.3** The same holds for a layer made for another revision of the scene.
- **33.4** The legend and each probe name the snapshot.

## PV-FIELD-34 Drawing

- **34.1** Colours are those of the `ColorScale` that the legend shows, without light and shade, or one
  colour for all. A magnitude out of range or missing has the pattern of the legend.
- **34.2** Lines have the same width in points at every distance. Heads along a line keep their
  distance in millimetres and their size in points.
- **34.3** Arrows and lines are hidden by what is before them. They are drawn 0.05 mm nearer to the eye
  than they are, so that those on copper show through its coating. They lie under see-through bodies.
- **34.4** With `on_top` a layer is drawn over everything.
- **34.5** `VectorLayer::on_meshes` ties a layer to meshes. It is shown while one of them is.
- **34.6** Traced lines and arrows have a dark outline, supplied paths a light one. The legend names
  field vectors, surface current, power flow, field lines and supplied paths apart.
- **34.7** Another phase or frame fills the buffers of arrows and lines only, once for each layer that
  the host keeps. Another scale uploads nothing. A view that nothing changes asks for no frame.
- **34.8** Without layers the picture is as before. Where instances cannot be drawn (before OpenGL 3.3)
  `vectors_unavailable` is true and probes still work.
- **34.9** The 2D view shows what lies in the board or within the given reach of its faces, seen from
  the side it looks at. The board hides nothing there.
- **34.10** `Scene3dView::clip` cuts arrows and lines when it cuts all bodies. A clip of chosen meshes
  leaves them whole, and what it opens no longer hides them.

## PV-FIELD-35 Probes

- **35.1** `Scene3dEvents::vector` and `ViewEvents::vector` name the arrow or line under the pointer,
  within 3 points beside it, on the head of an arrow as on its shaft; `vector_clicked` the one clicked. `vector_at` asks without the pointer.
- **35.2** A probe has the vector, the magnitude, the unit, the frame, the place, and the sample or the
  line. The vector of an arrow is that of its sample, whatever the length drawn.
- **35.3** On a line the magnitude is mixed between its points, and missing beside a point without
  one. The vector of a traced line has the direction of the line. A supplied path has none.
- **35.4** What a surface hides is not picked, by the rules for probes on surfaces: see-through
  surroundings hide nothing. A layer drawn over everything is always picked.
- **35.5** Of several under the pointer the nearest to the eye is picked, and of those at one place the
  last of the last layer, which is drawn on top. The 2D view draws without depth, so there it is the
  last drawn, whatever the height.
- **35.6** `Scene3dView::surface_at` gives the visible surface also when no field is shown, as a place
  to trace from.

## Known gaps

- Within one layer, lines that cross have no outline between them.
- An arrow or line is hidden or shown by its middle; one that touches a surface at a low angle can lose
  a part of its width there.
- `Arrows::within` looks at 16 places of an arrow, so it can miss a narrower gap.
- A job in slices is not interrupted within a line.
