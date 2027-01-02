# 3D view

`ecad_egui::scene3d::Scene3dView` shows the scene of [SCENE.md](SCENE.md) in an egui application, with
OpenGL natively and WebGL 2 on the web. Measuring in it is in [MEASURE.md](MEASURE.md).

The scene, the camera, loading and picking of triangles are in `ecad-scene`, which knows of no user interface;
`ecad-egui` has the same types under its own paths.

Sources: `scene3d.rs` and `scene3d/` in `crates/ecad-scene/src/` and in `crates/ecad-egui/src/`. Tests:
`crates/ecad-scene/tests/scene.rs`, `crates/ecad-egui/tests/` (`progressive.rs`, `scene_layers.rs`, `model_stream.rs`, `scene_marks.rs`,
`instance_looks.rs`, `many_parts.rs`, `idle.rs`, `view_cube.rs`, `gestures.rs`, `random.rs`, `painter_calls.rs`,
`scene_pictures.rs`) and the test modules in those files.

## PV-V3D-1 Set-up

- **1.1** The host must use egui's `glow` renderer with a depth buffer, in eframe
  `depth_buffer: 24`.
- **1.2** `unavailable()` is true when the shaders could not be built, and in the third frame in sight when the renderer
  of the host has run no callback of the view, as `wgpu` does not. The view asks for these frames itself. It has no scene then and says so
  in its middle (`SceneWord::NotDrawn`). A view out of sight proves nothing, and the first callback that runs ends it.
  A program that nobody paints, such as a test of a host, says so with `run_unpainted`.
- **1.3** Shaders need GLSL 1.40 or ES 3.00 (desktop GL 3.1, WebGL 2). Both give the same picture.
- **1.4** A view that is dropped leaves its buffers to the next 2D or 3D view that is drawn, because only
  then the context is current. `ecad_egui::free_dropped_on_paint(ctx)`, called once after closing a
  view, frees them when no other view is shown, and `free_dropped(gl)` does so at once.
- **1.5** Views of one GL context share the buffers of the meshes that both show: a second view of a scene
  uploads nothing. So do the fields of a 2D view and of a section view, beside a 3D view and beside each other. A buffer is
  freed when the last view lets go of it: when that view is closed or no longer draws the mesh. A mesh that was given
  other vertices or triangles is another mesh, and another GL context has none of them.
- **1.6** One frame uploads at most 64 MB of meshes, or one mesh that is larger, the largest first. While
  some are missing the view draws what is there and asks for another frame.
- **1.7** A view that nobody touches asks for no more frames, whatever is switched on in it.
- **1.8** A scene of 200 000 triangles or more that is painted again as it was, as egui does whenever something moves beside it,
  is drawn once more into a picture and from then on shown as that picture, until anything of it or the camera changes.
  The picture has the size and the samples of the view. There is none while meshes are still to be uploaded or
  fields, arrows or lines of values are on show.
- **1.9** An opaque mesh of 16 384 triangles or more is drawn in parts of about 2048 that lie together. Those outside the view are left
  out. The mesh in the scene keeps the order of its triangles.

## PV-V3D-2 Data

- **2.1** `Scene3dData::build(board, &options, &mut loader)` builds the scene and loads every model.
- **2.2** `Scene3dData::board_only` gives the board first. `ModelStream` then adds components (5.1), and
  `load_components_parallel` does so in one call, on threads. An error of its decoder is the `missing_reason` of the
  model.
- **2.3** `filtered` leaves meshes out, for example by layer (`CpuMesh::layer`). A mesh without points does not count for
  the box of a scene, of a component or of the net on show.
- **2.4** `MemoryModels` loads models from bytes keyed by path, for hosts without a file system. A path
  with a variable is also looked up by the part after it, then by file name alone. As with files on
  disk, `.` and `..` are resolved and the extension matches in lower and in upper case. `try_load_with`
  finds the bytes for a decoder of the host, which can take the model from a `ModelCache`, and says why
  there is none.
