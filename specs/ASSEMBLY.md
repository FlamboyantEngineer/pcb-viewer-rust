# Assembly editing

Selecting, moving and aligning the instances of a 3D scene. An instance is a scene that was added to
another one with `Scene3dData::append`: a copy of a board, an enclosure, a standoff.

The view owns drawing, picking, handles, snapping, previews and the alignment. The host owns the assembly
document, the property panel, settings, saving and undo.

Sources: `assembly.rs`, `assembly/` and `scene3d/instance.rs` in `crates/ecad-scene/src/`, which need no
window, and `edit.rs`, `align.rs`, `hover.rs` and `gizmo.rs` in `crates/ecad-egui/src/scene3d/`. Tests:
`crates/ecad-scene/tests/scene.rs`, `crates/ecad-egui/tests/assembly.rs`, the test modules in those files, and `assembly-viewer --tour` for the picture and the uploads.

## PV-ASM-1 Instances and poses

- **1.1** `Scene3dData::instances` lists the instances. `instance_pose` and `set_instance_pose` read and
  set where one is. `Scene3dView::set_instance_pose` does so for the scene that is shown. A number that is
  not finite, or a position too large for single precision, is refused (`Range`).
- **1.2** A `Pose` is the position of the origin of the instance's frame in millimetres of the scene, and
  three angles in degrees. The frame is that of the added scene: for a board the middle of the board at half
  its thickness, X to the right, Y up and Z out of the top (PV-SCN-1). All frames are right-handed. The
  angles turn counter-clockwise seen from the tip of the axis, about the fixed axes, X first, then Y,
  then Z. The matrix is `T(position) · Rz · Ry · Rx`, for column vectors and stored by columns. Its sines and cosines are
  exact at quarter turns, and those of opposite angles have the same digits.
- **1.3** `Pose::from_transform` gives the angles of a matrix within half a turn of 0, and
  `from_transform_near` those nearest to others, also beyond half a turn: a turn by 5 degrees takes a typed
  270 to 275. With Ry at a quarter turn Rz stays as it was.
  Matrices that scale, shear or mirror have no pose.
- **1.4** A move uploads nothing and reads no mesh again. The transforms, boxes, picking and highlights of
  the instance follow, the revision of the scene stays (PV-V3D-2.10), and values on its surfaces go along.
  A grid that was put on a mesh (`on_grid`) and a divided surface (`SurfaceMesh::divided`) move with it, and so does all that
  a `Sampler` put on it: picture, probe and profile have the value that the place of the board had before.
- **1.5** The meshes that a scene had before anything was added are instance 0. It is at the origin and
  cannot be moved (`Fixed`). Start from an empty scene to move every board. An instance that was added
  with a scale cannot be moved either (`NotRigid`). Both can be selected, and instance 0 can be aligned with.
- **1.6** Arrows, lines, marks, probes, planes with values and triangles of a host or of cells on a mesh
  (`SurfaceMesh::new`, `CellSurface`) that were made in coordinates of the scene are
  not shown while the instances are arranged differently than when they were made. They come back when the
  arrangement does, so also after an undo, whatever matrix the instance was added with. A pin on a surface goes along with it.

## PV-ASM-2 Units and steps

- **2.1** Poses, pivots, offsets and events are in millimetres in double precision. `LengthUnit` (mm, in,
  mil) converts for reading and typing. `number` and `text` round for reading only.
- **2.2** Choosing a unit moves nothing.
- **2.3** A drag moves in steps of 1 mm, 0.1 in or 100 mil, by the unit, and turns in steps of 5 degrees.
  `Snap` sets other steps or none. Steps count from where the drag began, so an instance off any grid
  does not jump, and nothing adds up over a drag.
- **2.4** A pose that a host sets is kept exactly, without steps. Setting the pose that an instance has
  already does nothing, so a panel can write back what it was told. Alignments do not snap either.
- **2.5** At X = 12.7 mm the units show 12.7 mm, 0.5 in and 500 mil. One step on from there is 13.7 mm,
  0.6 in or 600 mil.
- **2.6** `Scene3dView::unit` is the one unit of the view: of drags and their steps, dimensions and the scale bar. The controls
  of a section take it too.
- **2.7** `assembly::expression::length` and `angle` read what a person types: sums, products, brackets and units, such as
  `2in + 3mm` or `90 / 4`. A length without a unit is in the one the caller gives, an angle in degrees. An error
  has its kind and its place in the text, and a sentence for the person.

## PV-ASM-3 Selecting and dragging

- **3.1** `Scene3dView::set_assembly_editing(true)` turns it on. A click on a component, a face or a rim
  selects the instance it belongs to, and a click on empty space none. A click within 5 points of a rim or
  a thin part still takes it. The selected instance is tinted and has a box around it.
  In the colours of its materials it has the box only.
