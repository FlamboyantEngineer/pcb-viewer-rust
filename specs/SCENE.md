# 3D scene

`pcb-scene3d` builds triangles for a board: body, copper, coatings and component frames. Component
models are in [MODELS.md](MODELS.md), their repair in [MODEL-EDIT.md](MODEL-EDIT.md), frames in PV-CONV-2 and PV-CONV-3.

Sources: `crates/pcb-scene3d/src/`. Tests: `crates/pcb-scene3d/tests/`, mainly `scene.rs`,
`surfaces.rs`, `copper_stack.rs`, `stackup_depths.rs`, `stack_regions.rs` and `net_overlay.rs`.

## PV-SCN-1 Coordinates

- **1.1** The scene is in millimetres, right-handed, Z up. X and Y run as on the board.
- **1.2** The origin is the centre of `Board::bbox()`; `Scene::origin` has it in nanometres. Z = 0 is
  the middle of the board body.
- **1.3** `ComponentNode::transform` places the component frame. Its origin lies on the solder paste of
  its side.

## PV-SCN-2 Heights

- **2.1** The body is the sum of the dielectric, adhesive, stiffener and inner copper layers. Without
  these entries it is the board thickness less outer copper and mask, and at least a quarter of it.
- **2.2** Without stack-up values, outer copper is 0.035 mm and mask 0.025 mm thick.
- **2.3** Mask over copper is raised by the copper. Finish adds 0.006 mm, silkscreen lies 0.006 mm above the
  mask, paste is at least 0.04 mm high.
- **2.4** Stack regions have their own heights, measured from the midplane of the board. A region
  without height or without copper is not built: the board's own stack and heights go on through it,
  also under parts. A region of one foil has no laminate.
- **2.5** A board whose number of copper layers is known to be one has copper on the side that its layers
  name. The other side is bare: it has no foil, no finish and no height of copper under its mask.

## PV-SCN-3 Meshes

- **3.1** `build_scene(board, &SceneOptions)` makes the board with its cut-outs and holes, copper on
  every layer, plated barrels, mask with openings, paste, silkscreen and component nodes.
- **3.2** Curves are within `tolerance`, 0.01 mm by default, also when it is not a number. A round hole
  has 8 to 96 sides; all discs of one via have the same number, at least 16.
- **3.3** `SceneLayer::id()` of `Mesh::layer` groups meshes for switching: `board`, `vias`, `top_copper`,
  `inner_copper_1`, `bottom_copper`, `top_soldermask`, `top_paste`, `top_silkscreen` and so on. These
  are not the names of `Layer::key()`.
- **3.4** Colours come from the options, then the stack-up, then the board: green mask and white
  silkscreen when nothing is set.
- **3.5** The finish name sets exposed copper: tin for HASL, tin and silver, copper for OSP and bare
  copper, gold otherwise. The words `OSP`, `bare copper` and `bare Cu` count anywhere in the name,
  `copper` and `Cu` only alone (PV-BOARD-11.13). Each side has the finish that the stack-up gives it, with its
  colour when it has one: `mat::FINISH` on top and `mat::BOTTOM_FINISH` below. `finish_color` overrides both.
- **3.6** Clear artwork, negative planes and knockout text follow PV-CONV-7. Clear artwork is taken away only where
  it can meet what is drawn, and the plate of a knockout text is joined only with what it can meet, which changes no shape.
- **3.7** `build_net_overlay(board, &options, &NetFilter)` builds the copper of one net, by layer and
  barrels. Knockout text cuts it as it cuts the board's copper.
- **3.8** A polygon covers what its outline encloses by the non-zero rule, less its holes. Holes that
  overlap, repeat or leave the outline remove copper only inside that outline and never add any.
- **3.9** Plated walls follow the outline of the united opening: a hole has no wall where another
  hole, plated or not, opens it at that depth. No foil edge stands inside a hole.
- **3.10** A via has its lands (PV-BOARD-7.2) and mask openings on every layer of its span, also when
  its drill is 0 or its span gives no depth to drill.
- **3.11** Pads, vias, holes and artwork wholly outside the outlines are left out. Points farther than
  1 km from the origin are moved to that distance.
- **3.12** `build_pad_overlay(board, &options, &pads)` takes a set of zero-based indices into
  `Board::pads`. It shows only the selected lands and plated hole walls, even for unconnected pads
  or pads on a shared net. The board's drill cuts, mask openings, heights and layer keys still apply.
  Out-of-range indices are ignored. The overlay is empty when no index is valid.
- **3.13** A filled hole has the resin faces `via_fill` (layer `vias`) at both ends, flush with the
  outer copper and 0.01 mm inside an inner foil. A plugged end has one a third of the way into the
  hole as well. A net or pad overlay has none.
- **3.14** A cap closes the two outermost foils of a hole's span: their copper, finish and mask run on
  over it. The fill then stays 0.01 mm below them.
