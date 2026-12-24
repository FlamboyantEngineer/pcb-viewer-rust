//! The solids as text.

use std::fmt::Write as _;

use ecad_model::Board;
use ecad_model::board::{HoleFill, NetId, ValueSource};
use pcb_scene3d::analysis::{Analysis, Role, Severity, Solid};

/// The name of a net, or its number when the board has no such net.
pub fn net_name(board: &Board, net: NetId) -> String {
    let named = board.nets.get(net).map(|n| n.name.clone());
    named.unwrap_or_else(|| format!("net {net}"))
}

pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::Dielectric => "dielectric",
        Role::Foil => "copper foil",
        Role::HoleWall {
            is_castellated: false,
        } => "hole wall",
        Role::HoleWall {
            is_castellated: true,
        } => "castellation",
        Role::Cap => "cap",
        Role::EdgePlating => "edge plating",
        Role::Fill(None) => "fill, unknown",
        Role::Fill(Some(HoleFill::Insulating)) => "fill, insulating",
        Role::Fill(Some(HoleFill::Conductive)) => "fill, conductive",
    }
}

pub fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Assumed => "assumed",
        Severity::Missing => "missing",
        Severity::Unsupported => "not built",
        Severity::Invalid => "invalid",
    }
}

/// Where the thickness of a solid comes from.
pub fn source_name(solid: &Solid) -> &'static str {
    match solid.thickness_source {
        ValueSource::File | ValueSource::Datasheet => "board",
        ValueSource::Inferred | ValueSource::Estimate => "assumed",
    }
}

/// The nets a conductor joins, by name.
pub fn nets(board: &Board, nets: &[NetId]) -> String {
    let names: Vec<String> = nets.iter().map(|&net| net_name(board, net)).collect();
    if names.is_empty() {
        "no net".to_owned()
    } else {
        names.join(" + ")
    }
}

pub fn text(name: &str, board: &Board, analysis: &Analysis) -> String {
    let mut out = String::new();
    // Writing to a string cannot fail.
    let _ = write_report(&mut out, name, board, analysis);
    out
}

fn write_report(
    out: &mut String,
    name: &str,
    board: &Board,
    analysis: &Analysis,
) -> std::fmt::Result {
    writeln!(
        out,
        "{name}: {} solids, {} contacts, {:.4} mm thick, revision {:016x}\n",
        analysis.solids.len(),
        analysis.contacts.len(),
        analysis.thickness,
        analysis.revision
    )?;
    writeln!(
        out,
        "{:<30} {:<16} {:<8} {:>9} {:<7} {:>12} {:>9} {:>9}",
        "solid", "role", "net", "thick mm", "from", "volume mm3", "z from", "to"
    )?;
    for solid in &analysis.solids {
        let (bottom, top) = solid.depths();
        writeln!(
            out,
            "{:<30} {:<16} {:<8} {:>9.4} {:<7} {:>12.6} {:>9.4} {:>9.4}",
            solid.id.to_string(),
            role_name(solid.role),
            solid
                .net
                .map_or_else(|| "-".to_owned(), |net| net_name(board, net)),
            solid.thickness,
            source_name(solid),
            solid.volume(),
            bottom,
            top
        )?;
    }
    writeln!(out, "\nconductors, isolated from each other")?;
    for conductor in &analysis.conductors {
        let ids = conductor.solids.iter().filter_map(|&i| {
            let solid = analysis.solids.get(i)?;
            Some(solid.id.to_string())
        });
        let ids: Vec<String> = ids.collect();
        writeln!(
            out,
            "  {}: {}",
            nets(board, &conductor.nets),
            ids.join(", ")
        )?;
    }
    writeln!(out, "\nfindings")?;
    for finding in &analysis.findings {
        writeln!(out, "  {}: {finding}", severity_name(finding.severity()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::analysis::{AnalysisOptions, build};

    #[test]
    fn the_report_names_solids_nets_and_findings() {
        let design: ecad_model::Design = serde_json::from_str(crate::DEMO).unwrap();
        let mut board = design.board.unwrap();
        board.plating.edge = None;
        let analysis = build(&board, &AnalysisOptions::default());
        let text = text("demo", &board, &analysis);
        let row = text.lines().find(|l| l.starts_with("edge/0#0")).unwrap();
        for word in ["edge plating", "GND", "0.0200", "assumed"] {
            assert!(row.contains(word), "{word} in {row}");
        }
        assert!(text.contains("assumed: no thickness for the copper on plated edge 0"));
        assert!(text.contains("\n  SIG: "), "{text}");
    }
}
