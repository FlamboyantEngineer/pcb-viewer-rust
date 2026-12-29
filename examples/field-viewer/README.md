# field-viewer

A small host of the viewers that runs: an imported board
([where it comes from](../boards/README.md)) in 3D and 2D side by side, a metal lid with a slot over
part of it, and fields given by formulas. The scene can be cut open, and a plane with values moved
through it. It runs as a native window and as a web page.

The fields are analytic test data, not a simulation result. Their values are known at every point,
so what a view shows or a probe reads can be checked.

| `field=` | Value at (x, y, z) in scene millimetres |
| --- | --- |
| `linear` | x + 2y - 3z |
| `bump` | 1 at pad U1.9, falling smoothly around it |
| `signed` | A signed voltage example in V, the bump at U1.9 less one at C3.1 |
| `phase` | 45 degrees for each millimetre from U1.9, from -180 up to 180 |
| `swirl` | The vector (-y, x, 0) |
| `rotating` | The phasor (1, -i, 0), which turns from X to Y as the phase grows |
| `wave` | cos(45°·x - phase)·exp(-(y/6)²), in 24 frames of 15 degrees |
| `heat` | 25 °C and three sources in parts, so that every side of a part differs. Best with `on=all` |
| `echo` | 0.6 of `wave` 60 degrees later. With `gaps=on` also masked within 1.6 mm of (-3.5, -3) |

Arrows and lines have formulas of their own: `swirl` and `rotating` from above, `current` (a surface
current about the middle, 0 there and 1 at most), `power` (a beam along x) and `poles` (the inverse square
field of a source at U1.9 and a sink at C3.1). `path` is an arc that stands for a path a host has.

The scene has its origin in the middle of the board, at half its thickness, with Z up.

## Cases

The list at the top left leads from the board to small scenes that show a law of physics. Unlike the
fields above, these are computed from that law. Beside the picture stand the law, what there is to see,
what was left out, and both sides of the law as numbers, each worked out on its own from the field.

| `case=` | Shows | Computed with |
| --- | --- | --- |
| `coil` | The magnetic field of a coil of eight turns with 1 A | The law of Biot and Savart along the wire |
| `trace` | The magnetic field of 1 A in a trace on a board | The closed form of a thin strip without ends |
| `plates` | The electric field of two square plates with 100 V | The charge on pieces of the plates (method of moments) |
| `traces` | The electric field between two long traces on a board | The charge on the traces and on the faces of the board, in cross-section |
| `charge` | Gauss's law, with a sphere around a charge and one beside it | A point charge |
| `magnet` | Gauss's law for magnetism, with a sphere around a pole | The closed form of a round bar magnet |
| `induction` | Faraday's law: a swinging field in a core and the loop around it | A long, even core |
| `displacement` | Ampère's law with Maxwell's term: a capacitor that is being charged | An even field in the gap |
| `wave` | All of them together: a flat wave | A plane wave in empty space |

`cargo test` compares these fields with values from textbooks, such as that of a ring on its axis or the
capacitance of flat strips by conformal mapping, and both sides of each law with each other. They are
lessons and not a solver for a design.

## Run

```sh
python3 scripts/clean-build.py run --locked -p field-viewer -- lid=on field=bump
```

A click in the 2D view selects a pad in both views and places the probe. "Copy state" in the menu
"Keep" copies the words that show the same again. "Save 3D view" keeps what that view
shows as text, and "Restore 3D view" goes back to it.

## State

Everything the window shows is a `State`, set by `key=value` words after the command or in the query
of the web page (`index.html?lid=on&field=bump`). A word that means nothing is an error.

