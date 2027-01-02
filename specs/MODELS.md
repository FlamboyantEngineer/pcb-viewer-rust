# Component model files

How `pcb-scene3d` finds and reads component models. Where a model sits is in PV-CONV-3, and how one is
repaired in [MODEL-EDIT.md](MODEL-EDIT.md).

Sources: `crates/pcb-scene3d/src/{loaders,kicad,step,iges,vrml,archive,gzip}.rs`. Tests:
`crates/pcb-scene3d/tests/{step,step_parts,step_cones,step_tessellated,step_archives,step_worker,robustness,loader_options,kicad_models}.rs` and the test modules in those files.

| Format | Support | Units |
| --- | --- | --- |
| STEP: AP203, AP214 and AP242 (`.step`, `.stp`, `.p21`) | feature `step` | from the file |
| Compressed STEP (`.stpz`, `.stepz`, `.stp.gz`), ZIP or gzip | feature `step`, written too (PV-MOD-9) | as above |
| STEP assemblies of several files (`.stpa`) | feature `step` (PV-MOD-9) | as above |
| IGES (`.igs`, `.iges`) | feature `step`, through STEP ([IGES.md](IGES.md)) | from the file |
| VRML 2.0 (`.wrl`, `.vrml`) | yes | 1 unit = 2.54 mm, or as chosen (1.7) |
| STL, binary and ASCII | yes | millimetres, or as chosen (1.7) |
| Compressed VRML (`.wrz`) | yes | as above |
| AP242 in XML (`.stpx`, `.stpxz`), STEP in HDF5 | no: the XML has products and places, and names files for the shapes | |
| VRML 1.0, OBJ | no | |
| glTF, GLB | written only ([SCENE.md](SCENE.md)) | |

## PV-MOD-1 Loaders

- **1.1** `ModelLoader::try_load` returns triangles with materials, or why the model cannot be
  used. The scene then shows the placeholder. A loader of your own can add formats. `load` is the same without the reason.
- **1.2** `NoModels` loads nothing. `FileLoader` reads files. `read_bytes` reads bytes.
- **1.3** Each distinct file or embedded model is loaded once, however often it is placed.
- **1.4** The reason that `try_load` and `read_bytes` give is a `ModelError`: not found, not supported, damaged,
  without a surface, or over a limit, which it names. `step::read`, `vrml::read` and `parse_stl` give one too. Of several files tried, the reason is the first one's.
- **1.5** `EmbeddedModels` loads embedded files only, so a board cannot name a file on the computer.
- **1.6** `MemoryModels` loads files that are in memory, by their path (PV-V3D-2.4). It needs neither a disk nor a
  viewer.
- **1.7** `ReadOptions` has what a file does not say: the unit of VRML and STL, and how far the chords of a STEP curve may be
  off it. `read_bytes_with` and `FileLoader::options` take them. A coarser tolerance gives fewer triangles.
- **1.8** A file of an unknown format is told by its contents (`sniff_format`): the first words of STEP, VRML and ASCII
  STL, inside a container of PV-MOD-9 too, the first line of IGES, and the length of a binary STL.

## PV-MOD-2 Finding files

- **2.1** `FileLoader` resolves relative paths against its `roots`, in order.
- **2.2** `${NAME}` and `$(NAME)` are replaced from `vars`, then from the environment. An unknown name
  stays as text.
- **2.3** A missing `KIPRJMOD` is the first root, applied once even when the root is relative.
  A missing `KISYS3DMOD` or `KICAD<n>_3DMODEL_DIR` is the newest
  `KICAD<n>_3DMODEL_DIR` that is set.
- **2.4** When the named file is missing or cannot be read, files of the same name with the extensions
  `step`, `stp`, `wrl`, `vrml`, `stl`, `stpz`, `wrz`, `igs`, `iges`, `stepz`, `p21` and `stpa` are tried, in this order,
  in lower and upper case.
- **2.5** `missing_models` lists the files that a scene of a board needs and that are not there, with the component
  that names each. It looks at the models that `build_scene` places with the same options. `FileLoader::has`
  and `MemoryModels::has` tell whether a file is there. Nothing is decoded.
- **2.6** `FileLoader::confined` is for boards of others: it reads only files that really lie in its root, also when a path is
  absolute, leaves the root or goes through a link, and does not look at the environment. `only_roots` and `environment` choose
  each of the two.

