# Viewer build workflows

Run at the repository root with Python 3.11 or newer. The commands below work in
PowerShell. In a Linux or WSL shell use `python3` in place of `python`.
For local development, check `python -B ../pcb-dev.py --help` for v2.2 and use
`python ../pcb-dev.py viewer check --workspace ::: test --workspace`.
In any row below replace `scripts/clean-build.py` with `../pcb-dev.py viewer`
for incremental work. The launcher pins target and build directories to the
existing host cache. It reserves that cache through programs and profilers.
Only PCB Copilot may retire the shared cache. The v2.2 launcher enables incremental dev
and test compilation with debug information disabled. For breakpoints run
`python ../pcb-dev.py viewer --full-debug test`. Inspect the shared storage
budget with `python ../pcb-dev.py storage`. Release and CI profiles are unchanged.
Use `python ../pcb-dev.py viewer --preview check` to inspect a local build.
If the launcher is missing, explicitly choose the cold runner below.
On a busy lease, insufficient space or an unsafe path, resolve the problem
before retrying. A cold build does not bypass a safety check.

After two successful shared runs with no new private outputs, use
`python ../pcb-dev.py retire viewer` to inspect old private files. Review
the paths, then use `python ../pcb-dev.py retire viewer --apply` for
confirmed disposable output only. Compare reported logical bytes with
the volume's free-space change separately. Hard links and other builds
can make those numbers differ.

The following standalone and CI commands each start a cold build. A command with `:::` between stages
keeps the same lease and the files produced by its earlier stages.

## Entry points

| Task | Command |
| --- | --- |
| Check all crates and examples | `python scripts/clean-build.py check --locked --workspace --all-targets --all-features` |
| Lint both feature sets | `python scripts/clean-build.py clippy --locked --workspace --all-targets -- -D warnings ::: clippy --locked --workspace --all-targets --all-features -- -D warnings` |
| Test both feature sets | `python scripts/clean-build.py test --locked --workspace ::: test --locked --workspace --all-features` |
| Test the drawing without the bundled fonts | `python scripts/clean-build.py test --locked -p ecad-draw -p ecad-svg` |
| Check interactive drawing and picking against the bundled-font digests | `python scripts/clean-build.py test --locked -p ecad-egui --features liberation-fonts --test view_output` |
| Measure synthetic large-board frame times | `python scripts/clean-build.py test --locked --release -p ecad-egui --test view_speed -- --ignored --nocapture` |
| Compile benchmark targets | `python scripts/clean-build.py bench --locked --workspace --no-run` |
| Run STEP model regressions | `python scripts/clean-build.py test --locked -p pcb-scene3d --features step` |
| Convert a component to GLB | `python scripts/clean-build.py run --locked --release -p pcb-scene3d --features step,glb --example model2glb -- "part.step" "part.glb"` |
| Repair models from code | `python scripts/clean-build.py run --locked -p pcb-scene3d --features step --example modeledit -- "OUTPUT_DIR"` |
| Build optimized libraries | `python scripts/clean-build.py build --locked --release --workspace --all-features` |
| Run the example on an imported board | `python scripts/clean-build.py run --locked -p field-viewer -- lid=on field=bump` |
| Run the example of materials and interfaces | `python scripts/clean-build.py run --locked -p material-viewer` |
| Run the example of an assembly | `python scripts/clean-build.py run --locked -p assembly-viewer` |
| Run the example of the solids for analysis | `python scripts/clean-build.py run --locked -p analysis-viewer -- --report` |
| Look at the contacts of an example assembly | `python scripts/clean-build.py run --locked -p contact-viewer` |
| Measure contact checks of large assemblies | `python scripts/clean-build.py run --locked --release -p pcb-scene3d --example contacts` |
| Measure bodies of known dimensions, in a window or as a check | `python scripts/clean-build.py run --locked -p measure-viewer`, with `-- --check` for the check |
| Compile for WebGL 2 | `python scripts/clean-build.py build --locked -p ecad-egui --all-features --target wasm32-unknown-unknown` |
| Build the crates from their packages, without uploading | `python scripts/clean-build.py package --locked --workspace` with an `--exclude` for `ecad-egui` and each example, as in the workflow |
| Check a crate's license texts and notices | `python scripts/check-packages.py` |
| Build API documentation | `python scripts/clean-build.py doc --locked --workspace --no-deps --all-features` |

The native interactive viewer and the WebGL 2 viewer are libraries. The application
embedding the viewer owns launch and packaging. [The example](../examples/field-viewer/README.md) has
its own window, pictures and web page. Install the web target with
`rustup target add wasm32-unknown-unknown`. The web build resolves to
`target/wasm32-unknown-unknown/debug/`, including `libecad_egui.rlib`.
The model converter writes the specified output file. Choose an unused destination
outside `target/` for a GLB you want to keep.

