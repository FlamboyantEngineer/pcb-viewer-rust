# Materials and interfaces

Which material each solid of a scene has and what was decided where two of them meet, as a host says
it, shown in the [3D view](VIEW-3D.md). The view colours, isolates, selects and reports. It assigns
nothing, joins nothing and reads no material from a colour.

Sources: `material/` in `crates/ecad-scene/src/`, and `material.rs`, `material/` and
`scene3d/materials.rs` in `crates/ecad-egui/src/`. Tests:
`crates/ecad-scene/tests/materials.rs`, `crates/ecad-egui/tests/materials.rs`, the test module in `material/look.rs`, and
`material-viewer --verify` for pixels and uploads.

## PV-MAT-1 Regions

- **1.1** A `RegionId` has the instance and the component of `MeshId` and a feature: a layer of the
  board, a mesh, or a solid or face with a number of the host. Two instances of one model are two
  regions, also when they share their buffers.
  With the feature `serde` the name of a region and its `GeometryRevision` are saved.
- **1.2** `Scene3dData::regions` gives the regions that a scene has without a host: one for each layer
  of a board, with all its meshes, and one for each mesh of a component and of an added body. A mesh
  that is not visible has none.
- **1.3** A map brings `Solid` and `Face` regions with whole meshes or some of their triangles. A solid
  takes its triangles from the scene's own region, which keeps the rest with its name and its geometry, so
  its material holds. A face takes them from the solid it is on. Without an assignment it looks as that solid
  does, and an interface can still name it.
- **1.4** `GeometryRevision` is made of the corners and triangles of a region in the frame of its mesh.
  A move leaves it as it is. A model that is divided into other triangles has another one.
- **1.5** A region of the map that has a name twice or one of the scene's own, that is not in the
  scene, or that was found in another geometry is listed in `Checked::problems` and not used. Two
  solids that claim one triangle are both conflicting.
- **1.6** After a move of an instance only the patches of interfaces are checked again.

## PV-MAT-2 Assignments

- **2.1** An `Assignment` names a region, its geometry, a material and the revision of that material.
  It holds for exactly these.
- **2.2** A region is assigned, estimated, missing, conflicting or out of date. Estimated is what the
  host says it is.
- **2.3** It is conflicting when assignments that hold name different materials or the host says so. It
  has no material then.
- **2.4** An assignment for another geometry or another revision of the material is out of date. One
  that names a material that the map does not have, or a region that the scene does not have, is
  listed and has no effect.
- **2.5** What takes the place and the name of a replaced solid does not get its material: it is out of
  date until the host assigns it again.
- **2.6** `MaterialMap::check` answers without a view: it is in `ecad-scene`, which needs no user interface. `Checked::groups` has every region once: by
  material in the order of the map, then those without one by reason.

## PV-MAT-3 Material view

- **3.1** `MaterialView::active` colours the scene by material. It is off at first, and the view draws
  what it draws without a map.
- **3.2** Colours follow the id of a material. Materials that are appended change none of the colours
  before them. The first 84 materials of a map have different ones.
- **3.3** `Coloring::Given` takes the colours of the host, and the others for materials without one.
- **3.4** `isolated` shows some groups and the rest see-through or not at all.
- **3.5** Clicks and the pointer pass what is see-through or hidden.
- **3.6** Fields, planes with values, arrows, lines, pins, marks, profiles and wireframe wait while
  materials are shown. They return as they were, with the same pixels, and nothing of them is
  uploaded again.
- **3.7** The choice of what is isolated and selected stays while materials are not shown.
- **3.8** A cut face has the colour of the solid it cuts. The cut face of a mesh with several regions is
  grey and no region is found on it: triangles do not say how far below the surface a solid goes.
- **3.9** Dots mark an estimated material, a hatch a missing one, a cross-hatch a conflict and dashes
  one that is out of date. The legend shows the same signs beside words. A sign lies on its surface like
  a print: it moves, turns and grows with the solid, whatever the camera does. Its size follows from
  the area of the region. From so far that it is finer than the pixels, its mean colour is left.