- **2.5** `CpuMesh::layer` is the layer of each mesh (PV-SCN-6), also after filtering, sorting and
  loading. Never find a mesh by its place in the list: loading models moves them. `CpuMesh::is_model` tells by
  that layer whether a mesh is a model or a part of a board; its name and its component do not matter.
- **2.6** `model_triangle_count` counts the triangles of the component models without the board.
  `triangles_text` writes such a number in short.
- **2.7** `Scene3dView::set_not_fitted` takes the parts that an assembly variant leaves out. Their models
  are then on the layer of unfitted parts and all others on the layer of fitted ones, whatever the board
  says. Nothing is loaded or uploaded again. Build the scene with `show_dnp` so that they are there.
- **2.8** `state` and `restore` carry the camera, the layers, the switches and the looks of the instances
  (PV-V3D-7) over a reload of its board. With the feature `serde` the state can be saved; what a file lacks has its default.
  A section is saved as a `SectionPlane` or in a `ReviewState`, and dimensions as their queries (PV-MEAS-7.14).
- **2.9** The instances that `append` adds can be moved, by the host and with handles
  ([ASSEMBLY.md](ASSEMBLY.md)).
- **2.10** A move keeps `revision`, the names of the meshes and their buffers. `append` into an empty scene
  gives a scene whose box is that of what was added. `assembled` appends several scenes and numbers their
  components on.
- **2.11** The materials of its solids and the interfaces between them are in [MATERIALS.md](MATERIALS.md).
- **2.12** `reuse_buffers` gives a scene that was built again the buffers of the meshes that are as they were, so
  that a view uploads only what is new. `with_components` gives the components of a board other models and keeps
  the meshes of the board itself: `build_components` makes the scene for that without them.
- **2.13** `Scene3dView::set_highlight` shows some meshes in colours of their own and fades the rest, over fields
  and materials alike. The scene keeps its buffers and its revision. `HighlightedSurface::triangles` belong to
  the geometry of the scene shown when they are given. They are not drawn while the mesh has another one or lacks a
  corner that they name, and are so again when that geometry comes back or the host gives them anew. `PairLook` uses it for a pair of
  bodies (PV-CONTACT-6.4).
- **2.14** `from_meshes` makes a scene of bodies that are no board, each with its material. Its bodies are models
  whatever they are named: `show_components`, `wireframe` and the layer of the models are for them, and they are
  cut as closed bodies. `from_model` does so for one loaded model, whose meshes have the materials that they name. One
  that names none is gray, as on a board.
- **2.15** `CpuMesh::id` names a mesh: the instance, the component and the number within it. The same
  scene built again, filtered or loaded in steps gives the same names. Loading more meshes of the
  current component continues after its last retained number, even when filtering left gaps.
  If a saved mesh took the last possible number, new meshes use free numbers starting at zero.
- **2.16** `Scene3dData::revision` changes with each build and stays through `filtered` and loading in
  steps. A host that knows two builds to be alike says so with `with_revision`.
- **2.17** `append` puts another scene beside this one, moved and turned, with its own instance number. 0 and a
  number that has an instance already are refused (`AssemblyError::InstanceTaken`). A component offset
  that would put a number out of range leaves the assembly unchanged (`AssemblyError::Range`).
- **2.18** Values on the surfaces of a scene are in [FIELDS.md](FIELDS.md).
- **2.19** `Scene3dData::instance_bounds` gives the box of an instance in the scene where it is now, and
  `instance_own_bounds` the one in its own frame, which no move changes. An instance without a mesh has none.
- **2.20** `missing_models` and `missing_reason` of an assembly have those of every scene that was added, each
  name once.
- **2.21** Every instance keeps the frame of its board. `to_board_of` and `from_board_of` convert between the
  scene and the millimetres of the board of an instance, where that is now, and `instance_board` gives its origin
  and thickness. An instance that is not there has none, also instance 0 of a scene that began empty.
  A snapshot saves them; one from before this has 0 for both.
- **2.24** A component whose material is metallic reflects light as the metal of the board does; all others look
  like plastic. While a component is highlighted it has the plain light of a highlight.
