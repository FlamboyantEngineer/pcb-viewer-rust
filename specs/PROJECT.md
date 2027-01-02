# Project analysis

`ecad_project::Project::analyze(&design, variant)` puts a schematic and a board side by side:
components, pins, nets, bill of materials and checks. Net rules are in [NETS.md](NETS.md).

Sources: `crates/ecad-project/src/`. Tests: `crates/ecad-project/tests/`.

## PV-PRJ-1 Components

- **1.1** There is one row per designator, in natural order (`R2` before `R10`). Units of one part
  share a row.
- **1.2** Left out are supply symbols, designators that start with `#`, symbols without a designator
  and symbols inside a compile mask.
- **1.3** Parts without a final designator (empty, with `?`, or ending in `*`) get one row each.
- **1.4** A board part is matched by designator. When several footprints share one, only the first is
  matched. `board_only` parts are skipped.
- **1.5** Value and footprint come from the schematic; from the board when there is no symbol, and the
  footprint also when the symbol names none. `board_footprint` is the one on the board.
- **1.6** "Do not populate" and "exclude from BOM" hold when the schematic or the board says so.

- **1.7** `ComponentRow::part_number`, `manufacturer` and `description` read the fields of the part
  ([SCHEMATIC.md](SCHEMATIC.md), 3.8) with the variant applied.

## PV-PRJ-2 Variants

- **2.1** The variant is chosen by its exact name, then without regard to case. An unknown name gives
  the design as drawn and the error `UNKNOWN_VARIANT`. `Project::variant` is the name that was applied.
- **2.2** A variant entry applies in this order: the alternate part (library id, footprint and fields),
  then changed fields, then the fitted, BOM and board states.
- **2.3** Without a variant the parts are as drawn.
- **2.4** `Project::not_fitted` gives the parts of the board that are not fitted: a part with a row as the row says, any other as
  the board marks it.

## PV-PRJ-3 Bill of materials

- **3.1** Parts that are not populated or excluded from the BOM are left out.
- **3.2** Lines group parts of equal value, equal footprint name and equal part number. The library
  prefix does not count. Parts without a part number do not join those with one.
- **3.3** Designators in a line are in natural order.
- **3.4** `BomRow::components` gives the parts of a line, which a designator such as `R?` does not.
- **3.5** `bom_by` makes lines by any key of the caller, such as another field, and leaves out the parts without a key. Its
  lines have a part number only when all their parts have the same.

## PV-PRJ-4 Pins and nets

- **4.1** Each pin has its schematic net and the net of its pads on the board, by pad number
  (`Pin::pad_numbers`). When the pins or pads of one number are on different nets, there is a row for
  each net: equal names side by side, the others with the first net of the other side. Pins without a
  number have a row each. A reused sheet without per-instance designators keeps the first connection
  for each unit. Different units that share a pad retain their separate nets.
- **4.2** `net_rows` lists the nets with their pins, and the board's nets that no pin is on, in natural
  order. A numbered pin counts once per net of its part even when several pads put it on that net.
  A board net without common pins joins the schematic net of its original name, even when the row shows
  a board alias or a board-only pad comes first. A pad without a symbol pin is on the net that its board net
  belongs to when another schematic net has the name of that board net. A generated schematic name can be
  shown as its board name when their pins map one to one and no other schematic net or isolated pin uses
  that name. `net_mismatches` runs the net check of PV-PRJ-5 alone,
  `nets_of` gives the nets of one part, and `component` finds a row by designator.
- **4.3** With `NetRules::lone_pins_are_unconnected` (KiCad) an isolated pin on an annotated part gets an `unconnected-` net name in the pin
  table, with or without a no-connect marker, unless a wire or a supply flag is on it. It adds no
  wired net. A named pin includes its unit
  letter on a multi-unit part (`unconnected-(U1B-IN-Pad4)`), an unnamed one omits the letter
  (`unconnected-(U1-Pad4)`). Pins with missing numbers keep separate rows and the `-Pad` suffix. A connection on a
  different unit of the same pad takes priority.
- **4.4** A pin row gives its part, the drawn pins and the pads behind it. Pins and pads on no net are in
  the first row of their number. `pins_of` and `pin` find the rows of one part.
