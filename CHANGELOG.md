# Changes

What a program that uses these crates has to change, and what it can use now. The crates have one version and
are released together.

## Unreleased

The 3D scenes, alignment and measuring are in the new crate `ecad-scene`, which needs no user interface.
`ecad-egui` has the same types under their old paths, so no import changes. The tools of the 3D view have one
protocol, and what it reports can grow without breaking a program.

### Results that changed

No earlier public name or signature changed here, but pictures, figures and lengths can differ from before.

**Boards, sheets and edits**

- Stack-up: an added copper pair is named from the top, `In1.Cu` and on for a KiCad board and `Inner 1` and on
  elsewhere. Names that are only the number of a layer follow in `Stackup::renumber`; names that a user chose stay.
  New dielectrics avoid names that differ only in case, spaces or signs.
- `Board::stack` gives the copper layers of an assumed stack-up their names in the board instead of keys such as
  `inner1_copper`.
- A finish such as `ENIG (RoHS)` or `Immersion tin, lead-free` is found as that finish and not as solder or nothing.
- Ratsnest: a hole in a split of another net on a negative plane is no longer joined to the plane around it, so the
  missing connection is drawn.
- `ecad-edit`: new tracks and vias without a net may touch other copper without a net. `Report::board` and
  `Report::changed_after` are filled when a burst could not be taken back.
- `place_signal` finds nets by the names KiCad gives to ngspice (overbars, subscripts, `< > % ,`) and uses the pins of
  the unit that a sheet instance shows.
- Stack-up: a KiCad board without a saved stack-up gets `In1.Cu` and on for added copper also when its copper layers
  have names of the user. Added copper gets no name that another layer has. `Board::stack` gives mask and silkscreen
  of an assumed stack-up their names in the board.
- Ratsnest and `copper_islands`: a negative plane is parted where a split runs from edge to edge, and zones of one net
  that meet beside a split hang together. A zone of which splits leave nothing is in no island.
- Track lengths: pads whose copper overlaps or touches are joined, so they are no longer listed as unrouted.
- Project checks: an unconnected pin with several pads is no longer reported as NET_SPLIT.
- `place_signal` finds a pin by its number before one by its name.
- `Report::changed_after` no longer names the board when a moved part takes its drawings on the board edge along.
- `DesignIndex`: a board net that has the name of one of its schematic nets keeps it and belongs to that net alone, so
  one pad on the wrong net no longer renames a whole net or joins two. Otherwise the schematic net with the most pins on
  the board net names it.
- Project checks: the new `FOOTPRINT_MISMATCH` and `ASSEMBLY_MISMATCH` tell of a footprint and of "do not populate" or "exclude
  from BOM" that differ between schematic and board. They are silent where a file format cannot hold the mark or the design allows
  the difference. `compare` counts another footprint on the board as a change.
- Project checks: a value that one of the variants gives a part is no longer reported as VALUE_MISMATCH.
- Signals that control or measure a rail, such as `VBUS_EN`, `3V3_PG` and `12V_FB`, are no longer taken for the rail, so their
  lengths are listed.
- `Report::changed_after` no longer names the board after a part was moved whose edge drawings leave a gap.

**Board statistics**

- Copper, board and plating of areas with a stack-up of their own count once per place, also without an outline.
- A foil and its plating in two rows are one layer with the sum of both thicknesses, for hole depth, moment, net
  copper and mass.
- `void_mm3` of the board counts room that holes share once. The rows are as before.
- A land drawn as a ring around its drilled hole counts as a full land.
- Exposed copper is `None` where the copper is unknown, and a specific heat such as `1,100` is not used.
- Mask webs over a cut-out or hole are no longer reported, and round line ends have the exact area.
- An extreme thickness in a file is bounded and no longer overflows.
- They are much faster for artwork that turns from dark to clear often, for many vias in one mask opening and for
  outlines with many corners.
- Sides at exactly 30 degrees to each other always have a width, whatever the rounding of their coordinates. Sampled
  widths and gaps of copper and mask can change a little.
- The narrowest place of a board is found beside a notch at any angle of the board, and when the notch is a cut-out
  over the edge.
- The largest copper-free area no longer joins areas that copper up to the board edge separates.
- A rigid-flex board keeps the centre and inertia of its surface finish when copper ends at the border of an area
  without copper.

**Drawings and the 2D view**

- Layers on the GPU (`set_gpu`) are drawn faster: pours with many holes several times over, parts out of view not at all, and
  a view that did not change, also one with the pointer moving over it, from the picture of its last frame. Layers that follow each
  other are one paint callback now.
- Plated edges are drawn in 2D, in the new layer `edge_plating` (`board::EDGE_PLATING_KEY`, `BoardColors::edge_plating`).
  A board whose file says only that the edge is plated (KiCad, a Gerber job) shows plating in 2D and 3D where copper of one
  net reaches the edge on both sides, or else on the whole outline. `board::edge_plating` gives these edges. Analysis,
  statistics and distances use the edges of `Board::plated_edges` alone, as before. In 3D a plated edge has the surface finish.
- Through-hole pads can be hovered, selected and highlighted from both sides of a board.
- Board text is cut out of negative planes as glyphs, and the host's monospaced font is used for all Altium text in
  SVG and raster output.
- Small arcs and circles are round at any zoom, and a wide curve with thousands of bends no longer holds up a layer.
- Inactive probes fade into the colour of their sheet.
- Measuring in a drawing finds holes and prefers pads, vias and holes to the tracks in them. Dimensions stay when
  layers are hidden or objects are renumbered. A quick click after a miss counts, also in 3D measuring and align mode.
- Ways on the other side of a board are dashed around bends, and ways out of view have no label.
- A section that was empty at first is fitted once it has something to show. Where values are drawn as a picture,
  nothing is drawn beside the grid.
- Panes of ItemView fit their content again when they change size until the person moves it, and their titles can be
  read on any canvas.
- Shortest distance measures from the copper of a through-hole pad or via when its middle is clicked, and no longer
  from the drill.
- Text on negative planes uses the fallback fonts of the host in SVG, and is cut out of the plane in the 2D view also
  without the feature liberation-fonts.
- KiCad knockout text in an outline font without a frame has its plate in 2D, with stroke letters, as in 3D.
- Labels of routes and 2D dimensions lie over all lines of their kind.
- Translucent copper no longer has darker patches at tight curves in views without the GPU, and in Mesh2 and
  net_coats.
- Highlighting a plane with thousands of holes takes less than half the time in the 2D view without the GPU.
- The ruler no longer snaps to an edge inside the ink at the bend of a wide line.
- A press on the scroll bar of a contact list or layer list that has just become empty no longer panics.
- A drag ends without a click when another mouse button was pressed on the way, in the 2D, 3D and section views.
- The layer lists of a board leave out a long start that all its names have in common, as in Gerber files called after one
  project. The tooltip of a row has the whole name.

New: `lettering::ink_with`, `board::board_drawing_with`, `Drawing::has_place` and `Drawing::object_again` in `ecad-draw`.
Text on a negative plane is `Prim::Fill`, unless no font has one of its characters.
`SelectionTargets::opposite` holds only pads that do not reach the side in view.

**The 3D view, fields and scenes**

- Large boards are drawn faster. What the board hides is left out, large meshes are drawn in parts that are in view, and a view that
  did not change shows the picture of its last frame. Single pixels at edges can differ.
- The wheel comes closer when it turns forward, as in the 2D view. It went away before.
- Parts highlighted with `MeshHighlight::through` are seen through others evenly: no seam and no double strength. What
  was doubled is lighter.
- `HighlightedSurface::triangles` are not drawn while their mesh has another geometry than when they were given. Give
  them anew after `set_data`.
- A face lit by `setup_highlight` follows `supply_features` and a scene with other coatings.
- Lighting a board with many parts takes a few draw calls instead of two for each mesh, and highlighting thousands of
  surfaces is faster.
- Faces light up while materials are shown with `wireframe` on. A housing in the scene of a board lights up under the
  pointer.
- The light under the pointer and the tints of `set_highlight` no longer change in patches on a board while the camera
  moves. Tints of covered layers came through the mask, so a board is now tinted less than it was from afar.
- Texts of dimensions in the 3D view lie over the lines of all dimensions.
- Sections at a contact of one large and many small cells or elements no longer take minutes or fail with
  `FieldError::Size`.