- **2.23** A loader that knows which pin of its component a mesh of a model is the lead or the contact of says so in `Mesh::pin`, and
  `CpuMesh::pin` has it in the scene and in its snapshots. `Hit::mesh` with `Scene3dData::mesh` gives the pin under the
  pointer. Places in the list of the model do not: a mesh without triangles is left out. Whether it is metal is in its material (2.20).

## PV-V3D-3 Camera and input

- **3.1** `OrbitCamera` turns about a target. Defaults: yaw −60°, pitch 45°, field of view 35°,
  perspective. `Projection::Parallel` has no foreshortening.
- **3.2** `navigation` chooses the mouse scheme, from the same table as the 2D view (PV-V2D-2). By default
  primary drag turns, Shift, middle or right drag pans and the wheel zooms, forward to come closer. Home fits, the arrow
  keys pan and plus and minus zoom; they act on the same view as the keys of the 2D view (PV-V2D-2.2). A drag keeps the
  pitch within ±89.9°. A host can move the camera with `OrbitCamera::{orbit, pan, zoom_by}`.
- **3.3** `ViewPreset` is `Top`, `Bottom`, `Front` or `Iso`. `focus_component` moves to a part
  and keeps its height in view; `focus_components` does so for several. When all of them are on the side
  that is not seen, the camera turns to it, as `turn_to` does: the angle to the board stays, but a camera less than
  10 degrees from its edge looks upright from 45 degrees afterwards. The first scene with something to show is
  framed by itself.
- **3.4** `Scene3dEvents` reports what was clicked, double-clicked or hovered as a `Hit`: the mesh, its component
  if it has one, the point in the scene and whether a cut face is there. A body without a component and the board
  are hits too. `clicked` is `Some(None)` only for a click on empty space. A drag ends
  without a click, also when another button was pressed on the way. A component within reach of the
  pointer comes before the board under it. A part
  behind a shown part of the board is not picked; a fully transparent mesh never is.
  Around a field a part is picked only when its surroundings let it be seen (PV-FIELD-4.3).
  Bare copper and the fill in a via hide parts even where the ray misses the visible laminate.
  A mesh's name never decides what it hides. Of parts at the same place the last one,
  which is the one seen, is picked; the order of parts does not depend on how they were loaded.
- **3.5** `project` gives the screen position of a scene point; `Scene3dData::from_board` and
  `to_board` convert between board and scene.

- **3.6** The handles and the align mode of assembly editing take the pointer before the camera
  (PV-ASM-3.4). It is off by default, and then no input goes there.
- **3.7** A pan ends where the target is about the size of the scene and half the view beside it. A camera
  that the host puts farther out stays there.
- **3.8** `Scene3dView::view_cube` shows a cube in a corner that turns with the view. A click
  on one of its sides looks straight at that side, on an edge at 45 degrees over it, and on a corner
  along the diagonal, as `OrbitCamera::look_from` does with a `CubePlace`. The front is −Y. The view keeps its
  target and its distance and gets nothing of the click. A double click goes where the first of the two asked.
  A click counts where it is made, also when the pointer has moved on within the same frame.
  A view that is too small for it (`ViewCube::least_view`, 200 points at first) has no cube. Off by default.
- **3.9** Beside the cube are the axes X (red), Y (green) and Z (blue), in the colours that the handles of an instance have too, each on the way to its name. They always
  leave from the same corner, front left and below. One behind the cube goes on until its name comes out. Where
  that would be too far from the cube the axis is left out: from the front and near it there is no Y. While the
  view is straight at a side, six arrows take their place. Four bring the side that lies above, below, left
  or right by a quarter turn, and two turn the picture by a quarter, as `OrbitCamera::turn_quarter` does.
  `OrbitCamera::roll` holds that turn. A drag then turns the scene the way of the pointer, and a click on the
  cube or a `ViewPreset` sets the view upright again.
- **3.10** The cube, the zones of markers and the contact patches stay in their place on the screen when they are seen
  nearly from their edge: no corner of theirs is drawn out to a long line.
