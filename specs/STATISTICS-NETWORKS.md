# Board statistics: networks and nets

`Measurements::networks` and `DetailedStatistics::networks` count the networks of connected copper and give the copper,
lengths, clearances and test access of each net. The areas are those of [STATISTICS.md](STATISTICS.md).

Sources: `crates/ecad-model/src/statistics/networks.rs`, `fabric.rs` and `plating.rs`. Tests:
`crates/ecad-model/tests/statistics/networks.rs`.

## PV-STAT-22 Networks and nets

- **22.1** A network is finished copper that hangs together: a connected piece on a layer, with all pieces that plated
  holes and plated edges join to it. A plated hole joins the pieces that touch it, within 1 µm, on the copper layers of
  its span. A wider unplated hole at the same centre is a back drill, and takes the wall away on the layers of its own
  span. A hole of which the source does not say whether it is plated (`Evidence::Unknown`) is an uncertain join (22.13).
  A finished diameter below that of the tool, and the functions via, microvia and castellated hole, show that a hole is
  plated. This needs no nets, so artwork without any has networks too. A network is named when any of its copper has a
  known net, and else anonymous. A net tie makes one network of several nets. A plated edge without a place on the board
  (21.3) joins nothing, and the note `plated-edge` counts it.
- **22.2** A pin is a number of a part: that of a pad, of a `LandRecord`, or of a record in `Board::test_points`. A pad
  names its part by index, so parts with one designator or without any are told apart. A record names it by its
  designator: that of the nearest pad with this designator and number, or else a part of its own. Several pads with one
  number are one pin. A pin is on the network of its pad, or of the copper at its place. Where that is only copper of
  other nets than that of the pin, the pin is on the copper of its net if all of that is one network, and else on none.
  For named and for anonymous networks `single_pin` counts those with one pin and `isolated` those with none, such as
  loose pieces of a pour, mounting pads and drawings in copper. Both are `None` when the source has no pins.
- **22.3** `named_nets` counts the nets of the source that have a name, `single_pin_nets` those with one pin, and
  `divided_nets` those whose pins are in more than one network. `NetStatistics::islands` counts the networks with copper
  of the net. 22.14 says how uncertain joins count in each.
- **22.4** Each net of the source has a row, also one without copper. Its pads are those of the board and the lands that
  the reader recorded, as far as they are pads by PV-STAT-23.3. The lands of artwork around one plated hole are one pad,
  also where the hole is not in their middle. `pads` is `None` when the source has neither. A plated hole is on the net
  of the pads and vias that describe it (22.17), or else on the only known net of the copper that it joins. PV-STAT-16.1
  says whether a hole of artwork is a via. `vias` is `None` when a plated hole on the net can be either. `plated_holes`
  counts all that are known to be plated, and `holes_of_unknown_plating` the others that are not known to be unplated.
- **22.5** The copper of a net is finished copper: on the board, without holes, with overlaps counted once. Exposed copper
  is its part in the openings of the solder mask (PV-STAT-2.2). The volume in the layers is the area times the thickness
  in the stack-up, without the caps of holes. It is `None` when that of one layer is unknown or filled in by the reader,
  or differs between areas with stacks of their own. The volume in holes is that of their walls and caps as in
  PV-STAT-21.3, so on the board only, and all nets have what the board has in its holes. It is `None` when one wall or cap
  is unknown, or the layers that a hole on the net reaches. Copper on plated edges counts for no net. Copper in an area
  without solder mask (2.7) is exposed.
- **22.6** The routed length is the sum of the centre lines of the conductors of PV-STAT-11.6 to 11.8, so lines that
  paint an area add nothing. Power nets count too, unlike in PV-LEN. Zones and filled shapes have no centre line and add
  nothing, and lines drawn twice count twice. The vertical length is the sum over all plated holes on the net, those of
  components as well, of the way from the middle of the first copper layer that the wall reaches to that of the last. It
  is `None` without a complete stack-up whose thicknesses the source gives, and when it is unknown of a hole on the net
  whether it is plated or which layers it reaches.
- **22.7** The narrowest conductor is the track or line of 22.6 with the smallest width. The smallest cross-section is the
  least width times thickness of copper over these. It is `None` when the thickness of the copper of one of them is unknown.
  Places where a zone is narrower are in the statistics of conductors and not here.
- **22.8** The clearance is the shortest way from the copper of the net to that of another known net on the same layer (as
  in PV-STAT-7.4), up to `DetailOptions::reach_mm`. It is 0 where the two touch, also where one lies wholly in the other.
  Copper without a net is not looked at.
