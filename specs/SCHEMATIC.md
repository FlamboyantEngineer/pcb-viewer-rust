# Schematic model

`ecad_model::schematic::Schematic`: sheets, the hierarchy between them and everything drawn on them.
Units, axes and text are in [CONVENTIONS.md](CONVENTIONS.md). How nets come out of it is in
[NETS.md](NETS.md), how it is drawn in [DRAWING.md](DRAWING.md).

Sources: `crates/ecad-model/src/schematic.rs`. Tests: the test module in that file and
`crates/ecad-project/tests/project.rs`.

## PV-SCH-1 Sheets

- **1.1** `Schematic::sheets` holds each sheet file once, the root first.
- **1.2** `Sheet::paper` is the paper size, `None` when unknown. `paper_origin` is its lower left
  corner.
- **1.3** `title_block` uses the keys `title`, `revision`, `date`, `company`, `comment1` to
  `comment9`, `sheet_number` and `sheet_count`, and for Altium's title block `document_number` and
  `drawn_by`. They hold resolved values. Other keys are the source's own.
- **1.4** `instance_pages` holds the page number and the displayed path of each sheet instance by its path. Use
  `set_instance_page`, `page_number_in` and `display_path_in`. Older files have them in the title block, under
  `sheet_number:<path>` and `sheet_path:<path>`; these still count.
- **1.5** `frame` describes the page border: border, title block, zones, margin, colour, text size.
  `None` leaves the choice to the drawing style.
- **1.6** `content_bbox()` is the box of the drawn items, `page_bbox()` that of the paper, or of the items
  when the paper is unknown. Drawn items include pictures, text boxes, junctions, no-connects,
  harness connectors, label artwork and sheet entries; a text counts with its anchor.
- **1.7** `Schematic::sheet_title` is the title of a sheet as its title block shows it, with `${NAME}` and `=Name` filled in. There
  is none when it is empty, a placeholder, or names something unknown or itself.

## PV-SCH-2 Hierarchy

- **2.1** `Schematic::instances` lists every use of every sheet. The first is the root with path `/`.
  A child's path adds `/` and the sheet symbol's `uid`, or its name, or `?` when both are empty.
  Paths are unique: one that is taken gets the suffix ` #2`, ` #3`, … in instance order. Read
  paths from `instances`; do not build them from names.
- **2.2** Sheets that no sheet symbol uses become further roots with the path `/<name>`.
- **2.3** `build_instances` finds a child by file name: the exact one first, then without regard to
  case when just one file fits, and by the file's base name when that is unique.
  `try_build_instances_by_path` does not use base names. Slashes match either way.
- **2.4** A sheet that would contain itself is skipped.
- **2.5** Limits: 65 536 instances, 64 MiB of names and paths and 8 million ancestor checks. Past one
  of them `try_build_instances` returns `HierarchyTooLarge` and every sheet is listed once as a root.
- **2.6** `Design::ensure_instances` builds the list again when it is empty or has invalid indices, by complete path for KiCad
  and Altium. A valid list stays. What was wrong is a diagnostic:
  `model.schematic.invalid-instance`, `model.schematic.instance-limit`.
- **2.7** `Design::variant` finds a variant by its exact name, then without regard to case.
- **2.8** `Schematic::instance_titles` names every use of every sheet for a list. Names that several uses have get those of the
  sheets above in front (`Main / Left / Port`), and a number when they are still the same. No two are equal.

## PV-SCH-3 Symbols

- **3.1** `SchSymbol::graphics`, `pins` and `fields` are in sheet coordinates, already turned and
  mirrored. `rotation`, `mirror_x` and `mirror_y` only record how: first the rotation, then
  `mirror_x` changes the sign of Y and `mirror_y` that of X.
- **3.2** `unit` counts from 1. `unit_count` is 0 when unknown.
- **3.3** On a sheet used several times a symbol has values per instance path:
  `instance_designators`, `instance_units` and `instance_states`. `designator_in`, `unit_in`,
  `states_in`, `pins_in` and `graphics_in` pick them and fall back to the symbol's own.
- **3.4** `power` marks a supply symbol. It is no part; it names a net through a label.
- **3.5** `footprint` may keep a library prefix. Compare the part after the last `:`.
- **3.6** `Field::role` marks reference, value, footprint and datasheet. Hidden fields stay in the
  list with `text.visible == false`.
- **3.7** `simulation` carries a SPICE model reference as read. Nothing here runs a simulation.
  `simulation_pairs` reads assignments in `Sim.Pins` and `Sim.Params`. Either side may contain spaces,
  equals signs and escaped quotes inside double quotes. Spaces around the separator are optional.
  A word without an assignment is skipped. `write_simulation_word` quotes a key or value for the same format.
