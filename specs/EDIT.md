# Bulk edits

`ecad_edit`: many changes of a board at once, put on the board as it is by then. Lengths are nanometres.

Sources: `crates/ecad-edit/src`. Tests: `crates/ecad-edit/tests/edit.rs`. Targets: `live::BurstBoard` in kicad-tools-rust,
`edit::BoardFile` in altium-tools-rust.

## PV-EDIT-1 Changes

- **1.1** A `Change` adds or removes a track or a via, or moves and turns a part. Nets are given by name, items by the ids of
  the `Snapshot` the change was made for.
- **1.2** `Snapshot::with` gives the board after a list of changes. All ids are those of the board before the first
  change, so that the order of removals does not matter.
- **1.3** An item without an id cannot be changed. Sources give none to what is locked or part of something else.
- **1.4** A moved part takes its pads, tracks, vias, drawings, texts, zones and bodies along. It stays on its side.
- **1.5** A change for an unknown item or net, or without a sensible size or layer, is an error. New copper on a negative
  plane is one too.
- **1.6** With the feature `serde`, changes are JSON objects with the kind in `do`, such as
  `{"do": "remove_via", "id": "…"}`.
- **1.7** `Snapshot::inverse` gives the changes that take a burst back.

## PV-EDIT-2 What counts as a change of the design

- **2.1** `Snapshot::content` leaves out the order of items, layer names, zone fills and routed lengths. Boards that differ
  only there are the same, as after an autosave.
- **2.2** `Content::differences` names the areas that differ, such as `tracks` or `rules`.

## PV-EDIT-3 Merge

`merge(base, now, changes)` puts changes that were planned on `base` on the board `now`. The board as it is now always wins.

- **3.1** What has nothing to do with what changed meanwhile is kept.
- **3.2** A removed item is found again by its id, or by what it is when ids are places in a file. If it is gone already, that
  is no conflict. A part that is already where it should go is none either.
- **3.3** All copper of a net stays together: when one change of it is in conflict, all are. A net is in conflict when any
  pad, track or via of it changed meanwhile, and when its part could not be moved.
- **3.4** A part that was moved, turned, deleted or locked meanwhile is not moved.

## PV-EDIT-4 Checks

New copper and moved parts are checked against the board as it is now.

- **4.1** Copper that touches another net is a conflict, always.
- **4.2** A distance under the rules is a conflict too: between copper of different nets, to the board edge, and between
  the walls of holes. So is copper in a keep-out.
- **4.3** A distance under the rules that the plan already had on its own board is a warning.
- **4.4** The larger clearance of the two nets counts. Pours are not checked, since they are filled again, and nothing is
  checked on negative planes. Copper texts are not checked. This is no replacement for the rule check of the design tool.

## PV-EDIT-5 Rounds

`run` reads the board, merges, and applies what fits in one step.

- **5.1** What is in conflict goes to `plan_again`, with the board that has all the rest. Its new changes are checked in the same
  way. This is repeated up to `Options::rounds` times.
- **5.2** What still does not fit is left out and listed in `Report::conflicts`.
- **5.3** When the target can run the tool's own check, new errors take the burst back, unless `undo_on_errors` is
  off.
- **5.4** A target refuses a burst when the board changed after it was read. `run` then merges again, five times at most, and gives
  up with `RunError::Busy`.
- **5.5** A target makes all changes or none.

## PV-EDIT-6 Targets

- **6.1** `Target` is the only way into a tool: read, apply, and optionally check. A file and an API differ in nothing else.
- **6.2** `Target::access` says what a target can do: see unsaved changes, undo in one step, fill pours, check. A caller tells
  the user what is left to do.
