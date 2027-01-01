# Sections through a scene and its fields

Cutting a scene open, values on planes through it, lines of equal value and values along a line. The
calculations are in `ecad-field` and need no renderer. `ecad-egui` draws them in
[the 3D view](VIEW-3D.md) and in a flat view of the section.

Sources: `crates/ecad-field/src/` (`volume.rs`, `contour.rs`, `cut.rs`, `profile.rs`),
`crates/ecad-scene/src/` (`scene3d/clip.rs`, `scene3d/cut.rs`, `scene3d/cut/`, `section.rs`, `field/plane.rs`) and
`crates/ecad-egui/src/` (`scene3d/handle.rs`, `section/`). Tests: the test modules in
those files, `crates/ecad-scene/tests/scene.rs` and `crates/ecad-egui/tests/sections.rs`.

Places are in the scene, in millimetres with Z up. A plane has a normal; "in front" is the side it
points to.

## PV-FIELD-20 Volumes

- **20.1** A `Volume` says what is known at any point: a value, or why there is none. A host can
  implement it for its own data. It is asked from worker threads.
- **20.2** `Grid3` has samples at equal steps in three directions, which need not be perpendicular. A
  linear field is read exactly at every point inside.
- **20.3** A corner without a value takes the values of the cells that touch it. Nothing is filled in.
- **20.4** With `Interpolation::Nearest` a sample stands for its cell, and a slice shows the cells.
- **20.5** `PlaneStack` has values on its planes only. Between two planes there are none, unless
  `with_max_gap` permits it for planes at most that far apart. Such a value is reported as
  interpolated. Along its planes it ends where they end.
- **20.6** `slice` gives the values of a volume on a box of a plane, from edge to edge. Of a volume of
  cells it gives the middles of equal parts of the box, each of which stands for its part. When
  `keep_going` says no it ends before the next row and gives nothing.

## PV-FIELD-21 Lines of equal value

- **21.1** `contours` gives the lines on which a grid has a value, as lines in the scene and in
  coordinates of the plane.
- **21.2** A line ends at the edge of the grid and at a gap. Otherwise it is closed.
- **21.3** When there are more pieces than the limit, the answer says that lines are missing.
- **21.4** `ColorScale::isoline_levels` lists the levels within the bounds, and none when there are more
  than asked for.
- **21.5** On a cyclic scale a grid is read the short way round between two samples, in the picture and
  by the probe. A line at the end of the turn is drawn once, and no line runs along the jump of the
  numbers.
- **21.6** `FieldPlane::contours` finds the lines at the first call, so a plane that only the 3D view
  shows costs none. Another scale finds them anew.

## PV-FIELD-22 Cuts through bodies

- **22.1** `cut_lines` gives the lines in which a plane cuts a mesh. The surface of a closed body gives
  closed lines, a sheet open ones. The inside is to the left of a line whose triangles run
  counter-clockwise seen from outside, also when the placement mirrors the mesh.
- **22.2** A face that lies in the plane is not cut. Its edge is a line only when the body lies behind
  the plane.
- **22.3** `cut_faces` fills the closed lines of one body. What lies inside an even number of lines is a
  hole. Open lines bound nothing.
- **22.4** `join_lines` closes the lines of a body whose surface is in several meshes.
- **22.5** Both stop when `keep_going` says no. Meshes with indices past their positions are refused.

## PV-FIELD-23 Values along a line

- **23.1** `profile` gives the values along a path, at a number of places or at a distance from each
  other. The last place is at the end of the path.
- **23.2** A gap is a gap in the profile too.
- **23.3** `profile_on` reads one grid. Places farther from its plane than `reach` have no value.

## PV-FIELD-24 The clip of the 3D view

- **24.1** `Scene3dView::clip` takes away what is in front of its plane. `Clip::slab` and `Clip::and`
  have a second plane, and what is in front of either is gone. Without a clip the view is drawn as
  if there were none.
- **24.2** `Clip::only` names the meshes that are cut. The others stay whole, so a cover opens over a
  board that is not cut.
- **24.3** Drawing, the wireframe, a highlight, the pins, component picks and probes ask the same
  question. A ray passes through what is taken away and meets the first thing that is left, in both
  projections, from below and on a board that is turned.
- **24.4** A cut through a body has a face in a muted colour of the body, with a hatch that no value has:
  dark lines on a light face and light ones on a dark face. The hatch lies on the face and does not follow
  the screen. Its lines are as far apart as the size of the part asks for, in steps of two, so that a
  chip has some too and moving another part changes nothing. Its way follows from the numbers of the
  part: no component is hatched as its board is, and up to four components and six bodies that follow each other
  differ. Two parts whose numbers lie farther apart may have the same. A body that gets another colour gives it to
  its cut face.
  A probe on it has `cut_face` and no value.
  The meshes of one component, and the bodies that follow each other in an added scene, are cut
  together: a part of several colours has a mesh for each colour, none of which is closed. Each piece of
  the face has the colour of the mesh with the longest part of its outline. A bore that is a mesh of its own
  stays open. All pieces of such a part have the hatch of its first mesh, wherever the plane is: meshes that
  follow each other are one part until their surface is closed. Of added bodies `Clip::only` cuts those it names.
