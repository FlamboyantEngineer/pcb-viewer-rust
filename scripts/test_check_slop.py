"""Tests of check-slop.py, each on a small repository of its own."""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("check-slop.py")
LINTS = re.search(r"\[workspace\.lints\.rust\].*?(?=\n\n\[(?!workspace\.lints))",
                  (SCRIPT.parents[1] / "Cargo.toml").read_text(encoding="utf-8") + "\n\n[end]", re.S).group()
HEAD = "#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout, clippy::unwrap_used))]\n"


class CheckSlop(unittest.TestCase):
    def rules(self, code="", markdown="", manifest=LINTS, head=HEAD, name="src/lib.rs"):
        """The rules that fire, with their lines in `code`, or in `markdown` when that is given."""
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            subprocess.run(["git", "init", "-q", folder], check=True)
            (root / "src").mkdir()
            (root / "Cargo.toml").write_text(manifest, encoding="utf-8")
            (root / "README.md").write_text(markdown, encoding="utf-8")
            (root / "src/lib.rs").write_text(head, encoding="utf-8")
            path = root / name
            path.parent.mkdir(exist_ok=True)
            path.write_text((head if name == "src/lib.rs" else "\n") + code, encoding="utf-8")
            done = subprocess.run([sys.executable, str(SCRIPT), "--root", folder], stdout=subprocess.PIPE, text=True)
        found = re.findall(r"^\S+?:(\d+): \[([\w-]+)\]", done.stdout, re.M)
        self.assertEqual(done.returncode, int(bool(found)), done.stdout)
        return [(rule, int(line) - (0 if markdown else 1)) for line, rule in found]

    def test_clean_code_passes(self):
        self.assertEqual(self.rules("/// Twice `x`.\npub fn twice(x: i32) -> i32 {\n    x * 2\n}\n"), [])

    def test_comments(self):
        for comment, rule in (
                ("// TODO: arcs", "unfinished"), ("// Lines only for now.", "unfinished"),
                ("// As you requested, in nanometres.", "chat"), ("// This used to be a list.", "history"),
                ("// A robust parser.", "filler"), ("// Fast \u2014 and small.", "typography"),
                ("// ---- Lines ----------------", "banner"), ("// Step 2: arcs", "banner"),
                ("// Set the layer count.", "echo")):
            with self.subTest(comment):
                self.assertEqual(self.rules(f"fn f() {{\n    {comment}\n    set_layer_count(3);\n}}\n"), [(rule, 2)])

    def test_only_comments_are_read_not_strings_or_code(self):
        self.assertEqual(self.rules('fn f() -> &\'static str {\n    "TODO \u2014 // robust"\n}\n'), [])
        self.assertEqual(self.rules("fn f() -> char {\n    '\"' // a quote\n}\nfn hopefully() {}\n"), [])

    def test_markdown(self):
        self.assertEqual(self.rules(markdown="# Title\n\nA seamless reader.\nWrite `TODO` here.\n"), [("filler", 3)])

    def test_dropped_results(self):
        self.assertEqual(self.rules("fn f() {\n    let _ = send(1);\n}\n"), [("dropped", 2)])
        for passing in ("// Nobody listens any more.\n    let _ = send(1);", "let _ = writeln!(out, \"x\");",
                        "let _ = std::fs::remove_file(path);", "let _ = unused;"):
            with self.subTest(passing):
                self.assertEqual(self.rules(f"fn f() {{\n    {passing}\n}}\n"), [])
        self.assertEqual(self.rules("#[cfg(test)]\nmod tests {\n    fn f() {\n        let _ = send(1);\n    }\n}\n"), [])

    def test_tests_that_check_nothing(self):
        test = "#[test]\nfn {}() {{\n    {}\n}}\n"
        self.assertEqual(self.rules(test.format("reads", "read(1);")), [("empty-test", 2)])
        self.assertEqual(self.rules(test.format("reads", "assert_eq!(read(1), 2);")), [])
        self.assertEqual(self.rules(test.format("does_not_panic", "read(1);")), [])
        self.assertEqual(self.rules(test.format("reads", "helper();") + "fn helper() {\n    assert!(ok());\n}\n"), [])
        self.assertEqual(self.rules(test.format("reads", "assert!(true);")), [("empty-test", 3)])
        self.assertEqual(self.rules("#[test]\n#[ignore]\nfn reads() {\n    assert!(ok());\n}\n"), [("ignored", 2)])

    def test_copied_blocks(self):
        body = "".join(f"    let v{i} = call_{i}(a, b) + {i};\n" for i in range(12))
        code = f"fn a() {{\n{body}}}\nfn b() {{\n{body}}}\n"
        self.assertEqual([rule for rule, _ in self.rules(code)], ["copied"])
        self.assertEqual(self.rules(code.replace("fn b", "// slop-ok: a sample\nfn b")), [])
        self.assertEqual(self.rules(code, name="tests/it.rs"), [])

    def test_exemption_needs_a_reason(self):
        self.assertEqual(self.rules("// A robust fit. slop-ok: the name of the method in statistics\nfn f() {}\n"), [])
        self.assertEqual(self.rules("// A robust fit. slop-ok:\nfn f() {}\n"), [("filler", 1)])

    def test_lints(self):
        self.assertEqual([r for r, _ in self.rules(manifest=LINTS.replace('todo = "warn"', 'todo = "allow"'))], ["lints"])
        self.assertEqual([r for r, _ in self.rules(head="")], ["lints"])


if __name__ == "__main__":
    unittest.main()
