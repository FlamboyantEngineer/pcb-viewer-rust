"""Lease synthetic test files in participating PCB workspaces, never their inputs."""

import contextlib
import hashlib
import re
import socket
import stat
import sys
import uuid


# Only files written by the test fixtures. An unexpected item keeps the whole run.
FILES = {
    "pcb-viewer-rust": {
        "secret.stl", "project/part.stl", "project/models/inner.stl",
        "outside.step", "shared/item.step", "shared/notes.txt", "shared/any.step",
        "own/mine.step", "programs/not-a-version/readme.txt",
        "programs/8.0/share/kicad/3dmodels/old.step",
        "programs/9.0/share/kicad/3dmodels/new.step",
        *(f"programs/{v}/share/kicad/3dmodels/R.3dshapes/R.step"
          for v in ("8.0", "8.99", "9.0", "10.0")),
        *(f"parts/{v}/item.step" for v in ("8.0", "8.99", "10.0")),
        *(f"settings/{v}/kicad_common.json" for v in ("8.0", "8.99", "10.0", "11.0")),
    },
    "altium-tools-rust": {
        "board.PcbDoc", "board.PcbDoc.bak", "board.PcbDoc.2.bak", "board.PcbDoc.editing",
        "a.SchDoc", "a.SchDoc.bak", "Case.PrjPcb", "Frame.SchDot", "Sub/power.SchDoc",
        "MAIN.pcbdoc", "p.PrjPcb", "sheets/Top.SchDoc",
        "shared/Top.SchDoc", "proj/p.PrjPcb", "sheets/a.SCHDOC", "É.SchDoc",
        "Sheets/a.SCHDOC", "SHEETS/a.SCHDOC",
        "real/board.PcbDoc", "real/board.PcbDoc.bak", "real/board.PcbDoc.new",
    },
    "kicad-tools-rust": {
        "sensor-module.kicad_pcb", "sensor-module.kicad_pro", "~sensor-module.kicad_pcb.lck",
        "sensor-module.kicad_pcb.bak", "sensor-module.kicad_pcb.editing",
        "items.kicad_pcb", "items.kicad_pcb.bak",
        "s.kicad_sch", "s.kicad_sch.bak", "~s.kicad_sch.lck",
        "main.kicad_pro", "~main.kicad_sch.lck", "~main.kicad_pcb.lck",
        "parts/power.kicad_pro", "parts/power/s.kicad_pro", "parts/power/s.kicad_sch",
        "p.kicad_pcb", "p.kicad_sch",
        "c.kicad_sch", "r.kicad_sch", "sub/x.kicad_sch", "sub/deep/y.kicad_sch",
        "kicad-cli", "roundtrip.tmp",
    },
    "pcb-autorouter-rust": {"request.json", "result.json", "result.json.part"},
    "schematic-tools-rust": {
        "r.json", "sub/core.lib", "top.lib", "Pa.toml", "W.ckt",
        "good.lib", "bad.lib", "odd.lib", "part.ibs", "demo/demo.kicad_pro",
        "demo/lib/A.kicad_sym", "demo/lib/DX.mdl", "scripts/B.kicad_sym", "scripts/DX.mdl",
        "locked.lib", "DX.mdl", "Pa.DX.mdl", "a.toml", "b.toml", "P.kicad_sym",
        "P.SchLib", "Q.kicad_sym", "DZ.mdl", "bad.SchLib", "m.lib", "M.ckt",
        "u.lib", "a.lib", "enc.lib", "up.JSON", "B.kicad_sym", "big.lib",
    },
}
# round8_kicad_core_project.rs simulates unreadable files with empty directories.
EMPTY_DIRS = {
    "kicad-tools-rust": {
        "p.kicad_pcb", "p.kicad_sch", "c1.kicad_sch", "p.kicad_pro", "p.kicad_dru",
    },
}
RUN = re.compile(r"\.pcb-test-[0-9a-f]{32}")
JOB = re.compile(r"job-[0-9]+-[0-9]+")
ENV = "PCB_TEST_TMPDIR"


def stamp(folder):
    return f"pcb-test-v1\n{sys.platform}\n{socket.gethostname()}\n{folder}\n".encode()


