# measure-viewer

A small host of the 3D view that measures bodies of known dimensions: two blocks 10 mm apart, a plate with
a 3.2 mm hole, a block tipped onto its corner 0.7 mm over another, a ball that is only triangles, and a post
with eight sides that may be meant as a round one. How measuring works is in
[MEASURE.md](../../specs/MEASURE.md).

```sh
python3 scripts/clean-build.py run --locked -p measure-viewer                     # the window
python3 scripts/clean-build.py run --locked -p measure-viewer -- --check          # no window
python3 scripts/clean-build.py run --locked -p measure-viewer -- --capture DIR    # pictures
```

In the window, click to pick, press Escape to cancel and Enter to finish an area. The panel lists each
dimension beside what the same query gives by a call, without the view. "Parts" takes a part out of the view,
and the slider moves a block. "Replace all models" loads the same shapes again: all dimensions then say that
their geometry was replaced.

`--check` prints every value beside the dimension that its body was made with, and fails when one is farther
off than the tolerance it gives. `--capture` moves a pointer of its own over the window and saves what it
shows into a folder that exists.

As a web page, with the version of `wasm-bindgen` that `Cargo.lock` has:

```sh
python3 examples/field-viewer/build-web.py OUT --package measure-viewer
```
