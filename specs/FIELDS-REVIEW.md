# Frames, comparison and saved views

Playing the frames of a field, two fields beside each other or less each other, and coming back to a
view.

Crates: `ecad-field` counts time, bounds what is loaded and checks what can be compared, without a
renderer. `ecad-scene` makes the difference of two layers (`ecad_scene::field::Difference`). `ecad-egui`
has the controls and works on the views (`ecad_egui::review`). Tests: the test
modules of `playback.rs`, `frame.rs` and `compare.rs`, `crates/ecad-egui/tests/review.rs`, the test
modules under `scene3d/`, and `field-viewer --verify` for the pixels.

## PV-FIELD-40 Playing

- **40.1** A frame is named by its `FrameId`: its place in the list and what it has of a time, a
  frequency and a phase. `FrameId::exact` gives them with every digit.
- **40.2** `Playback` shows the frame of the time gone by. When painting is slow it skips frames and
  keeps the speed.
- **40.3** At the last frame it stops, starts over or turns back, as the loop mode says.
- **40.4** `Playback::step` pauses one frame on or back. Past an end it goes on at the other one, except
  in the mode that plays once.
- **40.5** The slider of `frame_controls` stops at frames only. Beside it stands the name of the frame,
  and pointing at that gives the exact one. The row has one size for all frames and, while the playback
  is smooth, for all instants between them.
- **40.6** `FrameSequence::select` shows only a frame that is in the list with exactly the same parts.
- **40.7** A repaint is asked for only while playing, at the time the next frame is due, or at once
  while the playback is smooth (40.12). While paused or
  waiting for a frame none is.
- **40.8** Another frame uploads the values of the field and no geometry, and a frame that was shown
  before uploads nothing (PV-FIELD-4). `Scene3dView::uploads` counts both.
  Frames of a `Cycle` upload once for all.
- **40.9** Arrows and lines of another frame are left out, as their `SnapshotKey` differs
  (PV-FIELD-33).
- **40.10** One scale for all frames comes from the union of their `Stats`.
- **40.11** `FrameSequence::paint_loading` writes in a corner of a view that a frame is loading, once it
  takes 0.4 s, for which it asks for one repaint. Each wait has a time of its own, also after a frame that
  is not available. It has no background and moves nothing.
- **40.12** With `Playback::smooth` every picture is of its own instant. `Playback::moment` names it: the
  phase and the time go evenly from one frame to the next, a phase the shorter way round, so that a
  turn closes without a jump. Half a turn goes up, or back while the loop mode turns back. The phase
  runs on from the number of its frame. It is for a host that can make any instant, as from a `Cycle`, which
  uploads nothing. Pausing stays at the instant; a step, a choice and the slider land on frames.
- **40.13** `Playback::speed` slows time down or speeds it up, from the frame and the instant shown on.
  `frame_controls` offers a tenth to four times.
- **40.14** Several rows of controls in one panel have lists of their own.
- **40.15** The controls and `paint_loading` write the words of the host (`PlayWord`, PV-V3D-4.17).

## PV-FIELD-41 Loading frames

- **41.1** `FrameSequence::update` names the frames to load: the current one, then those that playing
  reaches next, `Prefetch::ahead` at most. The host loads them where it likes.
- **41.2** The values of a frame are never shown under the name of another. A chosen frame that is not
  there is `Loading`.
- **41.3** While playing, a frame stays with its name until the next is loaded.
- **41.4** A request for a frame that is no longer wanted is void: `is_open` says so to who loads it, and
  its answer is dropped however late it comes.
- **41.5** No more frames and bytes are kept than `Prefetch` says. The least recently used go first, the
  current one never. As a default 64 frames are kept, so a shorter sequence is loaded once.
- **41.6** A frame that failed or is larger than all that may be kept is `Unavailable`. Playing passes
  over it, and it is asked for again only after `retry`.
- **41.7** `invalidate` drops every frame and voids every request.
- **41.8** `FrameSequence::accept_cycle` takes one loaded frame of a field that swings for all of them: no
  other is asked for, the playback is smooth, and `state` has the value of `moment`, made once for each
  moment. `FrameSequence::of_cycle` is such a sequence without any loading. Frames of several frequencies
  are loaded one by one.
- **41.9** `FrameSequence::advance` is `update` on a clock of the host, without egui: it gives what to load and when the next frame is
  due.

