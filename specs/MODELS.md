# Component model files

How `pcb-scene3d` finds and reads component models. Where a model sits is in PV-CONV-3.

Sources: `crates/pcb-scene3d/src/{loaders,step,vrml,gzip}.rs`. Tests:
`crates/pcb-scene3d/tests/{step,step_parts,robustness}.rs` and the test modules in those files.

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

## PV-MOD-3 STEP

- **3.1** Solids and shells are cut into triangles within 0.01 mm. Length units in the file are
  converted to millimetres. A unit named inch, foot or mil has its usual size, any other one the
  factor the file gives.
- **3.2** Colours come from `STYLED_ITEM`, per face. A face without a colour is grey.
- **3.3** Assemblies are placed, nested ones too, by representation relationships and by `MAPPED_ITEM`.
  All instances of a part are shown. A `MAPPED_ITEM` whose target is a
  `CARTESIAN_TRANSFORMATION_OPERATOR_3D` is not read. The wall of a void has the place and the colour
  of its solid, and belongs to the same part.
- **3.4** `step::parts` lists the parts of a file with their names and colours. Names are decoded from
  the control directives of ISO 10303-21. `step::recolor` changes colours, clamped to 0..=1. It gives
  `None` for a colour that is not finite and for a part without faces.
- **3.5** Faces the geometry library cannot cut are left out, and only these: the other faces of the
  shell keep their outlines and colours. When nothing remains the model is not loaded.
- **3.6** The text may start with a byte order mark, blank lines and comments. Empty lists and binary
  literals read as a value that is not given.
- **3.7** The length of a `DIRECTION` has no meaning. The default reference direction of a placement is
  X, or Y when its axis is X.
- **3.8** Edges run along lines, conics, polylines and B-splines, also inside a `TRIMMED_CURVE`,
  `SURFACE_CURVE`, `SEAM_CURVE` or `INTERSECTION_CURVE`. The spatial curve is used where there is one.

## PV-MOD-4 VRML

- **4.1** `IndexedFaceSet` shapes are read, with transforms, `DEF` and `USE`, and `Color`, `Normal`,
  `ccw` and `creaseAngle`. Other geometry nodes are skipped.
- **4.2** Colour, transparency and shininess come from the `Material` node. Shapes that differ in one of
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
