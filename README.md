# PCB Viewer Rust

One format-neutral model for printed circuit boards and schematics, plus the pieces that
render and analyse it. KiCad, Altium and Gerber readers in the sibling repositories all produce
this model, so every viewer works the same whatever the source.

| Crate | What it does |
| --- | --- |
| `ecad-model` | The model: boards (stack-up, outline, pads, tracks, vias, zones, graphics, holes, components with 3D models), schematics (sheets, hierarchy, instances, symbols, wires, labels), variants and diagnostics. Integer nanometres, Y up, angles counter-clockwise. |
| `ecad-project` | Project analysis: schematic connectivity and nets, components and pins with schematic-to-PCB reconciliation by designator, BOM, variants (DNP, BOM-exclude) and checks such as unmatched or ambiguous references and value mismatches. |
| `ecad-svg` | Renders boards layer by layer (top or bottom view) and schematic sheets to SVG for the 2D viewers. |
| `pcb-scene3d` | Builds a 3D scene (board body with cut holes, copper, mask openings, silkscreen, plated barrels, component frames) and writes glTF binary. Loads VRML and STL models, falling back from a STEP path to a `.wrl` sibling; other formats plug in through `ModelLoader`. |

```rust
let design = kicad_tools::read_any("board.kicad_pcb", &text)?;
let board = design.board.as_ref().unwrap();
let svg = ecad_svg::render_board(board, &ecad_svg::PcbOptions::default());
let scene = pcb_scene3d::build_scene(board, &Default::default());
let glb = pcb_scene3d::glb::write_glb(&scene, board, &mut pcb_scene3d::loaders::FileLoader::new("."));
let report = ecad_project::Project::analyze(&design, None);
```

### Model conventions

- Lengths are `i64` nanometres; points are in board or sheet coordinates with Y pointing up.
- Primitives are stored flat in board coordinates and point at their component, so renderers
  never apply footprint transforms.
- Copper layers are `Copper(0)` (top) to `BOTTOM_COPPER`, whatever the layer count.
- A 3D model sits in its component's frame; bottom-side frames are turned half a turn about
  their Y axis. See `Model3d` for the full transform.

### Known gaps

- STEP models need a tessellator; until one is added, components whose model has no VRML or
  STL fallback show a placeholder box.
- Board text is not yet drawn in 3D (Gerber text already arrives as shapes).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. This is a clean-room implementation written from file format documentation
and observed file contents; it contains no code from GPL-licensed ECAD libraries.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
