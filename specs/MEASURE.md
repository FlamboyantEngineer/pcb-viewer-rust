# 3D measurement

Distances between surfaces in a 3D scene.

Sources: `crates/pcb-scene3d/src/nearest.rs`. Tests: in the same file.

## PV-MEAS-1 The least distance

- **1.1** `Soup::new(triangles)` keeps triangles in their own frame, in `f64` millimetres, with a tree of
  boxes. Triangles are numbered in the order given. One with a coordinate that is not finite is
  left out; one without an area counts as its edges.
- **1.2** `nearest(a, at_a, b, at_b)` is the least distance between two soups, each moved by a matrix,
  with the point on each and the numbers of the triangles. It is exact for the triangles to within
  `SLACK`, 1 nm / 1000. How far the triangles are from a curved surface is not known here.
- **1.3** Triangles that touch or cross are 0 apart. Surfaces are compared, not volumes: a body within
  another one has the distance to the skin around it.
- **1.4** `nearest_within` gives nothing past a limit and can be stopped; `pairs_within` gives every pair of
  triangles within a distance; `Soup::nearest_to` the place nearest to a point; `Soup::search` the triangles
  in boxes that the caller accepts.