- `Sampler` gives each copper layer of a thin board the values of its own height.
- `spacing` leaves out a listed board that is not in the scene instead of returning `None`.
- `ElementInspection::new` refuses a colour scale in another unit than the field.
- Many faces highlighted in one colour are seen through others as the nearest surface.
- Boards with many knockout texts open faster; each text is joined only with the artwork that it meets.
- Values on a grid (`FieldLayer::on_grid`), on `SurfaceMesh::divided` and from a `Sampler` go along when the instance
  of their mesh moves. Before, a grid stayed in the scene and the copper showed the values of other places, and
  divided surfaces showed none.
- A `Sampler` that is used again after an instance moved asks for values at the new places of the bodies it has
  divided.
- `CellSurface` gives a face on the side of a cell the value of that cell, also where single precision puts the face a
  little outside. New: `CellMesh::clip_rounded`.
- `SurfaceMesh::divided` makes far fewer triangles of long, thin ones, so that a `Sampler` takes boards with many
  holes at a step of 1 mm.
- `Footprint::face` and `sheet` are on the outer face of the copper of a board at any height and on either side.
- An area with more than 512 holes is divided before it is made into triangles: `Mesh2` has some more of them. New:
  `ecad_draw::tess::triangulated`.
- `Difference::new` refuses two fields on grids or divided surfaces when the board they are on was moved between them,
  also when the grids lie at the same place of the scene. A move of another board does not matter any more for divided
  surfaces.
- `LayerPlaces` and `ProfilePlaces` of one frame hold for frames that were made before or after a move of the board.

**Model files**

- The recommended clean-up no longer removes terminals that are set into a body, as on packages without leads. They
  are still listed.
- STEP, IGES and VRML files and STEP archives whose small text multiplies into very large models are refused with
  TooLarge instead of exhausting memory. The limits are in specs/LIMITS.md.
- An ASCII STL written on one line opens at once.
- VRML shapes of one colour keep their own finish, and large VRML files take about half the memory.
- A STEP file that uses the same faces, outlines, curves or surfaces again and again is refused with TooLarge instead
  of exhausting memory; a face that a shell names twice is drawn once.
- VRML files with very long material names, and STEP archives with very long folder names, no longer take seconds to
  minutes.
- Many ordinary parts that were torn, had bulges or missed faces are drawn right, among them axial inductors, disc and
  tantalum capacitors, metal cans, ball grid arrays and tactile switches. Some that took many seconds open at once.
- STEP and IGES files open in about half the time, and STEP files with thousands of small bodies in a third.
- STEP: the rounded rings of D-sub and other connectors no longer show the far side of their tube. Threads and other
  spline faces that are lines between two curves have no cuts through them, and the corners of some packages no spikes.
- STEP files with numbers such as `.5` and `1E-05`, and those whose `FILE_NAME` lacks a quote, are read instead of
  being refused as damaged.
- Damaged files that made the reader panic or run without end now leave out the face alone.
- The terminals of packages that show only their underside are no longer recommended for removal.
- STEP: all shapes of a product go to its place. Of a product with several shapes only one was moved.
- Faces on a straight line or parabola that is extruded or turned are drawn wherever they lie along it, and a turned
  line that meets its axis ends there.

**Clearance and creepage**

- Nets whose copper shows in the walls of two different openings, or in a hole that ends inside the board, now have
  lengths where there were none. Creepage goes over the floor of a blind hole or groove where that is shorter.
- Copper in a wall counts at every height it covers and however narrow it is. Lengths beside plated edges and slots
  can be shorter than before.
- Clearance with bodies: air no longer goes through the side of a large board. Such clearances were too short.
- Creepage with `bridged`: a greater width never makes a way longer or hides one, and among bodies wide openings are
  no longer bridged. Those creepages were too short.
- On a board with copper on one side only, a way over the bare side names no copper in `over` and `layers`.
- Pairs on small boards with a second board or a body no longer take gigabytes, and pairs on boards with blind vias
  are as fast as on those with through vias.
- With `SpacingOptions::bridged`, creepage along an edge or a wall crosses the mouth of a narrow notch in a straight
  line, and narrow openings at any height also between copper in the walls of two openings. Such creepages get shorter
  than before.
- Preparing a board with `bridged` takes about a second at most on boards with ten thousand holes, where it took up to
  48. Nets close to each other no longer start the search over several walls because of inner copper that shows far
  away. A finder keeps the copper of the four nets asked for last.
- Fixed: with `bridged`, the filled inner corner of a wide opening was sometimes not used, and the creepage was up to
  0.05 mm too long.
- Creepage paths name the copper that they cross at a slant.
- On a board of several parts, copper that is cut at the edge has its creepage.
- Nets that touch in the plating of an open hole have a clearance and a creepage of 0, also in a hole that ends inside
  the board.
- Clearance no longer goes straight down through the material above the wall of a blind hole.
- Surroundings gives the notes of every board, however far away it is.

### Measuring in a drawing

`DrawingView::set_measuring` turns measuring on, and the field `ruler` says what is measured: between two places, or the
shortest way between two objects. `dimensions` has the results, `ruler_state` the pick under way, and `ViewEvents::measured` the
number of a new dimension. See PV-V2D-6 in [VIEW-2D.md](specs/VIEW-2D.md).

### Values on numerical cells and elements

`ecad_field::cells` has `CellMesh` and `CellField`, one value for each box of a solver's grid, and `ecad_field::elements` has
`ElementMesh` and `ElementField`, values on tetrahedra, prisms and hexahedra. `ecad_scene::field::CellSurface` and
`FieldPlane::cells` show one value for each cell on surfaces and sections, and `ecad_scene::field::inspection` shows the cells
themselves, with picking and outlines. See PV-FIELD-1.10 to 1.14 in [FIELDS.md](specs/FIELDS.md) and PV-FIELD-50 in
[FIELDS-DIAGNOSTICS.md](specs/FIELDS-DIAGNOSTICS.md). `Scene3dView::show_selected_setup_through_parts` shows and picks the selected
setup markers through other surfaces.

### Probes of a circuit simulation

`Sheet::probes` holds them, `sheet_drawing` draws them as flags, and `Owner::Probe` is one that someone points at.
`ecad_project::place_signal` puts a probe where a signal such as `V(/out)` is. `SchSymbol::exclude_from_simulation` is new. A
`Sheet` or `SchSymbol` with every field written out needs the new fields, and a `match` on `Named` a case for `Named::Probe`.

### Electrical properties

`ecad_model::electrical` (feature `electrical`) reads spectra, edge times, swings, impedances and noise budgets that a design keeps
under `em.v1.` keys, and chooses between library, placed part, pin and net. `ecad_project::electrical::Electrical` (feature
`electrical`) does it for a whole design and gives a `NetElectrical` for each net. See [ELECTRICAL.md](specs/ELECTRICAL.md).

`SchSymbol::custom`, `Pin::custom`, `NetLabel::custom` and `NetLabel::uid` are new. A `Pin` or `NetLabel` with every field written out
needs them, and `NetLabel::new` sets them.

### AP242 and compressed STEP

STEP files with the triangles of AP242 are read, also without exact surfaces. `pcb_scene3d::archive` unpacks `.stpZ` files (ZIP and
gzip) and `.stpA` assemblies for all readers and writes `.stpZ`. `StepAssembly::protocol` writes AP242.
`ModelFormat::from_path` takes `.p21`, `.stepz`, `.stpa` and names that end in `.gz`. `MODEL_EXTENSIONS` has twelve
entries. See PV-MOD-9 in [MODELS.md](specs/MODELS.md).

### What is under the pointer lights up

`Scene3dView` lights up the component, the body or the instance that a click would select, and what `placement`
would pick. `Placement::Component` and `Placement::Instance` are new. It is on at first: set `highlight_hovered` to `false` in a view where a click selects nothing.
`setup_highlight` also gives the face of a `SetupAnchor::Surface`, `MeshHighlight::surfaces` shows single faces in a colour,
`MeshHighlight::through` what is highlighted through what is before it, and
`MeshHighlight::join` puts highlights together. `setup_highlight` takes `&mut self` and a `strength` now, 1 for a part all in the colour and less for a tint, and a `MeshHighlight` with every field
written out needs the new ones. While a solid or a face is picked no ring is drawn at the pointer. See PV-V3D-4.18 and 10.2 in [VIEW-3D.md](specs/VIEW-3D.md).