def sample_hashes(api, root):
    """Hash original Altium samples in memory, including failed verification runs."""
    if root.name != "altium-tools-rust" or not api["directory"](root / "tests"):
        return {}
    folder = root / "tests/samples"
    if not api["directory"](folder):
        return {}
    api["check_mounts"](folder)
    hashes = {}
    for path, _ in api["scan"](folder):
        with path.open("rb") as stream:
            hashes[path.relative_to(folder)] = hashlib.file_digest(stream, "sha256").hexdigest()
    return hashes


def inspect(api, job, allowed, folder, empty_dirs):
    api["check"](api["directory"](folder), f"missing directory {folder}")
    for path in folder.iterdir():
        name = path.relative_to(job).as_posix()
        info = api["info"](path)
        if name in empty_dirs and info and stat.S_ISDIR(info.st_mode):
            api["check"](api["directory"](path) and not any(path.iterdir()),
                         f"expected an empty directory {path}")
            yield path, None
        elif name in allowed:
            if not info or not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                raise ValueError(f"unsafe entry {path}")
            api["check_consumers"](path)
            with api["exclusive"](path):
                yield path, info
        elif any(item.startswith(name + "/") for item in allowed):
            yield from inspect(api, job, allowed, path, empty_dirs)
        else:
            raise ValueError(f"unknown file {path}")
    yield folder, None


def discard(api, folder):
    """Called under the workspace lease. Surviving Rust tests also hold a shared lock."""
    try:
        check = api["check"]
        check(api["directory"](folder), f"missing directory {folder}")
        api["check_mounts"](folder)
        marker, lease = folder / ".owner", folder / ".lease"
        expected = stamp(folder)
        for path in (marker, lease):
            info = api["info"](path)
            check(info and stat.S_ISREG(info.st_mode) and info.st_nlink == 1, f"invalid {path}")
        check(marker.stat().st_size == len(expected) and marker.read_bytes() == expected,
              "unverified owner")
        with api["exclusive"](lease):
            allowed = FILES[folder.parent.name]
            empty_dirs = EMPTY_DIRS.get(folder.parent.name, ())
            entries = []
            for job in folder.iterdir():
                if job in (marker, lease):
                    continue
                check(JOB.fullmatch(job.name), f"unexpected item {job}")
                entries.extend(inspect(api, job, allowed, job, empty_dirs))
            check(not api["git"](folder.parent, "ls-files", "--", folder.name),
                  f"tracked files in {folder}")
            # Never recursively remove new or unexpected content.
            for path, before in entries:
                check(api["directory"](path.parent), f"changed parent of {path}")
                if before is None:
                    check(api["directory"](path), f"changed directory {path}")
                    path.rmdir()
                else:
                    now = api["info"](path)
                    check(now and now.st_ino == before.st_ino and now.st_nlink == 1
                          and now.st_size == before.st_size and now.st_mtime_ns == before.st_mtime_ns,
                          f"changed file {path}")
                    path.unlink()
        lease.unlink()
        marker.unlink()
        folder.rmdir()
    except (OSError, RuntimeError, ValueError) as error:
        print(f"Keeping test scratch {folder}: {error}", file=sys.stderr)


def recover(root, api):
    """Recover abandoned jobs under the workspace lease, including before checks."""
    if root.name not in FILES:
        return
    api["check"](api["directory"](root), f"missing checkout {root}")
    for old in root.glob(".pcb-test-*"):
        if RUN.fullmatch(old.name):
            discard(api, old)


@contextlib.contextmanager
def test_fixtures(root, env, api):
    child = env.copy()
    child.pop(ENV, None)
    if root.name not in FILES:
        yield child
        return
    recover(root, api)
    before = sample_hashes(api, root)
    folder = root / (".pcb-test-" + uuid.uuid4().hex)
    folder.mkdir(mode=0o700)
    with (folder / ".owner").open("xb") as owner:
        owner.write(stamp(folder))
    (folder / ".lease").touch(exist_ok=False)
    child[ENV] = str(folder)
    try:
        yield child
    finally:
        discard(api, folder)
        api["check"](sample_hashes(api, root) == before, "Altium sample hashes changed during verification")
        if before:
            print(f"Verified {len(before)} unchanged Altium sample hashes (SHA-256)", flush=True)