- **24.5** The layers of the board are surfaces in the scene. A cut gives them their thickness from the
  scene, or a nominal one where the scene has none.
- **24.6** A surface of the scene that lies in the plane is seen before the cut face, and the foil before
  the laminate.
- **24.7** Moving the plane changes no mesh of the scene and uploads none of them again. While a
  level plane moves between the same faces of an upright body, its cut face is moved too, neither made nor
  uploaded again.
- **24.8** A frame reads 300 000 triangles for its cuts at most, those of the faces it fills included. All
  planes and a highlighted net share them. The triangles of a mesh are read once to be put in runs, over
  several frames when there are many; after that a cut reads those beside its plane only. A body that was
  begun is ended first, then come those without a face, the largest before the others, then those whose face
  is the oldest. Until its turn a body keeps its last face, laid onto the plane of the frame, so
  that none looks hollow while a plane moves. It has none before its first cut is made, nor where the plane has
  turned by more than 60 degrees since. While bodies are left, the view asks for another frame. When
  all are done, it asks for none.
- **24.9** `Clip::removes` tells whether a point is taken away and `Clip::cuts` whether a mesh is one that
  is cut, for a host that draws its own things.
- **24.10** Nothing of a scene that is no longer shown is kept, whether there is a clip or not.
- **24.11** A surface up to 0.0001 mm in front of a plane counts as in it, or up to 4 parts in 10 million of its
  largest coordinate where that is more: far from the origin single precision has coarser steps. Drawing
  and picking have the same limit. A cut face is drawn whole up to the other plane of the clip.
- **24.12** `ecad_scene::section::cut_scene` gives the bodies of a scene in a plane without a view: for each the name of
  its mesh, the lines in which the plane cuts its surface and the triangles of its inside, in millimetres of the plane. They
  are those of the 3D view and of `SectionView`, with the thickness of 24.5, all in one call that the host can stop.
- **24.13** With the feature `serde` a `Clip` is saved, with an origin, a normal and the first axis `u` for each plane.
  Without `u` a plane has the one of `Plane::across`. A normal without a direction is refused.

## PV-FIELD-25 Planes with values

- **25.1** `FieldPlane::slice` shows a volume on a plane, `FieldPlane::grid` a grid of the host and
  `FieldPlane::mesh` a flat mesh with values. `Scene3dView::set_field_planes` shows them, with or
  without a clip. A grid or slice keeps the fractional offset of its plane when its world
  position is rounded for drawing, so a distant probe still reads that plane.
- **25.2** The colours and patterns are those of the fields on surfaces. A place without a value is
  empty, or has the pattern of its reason.
- **25.3** Where a volume has samples in the plane itself, they are shown and no slice is made. A probe
  then names the sample.
- **25.4** A probe on a slice asks the volume, not the picture. Where the picture has no value, at most
  one step from the edge of a gap, the probe has none.
- **25.5** A probe says whether its value is interpolated.
- **25.6** A plane with values that lies in the clip plane is seen and probed before the cut faces.
  Where two planes close an opening, their values are compared by depth.
- **25.7** The clip leaves a plane with values whole. `FieldPlane::clipped` lets a clip of all bodies cut
  it too.
- **25.8** A mesh that does not lie in the plane it is given for is refused.
- **25.9** `read_again` reads the place of a probe in the volume, also when the plane has moved on.
- **25.10** The places of a slice are as far apart along each side as the samples of the volume are in
  that direction, or farther to stay within the limit. A slice along the cells of a volume shows each cell as it is. One across them has four places
  for each cell along a side, as far as the limit allows.
- **25.11** `with_samples` and `turned` show other values on the same surface, whose geometry is neither made
  nor uploaded again. Another number of samples is refused.

## PV-FIELD-26 The controls of a section

- **26.1** `SectionPlane` is level, upright along X or along Y, or tilted by two angles. Its offset is a
  scene coordinate in millimetres. `reversed` turns it to be seen from the other side.
  `SectionPlane::through_middle` cuts a scene in two and takes the half away that is nearer to the camera.
- **26.2** `section_controls` sets all of them and has a way back to the start. Lengths are written and typed in the unit it
  is given. Choosing a unit moves nothing.
