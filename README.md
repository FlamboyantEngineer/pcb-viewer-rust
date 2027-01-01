# PCB Viewer Rust

[![CI](https://github.com/FlamboyantEngineer/pcb-viewer-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/FlamboyantEngineer/pcb-viewer-rust/actions/workflows/ci.yml)

Rust crates to show and analyse printed circuit boards and schematics. One model holds a design,
whatever tool it came from. On top of it there are interactive 2D and 3D views, SVG and PNG
output, GLB export, net and parts analysis, and picture-based checks. File readers for KiCad, Altium
and Gerber live in sibling repositories and fill the same model.

| | |
| --- | --- |
| ![Top side of a small four-layer board: red copper pours, tracks, pads and yellow part names](docs/images/board.png) | ![The same board in 3D with a terminal block, chips and a pin header](docs/images/board-3d.png) |
| 2D board, drawn to PNG | 3D view |
| ![The same board dimmed, with the two I2C nets in bright red](docs/images/net.png) | ![The I2C tracks coloured by how far the ground plane reaches beside them, red near the header pins](docs/images/return-path.png) |
| Two nets highlighted | Return path check: red is where the ground plane ends close to the track |

![Schematic sheet with power supply, microcontroller, memory, LEDs and a header](docs/images/schematic.png)

![Board before and after a model edit: a housing lacks a side, then is closed, and a seal is split from its plate](docs/images/model-edit.png)

Left, two housings lack a side, and a plate is one solid with its seal. Right, one housing was closed and the seal is
a body of its own, both through [the model editing API](specs/MODEL-EDIT.md).
The colours of a supplied model become metals and standard plastics, and maker names and watermarks come
off it, as [the caller chooses](specs/REFINE.md).

![A slot between two nets, in 2D and in 3D: the clearance goes over it and the creepage path around its end](docs/images/spacing.png)

![Stack-up of an eight-layer board from the side, with micro, blind, buried and through vias and a table of materials](docs/images/stackup.png)

All pictures come from the demo designs in `examples/`; see [how to make them](docs/images/README.md).

## Crates

| Crate | What it does |
| --- | --- |
| [`ecad-model`](crates/ecad-model/README.md) | The model of boards, schematics, variants and diagnostics |
| [`ecad-edit`](crates/ecad-edit/README.md) | Many changes of a board at once, merged with what changed in the design tool meanwhile |
| [`ecad-project`](crates/ecad-project/README.md) | Nets, parts, bill of materials, variants, checks between schematic and board |
| [`ecad-draw`](crates/ecad-draw/README.md) | Display lists shared by all renderers, picking |
| [`ecad-svg`](crates/ecad-svg/README.md) | Boards and sheets as SVG |
| [`ecad-raster`](crates/ecad-raster/README.md) | PNG captures and pixel checks, without a GPU |
| [`ecad-egui`](crates/ecad-egui/README.md) | Interactive 2D and 3D views for egui, on the desktop and the web |
| [`ecad-scene`](crates/ecad-scene/README.md) | 3D scenes without a window: placed instances, camera, alignment, measuring, sections, clearances |
| [`ecad-field`](crates/ecad-field/README.md) | Sampled fields on a board, without a renderer: validity, grids, colour scales |
| [`ecad-generate`](crates/ecad-generate/README.md) | The interface of generators of parts drawn in copper: parameters, values, results |
| [`pcb-scene3d`](crates/pcb-scene3d/README.md) | 3D scene, closed solids for analysis, contacts and clashes of bodies, component model loaders, GLB export |

## What is supported

| Area | Supported | Not supported |
| --- | --- | --- |
| Input | The model in memory, or as JSON | Design files: use a reader crate |
| Boards | Any layer count, blind vias, filled, capped and plugged vias, slots, negative planes, flexible regions, knockout text | Pouring copper, design rule checks |
| Schematics | Hierarchy, repeated sheets, multi-unit parts, buses, harnesses, variants | Electrical rule checks, simulation |
| Component models | STEP and IGES (feature `step`), VRML 2.0, STL, extruded shapes | VRML 1.0, OBJ and glTF as input |
| Model repair | STEP in parts: fetch, close, sew, split, replace; any format whole | Curved faces without a CAD program |
| Export | SVG, PNG, GLB, JSON, STEP of boards and assemblies, repaired STEP models, STEP from IGES | PDF, fabrication files |
| Text | Stroke font, two bundled outline fonts | Chinese, Japanese and Korean stroke glyphs, kerning |
| Assemblies | Contacts, gaps and overlaps of bodies, with areas and depths | Bonds, forces, thermal contact |
| Views | egui with the `glow` renderer, WebGL 2 | egui with `wgpu`; editing |

## Install

The crates are not on crates.io, and Cargo cannot fetch them from Git: the repository uses SHA-256 objects, which
Cargo does not read yet. A Git submodule works only in a repository that uses SHA-256 too. What works today is a checkout beside
your own, under these folder names. Git 2.29 or newer can clone it.

```text
work/
  pcb-viewer-rust/
  rusty-components/     needed to resolve the workspace, used by the feature `legend`
  kicad-tools-rust/     a reader, if you need one: also altium-tools-rust and gerbers-tools-rust
  your-project/
```

```sh
git clone https://github.com/FlamboyantEngineer/pcb-viewer-rust
git clone https://github.com/FlamboyantEngineer/rusty-components
git clone https://github.com/FlamboyantEngineer/kicad-tools-rust
cd pcb-viewer-rust
cargo build --locked
```

```toml
[dependencies]
ecad-model = { path = "../pcb-viewer-rust/crates/ecad-model" }
ecad-svg = { path = "../pcb-viewer-rust/crates/ecad-svg" }
kicad-tools = { path = "../kicad-tools-rust" }
```

The readers look for `../pcb-viewer-rust`, so the names matter, and all of them share one copy of `ecad-model`. There are no
releases yet: every crate has version 0.1.0 whatever changed. Note the commit of each checkout, check out the same ones in
your CI, and read the [changes](CHANGELOG.md) before you take newer ones. Take the same branch of all of them (`dev` or `main`).

Each crate carries its license texts and packs with `cargo package`, all but `ecad-egui`, which waits for
`rusty-components`.

Rust 1.95 or newer is needed.

| Feature | Crates | Default | Cost |
| --- | --- | --- | --- |
| `serde` | `ecad-model`, `ecad-project`, `ecad-edit`, `ecad-generate` | on | `serde` |
| `serde` | `ecad-draw`, `ecad-raster`, `ecad-field`, `ecad-scene`, `ecad-egui`, `pcb-scene3d` | off | `serde`, and `serde_json` in `ecad-raster` |
| `statistics` | `ecad-model` | off | `i_overlay` |
| `electrical` | `ecad-model`, `ecad-project` | off | `serde`, and `serde_json` in `ecad-model` |
| `liberation-fonts` | `ecad-draw`, `ecad-svg`, `ecad-scene`, `ecad-egui`, `pcb-scene3d` | off, on in `ecad-raster` | 0.8 MB of fonts |
| `step` | `ecad-scene`, `ecad-egui`, `pcb-scene3d` | off | the `truck` geometry crates, a longer build |
| `glb` | `pcb-scene3d`, `ecad-scene` | off | `serde_json` |
| `kicad` | `pcb-scene3d` | off | `serde_json` |
| `picture` | `pcb-scene3d`, `ecad-scene` | off | none |
| `images` | `ecad-draw`, `ecad-raster`, `ecad-egui` | off | the `image` crate |
| `svg` | `ecad-raster` | off | `resvg` |
| `legend` | `ecad-egui` | off | `rusty-components` |
| `generate` | `ecad-egui` | off | `ecad-generate` and `rusty-components` |

## Examples

The examples use the demo design. A reader such as `kicad-tools` gives you the same
`ecad_model::Design` from a file.

Draw a board and a sheet as SVG, and list the parts:

```rust
let design = pcb_viewer_examples::design();
let board = design.board.as_ref().unwrap();
let sheet = &design.schematic.as_ref().unwrap().sheets[0];

let board_svg = ecad_svg::render_board(board, &ecad_svg::PcbOptions::default());
let sheet_svg = ecad_svg::render_sheet(sheet, &ecad_draw::sheet::SheetTheme::kicad());
assert!(board_svg.contains("<svg") && sheet_svg.contains("<svg"));

let project = ecad_project::Project::analyze(&design, None);
for line in &project.bom {
    println!("{} x {} {}", line.quantity, line.value, line.footprint);
}
```

Capture a picture with one net highlighted:

```rust
use ecad_raster::{CaptureRequest, ImageSpec, capture};

let board = pcb_viewer_examples::board();
let request = CaptureRequest {
    images: vec![ImageSpec {
        nets: board.net_by_name("SDA").into_iter().collect(),
        ..ImageSpec::default()
    }],
    ..CaptureRequest::default()
};
let captured = capture(&board, &request)?;
let png: Vec<u8> = captured.images[0].to_png()?;
# assert!(png.starts_with(b"\x89PNG"));
# Ok::<(), ecad_raster::Error>(())
```

Export 3D as GLB, with component models read from disk (features `glb`, and `step` for STEP models). The file is in
metres, as glTF asks:

```rust
use pcb_scene3d::{SceneOptions, build_scene, glb::write_glb, loaders::FileLoader};

let board = pcb_viewer_examples::board();
let scene = build_scene(&board, &SceneOptions::default());
let glb = write_glb(&scene, &board, &mut FileLoader::new("."));
for model in &glb.failed {
    println!("{}: {}", model.path, model.error);
}
let file: Vec<u8> = glb.bytes;
# assert!(file.starts_with(b"glTF"));
```

Show a board in an egui application:

```rust
use std::sync::Arc;
use ecad_egui::{DrawingView, Highlight};

struct App {
    view: DrawingView,
}

impl App {
    fn new(board: &ecad_model::Board) -> Self {
        let drawing = ecad_draw::board::board_drawing(board, &Default::default());
        Self { view: DrawingView::new(Arc::new(drawing)) }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let events = self.view.show(ui, &Highlight::default(), &[]);
        if let Some(owners) = events.clicked {
            println!("clicked {owners:?}");
        }
    }
}
# let mut app = App::new(&pcb_viewer_examples::board());
# let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| app.ui(ui));
# output.textures_delta.clear();
```

The 3D view, `ecad_egui::scene3d::Scene3dView`, works the same way. It needs eframe's `glow` renderer
with `depth_buffer: 24`.

## Documentation

- [Specifications](specs/README.md): what each crate promises, with limits and known gaps.
- [Changes](CHANGELOG.md): what a program has to change for a new version.
- [Analysis viewer](examples/analysis-viewer/README.md): a board as closed solids, with plated edges and castellations.
- [Measure viewer](examples/measure-viewer/README.md): distances, clearances, angles, radii and areas of known bodies in 3D.
- [Model conventions](specs/CONVENTIONS.md): units, axes, bottom-side parts, text rotation, polarity.
  Read this first when you write a reader or a renderer.
- API documentation: `cargo doc --locked --workspace --no-deps --all-features`, then open
  `target/doc/ecad_model/index.html`.

## Build and test

Clone `rusty-components` beside this checkout as shown above. Then plain Cargo is all it takes:

```sh
cargo build --locked --workspace
cargo test --locked --workspace --all-features
```

CI builds through a script that needs Python 3.11 or newer. It checks for conflicts, cleans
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
overrides are ignored. Plain Cargo commands and editor or IDE integrations do not take
the lock: do not run them while the script works.
Stop any unmanaged compiler or profiler writing to this checkout before starting a build.

See [viewer build workflows](docs/clean-build.md) for the rendering checks, release
benchmark, model conversion example, output ownership and recovery from a busy workspace.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Written independently in Rust. KiCad's behaviour was studied, including its source; no KiCad code
is included. The stroke font glyphs are Newstroke (CC0). Fonts and other material by others are listed in [THIRD-PARTY.md](THIRD-PARTY.md).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