- **3.11** A click on the cube or on an arrow turns the camera within `turn_seconds`, 0.45 by default, slowly at first
  and at the end. It goes the shortest way, with the horizon level between two upright views. Another click on an
  arrow counts from where the turn leads. A drag, or a program that turns the camera, ends it, but a picture that is
  turning about the line of sight still turns to the end; panning and zooming go on beside it. It waits while a plane or a part is in the
  hand. Nothing is found under the pointer meanwhile. With an `animation_time` of 0 in the style, or 0 seconds, the
  camera is there at once. `state` has the camera that the turn ends with.
- **3.12** `ViewCube` says in which corner the cube is, how far from the edges, how large, how small a view may be
  that shows it (200 points by default), what the sides are called and whether there are arrows and axes. Without
  arrows the axes stay in a view straight at a side. `view_cube_room` is its square, for a host that puts something beside it.
- **3.13** The cube and its arrows lie over all else in the view: under them nothing is hovered or clicked and
  no handle is taken. Beside its outline the view is free. The wheel and a drag that begins on the cube move the
  view as elsewhere. Each of several views in one window has its own cube. The Tab key does not stop at it.
- **3.14** `glide_to` turns and moves the camera to a view of the host in the same way. `settled_camera` is where a
  turn ends and `is_turning` tells of one. Who pans or zooms meanwhile keeps that, and only the direction goes on.
- **3.15** `OrbitCamera::{eye, direction, basis}` say where the camera is and which way it looks. `fit_aspect` and
  `fit_points` frame a box or some points in a view of any shape, without a view. `Scene3dView::ray` is the ray under a
  point of the screen, and `ray_box` tells where it enters and leaves a box, including along a face.
  In a parallel projection the ray begins
  behind the camera, so that nothing lies before its start.
- **3.16** `ecad_scene::Raycaster::pick` finds without a view what 3.4 says of a click, for any ray and the
  layers, switches and looks of a `SceneState`: a part that is seen before the board, what is behind something hidden, what a
  `Clip` leaves and its cut faces. The direction can have any finite nonzero magnitude. A zero direction or
  one with a nonfinite coordinate gives no hit. Moving the ray's origin farther back does not change which
  side of a cut a point lies on. The view uses the same rules. The `Hit` has the triangle too, by which
  `Features::face_at` gives the face for measuring and aligning. A cut face and the colours of materials have none.
- **3.17** The cube and its axes have the projection of the view. In perspective their far edges are shorter, by as
  much as the camera's field of view (from 36 degrees on, that of 36) gives a cube that fills the picture. In a
  parallel view parallel edges stay parallel. A click takes what is drawn under it in both. A side that the view
  is straight at has the same size in both.

## PV-V3D-4 Look

- **4.1** `show_board`, `show_copper` and `show_components` switch the parts of the picture.
- **4.2** `set_net_overlay` shows a net's copper over the board in `net_color`, orange by default, and
  fades the rest by `dim` (0.5), also when the net has no copper to show. Only `None` ends it.
- **4.3** `NetHighlighter` builds that copper in steps between frames and keeps the last 8 nets. Call
  `update` every frame while it answers `Building`. `Scene3dView::show_nets` does that for a view and asks for the
  frames that are missing.
- **4.4** Selected components are tinted in `Scene3dLook::selected`, purple by default, and keep their transparency. `shown_selection` tells which are
  seen so. A part without a model, on a hidden layer or with only fully transparent meshes is left out.
- **4.5** `wireframe` draws the models and other bodies as the edges of their triangles, without faces, in a colour that
  shows on the background, so that everything is seen through. A board is a box: the edges of its outline and its
  thickness, without its copper, mask, print, holes and cut-outs. A highlighted net keeps its faces, to
  stand out. Parts are still picked by their faces. Off by default.
- **4.6** Of a see-through mesh the far side is drawn before the near one, so that a clear lens has no
  bands of the order of its triangles. This holds for a mesh that a transform mirrors too.
