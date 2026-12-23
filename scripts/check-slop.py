#!/usr/bin/env python3
"""Finds the leftovers of careless generated code and prose that Clippy cannot see: unfinished
work, chat and change history in comments, filler words, comments that repeat the code, tests that
check nothing, dropped results and copied blocks. The rules are in docs/code-quality.md
of pcb-viewer-rust.

    python3 scripts/check-slop.py            check the repository the script is started for
    python3 scripts/check-slop.py --root DIR check another checkout

A comment `anti-slop: allow(<rule>) -- <reason>` on a line, or on the line above it, lets that line pass
(for a copied block, up to eleven lines above).

Reads the files Git tracks, or would track, and compiles nothing. The readers and generators run
this same file from their own scripts/check-slop.py."""
import argparse
from collections import defaultdict
from pathlib import Path
import re
import subprocess
import sys
import tomllib

# Every library has these lints, at "warn", next to the shared groups. CI denies warnings.
RUST_LINTS = {
    "meta_variable_misuse", "missing_docs", "redundant_lifetimes", "single_use_lifetimes",
    "trivial_numeric_casts", "unit_bindings", "unused_import_braces", "unused_lifetimes", "unused_macro_rules",
    "unused_qualifications",
}
CLIPPY_LINTS = {
    "allow_attributes_without_reason", "as_pointer_underscore", "as_underscore", "cfg_not_test",
    "collection_is_never_read", "dbg_macro", "debug_assert_with_mut_call", "disallowed_script_idents",
    "doc_include_without_cfg", "empty_drop", "empty_structs_with_brackets", "exit", "fallible_impl_from",
    "filetype_is_file", "fn_to_numeric_cast_any", "format_push_string", "get_unwrap", "infinite_loop",
    "large_include_file", "lossy_float_literal", "mem_forget", "mixed_read_write_in_expression",
    "non_zero_suggestions", "path_buf_push_overwrite", "pathbuf_init_then_push", "rc_mutex",
    "read_zero_byte_vec", "redundant_clone", "redundant_test_prefix", "redundant_type_annotations",
    "same_name_method", "str_to_string", "string_lit_chars_any", "todo", "trait_duplication_in_bounds",
    "trivial_regex", "try_err", "undocumented_unsafe_blocks", "unimplemented", "unnecessary_safety_comment",
    "unnecessary_safety_doc", "unnecessary_self_imports", "unnecessary_struct_initialization",
    "unneeded_field_pattern", "unused_result_ok", "verbose_file_reads",
}
# What a library must not do outside its tests: every src/lib.rs starts with this attribute.
LIBRARY_LINTS = ("#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout, "
                 "clippy::unwrap_in_result, clippy::unwrap_used))]")

# A copied block counts from this many tokens, about 15 lines.
COPIED_TOKENS = 110
EXEMPT = re.compile(r"anti-slop: allow\(([\w-]+(?:\s*,\s*[\w-]+)*)\)\s*--\s*\S")

UNFINISHED = re.compile(
    r"\b(?:TODO|FIXME|XXX|HACK)\b"
    r"|\b(?i:not (?:yet )?implemented yet|in a real (?:implementation|application|world)|"
    r"(?:placeholder|stub|dummy|simplified|naive) (?:implementation|version|for now)|"
    r"(?:rest|remainder) of the (?:code|implementation)|implementation (?:goes )?here|"
    r"for now|for simplicity|temporary (?:fix|hack|workaround)|quick (?:fix|hack)|should (?:hopefully )?work now|"
    r"hopefully)\b")
CHAT = re.compile(
    r"(?i)\b(?:as an ai|as (?:you )?requested|per your request|you asked|the user (?:asked|wants)|"
    r"certainly!|great question|happy to help|let me know if|i hope this helps|"
    r"here(?:'s| is) (?:the|an?) (?:updated|improved|fixed|complete|refactored)|"
    r"i(?:'ve| have) (?:added|updated|fixed|changed|implemented|refactored)|let(?:'s| us) (?:now )?(?:add|create|implement|define))")
HISTORY = re.compile(
    r"(?i)\b(?:(?:used|was changed) to be|in the old (?:code|version)|"
    r"(?:new|improved|enhanced|refactored|updated|fixed) (?:implementation|version|logic|approach|code)\b|"
    r"(?:refactored|renamed|ported) (?:from|out of)|"
    r"(?:added|removed|fixed|changed|new) in (?:this|the last) (?:change|commit|pr|version)|"
    r"review round|round \d+ (?:review|of the review)|finding [A-Z]+\d*-\d+)")