## PV-MOD-3 STEP

- **3.1** Solids and shells are cut into triangles within 0.01 mm. Length units in the file are
  converted to millimetres. A unit named inch, foot or mil has its usual size, any other one the
  factor the file gives.
- **3.2** Colours come from `STYLED_ITEM`, per face. A face without a colour is grey, and its material has the
  name `uncolored`. A `COLOUR_RGB` with the name of a finish shines as that does ([REFINE.md](REFINE.md)).
- **3.3** Assemblies are placed, nested ones too, by representation relationships and by `MAPPED_ITEM`.
  All instances of a part are shown. Where a product has several shapes, such as one for each body, the place of one is
  that of all. A `MAPPED_ITEM` whose target is a
  `CARTESIAN_TRANSFORMATION_OPERATOR_3D` is not read. The wall of a void has the place and the colour
  of its solid, and belongs to the same part.
- **3.4** `step::parts` lists the parts of a file with their names and colours, the same ones each time. Names are decoded from
  the control directives of ISO 10303-21. `step::recolor` changes colours, clamped to 0..=1. It refuses
  a colour that is not finite, a part without faces, a file without a shape, and one in which two entities have the same number,
  and says which it was.
- **3.5** Faces the geometry library cannot cut are left out, and only these: the other faces of the
  shell keep their outlines and colours. When nothing remains the model is not loaded. The findings of
  PV-REPAIR-2.2 name such faces. A face that a shell names twice is there once.
- **3.6** The text may start with a byte order mark, blank lines and comments. Empty lists and binary
  literals read as a value that is not given.
- **3.7** The length of a `DIRECTION` has no meaning. The default reference direction of a placement is
  X, or Y when its axis is X.
- **3.8** Edges run along lines, conics, polylines and B-splines, also inside a `TRIMMED_CURVE`,
  `SURFACE_CURVE`, `SEAM_CURVE` or `INTERSECTION_CURVE`. The spatial curve is used. An edge that names
  only a `PCURVE` does not convert (3.5). The parts of a complex spline may stand in any order. An edge takes the part of
  its spline or polyline that lies between its vertices, also against the direction of the curve and through the start of
  a closed one. Where a curve misses its vertices by less than the chord tolerance, the edge still ends in them.
  A vertex that is off its curve ends the edge next to it when the curve goes on a hundred times as far past it.
- **3.9** Faces lie on planes, spheres, cylinders, cones, tori, B-spline surfaces, and curves of 3.8 that are
  extruded or turned about an axis. A face keeps the area and the box that its outline gives it: when edges meet in
  the pole of a sphere or on the axis of a turned curve, when a seam is its only outline, when a closed spline surface
  starts again at its seam, when a turned arc is far larger than the face, and when one end of a spline surface is next
  to nothing wide. No triangle goes through the inside of a cylinder, cone, extruded curve or
  spline surface that is lines between two curves, such as a thread.
  A straight line, a parabola and a hyperbola have no end, so a face can be anywhere along one that is swept,
  whatever the length of its `VECTOR`.
- **3.10** A conical face that is bounded by one circle, or by edges that meet in the tip, ends at the tip,
  whichever way its axis points and wherever on the cone its surface is given. A `VERTEX_LOOP` at the tip
  changes nothing.
  A turned line that meets its axis is such a cone, or a disc when it is square to the axis.
- **3.11** A file may have several `DATA` sections. All are read as one, and what `step::recolor` adds goes into the last.
- **3.12** All of the reader takes bytes, compressed ones too; `step::recolor` gives a file that is not compressed. A file that is not UTF-8 is read as ISO 8859-1, and `step::recolor` keeps every byte
  that it does not change.
- **3.13** `FACE_SURFACE`, the general form of `ADVANCED_FACE`, is a face of its part like that one.
- **3.14** The exponent of a number may be a small `e`, which some writers use though the standard has only `E`.
  Nor does a number need a digit before its point (`.5`), or a point before its exponent (`1E-05`).
