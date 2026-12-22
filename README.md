# PCB Viewer Rust

One format-neutral model for printed circuit boards and schematics, plus the pieces that
render and analyse it. KiCad, Altium and Gerber readers in the sibling repositories all produce
this model, so every viewer works the same whatever the source.

| Crate | What it does |
| --- | --- |
| `ecad-model` | The model: boards (stack-up, outline, pads, tracks, vias, zones, graphics, holes, components with 3D models), schematics (sheets, hierarchy, instances, symbols, wires, labels), variants and diagnostics. Integer nanometres, Y up, angles counter-clockwise. |
| `ecad-project` | Project analysis: schematic connectivity and nets (with the wires and labels on each), label navigation across the hierarchy, components and pins with schematic-to-PCB reconciliation by designator, BOM, variants (DNP, BOM-exclude) and checks such as unmatched or ambiguous references and value mismatches. |
| `ecad-svg` | Renders boards layer by layer (top or bottom view) and schematic sheets to SVG for previews and thumbnails. |
| `ecad-raster` | Pixel captures for agents and automated review, on a locked frame shared by every image of a request (same window, scale and grid, bottom side unmirrored by default, so images compare pixel for pixel): styled images of chosen layers with nets highlighted and the rest dimmed or hidden, flat layer masks, and checks that return numbers, board locations and a picture — return path (plane margin on each side of a trace with a distance heatmap, split and void crossings, stitching vias at layer changes), crosstalk overlap on neighbouring layers, copper near the board edge, copper under courtyards and inside keep-outs, and a generic mask comparison. |
| `ecad-draw` | Renderer-neutral display lists: a board as stacked layers seen from either side (copper, mask, paste, silkscreen, fabrication, courtyard, outline, drills) or a schematic sheet, flattened to millimetre primitives tagged with the pad, track, component, symbol, pin, wire or label they came from. Answers hit tests and box selections, and tessellates for GPU renderers. |
| `ecad-egui` | Interactive egui viewers on `ecad-draw` and `pcb-scene3d`: a 2D canvas (pan, zoom, KiCad/Altium navigation schemes, layer visibility and active layer, picking, box selection, selection and net highlighting, marker overlays), a 3D board view with component models drawn with OpenGL natively and WebGL 2 on the web, and with the `legend` feature a layer legend in the `rusty-components` design system. |
| `pcb-scene3d` | Builds a 3D scene (board body with cut holes, copper, mask openings, silkscreen, plated barrels, component frames) and, with the `glb` feature, writes glTF binary. Loads STEP (tessellated with the pure-Rust `truck` crates, with face colours and assembly placements), VRML and STL models, trying sibling `.step`/`.wrl` files when the named one is missing, and draws board text with the `ecad-draw` stroke font. Other formats plug in through `ModelLoader`. |

```rust
let design = kicad_tools::read_any("board.kicad_pcb", &text)?;
let board = design.board.as_ref().unwrap();
let svg = ecad_svg::render_board(board, &ecad_svg::PcbOptions::default());
let scene = pcb_scene3d::build_scene(board, &Default::default());
// With pcb-scene3d's `glb` feature:
let glb = pcb_scene3d::glb::write_glb(&scene, board, &mut pcb_scene3d::loaders::FileLoader::new("."));
let report = ecad_project::Project::analyze(&design, None);

// Interactive viewers (egui):
let drawing = ecad_draw::board::board_drawing(board, &Default::default());
let mut view = ecad_egui::DrawingView::new(std::sync::Arc::new(drawing));
// each frame: let events = view.show(ui, &ecad_egui::Highlight::default(), &[]);
```

The 3D viewer needs eframe's glow renderer with a depth buffer (`depth_buffer: 24`).

