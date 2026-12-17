# Viewer development

- Run every top-level build, check, test, Clippy, run, benchmark, example, release,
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
  deliverables outside disposable Cargo outputs. Use temporary directories for probes.
- For build tooling changes run `python -B scripts/test_clean_build.py` and
  `python -B scripts/test_viewer_cleanup.py` first. Follow
  [the viewer workflows](docs/clean-build.md) for rendering and web checks.
