# Electrical properties

Spectra, edges, swings, impedances and noise budgets of pins, parts and nets: `ecad_model::electrical` (feature `electrical`)
reads and resolves them for one object or net, and `ecad_project::electrical` (feature `electrical`) for a whole design.

The keys, their units and meanings are the contract in
[EM-AWARE](https://github.com/FlamboyantEngineer/kicad-tools-rust/blob/dev/specs/EM-AWARE.md) of kicad-tools-rust. This page says
how this repository carries it out. The readers, the router and the apps use this code and have no second parser or order of
precedence.

Sources: `crates/ecad-model/src/electrical.rs` and `electrical/`, `crates/ecad-project/src/electrical.rs` and `electrical/`.
Tests: `crates/ecad-model/tests/electrical.rs`, `crates/ecad-project/tests/electrical.rs` and `electrical_golden.rs`.

A value that nobody gave is missing, never 0. Nothing here changes a design.

## PV-EM-1 Reading one object

Carries out KT-EM-1.1 to 1.5, EM-PC-06 and EM-PC-07.

- **1.1** `Property` has the 32 fields of version 1. Keys are `em.v1.<field>`, case-sensitive. An unknown field of version 1 and a
  key of another version (`em.v` and a figure) are reported and stay in the design. All other keys belong to others.
- **1.2** `Value::parse` reads the JSON text of a property and `Value::text` writes the canonical one: the shortest digits that
  read back the same, whole numbers below 2^53 without a point, no spaces, members in the order of the contract and unknown ones
  after them in alphabetical order. Minus zero is zero. Canonical text stays as it is through both.
- **1.3** Unknown members of a band and of evidence are kept. A whole number in them above 64 bits becomes a double when the value
  is written again.
- **1.4** Text that is no value of its property is a fault, and the text stays. That includes numbers with units, `NaN`, a number
  beyond the range of a double or so small that it would read as 0, a member that is there twice, and a word written as an
  object. `null` counts as missing.
- **1.5** A spectrum keeps its bands in their order. A band without a level has none, and `Band::level()` answers 1 for it.
  An empty spectrum says that there are no bands.
- **1.6** The text of a value or of its evidence has at most 65 536 bytes (`MAX_TEXT`) and a spectrum at most 256 bands
  (`MAX_BANDS`). Both the input and canonical spelling must fit. `Value::check` refuses a value whose text could not be read
  again, including extra band members that reuse the name of a known field.
- **1.7** Evidence (`em.v1.<field>__meta`) goes with its value. Evidence without a value is a fault. Evidence that cannot be read
  is one too, and the value stays without it.
- **1.8** Values of one object that do not go together are reported and kept: a high level below the low one, a high threshold
  below the low one, and an edge basis `other` whose evidence has no conditions.

## PV-EM-2 Choosing between objects

Carries out KT-EM-2.2. `resolve` is pure and its answer does not depend on the order of its input.

- **2.1** Each property is taken from the strongest object that states a valid value: placed pin, placed symbol, library pin,
  library symbol, class default, in that order, and above them all a statement for the net. The answer names the objects it
  comes from and lists the weaker values.
- **2.2** Objects of one rank that state different values are a conflict: the property has no value, and the answer has all of
  them. A level of 1 and a missing one are equal.
- **2.3** For a whole net count the spectra, the repetition frequency, the noise budget, the target impedances, the operating mode
  and the three weights. A label that states anything else has the fault `wrong_scope`. A class default can state it: it then
  holds for the pins on the net, and defaults that disagree are a conflict of the net.
- **2.4** The values in force are compared as in 1.8, so that a level of the library and one of the placed pin are too.
- **2.5** The type of a pin in the schematic is the weakest source and gives only its role: output, open collector and open emitter
  drive, an input receives, bidirectional and three-state do both, power pins are supplies, and other types say nothing.
  A supply pin takes from its symbol only what concerns the part (supplies, mode, drive and slew setting, IBIS file and
  component). So a default of the symbol does not make the ground pin a source. A pin is a supply when its own role says so,
  or when it has none, its type says so and no signal is stated for the pin itself.

## PV-EM-3 A whole net

Carries out the envelopes of KT-EM-2.2 and AR-EM-3. `NetElectrical` is what the router takes, and it reads and writes JSON.

- **3.1** As a source a net has the largest steps, the shortest edges, the lowest source impedance and the highest repetition
  frequency of its drivers. As a victim it has the smallest noise budget, the highest load impedance and the lowest input
  capacitance of its receivers. These can come from different pins and are no state that one pin was measured in. What the net
  itself states stands in place of its pins.
- **3.2** A stated role decides what a pin does. Without one its type and the values stated for the pin itself tell, and those of
  its symbol when neither does. Statements for the net never do.
- **3.3** `from` names the objects of each value, and `assumptions` what it rests on: several drivers or receivers, edges measured
  differently, a step from two levels, a guess, or a driver or receiver without a value that others state.
  When the largest step overflows a double, the step stays unknown with the assumption `partly_unknown`.
- **3.4** One pin in conflict leaves the property of the net unknown and lists it in `conflicts`, since its value could be the
  worst. Pins that state different target impedances are a conflict too. Impedances are never averaged.
- **3.5** A receiver without a noise budget has the distance from the levels of all drivers to its thresholds, when all of them are
  known. When nothing is left, the net has no budget and the assumption `no_noise_margin`.
- **3.6** The default of a class counts for a net where neither the net nor its pins state the property. A second pin
  inheriting that default does not contribute it to the net. A default for an endpoint alone, such as an edge time, still
  applies to each pin that lacks its own value.
- **3.7** The spectrum has the bands of all drivers, each once, by frequency. Overlapping bands stay apart and are not added up.
  Above 256 the nearest are joined, by the ratio of their frequencies: the result covers all of them with the highest level and
  has the assumption `bands_joined`. Ratios also apply below 1 Hz. A gap from DC has infinite ratio.
- **3.8** The weight of a part as a source counts for the nets that it drives and its weight as a victim for those it listens to.
  A weight that a pin states counts always. The largest one counts.
- **3.9** `NetElectrical::check` says whether values from elsewhere are possible ones. `is_empty` is true when there are
  neither values nor conflicts. Values count even when the request lacks a `from` entry.

## PV-EM-4 A whole design

Carries out KT-EM-2.1 to 2.4 on the side of the model, EM-PC-01, EM-PC-03, EM-PC-04 and the lookups for EM-PC-12 and EM-PC-13.

- **4.1** `Electrical::analyze` takes a design and its `Project` and uses the nets, parts and pins of that analysis. It has the
  values of each part, pin and net, and gives the same answer each time, in the order of the project.
- **4.2** Labels, directives and sheet entries state for the net they are on, whether it has a name or not. Joined labels are all
  sources of their net. One that is on no net with a pin has the fault `unattached`. The net lists all of them, and a pin one of those that
  state the same.
- **4.3** A directive that assigns a net class (`Netclass`, `Net Class Name` or `ClassName` with a value) states class defaults, and
  any other directive annotates its net. The defaults hold for the net that the directive is on and not for other nets of the
  class. What is stated on a bus is a default for each of its nets.
- **4.4** A power symbol names a net as a label does: its own properties are those of the net, those of its library symbol are
  defaults, and it is no end of the net. All pins on a net with a power symbol, or with the name of a ground (PV-NET-6), are
  supply pins as to their type. A power symbol suffices even when the net has no separate power label.
- **4.5** `pin` answers for a drawn pin, `pad` for a pad of the board, `part` for a component, `net` for a name in the schematic,
  `board_net` and `board_net_named` for a net of the board, which may have another name. A pad without a pin has no values of
  its own, and a pin without a pad has them. A net of the board that joins several nets has the values of the one with its name,
  else none and the fault `ambiguous_net`.
- **4.6** One number of a part on one net is one end of it, however many units show it, and so are pins of one name in one place.
  A pin has the values of the unit that shows it. A part has those of all its units, and where they differ a conflict.
- **4.7** Each use of a sheet has its own pins and nets, also when the parts have the same designator in all of them.
- **4.8** `faults` lists what is wrong with its place: a part, pin, net, library symbol or none of them. A fault has the key, the
  reason and for each object its rank, sheet path, id of the source tool and pin number. It is listed once, not for each pin of
  the part or net.
- **4.9** `basis` says whether there was a schematic, a symbol library or neither. Without a schematic no net has a value.
  Without a property nothing has one: the type of a pin alone does not count. `coverage` counts nets, pins and nets of the board
  with and without values, conflicts and faults. A pin with only unresolved conflicts and its type has no value.
- **4.10** A part that the variant does not fit, or that is not meant for the board, counts for no net, and its pins can still be
  asked for. When the variant fits another part, what the library says of the drawn one is left out and `other_part` is
  reported.
- **4.11** `revision` is a hash of 64 bits over all that the answers depend on: keys and texts of the contract, parts, pins, nets and
  the join to the board. Another revision means that values are stale. Properties of others, texts and places do not change it.
- **4.12** `library_values` answers for one symbol of a library with the pins of all its units.
- **4.13** `requests` gives the `NetElectrical` of each net with values by its name in the schematic, `board_requests` by the net of
  the board.

## PV-EM-5 Shared files

Carries out KT-EM-3.3, AR-EM-19 and EM-PC-02.

- **5.1** `crates/ecad-project/tests/data/electrical/` has an invented design (`design.json`, PV-JSON), all that follows from it
  (`resolved.json`) and the `NetElectrical` of each net by name (`requests.json`). It has a driver with two loads and different
  noise budgets, a net with a spectrum from its label, two drivers on one net, labels that disagree, a PWM line with an edge band
  and a tone, levels given and missing, a zero, an unknown key, a wrong value and a sheet used twice.
- **5.2** kicad-tools-rust, pcb-autorouter-rust and PCB Copilot read these files in their tests. A change of them is a change for all
  of them. `ECAD_WRITE_GOLDEN=1` writes them again when the test `electrical_golden` runs.

## Known gaps

- A directive on the border of a rule area states nothing for the nets inside, and is reported as `unattached`.
- What is stated on an Altium signal harness does not reach its nets.
- Whether the copy of a library symbol in a design is older than the library is for the reader to find out.
- The steps of several drivers that switch together are not added up.
