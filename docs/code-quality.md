# Code quality rules

The same rules hold in all seven PCB libraries: pcb-viewer-rust, kicad-tools-rust, altium-tools-rust,
gerbers-tools-rust, footprint-tools-rust, schematic-tools-rust and pcb-autorouter-rust. They keep out
code and text that looks finished and is not, which is easy to produce with an AI assistant and
costly to find later. This page is the only copy; the other repositories link here.

## What a change must hold to

1. **Finish it, or leave it out.** No `todo!()`, no stub, no `for now`. What is not supported gives a
   diagnostic or an error that says so.
2. **Say what the code cannot.** A comment gives a reason, a unit, a limit or a source. It does not
   repeat the next line or tell what an earlier version did; Git has the history.
3. **Do not hide failures.** Library code does not `unwrap()`; use `?`, a default with a diagnostic,
   or `expect("why this holds")`. A dropped result (`let _ = ...`) has a comment that says why.
4. **A test checks a result.** It fails when the behaviour breaks. A test for "does not panic" has
   `panic` in its name.
5. **Look before you write.** Search for a function that already does it, here and in `ecad-model`.
   Do not copy a block and change two lines.
6. **Add only what the change needs.** No option, trait or wrapper for a use that does not exist, and
   no check for a case the types rule out.
7. **Silence a lint only with a reason**: `#[expect(lint, reason = "...")]`. Use `allow` where the
   lint fires in some builds only. Never for a whole crate, except in a test file.
8. **Write plainly.** No filler such as `robust` or `seamless`, no em dashes, emoji or banner comments.
9. **Claim only what was checked.** A pull request says what was run and what was not.

The tools below check rules 1 to 5, 7 and 8 as far as a tool can. Rules 6 and 9 are for the author and
the reviewer.

## What checks them

**Clippy**, with warnings denied in CI. Every `Cargo.toml` has the same table of extra lints beside
`pedantic`, among them `todo`, `exit`, `mem_forget`, `unused_result_ok`, `fallible_impl_from` and
`undocumented_unsafe_blocks`. Every `src/lib.rs` also refuses `unwrap()` and printing outside tests.

**`python3 scripts/check-slop.py`**, for what Clippy cannot see. It needs Python 3.11, reads the files
Git tracks or would track, and compiles nothing. The script lives in pcb-viewer-rust; the other
repositories start it from the checkout beside them.

| Rule | Finds |
| --- | --- |
| `placeholder-comment` | `TODO`, `for now`, `in a real implementation` and the like |
| `commented-out-code` | A `//` line that is a statement, an item or a lone brace |
| `chat-comment` | Text from a conversation: `as you requested`, `here is the updated` |
| `history-comment` | Comments about an earlier version: `used to be`, `new implementation`, `review round` |
| `echo-comment` | A comment that only repeats the line below it |
| `banner-comment` | Decorative lines and numbered steps in comments |
| `filler` | Advertising words |
| `typography` | Em dashes and emoji in comments and Markdown |
| `dropped-result` | `let _ = call()` without a comment, outside tests. Writing to a `String`, removing a file and ending a process pass |
| `test-without-assertion` | A test that checks nothing, or an assertion that always holds |
| `ignored-test` | `#[ignore]` without a reason |
| `sleep-in-test` | `thread::sleep` in a test: wait for the event, not for the clock |
| `mocking-crate` | `mockall`, `mockito` and other stand-ins in `Cargo.lock`: pass a real file or board |
| `copied-block` | The same 110 tokens (about 15 lines) twice in one repository, outside tests |
| `weakened-lint` | A manifest or `src/lib.rs` without the common lints |

When a finding is wrong, a comment on that line or the line above names the rule and says why:
`// anti-slop: allow(sleep-in-test) -- the peer has to stay silent past the time limit`. For
`copied-block` it goes above the function. When a rule is wrong more than once, correct the rule and
add the case to `scripts/test_check_slop.py`.

**`cargo deny --locked check`** and **`cargo machete`**, for dependencies. [`deny.toml`](../deny.toml)
holds for all seven: permissive licenses only, no crate with an open advisory unless the file says why,
no yanked crate, crates.io only, no `*` versions. The other repositories pass
`--config ../pcb-viewer-rust/deny.toml` before `check`. `cargo machete` finds dependencies that no code
uses.

## Beside rusty-components

rusty-components has its own checker. Rules both have carry the same name, exemptions have the same
form, and the dependency rules are the same. It also counts older findings per file and lets them only
go down; the PCB libraries meet their rules without such a list. The prose rules, `copied-block` and
`dropped-result` exist only here.

## Changing the rules

Change `scripts/check-slop.py` or `deny.toml` and this page together, and run the script on all seven repositories
before merging: their CI uses the `dev` branch of pcb-viewer-rust, so a stricter rule reaches them
at once.
