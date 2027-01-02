//! Headers that a program left broken.
//!
//! Some libraries put the name of a part into the `FILE_NAME` of a finished file and lose a quote on the way. What is
//! behind it then reads as text and the text as keywords, to the end of the file.

use super::exchange;

/// What takes the place of a `FILE_NAME` that cannot be read.
const UNNAMED: &str = "FILE_NAME('','',(''),(''),'','',''";

/// The file with a `FILE_NAME` without a name in place of one that lacks a quote, on as many lines. `None` for a file
/// with a sound header, and for one that this does not help.
pub(super) fn mended(file: &str) -> Option<String> {
    let header = file.get(..exchange::header_end(file)?)?;
    if has_all_quotes(header) {
        return None;
    }
    let start = exchange::broken_name(file, header)?;
    let end = start + header.get(start..)?.find(");")?;
    let lines = header.get(start..end)?.matches('\n').count();
    let (before, behind) = (header.get(..start)?, header.get(end..)?);
    if !has_all_quotes(behind) {
        return None;
    }
    let breaks = "\n".repeat(lines);
    Some([before, UNNAMED, &breaks, file.get(end..)?].concat())
}

/// Whether each string that starts has an end. Quotes in comments do not count.
fn has_all_quotes(text: &str) -> bool {
    let mut is_open = false;
    let mut rest = text;
    while let Some(at) = rest.find(['\'', '/']) {
        let found = rest.get(at..).unwrap_or_default();
        if found.starts_with('\'') {
            is_open = !is_open;
        } else if !is_open && let Some(comment) = found.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, behind)| behind);
            continue;
        }
        rest = found.get(1..).unwrap_or_default();
    }
    !is_open
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: &str =
        "FILE_SCHEMA(('A'));\nENDSEC;\nDATA;\n#1=A('it''s');\nENDSEC;\nEND-ISO-10303-21;\n";

    fn file(name: &str) -> String {
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(/* the maker's */ (''),'2;1');\n{name}\n{REST}"
        )
    }

    /// PV-MOD-3.18: the quote before the name is missing, or the one behind it.
    #[test]
    fn a_name_that_lacks_a_quote_is_left_out() {
        for name in [
            "FILE_NAME(SON45P300.step','2025-02-15',(''),(''),'','','');",
            "FILE_NAME('SON45P300.step,,'2025-02-15',(''),(''),'','','');",
        ] {
            let want = file(&format!("{UNNAMED});"));
            assert_eq!(mended(&file(name)), Some(want), "{name}");
        }
        let long = "FILE_NAME(a',\n/* name */ '',\n(''),(''),'','','');";
        let mended = mended(&file(long)).unwrap();
        assert_eq!(mended.lines().count(), file(long).lines().count());
        assert!(mended.ends_with(REST), "{mended}");
    }

    /// PV-MOD-3.18: the repair replaces only the record, even when the description mentions it.
    #[test]
    fn quoted_and_commented_names_stay_in_the_header() {
        let sample = |name: &str| {
            file(name)
                .replace("(''),'2;1'", "('FILE_NAME'),'2;1'")
                .replace("the maker's", "the maker's FILE_NAME")
                .replace("\nDATA;", "\n/* section */ DATA;")
        };
        let broken = sample("FILE_NAME(a','',(''),(''),'','','');");
        let expected = sample(&format!("{UNNAMED});"));
        assert_eq!(mended(&broken), Some(expected));
    }

    #[test]
    fn other_files_stay_as_they_are() {
        for name in [
            "FILE_NAME('the maker''s','',(''),(''),'','','');",
            "FILE_NAME('a/b /* c','',(''),(''),'','','');",
            "FILE_NAME('a);ENDSEC;DATA; b','',(''),(''),'','','');",
            "FILE_NAME('',",
            "",
        ] {
            assert_eq!(mended(&file(name)), None, "{name}");
        }
        for text in ["", "FILE_NAME('", "ENDSEC;DATA;", "FILE_NAME(');ENDSEC;"] {
            assert_eq!(mended(text), None, "{text}");
        }
        // Where the quote is missing elsewhere nothing is known to be wrong with the name.
        let other = file("FILE_NAME('','',(''),(''),'','','');").replace("('A')", "(A')");
        assert_eq!(mended(&other), None);
    }
}
