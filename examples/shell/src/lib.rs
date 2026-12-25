//! What the example viewers share: the native window, a script that works it and takes pictures of
//! it without anyone at the screen, and the start on a web page.

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

#[cfg(not(target_arch = "wasm32"))]
mod pictures;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(not(target_arch = "wasm32"))]
mod window;

#[cfg(not(target_arch = "wasm32"))]
pub use pictures::{Pictures, folder, lines, save};
#[cfg(target_arch = "wasm32")]
pub use web::start;
#[cfg(not(target_arch = "wasm32"))]
pub use window::{Outcome, Script, exit, key, open, options, primary, run};

/// The words of a page's state: those of the canvas's `data-state`, then those of the query, so that
/// the query has the last say.
#[cfg(any(target_arch = "wasm32", test))]
fn words(written: &str, query: &str) -> Vec<String> {
    let query = query.trim_start_matches('?');
    let all = written.split('&').chain(query.split('&'));
    all.filter(|word| !word.is_empty())
        .map(|word| word.replace("%2C", ","))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_words_of_the_query_come_after_those_of_the_page() {
        let words = super::words("lid=on&field=bump", "?target=1%2C2%2C3&lid=off");
        assert_eq!(
            words,
            ["lid=on", "field=bump", "target=1,2,3", "lid=off"],
            "in this order"
        );
        for query in ["", "?"] {
            assert_eq!(super::words("", query), Vec::<String>::new());
        }
    }
}