- **3.2** The host selects with `select_instance`. This gives no event.
- **3.3** At the pivot of the selected instance are three arrows named X, Y and Z and three arcs, along and
  about the axes of the scene. They keep their size on the screen, in perspective and in parallel
  projection. The one under the pointer and the one that is dragged are bright. An arrow stays on its axis
  from every side: one that points at the eye is seen as its tip over the pivot, and is dragged up and
  down. Each arc lies in the quarter nearest to the eye, and one seen from its edge is followed along the line
  that it is seen as. What is held stays under the pointer. `set_pivot` moves the pivot, which is the origin
  of the instance at first. It changes no pose. The pivot belongs to the instance in its scene
  (`Scene3dData::set_instance_pivot`): moves, `filtered` and other models keep it, and a part of another scene
  with the same number has its own.
- **3.4** A handle comes before what is behind it, and what lies over the view before a handle: the view cube
  and the widgets of the host. A handle takes the primary button only. During its drag the camera, hovering and the selection
  stay as they are, and the component behind is not reported.
- **3.5** `Scene3dEvents::assembly` tells `Began`, any number of `Previewed`, and one `Committed` with the
  poses before and after, which is one step for an undo history. A drag that moved nothing ends as
  `Cancelled`.
- **3.6** Escape and `cancel_gesture` put the instance back exactly, and the bounds of the scene with it, also
  in a scene without some of its meshes (`filtered`). So does a window that loses the focus, and a view that
  was not shown for a frame, which tells it when it is shown again. What the pointer does until the
  button is let go then means nothing, also when editing is turned off. A pointer that leaves the window with
  the button down and comes back goes on. A drag ends where the button is let go and a click counts where it is
  made, also when the pointer has moved on within the same frame, as it does in a slow one.
  When the camera changes during a drag, as by the wheel or by the host with `restore_camera` or another
  projection, what is held stays where it is and goes on from there with the pointer. After a change by the host
  the handle may lie beside the pointer.
- **3.7** The view writes how far a drag has gone beside its handle, in the unit chosen. `drag_state` tells
  it to the host. Other instances, copies of the same board too, stay where they are.
- **3.8** `AssemblySettings::locked` holds instances in place. They can be selected and aligned with, have
  no handles, and refuse a pose of the user (`set_instance_pose`). The lock keeps hands off, not the document:
  `restore_instance_pose` moves a locked instance too, for undo, a loaded file or a program. One that is locked
  during its gesture goes back to where it began.
  An instance has no handles either while a plane shows its own ones to move and turn it, which ends its drag, or while
  it is hidden (PV-V3D-7.2). `Scene3dView::why_no_handles` tells a host which of these it is, or that align or
  Measure mode is on.
- **3.9** A drag goes on through `set_data` when the new scene has its instance with the same revision, where the
  drag began or where the drag showed it. Otherwise it ends as `Cancelled`, and the instances are shown where the
  new scene has them. A scene that was made from the one shown at any time during a gesture still knows that the
  pose of the moving instance is a preview. It does not decide where that instance is: after the gesture has ended
  it goes back to where the gesture began. `Scene3dData::settled_pose` gives the pose without the preview, for a
  host that saves the scene in between. A selected instance that the scene lacks is no longer selected, which
  `AssemblyEvent::SelectionGone` tells. `Selected(None)` comes only from a click.
- **3.10** With editing off, which is the default, the view takes no input and draws nothing for it.
  While it is on, components are still hovered and clicked as before, except in align mode.
- **3.11** A box is drawn around the selected instance. An edge of it that goes past the eye is drawn as far as it is in front.

## PV-ASM-4 Faces and edges found in triangles

- **4.1** `Features` finds planes, cylinders, straight edges and circles or arcs in the meshes of an
  instance, once for all copies of a model, whether they are instances or parts on one board. A copy that is
  placed with a scale or mirrored is looked at by itself. They are `Certainty::Inferred`. Lines between triangles of one plane
  are no edges.
- **4.2** Component models, the laminate, plated holes and bodies that are no board have features. Copper,
  mask, print and paste have none of their own: the face under them is the face of the board. The faces and
  edges of a board lie at the height of the copper and mask on it, which is where the board touches others,
  also in a scene from which those were left out (`filtered`).
- **4.3** A plane faces out of its body. The rim of a flat face faces the way that face does.
- **4.4** Chords that turn by more than 30 and up to 46 degrees, as those of a prism with eight sides, fit a
  circle and a polygon. Such a shape is `Ambiguous`, unless the mesh is shaded as round. Fewer sides are
  flat faces. Curved surfaces of other kinds, such as a countersink, a drafted post or a ball, are one
  `Freeform` face each. Neither can be aligned.
