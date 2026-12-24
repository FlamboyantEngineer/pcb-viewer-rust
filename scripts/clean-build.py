#!/usr/bin/env python3
"""Single cold build entry point. Python 3.11+, no third-party packages.

It builds the checkout it lives in. The file readers have a scripts/clean-build.py of a few
lines that runs this file with their own checkout as WORKSPACE.
"""

import contextlib
import json
import os
import re
import runpy
import shutil
import stat
import subprocess
import sys
import time
import tomllib
from pathlib import Path

HERE = Path(__file__).absolute()
ROOT = globals().get("WORKSPACE") or HERE.resolve().parents[1]
STAGE = ".pcb-clean"
LOCK = ".pcb-build.lock"
ACTIVE = ".pcb-build.active"
META = {
    ".rustc_info.json",
    ".rustdoc_fingerprint.json",
    ".future-incompat-report.json",
    "CACHEDIR.TAG",
}
PROFILES = {"debug", "release", "doc", "tmp", "nextest", "cargo-timings"}
SCRATCH = re.compile(
    r"inspector-test|isolated|(?:release-smoke|cleanup-check|opacity-perf|verify-merge|"
    r"viewer-(?:altium|step)-profile|sample-readonly|verify-devmerge-diff|probe-stack-hash)-[0-9a-f-]+"
)
# Non-Cargo sources from one-off comparison runs are evidence, not compiler output.
# Preserve these separately. Only recognized scratch layouts can use this rule.
PROBE_INPUT = re.compile(
    r"(?:src/|src/step/|canvas/)?(?:main|step|tessellation|binary|compound|lib|pcb|project|"
    r"props|sch|common|sexpr|camera|canvas|selection|capture|expected|fixture|fonts|compare)\.rs|"
    r"Cargo\.(?:toml|lock)|args|scripts/remove-old-release\.ps1|"
    r"(?:first|reopen)\.(?:err|json)|smoke-state\.ron|(?:build|compare|compact|check)(?:-[\w-]+)?\.log"
)
PROBE_FILES = re.compile(
    r"(?:check_palette|inspect_stack_reader|measure_board|measure_stack_view)\.(?:exe|pdb|rs|args)"
)
ARTIFACTS = {
    ".exe",
    ".dll",
    ".pdb",
    ".lib",
    ".exp",
    ".rlib",
    ".d",
    ".rmeta",
    ".o",
    ".obj",
    ".a",
    ".so",
    ".dylib",
    ".wasm",
    ".bc",
    ".bin",
    ".res",
    ".timestamp",
    ".lock",
    ".rlo",
    ".rgu",
    ".rcgu",
    ".gcda",
    ".gcno",
    ".def",
    ".dwo",
    ".o.tmp",
    ".dwp",
    ".debug",
    ".ll",
    ".s",
}
# Restrict triple detection to toolchain architecture families. A dashed
# investigation directory is not sufficient evidence of Cargo ownership.
TRIPLE = re.compile(
    r"(?:aarch64|arm(?:64ec|v[0-9][a-z]*)?|i[3-6]86|x86_64|loongarch(?:32|64)|"
    r"nvptx64|powerpc(?:64(?:le)?)?|riscv(?:32|64)[a-z0-9]*|s390x|sparc(?:64|v9)|"
    r"thumbv[0-9][a-z0-9.]+|wasm(?:32|64)(?:v1)?)(?:-[a-zA-Z0-9_.]+){2,}"
    r"|wasm(?:32|64)(?:v1)?-(?:wasi(?:p[0-9]+)?|none)"
)
COMMANDS = {
    "build",
    "check",
    "test",
    "clippy",
    "run",
    "bench",
    "doc",
    "rustdoc",
    "rustc",
    "fix",
    "package",
    "b",
    "c",
    "t",
    "r",
}


class Unsafe(RuntimeError):
    pass


def check(ok, message):
    if not ok:
        raise Unsafe(message)


def info(path):
    """Do not traverse junctions, symlinks or other reparse points."""
    try:
        s = path.lstat()
    except FileNotFoundError:
        return None
    safe_stat(path, s)
    return s


