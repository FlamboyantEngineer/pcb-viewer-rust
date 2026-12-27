# ecad-edit

Many changes of a board at once, without talking to the design tool for each of them.

1. Read a `Snapshot` of the board from a `Target`: a file, or a running tool with an API.
2. Plan a list of `Change`s on it, for as long as it takes: move parts, take up tracks, autoroute.
3. `run` merges the changes with the board as it is by then, has the parts that no longer fit planned again, and
   applies everything in one step.

`run_with` can be stopped before anything is written, and `Snapshot::violations` checks changes without a merge. `fields`
has the types for new texts in a schematic file.

An autosave or a file in another order is no change. A new way into a design tool implements `Target`
and nothing else.

Features: `serde` (on by default) for changes, snapshots and conflicts as JSON.

- Specification: [EDIT](../../specs/EDIT.md)
- Part of [PCB Viewer Rust](../../README.md), which has the build steps.

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
