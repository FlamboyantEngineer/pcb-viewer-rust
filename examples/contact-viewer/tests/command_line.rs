//! What the terminal shows of a command line that is refused.

use std::process::Command;

#[test]
fn a_wrong_argument_shows_the_usage_on_its_lines() {
    let mut program = Command::new(env!("CARGO_BIN_EXE_contact-viewer"));
    let output = program.arg("--unknown").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(said.lines().count(), 2, "{said}");
    assert!(!said.contains("\\n") && !said.contains('"'), "{said}");
}