### The diameter of one pick

In Measure mode one pick of a round edge or wall shows its diameter and radius, whatever is measured. `MeasureState::radius` and
`MeasurePicture::radius` have it, `Measurement::radius_text` writes the radius, and `MeasureSession::click_on` takes the face
that a picked point is on. See PV-MEAS-4.4 in [MEASURE.md](specs/MEASURE.md).

### Clearance and creepage

`pcb_scene3d::spacing` finds the shortest clearance and the shortest creepage path between two nets in 3D: around slots, through
holes and over the edges of the board. `Route` draws such a path in `DrawingView::routes` and `Scene3dView::routes`.

`ecad_scene::spacing` finds them in a 3D scene, also between a net and a housing or between nets of two boards. `Included` says
whether the packages on the boards and the other bodies count. `pcb_scene3d::spacing::Surroundings` is the same for boards
and triangles without a scene. See
[SPACING.md](specs/SPACING.md).

A search ends early when another thread sets a flag: `ecad_scene::spacing::spacing_until`, `Surroundings::stop_by` and
`SpacingFinder::stop_by`.

### Stack-up in a narrow pane

`StackOptions::compact` draws the side view of a stack-up as wide as a pane asks for, with the names and thicknesses of the
layers in letters of `CAP_HEIGHT` units. A `StackOptions` with every field written out needs the new one.

### Board statistics

`ecad_model::statistics` (feature `statistics`, off by default) gives the copper, exposed copper, solder mask and silkscreen
areas of a board with their inverse, the drill list, the holes to plug with their volume, the finished thickness and the foils,
cores and prepregs. `ecad_draw::lettering::with_drawn_text` turns text into graphics so that it has an area too. The functions on
negative planes are in `ecad_model::plane`; `ecad_draw::board` still has them. See [STATISTICS.md](specs/STATISTICS.md).

`DetailedStatistics` has fifteen parts beyond these: the profile, copper pieces, local density, holes and vias, widths and clearances,
annular rings, via protection, solder mask, legend, stack-up, via spans, mass, networks, pads and paste. `Measurements`
measures one part alone. [STATISTICS.md](specs/STATISTICS.md) has the list. Layers and sides are measured on up to eight threads;
`jobs::with_limit` sets a lower bound.

`Provenance` says whether a figure is stated, inferred, assumed or unavailable, and `Completeness` whether a least distance is
exact, only a lower bound at the reach of the search, or without a pair. Networks, islands and chains count confirmed joins
apart from those of holes whose plating or layers are unknown (`uncertain_joins`). Several objects that describe one opening
are one hole with all its owners and `HoleConflicts`. Distances of holes say which size they are for, and are given for the
finished opening and for the hole before plating too.

The fill of a capped via is what its caps leave of the room, in `protection` as in `mass`.
`DrillingStatistics::back_drilled` has what back drills leave of a plated hole, and the sums of room and walls take it.
`MassStatistics::finished` has the totals of the board with silkscreen and surface finish, and `missing` what they lack. The
totals beside it are without those two, as before. `FabricationData::finishes` takes the density of a finish.
Without one the finish has the density of its kind, such as ENIG or lead-free HASL, from `known_finishes`, and the totals with it
are marked as assumed. `DetailOptions::nominal_finish_thickness`, off by default, does the same for a finish without a thickness.

All parts of the statistics take a hole for a via by the same facts, and `mass` counts the microvias of the records. On a board
with areas that lack the outer copper, caps close the copper that is there, the border of such an area is no edge of the board for
mask and silkscreen, and the windows of the mask are those of the density. STATISTICS.md has how the parts agree.

Every group of the statistics asks one function for each question, so these results are new:

- A hole without a stated use that ends inside the board is a via in all groups, unless it is known to be unplated. It was
  one in `networks` and `mass` alone, and an unidentified hole in the others.
- `mask`, `paste`, `networks` and `protection` take a land for a pad or a via by the rule of `pads`: by its function, else by its
  hole, else as a pad. The land of a via in artwork is in no count of pads any more.
- `net_clearance` leaves out copper that plated holes or plated edges join to the copper that is measured, also where the two
  have different nets.
- The conductors of a net are those of `copper`, so strokes that paint an area add nothing to its length, width and
  cross-section, and closed shapes drawn with a pen do count.
- `WindowCoverage` has values for the windows that `window_board_percent` lets count, as `WindowMap` has. `percent` is `None`
  for the others. A size that is asked for twice is there once.
- A plated edge without a place on the board, or whose end the contour passes twice, joins nothing, and `networks` and
  `copper` report it with `model.statistics.plated-edge`.
- Vias beside each other are a chain when both walls touch one piece of copper, on any side of the hole.
- Slots whose lengths differ by rounding have the middle length in `HoleRow` too.
- Widths and distances in micrometres are rounded to 0.1 µm everywhere.
- `PadSide::exposed_mm2` is a part of the exposed copper of `mask`. It moves in the 7th digit or later.

`ecad_model::plane2d::ring_part` gives the part of a closed ring between two points on it, or a `PartError`.

The usual 1.6 mm in `Board::thickness` counts as declared beside a complete stack-up only when they agree within 10 %. Usual
thicknesses of the solder masks leave a stack-up complete. `depth_provenance` says how depths, fill and heights of stacks are
known.

`Board` has the new field `fabrication`, for what a source states of its lands and holes. A program that lists all fields
of a `Board` has to add it; `..Board::default()` does. `FabricationData`, `DrillCount`, `PlugHole`, `HolesToPlug`,
`FinishedThickness`, `BuildLayer` and `LayerThickness` have new public fields too, which a program that lists all of their
fields has to add.

### STEP export

`pcb_scene3d::export` (feature `step`) writes boards with their components as one STEP file: the plain shape, the copper of the
two faces, or all copper. `HoleFilter` chooses which holes are there. Component models keep their exact surfaces and
colours. See [EXPORT.md](specs/EXPORT.md).

### IGES models

`pcb_scene3d::iges::to_step` (feature `step`) makes a STEP file of an IGES file: it joins the loose faces that most of
them have into solids. The model loaders, `edit` and `refine` take `.igs` and `.iges` files too. `ModelFormat` has the new
variant `Iges`, so a `match` on it needs an arm for it. `MODEL_EXTENSIONS` has nine names.

### Matrices and colours

`pcb_scene3d::math::is_mirrored` tells whether a matrix turns a body into its mirror image.

`Material::to_srgb` gives the colour of a material as model files and pictures write it.

### View cube

The view cube is drawn in perspective while the view is, and in parallel while the view is parallel.

### Net ties

`Component::net_ties` names the pads that copper of a part joins on purpose. A `Component` made without
`..Component::default()` needs the field.

### Finding designs

New in `ecad_model::files`: `FoundDesign` and `FoundKind`, what the readers find in a folder or an upload; `PathList`, which
finds a file in the spelling that a design uses; `Respelled`, a source that does so for a reader; and `Folder::paths`, the
files of a folder on disk.

### Sources

New in `SourceFormat`: `OrCad`, `Eagle` and `Pads`. An older version of the crates reads their names as `Other`.

### Generators

New: the crate `ecad-generate`, the interface of generators of parts drawn in copper. A program shows and runs all of them
in the same way. `ecad_egui::form` (feature `generate`) shows the parameters of any generator as a form, and its figures.
`draft` draws refused values, so that a program can show where the fault is.

### Types that can grow

These types are `#[non_exhaustive]`. A `match` on such an enum needs a `_` arm, a pattern of such a struct needs
`..`, and a struct is not made with a literal.

- **Reported by the library**: `Scene3dEvents`, `SceneContext`, `ViewEvents`, `ItemEvents`, `SectionEvents`,
  `ContactEvents`, `ProfilePlotEvents`, `AlignState`, `DragState`, `MeasureState`, `Measurement`, `Annotation`,
  `Feature`, `LayerRow`, `LayerHeight`, `GpuMemory`, `Uploads`, `MarkProbe`, `VectorProbe`, `LayerGap`, `LayerGaps`,
  `CheckedRegion`, `CheckedInterface`, `Compared`, `FrameRequest`, `contact::Report` and `contact::Coverage`.