- **4.7** `Scene3dView::layers` shows, hides and isolates layers of the scene. A hidden layer is neither
  drawn nor picked, and switching it uploads nothing. All are shown by default. A choice also holds for a
  layer whose meshes come later. `shown_meshes` lists the meshes that are left.
- **4.8** The copper of a highlighted net follows the switches of the layers it is on. The barrels
  of vias are on their own layer.
- **4.9** `layer_rows` lists the layers the scene has, with their colour and whether they are shown. The models of
  parts, fitted or not, have no colour there, because they have many.
  `scene_legend` (feature `legend`) draws them as the list of the 2D view (PV-V2D-4.4), for pointer,
  keyboard and screen reader; a click on a name shows or hides its layer, and the menu has
  no `Copper` or `Defaults`. `scene_legend_within` scrolls
  the rows past a height. `scene_legend_with_overlays` adds the rows of the host's markers, as in the 2D view.
- **4.10** A mesh that is hidden, by a layer, a switch or the look of its instance, or wholly outside the view costs no draw call.
- **4.11** The alpha of a mesh's colour makes a bare board see-through as it does a component model. The faces
  of a cut stay solid.
- **4.12** What is see-through is blended from far to near, whatever the order of the scene is. The layers
  of a board are ordered by their height, from the side the eye is on. What is before, between and behind see-through
  boards is ordered by their planes. Other meshes are ordered by a plane between them, or by the distance of their
  middle where there is none or where more than 200 lie together. Meshes that pass through each other have no right
  order. The face of a cut covers what is left of its part when the eye is on the open side of the plane, and is
  covered by it from the other side.
- **4.13** Opaque copies of one mesh that differ only in place, colour and finish are drawn by one draw call, and
  so are those with a light or a tint over all of them. Each side of one on a face is another call.
- **4.14** Seen from outside, half of the way to the scene is not drawn, so that the depths tell print
  from mask on a board of a metre too. Fields with planes or surfaces of their own, arrows and lines may lie there; with them only the
  first hundredth of the way to the target is left out.
- **4.15** `scene_controls` (feature `legend`) draws the buttons that all 3D views share: `Fit to view`,
  `Orthographic` and `Wireframe`. A switch acts on the view, and the call says when one changed.
- **4.16** `Scene3dView::look` has the colours and sizes of what tools draw over the scene: the axes of the cube and of the
  handles, the accent of what is selected and of a plane, source, target, hovered, picked and dimension, text and its
  ground, and how large handles are. The default is for a dark background and `Scene3dLook::light` for a light one:
  each colour has a contrast of 3 or more to that, and text one of 7 to its ground. The cube itself has the colours of the
  style of egui. Markers, pins, profiles and the look of a contact pair have their own.
- **4.17** Words that the view writes are English, and a host puts its own in their place: `Scene3dLook::translate` for
  each `SceneWord`, `ViewCube::names` for the sides of the cube. The panels, legends, lists and controls beside the view
  ask `ecad_egui::translate` for each `ViewWord`, which has the words of a `SceneWord` too where a panel repeats one. A number is a
  part of its word, for the sake of plurals. Reasons that a host gave with its data are shown as they are. What a tool waits for (`MeasurePrompt`, `AlignStep`) and why
  it refused something is an enum with a `Display` in English.
- **4.18** What a click would select lights up while the pointer rests on it, in `Scene3dLook::hovered` over the
  colours that are there: all bodies of a component, or a body that is none, such as a housing, also when it is in the
  scene of a board. While an assembly
  is edited it is the instance, and while materials are shown the region. A board does not light up outside of
  assembly editing, and neither does the only part of a scene. Nothing does while the colours are those of field
  values. `highlight_hovered` turns it off. The measuring and alignment tools show the faces and edges that they
  pick instead, and `placement` what it would pick (PV-V3D-10.3). This light and the tints of `set_highlight` are as
  strong all over and from every distance: each is mixed into the surface that is seen, and that of a layer does not
  come through the layer above it.
