# 3D view

`ecad_egui::scene3d::Scene3dView` shows the scene of [SCENE.md](SCENE.md) in an egui application, with
OpenGL natively and WebGL 2 on the web.

Sources: `crates/ecad-egui/src/scene3d.rs` and `crates/ecad-egui/src/scene3d/`. Tests:
`crates/ecad-egui/tests/progressive.rs` and the test modules in those files.

## PV-V3D-1 Set-up

- **1.1** The host must use egui's `glow` renderer with a depth buffer, in eframe
  `depth_buffer: 24`.
- **1.2** `unavailable()` is true when the shaders could not be built. The view then stays empty and the
  host can say so.
- **1.3** Shaders need GLSL 1.30 or ES 3.00.

## PV-V3D-2 Data

- **2.1** `Scene3dData::build(board, &options, &mut loader)` builds the scene and loads every model.
- **2.2** `Scene3dData::board_only` gives the board first. `component_batches` then adds components
  between frames, and `load_components_parallel` decodes on threads.
- **2.3** `filtered` leaves meshes out, for example by layer (`CpuMesh::layer_id`).
- **2.4** `MemoryModels` loads models from bytes keyed by path, for hosts without a file system. A path
  with a variable is also looked up by the part after it, then by file name alone. As with files on
  disk, `.` and `..` are resolved and the extension matches in lower and in upper case.

- **2.5** `CpuMesh::id` names a mesh: the instance, the component and the number within it. The same
  scene built again, filtered or loaded in steps gives the same names.
- **2.6** `Scene3dData::revision` changes with each build and stays through `filtered` and loading in
  steps. A host that knows two builds to be alike says so with `with_revision`.
- **2.7** `append` puts another scene beside this one, moved and turned, with its own instance number.
- **2.8** Values on the surfaces of a scene are in [FIELDS.md](FIELDS.md).

## PV-V3D-3 Camera and input

- **3.1** `OrbitCamera` turns about a target. Defaults: yaw −60°, pitch 45°, field of view 35°,
  perspective. `Projection::Parallel` has no foreshortening.
- **3.2** Primary drag turns, Shift, middle or right drag pans, the wheel zooms and Home fits. Home
  acts on the same view as the keys of the 2D view (PV-V2D-2.2). A drag keeps the pitch within ±89.9°.
- **3.3** `ViewPreset` is `Top`, `Bottom`, `Front` or `Iso`. `focus_component` moves to a part
  and keeps its height in view. The first scene with something to show is framed by itself.
- **3.4** `Scene3dEvents` reports the component that was clicked, double-clicked or hovered. A part
  behind a shown part of the board is not picked; a fully transparent model never is.
  Bare copper hides parts too when no laminate is shown. Of parts at the same place the last one,
  which is the one seen, is picked; the order of parts does not depend on how they were loaded.
- **3.5** `project` gives the screen position of a scene point; `Scene3dData::from_board` and
  `to_board` convert between board and scene.

## PV-V3D-4 Look

- **4.1** `show_board`, `show_copper` and `show_components` switch the parts of the picture.
- **4.2** `set_net_overlay` shows a net's copper over the board in `net_color`, orange by default, and
  fades the rest by `dim` (0.5), also when the net has no copper to show. Only `None` ends it.
- **4.3** `NetHighlighter` builds that copper in steps between frames and keeps the last 8 nets. Call
  `update` every frame while it answers `Building`.
- **4.4** Selected components are tinted and keep their transparency.
- **4.5** `wireframe` draws component models as the edges of their triangles, without faces, in a
  colour that shows on the background. The board stays solid and hides what is behind it. Parts are
  still picked by their faces. Off by default.
- **4.6** Of a see-through mesh the far side is drawn before the near one, so that a clear lens has no
  bands of the order of its triangles.

## Desktop checks

On Windows 11 24H2 (26100.9911), Intel UHD Graphics 770, driver 32.0.101.7088, OpenGL 3.3,
an eframe `glow` host with a 24-bit depth buffer built and painted 30 successive views of
one board with STEP and VRML models, alternating perspective and parallel projection.
All models loaded and `unavailable()` stayed false. Windows reported 45.3–49.3 MiB of
shared GPU memory for the process across the 30 samples. This run did not exercise
context loss or a driver without shader support.

## Known gaps

- No shadows, and no measuring.
- The view cannot be used with egui's `wgpu` renderer.