- **4.5** A `FeatureId` names the mesh, its instance and the revision of the instance's geometry. It stays
  through moves, layer changes and `filtered`. When the scene of the instance is built anew it is
  refused as `Stale`, unless the host gave the new scene the old revision (`with_revision`). A model
  that is replaced in one component (PV-REPAIR-6.1) makes the names of its instance stale.
- **4.6** `Features` can find the faces and edges of an instance on the thread that loads it.
  `adopt_features` gives them to the view, which then does not look for them itself.
- **4.7** A `MeshId` and a `FeatureId` are written and read as text, for files and messages: `3/b/0` is instance
  3, no component (`b`) and mesh 0, and `3/17/0/face12@1f` is face 12 of a mesh of component 17 at revision 1f in
  base 16. `edge` and `given` stand for an edge and for a feature of the host. Other text is refused. With the
  feature `serde` they are saved so.
- **4.8** A saved name is valid while the instance has the same triangles and `Features::VERSION` is the same.
  That number rises when faces or edges are found or counted in another way. A host saves it, and with it a hash
  of the source of the geometry or the like, and drops the name when either differs; no name tells by itself. A host that
  makes the revision from such a hash (`with_revision`) uses the names as they are. Otherwise
  `FeatureId::rebound` and `Query::rebound` put in the instance and the revision of now. Names of features that the
  host supplied hold as long as its own numbers do.
- **4.9** With the feature `serde` a feature, its shape and the features that a host supplies are saved, and so are the
  settings, the state and the events of assembly editing and the reason why it refused something. A shape is
  read as `supply_features` takes it: directions get length 1, and a radius of 0 or less is refused.
  `Shape::name` is the name of its kind in JSON.

## PV-ASM-5 Features that the host supplies

- **5.1** `supply_features` takes what a host knows, from a STEP file for instance. The features are
  `Certainty::Exact` and are found by the pointer before those in the triangles.
- **5.2** Each has:

  | Field | Meaning |
  | --- | --- |
  | `number` | The host's own, unique within the instance |
  | `kind` | Face or edge |
  | `shape` | Plane with the normal out of the body, cylinder, line or circle, in millimetres in the frame of the instance |
  | `triangles` | For a face: mesh and number of each triangle it is seen as. Without them it can only be named, not clicked |
  | `outline` | Lines to draw, and for an edge to find it by, in the frame of the instance |

- **5.3** A number that is there twice, or a shape without a size or direction, refuses the whole list and
  keeps the one before. The features hold for the geometry the instance has at that time (4.5).
- **5.4** Another list can be given at any time. An alignment under way is worked out again with the new
  shapes, and dimensions (PV-MEAS-2.3) are measured again. A source or target that is not in the list is
  dropped. Without a result the instance is shown where it was.

## PV-ASM-6 Alignment

`assembly::align` works out the pose from two shapes and needs no scene and no window. What the two have in
common afterwards is the `Relation` of the `Alignment`; `Auto` stands for the first one of the table.

| Shapes, whichever moves | Relations |
| --- | --- |
| Two planes | `Mate` (6.1) |
| Two straight edges | `Collinear` (6.2), `Centers` (6.8) |
| Two circles | `Concentric` (6.7), `Coaxial` (6.3), `Centers` |
| A cylinder and a cylinder or a circle | `Coaxial` |
| A straight edge and a plane | `Touch` (6.6) |
| A circle and a plane | `Touch`, `Mate` (6.8) |
| A cylinder and a plane | `Tangent` (6.8), not by `Auto` |
| A straight edge and a circle | `Centers`, not by `Auto` |

- **6.1** Two planes touch face to face. The offset is the gap along the normal of the target and can be
  negative. Reversed, both face the same way.
- **6.2** Two straight edges come to lie on one line.
- **6.3** Two cylinders, or a cylinder and a circle, get one axis, whatever their radii. Two circles as in 6.7. For edges and
  axes the offset moves the part on along the target. They run in the nearer direction, or in the other one when
  reversed.
- **6.4** Other pairs, and `Auto` where the table says so, are `Incompatible`. Shapes that are not known well
  enough say `Unsupported` or `Ambiguous`. `Range` refuses a move farther than single precision can show.
- **6.5** Two shapes of one kind: the part turns by the smallest angle about its pivot and moves the
  shortest way. What the pair
  leaves free stays: the place along a face, along an edge or along an axis, and as far as the turn
  allows the angle about it. A half turn goes about the axis of the scene that is most nearly square to the
  direction, X before Y before Z. What is aligned already keeps its pose to the last digit, so it is no step
  of an undo history.
