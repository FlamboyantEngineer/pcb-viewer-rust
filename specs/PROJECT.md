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
  footprint also when the symbol names none.
- **1.6** "Do not populate" and "exclude from BOM" hold when the schematic or the board says so.

- **1.7** `ComponentRow::part_number`, `manufacturer` and `description` read the fields of the part
  ([SCHEMATIC.md](SCHEMATIC.md), 3.8) with the variant applied.

## PV-PRJ-2 Variants

- **2.1** The variant is chosen by its exact name, then without regard to case. An unknown name gives
  the design as drawn.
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

## PV-PRJ-4 Pins and nets

- **4.1** Each pin has its schematic net and the net of its pads on the board, by pad number
  (`Pin::pad_numbers`). When the pins or pads of one number are on different nets, there is a row for
  each net: equal names side by side, the others with the first net of the other side. Pins without a
  number have a row each.
- **4.2** `net_rows` lists the nets with their pins, and the board's nets that no pin is on, in natural
  order. A board net without pins joins the schematic net of its name. `net_mismatches` runs the net check of PV-PRJ-5 alone,
  `nets_of` gives the nets of one part, and `component` finds a row by designator.
- **4.3** An isolated KiCad pin on an annotated part gets an `unconnected-` net name in the pin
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

`Project::checks` holds these, followed by the reader's own diagnostics:

| Code | Severity | Meaning |
| --- | --- | --- |
| `model.schematic.invalid-instance` | error | The saved sheet hierarchy has invalid indices. It is rebuilt from the sheets. |
| `model.schematic.instance-limit` | error | The hierarchy was cut at a limit ([LIMITS.md](LIMITS.md)). |
| `AMBIGUOUS_REFERENCE` | warning | Symbols with one designator differ in library id or value, or several footprints use it. |
| `DUPLICATE_REFERENCE` | warning | One unit of a part is placed by two symbols, on any sheets, or by one symbol of a reused sheet that names it in both uses. |
| `BUS_MEMBER_LIMIT` | warning | A bus has too many members or an alias that contains itself; some members are not connected. |
| `SHEET_PATH_LIMIT` | warning | Sheet paths are too long for the net names ([NETS.md](NETS.md), 3.8). |
| `VALUE_MISMATCH` | warning | Schematic and board give different values. |
| `NET_MISMATCH` | warning | A schematic net is split over several board nets, or a board net joins several schematic nets. |
| `UNMATCHED_REFERENCE` | info | A part is only in the schematic or only on the board. |

- **5.1** `UNMATCHED_REFERENCE` and `NET_MISMATCH` need both a schematic and a board. A schematic
  with sheets but no parts counts. Parts excluded
  from the board are not reported as missing there.
- **5.2** Checks run after the variant is applied, except `VALUE_MISMATCH`, which compares the saved
  values.
- **5.3** Net names alone may differ between schematic and board; only the grouping of pins counts.
- **5.4** Pins from test points count in the net check like pads.
- **5.5** A diagnostic of the reader keeps its file, line, items, layer, place and count.

## PV-PRJ-6 Features

- **6.1** `serde` (on by default) makes the results serializable.

## PV-PRJ-7 Index

- **7.1** `DesignIndex` finds a part by designator, by symbol or by placement, all placements of a
  designator, and the sheets that a part is drawn on. Supply symbols and board-only artwork are no parts.
- **7.2** It gives the net of a drawn pin, wire or label and the shown name of a board net: the name of
  its schematic net, or its own. Of several schematic nets on one board net the first in the net list
  names it. An isolated pin names no board net. `board_nets` and `schematic_net` take either name.
- **7.3** `DesignIndex::net_rows` keeps the rows of 4.2, so that they are built once.
- **7.4** `next_mention` finds the first part, pin or net that a text names. Names are whole and spelled as
  in the design, and the longest wins. A pin follows its part after `.`, `:`, ` pin ` or ` pad `, and
  must exist. A designator that is not final (1.3) is not found.
- **7.5** `board_hit` and `sheet_hit` give the part and the net of an `Owner`, as the drawings name their
  objects, and `board_owners` and `sheet_owners` the objects to highlight for parts and nets. `board_pick`
  says what a click on the board selects: a part, or else the net of the copper there, never both.

## PV-PRJ-8 Comparing designs

- **8.1** `compare` puts the parts of two designs side by side by designator and lists which of value,
  footprint name, part number and fitted differ.
- **8.2** Of parts that share a designator, equal ones go together first and the rest in order.
