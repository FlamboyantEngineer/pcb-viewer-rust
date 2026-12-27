#!/usr/bin/env python3
"""Checks that every crate a program can depend on carries its license texts and the notices of what others made.

    python3 scripts/check-packages.py

Lists the files that `cargo package` would pack and compiles nothing. The license texts in the crates are copies of
those at the root, since Cargo packs only what is in the folder of a crate."""
from pathlib import Path
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parent.parent
LICENSES = ("LICENSE-MIT", "LICENSE-APACHE")
# What else a crate has to pass on, see THIRD-PARTY.md.
NOTICES = {
    "ecad-draw": ("fonts/OFL.txt", "src/font/NOTICE.md", "third-party-licenses/ttf-parser-LICENSE-MIT"),
}
FIELDS = ("description", "license", "repository", "documentation", "readme", "keywords", "categories", "rust-version")


def problems(folder):
    package = tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8"))["package"]
    if package.get("publish") is False:
        return
    name = package["name"]
    yield from (f"{name} has no {field}" for field in FIELDS if field not in package)
    listed = subprocess.run(
        ["cargo", "package", "--list", "--locked", "--allow-dirty", "-p", name],
        cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8",
    )
    packed = {line.replace("\\", "/") for line in listed.stdout.splitlines()}
    for file in (*LICENSES, "README.md", *NOTICES.get(name, ())):
        if file not in packed:
            yield f"{name} is packed without {file}"
    for file in LICENSES:
        copy = folder / file
        if copy.is_file() and copy.read_bytes() != (ROOT / file).read_bytes():
            yield f"{copy.relative_to(ROOT).as_posix()} is not the text at the root"


def main():
    members = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["members"]
    found = [text for member in members for text in problems(ROOT / member)]
    print("\n".join(found) or "Every package has its license texts and notices.")
    return bool(found)


if __name__ == "__main__":
    sys.exit(main())