- **Made by `InterfaceSide::whole` and `InterfaceSide::faces` only**: `InterfaceSide`.
- **Saved with a view**: `SceneState`, `ViewState`, `ReviewState`. The entries in the lists of a `ReviewState`
  (`SavedClip`, `SavedLayer`, `SavedPlane`, `SavedVectors`, `SavedPin`) are made with a literal.
- **Settings**, made with `default()` and changed by assignment: `OrbitCamera`, `AssemblySettings`,
  `MeasureSettings`. `Alignment` has `new`, `with_offset` and `with_reversed` too.
- **Enums**: `AssemblyEvent`, `AlignStep`, `FeatureFilter`, `FeatureKind`, `FeaturePart`, `Certainty`, `Shape`,
  `Handle`, `MeasureEvent`, `MeasureError`, `PickFilter`, `Quantity`, `Spot`, `Subject`, `BodyPart`, `Unit`, `Method`,
  `ViewPreset`, `Surface`, `MaterialEvent`, `Coloring`, `Others`, `RegionState`, `Problem`, `Link`,
  `DifferenceError`, `NotRestored`, `NavigationScheme`, `Motion`, `OverlayKind`, `OverlayLook`, `SelectionLook`,
  `LayerAction`, `VectorKind`, `VectorPaint`.
- **The model and what reads it**: `Diagnostic`, `SourceFormat`, `StackIssue`, `Owner`, `OwnerKind`, `ratsnest::Connection`,
  `PadJoin`, `Islands`, and `Check` and `ChangedField` of `ecad-project`.
- **Bulk edits** (`ecad-edit`): `Reason`, `RunError`, `ChangeError` and `Area`.
- **Captures and checks** (`ecad-raster`): the reports, `Outcome`, `Error`, `Report`, `Request` and `GapKind`.
- **Solids** (`pcb-scene3d`): `analysis::Finding`.

```rust
use ecad_egui::{OrbitCamera, Projection};

// Before: OrbitCamera { yaw: 30.0, projection: Projection::Parallel, ..OrbitCamera::default() }
let mut camera = OrbitCamera::default();
camera.yaw = 30.0;
camera.projection = Projection::Parallel;
```

### The model

| Before | Now |
| --- | --- |
| `Diagnostic { severity, code, message }` | `Diagnostic::{error, warning, info}(code, message)`, with `in_file`, `on_line`, `about`, `on_layer`, `at` and `times` for what a program needs |
| `Net { name, class: None }` | `Net::new(name)`; `Net::classes` has all classes of a net |
| `INVALID_SHEET_INSTANCE`, `SHEET_INSTANCE_LIMIT` | `model.schematic.invalid-instance`, `model.schematic.instance-limit` |
| `try_build_instances() -> Result<(), &str>` | `Result<(), HierarchyTooLarge>`; `to_string()` gives the sentence |
| `sheet_number:<path>` and `sheet_path:<path>` in `Sheet::title_block` | `Sheet::instance_pages`. The methods read both |
| `LayerInfo { layer, name, color: None }` | `LayerInfo::new(layer, name)`; `LayerInfo::function` says what the layer is for |
| A literal of `Track`, `Via`, `Zone`, `Graphic`, `BoardText`, `Hole`, `Component`, `Pad`, `Pin`, `Sheet`, `Schematic`, `SchSymbol`, `SourceInfo`, `Outlines` or `Board` that names every field | They have more fields. End it with `..Track::new(…)`, `..Component::default()` or the like |

New:

- `Board::new`, `Track::new`, `Via::new`, `Zone::new`, `Graphic::new`, `BoardText::new`, `Text::new` and `NetLabel::new`.
- `Track`, `Via`, `Zone`, `Graphic`, `BoardText`, `Hole`, `Component` and `Pad` have an `id` of the source. `Via::component` and
  `Hole::component` name the part that they belong to.
- `Zone::settings` keeps the clearance, the least width, the way pads join and the islands that the source gives to one area.
- `Component::exclude_from_position`, `Pad::function`, `Pin::description`, `SchSymbol::alternate_footprints`, `Outlines::open` and
  `SourceInfo::y_down`.
- `Board::footprint_of` takes a part off a board as a footprint, `Board::place_footprint` puts one on, and `Board::flipped_layer`
  with `Board::layer_pairs` gives the other side of a layer. `Board::plane_clearance` sizes the antipads of negative planes.
- `SchSymbol::local_to_sheet` and its inverse, `SchSymbol::stack_of` and `Schematic::instance_titles`.
- `jobs` shares work between threads; `pcb_scene3d::jobs` has the same functions. `sets::Sets` groups what is joined two by two,
  `plane2d` has distances, nearest points, boxes, areas and point tests for `[f64; 2]`, `base64` and `crc::crc32` are for files.
- `Point::distance_to_segment`, `BBox::contains`, `contains_box` and `meets`, `Polygon::rings`, `rings_mut` and `mapped`,
  `geometry::finite_angle` and `degrees_apart`, `HAlign::flipped` and `VAlign::flipped`.
- `Layer::outer_copper`, `LayerSpan::on`, `Pad::own_copper`, `copper_bbox` and `mask_polygons`, `Model3d::embedded`,
  `Board::thickness_or_default`, `nets::is_unconnected`, `plane::lacks_fill` and `schematic::UniqueNames`.
- `Shape::lines`, `Color` from text and `hex_alpha`, `fields::find`, `nets::is_ground`, `files::Folder`, and a `Tracked` that borrows
  its source.
- `rules::{NetRule, Rules}`, which were in `ecad-edit`; the old path stays.

Removed: `schematic::DEFAULT_WIRE_WIDTH`, which nothing used. A program that needs it writes 152 400 nm.

- The ratsnest takes an ellipse at most 1 µm from its curve, as it is drawn. Before, its chords were up to 9.5 µm off at a radius
  of 10 mm, and a track that ends on such an edge counted as open.
- The outline of a chamfered pad and of a scaled tiny ellipse has no segment without length any more. Area and corners are the same.
- `FlatRegion::contains_point` and `Sheet::masked` test points like `outline::point_in_polygon`. Only a point on an edge can
  change sides.

A design in JSON can leave out empty lists and most settings.

### Stack-up

| Before | Now |
| --- | --- |
| `StackIssue::error: bool` | `StackIssue::severity: Severity`, and `kind: StackIssueKind` for programs |
| `Stackup::check_change` fails with `Vec<String>` | with `Vec<StackIssue>`: show their `text` |
| More than 32 copper layers and a layer over 10 mm are errors | The format says how many layers it has: `StackupSupport::issues`. A thick layer is a warning |
| Unknown figures in the JSON of a material, a finish or the build options are refused | They are skipped, as in the rest of a design |

`Stackup::insert`, `Stackup::add_copper_pair`, `StackupSupport`, `Stackup::lost_in`, `table`, `summary`, `via_notes`,
`length_text` and `StackEntry::kind_label` in `ecad_model::stackup` are what an editor or a report needs beside the picture. Lengths
in mil have three decimals in the picture too.
`SurfaceFinish::kind` tells one finish from another.

### Nets, parts and missing connections

| Before | Now |
| --- | --- |
| `schematic_nets(&Schematic)` | `schematic_nets(&Design)`, with the rules of its format or of `Schematic::net_rules` |
| `label_targets`, `label_targets_for_format` | `label_links(&Design, instance, label)` |
| `NET_MISMATCH` | `NET_SPLIT` and `NET_JOINED`. All codes are constants in `ecad_project::codes` |
| A variant that does not exist gives the design as drawn | `Project::analyze` adds the error `UNKNOWN_VARIANT` |
| `length::is_power_net` takes `GND_SENSE` for a rail | It asks `nets::is_ground`, as the return path check does |

`Check` has `components`, `pins`, `nets` and the place in the file, a `Connection` has `from_owner` and `to_owner`, and `Project` has
`variant`, the one that was applied.

New: `NetRules` for a reader whose tool names nets in another way; `Project::bom_by` and `footprint_name`; `compare_designs` for
moved parts and changed nets; `ratsnest::copper_islands`; `length::compute_nets` for chosen nets. A reader no longer has to
fill `Board::lengths`: `Board::update_lengths` does it when somebody needs them.
`Project::not_fitted` gives the parts that a variant leaves out. `Named` with `DesignIndex::describe_board` and `describe_sheet` says
what an object is called, and `compare_footprints` compares a part with its library.

