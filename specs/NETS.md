# Schematic nets

How `ecad-project` joins wires, pins and labels into nets, names them and follows labels between
sheets. The items come from [SCHEMATIC.md](SCHEMATIC.md); [PROJECT.md](PROJECT.md) uses the result.

Sources: `crates/ecad-project/src/connectivity.rs` and its neighbours. Tests:
`crates/ecad-project/tests/project.rs`.

## PV-NET-1 What touches

- **1.1** Points must be equal to the nanometre. There is no snapping.
- **1.2** The end of a wire joins a wire it lies on. Two wires that only cross join where a junction
  lies on the crossing. The same holds for buses.
- **1.3** A pin, label, supply or sheet entry joins a wire when its connection point lies anywhere on
  the wire. Items at one point join each other.
- **1.4** Compile masks leave out: a symbol whose origin and pins all lie inside, a wire or bus whose corners all
  lie inside, and labels, junctions and sheet entries by their connection point.
- **1.5** Pins stacked under a "no connect" mark, with no wire or label there, stay separate.

## PV-NET-2 What joins by name

- **2.1** Local and hierarchical labels of one name join within one sheet instance.
- **2.2** Global labels and supplies of one name join across the design. On one sheet a local or
  hierarchical label also joins a global name written the same. The members of a global bus label
  or port are global names too.
- **2.3** A hierarchical label joins the sheet entry of the same name on the sheet symbol that places
  the instance. The members of a bus entry join only through such a label.
- **2.4** Names match exactly. With `NetRules::ports_ignore_case` (Altium) a sheet entry also matches a port
  in another letter case when that match is unique among the unmasked entries and ports at that sheet boundary.
- **2.5** With `NetRules::ported_supply_is_local` (Altium) a supply wired to a port of a child sheet is local to that
  sheet.
- **2.6** A hidden pin joins the global net in `hidden_net`. Without one, a hidden power input joins the
  net of its pin name. Pins of supply symbols do neither.
- **2.7** Harness members join by harness type and member name, without regard to case, along the
  trunk and through ports and sheet entries.
- **2.8** A net without any pin, and a single pin without a name on its net, are not listed. A pin on a
  port that names no net is. Pins of supply symbols and of symbols whose designator starts with `#`
  do not count here. [PROJECT.md](PROJECT.md) 4.3 names lone pins in the pin table.

## PV-NET-3 Names

- **3.1** The strongest name on a net wins, in this order: global label; local label when
  `labels_name_nets_before_power` is set; supply and hidden supply pin; supply that is local to
  its sheet with `NetRules::local_power_before_label` (all but Altium); local label; hierarchical label; port when `ports_name_nets` is `Some(true)`.
- **3.2** Among equal local and hierarchical names the name on the sheet nearest the root wins, or the farthest when
  `higher_level_names_win` is `Some(false)`. When it is `None`, the level counts only with
  `NetRules::shallow_names_win` (all but Altium). Then the first in alphabetical order. Global labels and
  supplies have a level only when `higher_level_names_win` is set; otherwise the alphabet decides
  between them.
- **3.3** With `ports_name_nets` `None` a port counts as a global label; with `Some(false)` it names
  nothing.
- **3.4** Local and hierarchical names carry the readable path of their sheet instance: `/SDA` on the
  root, `/child/SDA` below; a sheet without a name is `?`. With `LocalPath::WhenAmbiguous` (all but KiCad) the path is
  left out while the name stands for one net. A label on a sheet that is used several times is then `SDA_CH1`, with the
  name of the sheet instance.
- **3.5** A net without a name gets a name from its pins, in the form that `NetRules::generated` says. Pins of supply symbols and flags (`#FLG1`)
  are passed over while there is another pin.
  - KiCad prefers a unique pin name over a numbered one, then the first candidate in alphabetical
    order. A named pin includes its unit letter on a multi-unit part (`Net-(U1A-IN)`; the units after
    `Z` are `AA`, `AB` and so on). A repeated name also gets a pad number
    (`Net-(U1A-IN-Pad2)`). A pin without a distinct name omits the letter (`Net-(U1-Pad2)`).
  - Altium: `NetR1_2`;
  - other sources: `Net-(R1-Pad2)`.
- **3.6** All nets have different names. A generated name that repeats gets the instance path in front,
  then ` #2`, ` #3` and so on. A label keeps its name before an equal generated one. Sheets whose
  readable paths are equal are told apart in the path, `/io/SDA` and `/io #2/SDA`; other equal names
  are numbered in the order of their first pin.
