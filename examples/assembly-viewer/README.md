# assembly-viewer

A small host of assembly editing ([specification](../../specs/ASSEMBLY.md)): two copies of an imported
board ([where it comes from](../boards/README.md)), an enclosure and a standoff. It runs as a native window
and as a web page.

![A board is dragged along X](../../docs/images/assembly-drag.png)

## Run

```sh
python3 scripts/clean-build.py run --locked -p assembly-viewer
```

- Click a part, or its name, to select it. Drag an arrow to move it and an arc to turn it. Escape puts it back.
- The panel on the right shows the pose of the selected part. A number that is typed is taken when Enter is
  pressed or the field is left, exactly as typed. Escape keeps the old one. "Own" and "Off" change the steps of a drag.
- "Align…" asks for a face or an edge of the part that is to move, then for one of the part it goes to.
  Both can be changed until "Apply". An edge goes to a face without turning the part.

![The mounting hole of a board over the bore of the standoff](../../docs/images/assembly-align.png)

![The first board at 40 % over the second one](../../docs/images/assembly-see-through.png)

`view.set_instance_look(1, InstanceLook { opacity: 0.4, ..InstanceLook::default() })` makes one copy of the board
see-through. The other copy, the scene and all that is measured in it stay as they are.

## What the host does

`src/document.rs` is the assembly as an application keeps it, with undo. `src/viewer.rs` has the panel. The
rest is the view's. In short:

```rust,ignore
let mut scene = Scene3dData::default();
scene.append(&board, &Pose::at([-20.0, 20.0, 0.0]).transform()?, 1, 0)?;
scene.append(&board, &Pose::at([20.0, 20.0, 0.0]).transform()?, 2, component_count)?;

let mut view = Scene3dView::new(Arc::new(scene));
view.set_assembly_editing(true);

// In each frame:
for event in view.show(ui, &BTreeSet::new()).assembly {
    if let AssemblyEvent::Committed { instance, from, to } = event {
        document.record(Step { instance, from, to }); // one step of undo
    }
}

// From a property panel, an undo command or a program:
view.set_instance_pose(2, Pose { position: [12.7, 0.0, 0.0], rotation: [0.0, 0.0, 90.0] })?;

// An alignment without a pointer:
view.set_aligning(true)?;
view.align_pick(bottom_of_the_board)?; // what is picked first moves
view.align_pick(top_of_the_standoff)?;
let pose = view.apply_align()?; // the mode stays on for the next one
view.set_aligning(false)?;
```

The features come from `view.features(instance)`. `standoff_features` in `src/parts.rs` shows how a host
supplies one that it knows exactly.

## Tour

```sh
python3 scripts/clean-build.py run --locked -p assembly-viewer -- --tour /tmp/tour
```

A pointer of its own selects a board, drags all six handles in both projections, once with Escape and once
to the end, seats a board on the standoff and puts its hole over the bore,
and makes one board see-through over the other. Each step is checked in numbers, and
no geometry may be uploaded after the first frame. It saves pictures of the steps, two pixels for each point.
On a machine without a screen it runs under Xvfb with Mesa's software renderer.

## Web page

```sh
python3 examples/field-viewer/build-web.py /tmp/assembly-viewer-web --example assembly-viewer
python3 -m http.server -d /tmp/assembly-viewer-web 8000
```

The page needs WebGL 2.

## Setup marker lab

`python scripts/clean-build.py run --locked -p assembly-viewer -- --markers` adds placement
controls to the existing panel. Pick **Point** on each board, **Solid** on the standoff and
**Surface** on the enclosure. The two probes have the same label and distinct IDs. Click a marker
to select it, choose its row to centre it or clear its checkbox to hide it. Moving a part moves
its markers. Escape cancels placement, and the view can still be dragged to turn the scene.

With a folder after `--markers`, the example works the pointer itself. It saves the assembly
alone, the empty lab, the four picks and the diagnostic for a probe with a different revision.
The capture uses 1440 by 900 and 1100 by 700 points, in both themes.