`compare_footprints` no longer overflows when coordinates are as far apart as their type allows, and no longer rounds the nearest
place of a line to 1 nm.

New: `ComponentRow::board_footprint`, the footprint that a part has on the board. `SourceInfo::board_version` is the file version
of the board where `version` is that of the schematic. A reader that fills it gets better checks.

Removed: `DesignIndex::component_of_placement` and `DesignIndex::pads_of_net`, whose maps were filled at every opening. The
part of a placement is the one in `Project::components` whose `board` is its index, and the pads of a net are those in
`Board::pads` whose `net` it is.

### Bulk edits

Curves of drawings are checked as they are drawn (`Shape::lines`), so a gap beside an ellipse or a Bézier curve can differ by less
than 0.5 µm. An ellipse whose angle is not finite is no longer overlooked. Distances of other copper differ by less than 1 nm,
and along parallel edges `Violation::at` can be another of the places that are equally near.

| Before | Now |
| --- | --- |
| `Change::AddVia` without a finish | `finish: Option<ViaFinish>` has the mask, the hole protection and the lands. `None` leaves them to the target, and JSON without it still reads. `copper` and `Snapshot::inverse` give the finish of every via, also of a plain one |
| `Reason::Blocked { violation, count }` | `Reason::Blocked { violations }`, all of them. JSON that was kept before does not read |
| `Violation::other: String` | `Obstacle`; `other.describe(&board)` gives the words. `Violation::at` is on the new or moved copper, at the nearest place |
| `ViolationKind::Hole` | `HoleToHole` and `HoleToCopper` |
| `Options::undo_on_errors: bool` | `Options::tool_check`: `ToolCheck::{TakeBack, Report, Skip}` |
| What a target cannot make is `Reason::Unusable` | `Reason::Unsupported { why }` |
| `Content::differences` and `Report::{changed_meanwhile, changed_after}` with strings | `Difference` with counts, and `Area`; `as_str()` gives the same names, and the JSON of a report is the same |
| An id that is there twice, a layer that is not there and a track on a plane are `ChangeError::Invalid` | `AmbiguousItem`, `UnknownLayer` and `PlaneLayer` |
| `BoardIds::via_parts` | `Via::component`. Vias and holes move with their part |
| `Applied::notes`, `Report::notes`, sentences | `diagnostics`, a list of `Diagnostic` |

New: `run_with`, which can be stopped before anything is written; `Report::written`, the board before the tool's own check;
`Snapshot::violations`; `Snapshot::same_design`, which compares the contents of two readings only when the boards are not equal;
`ecad_edit::fields`; `ecad_edit::file::replace`, which replaces a file of any kind safely. An id that is there twice on the current
board is a conflict, not a panic.

### Drawings and SVG

| Before | Now |
| --- | --- |
| `BoardOptions::{background, substrate}` | `BoardOptions::colors`, a `BoardColors` with every colour of a board |
| `ecad_svg::PcbOptions { view, margin, .. }`, margin in nanometres | `PcbOptions { board: BoardOptions { side, margin, .. }, .. }`, margin in millimetres |
| `board_drawing_with_drill_spans` | `board_drawing`; the owner of an item in the `holes` layer names the pad, via or hole |
| `lettering::text_ink_in(prim, mono)` | `lettering::text_ink_with(prim, &Fonts { mono, ..Fonts::default() })` |
| A hole, graphic or text of a board without a part had no owner | `Owner::Hole`, `Owner::Graphic` and `Owner::Text`. To keep them from being picked, take them out of `DrawingView::pickable` |
| `DrawLayer::grid_pitch: Option<f32>` | `DrawLayer::grid: Option<Grid>`: `Grid::new(pitch)`, with an `origin` that the lines are counted from and a `color` |
| A literal of `Item` or `SheetTheme` that names every field | `Item` has `rim`: use `Item::new`. `SheetTheme` has `page_frame` and `mark_unfitted`: use `..SheetTheme::kicad()` |

A sheet drawn in the KiCad style now follows the border, title block and colour of `Sheet::frame`.

New: `SvgOptions` writes text as shapes, in fonts of the host too, and names the object of each element.
`Fonts::fallback` sets characters that the built-in fonts lack. `symbol_drawing` and `render_symbol` draw a library symbol.
`Drawing::enclosed_in` finds what is in an area. `ecad_draw::emphasis` has the looks of a selection and of nets as plain meshes.
`ecad-draw` has a feature `serde` that writes a drawing as JSON.
`Rgba::faded` scales the opacity of a colour.

`Bounds::of`, `Bounds::around_all` and `Bounds::from` make a box from points, boxes and the box of the model, and `Bounds::corners`
gives its ring. `Prim::text` is a text with neutral values for what it does not take, `Rgba::toward` mixes two colours, and
`board::text_plate` gives the plate behind the letters of knockout text.

`ecad-field` has small helpers for what its users wrote out: `geometry::around` and `geometry::corners` for boxes,
`Transform::axes` and `Transform::of_axes`, `Grid2::outline` for what a grid covers, `Reading::and_then`, `Mapping::palette` for the
default colours, `FieldError::check_length` and `FieldError::check_above_zero`. `Level` is the plane of `cut_lines` in the
frame of a mesh, with its tolerance `cut::ON_PLANE`. `Validity` is ordered by which reason is given first.

`ecad_field::phasor::sin_cos` gives the sine and the cosine of an angle in degrees, exact at quarter turns.

Along parallel edges many places are equally near. `Drawing::gap` can now name another of them than before, so that the line of
the ruler is at the other end. The distance is the same.

Removed: `sheet::kicad_label` and `sheet::kicad_global_label`. `sheet_drawing` draws the labels.

### The 2D view

| Before | Now |
| --- | --- |
| `Binding::gesture: String` | A `Gesture { modifiers, input }`; `to_string()` has the same text |
| `DrawingView::set_gpu(bool)` and `use_gpu(ctx, bool)` | They take `GpuLayers` too. `true` is `GpuLayers::On`, as before; `GpuLayers::Auto` leaves a board with six or more copper layers to the CPU |
| A layer list with `LegendOptions::stack` sorts its rows anew in each frame | `DrawingView` keeps the order until `set_drawing` or `set_side`. After a change of `Board::stackup` or `Board::layers` give the view a new drawing |

New: `DrawingView::{fit_area, fit_to, keep_fit, gestures, look, prepare}`, `ViewEvents::box_area`, `SelectionLook::Outline`,
`legend::drawing_controls`, `legend::NavigationLegend`, and `layer_legend_with_overlays`, which lists the markers of the host
(`legend::OverlayLayer`) above the layers. Two fingers pan as well as zoom, and draw no selection box.
`DrawingView::keep_dimensions` and `restore_dimensions` carry the dimensions over to a new view of the same board.

### The lists of layers

Layers that have no one colour have no square in the list: the markers of the host, and the models in 3D.

| Before | Now |
| --- | --- |
| `ListedLayer::color: Color32` | An `Option`; `None` draws no square |
| `LayerRow::color: Color32` | An `Option`; `None` for `SceneLayer::Models` and `SceneLayer::NotFitted` |
| `OverlayLayer::new(key, name, color, shown_by_default)` | `OverlayLayer::new(key, name, shown_by_default)`, and no field `color` |

New: `legend::{shared_start, without_start, tooltip_of_cut}` and `LayerList::without_start` for names with a long start in common.

### Captures and checks

| Before | Now |
| --- | --- |
| `MAX_IMAGES`, `MAX_PIXELS`, `MAX_TOTAL_PIXELS` | `Limits`, which a host sets with `BoardRenderer::with_limits`. By default there is no limit on the number of images |
| `Frame::is_valid` also bounds the pixels in all | `Frame::fits(&limits)` does. `BoardRenderer::{layer_mask, net_map, board_mask}` take frames up to the limits of the host |
| `Error::code` is a `String` | An `ErrorCode`, which compares with `"unknown_net"` and has `as_str()`. `Error::field` is the input at fault; the message no longer names it |
| `Outcome::legend` is a sentence | A list of `LegendEntry`, a colour and its `Meaning`. Each can be written with `to_string()` |
| A part index outside the board finds nothing | The error `unknown_component` |
| `crosstalk` compares tracks | Also lines with a net, which a Gerber file has for tracks |
| A net without tracks is missing in a return path | It is in `not_checked`, in the crosstalk report too |