- **4.19** What the board hides is not drawn: layers between its two faces, and those on its far side when no more than
  half a pixel of them could be seen past its edge or through a hole. That holds while the laminate is opaque,
  uncut and in sight as a whole, lies between two heights and has the eye outside. Layers that extend past the bounds
  of the laminate are kept. Components and the plating of holes and edges are always drawn.

## PV-V3D-5 Models in the background

- **5.1** `ModelStream` of `ecad-scene` loads the models of a board beside the thread of the host, with or without
  a view. `poll` gives the scene with what is ready, and `progress` tells how many components are complete until
  nothing more will come. `Scene3dView::load_from` in each frame brings it into a view. Without threads a `poll` stops after a measure of work, by the triangles it placed, so many copies of small models come
  in one frame and large ones over several. `wake` asks for a `poll`. It decodes on threads, or with 0 threads and on the web one new model
  per frame. The board is not copied.
- **5.2** At the end the scene is the one that `Scene3dData::build` gives. An unfitted part stays on
  its layer whenever its model arrives.
- **5.3** Dropping the stream stops it. No further model is decoded, and the flag that running decoders
  were given is set, so that they can give up.
- **5.4** `missing_models` names the models that could not be loaded, and `missing_reason` says why.
- **5.5** `ModelCache` keeps decoded models by the content of their file, so that a board that is loaded
  again decodes only what changed. It also remembers files that cannot be read, but not a decoder that was
  stopped. Past its limit it lets go of the models that were not asked for the longest time.
- **5.6** `Scene3dData::with_model` shows another model in one component
  ([MODEL-EDIT.md](MODEL-EDIT.md), PV-REPAIR-6).

## PV-V3D-6 Places on the board

- **6.1** `board_point_at` gives the board point under a point of the view, on the face of the side that is
  seen, also where a part or nothing is drawn. `Scene3dEvents::pointer` is that point under the pointer.
- **6.2** `show_with` draws markers (`Overlay3d`) over the scene, at a point or around a zone. A marker of
  one side is drawn and found only while that side is seen. `Scene3dEvents::overlay` is the one on
  top under the pointer, or under a finger that has tapped. Its number and the rim of its head are white, or black on
  a light colour, unless `ink` says otherwise.
- **6.3** `Scene3dEvents::context` reports a secondary click with its board point, `Hit` and marker, for
  a context menu. A secondary drag that pans is not one.
- **6.4** `focus_board` frames an area of the board, for what has no model, straight from a side or in
  the direction the camera has. `focus_items` does so for parts and nets together, also for a net
  without pads and a part without a model (`Board::bbox_of`). In a view that is narrower than high the camera stays as
  much farther away, here and in `focus_components`, so that nothing is cut off at the sides.
- **6.5** `Overlay3d::instance` puts a marker on the board of an instance, in the millimetres of that board: it lies
  on the face that is seen and goes along when the instance is moved. `board_point_of` gives the point of the board of
  an instance. `board_point_at`, `pointer` and the point of `context` are those of the scene's own board, instance 0, and
  `None` in a scene without one. `Hit::mesh` tells which board is under the pointer.

## PV-V3D-7 What is shown of each instance

- **7.1** `Scene3dView::set_instance_look` and `set_instance_looks` take an `InstanceLook` for each instance by
  its number: `visible`, `opacity`, `pickable`, `board_visible` and `hidden_components`. An instance without one is
  shown whole. `InstanceLook::shows` answers without a view whether a component, or what belongs to none, is seen.
  `set_instance_visible` changes that alone and keeps how far the instance is faded.
  A look uploads nothing and makes no other scene: the revision, the selection and a drag stay.
  `Scene3dView::fit` frames what no look hides, and what is not `pickable` only when nothing else is there. Give `set_data` a scene only when the geometry is another one.