- **3.8** `fields::part_number`, `manufacturer` and `description` pick the property that says so, best name first and not in the
  order of the alphabet. Case, spaces and signs in a name do not count, and values that are empty or `~` are passed over.
  The part number is `MPN`, then the manufacturer part number, then a plain part number. `MFN` is a manufacturer.
  `fields::find` does the same with the names that a program gives it.
- **3.9** `SchSymbol::units` gives each unit as a symbol of its own.
- **3.10** `SchSymbol::local_to_sheet` and `direction_to_sheet` apply 3.1 to a point and a direction of the library symbol;
  `sheet_to_local` and `direction_to_local` are their inverses.
- **3.11** `alternate_footprints` lists the other footprints that a part can have, in the order of the source.
- **3.12** `SchSymbol::custom` and `Pin::custom` hold properties that the tool keeps without drawing them (KiCad 11
  `custom_property`), as text by name: `own` those of the placed object, `library` those of the library symbol or pin as the design
  holds it. A symbol of a library has only the latter. What they mean is in [ELECTRICAL.md](ELECTRICAL.md).

## PV-SCH-4 Pins

- **4.1** `Pin::position` is the connection point, the outer end. `direction` points from there to
  the body and `length` leads to it.
- **4.2** `Pin::number` is what the sheet shows. `pad_numbers()` gives the physical pads: the
  mapping when there is one, otherwise the number itself.
- **4.3** `hidden_net` names the net of a hidden pin. Without it a hidden power input joins the net
  of its own name (PV-NET-2.6).
- **4.4** `name_offset` is the distance of the name inside the body. In the KiCad style 0 draws the
  name outside, above the pin, and the number below it. In the Altium style the distance counts from
  the body end for any sign and the number stays above the pin, whatever mark the pin carries.
- **4.5** Decorations are line, inverted, clock, inverted clock, input low, output low, falling edge
  clock, clock low and non-logic.
- **4.6** Every name that is not empty is drawn, `~` too: a reader empties the placeholder of older
  files.
- **4.7** A KiCad stacked pin is one drawn pin for several numbers. The model has a pin for each number,
  one after the other in one place, and `Pin::stack` of the first says what the sheet writes: the items of
  the list as written, how many numbers they are, and how much of it is shown (`StackDisplay`).
- **4.8** `SchSymbol::pads_label` gives the pads of a pin that has several as a text to read (`1, 2, 5-6`),
  from its mapping or from the stack it is in, and nothing for a pin with one pad.
- **4.9** `Pin::description` is what the library says that the pin does.
- **4.10** Separate pins in one place, of which at least one is visible, are connected as one, and `stack_of` and
  `pads_label` give all their numbers for each of them, in order and with three or more in a row as a range.
  Hidden pins that name a net of their own, by `hidden_net` or as a supply input with another name, are not
  among them. The model keeps the pins as the file has them.

## PV-SCH-5 Wires, buses and labels

- **5.1** `Wire` is a polyline. Wires, buses, harness trunks and bus entries are separate lists.
- **5.2** A width of 0 draws at the style's own line width.
- **5.3** `LabelKind` is local, global, hierarchical, power, sheet pin or directive. A local label
  with a power shape is a supply that is local to its sheet.
- **5.4** A global label with an outline shape is a port.
- **5.5** `NetLabel::graphics` holds the drawn symbol, when the source gives one. `artwork_text()`
  then places the name; a power port keeps that place when its label is local (5.3). `parameters` keeps
  directive values such as a net class.
- **5.6** `bus_aliases` maps a name to its members.
- **5.7** `HarnessConnector` joins a trunk to single wires: `position` meets the trunk, each entry's
  position a wire.
- **5.8** `NetLabel::uid` is the id of the source tool, and `NetLabel::custom` holds properties as in 3.12, for labels, directives
  and sheet entries.

## PV-SCH-6 Sheet symbols

- **6.1** `SheetSymbol::position` is the upper left corner. The symbol extends right and down by
  `size`.
- **6.2** `pins` are its sheet entries. They join a hierarchical label or port of the same name in
  the child.

## PV-SCH-7 Other items

- **7.1** `SchTextBox` wraps its text inside the box less its margins. Its rotation is 0° or 90°.
- **7.2** `SchArea` is a compile mask, a blanket or a rule area. `Sheet::masked(point)` is true inside a
  compile mask; a collapsed mask masks nothing.
- **7.3** `SchImage` holds the bytes and their MIME type, a box, a rotation about its centre and an
  opacity. Opacity that is not finite counts as 1, the rest is clamped to 0 to 1.
- **7.4** `Schematic::labels_name_nets_before_power`, `ports_name_nets` and `higher_level_names_win`
  carry the source's net naming options (PV-NET-3).
- **7.5** `Sheet::probes` are the probes of a circuit simulation: what each measures, its point, name, shown value and
  colour, and whether the simulation leaves it out. `SchSymbol::exclude_from_simulation` is the same for a part.

## Known gaps

- Symbol libraries carry the first unit of each symbol, placed at the origin.
- Electrical rule checks are not part of the model.
