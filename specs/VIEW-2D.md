# 2D views

`ecad_egui::DrawingView` shows a `Drawing` ([DRAWING.md](DRAWING.md)), a board or a sheet, in an egui
application.

Sources: `crates/ecad-egui/src/{canvas,camera,fonts,legend}.rs` and `crates/ecad-egui/src/canvas/`.
Tests: `crates/ecad-egui/tests/{view_output,origin,covered_view,idle,view_speed}.rs`.

## PV-V2D-1 The view

- **1.1** `DrawingView::new(drawing)`, then `show(ui, &highlight, &overlays)` every frame. It fills the
  space of the `ui` and fits the drawing on its first frame; a drawing without a frame waits for one that has it.
- **1.2** `set_drawing` replaces the drawing and keeps the camera. `fit`, `focus` and `set_zoom_factor` move the
  camera, in the next frame when the view has not been shown yet; the last call wins.
- **1.3** `visible` holds the visible layers; `active_layer` is drawn on top.
- **1.4** An idle view asks for no repaint.
- **1.5** `ViewEvents` reports what was clicked, double-clicked, boxed, hovered or right-clicked, the
  pointer in millimetres, and whether the selection should grow (`additive`). The host decides what is selected.
- **1.6** A selection box ends without a result when the view is not shown for a pass.

## PV-V2D-2 Navigation

| Scheme | Zoom | Pan | Select |
| --- | --- | --- | --- |
| `Default` | wheel | drag with any button, Shift and wheel (sideways) | click, Shift and drag for a box |
| `KiCad` | wheel | middle drag, Shift and wheel (up and down) | click, drag for a box |
| `Altium` | Ctrl and wheel | wheel (with Shift sideways), middle or right drag | click, drag for a box |

- **2.1** Pinch zooms in every scheme. Zooming keeps the point under the pointer.
- **2.2** Home fits, the arrow keys pan by 40 points, plus and minus zoom by a quarter. The keys act
  on the view under the pointer and on the view that has the keyboard focus, without Ctrl, Cmd or Alt,
  and not while a text field has the focus. A click gives a view the focus. The arrow keys do not move
  the focus out of a view that has it; Tab does.
- **2.3** The scale is kept between 0.001 and 50 000 points per millimetre
  (`Camera2d::MIN_SCALE`, `MAX_SCALE`), by fitting and by zooming. From a scale set outside that range
  zooming only goes back towards it. A factor that is not finite is ignored.
- **2.4** The wheel does nothing while another window covers the view.
- **2.5** Picking (PV-DRAW-4) allows 3 screen points of distance.

## PV-V2D-3 Selection and nets

- **3.1** `Highlight` names the selected owners and the highlighted nets. `dim_others` dims the rest. Net ids
  are board nets: on a sheet they neither light nor dim anything.
- **3.2** `SelectionLook` is `Markers` (default), `KiCad` or `Altium`. The last two draw a selection the way
  the named tool does; `for_format` picks by source. A selection never hides what lies on or in the
  selected object: on sheets the body is lit in its place in the drawing order, on boards clear items
  still cut the selected artwork. A pad or via is marked on its foremost visible layer only, and a dashed
  wire has grips on its vertices, not on its dashes.
- **3.3** `LayerStyle` sets the opacity of copper (0.8), and for a highlighted net the brightness (0.5)
  and opacity (0.5) of everything else and whether the net is drawn on top (yes).
- **3.4** `Overlay` marks a point or a zone on top of the drawing, for findings. One without a place (an
  empty zone, a number that is not finite) is neither drawn nor hit.
- **3.5** `origin` marks a point, the origin of a library symbol or footprint, with a cross of 20 screen
  points at any zoom. It lies over the artwork and under the overlays, is not picked and does not
  change what `fit` frames. It is off by default; a number that is not finite marks nothing.

## PV-V2D-4 Drawing

- **4.1** With `set_gpu` layers are drawn by OpenGL, with GLSL 1.30 or ES 3.00. When that fails the view
  goes back to egui triangles by itself, also when the driver refuses a buffer or the offscreen target.
- **4.2** Text needs a font (PV-FONT-2). The host supplies egui's fonts.
- **4.3** Pictures on a sheet are shown with the feature `images`: PNG, JPEG and BMP. Without it, or for
  other formats, a frame names the type.
- **4.4** `legend::layer_legend` (feature `legend`) is a list of layers with colours and switches, made
  of `rusty-components` widgets. It returns whether something changed.
- **4.5** Views on the same OpenGL context share one offscreen layer target per pixel size.
  When a view changes size, switches to CPU layers or closes, the next layer target request,
  or the next paint of a 3D view, frees any sizes that no view still uses.

## Desktop checks

On Windows 11 24H2 (26100.9911), Intel UHD Graphics 770, driver 32.0.101.7088, OpenGL 3.3,
the `glow` renderer drew three boards at 960 × 640 with GPU layers on and off. The checks
covered layer visibility, net highlighting, bottom view, mask openings, zoom and selection.
An additional case used a synthetic negative plane. The GPU stayed enabled throughout
the GPU runs. Equal and unequal split views produced the same captures before and after
sharing the layer targets by size.

## Known gaps

- The view does not edit.