- **4.5** `Board::test_points` gives a pin its board net when no pad has the pin. A part that nothing
  else names has its pins at the end of the list, without a component row.

## PV-PRJ-5 Checks

`Project::checks` holds these, followed by the reader's own diagnostics. The codes that analysis finds itself are constants
in `ecad_project::codes`.

| Code | Severity | Meaning |
| --- | --- | --- |
| `model.schematic.invalid-instance` | error | The saved sheet hierarchy has invalid indices. It is rebuilt from the sheets. |
| `model.schematic.instance-limit` | error | The hierarchy was cut at a limit ([LIMITS.md](LIMITS.md)). |
| `UNKNOWN_VARIANT` | error | The design has no variant of the name that was asked for. |
| `AMBIGUOUS_REFERENCE` | warning | Symbols with one designator differ in library id or value, or several footprints use it. |
| `DUPLICATE_REFERENCE` | warning | One unit of a part is placed by two symbols, on any sheets, or by one symbol of a reused sheet that names it in both uses. |
| `BUS_MEMBER_LIMIT` | warning | A bus has too many members or an alias that contains itself; some members are not connected. |
| `SHEET_PATH_LIMIT` | warning | Sheet paths are too long for the net names ([NETS.md](NETS.md), 3.8). |
| `VALUE_MISMATCH` | warning | Schematic and board give different values. |
| `FOOTPRINT_MISMATCH` | warning | Schematic and board give different footprints. |
| `ASSEMBLY_MISMATCH` | warning | Only the schematic or only the board marks a part "do not populate" or "exclude from BOM". |
| `NET_SPLIT` | warning | A schematic net is split over several board nets. |
| `NET_JOINED` | warning | A board net joins several schematic nets. |
| `UNMATCHED_REFERENCE` | info | A part is only in the schematic or only on the board. |

- **5.1** `UNMATCHED_REFERENCE`, `NET_SPLIT` and `NET_JOINED` need both a schematic and a board. A schematic
  with sheets but no parts counts. Parts excluded
  from the board are not reported as missing there.
- **5.2** Checks run after the variant is applied, except `VALUE_MISMATCH`, `FOOTPRINT_MISMATCH` and `ASSEMBLY_MISMATCH`,
  which compare what is saved. Spaces around a value do not count, and neither do the library of a footprint and upper and
  lower case in its name. What only one side gives is no mismatch.
- **5.3** Net names alone may differ between schematic and board; only the grouping of pins counts. An unconnected pin whose pads
  each have an `unconnected-(…)` net of their own on the board, as KiCad gives them, is not split.
- **5.4** Pins from test points count in the net check like pads.
- **5.5** A diagnostic of the reader keeps its file, line, items, layer, place and count.
- **5.6** A check gives the rows of its parts in `components`. A net check names the nets in `nets`, the one it is about
  first, and in `pins` those pins of it that are not where most of the net is, or all when no side has more. `designator`
  is the part of the first of these pins, and the message lists up to five. `VALUE_MISMATCH` and
  `FOOTPRINT_MISMATCH` have both sides in `items`, that of the schematic first.
- **5.7** A footprint that the symbol lists in `ALT_SYMBOLS`, from which Allegro can place any, is no mismatch.
- **5.8** `ASSEMBLY_MISMATCH` looks only at marks that both files can hold. KiCad boards have "do not populate" from file
  version 20230410 on, schematics from 20220914, and both have "exclude from BOM" from KiCad 6 on. Without
  `SourceInfo::board_version` the board counts as old as the schematic. Altium boards have "exclude from BOM" only. EAGLE,
  OrCAD and PADS have neither: the mark of an EAGLE board is that of its current variant.
- **5.9** What any variant of the design gives a part is no mismatch on the board, which can have been saved for it.

## PV-PRJ-6 Features

- **6.1** `serde` (on by default) makes the results serializable.

## PV-PRJ-7 Index

- **7.1** `DesignIndex` finds a part by designator or by symbol, all placements of a
  designator, and the sheets that a part is drawn on. Supply symbols and board-only artwork are no parts.
