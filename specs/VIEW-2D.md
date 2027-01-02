# 2D views

`ecad_egui::DrawingView` shows a `Drawing` ([DRAWING.md](DRAWING.md)), a board or a sheet, in an egui
application.

Sources: `crates/ecad-egui/src/{canvas,camera,fonts,item,legend,navigation,words}.rs` and `crates/ecad-egui/src/canvas/`.
Tests: `crates/ecad-egui/tests/{view_output,drawing_pictures,origin,covered_view,ruler,idle,view_speed,view_api,navigation,legend,item}.rs`.

## PV-V2D-1 The view

- **1.1** `DrawingView::new(drawing)`, then `show(ui, &highlight, &overlays)` every frame. It fills the
  space of the `ui` and fits the drawing on its first frame; a drawing without a frame waits for one that has it.
- **1.2** `set_drawing` replaces the drawing and keeps the camera. `fit`, `focus` and `set_zoom_factor` move the
  camera, in the next frame when the view has not been shown yet; the last call wins.
  With `FitArea::Visible` a fit frames what the visible layers draw, with a tenth of its longer side around it, in place of the
  frame of the drawing. A view that shows nothing keeps that frame. The footprint of an `ItemView` is fitted so.
  `fit_to` fits a region that the host names. With `keep_fit` a view that was fitted and not moved since is fitted
  again when its size changes; without it, the default, the view keeps its centre and its zoom.
- **1.3** `visible` holds the visible layers; `active_layer` is drawn on top.
- **1.4** An idle view asks for no repaint.
- **1.5** `ViewEvents` reports what was clicked, double-clicked, boxed, hovered or right-clicked, the
  pointer in millimetres, and whether the selection should grow (`additive`). The host decides what is selected.
  A click counts where it is made and a box ends where the button is let go, also when the pointer has moved on within
  the same frame. A drag ends without a click, also when another button was pressed on the way; that holds for
  `response` (1.8) too.
- **1.6** A selection box ends without a result when the view is not shown for a pass.
- **1.7** `pickable` (`ecad_draw::OwnerKinds`) holds the kinds of owners that can be hovered, clicked and boxed, all by default. The
  pointer goes through the others to what lies under them, so that hover names what a click selects.
- **1.8** `ViewEvents::response` is the egui response of the view, for menus, tooltips and keys. The 3D
  view reports its own the same way.
- **1.9** `focus_owners` and `focus_highlight` (owners and nets) centre on what the visible layers draw and
  return false, without moving, when they draw none of it. A net is found by its tracks, vias and zones too.
  `reveal_owners` fits the drawing only when an owner is outside the view. `follow_camera` takes over the
  place and zoom of the view of the other side.
- **1.10** `state` gives the camera, the layer visibility, the layers that a person switched (1.11) and the active layer, `restore` applies them to
  another drawing of the same document: layers that are gone are left out, new ones keep their visibility.
  A view that was never shown has no camera to restore and fits. With the feature `serde` states, cameras,
  layer styles and navigation schemes can be saved; missing fields have their defaults.
- **1.11** `set_side` shows the other side of the board in the same view (PV-DRAW-2.14). The camera stays on
  its place at its zoom, layers that a person switched stay as they are, also when the board is turned
  back, and the others follow the side. Only the layers whose colour changes, the outer copper, are
  prepared again.
- **1.12** With `boxed`, the owners that a finished selection box touches, comes `box_area`: the box in the drawing and
  whether it was drawn to the left on the screen. `Drawing::enclosed_in` lists what lies wholly inside it, for a
  host that selects so with a box to the right.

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

- **2.1** Pinch zooms in every scheme, also where Ctrl and the wheel do something else. A wheel that
  zooms comes closer when it turns forward, in every scheme and in the 3D view too. Zooming keeps the
  point under the pointer, a zooming drag the point where it began. Two fingers on a touch screen zoom about their
  middle and pan with it, in the 3D view too. Until both are up no drag pans, turns the board or draws a box, although
  egui takes the first finger for the left button.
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
  `legend::navigation_legend` (feature `legend`) shows them and offers the schemes. A `Gesture` is data, the keys held
  and the wheel or a button, and `Display` names it. `NavigationLegend::within` puts the gestures on one line where it
  is no wider than that and one under the other where it is. `NavigationLegend::acting` names those of the
  scheme that the host shows the view with, where that is not the one chosen; the menu marks the one chosen.
- **2.7** `gestures` turns off the drags, the wheel with the pinch, or the keys of a view, for a host that uses them
  itself, such as an editor. Clicks, the pointer and the response of the view are reported all the same, and the
  arrow keys still do not move the focus out of the view.