| Key | Value |
| --- | --- |
| `case` | `off` for the board, or a case from the table above. It sets the camera and starts what moves, so `yaw`, `pitch`, `frame` and `play` come after it |
| `show` | What is drawn of a case: `none`, or some of `colors`, `lines` and `arrows` joined by commas |
| `view` | `both`, `3d`, `2d` or `section`, which is the section beside the 3D view. Below 760 points of width the views become tabs |
| `side` | `top` or `bottom`, for the 2D view |
| `camera` | `top`, `bottom`, `front` or `iso`: sets `yaw` and `pitch` |
| `yaw`, `pitch`, `distance`, `target` | The 3D camera in degrees and millimetres; `target=x,y,z`. What is left out fits the board |
| `projection` | `perspective` or `parallel` |
| `center`, `scale` | The 2D camera: a board point `x,y` in millimetres, and points per millimetre |
| `hide` | Layers joined by commas: `top_silkscreen`, `top_paste`, `top_soldermask`, `top_copper`, `board`, `vias`, `bottom_copper`, `bottom_soldermask`, `bottom_paste`, `bottom_silkscreen` |
| `lid`, `components` | `on` or `off` |
| `field` | `off` or a field from the table above |
| `on` | What the field lies on: `copper`, `top`, `all` or `none` |
| `cut` | `off`, `xy`, `xz`, `yz` or `tilt,turn` in degrees: where the scene is cut open |
| `cutat`, `cutflip` | The place of the cut in millimetres, and `on` to look from the other side. They come after `cut` |
| `cuts` | `all`, or `lid` to leave the board whole |
| `slab` | `off` or the millimetres that are kept behind the cut |
| `plane` | `off`, `linked` for values in the cut, or a direction as in `cut` for a plane of their own |
| `planeat`, `planeflip` | As `cutat` and `cutflip`, for that plane |
| `source` | `formula`, or `layers` for six level layers of samples with interpolation between them |
| `handle` | `on` or `off`: the handle that moves the plane, or else the cut |
| `seccenter`, `secscale` | The section view: a place `u,v` in the plane in millimetres, and points per millimetre |
| `pad` | `off` or a pad such as `U1.9` |
| `arrows` | `off`, `swirl`, `rotating`, `current`, `power` or `poles`. Those on copper lie on the side of `side` |
| `lines` | `off`, one of the same, or `path` |
| `phase` | The angle of `rotating`, from 0 up to 360 degrees |
| `retrace` | `on` traces lines again as the phase changes; with `off` they go |
| `seeds` | Where lines start: `click` (around the probe), `line`, `plane` or `copper` |
| `length` | Of arrows: `direction`, `proportional` or `log` |
| `spacing` | Millimetres between arrows, from 0.25 to 10 |
| `ontop` | `on` draws arrows and lines over everything |
| `probe` | `off` or a scene point `x,y,z`. In the plane of the section and on `wave` and `echo` it is pinned |
| `frame` | From 0 to 23, for `wave` and `echo` |
| `play` | `on` plays them, with every instant between two frames in its own picture |
| `compare` | `off`, `pair` for the field beside `echo`, or `difference` for the field less `echo`. The frames of the two are stated to be comparable; other fields are refused |
| `restore` | `on` saves the 3D view as text, changes it and restores it. The picture is the same as with `off` |
| `edges` | `on` draws the edges of the triangles that carry the values |
| `onlygaps` | `on` leaves the values out and shows only the places without one, with a list of them |
| `marks` | `off`, `all`, `gaps` or `near` (1 mm around the probe): marks at the places of the samples, at most 20 000. `gaps` lists the places without a value too |
| `hotspots` | `off`, `high`, `low` or `size`: the five values that stand out, at least 1 mm apart |
| `profile` | `off` or the points `x,y,z,x,y,z` and so on of a line. The menu "Data" takes it from two clicks |
| `along` | What the profile reads: `surface`, `plane` or `volume` |
| `figure` | `on` shows the views alone, with a caption and, in a parallel projection, a scale bar |

## Pictures without a screen

`--capture DIR` opens the window, saves one PNG for each `--shot NAME` and closes it. `--size` is the
size of the window in points and `--density` the pixels for each point. Words before the first
`--shot` hold for all of them. On Linux this needs Xvfb, Mesa and `libxkbcommon-x11-0`:

```sh
xvfb-run -a -s "-screen 0 3840x2400x24" env LIBGL_ALWAYS_SOFTWARE=1 \
    python3 scripts/clean-build.py run --locked -p field-viewer -- --capture /tmp/shots \
    --size 1280x760 lid=on \
    --shot bump field=bump probe=7.8,-0.75,0.8 \
    --shot narrow --size 420x720 --density 2 field=linear \
    --shot below lid=off side=bottom camera=bottom
```

The lid cut open, then a plane with values moved through the opening:

```sh
    --shot open view=section lid=on cut=xz cutat=-0.75 \
    --shot under view=section lid=on cut=xz cutat=-0.75 cuts=lid field=bump plane=xy planeat=1.4 \
    --shot across view=section lid=on cut=xz cutat=-0.75 field=linear on=none plane=yz planeat=7.8
```

A figure for a document, with its legend, unit, scale bar and caption:

```sh
    --shot figure --density 2 figure=on view=3d projection=parallel camera=top field=bump lid=off
```

Beside `NAME.png` lies `NAME.txt` with the words that take the same picture again, also when the camera
was not given: `field-viewer --capture DIR $(cat NAME.txt)`.

`--cases DIR` draws small scenes whose answer is known at each place: the same samples as cells, as
triangles and as grids of other shapes, one after the other in one view, then the difference of two
fields on two copies of the imported board, the second one turned and moved, and lines that would
cut the corner of a masked cell. Each place is compared with the pixel and, for a heatmap, the probe
there. It names what differs and then fails.

With `--verify`, a picture with a field is compared with the last one without. Give that one the same
camera, cut and rows of controls, and `handle=off` to both. For frames that is `field=off
compare=difference`, and for two views side by side `field=off compare=pair`. With a pair both views are
checked. When only the frame differs from the picture before, no geometry may be uploaded:

```sh
    --verify view=3d on=all distance=26 --shot plain field=off compare=difference \
    --shot middle field=wave frame=7 --shot less field=wave frame=8 compare=difference
```

The virtual screen has to be larger than size times density. The names of the files are printed.
The command fails when a picture is not taken. With `--verify` it also fails when the pixels of a
field, of arrows or of lines do not have the colours of what is probed there. Pictures without any
of them come first: later ones must equal them wherever nothing is probed.

## Times

`--bench` builds a board of about 400 000 triangles with a field of a million samples in each frame and
prints a table: what building took, and for every step the time of a frame, of the change itself and
the bytes held on the GPU and by the process. The steps are the board alone, a field, 240 frame
switches, other ranges, palettes and phases, a moving clip and plane, the data tools, and 40 times
closing and opening. It takes a minute or two on a software renderer, whose times say
nothing about a graphics card. The table names it when `LIBGL_ALWAYS_SOFTWARE` is set.

```sh
xvfb-run -a -s "-screen 0 1600x1000x24" env LIBGL_ALWAYS_SOFTWARE=1 \
    python3 scripts/clean-build.py run --locked --release -p field-viewer -- --bench
```

## Web page

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --locked --version <the version of wasm-bindgen in Cargo.lock>
python3 examples/field-viewer/build-web.py /tmp/field-viewer-web
python3 -m http.server -d /tmp/field-viewer-web 8000
```

This writes `index.html`, `field_viewer.js` and `field_viewer_bg.wasm`. The page needs WebGL 2.
The words of a state go in its query, `?field=bump&lid=on`, or in `data-state` of its canvas.

A picture at another pixel density needs Chromium started with `--force-device-scale-factor=2`. With
the emulated `deviceScaleFactor` of Playwright the browser reports the canvas in CSS pixels, and the
page is drawn at half its size and stretched.

## Colour scale

Select **Scale** on a surface field, or start with `editor=on field=heat on=all`.
Try `field=signed` for a symmetric voltage scale, `field=phase` for a cyclic one
or `gaps=on` to inspect absent and invalid samples. Use `light=on` for the light theme.

A host keeps one `ecad_egui::field::ScaleSettings` per quantity. Start with
`default()` for automatic bounds or `from_scale` for a fixed scale. Pass the
same statistics to `show` and `scale`. Name the scope in the editor and use
`Stats::union` for a shared range across frames. Use the returned scale for
`FieldLayer::with_scale`, `FieldPlane::with_scale`, the matching vector paint
and `color_legend`. An empty result has no numeric range. Keep editing state
separate from the field and from `FrameSequence`. The existing `frame_controls`
use the time or frequency on each frame when present.

## Numerical cell inspection

Run the native lab from the workspace root with a fresh output directory.

```sh
python scripts/clean-build.py run --locked -p field-viewer --example inspect_cells -- out/inspection
```

The lab captures the same cut in the scene and the section view. The first pair has
9,072 cells and the second 187,200. The light theme shows neutral edges, the dark theme
aspect ratio. The selected cell is inside the stack. Its upper contact has a centre
marker and a measured area label. Both fixtures use 1 mm by 1 mm cells and repeat
1, 0.5, 0.25 and 0.75 mm thicknesses. The area comes from that 1 mm square.

The adapter lives in `ecad_scene::field::inspection` and is re-exported as
`ecad_egui::field::inspection`. The lab source shows the complete calls.

1. Share the existing `ecad_field::CellMesh`. The host supplies a `CellTag` per cell.
   Keep the indices of hidden cells. Set `visible` from current physical visibility and
   any isolation, and set one bit per region exterior side in local -X, +X, -Y, +Y, -Z, +Z
   order. For nonmatching contacts a bit refers to the entire cell side. Do not infer a
   contact footprint from that bit.
2. Create `Inspection` once per geometry, visibility, selection or style change. Give
   `layers.clone()` to `Scene3dView::set_fields`. Show `shown_sides` and `total_sides`
   when edges are sampled. All visible sides still participate in depth and picking.
   Geometry remains bounded by the cell limit and the cut by `MAX_TRIANGLES`.
3. After moving the existing scene cut, call `section(scene, plane)` and give
   `planes.clone()` to `set_field_planes`. Use `planes.first()` as the section field.
   Dropping the previous cut lets the existing field and picking caches release it.
4. Pass a current `probe_at` or `probe_clicked` result to `hit`. A side is identified
   by the pair of cell index and local side number. A section hit has no side.
   Display findings and contact centroids with `SetupMarker` and `SetupAnchor::World`.
   Hide markers whose host cells are filtered out. Keep the area in the label when the
   contact polygon is unavailable.
5. For `Mode::Size` or `Mode::Aspect`, give `legend()` to `color_legend`. The other
   modes use theme inks and host swatches. The adapter leaves camera, physical scene,
   visibility, analysis data and field samples unchanged.