- **26.3** `layer_heights` lists the outer faces of the copper layers and the middle of each board of the scene that
  lies level, with the instance and the id of the layer. `Display` names them in English. A level
  section can be put on one of them, and `SectionPlane::follow` snaps to the heights that the host gives it, these or
  others.
- **26.4** `Scene3dView::plane_handle` shows the frame of a plane with a handle, a `PlaneHandle`. It moves the
  plane along its normal and stays under the pointer. Where the normal points at the eye, a drag up brings the
  plane nearer, as the arrows show. The way of measuring is chosen when the handle is taken and stays, so the
  plane never jumps. The camera stays.
- **26.5** With `PlaneHandle::turns` there are two more handles, each on an arc, which turn the plane in the steps
  of `PlaneHandle::snap`, 5 degrees at first. They stay under the pointer too, and an arc seen from its edge is
  followed along the line that it is seen as. All three are together in the middle of the frame, where the plane
  turns, and have the same size on the screen at every zoom and depth. With the middle out of view they are at
  a side of the frame. A handle that would lie over another one is left out.
- **26.6** `Scene3dEvents::plane` tells `Began`, any number of `Previewed`, and one `Committed` with the planes
  before and after, or `Cancelled` with the plane before. The host moves the plane, by
  `SectionPlane::follow` if it has one, which takes turns too. A drag that moved nothing ends as `Cancelled`,
  and at no travel the plane is exactly the one before. The handles stay at the place of the last turn while
  it is in the plane and in the frame, so that a turn back ends exactly where the first one began.
- **26.7** The handles take the primary button only, as those of an instance do (PV-ASM-3.4), and a drag ends in the
  same ways (PV-ASM-3.6). The wheel and the other buttons over a handle are the camera's. While faces are chosen,
  in align and Measure mode, the frame stays and has no handles.
- **26.8** With the feature `serde` a `SectionPlane` is saved. What a file lacks has its default.
- **26.9** `AxisSection` is a section by the numbers that a person types: across X, Y or Z, an angle about each of the
  two other axes, its place along its direction and its side. It keeps the numbers that it was given, also those that say
  the same in another way. `turn` keeps the point under the middle of the scene in the plane, `follow` and `set_plane` take
  a plane and go on from the axis and the side it has, and turning the side round moves nothing. With `serde` it is saved.
- **26.10** `SectionTool` is the switch of a section: `toggle` cuts through the middle, across the axis that the camera looks along
  more, or where it was cut last, and shows all again. `follow` takes the events of the handles and says when there is
  something to save: a drag is one change when it ends, and a cancelled one is none. `Scene3dView::set_section` cuts the
  view by it.
- **26.11** Several rows of `section_controls` in one panel have lists of their own. They write the words of the host (`SectionWord`,
  PV-V3D-4.17).
- **26.12** A side of the frame that goes past the eye is drawn as far as it is in front.

## PV-FIELD-27 The section view

- **27.1** `SectionView` shows the cut faces and outlines of the bodies, the values, the lines of equal
  value with their numbers and the pins in the plane, all to scale. The grid of the values may have
  other axes in the plane and face the other way. It is seen from the front of the
  plane.
- **27.2** It tells where the plane is and from where it is seen, shows its axes and has a scale bar.
- **27.3** A probe gives what the 3D view gives at the same point, looking straight at the plane.
- **27.4** Pan and zoom stay while the plane moves along its normal. A plane in another direction is
  fitted to the bodies and to the values that lie in it. With neither in it, it is fitted as soon as there is one.
- **27.5** Pins farther than 0.02 mm from the plane are not shown.
- **27.6** Without a change it asks for no frame.
- **27.7** An instance that was moved, also in the same `Scene3dData`, is cut where it is now.
- **27.8** The cut faces are drawn from buffers that are uploaded once for a cut. Pan and zoom upload none
  of them again. Where the shaders do not build, egui draws the faces.
- **27.9** Where the values cannot be drawn from buffers, egui gets a picture of them with the same colours
  and a pattern for each reason. It is made of at most 20 000 places, at least 3 points wide, and again only when
  the view or the values change. Beside the values there is nothing. `field_unavailable` tells that it is so.
- **27.10** A click counts where it is made, also when the pointer has moved on within the same frame. A drag ends without
  one, also when another button was pressed on the way.
- **27.11** `SectionView::{navigation, unit, look}` are those of the other views: the mouse scheme and the keys of a drawing, the unit
  of the title and the bar, and the colours and words of what is written over the section.

## Known gaps

- The section view and a clip of the 3D view in the same plane each make their own cut. Outlines in the
  section view are made again with each pan and zoom.
- What fills or plugs a via is in the scene as its end faces only, so a cut through it has no face
  there.
- A phase given at the vertices of a mesh, or mixed between the planes of a volume, still jumps at ±180°.
  A volume of phasors does not.
- A contour line in the 3D view can be broken where the field is flat.
