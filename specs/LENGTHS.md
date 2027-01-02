# Track lengths

`ecad_model::length` measures routed connections on a board and estimates their delay.

Sources: `crates/ecad-model/src/length/`. Tests: `crates/ecad-model/src/length/tests.rs`.

## PV-LEN-1 What is measured

- **1.1** `compute(board)` gives, for each net, the shortest routed path between the centres of every
  two pads. `Board::update_lengths()` stores the result in `Board::lengths`, which is empty until a
  program calls it: measuring takes time and room that most programs have no use for. `compute_nets` measures some nets
  only. `diff_pair_lengths` uses those measurements in board pair order. Pairs missing
  either net have no segments. When routes compete, a
  straight leg inside copper counts 1.5 times where tracks may lead around it, so that the path
  follows the tracks; the leg from a pad or via centre to the end of a track that comes no closer
  counts once.
- **1.2** A path adds up: the centre lines of its tracks and arcs, the straight line from a pad or via
  centre to where a track ends inside its copper, the height between copper layers at each layer
  change, and the length inside the package at both ends (`Pad::die`), which is also given alone.
- **1.3** A track end joins a track, pad or via when it lies inside that copper on the same layer,
  within 1 µm. A track also joins a pad when its centre line crosses the pad's copper, however far from
  the centre: the leg goes to the nearest point of the line in the copper. A via joins a pad or
  another via that its land overlaps on the same layer. Pads whose copper overlaps or touches on a layer are joined from
  centre to centre, as the parts of a land that is drawn as several pads. One of them alone is no stub of the other.
- **1.4** Copper pours conduct nothing here. Pads joined only by a pour are listed in
  `NetLengths::unrouted`.
- **1.5** Copper that branches off a path is a stub: its length, and the distance from both ends of
  the path to the branch. The unused end of a via barrel is a stub too; the barrels of the two end
  pads are not. A second track from pad to pad is a branch like any other, one that repeats a track of
  the path is not. A branch is as long as its tracks and barrels, plus the legs that nothing shorter
  joins already. `rejoins` marks a branch that leaves the path's copper and comes back elsewhere.
- **1.6** Power nets are listed as skipped unless `LengthOptions::skip_power` is false. The test includes
  all classes of the net (`power`, `pwr`, `gnd`, `ground`, `supply`) and the names recognised by `is_power_net`,
  including grounds ([NETS.md](NETS.md), PV-NET-6), rail words and voltages such as `3V3`.
  The name of a signal that controls, measures or reports on a rail (`VBUS_EN`, `3V3_PG`, `12V_FB`) is no rail.
- **1.7** Nets with more than `DEFAULT_MAX_PADS` (64) pads are skipped with
  `SkipReason::TooManyPads`; `compute_with` sets another limit. Nets with more than `MAX_STUB_PADS`
  (32) pads get no stubs.
  Every pair lists the tracks of its own path, so a net's result holds up to 2,016 such lists: 64 pads
  on one route of 20,000 tracks take about 160 MB.
- **1.8** A track end or a via joins at most the 32 nearest tracks and 32 nearest vias of one size that
  it lies on. `NetLengths::joints_limited` is set when there were more.
- **1.9** `NetLengths::floating_tracks` lists every track of the net that reaches no pad, closed rings
  and dots included.
- **1.10** `NetLengths::stubs_measured` is false for a net on which no stubs were searched: an empty list says nothing then.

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
- **3.4** These delays do not use the field solver of [IMPEDANCE.md](IMPEDANCE.md): neighbouring copper, losses and solder mask do not count.

## PV-LEN-4 Pairs and signals

- **4.1** `infer_diff_pairs` finds pairs by name: `+` and `-`, or `P` and `N`, at the end, also before
  trailing digits or an underscore. The first net of each name wins, as in PV-BOARD-3.2.
  A power net on either side prevents inference. Pairs from the source stay as they are.
- **4.2** A pair's result gives both nets' lengths and their difference per segment between two parts.
- **4.3** `XSignal`s are measured from their first to their last pin across the parts between. A
  signal that starts and ends on one part is measured outside that part.
- **4.4** `length::rows` lists the measurements as rows, each with the pair, signal, rule or net it belongs to. A signal of one pin
  has no length and no row. A row gives its nets and parts and can be searched by name, including the names of all
  classes of each net. A signal includes the nets of
  both pads of every hop, even when it ends across a series part. A rule includes the nets of its named signals.
  `Row::touches` also finds the parts
  on the nets of a row without measured ends. On a board that was not measured only the rules have rows.