- **3.15** A body that an AP242 file has as triangles alone is read too: `TESSELLATED_SOLID`, `TESSELLATED_SHELL` and
  `TESSELLATED_GEOMETRIC_SET` with `TRIANGULATED_FACE`, `TRIANGULATED_SURFACE_SET` and the `COMPLEX_` forms with strips and
  fans, also within a `REPOSITIONED_TESSELLATED_ITEM`. It has its place, name and colours like any other body. Only points
  its triangles use belong to each face, even when a whole assembly shares a coordinate list. A triangle
  runs the way the file has it; some writers turn those of reversed faces inwards, which does not show in the
  view. `CUBIC_BEZIER_TRIANGULATED_FACE` is not read.
- **3.16** Triangles of a body whose exact surfaces are in the file as well are left out, so that nothing is there twice.
  So are those of notes and dimensions (`TESSELLATED_ANNOTATION_OCCURRENCE`), which are not shown.
- **3.17** An outline that runs around its face the wrong way asks for the rest of a closed surface, such as a torus. It is
  turned over when it goes along an edge there and back: that edge is the cut through the face, and the rest does not have it.
- **3.18** A file whose `FILE_NAME` lacks a quote, as some part libraries write it, is read without that name.
  Mentions of the record in comments and descriptions stay as written. A quoted section marker inside a sound name leaves it intact.
  `step::recolor` and the other writers write such a file with an empty one.

## PV-MOD-4 VRML

- **4.1** `IndexedFaceSet` shapes are read, with transforms, `DEF` and `USE`, and `Color`, `Normal`,
  `ccw` and `creaseAngle`. Other geometry nodes are skipped.
  A mesh from a single named Shape keeps its DEF identifier (up to 256 bytes), even with USE.
  Meshes that mix shapes keep their generated names. Grouping and triangle order stay the same.
- **4.2** Colour, transparency and shininess come from the `Material` node. One that `DEF` names like a finish
  shines as that does ([REFINE.md](REFINE.md)). Shapes that differ in one of
  them keep their own materials, also where one has the name of a finish and the other has none.
- **4.3** A line ends at a line feed, a carriage return or both.

## PV-MOD-5 STL

- **5.1** The file has no colour; the model is grey.
- **5.2** ASCII files read in upper and lower case and with any white space between the words. A file that
  starts with `solid` but holds no triangle in its text is read as a binary one. The name of a solid ends with its line or
  before the next `facet normal`, so that a file may be one line.

## PV-MOD-6 Damaged files

- **6.1** A damaged or hostile file gives no model, never a panic. The limits are in
  [LIMITS.md](LIMITS.md); a file that needs more is refused whole, and 1.4 says so. Each reference the reader
  visits in a tessellated set counts, including repeated links to annotations and to the set itself.
  A STEP surface with a number that it
  cannot have, as a torus with a radius of 0, leaves out its face alone (3.5).
- **6.2** A model with a coordinate that is not finite is not used.
- **6.3** Where a STEP file breaks the grammar, `ModelError::DamagedAt` has the line, counted from 1 in the unpacked file.
  `is_damaged` is true of it and of `Damaged`.

## PV-MOD-7 Decoded models

- **7.1** `LoadedModel::write_to` writes a decoded model in a compact binary form and `read_from` reads
  the same model back, on any machine. The form starts with its version.
- **7.2** `read_from` takes at most the bytes it is allowed. It refuses another version, a cut message and
  a model that breaks a rule of `LoadedModel::validate`: materials and vertices that exist, one normal
  per position, whole triangles, finite numbers.
- **7.3** `LoadedModel::write_answer` and `StepPart::write_answer` write a model, or the parts of a file, or why there is none,
  and `read_answer` gives the same back.
- **7.4** After `step::set_reader`, `read_bytes`, the loaders and `step::parts` get every STEP file from that reader.
  A file it refuses is refused with its reason. The first reader stays.
- **7.5** The bytes of a model that was not refused are those of 7.1, so what older versions have kept still reads.
- **7.6** `step::worker` reads STEP in a process of its own, where a file that takes too long or too much memory does no harm to
  the program (not on the web). A program starts itself or another one as the worker, which calls `serve` with its standard input
  and output. `Worker::model` and `Worker::parts` give what `step::read` and `step::parts` give, and take
  IGES files too.
- **7.7** The process ends when the caller stops it, at a deadline, and with the call. A file and an answer have limits
  ([LIMITS.md](LIMITS.md)). `WorkerError` tells a file that is refused from a process that was stopped, was late or failed. After
  `Worker::into_reader` a failure is told to the host and gives `ModelError::Unknown`; the file is not read in the program
  instead. `on_spawn` lets the host put limits of its system on the process before it gets the file.

