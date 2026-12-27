# Component model files

How `pcb-scene3d` finds and reads component models. Where a model sits is in PV-CONV-3, and how one is
repaired in [MODEL-EDIT.md](MODEL-EDIT.md).

Sources: `crates/pcb-scene3d/src/{loaders,kicad,step,vrml,gzip}.rs`. Tests:
`crates/pcb-scene3d/tests/{step,step_parts,step_cones,robustness,kicad_models}.rs` and the test modules in those files.

| Format | Support | Units |
| --- | --- | --- |
| STEP (`.step`, `.stp`) | feature `step` | from the file |
| VRML 2.0 (`.wrl`, `.vrml`) | yes | 1 unit = 2.54 mm |
| STL, binary and ASCII | yes | millimetres |
| Gzip of STEP and VRML (`.stpz`, `.wrz`) | yes | as above |
| VRML 1.0, OBJ | no | |
| glTF, GLB | written only ([SCENE.md](SCENE.md)) | |

## PV-MOD-1 Loaders

- **1.1** `ModelLoader::load` returns triangles with materials, or `None` when the model cannot be
  used. The scene then shows the placeholder. A loader of your own can add formats.
- **1.2** `NoModels` loads nothing. `FileLoader` reads files. `load_bytes` reads bytes of a known format.
- **1.3** Each distinct file or embedded model is loaded once, however often it is placed.
- **1.4** `ModelLoader::try_load` and `read_bytes` do the same and give the reason, a `ModelError`, when
  there is no model: not found, not supported, damaged, without a surface, or over a limit, which it
  names. Of several files tried, the reason is the first one's.
- **1.5** `EmbeddedModels` loads embedded files only, so a board cannot name a file on the computer.
- **1.6** `MemoryModels` loads files that are in memory, by their path (PV-V3D-2.4). It needs neither a disk nor a
  viewer.

## PV-MOD-2 Finding files

- **2.1** `FileLoader` resolves relative paths against its `roots`, in order.
- **2.2** `${NAME}` and `$(NAME)` are replaced from `vars`, then from the environment. An unknown name
  stays as text.
- **2.3** A missing `KIPRJMOD` is the first root, applied once even when the root is relative.
  A missing `KISYS3DMOD` or `KICAD<n>_3DMODEL_DIR` is the newest
  `KICAD<n>_3DMODEL_DIR` that is set.
- **2.4** When the named file is missing or cannot be read, files of the same name with the extensions
  `step`, `stp`, `wrl`, `vrml`, `stl`, `stpz` and `wrz` are tried, in this order, in lower and upper
  case.
- **2.5** `missing_models` lists the files that a scene of a board needs and that are not there, with the component
  that names each. It looks at the models that `build_scene` places with the same options. `FileLoader::has`
  and `MemoryModels::has` tell whether a file is there. Nothing is decoded.

## PV-MOD-3 STEP

- **3.1** Solids and shells are cut into triangles within 0.01 mm. Length units in the file are
  converted to millimetres. A unit named inch, foot or mil has its usual size, any other one the
  factor the file gives.
- **3.2** Colours come from `STYLED_ITEM`, per face. A face without a colour is grey, and its material has the
  name `uncolored`. A `COLOUR_RGB` with the name of a finish shines as that does ([REFINE.md](REFINE.md)).
- **3.3** Assemblies are placed, nested ones too, by representation relationships and by `MAPPED_ITEM`.
  All instances of a part are shown. A `MAPPED_ITEM` whose target is a
  `CARTESIAN_TRANSFORMATION_OPERATOR_3D` is not read. The wall of a void has the place and the colour
  of its solid, and belongs to the same part.
- **3.4** `step::parts` lists the parts of a file with their names and colours. Names are decoded from
  the control directives of ISO 10303-21. `step::recolor` changes colours, clamped to 0..=1. It gives
  `None` for a colour that is not finite and for a part without faces.
- **3.5** Faces the geometry library cannot cut are left out, and only these: the other faces of the
  shell keep their outlines and colours. When nothing remains the model is not loaded. The findings of
  PV-REPAIR-2.2 name such faces.