The timing benchmark runs as an ignored release test. Keep measurement logs outside
`target/`. To print the rendering digest table for review, set `PRINT_DIGESTS=1`
for the rendering test and append `-- --nocapture`. Review any differences before
editing the expected values. The table is evidence, never a cleanup input.

## Workspace ownership

The root manifest and lockfile cover `ecad-model`, `ecad-project`, `ecad-edit`, `ecad-field`, `ecad-generate`, `ecad-draw`,
`ecad-svg`, `ecad-raster`, `ecad-scene`, `ecad-egui`, `pcb-scene3d`, the examples package and the runnable examples
`analysis-viewer`, `assembly-viewer`, `contact-viewer`, `field-viewer`, `material-viewer` and
`measure-viewer`, with `examples/shell` for the window, the pictures and the web start they share. For standalone builds both Cargo target and build directories resolve to the workspace's own `target/`. This project has no checked-in Cargo
output overrides, IDE tasks, separate native launch script or packaging pipeline.
The GitHub Actions workflow runs lint, tests and the web build as one invocation.
It restores no target cache. Formatting with `cargo fmt --all --check` does not
compile anything.

The managed command owns Cargo outputs for every profile and target, including
incremental files, test and example executables, symbols, build scripts, generated
documentation and fingerprints. The runner pins `CARGO_TARGET_DIR`,
`CARGO_BUILD_TARGET_DIR` and `CARGO_BUILD_BUILD_DIR` to this workspace's `target/`
and rejects command-line overrides such as `--target-dir` and `--build-dir`.
Sibling checkouts and their independent
outputs, the registry, installed toolchains, tracked source and test fixtures,
font files and licences, reference geometry, baselines, user CAD files and exported
artifacts stay outside cleanup. Building this library as a path dependency does
not launch its cleaner.

The file readers, autorouter, footprint and schematic repositories use this script
too. Their `scripts/clean-build.py` is a launcher that runs the one here for their own checkout:
it locks and cleans the reader, never this workspace. Its text is in
`scripts/test_clean_build.py`, which tests it; change it there and in the readers together.

### Earlier local probes

The following names came from one-off development checks. No workspace target or
regular CI step creates them. A directory name alone is insufficient proof that
its contents are disposable.

| Location under `target/` | Producer and contents |
| --- | --- |
| `opacity-perf-*` | A temporary Cargo timing harness for Altium layer preparation and copper coverage. The nested Cargo target is generated. Preserve source and timings. |
| `verify-merge-*` | A temporary canvas comparison project used during merge verification. Its source snapshots and expected digests are comparison evidence. |
| `viewer-altium-profile-*` | A temporary Cargo diagnostic for embedded STEP models. Its timings, mesh bounds, diagnostics and source explain a model loading failure. |
| `viewer-step-profile-*` | A temporary STEP diagnostic for assembly placement and spline evaluation. Preserve its records and source. |

The cold runner moves recognized probe sources, logs, captures, timing tables
and raw coverage measurements into a unique batch under `target/evidence/`
before cleaning generated outputs. Existing top-level reports and captures
stay in place. Keep new reports and reference images outside Cargo outputs.

### Test scratch

Each managed test or benchmark in the viewer, Altium, KiCad, schematic and
autorouter workspaces gets a marked `.pcb-test-<id>` directory in that
checkout. The launcher discards inherited `PCB_TEST_TMPDIR` settings.
Each test creates its own job folder and holds a shared file lock while
using it. The scene tests write synthetic models there. The raster test
uses a read-only SVG fixture. The runner hashes original Altium samples
before and after tests, including failed tests.

The runner checks for abandoned jobs before the next build or test.
It requires a matching owner record, an exclusive lock, no tracked content
and only the exact fixture paths listed in `scripts/pcb_test_scratch.py`.
It leaves ambiguous, redirected or busy jobs for inspection. Preview and
metadata commands never recover or create test jobs.

## Coordination and checks

A managed invocation holds `.pcb-build.lock` in the repository root through the
last consuming stage. Start a profiler using a managed `run` or `test` command.
If another invocation is active, let it finish or stop it from its own terminal.
For a locked or unexpected path, inspect the diagnostic and preserve any work
before retrying. Leave the lock file in place. Run `--preview` before retrying
when ownership is unclear.

```powershell
python -B scripts/test_clean_build.py
python -B scripts/test_viewer_cleanup.py
python -B scripts/test_pcb_test_scratch.py
```

```sh
python3 -B scripts/test_clean_build.py
python3 -B scripts/test_viewer_cleanup.py
python3 -B scripts/test_pcb_test_scratch.py
```

The viewer-specific check creates a temporary Git repository with spaces in its
path and an offline Rust program. Once the program signals readiness, a second
managed invocation must fail while the running executable stays available. After
release, a fresh check must remove that executable and retain the recorded
measurement. This fixture also checks that stale binaries from the four historical
probe layouts are removed while their source and measurements survive. The test
never points cleanup at this workspace.
