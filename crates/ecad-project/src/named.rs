//! What to call an object that someone points at.

use std::borrow::Cow;
use std::fmt;

use ecad_model::schematic::{FieldRole, Schematic, SimProbeKind};
use ecad_model::{Board, Owner};
#[cfg(feature = "serde")]
use serde::Serialize;

use crate::DesignIndex;

/// The name of a drawn object, for a tooltip, a status line or a menu. The parts of it are there for a program, and
/// [`Display`](fmt::Display) puts them together, such as `R1 · Pad 3`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Named<'a> {
    /// A part: `R1`.
    Part {
        /// Its designator.
        part: &'a str,
    },
    /// A pad of a part: `R1 · Pad 3`.
    Pad {
        /// The designator of the part.
        part: &'a str,
        /// The number of the pad.
        number: &'a str,
    },
    /// A pin of a part: `U1 · Pin 3`, and with other pads on the board `U1 · Pin 3 · Pads 9, 6`.
    Pin {
        /// The designator of the part.
        part: &'a str,
        /// The number of the pin on the sheet.
        number: &'a str,
        /// The numbers of its pads. Empty when the pad has the number of the pin.
        pads: &'a [String],
    },
    /// Pins that are drawn as one: `U1 · Pins 1, 2, 5-6`.
    PinStack {
        /// The designator of the part.
        part: &'a str,
        /// The number of the pin that was asked for.
        number: &'a str,
        /// The numbers of all of them, a range as one text.
        numbers: Cow<'a, [String]>,
    },
    /// A field of a part: `R1 · Value: 10k`.
    Field {
        /// The designator of the part.
        part: &'a str,
        /// What the field is called.
        name: &'a str,
        /// Its text. For a designator that of the part on this use of the sheet.
        value: &'a str,
    },
    /// A net, by the name that [`DesignIndex`] answers with.
    Net {
        /// Its name.
        net: &'a str,
    },
    /// A probe of a circuit simulation: `Voltage probe OUT`.
    Probe {
        /// What it measures.
        measures: SimProbeKind,
        /// Its name, which can be empty.
        name: &'a str,
    },
    /// What a label, a port or an entry of a sheet symbol says.
    Label {
        /// Its text.
        text: &'a str,
    },
}

impl fmt::Display for Named<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Part { part } => f.write_str(part),
            Self::Pad { part, number } => write!(f, "{part} · Pad {number}"),
            Self::Pin { part, number, pads } => {
                write!(f, "{part} · Pin {number}")?;
                match pads {
                    [] => Ok(()),
                    [pad] => write!(f, " · Pad {pad}"),
                    pads => write!(f, " · Pads {}", pads.join(", ")),
                }
            }
            Self::PinStack { part, numbers, .. } => {
                write!(f, "{part} · Pins {}", numbers.join(", "))
            }
            Self::Field { part, name, value } => write!(f, "{part} · {name}: {value}"),
            Self::Net { net } => f.write_str(net),
            Self::Probe { measures, name } => {
                let what = match measures {
                    SimProbeKind::Voltage => "Voltage",
                    SimProbeKind::Current => "Current",
                    SimProbeKind::Power => "Power",
                    SimProbeKind::DifferencePlus => "Positive voltage",
                    SimProbeKind::DifferenceMinus => "Negative voltage",
                };
                write!(f, "{what} probe")?;
                if name.is_empty() {
                    Ok(())
                } else {
                    write!(f, " {name}")
                }
            }
            Self::Label { text } => f.write_str(text),
        }
    }
}

impl DesignIndex {
    /// What an object of the board is called: a pad with its part, the part of a component, drawing or text, and
    /// the net of copper. `board` is that of the design. `None` for what has no name.
    ///
    /// ```
    /// use ecad_model::board::{Board, Component, Pad};
    /// use ecad_model::{Design, Owner};
    /// use ecad_project::{DesignIndex, Project};
    ///
    /// let r1 = Component { designator: "R1".into(), ..Component::default() };
    /// let pad = Pad { component: Some(0), number: "3".into(), ..Pad::default() };
    /// let board = Board { components: vec![r1], pads: vec![pad], ..Board::default() };
    /// let design = Design { board: Some(board.clone()), ..Design::default() };
    /// let index = DesignIndex::new(&design, &Project::analyze(&design, None));
    /// let named = index.describe_board(&board, Owner::Pad(0)).expect("a pad has a name");
    /// assert_eq!(named.to_string(), "R1 · Pad 3");
    /// ```
    pub fn describe_board<'a>(&'a self, board: &'a Board, owner: Owner) -> Option<Named<'a>> {
        let hit = self.board_hit(board, owner);
        if let (Owner::Pad(pad), Some(part)) = (owner, hit.part) {
            let number = &board.pads.get(pad)?.number;
            return Some(Named::Pad { part, number });
        }
        let part = hit.part.map(|part| Named::Part { part });
        part.or_else(|| hit.net.map(|net| Named::Net { net }))
    }

    /// What an object of a sheet instance is called: a pin or field with its part, the part of a symbol, the net of a
    /// wire, and the text of a label or sheet entry. `schematic` is that of the design. `None` for what has no name.
    pub fn describe_sheet<'a>(
        &'a self,
        schematic: &'a Schematic,
        instance: usize,
        owner: Owner,
    ) -> Option<Named<'a>> {
        let used = schematic.instances.get(instance)?;
        let sheet = schematic.sheets.get(used.sheet)?;
        let path = used.path.as_str();
        let part_of = |symbol: usize| {
            let symbol = sheet.symbols.get(symbol)?;
            let part = Some(symbol.designator_in(path)).filter(|d| !d.is_empty())?;
            Some((symbol, part))
        };
        match owner {
            Owner::Symbol(symbol) => {
                let (_, part) = part_of(symbol)?;
                Some(Named::Part { part })
            }
            Owner::Field { symbol, field } => {
                let (symbol, part) = part_of(symbol)?;
                let field = symbol.fields.get(field)?;
                let value = match field.role {
                    FieldRole::Reference => part,
                    _ => &field.text.text,
                };
                let name = &field.name;
                Some(Named::Field { part, name, value })
            }
            Owner::Pin { symbol, pin } => {
                let (symbol, part) = part_of(symbol)?;
                let own = symbol.pins_in(path).get(pin)?;
                let number = own.number.as_str();
                let pads = own.pad_numbers.as_slice();
                if pads.is_empty()
                    && let Some(stack) = symbol.stack_of(path, pin)
                {
                    return Some(Named::PinStack {
                        part,
                        number,
                        numbers: match stack {
                            Cow::Borrowed(stack) => Cow::Borrowed(&stack.items),
                            Cow::Owned(stack) => Cow::Owned(stack.items),
                        },
                    });
                }
                let pads = match pads {
                    [pad] if pad == number => &[][..],
                    _ => pads,
                };
                Some(Named::Pin { part, number, pads })
            }
            Owner::Label(label) => {
                let text = &sheet.labels.get(label)?.text.text;
                Some(Named::Label { text })
            }
            Owner::Probe(probe) => {
                let probe = sheet.probes.get(probe)?;
                Some(Named::Probe {
                    measures: probe.kind,
                    name: &probe.name,
                })
            }
            Owner::SheetPin { sheet: at, pin } => {
                let text = &sheet.sheet_symbols.get(at)?.pins.get(pin)?.text.text;
                Some(Named::Label { text })
            }
            Owner::Wire(wire) => {
                let net = self.net_of_wire(instance, wire)?;
                Some(Named::Net { net })
            }
            _ => None,
        }
    }
}
