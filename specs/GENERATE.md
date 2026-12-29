# Generators

The crate `ecad-generate`: what programs and generators of parts drawn in copper agree on. What a single generator
makes stands in its own repository.

## PV-GEN-1 Generators

- **1.1** A generator has an id, a title and a summary, a list of parameters and a function that makes a footprint. A
  program lists its generators when it is built.
- **1.2** A parameter has an id, a label, a kind and a default. The kinds are number, whole number, yes or no, one of a list
  of options, text, and rows with parameters of their own. The defaults of all parameters make a part.
- **1.3** A parameter with a condition matters only when another one has a certain value. A form can hide it otherwise.
  Its value is checked all the same.
- **1.4** With `serde`, parameters are written as JSON for the description of a tool, and values are read from JSON.

## PV-GEN-2 Values

- **2.1** `run` gives every parameter without a value its default, also in rows. The generator gets a value of the right
  kind for each.
- **2.2** Values that do not fit are refused before the generator runs, all at once: a parameter that does not exist
  (`generate.unknown-parameter`), another kind (`generate.wrong-type`), a number out of range, not whole or not finite
  (`generate.out-of-range`), an option that does not exist (`generate.unknown-choice`), too few or too many rows
  (`generate.list-length`).
- **2.3** `items` of each such diagnostic is the path of the parameter, such as `layers[2].turns`. The message says what
  fits.
- **2.4** `labels` has the labels of the parameters at such paths, for a program that shows a form.

## PV-GEN-3 Results

- **3.1** The footprint is a board with one component at the origin. Copper has the net of its pad, and `net_ties` names
  the pads that a winding joins ([BOARD.md](BOARD.md), PV-BOARD-4.11).
- **3.2** The terminals are the ends to connect, with the number of the pad and the winding.
- **3.3** Figures are numbers with an id, a label and a unit. A note says what one leaves out.
- **3.4** Values that make no part give errors that name the parameters to change. Warnings come with the part.
- **3.5** `draft` gives a drawing of refused values when the generator can make one, and `at` of an error is the place of
  the fault in it. A generator without drafts gives none.

## PV-GEN-4 The form

`ecad_egui::form` (feature `generate`) shows any generator. Test: `crates/ecad-egui/tests/form.rs`.

- **4.1** `parameter_form` has a section for each group and a field for each parameter that matters with the values. Those
  that few need are in a closed card. It returns whether a value changed.
- **4.2** Only what differs from the defaults is in the values. A text counts with Enter or when
  the user leaves its field.
- **4.3** A list has a card for each row, with buttons to move it up and to remove it, and one to add a copy of the last
  row. It stays within the least and the largest number of rows.
- **4.4** `figure_list` writes a figure with four digits and its unit. What rounds to nothing is `0`, also below zero. The note is in the tooltip.