## PV-V2D-3 Selection and nets

- **3.1** `Highlight` names the selected owners and the highlighted nets. `dim_others` dims the rest. Net ids
  are board nets: on a sheet they neither light nor dim anything.
- **3.2** `SelectionLook` is `Markers` (default), `KiCad`, `Altium` or `Outline`. `KiCad` and `Altium` draw a selection
  the way the named tool does; `for_format` picks by source. `Outline` is one line around each selected object of any
  kind, with nothing on its artwork. A selection never hides what lies on or in the
  selected object: on sheets the body is lit in its place in the drawing order, on boards clear items
  still cut the selected artwork. A pad or via is marked on its foremost visible layer only, and a dashed
  wire has grips on its vertices, not on its dashes. A part on the other side of a board is marked around its pads that
  come through to the side in view.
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
- **3.8** `look` (`DrawingLook`) has the colours of `Markers` and `Outline`, of what is under the pointer, of the box that
  is drawn and of the origin. `KiCad` and `Altium` keep the colours of those tools for a selection.

## PV-V2D-4 Drawing

- **4.1** With `set_gpu` layers are drawn by OpenGL, with GLSL 1.30 or ES 3.00. When that fails the view
  goes back to egui triangles by itself, also when the driver refuses a buffer or the offscreen target,
  and stays there until `retry_gpu`. `use_gpu(ctx, true)` makes the GPU the default of every view in the
  context for which the host did not call `set_gpu`. Both take `GpuLayers` or a `bool`. `true` is `On`: every
  board. `Auto` leaves a board with six or more copper layers, shown or hidden, to the CPU, because each copper
  layer costs a pass over the whole view in every frame. The board looks the same either way, but for the edges.
- **4.2** Text needs a font (PV-FONT-2). The host supplies egui's fonts.
- **4.3** Pictures on a sheet are shown with the feature `images`: PNG, JPEG and BMP. Without it, or for
  other formats, a frame names the type.
- **4.4** `legend::layer_legend` (feature `legend`) is a list of layers with colours and switches, made
  of `rusty-components` widgets. Each row has the eye, the colour and the name, from left to right. A row
  without a colour (`ListedLayer::color` is `None`) leaves its place empty, so that the names stay in line. It
  returns whether something changed. The list is one tab stop with the
  arrow keys between its rows; a name makes its layer active, the eye shows or hides it, and Alt-click
  shows only that layer. A right-click on the name, the eye or the colour or Shift+F10 opens its menu: `Show only this
  layer`, `Show all`, `Hide all`, `Copper` (the copper, outline and drill layers) and `Defaults`. There are no
  buttons above the list. A long start that the names of all layers have in common, as in a set of Gerber files called after
  one project, is left out of the rows (`shared_start`). The tooltip of a row has the whole name when the row does not. `LegendOptions::stack` lists the layers from the top face down whichever side is viewed. The
  view keeps that order until its drawing changes, by `set_drawing` or `set_side`. `LayerList` is the same list for the layers of any other view.
  `layer_legend_with_overlays` adds a row above the layers for each kind of marker that the host draws over the
  view (`OverlayLayer`). Such a row has no colour. The eye and the name show or hide it, `Show only this layer`, `Show all` and `Hide all` treat it as a
  layer, `Defaults` sets it to its own default and `Copper` leaves it as it is.
- **4.5** Views on the same OpenGL context share one offscreen layer target per pixel size. Each context has its own
  buffers and targets, also when several take turns.
  When a view changes size, switches to CPU layers or closes, the next layer target request,
  or the next paint of a 3D view, frees any sizes that no view still uses. `free_dropped` does so
  for the buffers and targets of both kinds of view when no view is left to paint.
- **4.6** The layers go into the framebuffer that is bound when egui is painted, the window's or the host's own, and it
  is bound again afterwards. On the web it is always the canvas.
- **4.7** `prepare` makes what the first `show` needs of the visible layers. A view can be made and prepared in a
  background thread.
- **4.8** `legend::drawing_controls` (feature `legend`) are the buttons `Zoom out`, `Zoom in` and `Fit to view` of a drawing. They
  zoom by the step of the plus and minus keys, and their tooltips tell the zoom.
- **4.9** `translate(ctx, words)` (feature `legend`) puts the words of the host in place of the English ones in the layer
  lists, the navigation legend, the buttons of both kinds of view and `ItemView`, for the screen reader too. Each is a
  `ViewWord`. The names of layers come from the drawing and the scene.
