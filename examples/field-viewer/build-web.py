#!/usr/bin/env python3
"""Builds an example for the web: index.html, field_viewer.js and field_viewer_bg.wasm.

    python3 examples/field-viewer/build-web.py OUT            with scripts/clean-build.py
    python3 examples/field-viewer/build-web.py OUT --cargo    with plain Cargo and its target directory

With --example assembly-viewer, contact-viewer, material-viewer or measure-viewer it builds that one, with files named after
it. OUT has to lie outside the repository. Needs the wasm32-unknown-unknown target and wasm-bindgen-cli at the version
Cargo.lock has."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
TRIPLE = "wasm32-unknown-unknown"
# The title of the page and the id of the canvas, which the example looks for as it starts.
PAGES = {
    "field-viewer": ("Board fields: analytic test data", "board"),
    "assembly-viewer": ("Assembly of boards and parts", "board"),
    "contact-viewer": ("Contacts, gaps and overlaps of an assembly", "assembly"),
    "material-viewer": ("Materials of an assembly", "board"),
    "measure-viewer": ("Measuring bodies of known dimensions", "bench"),
}


def page(example):
    """The page of an example, made from the one template."""
    title, canvas = PAGES[example]
    text = (ROOT / "examples" / "shell" / "web" / "index.html").read_text(encoding="utf-8")
    words = {"title": title, "canvas": canvas, "script": example.replace("-", "_") + ".js"}
    for word, value in words.items():
        text = text.replace("{" + word + "}", value)
    return text


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("out", type=Path)
    parser.add_argument("--cargo", action="store_true")
    parser.add_argument("--example", choices=PAGES, default="field-viewer")
    options = parser.parse_args()
    example, stem = options.example, options.example.replace("-", "_")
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
                    "--remove-name-section", "--out-dir", out, "--out-name", stem], check=True)
    (out / "index.html").write_text(page(example), encoding="utf-8", newline="\n")
    for name in ("index.html", f"{stem}.js", f"{stem}_bg.wasm"):
        print(out / name, (out / name).stat().st_size)


if __name__ == "__main__":
    main()
