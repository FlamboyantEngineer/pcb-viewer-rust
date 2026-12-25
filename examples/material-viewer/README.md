# material-viewer

A small host that shows the materials of an assembly and the interfaces in it
([specification](../../specs/MATERIALS.md)): two copies of a board with four copper layers, the first
one in a metal housing with a gasket, a lid and a pad between lid and chip. Everything is made in
`src/assembly.rs`, so there is no file to load.

`src/map.rs` is what an application has to make: the solids that a mesh does not show by itself, their
materials, and what was decided where two of them meet. `src/app.rs` shows it and follows the clicks.

![The leads, dies and gasket in their colours, everything else see-through](../../docs/images/materials-isolated.png)

| In the assembly | Shows |
| --- | --- |
| Leads of copper alloy C194 in one copy, of alloy 42 in the other | Two instances of one model with different materials |
| Housing and gasket in one mesh | Two solids told apart by their triangles |
| Ends of the leads | A face with a material of its own |
| Mould and gasket | Estimated materials |
| Terminals of the capacitors in the second copy | Missing materials |
| Body of the capacitors in the second copy | Two sources that disagree |
| Pad between chip and lid | Heat passes against 4.2 K/W, current does not |
| Board on the bosses of the housing | Heat passes as through one piece, current against 2.5 mOhm |
| "Replace the lid", then "Assign materials again" | An assignment that is out of date, and a fresh one |

The names and numbers are examples and no design data.

## Run

```sh
python3 scripts/clean-build.py run --locked -p material-viewer
python3 scripts/clean-build.py run --locked -p material-viewer -- isolated
```

The word is a state to start in: `original`, `materials`, `open`, `isolated`, `selected`, `thermal`,
`electrical`, `contact`, `replaced`, `turned` (the same from elsewhere) or `field`. The web page takes it as `?show=isolated`.

## Pictures and checks without a screen

On Linux this needs Xvfb, Mesa and `libxkbcommon-x11-0`:

```sh
xvfb-run -a -s "-screen 0 1600x1000x24" env LIBGL_ALWAYS_SOFTWARE=1 \
    python3 scripts/clean-build.py run --locked -p material-viewer -- --capture /tmp/shots
```

`--capture DIR` saves a picture of each state. `--verify` goes from a field to the materials and back,
isolates, replaces the lid and assigns again, all in one view. It fails when the field or the materials
do not come back with the same pixels, or when a step uploads more geometry than it may: nothing for
all but the first look at the materials and the new lid.

## Web page

As for [the field viewer](../field-viewer/README.md#web-page), with `--example material-viewer`:

```sh
python3 examples/field-viewer/build-web.py /tmp/material-viewer-web --example material-viewer
```