## PV-MOD-8 Files of a KiCad board

The module `kicad` (feature `kicad`) finds files for hosts that hold a project in memory or limit what a
board may read. It needs no file system for the files of the project.

- **8.1** `ModelResolver::resolve` gives the files that can stand for a path of the board, best first: the
  named file, then the other formats of 2.4, each in the project before the library. Each has the path
  of the board with the extension of the file found. A compound extension such as `.stp.gz`
  stays together, including when the reader tries other formats.
- **8.2** In the project a file is found from the board's folder, from the top folder, or by the end of its
  path when only one fits. A path that leaves the top folder finds nothing. Text variables of the
  project are replaced first and never name a folder of the disk.
- **8.3** `KISYS3DMOD` and each `KICAD<n>_3DMODEL_DIR` stand for the library of version n and, for a file it
  does not have, for the other installed versions, newest first. A folder set in KiCad comes first, then
  the environment. No other variable of the environment is read.
- **8.4** A path variable set in KiCad is read from the settings of `ModelLibrary::version`, or else of the
  newest version that has it. Relative and network paths are left out.
- **8.5** A library gives only model files that lie in its folder, also when a link points elsewhere.
- **8.6** `KicadPlaces`, of `ecad-model`, holds the folders and variables that are looked at. Which ones are usual on a system is
  for the reader of KiCad's installation to say, `kicad-tools` for one, which gives them in this type.
- **8.7** `read_models` reads the files of a board. For each path it asks the host for the places of 8.1 in their
  order until one can be read, and gives the bytes under the name by which `MemoryModels` finds them.

## PV-MOD-9 Compressed files and archives

The module `archive`. Which container a file has is told by its contents, never by its extension.

- **9.1** STEP and VRML files may be in a gzip stream or in a ZIP archive with one file, stored or packed with DEFLATE. All of
  the readers take them. `archive::unpack` gives the bytes within, up to a limit, and the same bytes for a file without a container.
- **9.2** A ZIP archive of several STEP files is an assembly (`.stpA`). It starts with the files that `stpa.ini`
  has under `[root files]`, or else with `ISO-10303.p21`, or else with the one file that no other one names.
  A repeated root gives `Damaged`, also when two spellings refer to the same file.
  When none of these tells, the archive is not supported. Folders and what macOS adds are passed over.
- **9.3** The files become one: the shape of a file stands where the product that names it stands, each time it is used. The name is
  that of a `DOCUMENT_FILE` or of the `APPLIED_EXTERNAL_IDENTIFICATION_ASSIGNMENT` on it, even when the file's own
  identifier is empty. STEP escapes in the source and file name are decoded before splitting the path.
  When the external source already contains the file name, its folder is kept.
  The part is looked up beside
  the file that has it, then in its compressed form, then in all folders when only one file is called so. The search across folders
  tries a compressed part after an exact name. Ambiguous matches, links to absent or non-shape records and referenced parts
  without shape representations give `Damaged`. A placed child that names a STEP document also needs a link
  to its shape. A document used only as metadata needs no shape. Paths resolve
  `.` and `..` inside the archive before matching. A missing listed root or an unresolved STEP reference in an assembly
  of several files gives `Damaged` so that a partial assembly cannot be mistaken for the whole. Files outside the archive
  are never read. When a part requires AP242, the joined file declares it in the header and its single
  data section inherits that schema.
- **9.4** A cut archive and a wrong checksum are `Damaged`. A password, another packing, ZIP64 and XML are `Unsupported`.
  The one permitted nested container is a compressed part in a STEP assembly. Its packed and unpacked bytes both count
  towards the assembly's limit. The joined file must fit the same limit. Entity ids that cannot be renumbered give `TooLarge`.
- **9.5** `archive::pack_step` writes `.stpZ`: a ZIP archive with the one file `<name>.stp`, the form of ISO 10303-21:2016 and of
  the CAx Implementor Forum, which KiCad reads as well. The same file gives the same archive each time.

Sources of the facts: ISO 10303-21:2016 (exchange structure and archives), ISO 10303-42 (tessellated items), and the recommended
practices of the CAx Implementor Forum for file compression, external references and tessellated geometry.
