# analysis-viewer

Shows a board as the closed solids that `pcb_scene3d::analysis` makes of it
([specification](../../specs/ANALYSIS-GEOMETRY.md)). It computes nothing from them.

```sh
python3 scripts/clean-build.py run --locked -p analysis-viewer                     # a window
python3 scripts/clean-build.py run --locked -p analysis-viewer -- --report         # text
python3 scripts/clean-build.py run --locked -p analysis-viewer -- --capture OUT    # a picture of each view
```

Without a file it shows [a synthetic board](../boards/README.md) of 20 × 10 mm with four copper layers: a
castellated pad, an edge that is plated for 6 mm and bare for the rest, a plated cut-out, a plane that
keeps clear of a filled and capped via, and a track of another net that ends below the plating. An `ecad-model` design as JSON
can be given instead, for example `examples/boards/sensor-module.json`, which gives no plating, so that every thickness
is assumed and listed.

![The solids by role](../../docs/images/solids-roles.png)

| View | Shows |
| --- | --- |
| Picture | `build_scene`, for comparison. Changing the chord tolerance does not touch it |
| Roles | Foil, hole walls, castellations, caps, plated edges, fills and dielectric |
| Conductors | One colour for everything that touches |
| Quality | Which thicknesses the board gives and which were assumed, and nets that touch |

A solid selected in the list is highlighted, and its dimensions, origins and conductor are given below. "Two
placements" adds the board again, turned by 90°. Both have the same ids.

`--foil`, `--hole-wall`, `--cap` and `--edge` give thicknesses in millimetres for what the board leaves out.
On Linux the window needs `libxkbcommon-x11` or Wayland, and OpenGL. `xvfb-run` is enough for `--capture`.
