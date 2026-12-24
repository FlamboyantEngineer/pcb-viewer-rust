"""Isolated tests for the PCB workspace fixture manager."""

import contextlib
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import pcb_test_scratch as scratch


API = runpy.run_path(str(Path(__file__).with_name("clean-build.py")))


class Fixtures(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.root = self.base / "altium-tools-rust"
        self.sample = self.root / "tests/samples/source.PcbDoc"
        self.sample.parent.mkdir(parents=True)
        self.sample.write_bytes(b"original")
        subprocess.run(["git", "init", "-q"], check=True, cwd=self.root, timeout=10)

    @contextlib.contextmanager
    def job(self):
        env = {scratch.ENV: str(self.base)}
        with scratch.test_fixtures(self.root, env, API) as child:
            folder = Path(child[scratch.ENV])
            self.assertEqual(folder.parent, self.root)
            job = folder / "job-1-0"
            job.mkdir()
            output = job / "board.PcbDoc"
            output.write_bytes(b"generated")
            yield folder, output

    def test_success_failure_and_cancel(self):
        with self.job() as (folder, output):
            (output.parent / "Sheets").mkdir()
            (output.parent / "Sheets/a.SCHDOC").touch()
            (output.parent / "board.PcbDoc.2.bak").touch()
            (output.parent / "É.SchDoc").write_bytes(b"x")
        self.assertFalse(folder.exists())
        for failure in (KeyboardInterrupt, AssertionError):
            with self.assertRaises(failure), self.job() as (folder, _):
                raise failure()
            self.assertFalse(folder.exists())
        self.assertEqual(self.sample.read_bytes(), b"original")

    def test_surviving_child_and_locked_output(self):
        for lock_output in (False, True):
            with contextlib.ExitStack() as locks:
                with self.job() as (folder, output):
                    locks.enter_context(API["exclusive"](output if lock_output else folder / ".lease"))
                self.assertTrue(output.is_file())
            with self.job():
                self.assertFalse(folder.exists())

    def test_unknown_and_unmarked_content_survive(self):
        with self.job() as (folder, output):
            (output.parent / "notes.patch").touch()
        with self.job() as (other, second):
            (other / ".owner").write_text("unverified")
        with self.job():
            self.assertTrue(output.exists() and second.exists())
            self.assertTrue((folder / "job-1-0/notes.patch").exists())

    def test_redirected_job_and_hardlinked_input_survive(self):
        with self.job() as (_, output):
            (output.parent / "board.PcbDoc.bak").hardlink_to(self.sample)
        self.assertTrue(output.exists())
        with self.job() as (folder, _):
            link = folder / "job-2-0"
            if os.name == "nt":
                subprocess.run(
                    ["powershell", "-NoProfile", "-Command",
                     "New-Item -ItemType Junction -Path $env:LINK -Target $env:SOURCE | Out-Null"],
                    env={**os.environ, "LINK": str(link), "SOURCE": str(self.sample.parent)},
                    check=True, timeout=15,
                )
            else:
                link.symlink_to(self.sample.parent, target_is_directory=True)
        self.assertTrue(folder.exists())
        self.assertEqual(self.sample.read_bytes(), b"original")

    def test_hash_check_on_failure(self):
        with self.assertRaisesRegex(RuntimeError, "sample hashes changed"):
            with self.job():
                self.sample.write_bytes(b"new")
                raise AssertionError("simulated failure")

    def check_fixture_scope(self, repo, known, unknown):
        root = self.base / repo
        subprocess.run(["git", "init", "-q", str(root)], check=True, timeout=10)
        for keep in (False, True):
            with scratch.test_fixtures(root, {}, API) as env:
                folder = Path(env[scratch.ENV])
                job = folder / "job-27-1"
                job.mkdir()
                for name in scratch.FILES[root.name]:
                    item = job / name
                    item.parent.mkdir(parents=True, exist_ok=True)
                    item.touch()
                if keep:
                    (job / unknown).write_bytes(b"personal")
            self.assertEqual(folder.exists(), keep)
            if keep:
                self.assertEqual((job / unknown).read_bytes(), b"personal")
                self.assertTrue((job / known).exists())

    def test_schematic_cli_keeps_unrecognized_libraries(self):
        self.check_fixture_scope("schematic-tools-rust", "locked.lib", "mine.lib")

    def test_scene_keeps_unrecognized_models(self):
        self.check_fixture_scope("pcb-viewer-rust", "shared/item.step", "shared/mine.step")

    @unittest.skipUnless(os.name == "nt", "Windows file sharing")
    def test_open_backup_keeps_entire_job(self):
        with contextlib.ExitStack() as locks:
            with self.job() as (folder, output):
                backup = output.parent / "board.PcbDoc.bak"
                backup.touch()
                locks.enter_context(backup.open("rb"))
            self.assertTrue(output.exists() and backup.exists())
        scratch.recover(self.root, API)
        self.assertFalse(folder.exists())

    def test_runner_scopes_test_environment_only(self):
        with patch.dict(os.environ, PCB_TEST_TMPDIR="untrusted"), patch("subprocess.run") as run:
            API["command"](self.root, self.root / "target", ["check"])
            self.assertNotIn(scratch.ENV, run.call_args.kwargs["env"])
            with patch.dict(API["command"].__globals__, git=lambda *_: ""):
                API["command"](self.root, self.root / "target", ["test"])
            folder = Path(run.call_args.kwargs["env"][scratch.ENV])
            self.assertEqual(folder.parent, self.root)
            self.assertFalse(folder.exists())

    def test_abrupt_exit_and_recovery(self):
        # The subprocess owns only the temporary repository.
        script = Path(__file__).resolve().parent
        child = """
import os, runpy, sys
from pathlib import Path
import pcb_test_scratch as scratch
api = runpy.run_path("clean-build.py")
with scratch.test_fixtures(Path(sys.argv[1]), {}, api) as env:
    job = Path(env[scratch.ENV]) / "job-1-1"
    job.mkdir()
    (job / "board.PcbDoc").touch()
    os._exit(7)
"""
        result = subprocess.run(
            [sys.executable, "-B", "-c", child, self.root], cwd=script, timeout=20,
        )
        self.assertEqual(result.returncode, 7)
        old, = self.root.glob(".pcb-test-*")
        with patch.dict(API["command"].__globals__, git=lambda *_: ""), patch("subprocess.run"):
            API["command"](self.root, self.root / "target", ["metadata"])
            self.assertTrue(old.exists())
            API["command"](self.root, self.root / "target", ["check"])
        self.assertFalse(old.exists())


if __name__ == "__main__":
    unittest.main()
