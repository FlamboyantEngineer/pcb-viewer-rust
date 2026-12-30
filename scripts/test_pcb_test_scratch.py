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

    def test_altium_project_with_mixed_case_paths(self):
        # Match a_folder_and_a_map_give_the_same_project in Altium's project_documents.rs.
        names = ("MAIN.pcbdoc", "p.PrjPcb", "sheets/Top.SchDoc")
        for keep in (False, True):
            with self.job() as (folder, output):
                project = folder / "job-2-0"
                (project / "sheets").mkdir(parents=True)
                for name in names:
                    (project / name).touch()
                if keep:
                    (project / "mine.PcbDoc").write_bytes(b"personal")
            self.assertEqual(folder.exists(), keep)
            if keep:
                self.assertEqual((project / "mine.PcbDoc").read_bytes(), b"personal")
                self.assertTrue(output.exists())
                for name in names:
                    self.assertTrue((project / name).is_file())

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
                for name in scratch.FILES[root.name].union(known):
                    item = job / name
                    item.parent.mkdir(parents=True, exist_ok=True)
                    item.touch()
                if keep:
                    (job / unknown).write_bytes(b"personal")
            self.assertEqual(folder.exists(), keep)
            if keep:
                self.assertEqual((job / unknown).read_bytes(), b"personal")
                for name in known:
                    self.assertTrue((job / name).is_file(), name)

    def test_kicad_board_and_sheet_edits(self):
        # Include the files removed midway through edit.rs and edit_fields.rs.
        names = (
            "sensor-module.kicad_pcb", "sensor-module.kicad_pcb.bak", "sensor-module.kicad_pro",
            "sensor-module.kicad_pcb.editing", "~sensor-module.kicad_pcb.lck",
            "items.kicad_pcb", "items.kicad_pcb.bak",
            "s.kicad_sch", "s.kicad_sch.bak", "~s.kicad_sch.lck", "main.kicad_pro",
            "~main.kicad_pcb.lck", "~main.kicad_sch.lck", "parts/power.kicad_pro",
            "parts/power/s.kicad_sch", "parts/power/s.kicad_pro",
        )
        self.check_fixture_scope("kicad-tools-rust", names, "parts/power/mine.kicad_sch")

    def test_kicad_interrupted_unreadable_board_or_sheet(self):
        root = self.base / "kicad-tools-rust"
        subprocess.run(["git", "init", "-q", str(root)], check=True, timeout=10)
        for name, other in (("p.kicad_pcb", "p.kicad_sch"), ("p.kicad_sch", "p.kicad_pcb")):
            for keep in (False, True):
                with self.subTest(name=name, keep=keep), contextlib.ExitStack() as locks:
                    with scratch.test_fixtures(root, {}, API) as env:
                        folder = Path(env[scratch.ENV])
                        locks.enter_context(API["exclusive"](folder / ".lease"))
                        job = folder / "job-12-0"
                        job.mkdir()
                        (job / other).touch()
                        (job / name).mkdir()
                        if keep:
                            personal = job / name / "notes.txt"
                            personal.write_bytes(b"personal")
                    self.assertTrue(folder.exists())
                scratch.recover(root, API)
                self.assertEqual(folder.exists(), keep)
                if keep:
                    self.assertEqual(personal.read_bytes(), b"personal")
                    self.assertTrue((job / other).is_file())

    def test_kicad_unreadable_files_must_be_empty_directories(self):
        root = self.base / "kicad-tools-rust"
        subprocess.run(["git", "init", "-q", str(root)], check=True, timeout=10)
        for case in ("empty", "nonempty", "file"):
            with self.subTest(case=case), scratch.test_fixtures(root, {}, API) as env:
                folder = Path(env[scratch.ENV])
                job = folder / "job-12-0"
                job.mkdir()
                (job / "p.kicad_pcb").touch()
                (job / "c1.kicad_sch").mkdir()
                (job / "p.kicad_dru").mkdir()
                project = job / "p.kicad_pro"
                if case != "file":
                    project.mkdir()
                if case != "empty":
                    personal = project if case == "file" else project / "p.kicad_pcb"
                    personal.write_bytes(b"personal")
            if case == "empty":
                self.assertFalse(folder.exists())
            else:
                self.assertEqual(personal.read_bytes(), b"personal")
                self.assertTrue((job / "p.kicad_pcb").is_file())
                self.assertTrue((job / "c1.kicad_sch").is_dir())

    def test_schematic_cli_keeps_unrecognized_libraries(self):
        names = (
            "locked.lib", "r.json", "sub/core.lib", "top.lib", "Pa.toml", "W.ckt",
            "good.lib", "bad.lib", "odd.lib", "part.ibs", "demo/demo.kicad_pro",
            "demo/lib/A.kicad_sym", "demo/lib/DX.mdl", "scripts/B.kicad_sym", "scripts/DX.mdl",
        )
        self.check_fixture_scope("schematic-tools-rust", names, "mine.lib")

    def test_scene_keeps_unrecognized_models(self):
        names = ("shared/item.step", "secret.stl", "project/part.stl", "project/models/inner.stl")
        self.check_fixture_scope("pcb-viewer-rust", names, "shared/mine.step")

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