- **3.7** A net that carries a bus member is named after that member of the bus's strongest name. A
  member that this name does not have is named by the next one that has it.
- **3.8** A sheet path longer than 4096 bytes, or beyond 64 MiB of paths, is written as the number of the
  sheet instance, `/#12/`, and reported (`SHEET_PATH_LIMIT`).
- **3.9** `Schematic::net_rules` holds these rules as data, so that the reader of any tool can say how its names work.
  Without it the rules are those of the source tool, `NetRules::of`. The options that a project can choose
  (`labels_name_nets_before_power`, `ports_name_nets`, `higher_level_names_win`) stay beside it.
- **3.10** With `NetRules::board_spelling` (Altium) a net takes the spelling of the board net whose name differs only in
  letter case, when each side has one such net.

## PV-NET-4 Buses

- **4.1** `D[0..7]` is a vector: `D0` to `D7`, counted upwards also when written `D[7..0]`. Its form is

  ```text
  vector = name "[" digits ".." digits "]" { "+" | "-" | "P" | "N" }
  ```

  - The signs after the range are added to every member: `TX[0..1]P` is `TX0P` and `TX1P`.
  - The name holds no space, no `]` and no braces but those of text markup, `~{…}`, `_{…}` or `^{…}`.
  - Markup may close after the range; then it wraps each member: `~{BE[0..1]}` is `~{BE0}` and
    `~{BE1}`. Markup that holds nothing but the range is left out: `D_{[0..1]}` is `D0` and `D1`.
  - When a bound has a leading zero, the indices are padded to the longer bound: `A[08..10]`.
  - A range may span up to 1024 steps. A range with equal ends is no vector.
- **4.2** `USB{DP DN}` is a group with the members `USB.DP` and `USB.DN`, matched by member name. Its
  form is

  ```text
  group = [ name ] "{" member { ( " " | "," ) member } "}"
  ```

  - The name holds no space, no brackets and no braces but those of markup. Without a name the
    members have no prefix.
  - The first brace that is not markup opens the group and the one that matches it ends it. A brace
    pair inside that is not markup makes the text a plain name.
- **4.3** `Sheet::bus_aliases` expands inside groups: first those of the sheet, then those of the other
  sheets.
- **4.4** Vectors join by position, groups by name, whichever name the bus takes; a vector meets a group
  by name. Nesting stops at depth 8 and a bus at 4096 members. An alias inside itself adds nothing.
  Members left out are reported (`BUS_MEMBER_LIMIT`).
- **4.5** Sheet entries are no labels: two buses whose entries read the same stay apart. The members of
  a bus that has only entries join the plain labels of their name on the sheet. When another bus of the
  sheet has a member of that name too, a label joins only the bus that its wire leaves, by a bus entry
  or by an end on the bus.
- **4.6** Of several names of one kind on a bus, those whose members a larger one holds are passed over;
  the first of the others in alphabetical order names the bus. The order in the file does not count.

## PV-NET-5 Navigation

- **5.1** `label_links` lists where a label, port or sheet entry of a design leads on other sheets.
  A global label also leads to the global supplies of its name, and back. A supply confined by a child port (2.5) links only within that sheet instance.
  It uses the rules of the design, as project analysis does. A masked label or entry gives no links
  and is never a target.
- **5.2** `child_instance` gives the sheet instance behind a sheet symbol.
- **5.3** Each net lists its wires and labels with their sheet instance, so that a view can highlight
  it.
- **5.4** `natural_cmp` sorts names with numbers by value: `R2` before `R10`.
- **5.5** `schematic_nets` gives the nets of a design without the rest of the analysis. They are those of
  `Project::nets`.

## PV-NET-6 Names of grounds

- **6.1** `nets::is_ground` is the one rule for which net is a ground. It looks at the name below its sheet path, in any case:
  `GND` or `VSS` with up to three letters or a word such as `CHASSIS` before it and a letter or a word such as `IO` after it,
  `GROUND`, `EARTH` and `0V`, also with digits or with other words beside them (`GND_ISO`).
- **6.2** A name that says it is a signal about the ground (`GND_SENSE`, `GND_DET`), a longer word that contains one
  (`MONITORGND`), and the net of an unconnected pin (`unconnected-(…)`) are no grounds. A net that the tool named after a
  connected ground pin (`Net-(U1-AGND)`) is one.

## Known gaps

- There is no electrical rule check: two outputs on one net are not reported.
- Net classes on schematic directives are kept as text and do not reach the net list.
