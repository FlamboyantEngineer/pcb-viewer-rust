## Local incremental development (PCB suite)

Check `python -B ../pcb-dev.py --help` for v2.2 and the viewer alias. For local development use
`python ../pcb-dev.py viewer check` or `python ../pcb-dev.py viewer test`.
If the launcher is absent, explicitly select the cold runner below. A busy
lease or safety diagnostic must be resolved before another run.
Only PCB Copilot maintains the launcher and the shared cache.
Group related stages with :::. The libraries share .pcb-cache outside Git.
Use the existing clean-build.py for explicit cold verification, CI and release
gates. Its private target is separate from the incremental cache. Do not run
cargo clean against shared outputs. No automatic retries after a safety error.

# Viewer development

- For standalone or CI verification, run every top-level build, check, test, Clippy, run, benchmark, example, release,
  documentation or WebAssembly compilation from this root with Python 3.11+ and
  `scripts/clean-build.py`. Use `python` in PowerShell or `python3` on Linux and WSL.
- For a combined check use `python scripts/clean-build.py check --locked --workspace ::: test --locked --workspace --all-features`.
  Put dependent stages in the same invocation so they share the clean outputs.
- Use `python scripts/clean-build.py --preview build --locked --workspace` to inspect
  planned cleanup. Plain Cargo, IDE background checks and direct compiler commands
  bypass it. Formatting checks can use `cargo fmt --all --check` directly.
- Wait for other builds, tests and profiling runs to release the workspace. Keep
  `.pcb-build.lock` intact. Resolve ownership conflicts before retrying. Never
  terminate an unrelated process or clean a sibling checkout.
- Keep reference models, fixtures, expected digests, captures, timing results and
  deliverables outside disposable Cargo outputs. Add synthetic fixture paths
  to `scripts/pcb_test_scratch.py` with tests. Never reuse an old test directory.
- Preserve the delegated `WORKSPACE`, `parse(args) -> (preview, stages)` and
  `main(*, after=None)` interfaces. Coordinate API changes with PCB Copilot.
- For build tooling changes run `python -B scripts/test_clean_build.py` and
  `python -B scripts/test_viewer_cleanup.py` and `python -B scripts/test_pcb_test_scratch.py` first. Follow
  [the viewer workflows](docs/clean-build.md) for rendering and web checks.
- Follow the [code quality rules](docs/code-quality.md): finished work, comments that give reasons, no hidden
  failures, no copied blocks. Run `python3 scripts/check-slop.py` before every commit; CI runs it too.
- For a change of that script run `python3 -B scripts/test_check_slop.py`, and run the script on the other six libraries.
- The license texts in each crate are copies of those at the root. After a change of them, or of what a crate takes from others, run
  `python3 scripts/check-packages.py`.
- A behaviour change updates its specification in [specs/](specs/README.md) in the same pull request.

## Local storage

Local launcher v2.2 runs incremental dev and test builds without debugging symbols.
Use `python ../pcb-dev.py viewer --full-debug test` for breakpoints.
Inspect `python ../pcb-dev.py storage` or `python ../pcb-dev.py doctor` for cache
pressure. Keep the managed lease through all consumers. Use the normal launcher
for linked checkouts. Reserve private cold builds for explicit verification or CI.
