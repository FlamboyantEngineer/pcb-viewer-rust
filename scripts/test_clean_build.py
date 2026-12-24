#!/usr/bin/env python3
"""Exercise real Cargo using disposable repositories. No project outputs are touched."""

import contextlib
import hashlib
import os
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPT = Path(__file__).with_name("clean-build.py").resolve()
api = runpy.run_path(str(SCRIPT))

# scripts/clean-build.py of the file readers, byte for byte.
LAUNCHER = '''\
#!/usr/bin/env python3
"""Run the clean build of the pcb-viewer-rust checkout beside this one, for this checkout."""

import runpy
import stat
import sys
from pathlib import Path

HERE = Path(__file__).absolute()
# Windows short names expand on resolution. Check for actual redirects first.
for part in reversed((HERE, *HERE.parents)):
    entry = part.lstat()
    if stat.S_ISLNK(entry.st_mode) or getattr(entry, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        sys.exit(f"Build stopped: redirected workspace or viewer runner at {part}.")
ROOT = HERE.resolve(strict=True).parents[1]
SCRIPT = ROOT.parent / "pcb-viewer-rust" / "scripts" / "clean-build.py"
if not SCRIPT.is_file():
    sys.exit(f"Build stopped: {SCRIPT} is missing. Clone pcb-viewer-rust next to {ROOT.name}.")
if SCRIPT.resolve(strict=True) != SCRIPT:
    sys.exit(f"Build stopped: redirected workspace or viewer runner at {HERE} or {SCRIPT}.")
# In this process, so that arguments, signals and the exit code need no forwarding.
runpy.run_path(str(SCRIPT), init_globals={"WORKSPACE": ROOT}, run_name="__main__")
'''


def put(path, data="old"):
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(data, encoding="utf8")
    return path


def project(parent, name, dependencies=()):
    root = parent / name
    put(
        root / "Cargo.toml",
        f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n[dependencies]\n'
        + "".join(f'{d}={{path="../{d}"}}\n' for d in dependencies),
    )
    put(root / "src/lib.rs", "pub fn value() -> u8 { 42 }\n")
    put(
        root / "build.rs",
        r"""
use std::{env,fs,path::Path};
fn main() {
    if let Ok(path) = env::var("TEST_STALE_LIST") {
        for line in fs::read_to_string(path).unwrap().lines() {
            assert!(!Path::new(line).exists(),"stale at compile time: {}",line);
        }
    }
    fs::write("compiler-entered", "yes").unwrap();
}
""",
    )
    shutil.copyfile(SCRIPT, put(root / "scripts/clean-build.py"))
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    subprocess.run(
        ["cargo", "generate-lockfile", "--offline"], cwd=root, check=True, timeout=45
    )
    return root


