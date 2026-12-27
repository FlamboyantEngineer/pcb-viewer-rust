# 2D views

`ecad_egui::DrawingView` shows a `Drawing` ([DRAWING.md](DRAWING.md)), a board or a sheet, in an egui
application.

Sources: `crates/ecad-egui/src/{canvas,camera,fonts,item,legend,navigation}.rs` and `crates/ecad-egui/src/canvas/`.
Tests: `crates/ecad-egui/tests/{view_output,origin,covered_view,idle,view_speed,view_api,navigation,legend,item}.rs`.

## PV-V2D-1 The view

- **1.1** `DrawingView::new(drawing)`, then `show(ui, &highlight, &overlays)` every frame. It fills the
  space of the `ui` and fits the drawing on its first frame; a drawing without a frame waits for one that has it.
- **1.2** `set_drawing` replaces the drawing and keeps the camera. `fit`, `focus` and `set_zoom_factor` move the
  camera, in the next frame when the view has not been shown yet; the last call wins.
  With `FitArea::Visible` a fit frames what the visible layers draw, with a tenth of its longer side around it, in place of the
  frame of the drawing. A view that shows nothing keeps that frame. The footprint of an `ItemView` is fitted so.
- **1.3** `visible` holds the visible layers; `active_layer` is drawn on top.
- **1.4** An idle view asks for no repaint.
- **1.5** `ViewEvents` reports what was clicked, double-clicked, boxed, hovered or right-clicked, the
  pointer in millimetres, and whether the selection should grow (`additive`). The host decides what is selected.
  A click counts where it is made and a box ends where the button is let go, also when the pointer has moved on within
  the same frame.
- **1.6** A selection box ends without a result when the view is not shown for a pass.
- **1.7** `pickable` (`ecad_draw::OwnerKinds`) holds the kinds of owners that can be hovered, clicked and boxed, all by default. The
  pointer goes through the others to what lies under them, so that hover names what a click selects.
- **1.8** `ViewEvents::response` is the egui response of the view, for menus, tooltips and keys. The 3D
  view reports its own the same way.
- **1.9** `focus_owners` and `focus_highlight` (owners and nets) centre on what the visible layers draw and
  return false, without moving, when they draw none of it. A net is found by its tracks, vias and zones too.
  `reveal_owners` fits the drawing only when an owner is outside the view. `follow_camera` takes over the
  place and zoom of the view of the other side.
- **1.10** `state` gives the camera, the layer visibility and the active layer, `restore` applies them to
  another drawing of the same document: layers that are gone are left out, new ones keep their visibility.
  A view that was never shown has no camera to restore and fits. With the feature `serde` states, cameras,
  layer styles and navigation schemes can be saved; missing fields have their defaults.
- **1.11** `set_side` shows the other side of the board in the same view (PV-DRAW-2.14). The camera stays on
  its place at its zoom, layers that a person switched stay as they are, also when the board is turned
  back, and the others follow the side. Only the layers whose colour changes, the outer copper, are
  prepared again.

## PV-V2D-2 Navigation

| Scheme | Zoom | Pan | Select |
| --- | --- | --- | --- |
| `Default` | wheel | drag with any button, Shift and wheel (sideways) | click, Shift and drag for a box |
| `KiCad` | wheel | middle or right drag, Shift and wheel (up and down), Ctrl and wheel (sideways) | click, drag for a box |
| `Altium` | Ctrl and wheel, middle drag, Ctrl and right drag | wheel (with Shift sideways), right drag | click, drag for a box |
| `SolidWorks` | wheel, Shift and middle drag | middle drag, Shift and wheel (sideways) | click, drag for a box |
| `Fusion` | wheel | middle drag, Shift and wheel (sideways) | click, drag for a box |

The same schemes in the 3D view (PV-V3D-3.2):

| Scheme | Zoom | Pan | Orbit |
| --- | --- | --- | --- |
| `Default` | wheel | middle or right drag, Shift and drag | drag, Shift or Ctrl and middle drag |
| `KiCad` | wheel | middle drag, Shift and wheel (up and down), Ctrl and wheel (sideways) | drag |
| `Altium` | Ctrl and wheel, middle drag, Ctrl and right drag | wheel (with Shift sideways), right drag | Shift and right drag |
| `SolidWorks` | wheel, Shift and middle drag | Ctrl and middle drag | middle drag |
| `Fusion` | wheel | middle drag | Shift and middle drag |

- **2.1** Pinch zooms in every scheme, also where Ctrl and the wheel do something else. Zooming keeps the
  point under the pointer, a zooming drag the point where it began.
- **2.2** Home fits, the arrow keys pan by 40 points, plus and minus zoom by a quarter. The keys act
  on the view under the pointer and on the view that has the keyboard focus, without Ctrl, Cmd or Alt,
  and not while a text field has the focus. `takes_keys` tells a host the same for keys of its own.
  A click gives a view the focus. The arrow keys do not move
  the focus out of a view that has it; Tab does.