FILLER = re.compile(
    r"(?i)\b(?:delv(?:e|es|ing)|seamless(?:ly)?|leverag(?:e|es|ed|ing)|robust(?:ly|ness)?|comprehensive(?:ly)?|"
    r"cutting-edge|state-of-the-art|blazing(?:ly)?|crucial(?:ly)?|pivotal|powerful|effortless(?:ly)?|elegant(?:ly)?|"
    r"utili[sz](?:e|es|ed|ing)|game-chang\w*|best-in-class|world-class|production-ready|enterprise-grade|"
    r"battle-tested|it(?:'s| is) (?:important|worth) (?:to note|noting)|"
    r"(?:rich|vibrant) tapestry|under the hood)\b")
TYPOGRAPHY = re.compile("[\u2014\U0001F300-\U0001FAFF\u2705\u274C\u2728\u26A0\u2B50\u2757\uFE0F]")
BANNER = re.compile(r"^\W{8,}$|^\W{3,}.*\W{8,}$|^(?i:step|phase) \d+\s*[:.-]")

# Writing to a String cannot fail; removing a leftover or ending a process may find it gone already.
DROPPED = re.compile(r"\s*let _ = (?!(?:std::)?write(?:ln)?!|[\w:.]*\b(?:remove_(?:file|dir|dir_all)|kill|wait)\()"
                     r".*\(")

# A `//` line that is a statement, an item, an attribute or a brace, not prose.
COMMENTED_CODE = re.compile(
    r"let (?:mut )?\w+.*=.*;$|(?:pub(?:\(\w+\))? )?(?:fn|struct|enum|impl|use|mod) \S.*[;{]$|[\w.:]+\(.*\);$|"
    r"\w+(?:\.\w+)* [+\-*/]?= .*;$|\};?$|return\b.*;$|if .* \{$|for .* in .* \{$|#\[\w.*\]$")
# Crates that stand in for the code under test. Pass a real file, board or client instead.
MOCKS = {"double", "fake-clock", "faux", "galvanic-mock", "httpmock", "mock-it", "mock_instant", "mockall",
         "mockall_double", "mockiato", "mockito", "mocktopus", "mry", "pseudo", "simulacrum", "unimock", "wiremock"}

TOKEN = re.compile(
    r"(?P<comment>//[^\n]*|/\*(?:[^*]|\*(?!/))*\*/)"
    r"|(?P<string>b?c?r(?P<hashes>#*)\"(?s:.*?)\"(?P=hashes)|[bc]?\"(?:[^\"\\]|\\(?s:.))*\"|b?'(?:[^'\\\n]|\\[^\n]{1,8}?)')"
    r"|(?P<word>'?[A-Za-z_]\w*|\d[\w.]*)"
    r"|(?P<space>\s+)"
    r"|(?P<sign>.)")


class Source:
    """A Rust file as tokens (kind, text, line), without spaces."""

    def __init__(self, path, text):
        self.path, self.text = path, text
        self.lines = text.split("\n")
        self.tokens, line = [], 1
        for found in TOKEN.finditer(text):
            kind, part = found.lastgroup, found.group()
            if kind == "hashes":
                kind = "string"
            if kind != "space":
                self.tokens.append((kind, part, line))
            line += part.count("\n")
        self.code = [token for token in self.tokens if token[0] != "comment"]
        parts = path.parts
        self.test = bool({"tests", "benches", "examples"} & set(parts)) or path.name == "tests.rs"
        self.test_lines = self.spans(r"#\[cfg\((?:all\()?test\b")

    def spans(self, attribute):
        """The lines of every item with an attribute, as a set."""
        lines, code = set(), self.code
        starts = [n for n, line in enumerate(self.lines, 1) if re.match(r"\s*" + attribute, line)]
        for start in starts:
            depth, opened = 0, False
            for _, text, line in code:
                if line < start or (line == start and text in "#[]()" ):
                    continue
                if text == "{":
                    depth, opened = depth + 1, True
                elif text == "}":
                    depth -= 1
                if (opened and depth <= 0) or (text == ";" and not opened):
                    lines.update(range(start, line + 1))
                    break
        return lines

    def in_test(self, line):
        return self.test or line in self.test_lines


def words(text):
    parts = re.findall(r"[A-Z]?[a-z]+|[A-Z]+(?![a-z])|\d+", text)
    return [part.lower() for part in parts]


SMALL = set("a an the this that to of for in on at by with from into and or is are be it its we if each all new then".split())
VERBS = {"get": "get", "set": "=", "return": "return", "loop": "for", "iterate": "for", "create": "=", "initialize": "=",
         "increment": "+=", "add": "+=", "check": "if", "call": "(", "define": "", "update": "", "import": "use"}


