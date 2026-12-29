# Statistics of via spans and stacked vias

`DetailedStatistics::spans`, or `Measurements::spans`, gives the layers that vias join and how vias follow each other.

Sources: `crates/ecad-model/src/statistics/spans.rs`. Tests: `crates/ecad-model/tests/statistics_spans.rs`.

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
  apart; their nets are not known to differ; and their holes are in one connected piece of the finished copper of that
  layer, be it touching lands, a track or a pour. A via that is joined further away is routing. Nets are not needed, so
  artwork gives the same chains.
- **20.6** Each via has at most one before it and one after it: the pairs are taken from the nearest to the furthest. A
  chain is as many vias as follow each other, of which at least two are beside each other. Its vias on one axis are a
  stack too. `chains` counts them as 20.3 does, and `offset_um` has the distances between the centres of successive vias
  that are beside each other. A median between two values is their middle.
- **20.7** `indeterminate_chain` counts vias in no stack or chain that may be in one: they are joined as in 20.5, but
  nearer vias took the only places; or the copper is unknown, because the layer has a zone without a fill or a plane
  without an edge.
- **20.8** The notes are `model.statistics.unidentified-hole`, `model.statistics.via-span` and
  `model.statistics.via-chain`, with the number of holes or vias.