- **22.9** The stub of a via is its barrel beyond the first or the last layer on which it joins something, the longer of
  the two, between the middles of the copper layers. A layer is joined when the copper at the wall is more than a round
  land around the hole, or when a land of a component touches it. Zones and power nets count. For a via that joins
  nothing there is no such layer, so its stub is unknown: it is left out, with the note `unjoined-vias`. A via that is
  an uncertain join has no known stub either and is left out. The value is 0 when no other known via of the net has a
  stub, and `None` when the net has no known via that joins something or the board no complete stack-up whose
  thicknesses the source gives, also where it leaves out a dielectric (5.6). The branches of a path between two pins are
  in `ecad_model::length`.
- **22.10** What is unknown, and why. Each has a note `model.statistics.<code>`: `no-nets`, `no-pins`,
  `pin-without-copper`, `no-lands`, `unnamed-holes`, `unknown-plating`, `unknown-span`, `uncertain-joins`,
  `unjoined-vias`, `copper-heights`, `copper-thickness`, `hole-wall`, `test-access`, `conflicting-net`, `plated-edge`.
  `drawn-lines` tells how many lines of artwork count as conductors.
- **22.11** A designated test point is a land with `LandFunction::Test`, or a record in `Board::test_points` without a
  designator and a number. Every other record there is a pin that a netlist names, which does not make it a test point. A
  land can be reached from the side that it lies on, a pad through the board from both, and a record from its own side, or
  from both where it has none. Lands around one plated hole are one test point, which counts on both sides. A record in
  such a land that its side reaches, within 10 µm of the middle of one or in the hole of one, is that test point, and the
  land says from where it can be reached.
- **22.12** The access of a net is top, bottom or both by its designated test points, and none when it has none while the board
  has others. When the source designates none at all it is unknown for every net, as most sources do not say. The shares are
  of `named_nets`.
- **22.13** A join by a hole is confirmed when it is known that the hole is plated and which layers it reaches, stated
  or inferred (PV-STAT-13.2). A plated edge is a confirmed join. A hole is an uncertain join when its plating is
  unknown, when its span is unknown on a board of more than two copper layers, or when an unplated hole over it has an
  unknown span or plating and is not called a back drill, so that nobody knows how much of the wall is left. A back
  drill of unknown span is one too. The value that the reader put in the model does not decide it. Nets do not either:
  copper of two nets around such a hole makes a plated wall unlikely, but proves nothing. Of a hole that is uncertain
  only for a drill over it, a part can be confirmed (22.18).
- **22.14** There are two unions of the copper: one by confirmed joins alone, and one that takes every uncertain join as a
  join. A count that claims a connection uses the first, and one that claims a division the second:

  | Known | With the uncertain joins the other way |
  | --- | --- |
  | `named`, `anonymous`: networks by confirmed joins | `possible_named`, `possible_anonymous` |
  | `NetStatistics::islands`: networks that no uncertain join can make one | `NetStatistics::confirmed_islands` |
  | `divided_nets`: divided whatever the uncertain joins are | `possibly_divided_nets`: only divided without them |

  So a net with one island and two confirmed ones is neither known to be joined nor known to be divided. The networks of
  a board are at least the possible and at most the confirmed ones. Their `single_pin` and `isolated` can move both ways.
  A pin at an uncertain hole is on the copper of its own layer, or of its sides. All are equal without uncertain joins.
- **22.15** `uncertain_joins` lists each uncertain hole that touches more than one piece of copper: its owner and place,
  whether the plating, the span or both are unknown, how many networks of confirmed joins it would make one, and their
  known nets. It is in conflict when two of these networks have known nets and none in common. A hole whose copper
  confirmed joins connect already has the number 1, and the note `uncertain-joins` counts the others.
- **22.16** `clearance_completeness` (PV-STAT-7.10) counts the layers with copper of the net and of another known one. A
  layer whose copper is unknown counts for every net.
- **22.17** The net and the pins of a hole are those of all objects that describe it (PV-STAT-3.4), whichever comes first.
  When they have different nets (13.13) the hole is on no net, and the copper that it joins does not decide it.
- **22.18** An unplated hole of known layers and unknown plating over a plated one puts in doubt only the layers that it can
  reach. When the plating and the layers of the plated hole are known, and those of every wider hole over it, its joins
  between successive layers that no such hole can reach are confirmed. The hole is still in `uncertain_joins` for the rest.

## Checked with

Five KiCad demo boards of two layers against their own Gerber, drill and netlist files: networks, routed lengths, plated holes and
pins were the same, and the copper of all nets agreed within 0.1 %. On these and a board of four layers every net had as many
islands as `ratsnest::copper_islands` finds.