## PV-FIELD-42 Side by side

- **42.1** `CameraLink::follow` gives two 3D views one camera and one projection. The view that changed
  leads, by hand, by a preset or by fitting. When both changed the first leads.
- **42.2** A view that follows does not lead back. With nothing changed nothing is set.
- **42.3** `same_place` reads in one view the place a probe of the other has: the same point of the same
  triangle, whatever hides it. Views of different geometry have no same place.

## PV-FIELD-43 Difference

- **43.1** `Difference::new` needs the host to state that both fields are the same quantity and lie in
  the same places, and which parts of the frames must be equal (`Stated`). Units, frames, numbers of
  samples and places are checked, on every surface that has both, also where the same samples lie on
  several instances of a board. Nothing is converted. A grid that both fields share over many meshes
  is subtracted once, and its places count once in `coverage`. On a second board it is another grid.
- **43.2** The value is the first field less the second, with its sign. It lies where the first field
  lies on that surface, and is read between samples only where both are.
- **43.3** Where either field has no value the difference has none. `coverage` counts those places.
- **43.4** The scale is symmetric about 0: to the largest difference, or to the limit of `with_limit`.
- **43.5** A surface that only one field is on has no difference and is listed by `apart`.
- **43.6** `Difference::read` gives both values and the difference at the place of a probe. The
  difference is the one drawn there.
- **43.7** Fields that fail a check have no difference. The text of `DifferenceError` says why.
- **43.8** Fields with a cyclic scale are refused, as phases differ by a part of a turn.
- **43.9** The same moment of two `Cycle`s of numbers has a difference that is a moment of a cycle.
  `Difference::turned` gives it at another phase without subtracting again. The difference of two
  lengths is made anew for each phase. When the frames of the fields differ, the second keeps its own but
  for the phase, and the name says both.
- **43.10** A difference on surfaces of the fields is shown where and while the fields are: on triangles of the host not
  while an instance is elsewhere than when they were made (PV-ASM-1.6). Two fields made for different places have none:
  where the instance of a mesh was moved between them, grids and surfaces on it are refused (`Revision`), also when they lie at
  the same place of the scene. Values on vertices, triangles and cells of the mesh itself are compared wherever it was, and
  another instance that was moved does not matter, except for triangles of the host.

## PV-FIELD-44 Saved views

- **44.1** `ReviewState::of` takes from a 3D view its camera and projection, the switches for
  components, board, copper and wireframe, how the surroundings are shown, the layers shown and hidden, the looks of the instances (PV-V3D-7), the cut, the fields on surfaces, planes and vectors with their scales and visibility, and the
  pins. The host adds the frame and where lines start. A view that was not shown yet has no camera to
  save. A state without one leaves the camera of a view as it is, and a new view is fitted.
- **44.2** It names fields, meshes and frames and holds no samples.
- **44.3** Its text gives the same state back. Numbers keep every digit; the directions of a plane are
  made one long again.
- **44.4** Words and entries of the text that are not understood are given back, and the rest is used. No
  text is an error. A scale with colours of the host (`Palette::Custom`) is written as `custom` and is not
  understood, so the field keeps the scale it has.
- **44.5** `apply` changes what the view has and returns what it does not have. It adds no field.
- **44.6** The value of a pin is read again from the field shown now. A pin whose place has moved more
  than 0.001 mm in its mesh is not restored.
- **44.7** Pins on bodies and a cut of chosen bodies are for one revision of the scene and are not
  restored in another.
- **44.8** Applied twice it changes nothing more, and makes no layer again.
- **44.9** A view that is closed hands its GPU objects over to be freed, however often one is opened.
- **44.10** A host that keeps a state in a form of its own makes it again from its parts.
- **44.11** With the feature `serde` a state is written and read as JSON or another form. What is not there has its default, and a
  plane or a scale that cannot be is an error. `Palette::Custom` is not read (PV-FIELD-2.6).

## Known gaps

- A saved view leaves out the 2D view and the section view.
- Pins on cut faces are not restored.
- The revision a scene gets by itself starts again with the program. A host that saves views gives its
  own.
- A layer with several sets of samples on one mesh has no difference.
- The difference of values on planes is made of their grids by the host (`Compatible::grids`).
- `Scene3dView::uploads` leaves out arrows and lines.
