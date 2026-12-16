# PCB Viewer Rust

One format-neutral model for printed circuit boards and schematics, plus the pieces that
render and analyse it. KiCad, Altium and Gerber readers in the sibling repositories all produce
this model, so every viewer works the same whatever the source.

| Crate | What it does |
| --- | --- |
| `ecad-model` | The model: boards (stack-up, outline, pads, tracks, vias, zones, graphics, holes, components with 3D models), schematics (sheets, hierarchy, instances, symbols, wires, labels), variants and diagnostics. Integer nanometres, Y up, angles counter-clockwise. |
| `ecad-project` | Project analysis: schematic connectivity and nets (with the wires and labels on each), label navigation across the hierarchy, components and pins with schematic-to-PCB reconciliation by designator, BOM, variants (DNP, BOM-exclude) and checks such as unmatched or ambiguous references and value mismatches. |
| `ecad-svg` | Renders boards layer by layer (top or bottom view) and schematic sheets to SVG for previews and thumbnails. |
| `ecad-draw` | Renderer-neutral display lists: a board as stacked layers seen from either side (copper, mask, paste, silkscreen, fabrication, courtyard, outline, drills) or a schematic sheet, flattened to millimetre primitives tagged with the pad, track, component, symbol, pin, wire or label they came from. Answers hit tests and box selections, and tessellates for GPU renderers. |
| `ecad-egui` | Interactive egui viewers on `ecad-draw` and `pcb-scene3d`: a 2D canvas (pan, zoom, KiCad/Altium navigation schemes, layer visibility and active layer, picking, box selection, selection and net highlighting, marker overlays), a layer legend, and a 3D board view with component models drawn with OpenGL natively and WebGL 2 on the web. Uses the `rusty-components` design system from a sibling checkout. |
| `pcb-scene3d` | Builds a 3D scene (board body with cut holes, copper, mask openings, silkscreen, plated barrels, component frames) and writes glTF binary. Loads STEP (tessellated with the pure-Rust `truck` crates, with face colours and assembly placements), VRML and STL models, trying sibling `.step`/`.wrl` files when the named one is missing, and draws board text with the `ecad-draw` stroke font. Other formats plug in through `ModelLoader`. |

```rust
let design = kicad_tools::read_any("board.kicad_pcb", &text)?;
let board = design.board.as_ref().unwrap();
let svg = ecad_svg::render_board(board, &ecad_svg::PcbOptions::default());
let scene = pcb_scene3d::build_scene(board, &Default::default());
let glb = pcb_scene3d::glb::write_glb(&scene, board, &mut pcb_scene3d::loaders::FileLoader::new("."));
let report = ecad_project::Project::analyze(&design, None);

// Interactive viewers (egui):
let drawing = ecad_draw::board::board_drawing(board, &Default::default());
let mut view = ecad_egui::DrawingView::new(std::sync::Arc::new(drawing));
// each frame: let events = view.show(ui, &ecad_egui::Highlight::default(), &[]);
```

The 3D viewer needs eframe's glow renderer with a depth buffer (`depth_buffer: 24`).

### Model conventions

- Lengths are `i64` nanometres; points are in board or sheet coordinates with Y pointing up.
- Primitives are stored flat in board coordinates and point at their component, so renderers
  never apply footprint transforms.
- Copper layers are `Copper(0)` (top) to `BOTTOM_COPPER`, whatever the layer count.
- A 3D model sits in its component's frame; bottom-side frames are turned half a turn about
  their Y axis. See `Model3d` for the full transform.

### Known gaps

- STEP support needs the default `step` feature of `pcb-scene3d`; without it STEP models fall
  back to VRML siblings or placeholder boxes.
- TrueType board text is drawn with the stroke font in 3D.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. This is a clean-room implementation written from file format documentation
and observed file contents; it contains no code from GPL-licensed ECAD libraries.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
