//! Small sheets and boards that several test files build on.
#![allow(dead_code, reason = "each test file uses its own part")]

use ecad_model::board::{Board, Component, Pad};
use ecad_model::geometry::{Point, Text, mm};
use ecad_model::schematic::{LabelKind, NetLabel, Schematic, Sheet, Wire};
use ecad_model::{Design, SourceFormat};

/// A place in millimetres.
pub fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

pub fn label(kind: LabelKind, name: &str, at: Point) -> NetLabel {
    NetLabel::new(kind, Text::new(name, at))
}

pub fn wire(a: Point, b: Point) -> Wire {
    Wire {
        points: vec![a, b],
        ..Wire::default()
    }
}

/// An empty sheet of the file `<name>.sch`.
pub fn sheet(name: &str) -> Sheet {
    Sheet {
        name: name.into(),
        file_name: format!("{name}.sch"),
        ..Sheet::default()
    }
}

/// A KiCad design with these sheets, the first at the top, and its board.
pub fn kicad(sheets: Vec<Sheet>, board: Option<Board>) -> Design {
    let mut schematic = Schematic {
        sheets,
        ..Schematic::default()
    };
    schematic.build_instances();
    let mut design = Design::new(SourceFormat::KiCad, "test");
    design.schematic = Some(schematic);
    design.board = board;
    design
}

/// A board with the pads `(designator, number, net)` and their parts.
pub fn board_of(pads: &[(&str, &str, &str)]) -> Board {
    let mut board = Board::default();
    for &(designator, number, net) in pads {
        let mut parts = board.components.iter();
        let part = parts.position(|c| c.designator == designator);
        let part = part.unwrap_or_else(|| {
            board.components.push(Component {
                designator: designator.into(),
                ..Component::default()
            });
            board.components.len() - 1
        });
        let net = Some(board.intern_net(net));
        board.pads.push(Pad {
            component: Some(part),
            number: number.into(),
            net,
            ..Pad::default()
        });
    }
    board
}