- **2.3** The scale is kept between 0.001 and 50 000 points per millimetre
  (`Camera2d::MIN_SCALE`, `MAX_SCALE`), by fitting and by zooming. From a scale set outside that range
  zooming only goes back towards it. A factor that is not finite is ignored.
- **2.4** The wheel does nothing while another window covers the view.
- **2.5** Picking (PV-DRAW-4) allows 3 screen points of distance.
- **2.6** The views and the legend read one table (`NavigationScheme::drag` and `wheel`).
  `NavigationScheme::bindings` names for each motion the gesture with the fewest modifiers, and
  `legend::navigation_legend` (feature `legend`) shows them and offers the schemes.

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
- **3.6** `overlay_look` draws overlays as `Pin` (default) or as `Callout`: a round head on a leader, also for
  a zone, with one fill for all active ones. `ViewEvents::overlay` is the index of the overlay under the
  pointer or at the click and `context_overlay` that at a secondary click: of several the last given, which
  is on top.
- **3.7** `pad_labels` (`ViewPadLabels`) places the labels of PV-DRAW-7 for the zoom: it writes pad numbers and net names inside the pads that are in view, over the artwork and
  under the overlays. They belong to the active copper layer, otherwise to the face looked at, and are
  left out while that layer is hidden or the text would be smaller than 9 points. A net name that does
  not fit is left out before the number. They are not picked.

## PV-V2D-4 Drawing

- **4.1** With `set_gpu` layers are drawn by OpenGL, with GLSL 1.30 or ES 3.00. When that fails the view
  goes back to egui triangles by itself, also when the driver refuses a buffer or the offscreen target,
  and stays there until `retry_gpu`. `use_gpu(ctx, true)` makes the GPU the default of every view in the
  context for which the host did not call `set_gpu`.
- **4.2** Text needs a font (PV-FONT-2). The host supplies egui's fonts.
- **4.3** Pictures on a sheet are shown with the feature `images`: PNG, JPEG and BMP. Without it, or for
  other formats, a frame names the type.
- **4.4** `legend::layer_legend` (feature `legend`) is a list of layers with colours and switches, made
  of `rusty-components` widgets. Each row has the eye, the colour and the name, from left to right. It
  returns whether something changed. The list is one tab stop with the
  arrow keys between its rows; a name makes its layer active, the eye shows or hides it, and Alt-click
  shows only that layer. A right-click on the name, the eye or the colour or Shift+F10 opens its menu: `Show only this
  layer`, `Show all`, `Hide all`, `Copper` (the copper, outline and drill layers) and `Defaults`. There are no
  buttons above the list. `LegendOptions::stack` lists the layers from the top face down whichever side is viewed. `LayerList` is the same list for the layers of any other view.
  `layer_legend_with_overlays` adds a row above the layers for each kind of marker that the host draws over the
  view (`OverlayLayer`). The eye and the name show or hide it, `Show only this layer`, `Show all` and `Hide all` treat it as a
  layer, `Defaults` sets it to its own default and `Copper` leaves it as it is.
- **4.5** Views on the same OpenGL context share one offscreen layer target per pixel size.
  When a view changes size, switches to CPU layers or closes, the next layer target request,
  or the next paint of a 3D view, frees any sizes that no view still uses. `free_dropped` does so
  for the buffers and targets of both kinds of view when no view is left to paint.

## PV-V2D-5 Library parts

`item::ItemView` (feature `legend`) shows what a library has of one part.

- **5.1** The symbol, the footprint with its pad numbers and the 3D model are in panes beside each other, and
  a pane without content takes no space. The origins of symbol and footprint are marked.
- **5.2** Every pane has a title that a screen reader says. A symbol of several units shows one of them, named
  `Symbol, unit 1 of 2`, with the buttons `Previous unit` and `Next unit`. A model whose file
  could not be loaded is named `3D model (file not loaded)`; of any other the triangles are told.
- **5.3** `ItemEvents::pin` is a click in the symbol: the number of the pin, or none beside the pins. The host
  decides what is selected.
- **5.4** All pins with a selected number are highlighted. When the selection changes, a unit that has one of
  them comes on screen, unless the one shown does, and its pin comes into view. The view stays where a person
  moved it while the selection is the same.
- **5.5** `show_with` takes what a host adds: the pads of the selected pins, which are highlighted and come into
  view with them, controls in the panes of the symbol and the footprint, and a pane for a 3D model that the host keeps itself.
  That pane still has the title and the count of triangles of the whole model.

## Desktop checks

On Windows 11 24H2 (26100.9911), Intel UHD Graphics 770, driver 32.0.101.7088, OpenGL 3.3,
the `glow` renderer drew three boards at 960 × 640 with GPU layers on and off. The checks
covered layer visibility, net highlighting, bottom view, mask openings, zoom and selection.
An additional case used a synthetic negative plane. The GPU stayed enabled throughout
the GPU runs. Equal and unequal split views produced the same captures before and after
sharing the layer targets by size.

## Known gaps

- The view does not edit.