- **4.10** With layers on the GPU only the parts of a layer that reach into the view are drawn. An area of 256 points or more
  is filled by counting the triangles over each pixel. They are nested along its outline, so that a pour with thousands of
  holes does not cover the same pixels hundreds of times.
- **4.11** Three or more layers on the GPU that follow each other and are painted again as they were are drawn once more into a
  picture and then shown as that picture, until the camera, the size, a layer or the highlight changes. What egui draws over them, such
  as the outline of what is under the pointer, does not change it. A camera restored outside all the layers keeps
  the GPU path available when the drawing comes into view.

## PV-V2D-5 Library parts

`item::ItemView` (feature `legend`) shows what a library has of one part.

- **5.1** The symbol, the footprint with its pad numbers and the 3D model are in panes beside each other, and
  a pane without content takes no space. The origins of symbol and footprint are marked.
- **5.2** Every pane has a title that a screen reader says. A symbol of several units shows one of them, named
  `Symbol, unit 1 of 2`, with the buttons `Previous unit` and `Next unit`. A model whose file
  could not be loaded is named `3D model (file not loaded)`; of any other the triangles are told. What is written over
  a drawing or a model is light or dark by the background there, not by the theme.
- **5.3** `ItemEvents::pin` is a click in the symbol: the number of the pin, or none beside the pins. The host
  decides what is selected.
- **5.4** All pins with a selected number are highlighted. When the selection changes, a unit that has one of
  them comes on screen, unless the one shown does, and its pin comes into view. The view stays where a person
  moved it while the selection is the same.
- **5.5** `show_with` takes what a host adds: the pads of the selected pins, which are highlighted and come into
  view with them, controls in the panes of the symbol and the footprint, and a pane for a 3D model that the host keeps itself.
  That pane still has the title and the count of triangles of the whole model.
- **5.6** The symbol and the footprint are fitted again when their pane changes its size, until a person or the host moves
  the view (PV-V2D-1.2).

## PV-V2D-6 Measuring

- **6.1** `set_measuring` turns it on and `ruler` says what is measured. While it is on, clicks pick and select nothing,
  nothing is hovered and no selection box is drawn. The camera, `pointer` and the secondary click are as before.
- **6.2** `Ruler::Distance` is from point to point. The pointer takes places within 10 screen points (PV-DRAW-10.1), and the view names
  what it took. Ctrl or Cmd lets go of them. Shift keeps to the nearest direction in steps of 45 degrees from the first point.
- **6.3** `Dimension` has the ends, the length in millimetres, and texts in `unit`: to 1 µm, 0.1 mil or 0.0001 in. The second line has the
  parts along X and Y, without a sign. The value is shown before the last click. The click puts the dimension on the picture and
  `ViewEvents::measured` has its number.
- **6.4** `Ruler::Clearance` is the least distance between two objects (PV-DRAW-10.3), with `≈` before it where curves make it
  less sure. What touches or overlaps has 0 and says so. The second object is looked for on the layer of the first one before others, unless
  that is a hole, and the first on the active layer.
- **6.5** Escape or a change of ruler drops what was picked first. Without a first pick the Escape key is left to the host. Turning measuring off keeps the
  dimensions. `remove_dimension` and `clear_dimensions` take them away.
- **6.6** Dimensions stay when the board is turned over. In another drawing those stay whose ends or objects are where they were,
  within 1 µm, and the others go. It does not matter whether their layer is shown, what else lies there or that an
  object has another number now. A retained clearance shows the current distance and whether the objects
  touch, even for a shift below 1 µm. `ViewState` does not have the dimensions: `keep_dimensions` takes them from a view
  and `restore_dimensions` puts them in another one of the same board, by the same rule, and tells how many went.
- **6.7** The text is at the middle of the part of the line that is in the picture. Texts make room for each other and
  lie over all lines.
- **6.8** `DrawingLook` has the colours, at first those of the 3D view (PV-MEAS-7).
- **6.9** Two or three clicks in quick succession at one place count as one. One that found nothing does not count, so that the
  next one picks at once.

## Desktop checks

On Windows 11 24H2 (26100.9911), Intel UHD Graphics 770, driver 32.0.101.7088, OpenGL 3.3,
the `glow` renderer drew three boards at 960 × 640 with GPU layers on and off. The checks
covered layer visibility, net highlighting, bottom view, mask openings, zoom and selection.
An additional case used a synthetic negative plane. The GPU stayed enabled throughout
the GPU runs. Equal and unequal split views produced the same captures before and after
sharing the layer targets by size.

## Known gaps

- The view does not edit.
