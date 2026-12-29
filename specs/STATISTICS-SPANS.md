# Statistics of via spans and stacked vias

`DetailedStatistics::spans`, or `Measurements::spans`, gives the layers that vias join and how vias follow each other.

Sources: `crates/ecad-model/src/statistics/spans.rs`. Tests: `crates/ecad-model/tests/statistics/spans.rs`.

## PV-STAT-20 Via spans, stacks and chains

- **20.1** Vias are those of PV-STAT-16.1, and their spans those of PV-STAT-13.2 with the upper layer first. A via whose
  span is unknown is in `indeterminate_span` and in nothing below.
- **20.2** `spans` counts the vias of each pair of layers, with the microvias of PV-STAT-13.3 among them.
  `distinct_through`, `distinct_blind` and `distinct_buried` count the pairs.
- **20.3** One via follows another when it begins at the layer where the other ends. Two such vias are on one axis when
  their centres are at most 2 µm apart, because drill files round coordinates. A stack is as many vias as follow each
  other on one axis, at least two. A via that passes a layer without ending there is in no stack with one that begins
  there. `stacks` counts them by number of vias and range, from the first layer of the uppermost via to the last layer of
  the lowest.
- **20.4** The height of a stack is the depth of its range at its place (PV-STAT-13.6). `most_stacked` has the most vias,
  and the larger height among equals. `highest_stack` has the largest known height.
- **20.5** Two vias beside each other follow each other when copper is known to join them close by. All of this has to
  hold: one begins at the layer where the other ends; their centres are at most `DetailOptions::stagger_reach_mm` (1 mm)
  apart; their nets (13.13) are not known to differ; and the walls of both touch one connected piece of the finished
  copper of that layer (22.1), be it touching lands, a track or a pour. A via that is joined further away is routing.
  Nets are not needed, so artwork gives the same chains.
- **20.6** Each via has at most one before it and one after it: the pairs are taken from the nearest to the furthest. A
  chain is as many vias as follow each other, of which at least two are beside each other. Its vias on one axis are a
  stack too. `chains` counts them as 20.3 does, and `offset_um` has the distances between the centres of successive vias
  that are beside each other. A median between two values is their middle.
- **20.7** `indeterminate_chain` counts vias in no stack or chain that may be in one: they are joined as in 20.5, but
  nearer vias took the only places; or the copper is unknown, because the layer has a zone without a fill or a plane
  without an edge.
- **20.8** The notes are `model.statistics.unidentified-hole`, `model.statistics.via-span` and
  `model.statistics.via-chain`, with the number of holes or vias, and `model.statistics.uncertain-chain`, with the number of
  stacks and chains of 20.9.
- **20.9** Stacks and chains are of vias that are known to be plated (PV-STAT-13.2). A hole that is known to be unplated is
  in none, also where its tenting makes it a via. With a via of unknown plating they are uncertain: `uncertain_stacks` and
  `uncertain_chains` count those that have at least one, among all vias that are not known to be unplated. The part of one
  that is certain is in `stacks` or `chains` too when it is a stack or chain by itself. All other figures are of the
  certain ones.
- **20.10** In stacks and chains a back drilled via has the layers that its barrel still joins (13.20), and none is left of
  one that is drilled away. When it is unknown what is left (13.21, 13.23), the via counts with all of its layers, and what
  it is part of is uncertain. `spans` and the counts beside it are of the vias before back drilling.
- **20.11** `ViaStack::depth_provenance` says how the height of a stack is known, as in 13.24, with the spans of all its
  vias.
- **20.12** An uncertain stack or chain that takes a via from a certain one and leaves another via of it out is not counted:
  either the one or the other exists, and `stacks` or `chains` has it. So where a via of unknown plating is nearer than the
  one that is known, there is one chain and not two. Such a via is in `indeterminate_chain` when it is in no other one.
