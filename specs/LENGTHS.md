# Track lengths

`ecad_model::length` measures routed connections on a board and estimates their delay.

Sources: `crates/ecad-model/src/length/`. Tests: `crates/ecad-model/src/length/tests.rs`.

## PV-LEN-1 What is measured

- **1.1** `compute(board)` gives, for each net, the shortest routed path between the centres of every
  two pads. `Board::update_lengths()` stores the result in `Board::lengths`.
- **1.2** A path adds up: the centre lines of its tracks and arcs, the straight line from a pad or via
  centre to where a track ends inside its copper, the height between copper layers at each layer
  change, and the length inside the package at both ends (`Pad::die`), which is also given alone.
- **1.3** A track end joins a track, pad or via when it lies inside that copper on the same layer,
  within 1 µm.
- **1.4** Copper pours conduct nothing here. Pads joined only by a pour are listed in
  `NetLengths::unrouted`.
- **1.5** Copper that branches off a path is a stub: its length, and the distance from both ends of
  the path to the branch. The unused end of a via barrel is a stub too; the barrels of the two end
  pads are not.
- **1.6** Power nets are listed as skipped. `is_power_net` decides from the net class (`power`, `pwr`,
  `gnd`, `ground`, `supply`) and from the name: rail words, voltages such as `3V3`.
- **1.7** Nets with more than `DEFAULT_MAX_PADS` (64) pads are skipped with
  `SkipReason::TooManyPads`; `compute_with` sets another limit. Nets with more than `MAX_STUB_PADS`
  (32) pads get no stubs.

## PV-LEN-2 Heights

- **2.1** `copper_heights` takes the height of each copper layer from the stack-up.
- **2.2** Without a usable stack-up the copper layers are spread evenly over the board thickness.
  `stackup_copper_heights` returns `None` in that case.

## PV-LEN-3 Delay

- **3.1** Delays are estimates in picoseconds. Outer layers are treated as microstrip (Hammerstad and
  Jensen), inner layers as stripline, via barrels by the permittivity of the dielectric.
- **3.2** A missing permittivity counts as `DEFAULT_DIELECTRIC_CONSTANT` (4.5) and the result is
  marked `assumed`. A single copper layer takes the dielectric on its thicker side.
- **3.3** A package delay is used when given, otherwise estimated from its length.
- **3.4** There is no field solver: neighbouring copper, losses and solder mask do not count.

## PV-LEN-4 Pairs and signals

- **4.1** `infer_diff_pairs` finds pairs by name: `+` and `-`, or `P` and `N`, at the end, also before
  trailing digits or an underscore. Pairs from the source stay as they are.
- **4.2** A pair's result gives both nets' lengths and their difference per segment between two parts.
- **4.3** `XSignal`s are measured from their first to their last pin across the parts between. A
  signal that starts and ends on one part is measured outside that part.
