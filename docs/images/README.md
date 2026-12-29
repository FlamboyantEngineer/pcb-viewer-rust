# Pictures

The pictures show the designs in `examples/`, drawn by the crates of this repository.

| File | Drawn by |
| --- | --- |
| `board.png`, `net.png` | `ecad_raster::capture` |
| `return-path.png` | `ecad_raster::checks::return_path` |
| `stackup.png`, `stackup-dark.png` | `ecad_draw::stackup::side_view`, `ecad_raster::render_drawing` |
| `schematic.png` | `ecad_egui::DrawingView` |
| `board-3d.png` | `ecad_egui::scene3d::Scene3dView` |
| `contact-area.png`, `overlap.png` | `ecad_egui::contact` in `examples/contact-viewer` |
| `solids-*.png` | the 3D view in `examples/analysis-viewer` |
| `model-edit.png` | `ecad_egui::scene3d::Scene3dView`, before and after `pcb_scene3d::edit` |
| `spacing.png` | both views, with paths of `pcb_scene3d::spacing` |
| `field-*.png` | both views in `examples/field-viewer`, with analytic test data |
| `inspection/*.png` | [Numerical cell inspection](../../examples/field-viewer/README.md#numerical-cell-inspection) in the native field viewer lab |
| `materials-*.png` | the 3D view in `examples/material-viewer` |
| `assembly-*.png` | the 3D view in [the assembly viewer](../../examples/assembly-viewer/README.md) |

Make them again from the repository root:

```sh
python3 scripts/clean-build.py run --locked -p pcb-viewer-examples --bin pictures
```

`solids-*.png` come from [the analysis viewer](../../examples/analysis-viewer/README.md),
`field-*.png` from [the field viewer](../../examples/field-viewer/README.md), `contact-area.png` and
`overlap.png` from [the contact viewer](../../examples/contact-viewer/README.md), and `materials-*.png` from
[the material viewer](../../examples/material-viewer/README.md). `schematic.png`, `board-3d.png`,
`model-edit.png` and `spacing.png` need a system EGL with OpenGL ES 3. On Linux Mesa's software renderer will do; no
window or display is needed.
