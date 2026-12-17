"""Check the viewer build lease with a small offline Cargo program."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest


SCRIPT = Path(__file__).resolve().with_name("clean-build.py")

# A running profiler is a consumer of the compiled outputs. Cargo has already
# finished linking by the time this signal appears.
PROFILER = """
use std::{fs, path::Path, thread, time::{Duration, Instant}};

fn main() {
    fs::write("profile.log", "keep this measurement").unwrap();
    fs::write("READY", "profiling").unwrap();
    let started = Instant::now();
    while !Path::new("RELEASE").exists() {
        assert!(started.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(50));
    }
    assert!(std::env::current_exe().unwrap().exists());
}
"""


class ProfilingLease(unittest.TestCase):
    def test_active_viewer_run_blocks_another_clean(self):
        with tempfile.TemporaryDirectory(prefix="viewer lease ") as temp:
            root = Path(temp) / "pcb-viewer-rust"
            (root / "src").mkdir(parents=True)
            (root / "scripts").mkdir()
            shutil.copyfile(SCRIPT, root / "scripts" / SCRIPT.name)
            (root / "Cargo.toml").write_text(
                '[package]\nname = "viewer-profile"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding="utf-8",
            )
            (root / "src" / "main.rs").write_text(PROFILER, encoding="utf-8")
            (root / "Cargo.lock").write_text(
                'version = 4\n\n[[package]]\nname = "viewer-profile"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            subprocess.run(["git", "init", "-q"], cwd=root, check=True, timeout=20)
            target = root / "target"
            records = [
                "opacity-perf-abcdef/src/main.rs",
                "verify-merge-abcdef/canvas/selection.rs",
                "viewer-altium-profile-09/profile-abcdef.log",
                "viewer-step-profile-718/src/step.rs",
            ]
            for rel in records:
                evidence = target / rel
                evidence.parent.mkdir(parents=True)
                evidence.write_text("keep", encoding="utf-8")
                stale = target / Path(rel).parts[0] / "target" / "debug" / "stale.exe"
                stale.parent.mkdir(parents=True)
                stale.write_bytes(b"disposed")
            command = [sys.executable, "-B", "scripts/clean-build.py"]
            exe = "viewer-profile.exe" if os.name == "nt" else "viewer-profile"
            binary = root / "target" / "debug" / exe
            log = Path(temp) / "run.log"
            with log.open("wb") as output:
                child = subprocess.Popen(
                    [*command, "run", "--offline"],
                    cwd=root,
                    stdout=output,
                    stderr=subprocess.STDOUT,
                )
                try:
                    deadline = time.monotonic() + 120
                    while not (root / "READY").exists():
                        if child.poll() is not None or time.monotonic() >= deadline:
                            self.fail(f"Profiling fixture did not start\n{log.read_text(errors='replace')}")
                        time.sleep(0.1)
                    self.assertTrue(binary.is_file())
                    for rel in records:
                        self.assertFalse((target / Path(rel).parts[0]).exists())
                        saved = list((target / "evidence").glob(f"*/{rel}"))
                        self.assertEqual(len(saved), 1, rel)
                        self.assertEqual(saved[0].read_text(), "keep")
                    self.assertTrue((root / ".pcb-build.lock").exists())
                    other = subprocess.run(
                        [*command, "check", "--offline"],
                        cwd=root,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.STDOUT,
                        text=True,
                        timeout=25,
                    )
                    self.assertNotEqual(other.returncode, 0, other.stdout)
                    self.assertRegex(other.stdout.lower(), r"busy|active|lock|another")
                    self.assertTrue(binary.is_file(), other.stdout)
                    self.assertIsNone(child.poll())
                finally:
                    (root / "RELEASE").touch()
                    try:
                        child.wait(timeout=75)
                    except subprocess.TimeoutExpired:
                        child.kill()
                        child.wait(timeout=15)
                        raise

            self.assertEqual(child.returncode, 0, log.read_text(errors="replace"))
            self.assertTrue(binary.is_file())
            # A subsequent check removes the old binary and does not link it.
            subprocess.run(
                [*command, "check", "--offline"], cwd=root, check=True, timeout=120,
            )
            self.assertFalse(binary.exists())
            self.assertFalse(list(target.rglob("stale.exe")))
            self.assertEqual((root / "profile.log").read_text(), "keep this measurement")


if __name__ == "__main__":
    unittest.main()
