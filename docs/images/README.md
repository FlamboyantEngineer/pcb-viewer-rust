# Pictures

All pictures show the demo designs in `examples/`, drawn by the crates of this repository.

| File | Drawn by |
| --- | --- |
| `board.png`, `net.png` | `ecad_raster::capture` |
| `return-path.png` | `ecad_raster::checks::return_path` |
| `stackup.png`, `stackup-dark.png` | `ecad_draw::stackup::side_view`, `ecad_raster::render_drawing` |
| `schematic.png` | `ecad_egui::DrawingView` |
| `board-3d.png` | `ecad_egui::scene3d::Scene3dView` |

Make them again from the repository root:

```sh
python3 scripts/clean-build.py run --locked -p pcb-viewer-examples --bin pictures
```

The last two need a system EGL with OpenGL ES 3. On Linux Mesa's software renderer will do; no
window or display is needed.
