# Bulk edits

`ecad_edit`: many changes of a board at once, put on the board as it is by then. Lengths are nanometres.

Sources: `crates/ecad-edit/src`. Tests: `crates/ecad-edit/tests/edit.rs`. Targets: `live::BurstBoard` in kicad-tools-rust,
`edit::BoardFile` in altium-tools-rust.

## PV-EDIT-1 Changes

- **1.1** A `Change` adds or removes a track or a via, or moves and turns a part. Nets are given by name, items by the ids of
  the `Snapshot` the change was made for.
- **1.2** `Snapshot::with` gives the board after a list of changes. All ids are those of the board before the first
  change, so that the order of removals does not matter. Of several moves of one part the last one counts.
- **1.3** An item without an id cannot be changed, nor one whose id is there twice. Sources give none to what is locked or part of something else.
- **1.4** A moved part takes its pads, tracks, vias, holes, drawings, texts, zones and bodies along. It stays on its side. Drawings on
  the edge of the board are among them. `Board::outlines`, `Board::cutouts` and plated edges stay as they are, also in a
  `preview`: a tool whose outline is made of these drawings changes it when it writes the part.
- **1.5** A change for an unknown item or net, or without a sensible size or layer, is an error. So are new copper on a negative
  plane, places and sizes over 10 m, an arc without a sweep or with a full turn, and a via on one layer. `copper` makes two
  halves of a ring.
- **1.6** With the feature `serde`, changes are JSON objects with the kind in `do`, such as
  `{"do": "remove_via", "id": "…"}`.
- **1.7** `Snapshot::inverse` gives the changes that take a burst back. A removed via comes back with its mask, its hole
  protection and its land on each layer: `AddVia` has them in `finish`. `inverse` and `copper` always give it, also for a plain via,
  because without it the target can finish the via as its board says. A target that cannot write one says so.
- **1.8** `Snapshot::check` gives the error that `Snapshot::with` would, without a copy of the board.
- **1.9** `Snapshot::part` finds a part by designator, and by id when several share theirs or have none. A designator that
  several parts have is an error, which lists their ids.
- **1.10** `Plan` collects changes step by step, and a later step sees where an earlier one put a part. It turns a group
  about the middle of the box around its places, removes the free copper of a net and counts what is locked, splits a
  line into tracks, takes missing sizes from the rule of the net, and puts the layers of a via in order. Three points on
  a line, or an arc of more than 10 m radius, are an error.

## PV-EDIT-2 What counts as a change of the design

- **2.1** `Snapshot::content` leaves out the order of items, layer names, zone fills and routed lengths. Boards that differ
  only there are the same, as after an autosave. Differential pairs and length rule scopes follow net names across
  renumbering. The list of xSignals and the members of a rule scope can be reordered. The pins
  of each xSignal keep their path order. A jumper follows the pads it joins across changes in their file order.
- **2.2** `Content::differences` gives the areas that differ, such as `tracks` or `rules`, and how many items of each are
  gone and new. A changed item counts as both. The net ties of a component are part of it.
  Differential pairs and xSignals count with the rules and jumpers with the board.
  A pin function counts with its pad. A track or via that changes its owning component counts as changed
  even if it stays in the same place.
- **2.3** A snapshot that was kept as JSON is the same board, when `serde_json` has its feature `float_roundtrip`.

## PV-EDIT-3 Merge

`merge(base, now, changes)` puts changes that were planned on `base` on the board `now`. The board as it is now always wins.

- **3.1** What has nothing to do with what changed meanwhile is kept.
- **3.2** A removed item is found again by its id, or by what it is when ids are places in a file. If it is gone already, that
  is no conflict. A part that is already where it should go is none either. An item that somebody made wider is not gone.
  Nor is one that came back with another id, as after an undo: then that one is removed. One without an id by now is
  locked, which is a conflict.
- **3.3** All copper of a net stays together: when one change of it is in conflict, all are. A net is in conflict when any
  pad, track or via of it changed meanwhile, and when its part could not be moved. A change that is not possible at all
  takes its net along too, also when it only fails together with the others. Each piece of copper without a net stands for
  itself.
- **3.4** A part that was moved, turned, deleted or locked meanwhile is not moved.
- **3.5** A part is moved even when the copper planned for one of its nets is left out, so that a planner can route the net at the
  new place. `detached` names the part and the net, which can be open.
- **3.6** Nets that `Options::bonded` names together, such as a differential pair, are left out together.

## PV-EDIT-4 Checks

New copper and moved parts are checked against the board as it is now.

- **4.1** Copper that touches another net is a conflict, always, also when the rules ask for no distance. All copper counts:
  tracks, vias, pads with their shapes on each layer, drawings of every shape with their pen, and areas that are not
  poured, without their holes. Only new tracks and vias without a net may touch other copper without a net. A part is
  moved with all of it. A drawing of a part without a net has that of the pads it lies on.
- **4.2** A distance under the rules is a conflict too: between copper of different nets, to the board edge, and between
  the walls of holes. So is copper in a keep-out.
- **4.3** A distance under the rules is only a warning when the same net or part had it to the same item in the plan, on its own
  board, and was no farther away.
- **4.4** The larger clearance of the two nets counts. Pours are not checked, since they are filled again, and nothing is
  checked on negative planes. The distance of a moved part to the board edge is not checked. This
  is no replacement for the rule check of the design tool.
- **4.5** The time grows with the number of changes, not with changes times items.
- **4.6** A visible text on a copper layer counts as the box around it. The box is an estimate, so copper in it is a
  distance under the rules, never a short. Copper that was planned over a text is applied with a warning.
