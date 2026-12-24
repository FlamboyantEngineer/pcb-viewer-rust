#!/usr/bin/env python3
"""Builds an example for the web: index.html, NAME.js and NAME_bg.wasm.

    python3 examples/field-viewer/build-web.py OUT            with scripts/clean-build.py
    python3 examples/field-viewer/build-web.py OUT --cargo    with plain Cargo and its target directory
    python3 examples/field-viewer/build-web.py OUT --example assembly-viewer

OUT has to lie outside the repository. Needs the wasm32-unknown-unknown target and wasm-bindgen-cli
at the version Cargo.lock has."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TRIPLE = "wasm32-unknown-unknown"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("out", type=Path)
    parser.add_argument("--cargo", action="store_true")
    parser.add_argument("--example", choices=("field-viewer", "assembly-viewer", "contact-viewer", "measure-viewer"), default="field-viewer")
    options = parser.parse_args()
    out = options.out.resolve()
    example, module = options.example, options.example.replace("-", "_")
    if out.is_relative_to(ROOT):
        parser.error("OUT has to lie outside the repository")
    lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    wanted = re.search(r'name = "wasm-bindgen"\nversion = "([^"]+)"', lock)[1]
    found = shutil.which("wasm-bindgen")
    version = subprocess.check_output([found, "--version"], text=True).split()[1] if found else "none"
    if version != wanted:
        sys.exit(f"wasm-bindgen {wanted} is needed, found {version}: "
                 f"cargo install wasm-bindgen-cli --locked --version {wanted}")
    build = ["build", "--locked", "-p", example, "--bin", example, "--profile", "web",
             "--target", TRIPLE]
    if options.cargo:
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        subprocess.run(["cargo", *build], cwd=ROOT, check=True)
    else:
        target = ROOT / "target"
        subprocess.run([sys.executable, ROOT / "scripts" / "clean-build.py", *build], cwd=ROOT, check=True)
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run([found, target / TRIPLE / "web" / f"{example}.wasm", "--target", "web", "--no-typescript",
                    "--remove-name-section", "--out-dir", out, "--out-name", module], check=True)
    shutil.copyfile(HERE.parent / example / "web" / "index.html", out / "index.html")
    for name in ("index.html", f"{module}.js", f"{module}_bg.wasm"):
        print(out / name, (out / name).stat().st_size)


if __name__ == "__main__":
    main()