- **7.2** An instance that is hidden keeps its selection and has neither handles nor a box until it is shown again.
- **7.3** `opacity` from 0 to 1 multiplies that of the meshes, of the faces of their cuts and of the surroundings of
  a field. At 0 nothing is drawn or picked. Values on a surface and the meshes that a highlight names keep
  theirs. The copper of a highlighted net goes with its board, instance 0. An instance that is not `pickable` is drawn and lets the pointer through to what is behind it. An
  instance is isolated by giving all others a low opacity and `pickable: false`.
- **7.4** A part that a look hides is not cut, and a dimension to it is not drawn. The dimension keeps its value.
- **7.5** Looks are kept by `state` and stay through `set_data`, also for an instance that comes later.
- **7.6** A look changes only what is drawn and what the pointer finds. The scene, its revisions, features, places,
  clearances, measured values, alignments and material colors are those of the opaque one, and taking the look away gives
  the same picture again. A board has several layers over each other, and each has the `opacity`: at 0.4 about an eighth of what is
  behind is seen through a two-layer board without inner copper, and its laminate is seen through its mask. To see more of what is behind use a lower number.

## PV-V3D-8 Scenes without their files

- **8.1** `Scene3dData::snapshot` gives a scene as plain data, a `SceneSnapshot`, and `SceneSnapshot::restore` the
  scene again. It needs no board, model, window or graphics card, and holds no handle of one. The host chooses the
  file; the feature `serde` of `ecad-scene` writes and reads the snapshot in any format that keeps every bit of a number.
  Vertices are saved once for all meshes that share them, and are shared again after.
- **8.2** `restore` checks before it makes anything: the number of the form (`SceneSnapshot::SCHEMA`), every index,
  that all numbers are finite, that vertices and triangles are whole, that meshes and instances have names of their own,
  and that the matrix of an instance is that of its pose. The first fault is the `SnapshotError`. `snapshot` makes the same
  checks, so what was saved can be restored.
- **8.3** A restored scene has the same mesh ids, components, colors, places, boxes, mounted sides, pivots and
  revisions. Picks, features, their saved names, measured values and clearances are the same to the last bit.
  Boxes of meshes, places in the scene and what speeds up picking are not saved but made again. The
  scene has another `generation`, so a view uploads it.
- **8.4** A scene from which `filtered` left meshes out comes back without them and with the bounds and the
  coatings of the whole. An instance that is being dragged is saved where it was before.
  What a view hides is not in the scene but in its `state` (2.8), which is saved beside it.
- **8.5** Missing models are saved with their reason as text (`ModelError::code`).
- **8.6** The snapshot does not have the model files, nor which file a mesh is from. A host that needs it keeps the
  `Revision` of the bytes for each model of each component of a board. `MeshId::component` then leads from a mesh to its
  files, and when there are several, `PreparedModel::has` tells which one has the mesh. `MemoryModels` gives a board
  the models from such bytes without a file system. Its `try_load_with` hands the bytes that were chosen to the host.
- **8.7** A saved `FeatureId` or a field belongs to a scene by its revision. Each process counts revisions from a random number below
  2^52, and on from those of the scenes it restored, so no other scene has the same. In a web page the count always
  starts at the same number: restore scenes there before building others, or set numbers with
  `Scene3dData::with_revision`.
- **8.8** Fields, given features (`Features::supply`), materials of solids and nets are the host's, who gives them
  again to the restored scene. The solids of a board are saved with their analysis
  ([ANALYSIS-GEOMETRY.md](ANALYSIS-GEOMETRY.md), PV-SOLID-8).

## PV-V3D-9 Scenes for other programs

- **9.1** `Scene3dData::to_glb` (feature `glb` of `ecad-scene`) writes a scene as glTF 2.0 binary, whatever it was put
  together from: boards, models, moved parts and a restored snapshot. Each mesh is a node with its name at the place that its
  instance has. Units and axes are those of PV-SCN-5.2. Vertices that several meshes share are in the file once.
- **9.2** What the given `SceneState` hides is not in the file, and what it makes see-through is so there. Its camera and wireframe
  do not count. Fields, cuts and the materials of the host are not in it.
