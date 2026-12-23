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
HEAD = ("#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout, "
        "clippy::unwrap_in_result, clippy::unwrap_used))]\n")


class CheckSlop(unittest.TestCase):
    def rules(self, code="", markdown="", manifest=LINTS, head=HEAD, name="src/lib.rs", lock=""):
        """The rules that fire, with their lines in `code`, or in `markdown` when that is given."""
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            subprocess.run(["git", "init", "-q", folder], check=True)
            (root / "src").mkdir()
            (root / "Cargo.toml").write_text(manifest, encoding="utf-8")
            (root / "Cargo.lock").write_text(lock, encoding="utf-8")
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
                ("// TODO: arcs", "placeholder-comment"), ("// Lines only for now.", "placeholder-comment"),
                ("// As you requested, in nanometres.", "chat-comment"), ("// This used to be a list.", "history-comment"),
                ("// A robust parser.", "filler"), ("// Fast \u2014 and small.", "typography"),
                ("// ---- Lines ----------------", "banner-comment"), ("// Step 2: arcs", "banner-comment"),
                ("// Set the layer count.", "echo-comment")):
            with self.subTest(comment):
                self.assertEqual(self.rules(f"fn f() {{\n    {comment}\n    set_layer_count(3);\n}}\n"), [(rule, 2)])

    def test_only_comments_are_read_not_strings_or_code(self):
        self.assertEqual(self.rules('fn f() -> &\'static str {\n    "TODO \u2014 // robust"\n}\n'), [])
        self.assertEqual(self.rules("fn f() -> char {\n    '\"' // a quote\n}\nfn hopefully() {}\n"), [])

    def test_markdown(self):
        self.assertEqual(self.rules(markdown="# Title\n\nA seamless reader.\nWrite `TODO` here.\n"), [("filler", 3)])

    def test_dropped_results(self):
        self.assertEqual(self.rules("fn f() {\n    let _ = send(1);\n}\n"), [("dropped-result", 2)])
        for passing in ("// Nobody listens any more.\n    let _ = send(1);", "let _ = writeln!(out, \"x\");",
                        "let _ = std::fs::remove_file(path);", "let _ = unused;"):
            with self.subTest(passing):
                self.assertEqual(self.rules(f"fn f() {{\n    {passing}\n}}\n"), [])
        self.assertEqual(self.rules("#[cfg(test)]\nmod tests {\n    fn f() {\n        let _ = send(1);\n    }\n}\n"), [])

    def test_tests_that_check_nothing(self):
        test = "#[test]\nfn {}() {{\n    {}\n}}\n"
        self.assertEqual(self.rules(test.format("reads", "read(1);")), [("test-without-assertion", 2)])
        self.assertEqual(self.rules(test.format("reads", "assert_eq!(read(1), 2);")), [])
        self.assertEqual(self.rules(test.format("does_not_panic", "read(1);")), [])
        self.assertEqual(self.rules(test.format("reads", "helper();") + "fn helper() {\n    assert!(ok());\n}\n"), [])
        self.assertEqual(self.rules(test.format("reads", "assert!(true);")), [("test-without-assertion", 3)])
        self.assertEqual(self.rules("#[test]\n#[ignore]\nfn reads() {\n    assert!(ok());\n}\n"), [("ignored-test", 2)])

    def test_copied_blocks(self):
        body = "".join(f"    let v{i} = call_{i}(a, b) + {i};\n" for i in range(12))
        code = f"fn a() {{\n{body}}}\nfn b() {{\n{body}}}\n"
        self.assertEqual([rule for rule, _ in self.rules(code)], ["copied-block"])
        self.assertEqual(self.rules(code.replace("fn b", "// anti-slop: allow(copied-block) -- a sample\nfn b")), [])
        self.assertEqual(self.rules(code, name="tests/it.rs"), [])

    def test_exemption_names_the_rule_and_a_reason(self):
        code = "// anti-slop: allow({}) --{}\n// A robust fit.\nfn f() {{}}\n"
        self.assertEqual(self.rules(code.format("filler", " the name of the method in statistics")), [])
        self.assertEqual(self.rules(code.format("filler", "")), [("filler", 2)])
        self.assertEqual(self.rules(code.format("typography", " the name of the method")), [("filler", 2)])

    def test_commented_out_code(self):
        for code in ("let x = 3;", "draw(board);", "}", "pub fn old() {", "#[test]", "self.at = 3;"):
            with self.subTest(code):
                self.assertEqual(self.rules(f"fn f() {{\n    // {code}\n    go();\n}}\n"), [("commented-out-code", 2)])
        self.assertEqual(self.rules("fn f() {\n    // Drawn last; see `draw(board)`.\n    go();\n}\n"), [])

    def test_sleep_in_test(self):
        code = "fn f() {\n    std::thread::sleep(PAUSE);\n}\n"
        self.assertEqual(self.rules(code), [])
        self.assertEqual(self.rules(code, name="tests/it.rs"), [("sleep-in-test", 2)])

    def test_mocking_crates(self):
        lock = '[[package]]\nname = "mockall"\nversion = "0.13.0"\n'
        self.assertEqual([rule for rule, _ in self.rules(lock=lock)], ["mocking-crate"])

    def test_lints(self):
        self.assertEqual([r for r, _ in self.rules(manifest=LINTS.replace('todo = "warn"', 'todo = "allow"'))], ["weakened-lint"])
        self.assertEqual([r for r, _ in self.rules(head="")], ["weakened-lint"])


if __name__ == "__main__":
    unittest.main()