- **4.7** `Reason::Blocked` has every violation of the net or part, not only the first. `Snapshot::violations` gives those of
  changes on their own board, without a merge: what a planner made can be checked before it is handed in.
- **4.8** A violation says where, which rule and what is in the way. The place is the point of the new or moved copper
  that is nearest to the obstacle, on the middle of its line, or where the two cross. The obstacle is an `Obstacle`: an
  item by its place on the board before the changes and its id, a new track or via of the same changes, the edge with its
  contour, the outside, or a keep-out. `Obstacle::describe` gives words such as `pad U1.3`. Holes that are too close to
  each other are `HoleToHole`, and a hole too close to copper is `HoleToCopper`.
- **4.9** The two nets of a pair in `Board::diff_pairs` may come as near to each other as the gap of their rule
  (`NetRule::pair`), where that is less than their clearance, as in KiCad.
- **4.10** Curves of drawings are checked as they are drawn: as the lines of `Shape::lines`, at most 0.5 µm from the curve. An
  angle that is not finite counts as 0.

## PV-EDIT-5 Rounds

`run` reads the board, merges, and applies what fits in one step.

- **5.1** What is in conflict goes to `plan_again`, with the board that has all the rest. Its new changes are checked in the same
  way. Only distances of the first plan stay warnings. This is repeated up to `Options::rounds` times.
- **5.2** What still does not fit is left out and listed in `Report::conflicts`, with its changes in `Report::left_out`. A
  conflict that `plan_again` has no changes for stays one, and is asked for again in the next round.
- **5.3** When the target can run the tool's own check, it runs right before the burst and after it. New errors take the
  burst back with `ToolCheck::TakeBack`, and are only reported with `ToolCheck::Report`. `ToolCheck::Skip` never runs the
  check. When the board is not as before then, `Report::diagnostics` says what differs.
- **5.4** A target refuses a burst when the board changed after it was read. `run` then merges again, five times at most, and gives
  up with `RunError::Busy`.
- **5.5** A target makes all changes or none.
- **5.6** A conflict, a detached part and a part that others need are named by designator and by id, since parts can share
  a designator or have none. A new move answers the conflict of the part with its id.
- **5.7** What the target cannot make (`Target::unsupported`) is a conflict `Unsupported` with the target's reason, and
  takes with it what belongs to it. The rest is applied.
- **5.8** `Report::board` is the board as it was read last: after the burst, after it was taken back, or as it is when
  nothing fitted or the burst could not be taken back. `Report::changed_after` names the areas that someone else changed
  after the burst, such as while the tool's own check ran. Rounding by up to 100 nm of what the burst itself made is no change, including
  the position of a moved jumper's pads. Where the outline is made of the drawings on the edge and a moved part has some of
  them, the outline that follows from the new places is no change, and any other drawing on the edge that differs is one of
  the board. This holds too when the drawings leave a gap, as they do after such a part was moved. An outline that no
  longer agrees with its closed drawings, or a plating change on a stationary contour, is also a board change.
  Stationary contours keep their plating positions even when a tool reorders the drawings. A net that the tool drops
  with the last item on it is no change either.
- **5.9** `preview` goes the same way as `run`, bonded nets, planning again and 5.7 included, and stops before the first
  check and the burst. Its report has what would be applied, left out and warned about.
- **5.10** After a check of the tool, `Report::written` has the board from right after the burst, before the check. It tells
  what the burst made from what somebody did while the check ran. Without a check it is `None`.
- **5.11** `run_with` asks its caller whether to go on, before the first check and right before the burst. A no ends it with
  `RunError::Stopped` and nothing changed. After the burst it is not asked.

## PV-EDIT-6 Targets

- **6.1** `Target` is the only way into a tool: read, apply, and optionally check. A file and an API differ in nothing else.
- **6.2** `Target::access` says what a target can do: see unsaved changes, undo in one step, fill pours, check. A caller tells
  the user what is left to do.
- **6.3** A target that knows the board it wrote gives it with `Target::written`, so that `run` does not read it again. After a
  check of the tool, `run` reads the board anyway.
- **6.4** What a target could not write as planned is in `Applied::diagnostics`, with codes of the target. `Report::diagnostics` has them
  too, and `edit.not-taken-back` or `edit.taken-back-differs` after a burst that had to be taken back.

## PV-EDIT-7 Fields of parts

`ecad_edit::fields` has the types for new texts in a schematic file. A reader does the work for its format.

- **7.1** A `FieldChange` names the part, the field and the new text, and the old text it was planned on. One without the
  old text changes the field in any case.
- **7.2** A `FieldsChanged` lists the changes that were made, those that added a field, those with nothing to do, and the
  conflicts with a reason, with what to know about them in `diagnostics`. Its JSON leaves out the bytes of the file.
  If several parts match, the conflict lists their recorded IDs. Its message suggests those IDs only if they
  are all present and distinct.

## PV-EDIT-8 Files

`ecad_edit::file::replace` puts a changed file in the place of the one it was made from, whatever the file holds. It is not
there on the web.

- **8.1** The new file is written in full beside the old one and takes its name in one step. A link stays a link, and the
  permissions stay.
- **8.2** Nothing is written when the file is no longer what the change was made from (`Changed`), is read-only, has the lock
  file of its design tool beside it (`Open`), or another edit is at work (`Busy`). The caller says what a lock file is called.
- **8.3** With `Keep::Beside` the file stays as the user left it, with `.bak` after its name. Edits of this program in a row
  have one backup, from before the first. No earlier backup of the user is replaced: the next is `.2.bak`. `backup_of`
  tells the name before and after. With `Keep::Nothing` there is none.