- **3.15** A covered side (`ViaProtection::covered`) has no mask opening of the via's own. A hole with a
  protection and no via opens the mask only where the mask artwork does.
- **3.16** `Mesh::layer` is the `SceneLayer` a mesh belongs to, and `Mesh::requires` the one it is shown together
  with, if any. The name of a mesh is for people and decides nothing. `SceneLayer::of` finds the group of a `Layer`.
  There are layers for the models of parts that are fitted and that are not. It has a stable `id`, a `label` for
  a legend (an inner foil has the name the board gives it) and the `Layer` that the 2D views show. Its
  order is that of a legend, from the component side to the solder side.
- **3.17** A plated edge (PV-BOARD-12.1) is copper on the outside of the board, the mesh `edge_plating` in
  layer `vias`, over its part of the contour and its layers, with the finish of the top. The laminate ends behind it. A net overlay
  has the plated edges of its net. They are the edges of PV-DRAW-9, so also those that are estimated when a
  source only says that the edge is plated. Solids for analysis, distances and exported boards have the
  stated ones alone.
- **3.18** Without plated edges the scene is the same as before, whatever `Board::plating` says.
- **3.19** Outlines that enclose nothing are treated as if there were none: the board is the box around its
  content, and nothing is left out for lying outside.

## PV-SCN-4 Components

- **4.1** Every component gets a node. Parts that are not populated are left out unless `show_dnp` is
  set. Hidden models are left out; a component whose models are all hidden shows nothing.
- **4.2** `ModelSource::Extruded` is built here. Other sources stay references for a `ModelLoader`.
- **4.3** `placeholder` is a box over the pads for a component without a usable model, `None` when its
  models are all hidden. Its height is `Component::height` when that is above 0, or half its shorter
  side within 0.3 to 3 mm.
- **4.4** `Scene::repeated_models_first` sorts the components so that the models used most often come
  first and components with the same models follow each other.
- **4.5** `SceneOptions::models` chooses which models of the components are placed: those for rendering
  (the default) or those for analysis (PV-BOARD-4.8). `Scene::model_set` says which set the indices of
  the nodes count in.
- **4.6** In a `Scene3dData` bodies that are made for components, boxes among them, share their buffers when they are the same, as
  the placements of one model do.

## PV-SCN-5 GLB

- **5.1** `glb::write_glb(&scene, board, &mut loader)` (feature `glb`) returns a glTF 2.0 binary file.
- **5.2** The root node turns Z up into glTF's Y up and scales by 0.001, so lengths are metres as glTF
  asks. Do not scale again.
- **5.3** Each component is a node named by its designator, with designator, value, footprint and
  side in `extras`, also when it has nothing to show and so no children. Each distinct model is
  stored once, and so is a material that several models have.
- **5.4** The root's `extras` hold the board origin in nanometres and the thickness in millimetres.
- **5.5** A model that cannot be loaded is replaced by the placeholder box.
- **5.6** `Glb::failed` names each place of a model that is not in the file: the component, the path and the reason.
- **5.7** `glb::write_model` writes one model, such as a file that `read_bytes` has read.
- **5.8** `glb::GlbWriter` takes meshes from anywhere, in millimetres with Z up. Geometry that is used again, and the same material,
  are in the file once. A body at a place that is not finite is left out.

## PV-SCN-6 Pictures without a graphics card

- **6.1** `picture::render` (feature `picture`) draws the models of a board from one or more directions,
  beside each other, without perspective. The models fill each view. The board is drawn around them
  where the view asks for it.
- **6.2** What is nearer hides what is farther. See-through models are mixed with what is behind them.
  A pixel on the shared edge of adjacent triangles is mixed only once. Hidden, fully transparent
  and unpopulated models are left out. Both sides of a face are lit. A
  metal is brighter where it reflects the light. A triangle
  with a corner that is not a finite number is left out.
- **6.3** Each distinct file is loaded once. Without any model there is an error, with the reason the
  first file was refused for. Otherwise `Picture::failed` names the models that are missing in it, as in 5.6.
- **6.4** A picture has at most 8 views of 4096 pixels and 10 million triangles. A view that
  shows the board counts its triangles and those of the models together.
- **6.5** `PictureOptions` has the options of the scene, by default without placeholders, and the background, by default a light
  gray. On a clear background the alpha of a pixel says how much is drawn there, and its colour is not multiplied with it.
- **6.6** `picture::render_model` draws one model and `picture::render_bodies` what a host has. A body that others stand on
  is drawn as the board is: only where the view asks for it, or when there is nothing else.
- **6.7** Colours are mixed in linear light and turned from and to sRGB by the curve of that standard, as those of the materials.

## Known gaps

- KiCad knockout text with an outline font is drawn with the stroke font.
- The faces of plated copper have no thickness of their own. [ANALYSIS-GEOMETRY.md](ANALYSIS-GEOMETRY.md) has it.