- **9.3** `Scene3dData::picture` (feature `picture`) draws the same without a graphics card, as PV-SCN-6 does a board. The models
  fill a view and the layers of the boards are drawn around them where the view asks for it. With no model shown the boards
  fill it.

## PV-V3D-10 Markers for physical setup

- **10.1** The host gives `Scene3dView::setup` a list of `SetupMarker`s. The ID is opaque and
  unique in the list. Labels may repeat. A `SetupAnchor::World` holds coordinates in the scene.
  `Local`, `Surface` and `Solid` hold coordinates in their instance. Both frames use millimetres.
  Surface names are assembly `FeatureId`s. Solids and board layers have the `RegionId`s of
  `Scene3dData::regions`. See PV-V3D-8.7 for revisions. A move keeps the reference and moves the
  marker with it. A missing or revised instance, an unknown face or region and invalid coordinates
  are reported by ID in `Scene3dEvents::unresolved` even if the marker is disabled. Save the
  geometry revision and `Features::VERSION` with inferred faces.
- **10.2** A marker is a dot, for a point on a surface or in space. A solid, a layer and a face have no dot: the host
  highlights them and keeps their markers disabled. A marker takes eight screen points around its centre for clicks. It has a ring and
  a label, on the see-through ground of all labels, while selected or hovered. It is drawn and picked only inside the view, when enabled,
  on shown geometry and, by default, in front of obstructions by the rules of field pins.
  With `show_selected_setup_through_parts` enabled, a selected marker can be drawn and picked
  through an obstruction. Camera bounds, target visibility and clips still apply. A global clip applies
  to every point. A selective cut applies to the meshes of the target only. The last marker drawn
  under the pointer wins and `setup_clicked` gives its ID. `focus_setup` can centre a marker
  behind another part. The host can pass the result of `setup_highlight` to `set_highlight`
  to show what a marker is on in a colour of its own: the whole solid or layer of a `Solid`, and only the
  face of a `Surface`. A flat face of a board takes the copper, mask and print on it along, so that they
  do not hide it. The rest of the mesh keeps its look, and what is in front hides the face as it hides
  the mesh. `MeshHighlight::through` shows what is highlighted through what is before it, as
  a source under a heat sink or the faces between two parts, and clicks still find what is before. All that is
  highlighted in one colour and strength is seen there as one surface, the nearest of it however many faces it has, so that it is equally strong all
  over. Parts in other colours are seen through each other. The `strength` of `setup_highlight` tells a part that is selected, all in the colour,
  from one that is only set, which has a tint. `MeshHighlight::join` puts those of several markers in one highlight.
- **10.3** With `placement` set to `Point`, `Surface`, `Solid`, `Component` or `Instance`, the pointer previews a pick on
  the physical scene, ignoring field samples. A primary click gives a `candidate` in that frame
  only. No setup item, selection or pose changes. A miss and a temporary cut face give no candidate.
  The solid, face,
  component or instance that a click would pick lights up as in PV-V3D-4.18, over what `set_highlight` shows and also over
  field values. Nothing else is drawn at the pointer for them. For a point the dot of its
  marker is drawn where it would be. A free point needs explicit world coordinates from the host. Escape clears placement and sets
  `cancelled`. The host may clear placement itself, or keep it for another pick. Camera controls,
  the view cube, Measure and Align retain their interactions. Existing board overlays are independent.

## Desktop checks

On Windows 11 24H2 (26100.9911), Intel UHD Graphics 770, driver 32.0.101.7088, OpenGL 3.3,
an eframe `glow` host with a 24-bit depth buffer built and painted 30 successive views of
one board with STEP and VRML models, alternating perspective and parallel projection.
All models loaded and `unavailable()` stayed false. Windows reported 45.3–49.3 MiB of
shared GPU memory for the process across the 30 samples. This run did not exercise
context loss or a driver without shader support. It was made before the layer switches, markers,
`ModelStream` and `free_dropped_on_paint` were added; those were
drawn with Mesa's software renderer on Linux only.

## Known gaps

- No shadows.
- The view draws nothing with egui's `wgpu` renderer, and says so (1.2).