- **3.10** Selected regions stand out while the rest fades by `Scene3dView::dim`, and so do the regions
  of the components that the host has selected.
- **3.11** Materials are opaque, with light and shade and without the reflections of the surface.
- **3.12** Another map, choice or colour uploads no vertex. A mesh that is divided among regions gets
  one list of triangles for each, once. Copies of a model that are divided alike share these lists.
- **3.13** Without a map nothing of the last one stays in memory, and neither does what belongs to a scene that is
  gone.

## PV-MAT-4 Events

- **4.1** `Scene3dEvents::region_hovered` and `region_clicked` name what the pointer finds while
  materials are shown. `region_at` finds it without a pointer.
- **4.2** `MaterialView::follow` does what a click usually means, and gives what changed. No click, key
  or row of the legend changes a map.
- **4.3** A host or its agent sets every field of `MaterialView` at any time. An id that is not in the
  scene stays in the set and has no effect.

## PV-MAT-5 Interfaces

- **5.1** An `Interface` has two sides, a link for current and one for heat that do not depend on each
  other, and optionally the patch in which they touch. A link is bonded, isolated, a resistance with
  its unit, or unresolved.
- **5.2** A side that is not in the scene or has another geometry is listed. The interface stays in the
  legend as out of date and is not drawn.
- **5.3** A patch belongs to the place of both sides. After a move of one of them it is out of date and
  not drawn. The place is that of the first face of a side.
- **5.4** Patches are drawn over everything, behind the clipping planes only, with a pattern for the
  link of `MaterialView::channel` and the text of both. They are found before the regions under them,
  and not between their pieces.
- **5.5** The interface looked at has both surfaces marked in two colours and stripes, through what
  hides them. Everything but its two regions is shown as the others are, whatever is isolated.
- **5.6** Up to six patches have their text in the view. With more, only that of the interface looked at
  is there.
- **5.7** The stripes of a patch and those of the surfaces looked at lie on the contact as a sign does on
  its region (3.9), in millimetres of the scene also for a model with a scale. Those of pieces beside each other meet.
- **5.8** A patch is cut by the clip and put on the screen once for a frame, for painting and for the pointer. A
  part of it behind the eye is left out, and the rest stays. Its text stays within the view.
- **5.9** The feature `serde` saves a `MaterialMap` with everything in it. A patch keeps where its sides were
  (`ContactPatch::places`), so one that was out of date is so after it is read again. A map that is
  read is not checked by that: `MaterialMap::check` lists what does not fit.

## PV-MAT-6 Legend

- **6.1** `material_legend` lists the groups with the number of their regions, each with the sign of
  the view and a box that isolates it.
- **6.2** The regions of a group open below it. A click selects one, with Shift, Ctrl or Cmd beside
  others. Its hover text has its assignments, where they come from and why one does not hold.
- **6.3** Interfaces have both links as text. Below the list are the two sides of the one looked at.
- **6.4** Every control has a name for a screen reader, and what does not fit the scene is listed as
  text. At most 100 lines of these are shown and the rest is counted.
- **6.5** An open group shows 12 rows at a time and scrolls. Only those in view are laid out.
- **6.6** The list of interfaces shows five at a time and scrolls. Only those in view are laid out. When
  `MaterialView::interface` changes elsewhere, as by a click in the view, its row comes into view.
- **6.7** All that the legend writes is a `MaterialWord` or `SceneWord` that the host can put into its language (PV-V3D-4.17).
  `material_sign` draws the sign of a state in a list that a host makes itself.

## Limits

- Regions are surfaces. Nothing here finds a solid in a mesh or checks that a surface is closed.
- A side without faces that is a `Solid` of an added body has the place of the first mesh of its
  instance: give the faces where bodies move on their own.
- Patches with their text are drawn by egui over the picture, so nothing in front hides them.