def safe_stat(path, s):
    check(
        not (getattr(s, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
        and (stat.S_ISREG(s.st_mode) or stat.S_ISDIR(s.st_mode)),
        f"redirect or special file: {path}",
    )


def directory(path):
    s = info(path)
    if s is None:
        return False
    check(
        stat.S_ISDIR(s.st_mode)
        and path.resolve(strict=True) == path
        and not path.is_mount(),
        f"not a private directory: {path}",
    )
    return True


def git(root, *args):
    return subprocess.check_output(
        ["git", "-C", root, *args], text=True, encoding="utf8"
    )


@contextlib.contextmanager
def exclusive(path, *, create=False):
    """Use a nonblocking OS lease, automatically released on exit or a crash."""
    if info(path) is None and not create:
        yield
        return
    try:
        f = path.open("a+b" if create else "r+b")
        try:
            check(os.fstat(f.fileno()).st_nlink == 1, f"shared lock file: {path}")
            f.seek(0)
            if os.name == "nt":
                import msvcrt

                msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl

                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BaseException:
            f.close()
            raise
    except OSError as exc:
        raise Unsafe(
            f"busy or inaccessible {path}. Finish the running build or close the owning tool."
        ) from exc
    with f:
        yield


@contextlib.contextmanager
def workspace_lease(root, preview):
    """Windows range locks and WSL flock can both succeed on a shared drive.
    Pair the OS lease with an atomic create visible to both hosts.
    """
    active = root / ACTIVE
    stamp = f"pcb-build-v1 {sys.platform}\n".encode("ascii")
    with exclusive(root / LOCK, create=not preview):
        if info(active) is not None:
            # A same-platform lease cannot still be active while we hold its
            # OS lock. A different host or incomplete marker is ambiguous.
            check(
                not preview
                and active.stat().st_size == len(stamp)
                and active.read_bytes() == stamp,
                f"busy or interrupted build at {active}. Check the owning host before retrying.",
            )
            active.unlink()
        if preview:
            yield
            return
        try:
            with active.open("xb") as f:
                f.write(stamp)
        except FileExistsError as exc:
            raise Unsafe(f"busy workspace: {root}") from exc
        try:
            yield
        finally:
            if info(active) is not None and active.read_bytes() == stamp:
                active.unlink()


def environment(output):
    env = os.environ.copy()
    # Override both user config and inherited shared caches for clean AND build.
    for key in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"):
        env[key] = str(output)
    return env


def require_space(path, stages, *, cold=True):
    free = shutil.disk_usage(path).free / 2**30
    if free < 20:
        print(f"Warning: only {free:.2f} GiB free on {path.anchor}", file=sys.stderr)
    heavy = any(s[0] not in ("check", "clippy", "c") for s in stages)
    estimate = (6 if heavy else 3) if cold else (2 if heavy else 1)
    reserve = float(os.environ.get("PCB_RESERVE_GIB", "1"))
    check(reserve >= 0 and free >= estimate + reserve,
          f"{free:.2f} GiB free, need {estimate} GiB estimated build space "
          f"plus {reserve:g} GiB reserve. Free disk space before compiling.")


def command(root, output, args, *, cwd=None, capture=False):
    cmd = ["cargo", *args]
    env = environment(output)
    env.pop("PCB_TEST_TMPDIR", None)
    if capture:
        return subprocess.check_output(
            cmd, cwd=cwd or root, env=env, text=True, encoding="utf8"
        )
    print(f"[{root.name}]", *cmd, flush=True)
    helper = Path(__file__).with_name("pcb_test_scratch.py")
    context = contextlib.nullcontext(env)
    if args[0] not in {"clean", "metadata"} and info(helper):
        scratch = runpy.run_path(str(helper))
        if args[0] in {"test", "t", "bench"}:
            context = scratch["test_fixtures"](root, env, globals())
        else:
            scratch["recover"](root, globals())
    with context as child_env:
        subprocess.run(cmd, cwd=cwd or root, env=child_env, check=True)


def metadata(root, output):
    data = json.loads(
        command(
            root,
            output,
            ["metadata", "--no-deps", "--format-version", "1", "--offline", "--locked"],
            capture=True,
        )
    )
    check(
        Path(data["workspace_root"]).resolve() == root,
        f"wrong workspace root for {root}",
    )
    for key in ("target_directory", "build_directory"):
        check(
            Path(data.get(key, output)).resolve() == output,
            f"unverified {key} for {root}",
        )
    return data


def generated(rel, path):
    name, suffix = rel.name, rel.suffix.lower()
    paths = rel.parts
    if name in META or name in {
        ".cargo-lock",
        ".cargo-artifact-lock",
        ".cargo-build-lock",
    }:
        return True
    if re.fullmatch(r"tmp/roundtrip-[0-9]+\.tmp", rel.as_posix()):
        return True
    if suffix == ".exe" and (
        re.search(r"(?:installer|setup|uninstall|portable)", name, re.IGNORECASE)
        or re.fullmatch(r"PCB Copilot V[0-9.]+\.exe", name)
    ):
        return False
    if suffix in ARTIFACTS or re.fullmatch(r"lib.*\.so(?:\.\d+)+", name):
        return True
    if "cargo-timings" in paths:
        return re.fullmatch(r"cargo-timing[\w.-]*\.html", name)
    if "doc" in paths:
        if "static.files" in paths and re.fullmatch(
            r"(?:[\w.-]*LICENSE[\w.-]*|COPYRIGHT)-[a-f0-9]{8}\.(?:txt|md)", name
        ):
            return True
        return suffix in {
            ".html",
            ".js",
            ".css",
            ".woff",
            ".woff2",
            ".svg",
            ".png",
            ".ico",
            ".ttf",
        } or name in {".lock", "COPYRIGHT.txt", "LICENSE-APACHE.txt", "LICENSE-MIT.txt"}
    # What a build script printed, up to Cargo 1.97: build/<package>-<hash>/output.
    if re.search(r"(?:^|/)build/[^/]+-[0-9a-f]{16}/output$", rel.as_posix()):
        return True
    if "build" in paths or ".fingerprint" in paths:
        if suffix in {".json", ".expr", ".rs", ".h"}:
            return (suffix == ".json" or "out" in paths) and any(
                re.search(r"(?:^|-)[a-f0-9]{16}$", part) for part in paths
            )
        if not suffix and re.fullmatch(
            r"(?:output-|dep-)?(?:test-|lib-|bin-|build-|run-|doc-|example-|bench-).*|"
            r"stderr|stdout|root-output|invoked|.*-[0-9a-f]{16}",
            name,
        ):
            return True
    if not suffix:
        # Native ELF/Mach-O executables have no extension.
        with path.open("rb") as f:
            return f.read(4) in (b"\x7fELF", b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe")
    return False


def check_mounts(target):
    # is_mount cannot detect a same-device bind mount on Linux. Reject all
    # nested mounts before a walk, including mounts on individual files.
    if sys.platform.startswith("linux"):
        with Path("/proc/self/mountinfo").open(
            encoding="utf8", errors="surrogateescape"
        ) as mounts:
            for entry in mounts:
                field = entry.split(" ")[4]
                mount = Path(
                    re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), field)
                )
                check(
                    not mount.is_relative_to(target),
                    f"mount under build outputs: {mount}",
                )


def scan(folder):
    """Walk only validated directory entries. scandir uses NTFS enumeration data."""
    with os.scandir(folder) as entries:
        for e in entries:
            path = Path(e.path)
            s = e.stat(follow_symlinks=False)
            safe_stat(path, s)
            if stat.S_ISDIR(s.st_mode):
                check(
                    e.name.lower()
                    not in {
                        ".git",
                        ".cargo",
                        "node_modules",
                        "fixtures",
                        "goldens",
                        "baselines",
                        "samples",
                        "reference",
                        "vendor",
                        "registry",
                    },
                    f"protected directory {path}",
                )
                if os.name != "nt":
                    check(not path.is_mount(), f"mounted directory {path}")
                yield from scan(path)
            else:
                yield path, s.st_size


def managed_names(root):
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf8"))
    names = PROFILES | (set(manifest.get("profile", {})) - {"dev", "bench", "test"})
    return names | META


def probe_lock(path):
    if path.name in {".cargo-lock", ".cargo-artifact-lock", ".cargo-build-lock"}:
        with exclusive(path):
            pass


def check_consumers(path):
    """Detect open files before moving any candidate into cleanup staging."""
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes

        # Use the wide API for non-ASCII sample names and checkout paths.
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        open_file = kernel.CreateFileW
        open_file.restype = wintypes.HANDLE
        open_file.argtypes = (wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                              wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE)
        kernel.CloseHandle.argtypes = (wintypes.HANDLE,)

    def probe(file):
        try:
            if os.name == "nt":
                # DELETE access, no sharing, OPEN_EXISTING, OPEN_REPARSE_POINT.
                # Opening with DELETE access never requests deletion on close.
                handle = open_file(str(file), 0x10000, 0, None, 3, 0x00200000, None)
                if handle == ctypes.c_void_p(-1).value:
                    raise ctypes.WinError(ctypes.get_last_error())
                if not kernel.CloseHandle(handle):
                    raise ctypes.WinError(ctypes.get_last_error())
            else:
                import fcntl

                with file.open("rb") as stream:
                    fcntl.flock(stream.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as exc:
            raise Unsafe(f"busy or inaccessible artifact: {file}") from exc

    if stat.S_ISDIR(info(path).st_mode):
        for child, _ in scan(path):
            probe(child)
    else:
        probe(path)


class Plan:
    def __init__(self, root):
        self.root = root
        self.target = root / "target"
        self.stage = self.target / STAGE
        self.names = managed_names(root)
        self.items = []
        self.keep = []
        self.size = 0

    def classify(self, path, size, base, recovery):
        rel = path.relative_to(base)
        scratch = SCRATCH.fullmatch(rel.parts[0])
        # Raw measurements cannot be reproduced from a rebuilt executable.
        keep = path.suffix.lower() == ".profraw"
        if scratch and "target" not in rel.parts:
            tail = Path(*rel.parts[1:]).as_posix()
            if (
                PROBE_INPUT.fullmatch(tail)
                or path.suffix.lower() in {".log", ".png", ".svg", ".csv", ".json"}
                or re.fullmatch(
                    r"connector-demo/connector-demo\.kicad_(?:pro|pcb)", tail
                )
            ):
                keep = True
            elif re.fullmatch(r"dist/PCB Copilot V\d+\.\d+\.exe", tail):
                # This is an old locked-release simulation. Do not delete any
                # potential deliverable, including in a simulation directory.
                keep = True
        if PROBE_FILES.fullmatch(str(rel)) and path.suffix in {".rs", ".args"}:
            keep = True
        if keep:
            check(not recovery, f"unexpected input in interrupted cleanup: {path}")
            self.keep.append((path, rel))
        else:
            check(
                generated(rel, path),
                f"unrecognized build content: {path}. Move it to safety first.",
            )
            probe_lock(path)
            self.size += size

    def inspect(self, folder, recovery=False):
        if not directory(folder):
            return
        check_mounts(folder)
        for path in sorted(folder.iterdir()):
            name = path.name
            s = info(path)
            if name == STAGE and not recovery:
                self.inspect(path, True)
                continue
            if (
                name not in self.names
                and not (stat.S_ISDIR(s.st_mode) and TRIPLE.fullmatch(name))
                and not SCRATCH.fullmatch(name)
                and not PROBE_FILES.fullmatch(name)
            ):
                # target also holds reference checkouts, suites and evidence.
                # Those are separate from Cargo outputs and never walked.
                check(not recovery, f"unexpected staging entry {path}")
                if stat.S_ISDIR(s.st_mode):
                    check(
                        name
                        in {
                            "reference",
                            "port-suites",
                            "evidence",
                            "criterion",
                            "package",
                            "package-cache",
                        },
                        f"unknown output directory {path}. Inspect it before building.",
                    )
                else:
                    check(
                        path.suffix.lower()
                        in {
                            ".log",
                            ".png",
                            ".err",
                            ".json",
                            ".jsonl",
                            ".ron",
                            ".py",
                            ".rs",
                            ".rsp",
                            ".manifest",
                            ".ps1",
                            ".zip",
                            ".svg",
                            ".csv",
                            ".profraw",
                        },
                        f"unknown target file {path}",
                    )
                continue
            # Previously distributed installers can live directly inside
            # release. Keep them in place, and stage only the other children.
            entries = [path]
            if name == "release" and not recovery and directory(path):
                entries = []
                for member in path.iterdir():
                    m = info(member)
                    if stat.S_ISREG(m.st_mode) and member.suffix.lower() in {
                        ".zip",
                        ".msi",
                        ".msix",
                    }:
                        continue
                    entries.append(member)
            for entry in entries:
                s = info(entry)
                if stat.S_ISDIR(s.st_mode):
                    for child, n in scan(entry):
                        self.classify(child, n, folder, recovery)
                else:
                    self.classify(entry, s.st_size, folder, recovery)
                if not recovery and not (self.keep and self.keep[-1][0] == entry):
                    self.items.append(entry)

    def preflight(self):
        for key in ("CARGO_HOME", "RUSTUP_HOME", "HOME", "USERPROFILE"):
            if os.environ.get(key):
                check(
                    not Path(os.environ[key]).resolve().is_relative_to(self.target),
                    f"{key} points inside target",
                )
        self.inspect(self.target)
        # Check Cargo's effective isolated clean destination before moving even
        # one file. Do not trust configuration, environment or a redirect.
        metadata(self.root, self.stage)
        if directory(self.stage):
            check_consumers(self.stage)
        for item in self.items:
            check_consumers(item)
            print("  clean", item)
        if self.keep:
            print(
                f"  preserve {len(self.keep)} investigation inputs and logs under target/evidence"
            )
        print(f"  {self.root.name}: {self.size:,} disposable bytes", flush=True)

    def clean(self):
        start = time.monotonic()
        self.target.mkdir(exist_ok=True)
        directory(self.target)
        if self.keep:
            evidence = self.target / "evidence"
            evidence.mkdir(exist_ok=True)
            directory(evidence)
            batch = evidence / str(time.time_ns())
            batch.mkdir()
            for src, rel in self.keep:
                dst = batch / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                src.rename(dst)
        # A previous interrupted clean may already own some of these names.
        if directory(self.stage):
            self.discard()
        self.stage.mkdir()
        for src in self.items:
            dst = self.stage / src.relative_to(self.target)
            dst.parent.mkdir(exist_ok=True)
            src.rename(dst)
        self.discard()
        print(
            f"{self.root}: cleaned {self.size:,} bytes in {time.monotonic() - start:.2f}s",
            flush=True,
        )

    def discard(self):
        directory(self.stage)
        # Revalidate after moving. A concurrently added redirect or source must
        # not be handed to Cargo even if it arrived after the initial walk.
        Plan(self.root).inspect(self.stage, True)
        tag = self.stage / "CACHEDIR.TAG"
        if info(tag) is None:
            with tag.open("xb") as f:
                f.write(b"Signature: 8a477f597d28d172789f06886806bc55\n")
        command(
            self.root,
            self.stage,
            ["clean", "--offline", "--target-dir", str(self.stage)],
        )
        check(info(self.stage) is None, f"Cargo left staged outputs in {self.stage}")

    def verify(self):
        remaining = Plan(self.root)
        remaining.inspect(self.target)
        check(
            not remaining.items and info(self.stage) is None,
            f"outputs remain in {self.target}: {remaining.items}. Check for an unmanaged build.",
        )


def validate_name(value):
    check(re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*", value)
          and ".." not in value and not value.lower().endswith(".json"),
          f"unsafe target or profile: {value}")


def parse(args):
    if "CARGO_BUILD_TARGET" in os.environ:
        validate_name(os.environ["CARGO_BUILD_TARGET"])
    preview = False
    while args and args[0] == "--preview":
        args.pop(0)
        preview = True
    if not args:
        args = ["build"]
    stages = [[]]
    for token in args:
        if token == ":::":
            stages.append([])
        else:
            stages[-1].append(token)
    for stage in stages:
        check(stage, "empty stage")
        check(
            stage[0] in COMMANDS,
            "expected a Cargo build, check, test, clippy, run, doc or bench command",
        )
        flags = stage[: stage.index("--")] if "--" in stage else stage
        if stage[0] in ("rustc", "rustdoc") and "--" in stage:
            compiler = stage[stage.index("--") + 1 :]
            for index, option in enumerate(compiler):
                value = option
                if option in ("-C", "--codegen") and index + 1 < len(compiler):
                    value = "-C" + compiler[index + 1]
                check(
                    not value.startswith(
                        ("-o", "--out-dir", "--emit", "-Cincremental=", "-C=incremental=",
                         "--codegen=incremental=")
                    ),
                    f"compiler output override is not allowed: {option}",
                )
        for i, flag in enumerate(flags):
            if flag.split("=", 1)[0] in ("--target", "--profile"):
                value = flag.split("=", 1)[1] if "=" in flag else (flags + [""])[i + 1]
                validate_name(value)
            check(
                not flag.startswith(
                    (
                        "-C",
                        "--config",
                        "--manifest-path",
                        "--target-dir",
                        "--build-dir",
                        "--artifact-dir",
                        "--out-dir",
                        "-Z",
                        "--lockfile-path",
                        "--profile-dir",
                    )
                ),
                f"output or workspace override is not allowed: {flag}",
            )
    return preview, stages


def main(*, after=None):
    start = time.monotonic()
    # Check each component before traversal. Windows short names in TEMP
    # expand during resolve() even when the path contains no redirect.
    for part in reversed((HERE, *HERE.parents)):
        check(info(part) is not None, f"missing runner path: {part}")
    preview, stages = parse(sys.argv[1:])
    check(directory(ROOT) and info(ROOT / "Cargo.toml"), f"missing checkout {ROOT}")
    check(
        Path(git(ROOT, "rev-parse", "--show-toplevel").strip()).resolve() == ROOT,
        f"not a workspace checkout: {ROOT}",
    )
    check(
        "{" not in str(ROOT) and "}" not in str(ROOT),
        f"Cargo template in root: {ROOT}",
    )
    check(
        not git(ROOT, "ls-files", "--", "target", LOCK, ACTIVE),
        f"tracked build files in {ROOT}",
    )
    output = ROOT / "target"
    if info(output):
        directory(output)
        directory(output / STAGE)
    cwd = Path.cwd().resolve()
    check(
        cwd.is_relative_to(ROOT) and not cwd.is_relative_to(output),
        "run inside this workspace, outside target",
    )
    with workspace_lease(ROOT, preview):
        metadata(ROOT, output)
        plan = Plan(ROOT)
        print("Preflight", ROOT, flush=True)
        plan.preflight()
        if preview:
            print(
                f"Preview only, {time.monotonic() - start:.2f}s. No build or clean performed."
            )
            return
        free_before = shutil.disk_usage(ROOT).free
        plan.clean()
        plan.verify()
        change = shutil.disk_usage(ROOT).free - free_before
        print(
            f"Verified {ROOT.name}, removed {plan.size:,} logical bytes, "
            f"volume free space changed by {change:+,} bytes "
            f"in {time.monotonic() - start:.2f}s",
            flush=True,
        )
        require_space(ROOT, stages)
        # Sibling checkouts used as dependencies are never cleaned.
        for stage in stages:
            command(ROOT, output, stage, cwd=cwd)
        if after:
            after(output)
        print(f"Completed in {time.monotonic() - start:.2f}s", flush=True)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as exc:
        print(f"Build stopped: {exc}", file=sys.stderr)
        sys.exit(exc.returncode if exc.returncode > 0 else 128 - exc.returncode)
    except (RuntimeError, OSError, ValueError) as exc:
        print(f"Build stopped: {exc}", file=sys.stderr)
        sys.exit(1)