- **7.2** It gives the net of a drawn pin, wire or label and the shown name of a board net: the name of
  its schematic net, or its own. Of several schematic nets on one board net the one with the
  name of the board net names it, and the board net belongs to that one alone: a pad on the wrong net does not join two
  nets. Without such a name the one with the most pins there names it, then the first in the net list, and the board net
  belongs to all of them. An isolated pin names no board net. `board_net_ids` and `schematic_net` take either name.
  `board_net_ids` borrows the list of board nets and `board_nets` returns an owned copy.
  Looking up a generated net by its original name or its displayed alias gives the same board IDs in board order.
  A board net that has the name of one schematic net and belongs to another is not among the board nets of the first.
- **7.3** `DesignIndex::net_rows` keeps the rows of 4.2, so that they are built once.
- **7.4** `next_mention` finds the first part, pin or net that a text names. Names are whole and spelled as
  in the design, spaces in them included, and the longest wins. A pin follows its part after `.`, `:`, ` pin ` or ` pad `, and
  must exist. Pin numbers also match the longest whole spelling, including punctuation and spaces
  (`U1.A1-2`, `U1 pad EP 1`). A designator that is not final (1.3) is not found.
- **7.5** `board_hit` and `sheet_hit` give the part and the net of an `Owner`, as the drawings name their
  objects, and `board_owners` and `sheet_owners` the objects to highlight for parts and nets. `board_pick`
  says what a click on the board selects: a part, or else the net of the copper there, never both.
  A footprint hole selects its part. Tracks, vias and zones select their net even in a footprint.

- **7.6** `describe_board` and `describe_sheet` give a name for the object that someone points at, in its parts and, with
  `Display`, as a text: `R1 · Pad 3`, `U1 · Pin 3 · Pad 8` for a pin with another pad number, `U1 · Pins 1, 2` for pins that
  are drawn as one, `R1 · Value: 10k`, the net of copper and wires, the text of a label. A sheet that is used
  several times gives the designator of the use that is looked at.
- **7.7** `place_signal` puts a probe (PV-SCH-7.5) where a signal of a circuit simulation is: `V(/out)` on the longest piece
  of wire of its net on the first sheet that has it, `I(Q1:C)` on a pin, by the node that the field
  `Sim.Pins` gives it, or without one by its number and then by its name, and `P(R1)` on a part.
  Only compiled parts have probes. `I(R1)` uses its first pin. An explicit selector that is empty,
  unknown or mapped to a missing pin gives no probe. A pin is one of the unit
  that the symbol shows on that sheet instance. Names match without regard to case and with the letter that SPICE may have in front of a designator. A net is found by its own name
  first, then by the one KiCad gives to ngspice: text markup is taken out, so `V_{OUT}` is `VOUT` and `~{CLK}` is `~CLK`, and
  each of `% ( ) , [ ] < > ~`, a space and any other brace is `_`.

## PV-PRJ-8 Comparing designs

- **8.1** `compare` puts the parts of two designs side by side by designator and lists which of value,
  footprint name, part number and fitted differ. Other footprints on two boards count as another footprint. `compare_matching` limits that list to selected
  designators, keeping the order and component indices of the full comparison.
- **8.2** Of parts that share a designator, equal ones go together first and the rest in order.
- **8.3** `compare_designs` also lists the nets that differ, with the pins that left and came. Nets that share the most pins
  are one net, then those of one name, so a new name is one change without pins. Another generated name is no change.
  Only pins of parts that both designs have count, and none of parts without a final designator.
- **8.4** It marks a part as moved when its place differs by 10 nm or more, or its angle or side differs.

## PV-PRJ-9 Comparing footprints

- **9.1** `compare_footprints` lists what differs between two footprints, such as that of a library and that of a part taken off
  a board (PV-BOARD-14.1): pads by their number, on both sides, and other items as gone and as new. Equal items go
  together first, so that of two pads with one number the one that changed is named.
- **9.2** What counts is where copper, openings, holes and lines are, on every copper layer, within a tolerance. Order, where an
  outline begins, its direction and half turns of a slot do not. A via land removed on one copper layer
  differs from a land removed on another layer. Expansions of mask and paste count when both sides
  give them. A paste ratio counts by the opening it produces on each side, including both axes of a rectangular pad.
  Texts, 3D models and the fills of zones are not compared. Coordinates can be as far apart as their type allows.