def stem(word):
    return re.sub(r"(?:ing|es|s|ed|e)$", "", word) if len(word) > 3 else word


def check_comments(source, report):
    comments = [(text, line) for kind, text, line in source.tokens if kind == "comment"]
    for text, line in comments:
        body = re.sub(r"^\s*(?://[/!]?|/?\*+[/!]?)|\*/$", "", text, flags=re.M).strip()
        check_prose(body, line, report)
        if BANNER.search(body) and "|" not in body:
            report(line, "banner-comment", f"decorative or step-numbered comment: {body[:60]}")
        if not re.match(r"//(?![/!])", text):
            continue
        if COMMENTED_CODE.match(body):
            report(line, "commented-out-code", f"code in a comment: {body[:70]}")
        row = source.lines[line - 1].strip()
        if not row.startswith("//") or source.lines[line - 2].strip().startswith("//") or line >= len(source.lines):
            continue
        following = source.lines[line].strip()
        if not following or following.startswith("//"):
            continue
        known = {stem(word) for word in words(following)}
        said = [word for word in words(body) if word not in SMALL]
        if 1 < len(said) <= 6 and all(
                stem(word) in known or VERBS.get(word, "\0") in following for word in said):
            report(line, "echo-comment", f"the comment repeats the code: {body[:70]}")


def check_prose(text, line, report):
    for rule, pattern, what in (
            ("placeholder-comment", UNFINISHED, "unfinished work"), ("chat-comment", CHAT, "chat text"),
            ("filler", FILLER, "filler"), ("typography", TYPOGRAPHY, "em dash or emoji")):
        for found in pattern.finditer(text):
            report(line + text.count("\n", 0, found.start()), rule, f"{what}: {found.group()}")


def check_code(source, report):
    for text, line in ((t, n) for k, t, n in source.tokens if k == "comment"):
        for found in HISTORY.finditer(text):
            report(line, "history-comment", f"change history in a comment: {found.group()}")
    for number, row in enumerate(source.lines, 1):
        if re.match(r"\s*#\[ignore\s*\]", row):
            report(number, "ignored-test", "#[ignore] needs a reason: #[ignore = \"...\"]")
        if re.search(r"\bthread::sleep\(", row.split("//")[0]) and source.in_test(number):
            report(number, "sleep-in-test", "wait for the event, not for the clock")
        if DROPPED.match(row) and not source.in_test(number):
            above = source.lines[number - 2].strip() if number > 1 else ""
            if "//" not in row and not above.startswith("//"):
                report(number, "dropped-result", f"say in a comment why this result is dropped: {row.strip()[:70]}")
    code = [text for _, text, _ in source.code] + [""] * 6
    for at in range(len(code) - 6):
        if code[at:at + 4] == ["assert", "!", "(", "true"] or (
                code[at:at + 3] == ["assert_eq", "!", "("] and code[at + 4] == "," and code[at + 3] == code[at + 5]
                and code[at + 6] == ")"):
            report(source.code[at][2], "test-without-assertion", "this assertion always holds")


ASSERTING = re.compile(r"\?$|assert|check|expect|panic|same|unreachable|unwrap|verify")


def check_tests(sources, report):
    """Reports tests without an assertion, in their own body or in a function they call."""
    bodies = [(source, *function) for source in sources for function in functions(source.code)]
    proving, grew = set(), True
    while grew:
        found = {name for _, name, _, _, names in bodies
                 if any(ASSERTING.match(word) or word in proving for word in names)}
        grew, proving = found != proving, found
    for source, name, line, test, names in bodies:
        # A test that something does not panic checks by finishing, and says so in its name.
        if test and name not in proving and "panic" not in name:
            report(source, line, "test-without-assertion", f"the test {name} checks nothing")


def functions(code):
    """Every function: name, line, whether it is a test, the words in its body."""
    index, test = 0, False
    while index < len(code):
        text = code[index][1]
        if text == "#" and index + 2 < len(code) and code[index + 1][1] == "[":
            test |= code[index + 2][1] == "test" and code[index + 3][1] == "]"
        if text == "fn" and code[index + 1][0] == "word":
            name, line = code[index + 1][1], code[index][2]
            at = index + 2
            while at < len(code) and code[at][1] not in "{;":
                at += 1
            depth, start = 0, at
            while at < len(code):
                depth += {"{": 1, "}": -1}.get(code[at][1], 0)
                if depth <= 0:
                    break
                at += 1
            yield name, line, test, [t for k, t, _ in code[start:at] if k == "word" or t == "?"]
            test = False
        index += 1


