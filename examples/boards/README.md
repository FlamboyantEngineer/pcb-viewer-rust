# Imported boards

Boards, most read from files of other tools, saved as `ecad-model` designs in JSON
([specs/JSON.md](../../specs/JSON.md)), so that examples and tests can show a real import without
depending on a file reader.

## plated-edges.json

A synthetic board for [the analysis viewer](../analysis-viewer/README.md), not read from a file: the board of
`crates/pcb-scene3d/tests/common/mod.rs`, whose comments give its dimensions.

## sensor-module.json

A sensor module of 33.3 x 20 mm with two copper layers: 42 tracks, 15 vias, a ground pour on the
bottom, 14 plated pad holes, two unplated mounting holes and rounded corners. The header is at one
end and the mounting holes at the other, so a mirrored or turned board shows. It has no slots, no
cutouts, no inner copper and no parts on the bottom.

| | |
| --- | --- |
| Source | <https://github.com/FlamboyantEngineer/kicad-tools-rust> |
| Commit | `80c41d2ac5c1a952b0407864aecfcea81bec2d81f33927222e593fafad1645f7` |
| File | `docs/samples/sensor-module.kicad_pcb` |
| License | MIT OR Apache-2.0, as this repository |
| SHA-256 of the source | `8daa235b590107161c4c9b0c9e21f55a1ccbb22c820478ef632ceda02eecc646` |
| SHA-256 of the snapshot | `9103d13f990c46ef0c0541f78af46cf21c5cc72939b42e1b0045f411a146e655` |

[import/](import) is the program that made it. It is a package of its own, outside this workspace,
and needs a checkout of kicad-tools-rust beside this repository. From the root:

```sh
git -C ../kicad-tools-rust checkout --detach 80c41d2ac5c1a952b0407864aecfcea81bec2d81f33927222e593fafad1645f7
cargo run --locked --manifest-path examples/boards/import/Cargo.toml --target-dir "$(mktemp -d)" -- \
    ../kicad-tools-rust/docs/samples/sensor-module.kicad_pcb examples/boards/sensor-module.json
sha256sum examples/boards/sensor-module.json
```

The other public board
there, `tests/samples/connector-demo.kicad_pcb`, has six plated holes and two tracks on one side,
and no vias, pour or unplated hole.