- **6.6** A straight edge or a circle and a plane, either one of them on the moving part: the part moves
  along the normal of the plane until the two touch, and never turns. So the rim of a cylinder that stands
  on the plane goes where its end face would. An edge that is not parallel to the plane touches it with its
  nearest point, and an arc counts as its whole circle. The offset is the gap on the outer side of the
  plane. Reversed changes nothing.
- **6.7** Two circles get one axis and one middle, whatever their radii: the rim of a hole lies on the end
  of the post. The offset takes them apart along the axis.
- **6.8** `Tangent` lays a cylinder along a plane: the part turns until the axis runs along it, and the wall
  touches it from outside. `Mate` takes a circle for the flat face that it is the rim of, so a rim lies flat on
  a plane. `Centers` puts the middle of one edge on that of the other without a turn; the offset goes along the
  target.
- **6.9** `Shape::relations` lists what two shapes can have. `Relation::between` tells which one is meant, also by
  `Auto`, or why there is none, and `Relation::uses_direction` whether `reversed` does anything then. An
  `Alignment` that was saved without a relation is read as `Auto`.

## PV-ASM-7 Align mode

- **7.1** `set_aligning(true)` turns the mode on. It ends a drag at once, and Measure mode, as one tool is on at a
  time. It needs no selection. What is picked first goes to what is picked second: the first
  pick is the source, its instance is the one that moves, and it becomes the selected one. The handles go
  away until the mode ends, which is told as `AlignEnded`, once, whoever ended it. Each time the mode begins
  with the default options.
- **7.2** Hovering shows the face or edge that a click takes. An edge within 6 points comes before the face
  beside it. `AssemblySettings::filter` leaves faces or edges out. Source, target and what is hovered
  have their own colours. `align_pick` takes a feature by its name and does the same as a click. The second
  click of a double click at one place does nothing: the part that the first one moved can lie there. After a first
  click beside everything the second one picks.
- **7.3** A source on an instance that is locked or cannot be moved is refused (3.8, 1.5). With a source
  chosen, a pick on another instance is the target, and one on the moving instance another source. `align_state` tells the step,
  the picks and with both of them the pose that is shown, or why there is none; `eligible_features` lists what
  fits the step and the relation. A pick that cannot be
  used is told as `Refused` with the reason, and those before stay. Either can be chosen again at any
  time (`align_again`), the source on any instance, and the camera moves as always. When the moving instance
  leaves the scene or is locked, its alignment ends as `Cancelled`; when the target leaves, it waits for
  another one. The mode stays on.
- **7.4** With both chosen the instance is shown where it goes, worked out from where it was at the start.
  The gesture has its `Began` with the first source. `apply_align` ends it with one `Committed`; the mode stays on, with the same options and
  nothing picked. Escape and `cancel_gesture` put the instance back at every step and drop what was picked.
  With nothing picked Escape ends the mode, and `cancel_gesture` does nothing. They put it back also after `set_data` with a scene that was made from the one shown (3.9). Escape in a text field is left to that field. Nothing ties the parts together afterwards: when
  the target moves later, the aligned instance stays.
- **7.5** Relation, offset and direction (`set_alignment`) can change at every step. Two features that cannot
  have the relation stay picked, without a result.
- **7.6** Once there is a source, another selection and moves of the moving instance by the host are refused as
  `Busy`. Another instance can be moved, and the shown pose follows it.
- **7.7** Hidden parts cannot be chosen, nor edges that something covers. The face that a cut leaves is no
  feature.
- **7.8** The faces and edges of a mesh of many triangles are looked for on a thread, the part under the pointer
  first. Until they are there the pointer finds `Pending` on it, and other parts as always. A click is refused
  then, and the next one picks however soon it comes. On the web they are
  looked for in one frame, once the pointer was on the part for more than ten.
- **7.9** The steps need no view: `assembly::AlignSession` has the picks, the options, the state and the pose
  that follows, for a scene, its features, the locked instances and what is shown (`AlignStage`). The view hands
  its clicks to the same type, so a program gets the poses that a pointer gets. `place` says where to show the instance
  that moves, and `scene_replaced` tells the session that another scene is shown.

## Known gaps

- Exact shapes come from the host only. The STEP loader of PV-MOD gives triangles.
- Shapes from triangles are as good as single precision at their distance from the origin, about 0.00001 mm
  at 100 mm, and the radius of a circle is that of its corners.
- No angle between two faces, no corners as features, no two cylinders side by side, no several pairs at once, no lasting constraints and no check for
  collisions.
- One instance is selected and moved at a time. The handles follow the axes of the scene, not those of the part.
- Drawn with Mesa's software renderer on Linux only. A graphics card, Windows and macOS were not tried.
