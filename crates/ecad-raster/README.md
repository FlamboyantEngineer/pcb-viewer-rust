# ecad-raster

Board pictures drawn on the CPU, with highlighted nets and flat masks, and checks that measure on the
pixels: return path, crosstalk, board edge, courtyards and keep-outs. Also whole schematic sheets and
board views as pictures of a chosen size.

Features: `liberation-fonts` (on) bundles the faces of outline text; `serde` for requests, also with the
names of nets, layers and parts, and reports as JSON; `images` for pictures embedded in sheets; and `svg` to
draw SVG documents. For pictures of 3D models see [`pcb-scene3d`](../pcb-scene3d/README.md).

- Specification: [RASTER](../../specs/RASTER.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