class Cold(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="clean builds ")
        self.addCleanup(temp.cleanup)
        self.parent = Path(temp.name).resolve()
        self.root = project(self.parent, "demo-app")
        self.target = self.root / "target"

    def invoke(self, *args, ok=True, env=None):
        result = subprocess.run(
            [sys.executable, "scripts/clean-build.py", *args],
            cwd=self.root,
            text=True,
            encoding="utf8",
            errors="replace",
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
            timeout=180,
            env={**os.environ, **(env or {})},
        )
        self.assertEqual(result.returncode == 0, ok, result.stdout)
        return result.stdout

    def test_preview_consecutive_nested_shared_config_and_protected_outputs(self):
        shared = put(self.parent / "shared dir/debug/never.o")
        put(
            self.root / ".cargo/config.toml",
            f'[build]\ntarget-dir="{shared.parents[1].as_posix()}"\nbuild-dir="{shared.parents[1].as_posix()}"\n',
        )
        originals = [
            shared,
            put(self.root / "dist/Demo Setup.exe"),
            put(self.target / "release/old.zip"),
            put(self.target / "reference/.git/config"),
            put(self.target / "port-suites/source.ts"),
            put(self.root / "tests/samples/demo.PcbDoc"),
        ]
        stale = [
            put(self.target / d / "stale.o")
            for d in [
                "debug/deps",
                "debug/incremental",
                "debug/.fingerprint",
                "debug/examples",
                "debug/build",
                "release",
                "doc",
                "tmp",
                "wasm32-unknown-unknown/release",
                "wasm32-wasip2/debug",
                "thumbv8m.main-none-eabi/debug",
                "x86_64-pc-windows-msvc/debug",
                ".pcb-clean/debug",
                "inspector-test/debug",
                "isolated",
                "cleanup-check-ff",
                "release-smoke-ff",
                "opacity-perf-aa/target/debug",
                "viewer-altium-profile-7",
                "viewer-step-profile-8",
                "verify-merge-77",
                "sample-readonly-77",
                "verify-devmerge-diff-ffff",
                "probe-stack-hash-718",
            ]
        ]
        put(self.target / "viewer-step-profile-8/profile-01.log", "evidence")
        put(self.target / "check_palette.rs", "probe")
        stale.append(put(self.target / "check_palette.exe"))
        stale.append(put(self.target / "tmp/roundtrip-123.tmp"))
        marker = put(self.root / "paths", "\n".join(map(str, stale)))
        env = {
            "TEST_STALE_LIST": str(marker),
            "CARGO_TARGET_DIR": str(shared.parents[1]),
            "CARGO_BUILD_BUILD_DIR": str(self.parent / "separate"),
        }
        self.invoke("--preview", "build", "--offline", env=env)
        self.assertTrue(all(p.is_file() for p in stale))
        self.assertFalse((self.root / ".pcb-build.lock").exists())
        for turn in range(2):
            put(stale[0])
            self.invoke(
                "build", "--offline", ":::", "build", "--release", "--offline", env=env
            )
            self.assertFalse(any(p.exists() for p in stale))
            for profile in ["debug", "release"]:
                self.assertTrue(
                    (self.target / profile / "libdemo_app.rlib").exists()
                )
            self.assertTrue(all(p.read_text() == "old" for p in originals))
            self.assertFalse((self.parent / "separate").exists())
        self.assertEqual(
            next((self.target / "evidence").rglob("check_palette.rs")).read_text(),
            "probe",
        )
        self.assertEqual(
            next((self.target / "evidence").rglob("profile-01.log")).read_text(),
            "evidence",
        )

    def test_locked_failure_and_redirect_keep_original_bytes(self):
        outside = put(self.parent / "unrelated/stale.o")
        link = self.target / "debug"
        self.target.mkdir()
        if os.name == "nt":
            # Directory junctions require no symlink privilege.
            import _winapi

            _winapi.CreateJunction(str(outside.parent), str(link))
        else:
            link.symlink_to(outside.parent, target_is_directory=True)
        self.invoke("build", "--offline", ok=False)
        self.assertEqual(outside.read_text(), "old")
        self.assertFalse((self.root / "compiler-entered").exists())

    @unittest.skipUnless(os.name == "nt", "Windows file sharing")
    def test_open_artifact_prevents_compilation(self):
        stale = put(self.target / "debug/deps/locked.o")
        with stale.open("rb") as stream:
            self.invoke("check", "--offline", ok=False)
            self.assertEqual(stream.read(), b"old")
            self.assertFalse((self.root / "compiler-entered").exists())
        self.invoke("check", "--offline")
        self.assertTrue((self.root / "compiler-entered").exists())

    def test_unmanaged_cargo_and_managed_locks(self):
        stale = put(self.target / "debug/deps/stale.o")
        for lock in [self.root / ".pcb-build.lock", self.target / "debug/.cargo-lock"]:
            with api["exclusive"](lock, create=True):
                self.invoke("check", "--offline", ok=False)
            self.assertTrue(stale.exists())
        self.assertFalse((self.root / "compiler-entered").exists())

    def test_foreign_host_is_excluded_and_local_stale_marker_recovers(self):
        stale = put(self.target / "debug/stale.o")
        marker = self.root / ".pcb-build.active"
        marker.write_bytes(b"pcb-build-v1 foreign\n")
        self.assertIn("busy", self.invoke("check", "--offline", ok=False))
        self.assertTrue(stale.is_file())
        self.assertFalse((self.root / "compiler-entered").exists())
        marker.write_bytes(f"pcb-build-v1 {sys.platform}\n".encode())
        self.invoke("check", "--offline")
        self.assertFalse(stale.exists() or marker.exists())

    def test_actual_cargo_writer_is_detected(self):
        # This is intentionally unmanaged, simulating an IDE invoking Cargo.
        put(
            self.root / "build.rs",
            """
fn main() {
    std::fs::write("ready", "yes").unwrap();
    for _ in 0..1200 {
        if std::path::Path::new("release-job").exists() {return;}
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("fixture timed out");
}
""",
        )
        env = api["environment"](self.target)
        with subprocess.Popen(
            ["cargo", "build", "--offline"], cwd=self.root, env=env
        ) as child:
            try:
                deadline = time.monotonic() + 120
                while not (self.root / "ready").exists():
                    self.assertTrue(
                        child.poll() is None and time.monotonic() < deadline
                    )
                    time.sleep(0.1)
                stale = put(self.target / "debug/stale.o")
                self.assertIn("busy", self.invoke("check", "--offline", ok=False))
                self.assertTrue(stale.is_file())
            finally:
                put(self.root / "release-job")
                child.wait(timeout=90)
        self.assertEqual(child.returncode, 0)

    def test_docs_examples_and_dependency_builds(self):
        dep = project(self.parent, "library")
        sibling = put(dep / "target/release/sibling.o")
        with (self.root / "Cargo.toml").open("a") as f:
            f.write('library={path="../library"}\n')
        subprocess.run(
            ["cargo", "generate-lockfile", "--offline"], cwd=self.root, check=True
        )
        put(
            self.root / "examples/verify.rs",
            "fn main(){assert_eq!(library::value(),42);}",
        )
        self.invoke(
            "doc",
            "--no-deps",
            "--offline",
            ":::",
            "run",
            "--example",
            "verify",
            "--offline",
        )
        self.assertTrue((self.target / "doc/demo_app/index.html").exists())
        self.invoke("check", "--offline")
        self.assertFalse((self.target / "doc").exists())
        self.assertEqual(sibling.read_text(), "old")

    def test_unknown_input_tracked_artifact_and_overrides(self):
        src = put(self.target / "debug/deps/user.kicad_pcb")
        digest = hashlib.sha256(src.read_bytes()).digest()
        self.invoke("test", ok=False)
        self.assertEqual(hashlib.sha256(src.read_bytes()).digest(), digest)
        tracked = put(self.target / "debug/owned.o")
        subprocess.run(["git", "add", "-f", str(tracked)], cwd=self.root, check=True)
        self.assertIn("tracked", self.invoke("check", ok=False))
        for opt in (
            "--target-dir=../other",
            "--config",
            "--manifest-path",
            "--build-dir",
        ):
            self.assertIn("override", self.invoke("build", opt, ok=False))
        self.assertFalse((self.root / "compiler-entered").exists())

    def test_failed_clean_and_interrupted_resume(self):
        stale = put(self.target / "debug/stale.o")
        original = subprocess.run

        def fault(args, *a, **kw):
            if args[:2] == ["cargo", "clean"]:
                raise subprocess.CalledProcessError(68, args)
            return original(args, *a, **kw)

        module = runpy.run_path(str(self.root / "scripts/clean-build.py"))
        with (
            contextlib.chdir(self.root),
            patch.object(sys, "argv", ["script", "check", "--offline"]),
            patch.object(subprocess, "run", fault),
            self.assertRaises(subprocess.CalledProcessError),
        ):
            module["main"]()
        self.assertFalse(stale.exists())
        self.assertFalse((self.root / "compiler-entered").exists())
        self.assertTrue((self.target / ".pcb-clean/debug/stale.o").exists())
        self.invoke("check", "--offline")
        self.assertFalse((self.target / ".pcb-clean").exists())

    def test_compiler_incremental_redirects_are_rejected_before_cleanup(self):
        for command in ("rustc", "rustdoc"):
            for flags in (["-C", "incremental=../outside"],
                          ["--codegen", "incremental=../outside"],
                          ["--codegen=incremental=../outside"],
                          ["-Cincremental=../outside"],
                          ["-C=incremental=../outside"]):
                with self.subTest(command=command, flags=flags):
                    with self.assertRaisesRegex(api["Unsafe"], "compiler output override"):
                        api["parse"]([command, "--", *flags])
        args = ["run", "--", "-C", "incremental=./input"]
        self.assertEqual(api["parse"](args), (False, [args]))

    def test_profile_data_and_captures_survive_cold_cleanup(self):
        saved = [
            put(self.target / rel, "measurement")
            for rel in (
                "opacity-perf-ff/frames.csv",
                "viewer-altium-profile-ff/bounds.json",
                "viewer-step-profile-ff/model.png",
                "verify-merge-ff/compare.svg",
                "debug/coverage.profraw",
            )
        ]
        top = put(self.target / "results.profraw", "top")
        binary = put(self.target / "viewer-step-profile-ff/target/debug/probe.exe")
        self.invoke("--preview", "check", "--offline")
        self.assertTrue(all(p.exists() for p in [*saved, top, binary]))
        self.invoke("check", "--offline")
        self.assertFalse(binary.exists())
        self.assertEqual(top.read_text(), "top")
        for path in saved:
            result, = (self.target / "evidence").glob("*/" + path.relative_to(self.target).as_posix())
            self.assertEqual(result.read_text(), "measurement")

    def test_cargo_1_97_build_script_output(self):
        path = "debug/build/demo-0123456789abcdef/output"
        printed = put(self.target / path)
        nested = put(self.target / "wasm32-unknown-unknown" / path)
        self.invoke("check", "--offline")
        self.assertFalse(printed.parent.exists() or nested.parent.exists())
        # The name alone proves nothing.
        for unknown in ("debug/output", "debug/build/demo/output", "debug/deps/output"):
            stray = put(self.target / unknown)
            self.assertIn("unrecognized", self.invoke("check", "--offline", ok=False))
            self.assertEqual(stray.read_text(), "old")
            stray.unlink()

    def reader_beside_library(self):
        library = project(self.parent, "pcb-viewer-rust")
        reader = project(self.parent, "reader", ["pcb-viewer-rust"])
        put(reader / "scripts/clean-build.py", LAUNCHER)
        return reader, library

    def launch(self, *args, **options):
        return subprocess.Popen(
            [sys.executable, "scripts/clean-build.py", *args],
            cwd=self.parent / "reader",
            text=True,
            encoding="utf8",
            errors="replace",
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            **options,
        )

    def launched(self, *args):
        with self.launch(*args) as child:
            return child.communicate(timeout=180)[0], child.returncode

    def test_launcher_builds_its_own_workspace_only(self):
        reader, library = self.reader_beside_library()
        kept = [
            put(library / "target/debug/deps/library.o"),
            put(library / "target/debug/unknown.input"),
            put(library / ".pcb-build.active", "held elsewhere"),
        ]

        def state():
            return {
                p.relative_to(library): (p.stat().st_mtime_ns, p.read_bytes())
                for top in ("target", ".pcb-build.active", ".pcb-build.lock")
                for p in [library / top, *(library / top).rglob("*")]
                if p.is_file()
            }

        stale = put(reader / "target/debug/deps/stale.o")
        before = state()
        # The library's own lease is held throughout, and is not asked for.
        with api["exclusive"](library / ".pcb-build.lock", create=True):
            out, code = self.launched("--preview", "check", "--offline")
            self.assertEqual(code, 0, out)
            self.assertTrue(stale.exists())
            self.assertFalse((reader / ".pcb-build.lock").exists())
            out, code = self.launched("build", "--offline")
            self.assertEqual(code, 0, out)
        self.assertFalse(stale.exists())
        self.assertTrue((reader / ".pcb-build.lock").exists())
        self.assertFalse((reader / ".pcb-build.active").exists())
        self.assertTrue((reader / "target/debug/libreader.rlib").exists())
        after = state()
        after.pop(Path(".pcb-build.lock"))  # made by this test
        self.assertEqual(after, before)
        self.assertTrue(all(p.exists() for p in kept))

        with api["exclusive"](reader / ".pcb-build.lock", create=True):
            out, code = self.launched("check", "--offline")
        self.assertEqual(code, 1)
        self.assertIn("busy", out)
        out, code = self.launched("check", "--offline", "--bin", "missing")
        self.assertEqual(code, 101, out)

    def test_launcher_names_a_missing_library(self):
        reader, library = self.reader_beside_library()
        library.rename(self.parent / "elsewhere")
        stale = put(reader / "target/debug/stale.o")
        out, code = self.launched("check", "--offline")
        self.assertEqual(code, 1)
        self.assertIn("Clone pcb-viewer-rust next to reader", out)
        self.assertNotIn("Traceback", out)
        self.assertTrue(stale.exists())

    def test_launcher_refuses_redirected_library(self):
        reader, library = self.reader_beside_library()
        elsewhere = self.parent / "other-viewer"
        library.rename(elsewhere)
        if os.name == "nt":
            import _winapi

            _winapi.CreateJunction(str(elsewhere), str(library))
        else:
            library.symlink_to(elsewhere, target_is_directory=True)
        stale = put(reader / "target/debug/stale.o")
        out, code = self.launched("check", "--offline")
        self.assertEqual(code, 1, out)
        self.assertIn("redirected workspace or viewer runner", out)
        self.assertTrue(stale.exists())
        # A direct invocation through the same link must also stop before cleanup.
        other = put(elsewhere / "target/debug/stale.o")
        direct = subprocess.run(
            [sys.executable, library / "scripts/clean-build.py", "check", "--offline"],
            cwd=elsewhere, capture_output=True, text=True, timeout=20,
        )
        self.assertNotEqual(direct.returncode, 0)
        self.assertIn("redirect or special file", direct.stderr)
        self.assertTrue(other.exists())

    @unittest.skipIf(os.name == "nt", "POSIX signals")
    def test_launcher_interrupt_releases_the_workspace(self):
        reader, _ = self.reader_beside_library()
        put(
            reader / "examples/wait.rs",
            """
fn main() {
    std::fs::write("ready", "yes").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(60));
}
""",
        )
        with self.launch(
            "run", "--offline", "--example", "wait", start_new_session=True
        ) as child:
            deadline = time.monotonic() + 120
            while not (reader / "ready").exists():
                self.assertTrue(child.poll() is None and time.monotonic() < deadline)
                time.sleep(0.1)
            self.assertTrue((reader / ".pcb-build.active").exists())
            # Ctrl+C in a terminal reaches every process of the command.
            os.killpg(child.pid, signal.SIGINT)
            child.communicate(timeout=30)
        self.assertEqual(child.returncode, -signal.SIGINT)
        self.assertFalse((reader / ".pcb-build.active").exists())
        out, code = self.launched("check", "--offline")
        self.assertEqual(code, 0, out)


if __name__ == "__main__":
    unittest.main(verbosity=2)
