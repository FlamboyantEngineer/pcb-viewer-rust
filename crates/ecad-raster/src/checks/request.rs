//! Any of the checks as one request, for a caller that is told by name which to run.

use super::legend::{LegendEntry, legend};
use super::{
    CompareReport, CompareRequest, CourtyardReport, CourtyardRequest, CrosstalkReport,
    CrosstalkRequest, EdgeReport, EdgeRequest, KeepoutReport, KeepoutRequest, ReturnPathReport,
    ReturnPathRequest, compare, courtyard, crosstalk, edge, return_path,
};
use crate::renderer::BoardRenderer;
use crate::{Image, Result};

/// Which check to run and on what. As JSON it is the check's own request with its name in
/// `operation`; a field that check does not have is an error.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "operation", rename_all = "camelCase"))]
#[non_exhaustive]
pub enum Request {
    /// [`return_path`](super::return_path).
    ReturnPath(ReturnPathRequest),
    /// [`crosstalk`](super::crosstalk).
    Crosstalk(CrosstalkRequest),
    /// [`edge`](super::edge).
    Edge(EdgeRequest),
    /// [`courtyards`](super::courtyards).
    Courtyards(CourtyardRequest),
    /// [`keepouts`](super::keepouts).
    Keepouts(KeepoutRequest),
    /// [`compare_layers`](super::compare_layers).
    Compare(CompareRequest),
}

impl Request {
    /// The names of the checks in JSON.
    pub const OPERATIONS: [&'static str; 6] = [
        "returnPath",
        "crosstalk",
        "edge",
        "courtyards",
        "keepouts",
        "compare",
    ];
}

/// The report of the check that ran. As JSON it has the check's name in `operation`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "operation", rename_all = "camelCase"))]
#[non_exhaustive]
pub enum Report {
    /// Of [`Request::ReturnPath`].
    ReturnPath(ReturnPathReport),
    /// Of [`Request::Crosstalk`].
    Crosstalk(CrosstalkReport),
    /// Of [`Request::Edge`].
    Edge(EdgeReport),
    /// Of [`Request::Courtyards`].
    Courtyards(CourtyardReport),
    /// Of [`Request::Keepouts`].
    Keepouts(KeepoutReport),
    /// Of [`Request::Compare`].
    Compare(CompareReport),
}

/// What a check found.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Outcome {
    /// The numbers. Its pictures were moved to `images`.
    pub report: Report,
    /// What the colours of `images` mean.
    pub legend: Vec<LegendEntry>,
    /// The pictures; none when the request skips them.
    pub images: Vec<Image>,
}

/// Runs `request`.
pub(crate) fn run(on: &BoardRenderer<'_>, request: &Request) -> Result<Outcome> {
    /// The report of a check without its pictures, and those.
    macro_rules! ran {
        ($check:path, $kind:ident, $request:expr) => {{
            let mut report = $check(on, $request)?;
            let images = std::mem::take(&mut report.images);
            (Report::$kind(report), images)
        }};
    }
    let (report, images) = match request {
        Request::ReturnPath(r) => ran!(return_path::return_path_in, ReturnPath, r),
        Request::Crosstalk(r) => ran!(crosstalk::crosstalk_in, Crosstalk, r),
        Request::Edge(r) => ran!(edge::edge_in, Edge, r),
        Request::Courtyards(r) => ran!(courtyard::courtyards_in, Courtyards, r),
        Request::Keepouts(r) => ran!(courtyard::keepouts_in, Keepouts, r),
        Request::Compare(r) => {
            let mut report = compare::compare_in(on, r)?;
            let image = std::mem::take(&mut report.image);
            let images = (!r.no_images).then_some(image).into_iter().collect();
            (Report::Compare(report), images)
        }
    };
    Ok(Outcome {
        report,
        legend: legend(request, &on.colors),
        images,
    })
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