- **3.6** The text may start with a byte order mark, blank lines and comments. Empty lists and binary
  literals read as a value that is not given.
- **3.7** The length of a `DIRECTION` has no meaning. The default reference direction of a placement is
  X, or Y when its axis is X.
- **3.8** Edges run along lines, conics, polylines and B-splines, also inside a `TRIMMED_CURVE`,
  `SURFACE_CURVE`, `SEAM_CURVE` or `INTERSECTION_CURVE`. The spatial curve is used. An edge that names
  only a `PCURVE` does not convert (3.5). The parts of a complex spline may stand in any order.
- **3.9** Faces lie on planes, spheres, cylinders, cones, tori, B-spline surfaces, and curves of 3.8 that are
  extruded or turned about an axis.
- **3.10** A conical face that is bounded by one circle, or by edges that meet in the tip, ends at the tip,
  whichever way its axis points and wherever on the cone its surface is given. A `VERTEX_LOOP` at the tip
  changes nothing.

## PV-MOD-4 VRML

- **4.1** `IndexedFaceSet` shapes are read, with transforms, `DEF` and `USE`, and `Color`, `Normal`,
  `ccw` and `creaseAngle`. Other geometry nodes are skipped.
- **4.2** Colour, transparency and shininess come from the `Material` node. One that `DEF` names like a finish
  shines as that does ([REFINE.md](REFINE.md)). Shapes that differ in one of
  them keep their own materials.
- **4.3** A line ends at a line feed, a carriage return or both.

## PV-MOD-5 STL

- **5.1** The file has no colour; the model is grey.
- **5.2** ASCII files read in upper and lower case and with any white space between the words. A file that
  starts with `solid` but holds no triangle in its text is read as a binary one.

## PV-MOD-6 Damaged files

- **6.1** A damaged or hostile file gives no model, never a panic. The limits are in
  [LIMITS.md](LIMITS.md); a file that needs more is refused whole, and 1.4 says so.
- **6.2** A model with a coordinate that is not finite is not used.

## PV-MOD-7 Decoded models

- **7.1** `LoadedModel::write_to` writes a decoded model in a compact binary form and `read_from` reads
  the same model back, on any machine. The form starts with its version.
- **7.2** `read_from` takes at most the bytes it is allowed. It refuses another version, a cut message and
  a model that breaks a rule of `LoadedModel::validate`: materials and vertices that exist, one normal
  per position, whole triangles, finite numbers.
- **7.3** `StepPart::write_all` and `read_all` do the same for the parts of a STEP file.
- **7.4** After `step::set_reader`, `read_bytes`, the loaders and `step::parts` get every STEP file from that reader.
  A file it refuses is refused with its reason. The first reader stays.

## PV-MOD-8 Files of a KiCad board

The module `kicad` (feature `kicad`) finds files for hosts that hold a project in memory or limit what a
board may read. It needs no file system for the files of the project.

- **8.1** `ModelResolver::resolve` gives the files that can stand for a path of the board, best first: the
  named file, then the other formats of 2.4, each in the project before the library. Each has the path
  of the board with the extension of the file found.
- **8.2** In the project a file is found from the board's folder, from the top folder, or by the end of its
  path when only one fits. A path that leaves the top folder finds nothing. Text variables of the
  project are replaced first and never name a folder of the disk.
- **8.3** `KISYS3DMOD` and each `KICAD<n>_3DMODEL_DIR` stand for the library of version n and, for a file it
  does not have, for the other installed versions, newest first. A folder set in KiCad comes first, then
  the environment. No other variable of the environment is read.
- **8.4** A path variable set in KiCad is read from the settings of `ModelLibrary::version`, or else of the
  newest version that has it. Relative and network paths are left out.
- **8.5** A library gives only model files that lie in its folder, also when a link points elsewhere.
- **8.6** `Places` holds the folders and variables that are looked at. `Places::of` gives the usual ones of
  Windows, macOS and Linux for an environment.
- **8.7** `read_models` reads the files of a board. For each path it asks the host for the places of 8.1 in their
  order until one can be read, and gives the bytes under the name by which `MemoryModels` finds them.