The return path check no longer takes a signal such as `GND_SENSE` for a ground, and takes `EARTH` for one.

Removed: `Mask::and_not`, which nothing used. `Mask::bits` are there for what `and` and `or` do not do.

`checks::Request::from_json` and `CaptureRequest::from_json` read nets, layers and parts by name.
`render_drawing_on` draws any display list on a `Frame`. `CheckColors` are the colours of the check pictures.
Without default features `ecad-raster` has no bundled fonts.
`BoardRenderer::with_options` takes the options of a board drawing.

### Model files

`pcb-scene3d` reads model files from bytes and says what is wrong with one.

| Before | Now |
| --- | --- |
| `step::parse(text)`, `parse_with_tolerance(text, mm)` | `step::read(bytes, mm)`, with `step::TOLERANCE_MM` as the usual tolerance |
| `step::parts(text) -> Option`, `step::recolor(text, ..) -> Option<String>` | From bytes, with a `ModelError` or a `RecolorError`; `recolor` gives bytes and keeps those of old alphabets |
| `vrml::parse(text)`, `loaders::parse_stl(bytes) -> Option` | `vrml::read(bytes, unit_mm)`, `parse_stl(bytes, unit_mm)`, with a `ModelError` |
| `ModelLoader::load` | A loader implements `try_load`; `load` is made from it |
| `step::Reader` with two `fn` | Two boxed closures, which can hold what they need |
| `FileLoader { roots, vars }` | More fields: make it with `new`, `confined` or `..FileLoader::default()` |
| `glb::write_glb -> Vec<u8>` | `Glb { bytes, failed }` |
| `picture::render(board, loader, views, size)` | A last argument `&PictureOptions::default()`; `Picture` has `failed` |
| `kicad::Places`, `Places::of`, `System` | `ecad_model::kicad::KicadPlaces`, which the reader of KiCad's installation fills |
| `ModelError::Damaged` for a STEP file with broken grammar | `DamagedAt { line }`; `is_damaged` is true of both |
| `edit::Report::inferred: Vec<String>` | `Vec<Inferred>`; `to_string()` gives the sentence |
| `EditError::Unsupported(String)`, `message` in `Ambiguous` and `Boundary` | `Obstacle`, and `reason` with a `Missing` or a `Mismatch`; `to_string()` gives the sentence |
| `loaders::load_bytes` | `read_bytes(..).ok()` |
| `gzip::gunzip -> Option`, `MemoryModels::load_with` | `gunzip` gives a `ModelError`; `try_load_with` |
| `StepPart::write_all`, `read_all` | `write_answer`, `read_answer`, which also carry a refusal |
| Models and STEP parts that were packed before | They have a new version. The older form is refused, so decode the file again |
| The material of STEP surfaces without a colour is named `step` with a number | It is `uncolored` (`loaders::UNCOLORED`) |
| `step::source::Surface::{Plane(frame), Other(name)}`, `Curve::Other(name)` | `Plane { frame }`, `Other { name }`. Saved files stay the same |
| `refine` with finishes by colour alone refuses a STEP file without triangles | It parses the result only, which is faster. Such a file is refused when it is shown |
| `edit::Fetched`, `Source` and the findings have a STEP face whose outline is damaged, such as an edge without its direction | The face is `Unresolved`, as it was never drawn |
| `refine` and `survey` call a gzip file inside a gzip file damaged | `ModelError::Unsupported`, as the other readers say |
| `Geometry::step` has to be plain text | It can be a compressed file too |
| `step::parts`, `refine::pieces` and `Inventory` of a few files differ from run to run | They are the same each time, also in the last digit of an angle |
| Letters outside ASCII in the names of written STEP files are `\X4\` directives | `\X2\`, which is shorter and which more programs read |
| `write_glb` writes equal materials once for each model | Once for the file |
| `picture` uses a gamma of 2.2 | The sRGB curve: dark colours are up to 6 of 255 steps darker |

New: `step::worker` reads STEP in a process that a stop or a deadline ends; `ReadOptions` for units and tolerance;
`sniff_format`; `FileLoader::confined` for boards of others; `glb::write_model` and `GlbWriter`; `picture::render_model` and
`render_bodies`, and a clear background; `Scene3dData::to_glb` and `Scene3dData::picture`; `serde` and `name` for what `edit`
and `step::source` give; `Feature` from text. All `DATA` sections of a STEP file are read.
`loaders::missing_models` lists what a board lacks before anything is loaded, `loaders::MemoryModels` loads from bytes, and
`kicad::read_models` reads the files that a board names.

`pcb_scene3d::refine` says which colours and which writing a STEP or VRML model has, with a recommendation for each,
and writes the model with the finishes and without the marks that were chosen ([REFINE.md](specs/REFINE.md)).
For a model of one colour, `pieces` lists its bodies, volumes and faces, finds them by place, direction, size or
neighbours, and `Choices::areas` gives them finishes; `picture::draw_pieces` shows them and says which one is at a pixel.
Models show metallic materials as metal.
`FINISHES` has `matte-tin`, the plating of parts that are soldered on, beside the shiny metals.

### Boards, solids and contacts

| Before | Now |
| --- | --- |
| `Mesh::layer_id()`, `mesh::layer_id(name)` | `mesh.layer.id()`. `Mesh::layer` is a field, `SceneLayer::Board` when nothing is set; `Mesh::on(layer)` sets it |
| `Mesh::requires_layer()`, `Mesh::requires()`, `mesh::requires_layer(name)` | The field `Mesh::requires` |
| A mesh of a host is on the layer that its name spells, such as `copper_top` | It is on `Mesh::layer`, whatever its name |
| `SceneLayer::id()` is a `Cow` | It is a `&'static str` |
| Both sides have the colour of `mat::FINISH` | The bottom has `mat::BOTTOM_FINISH`, a material that was added at the end |
| `analysis::{Part, Finding, Thickness, EdgeProblem}` with unnamed fields, such as `Finding::HoleSpan(3)` | Named fields, such as `Finding::HoleSpan { hole: 3 }` |
| `AnalysisSnapshot::SCHEMA` 1 | 2. A snapshot of an analysis from before is refused: make it again from the board |
| `ecad_egui::contact::class_name(class)` | `class.to_string()`; `Class::name` is the name for files |
| `ContactFilter::list` gives indices into the pairs of a report | It gives the pairs |
| `pairs` of a report sorted by the host | `Report::worst_first` |
| A point exactly on an edge of a solid or of an area of copper is on one side by rounding | It can be on the other one: the side that `ecad_model::plane2d::ring_contains` gives |
| A literal of `mesh::Mesh` | It has `pin`, the pin of the part that the mesh belongs to, with `layer` and `requires` |

New:

- **Contacts**: `Assembly::{set_group, set_scope}` leave out pairs, and `Report::is_left_out` tells which. `serde` covers what is in
  `contact`.
- **Names that stay**: `Role`, `Severity`, `Finding`, `Class` and `Reason` have `name()`, which is also their
  name in JSON, and all but `Finding` are written as words for people. `Class::WORST_FIRST` is their order.
- **Long work**: `analysis::build_while` can be stopped and tells how far it is. `jobs::with_limit` bounds the
  threads of what is called in it.
- **Solids**: `Solid::{area, area_in}`, `Finding::{origins, layer}` and `Analysis::scene_with`, which takes the
  colours of the host.

### Scenes

