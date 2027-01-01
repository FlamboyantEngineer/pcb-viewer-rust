# Saved designs

The JSON form of the model with the `serde` feature. It is meant for storing a design between runs
and for passing it to other programs.

Sources: `crates/ecad-model/src/serde_util.rs` and the types themselves. Tests: the test modules of
`ecad-model`.

## PV-JSON-1 Form

- **1.1** Structs are objects with the Rust field names. Most enumerations use snake case names; one
  with data is an object with its name in `kind`. A layer is `{"kind":"copper","index":0}`, `{"kind":"silkscreen","side":"top"}` or `{"kind":"drill"}`.
- **1.2** Lengths are integers in nanometres.
- **1.3** Angles that are not finite are written as `"NaN"`, `"inf"` or `"-inf"`. `null` reads as 0.
- **1.4** Bytes (embedded models and pictures) are base64 text. A text with a single character
  left over after the groups of four was cut off and is an error.
- **1.5** Many optional fields are left out when empty, and read back as their default.
- **1.6** Numbers are written in full. A program that compares designs after loading must enable
  `float_roundtrip` of `serde_json`; without it some numbers read back off by one in the last place.
- **1.7** Enumerations that tools print have `as_str` or `name`, which is the name in this form; for the
  types of IPC-4761 it is `Ipc4761::name`. `PadShape::label` is a word for people.
- **1.8** A program that writes this form states what a thing cannot be without: the position, `size` and `shape` of a pad, the
  layer, width and shape of a track, the position, diameter, drill, span and mask of a via, the layer and outline of a zone,
  the layer, shape and stroke width of a drawing, the text and position of a text, the name of a net. All else can be
  missing: `{}` is an empty design. A board needs `thickness` and `copper_layer_count` too, which are 0 when missing.

## PV-JSON-2 Repeated 3D models

- **2.1** `Board::components` is an array while no embedded model repeats.
- **2.2** Otherwise it is an object with `version` 1. `placements` holds the components with empty model
  bytes, `payloads` the base64 texts, and `references` one index into `payloads` for each embedded
  model, in component order and then model order, `analysis_models` after `models`. Path and extruded models have no index.
- **2.3** An unknown version, an invalid index, and missing or extra references are errors.

## PV-JSON-3 Older files

- **3.1** These older forms still read: a layer with `index` for its side, a variant with `not_fitted` and
  `overrides`, `Hole.rotation`, `Via.tented`, a keep-out as `true`, and the span that meant "no copper".
- **3.2** Fields that newer versions added read as their default when missing, such as `custom` of symbols and pins and `uid` and
  `custom` of labels. They are left out when empty, so a design without them has the text it had before.
- **3.3** There is no version number for the whole design. Newer files may not read in older versions.
- **3.4** A `format` that this version does not know reads as `other`.

## PV-JSON-4 Features

| Crate | `serde` | What it adds |
| --- | --- | --- |
| `ecad-model` | on by default | the model |
| `ecad-project` | on by default | project analysis results |
| `ecad-project` | with `electrical` | electrical values, to write only, and what a router takes of them, both ways |
| `ecad-edit` | on by default | plans, changes and reports of edits |
| `ecad-generate` | on by default | parameters and their values |
| `ecad-draw` | off by default | drawings, to write only |
| `ecad-field` | off by default | samples, grids, planes, colour scales and results, checked when read |
| `ecad-raster` | off by default | capture requests, also with names, and reports, in camelCase, without pixels |
| `pcb-scene3d` | off by default | scenes, solids for analysis with their findings, checks of contacts and their reports, what a model file holds and what an edit of it did |
| `ecad-scene` | off by default | cameras, layers, poses, clips, sections, dimensions, features, alignments, materials, clearances and whole scenes, in camelCase |

- **4.1** The readers and renderers use `ecad-model` with `default-features = false`.

## PV-JSON-5 Files for the readers

- **5.1** `files::SourceFiles` is how a program gives a reader files by path: bytes it lends, none, or an error for a file
  that cannot be read. Closures and maps of bytes are such sources.
- **5.2** `files::Tracked` remembers which files were read and which were missing, for `files::Loaded`. It can borrow a source.
- **5.3** `files::Folder` is the source for a folder on disk. A file that is not there is missing, and any other failure is an
  error. With `ignoring_case` it tries the exact spelling of each name first, then other spellings in name order.
  If a folder lacks the requested file, the search continues with the next spelling. Errors listing a folder or
  checking a matching file reach the reader.
- **5.4** `files::PathList` finds a path of a list as a design writes it: with `\` or `/`, with `.` and `..`, and in another case when
  no path has the exact spelling. `Respelled` is a source that finds its files so, and `PathList::respell` gives a design that was
  read from it the paths of the list.
- **5.5** `files::FoundDesign` is a design that a reader found among many files: its format, kind, path, name and files.
  All readers give this one type, and each opens its own.
- **5.6** `Folder::paths` lists the files of a folder and those below it. It leaves out names that begin with a dot, and does not
  follow links to folders.

## PV-JSON-6 Drawings

- **6.1** With the feature `serde` of `ecad-draw` a `Drawing` can be written, for a program that paints it without Rust.
  It cannot be read back. Structs have their Rust field names, and a primitive its name in `kind`: `fill`, `stroke`,
  `circle`, `text` or `image`. Lengths are millimetres.
- **6.2** A colour is `#rrggbbaa` and an owner is its text (`pad-12`, PV-DRAW-1.12), also as the key of a map. The bytes of
  a picture are base64 text.
- **6.3** One drawing always gives the same text.
- **6.4** The form follows the version of the crate and has no version number of its own: it is for passing a drawing on, not
  for keeping it.