def check_copies(sources, report):
    """Reports each block of COPIED_TOKENS or more that stands twice in the shipped code."""
    seen, base, modulus = {}, 1_000_003, (1 << 61) - 1
    top = pow(base, COPIED_TOKENS - 1, modulus)
    for source in sources:
        code = [t for t in source.code if not source.in_test(t[2])]
        ids = [hash(t[1]) % modulus for t in code]
        value, covered = 0, -1
        for at, number in enumerate(ids):
            if at >= COPIED_TOKENS:
                value = (value - ids[at - COPIED_TOKENS] * top) % modulus
            value = (value * base + number) % modulus
            start = at - COPIED_TOKENS + 1
            if start < 0:
                continue
            first = seen.setdefault(value, (source, code[start][2], start))
            if first[0] is source and first[2] > start - COPIED_TOKENS:
                continue
            if start > covered:
                report(source, code[start][2], "copied-block",
                       f"the same code is at {first[0].path.as_posix()}:{first[1]}: share it")
            covered = at


def squeeze(text):
    """The text without what rustfmt may change."""
    return re.sub(r"\s|,(?=\s*\))", "", text)


def check_manifest(path, root, report):
    """The lint tables are the same in every library, and each crate takes them."""
    manifest = tomllib.loads(path.read_text(encoding="utf-8"))
    if "docs" in path.relative_to(root).parts:
        return  # A tool that is built apart, such as the one that draws the README's pictures.
    lints = manifest.get("workspace", {}).get("lints") or manifest.get("lints", {})
    if path.parent == root or lints != {"workspace": True}:
        for tool, required in (("rust", RUST_LINTS), ("clippy", CLIPPY_LINTS | {"all", "pedantic"})):
            for lint in sorted(required):
                level = lints.get(tool, {}).get(lint)
                if (level.get("level") if isinstance(level, dict) else level) not in {"warn", "deny", "forbid"}:
                    report(1, "weakened-lint", f"[lints.{tool}] needs {lint} = \"warn\"")
    library = path.parent / "src" / "lib.rs"
    if library.is_file() and squeeze(LIBRARY_LINTS) not in squeeze(library.read_text(encoding="utf-8")):
        report(1, "weakened-lint", f"src/lib.rs needs {LIBRARY_LINTS}")


def exempt(lines, line, rule):
    """Whether an exemption covers this line. A copied block starts below the head of its item."""
    above = 12 if rule == "copied-block" else 2
    found = (EXEMPT.search(text) for text in lines[max(line - above, 0):line])
    return any(rule in re.split(r"\s*,\s*", match.group(1)) for match in found if match)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--root", type=Path, default=globals().get("WORKSPACE", Path(__file__).resolve().parents[1]))
    root = parser.parse_args().root.resolve()
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=root,
                            check=True, stdout=subprocess.PIPE).stdout.decode()
    problems, sources, texts = [], [], {}
    for name in sorted(set(filter(None, listed.split("\0")))):
        path = root / name
        if path.suffix not in {".rs", ".md", ".toml", ".lock"} or not path.is_file():
            continue
        def report(line, rule, what, name=name):
            problems.append((name, line, rule, what))
        if path.name == "Cargo.toml":
            check_manifest(path, root, report)
        if path.name == "Cargo.lock":
            for package in tomllib.loads(path.read_text(encoding="utf-8")).get("package", []):
                if package["name"] in MOCKS:
                    report(1, "mocking-crate", f"{package['name']} stands in for the code under test")
        if path.suffix in {".toml", ".lock"}:
            continue
        text = path.read_text(encoding="utf-8")
        texts[name] = text.split("\n")
        if path.suffix == ".md":
            for number, line in enumerate(texts[name], 1):
                check_prose(re.sub(r"`[^`]*`|\]\([^)]*\)", "", line), number, report)
            continue
        source = Source(Path(name), text)
        sources.append(source)
        check_comments(source, report)
        check_code(source, report)

    def report_in(source, line, rule, what):
        problems.append((source.path.as_posix(), line, rule, what))
    check_tests(sources, report_in)
    check_copies(sources, report_in)
    problems = [found for found in problems if not exempt(texts.get(found[0], []), *found[1:3])]
    counts = defaultdict(int)
    for name, line, rule, what in sorted(problems):
        print(f"{name}:{line}: [{rule}] {what}")
        counts[rule] += 1
    print(", ".join(f"{rule} {n}" for rule, n in sorted(counts.items())) or "No problems found.")
    return int(bool(problems))


if __name__ == "__main__":
    sys.exit(main())