| Before | Now |
| --- | --- |
| `Scene3dData::from_meshes` takes the layer of a mesh from its name | Every mesh is on `SceneLayer::Models` with `Surface::Model`; `layer_id()` is `None` and `model_triangle_count` counts them |
| `SceneState` without looks of instances | It has `instances`, and `Scene3dView::restore` puts them back |
| `GpuMemory::scene` counts a mesh that two views share once | Each view counts it. `Uploads::geometry` counts it for the view that uploaded it |
| A literal of `CpuMesh` | It has `pin`, as `mesh::Mesh` has |
| `Scene3dData::component_batches` with `ComponentBatches`, and `Scene3dData::load_components` | `ModelStream`: with 0 threads each `poll()` loads the models of at most one component, in the thread of the host |
| A mesh without points makes the box of its component, the scene or a grid of a `Sampler` endless | It is left out of them |
| The fields of a 2D or a section view upload the copper that a 3D view has on the GPU | They share it, so `Uploads::geometry` of a 3D view leaves out what such a view had uploaded before |
| `ModelStream::update(&mut view)` | `view.load_from(&mut stream)`. `ModelStream` is in `ecad-scene`; without a view, `poll()` gives the scene with what was loaded |
| The decoder of `Scene3dData::load_components_parallel` returns `Option<LoadedModel>` | `Result<M, ModelError>` with a `LoadedModel` or a `PreparedModel`: `.ok_or(ModelError::Unsupported)` for a decoder that knows no reason. `Scene3dData::missing_models` has the reason |
| `Scene3dData::append` and `assembled` give a `FieldError` | They give an `AssemblyError`: `Range`, or `InstanceTaken` for a number that is 0 or has an instance already |
| `Scene3dEvents::pointer` of a scene without a board of its own is a place on no board | It is `None`; `Scene3dView::board_point_of(instance, pos)` gives the place on each board |
| `Scene3dData::revision` and `generation` begin at 1 | They begin at a random number in each process. `with_revision` sets one of the host |

New:

- `Scene3dData::snapshot` and `pcb_scene3d::analysis::Analysis::snapshot` give a scene and the solids of a board as plain data
  that can be saved and restored where the board and its models are not. The feature `serde` writes and reads both.
- **Without a window** (`ecad-scene`): `OrbitCamera::{eye, direction, basis, fit_aspect, fit_points}`, `ray_box` and
  `Scene3dData::{instance_bounds, instance_own_bounds, instance_transform, instance_pivot, settled_pose}` give the geometry of
  a scene. `Raycaster::pick` finds what a ray meets, `ModelStream` loads models beside any window, and
  `Scene3dData::from_model` makes a scene of one model file. `to_board_of`, `from_board_of` and `instance_board` give the
  coordinates of each board of an assembly.
- `pcb_scene3d::build_components` places the components of a board without a mesh of the board, and
  `Scene3dData::with_components` puts them on a scene that is there, which keeps the meshes of its board.
- `Surface::is_laminate` tells the body of a board, rigid or flexible. `pcb_scene3d::levels` has the usual thicknesses of copper,
  finish, mask and paste.
- **Contacts**: `contact::clearances` and `contact::bodies_of` check a scene, `contact::ClearanceChecker` checks one again after
  each move, and `Clearances::body` names the bodies of a pair.
- **JSON**: `serde` covers `Clip`, `ReviewState`, `GeometryRevision` and what the sections below name. `Clearances` are written only.

### Clicks and hovering

| Before | Now |
| --- | --- |
| `Scene3dEvents::clicked: Option<Option<usize>>` | `Option<Option<Hit>>`; the component is `hit.component` |
| `Scene3dEvents::{hovered, double_clicked}: Option<usize>` | `Option<Hit>` |
| `SceneContext::component: Option<usize>` | `SceneContext::hit: Option<Hit>` |
| `clicked == Some(None)` for a click on a body that is no component | `Some(Some(hit))` with `hit.component == None`; `Some(None)` is empty space only |
| `Scene3dEvents::response` has clicks on the view cube | It has no hover and no click where the cube has the pointer, and no hover while the camera turns |

`hovered` and `double_clicked` are `Some` for the board and for the body of a part too, where they were `None`
before. A program that only asks `is_some()` or uses `and` compiles as it did: let it ask for `hit.component`.

A `Hit` has the mesh with its instance, the triangle, the component, the place in the scene and whether it is a cut face.
`Features::face_at` gives the face there.

```rust
use ecad_egui::Scene3dEvents;

/// The instance and the component that were clicked, and where.
fn clicked(events: &Scene3dEvents) -> Option<(u32, Option<usize>, [f64; 3])> {
    let hit = events.clicked??;
    Some((hit.mesh.instance, hit.component, hit.world))
}
```

### What the views draw

- An edge of the box around the selected instance, and a side of the frame of a plane, that go past the eye are drawn as far
  as they are in front. The whole edge was missing before.
- The label of a `SetupMarker` has the see-through ground of all other labels.
- `TraceWork` asks for a frame when its job fails, so that `poll` ends it. `is_running` could stay true before.
- `figure_list` writes `0` for a number below zero that rounds to nothing, in place of `-0`.
- An antipad of a negative plane is cleared by the rule of fills in captures and masks too, as in the views.

### Sections and the handles of a plane

| Before | Now |
| --- | --- |
| `Scene3dView::plane_handle: Option<Plane>` | `Option<PlaneHandle>`: `PlaneHandle::new(plane)`, or `PlaneHandle::turning(plane)` with handles that turn it |
| `Scene3dView::plane_turns` | `PlaneHandle::turns` |
| `Scene3dEvents::plane_dragged: Option<PlaneDrag>` in each frame of a drag | `Scene3dEvents::plane: Vec<PlaneEvent>`: `Began`, `Previewed { plane, reach }` when the plane changes, then `Committed { from, to }` or `Cancelled { plane }` |
| `SectionPlane::follow(&PlaneDrag, heights: &[LayerHeight])` | `follow(&PlaneEvent, heights: &[f64])`, for every event |
| `LayerHeight::label` | `LayerHeight::{of, instance}`; `to_string()` is the text |
| `layer_heights` gives a middle for a body that is no board | It lists boards only |
| `section_controls(ui, section, scene)` | `section_controls(ui, section, scene, unit)` |

`PlaneHandle::snap` has the steps of a drag. Escape cancels one.

```rust
use ecad_egui::section::layer_heights;
use ecad_egui::{PlaneEvent, PlaneHandle, Scene3dView, SectionPlane};

fn section_of(ui: &mut egui::Ui, view: &mut Scene3dView, section: &mut SectionPlane) {
    view.plane_handle = section.plane().ok().map(PlaneHandle::turning);
    let events = view.show(ui, &Default::default());
    let heights: Vec<f64> = layer_heights(view.data()).iter().map(|h| h.z).collect();
    for event in &events.plane {
        section.follow(event, &heights);
        if let PlaneEvent::Committed { from, .. } = event {
            // One step of the undo history: `from` is the plane before.
            let _before = SectionPlane::of(from);
        }
    }
}
```

`AxisSection` is a section by the numbers that a person types: across an axis, with two angles from there. It takes the
same events with `follow` and keeps the numbers that it was given.

New: `SectionTool` holds the section of a view with its switch, its handles and what a drag does, and
`Scene3dView::set_section` shows it. `SectionView` has a navigation, a unit and a look. `SectionPlane::through_middle` begins a
section, and `section::cut_scene` cuts everything in a scene for a drawing. `serde` covers `SectionPlane` and `AxisSection`.

### The 3D view

| Before | Now |
| --- | --- |
| `AssemblySettings::unit`, `MeasureSettings::unit` | `Scene3dView::unit`, also for the scale bar |
| `Scene3dView::view_cube: bool` | `Option<ViewCube>`: `Some(ViewCube::default())` for `true` |
| The cube in every view | Not in one that is less than `ViewCube::least_view` wide or high, 200 points at first |
| `Scene3dView::view_cube_room(rect) -> Rect` | `view.view_cube_room(rect) -> Option<Rect>` |
| `CubePlace = [i8; 3]` | `CubePlace::new(x, y, z) -> Option<CubePlace>`, or `CubePlace::{TOP, BOTTOM, FRONT, BACK, RIGHT, LEFT}` |
| `OrbitCamera::{orbit, pan}` take an `egui::Vec2` | They take what goes into `[f32; 2]`, which an `egui::Vec2` does. `x.into()` as the argument needs a type |
| A literal of `Overlay3d` | It has `ink`, and `instance` for the board that the marker is on; `..Overlay3d::new(…)` fills both |
| `ViewWord: Eq` | `PartialEq`, for words with a number |

`Scene3dView::unavailable` is true with a renderer other than `glow` too, and the view says so. A test that
runs egui without painting calls `run_unpainted(&ctx)` once, or the view takes it for such a renderer.

New: `Scene3dView::look` has the colours, sizes and words of the cube, the handles, the picks and the dimensions,
and `Scene3dView::set_instance_look` hides or fades an instance without another scene. `InstanceLook::shows` tells
without a view what is left to be seen.

