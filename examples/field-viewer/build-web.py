#!/usr/bin/env python3
"""Builds an example for the web: index.html, field_viewer.js and field_viewer_bg.wasm.

    python3 examples/field-viewer/build-web.py OUT            with scripts/clean-build.py
    python3 examples/field-viewer/build-web.py OUT --cargo    with plain Cargo and its target directory
    python3 examples/field-viewer/build-web.py OUT --package measure-viewer    the other example

OUT has to lie outside the repository. Needs the wasm32-unknown-unknown target and wasm-bindgen-cli
at the version Cargo.lock has."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
TRIPLE = "wasm32-unknown-unknown"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("out", type=Path)
    parser.add_argument("--cargo", action="store_true")
    parser.add_argument("--package", choices=("field-viewer", "measure-viewer"), default="field-viewer")
    options = parser.parse_args()
    package = options.package
    name = package.replace("-", "_")
    out = options.out.resolve()
    if out.is_relative_to(ROOT):
        parser.error("OUT has to lie outside the repository")
    lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    wanted = re.search(r'name = "wasm-bindgen"\nversion = "([^"]+)"', lock)[1]
    found = shutil.which("wasm-bindgen")
    version = subprocess.check_output([found, "--version"], text=True).split()[1] if found else "none"
    if version != wanted:
        sys.exit(f"wasm-bindgen {wanted} is needed, found {version}: "
                 f"cargo install wasm-bindgen-cli --locked --version {wanted}")
    build = ["build", "--locked", "-p", package, "--bin", package, "--profile", "web",
             "--target", TRIPLE]
    if options.cargo:
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        subprocess.run(["cargo", *build], cwd=ROOT, check=True)
    else:
        target = ROOT / "target"
        subprocess.run([sys.executable, ROOT / "scripts" / "clean-build.py", *build], cwd=ROOT, check=True)
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run([found, target / TRIPLE / "web" / f"{package}.wasm", "--target", "web", "--no-typescript",
                    "--remove-name-section", "--out-dir", out, "--out-name", name], check=True)
    shutil.copyfile(ROOT / "examples" / package / "web" / "index.html", out / "index.html")
    for file in ("index.html", f"{name}.js", f"{name}_bg.wasm"):
        print(out / file, (out / file).stat().st_size)


if __name__ == "__main__":
    main()
