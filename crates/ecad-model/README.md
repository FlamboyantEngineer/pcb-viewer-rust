# ecad-model

The format-neutral model of boards and schematics. File readers fill it; every other crate of the
workspace reads it.

Features: `serde` (on by default) for saving designs as JSON, `statistics` for areas, drill lists and the build of a
board, which needs `i_overlay`, and `electrical` for the electrical properties of pins and nets
([ELECTRICAL](../../specs/ELECTRICAL.md)), which needs `serde_json`. No other dependencies.

- Specification: [CONVENTIONS](../../specs/CONVENTIONS.md), [BOARD](../../specs/BOARD.md), [SCHEMATIC](../../specs/SCHEMATIC.md), [LENGTHS](../../specs/LENGTHS.md), [STATISTICS](../../specs/STATISTICS.md), [JSON](../../specs/JSON.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