```rust
use ecad_egui::assembly::LengthUnit;
use ecad_egui::{InstanceLook, Scene3dLook, Scene3dView, ViewCube};

fn set_up(view: &mut Scene3dView) {
    view.background = egui::Color32::WHITE;
    view.look = Scene3dLook::light();
    view.look.handle_scale = 1.25;
    view.unit = LengthUnit::Inch;
    view.view_cube = Some(ViewCube::default());
    // Instance 2 is seen through and does not take the pointer.
    let faded = InstanceLook { opacity: 0.3, pickable: false, ..InstanceLook::default() };
    view.set_instance_look(2, faded);
}
```

New too: `Scene3dView::show_nets` highlights nets, `set_instance_visible` hides one instance and keeps the rest of its look, and
`Scene3dLook::selected` colours what is selected. `glide_to`, `settled_camera`, `is_turning` and `turn_seconds` are for turns of
the camera. `why_no_handles`, `plane_handle_position`, `ray`, `adopt_features`, `scene_controls` and `scene_legend_with_overlays`.

`translate(ctx, words)` puts the words of the host in the lists, buttons, panels and titles beside the 2D and the 3D view.

### Placing and aligning

| Before | Now |
| --- | --- |
| `Scene3dView::begin_align()` | `set_aligning(true)`. It ends a drag instead of answering `Busy` |
| `apply_align()` ends the mode | The mode stays on; `set_aligning(false)` ends it, told as `AssemblyEvent::AlignEnded` |
| `cancel_gesture()` ends the mode | It drops the picks and the mode stays on; `set_aligning(false)` ends it, and so does Escape with nothing picked |
| `align_state(&mut self)` | `align_state(&self)` |
| `AlignState::{instance, from, source}` | `state.moving()`, which gives `Option<MovingPick { instance, from, source }>` |
| `AlignState::{target, step}` | `state.target()`, `state.step()` |
| `AlignState::proposal: Option<Pose>` | `AlignPicks::Both { result, .. }` in `AlignState::picks`; `result` has the reason when there is no pose |
| `Alignment { offset, reversed }` | `Alignment::new(relation)` or `default()`, then `with_offset` and `with_reversed` |
| `set_alignment` gives an error for options without a result | It gives `Ok`, and the reason is in `AlignPicks::Both` |
| `Shape::fits(&other)` | `Relation::Auto.between(&source, &target)`; `Shape::relations` lists all that two shapes can have |
| `eligible_features` with assembly editing off gives `Incomplete` | It gives `Off` |
| `AssemblyEvent::Selected(None)` when a new scene lacks the selected instance | `AssemblyEvent::SelectionGone(instance)` |
| `Scene3dView::set_pivot` is kept by the view | It is written into the scene shown (`Scene3dData::set_instance_pivot`). A scene made anew has its own pivots. It works without assembly editing, and instance 0 gives `Fixed` |
| `set_assembly_editing(false)` forgets the pivots | They stay |
| `set_data` cancels a drag | The drag goes on when its instance has the same revision and is where the drag began or was shown |
| `set_instance_pose` accepts any finite position | From 1e18 mm on it gives `Range` |
| No way to place a locked instance | `restore_instance_pose` does, for undo and for documents |

`feature_at` can answer `AssemblyError::Pending` for a large part, for some frames.

```rust
use ecad_egui::assembly::{AlignPicks, Alignment, AssemblyError, FeatureId, Pose, Relation};
use ecad_egui::Scene3dView;

/// Puts the part of `source` 0.2 mm in front of `target`.
fn mate(view: &mut Scene3dView, source: FeatureId, target: FeatureId) -> Result<Pose, AssemblyError> {
    view.set_assembly_editing(true);
    view.set_aligning(true)?;
    view.align_pick(source)?;
    view.align_pick(target)?;
    view.set_alignment(Alignment::new(Relation::Mate).with_offset(0.2))?;
    if let Some(AlignPicks::Both { result: Err(why), .. }) = view.align_state().map(|s| s.picks) {
        view.set_aligning(false)?;
        return Err(why);
    }
    let pose = view.apply_align()?;
    view.set_aligning(false)?;
    Ok(pose)
}
```

New: `assembly::{AlignSession, AlignStage}` are the steps of the tool without a window.
`assembly::expression` reads typed lengths and angles. `Shape::{name, middle, axis, normal, radius}`. `MeshId` and `FeatureId` are written
as text and read back, and `FeatureId::rebound` finds the same in a scene that was built again, as long as `Features::VERSION` is the
same. `serde` covers `Shape`, `Feature`, `SuppliedFeature`, `AssemblyError`, and the settings, states and events of assembly editing.

The matrix of a `Pose` can differ from before in the 16th digit where an angle is no quarter turn. Saved poses are angles and stay.

### Measuring

| Before | Now |
| --- | --- |
| `set_measuring(true)` leaves align mode on | One tool is on at a time: turning one on ends the other and the drag of a handle, with its events |
| `set_measuring(false)` tells nothing | `MeasureEvent::Cancelled` if there were picks, then `MeasureEvent::Ended` |
| `Measurement::witnesses` (field) | `witnesses()`, or `Measurement::detail` with a name for each point |
| `Measurement::components` (field) | `components()` |
| `Measurement::touches` | `is_touching()` |
| `Measurement::centers: Option<Box<Measurement>>` | `round() -> Option<&RoundLength>`, whose `kind` says between what |
| `Measurement::centers_text(unit)` | `measurement.round().map(\|r\| r.text(unit))`, in other words |
| `MeasureState::prompt: &'static str` | A `MeasurePrompt`; `to_string()` has it in English |
| `MeasureEvent::Picked` for a face that is taken out | `MeasureEvent::Dropped(subject)` |
| `MeasureEvent::Measured` with the last pick | It can come some frames later. `MeasureState::is_pending` says so, and `Annotation::result` is `Err(MeasureError::Pending)` meanwhile |
| `subject_at` always knows | It can answer `Err(MeasureError::Pending)` for a large part |
| Escape in a text field drops the picks | They stay |

```rust
use ecad_egui::assembly::LengthUnit;
use ecad_egui::measure::{Detail, MeasureEvent, Quantity};
use ecad_egui::{Scene3dEvents, Scene3dView};

fn clearance_tool(view: &mut Scene3dView) {
    view.measure.quantity = Quantity::Clearance;
    view.unit = LengthUnit::Mm;
    view.set_measuring(true);
}

fn lines(events: &Scene3dEvents, unit: LengthUnit) -> Vec<String> {
    let mut lines = Vec::new();
    for event in &events.measure {
        let MeasureEvent::Measured { measurement, .. } = event else {
            continue;
        };
        lines.push(measurement.text(unit));
        lines.extend(measurement.round().map(|round| round.text(unit)));
        if let Detail::Length { from, to, .. } = &measurement.detail {
            lines.push(format!("from {from:?} to {to:?}"));
        }
    }
    lines
}
```

New: `measure::{MeasureSession, MeasureStage, Annotations}` are the steps of the tool without a window; `MeasureSession` has
`hover`, `click` and `picture` for a view of the host, with `Quantity::COMMON` and `PickFilter::ALL` for its lists.
`Scene3dView::restore_annotation` puts back a saved `Annotation::query`, also while a part of it is missing, and
`rebind_annotations` says that a part that was loaded again has the saved geometry; without a view these are
`Annotations::restore` and `Annotations::rebind`. `serde` covers `Query` and `Annotation`.

### Fields and materials

| Before | Now |
| --- | --- |
| `grid::MAX_SIDE` | A `Grid2` has any side, and at most `volume::MAX_SAMPLES` samples in all |
| Four palettes | `Palette::Custom` has the colours of the host, so a `match` needs an arm for it |
| `gap_list(ui, gaps)`, `profile_plot(ui, profile, like, size)` | `gap_list(ui, gaps, unit)`, `profile_plot(ui, profile, like, unit, size)`, with a `LengthUnit` |
| `Material::color: Option<Color32>` | `Option<[u8; 3]>`, opaque sRGB |

New: with the feature `serde`, `ecad-field` writes and reads samples, grids, planes, colour scales and results, and `ecad-scene`
a `MaterialMap` and a `RegionId`. `ecad_scene::field` has the layers, planes, hot spots, gaps, profiles and `Difference`, and
`ecad_scene::material` has `MaterialMap` and its check; `ecad-egui` has the same types under their old paths.
`ContactPatch::{places, with_places}` are for a format of the host. `FrameSequence::advance` plays on a clock of the host.