`pcb_scene3d::glb::write_glb` exports at physical size. The root applies a scale of
0.001 to convert scene millimetres to [glTF metres](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#coordinate-system-and-units).
If your importer already applies this conversion, remove that extra scaling.

## Connectivity and saved designs

`ecad-model` and `ecad-project` enable their `serde` features by default. Set
`default-features = false` on both for in-memory analysis without serialization.
The readers and renderers leave model serialization off. Enable `ecad-raster/serde`
to serialize capture requests and reports, including their model types.

`Project::analyze` uses the design's source format to name unlabelled nets. A pin's
`number` stays on the schematic. Use `Pin::pad_numbers()` to find all of its physical
pads. With no saved mapping, the method returns just the logical number. A hidden
pin can name a supply explicitly in `hidden_net`.

Signal harnesses have separate trunk and wire contacts. `Sheet::harness_connectors`
records which named members meet individual wires. Project analysis follows the
trunk through ports and sheet entries before connecting matching members. Older
schematic JSON defaults to no connectors, overrides or pin mappings.

For cross-sheet navigation, use `ecad_project::label_targets_for_format` with
`design.source.format`. It follows the same unique, case-insensitive Altium
port matches as project analysis. The original `label_targets` function and
KiCad use exact spelling.

Board JSON still accepts the original `components` array. When embedded model
bytes repeat, the writer uses an object with `version` set to 1. Its `placements`
array keeps the components and transformations, with empty inline model bytes.
`payloads` holds base64 strings. Each embedded model consumes one zero-based index
from `references`, in component order and then model order. Path and extruded
models consume no index. The reader rejects unknown versions, invalid indices
and missing or extra references. Boards without repeated payloads keep the array.

## Building and testing

Install Rust 1.95 or newer, Git and Python 3.11 or newer. Keep the
[`rusty-components`](https://github.com/FlamboyantEngineer/rusty-components) checkout beside
`pcb-viewer-rust`. The `legend` feature of the interactive viewer imports its widgets by path, and
Cargo needs the checkout to resolve the workspace even when the feature is off.
Run these commands at the root of `pcb-viewer-rust`.

Every top-level build uses `scripts/clean-build.py`. It checks for conflicts, cleans
the private workspace outputs under `target/`, and holds the workspace lock through
the last command. Separate related Cargo stages with a literal `:::` to clean once
and reuse the fresh files between stages. The next invocation starts clean again.

### PowerShell

```powershell
python scripts/clean-build.py --preview build --locked --workspace
python scripts/clean-build.py build --locked --workspace ::: test --locked --workspace --all-features
rustup target add wasm32-unknown-unknown
python scripts/clean-build.py build --locked -p ecad-egui --all-features --target wasm32-unknown-unknown
```

### Linux and WSL

```sh
python3 scripts/clean-build.py --preview build --locked --workspace
python3 scripts/clean-build.py build --locked --workspace ::: test --locked --workspace --all-features
rustup target add wasm32-unknown-unknown
python3 scripts/clean-build.py build --locked -p ecad-egui --all-features --target wasm32-unknown-unknown
```

The preview lists the planned work without changing files. Inherited output directory
overrides are ignored. Plain Cargo commands and editor or IDE integrations that invoke
Cargo directly bypass cleanup and the lock. Configure custom tasks to call the wrapper.
Stop any unmanaged compiler or profiler writing to this checkout before starting a build.

See [viewer build workflows](docs/clean-build.md) for the rendering checks, release
benchmark, model conversion example, output ownership and recovery from a busy workspace.

### Model conventions

- Lengths are `i64` nanometres; points are in board or sheet coordinates with Y pointing up.
- Primitives are stored flat in board coordinates and point at their component, so renderers
  never apply footprint transforms.
- Copper layers are `Copper(0)` (top) to `BOTTOM_COPPER`, whatever the layer count.
- A 3D model sits in its component's frame; bottom-side frames are flipped about the
  footprint's own X axis (`T(position) · Rz(rotation) · Rx(180°)`). See `Model3d` for the
  full transform.

### Known gaps

- STEP loading is optional. Enable `step` on `ecad-egui` or `pcb-scene3d` to use it.
- KiCad TrueType board text is drawn with the stroke font in 3D. Altium TrueType text is
  outlined there with the `liberation-fonts` feature.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. This is a clean-room implementation written from file format documentation
and observed file contents; it contains no code from GPL-licensed ECAD libraries.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
