//! Names for the objects of a board or sheet, for whoever draws, picks or selects them: the
//! object by its index, what kind of object it is, and what lies behind it.

use std::fmt;
use std::str::FromStr;

use crate::Board;

/// An object of a board or of a sheet, such as the one a drawn primitive belongs to.
///
/// It is written as its kind and its indices, `pad-12` or `pin-3-7`, and reads back from that.
/// With the feature `serde` that text is its form too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Owner {
    /// A board component, by index in `Board::components`.
    Component(usize),
    /// A board pad, by index in `Board::pads`.
    Pad(usize),
    /// A track, by index in `Board::tracks`.
    Track(usize),
    /// A via, by index in `Board::vias`.
    Via(usize),
    /// A zone, by index in `Board::zones`.
    Zone(usize),
    /// A schematic symbol, by index in `Sheet::symbols`.
    Symbol(usize),
    /// A text field on a schematic symbol.
    Field {
        /// Symbol index.
        symbol: usize,
        /// Index in the symbol's field list, including hidden fields.
        field: usize,
    },
    /// A pin of a schematic symbol.
    Pin {
        /// Symbol index.
        symbol: usize,
        /// Pin index.
        pin: usize,
    },
    /// A net label or port, by index in `Sheet::labels`.
    Label(usize),
    /// A wire, by index in `Sheet::wires`.
    Wire(usize),
    /// A hierarchical sheet symbol, by index in `Sheet::sheet_symbols`.
    SheetSymbol(usize),
    /// A pin of a hierarchical sheet symbol.
    SheetPin {
        /// Sheet symbol index.
        sheet: usize,
        /// Pin index.
        pin: usize,
    },
    /// A layer of the stack-up, by index in the layers of [`Board::stack`].
    StackLayer(usize),
    /// A hole that belongs to no pad or via, by index in `Board::holes`.
    Hole(usize),
    /// A graphic of a board, by index in `Board::graphics`. Artwork of a footprint is drawn as
    /// part of its [`Owner::Component`].
    Graphic(usize),
    /// A text of a board, by index in `Board::texts`. A text of a footprint is drawn as part of
    /// its [`Owner::Component`].
    Text(usize),
    /// A probe of a circuit simulation, by index in `Sheet::probes`.
    Probe(usize),
}

/// The kind of object an [`Owner`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum OwnerKind {
    /// [`Owner::Component`].
    Component,
    /// [`Owner::Pad`].
    Pad,
    /// [`Owner::Track`].
    Track,
    /// [`Owner::Via`].
    Via,
    /// [`Owner::Zone`].
    Zone,
    /// [`Owner::Symbol`].
    Symbol,
    /// [`Owner::Field`].
    Field,
    /// [`Owner::Pin`].
    Pin,
    /// [`Owner::Label`].
    Label,
    /// [`Owner::Wire`].
    Wire,
    /// [`Owner::SheetSymbol`].
    SheetSymbol,
    /// [`Owner::SheetPin`].
    SheetPin,
    /// [`Owner::StackLayer`].
    StackLayer,
    /// [`Owner::Hole`].
    Hole,
    /// [`Owner::Graphic`].
    Graphic,
    /// [`Owner::Text`].
    Text,
    /// [`Owner::Probe`].
    Probe,
}

impl OwnerKind {
    /// Its name in the text of an [`Owner`].
    pub fn as_str(self) -> &'static str {
        match self {
            OwnerKind::Component => "component",
            OwnerKind::Pad => "pad",
            OwnerKind::Track => "track",
            OwnerKind::Via => "via",
            OwnerKind::Zone => "zone",
            OwnerKind::Symbol => "symbol",
            OwnerKind::Field => "field",
            OwnerKind::Pin => "pin",
            OwnerKind::Label => "label",
            OwnerKind::Wire => "wire",
            OwnerKind::SheetSymbol => "sheet_symbol",
            OwnerKind::SheetPin => "sheet_pin",
            OwnerKind::StackLayer => "stack_layer",
            OwnerKind::Hole => "hole",
            OwnerKind::Graphic => "graphic",
            OwnerKind::Text => "text",
            OwnerKind::Probe => "probe",
        }
    }
}

/// A set of [`OwnerKind`]s: what a pointer may pick. Small and hashable, so that it can be part
/// of the key of a cached hit test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OwnerKinds(u32);

impl OwnerKinds {
    /// Every kind.
    pub const ALL: OwnerKinds = OwnerKinds(u32::MAX);
    /// No kind.
    pub const NONE: OwnerKinds = OwnerKinds(0);

    /// This set with `kind`, or without it.
    #[must_use]
    pub fn set(self, kind: OwnerKind, included: bool) -> OwnerKinds {
        let bit = 1 << kind as u32;
        OwnerKinds(if included {
            self.0 | bit
        } else {
            self.0 & !bit
        })
    }

    /// Whether `owner` is of one of these kinds.
    pub fn allow(self, owner: Owner) -> bool {
        self.0 & (1 << owner.kind() as u32) != 0
    }
}

impl Default for OwnerKinds {
    fn default() -> Self {
        Self::ALL
    }
}

impl FromIterator<OwnerKind> for OwnerKinds {
    fn from_iter<I: IntoIterator<Item = OwnerKind>>(kinds: I) -> Self {
        kinds.into_iter().fold(Self::NONE, |s, k| s.set(k, true))
    }
}

impl Owner {
    /// The kind of object.
    pub fn kind(self) -> OwnerKind {
        match self {
            Owner::Component(_) => OwnerKind::Component,
            Owner::Pad(_) => OwnerKind::Pad,
            Owner::Track(_) => OwnerKind::Track,
            Owner::Via(_) => OwnerKind::Via,
            Owner::Zone(_) => OwnerKind::Zone,
            Owner::Symbol(_) => OwnerKind::Symbol,
            Owner::Field { .. } => OwnerKind::Field,
            Owner::Pin { .. } => OwnerKind::Pin,
            Owner::Label(_) => OwnerKind::Label,
            Owner::Wire(_) => OwnerKind::Wire,
            Owner::SheetSymbol(_) => OwnerKind::SheetSymbol,
            Owner::SheetPin { .. } => OwnerKind::SheetPin,
            Owner::StackLayer(_) => OwnerKind::StackLayer,
            Owner::Hole(_) => OwnerKind::Hole,
            Owner::Graphic(_) => OwnerKind::Graphic,
            Owner::Text(_) => OwnerKind::Text,
            Owner::Probe(_) => OwnerKind::Probe,
        }
    }

    /// The net of a pad, track, via, zone or graphic, by index in `Board::nets`. `None` for an object
    /// without a net, one that `board` does not have, a component and everything on a sheet.
    pub fn net(self, board: &Board) -> Option<usize> {
        match self {
            Owner::Pad(i) => board.pads.get(i)?.net,
            Owner::Track(i) => board.tracks.get(i)?.net,
            Owner::Via(i) => board.vias.get(i)?.net,
            Owner::Zone(i) => board.zones.get(i)?.net,
            Owner::Graphic(i) => board.graphics.get(i)?.net,
            _ => None,
        }
    }

    /// The component this is or belongs to, by index in `Board::components`.
    /// Loose items, missing items and components, and everything on a sheet give `None`.
    pub fn component(self, board: &Board) -> Option<usize> {
        match self {
            Owner::Component(i) => Some(i),
            Owner::Pad(i) => board.pads.get(i)?.component,
            Owner::Track(i) => board.tracks.get(i)?.component,
            Owner::Via(i) => board.vias.get(i)?.component,
            Owner::Hole(i) => board.holes.get(i)?.component,
            Owner::Zone(i) => board.zones.get(i)?.component,
            Owner::Graphic(i) => board.graphics.get(i)?.component,
            Owner::Text(i) => board.texts.get(i)?.component,
            _ => None,
        }
        .filter(|&i| i < board.components.len())
    }
}

impl fmt::Display for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = self.kind().as_str();
        match *self {
            Owner::Component(i)
            | Owner::Pad(i)
            | Owner::Track(i)
            | Owner::Via(i)
            | Owner::Zone(i)
            | Owner::Symbol(i)
            | Owner::Label(i)
            | Owner::Probe(i)
            | Owner::Wire(i)
            | Owner::SheetSymbol(i)
            | Owner::StackLayer(i)
            | Owner::Hole(i)
            | Owner::Graphic(i)
            | Owner::Text(i) => write!(f, "{kind}-{i}"),
            Owner::Field { symbol, field } => write!(f, "{kind}-{symbol}-{field}"),
            Owner::Pin { symbol, pin } => write!(f, "{kind}-{symbol}-{pin}"),
            Owner::SheetPin { sheet, pin } => write!(f, "{kind}-{sheet}-{pin}"),
        }
    }
}

/// A text that names no [`Owner`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnknownOwner {
    /// The text.
    pub text: String,
}

impl fmt::Display for UnknownOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\" does not name an object", self.text)
    }
}

impl std::error::Error for UnknownOwner {}

impl FromStr for Owner {
    type Err = UnknownOwner;

    fn from_str(text: &str) -> Result<Self, UnknownOwner> {
        let unknown = || UnknownOwner {
            text: text.to_owned(),
        };
        let mut parts = text.split('-');
        let kind = parts.next().unwrap_or_default();
        let numbers: Vec<usize> = parts
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| unknown())?;
        Ok(match (kind, &numbers[..]) {
            ("component", &[i]) => Owner::Component(i),
            ("pad", &[i]) => Owner::Pad(i),
            ("track", &[i]) => Owner::Track(i),
            ("via", &[i]) => Owner::Via(i),
            ("zone", &[i]) => Owner::Zone(i),
            ("symbol", &[i]) => Owner::Symbol(i),
            ("field", &[symbol, field]) => Owner::Field { symbol, field },
            ("pin", &[symbol, pin]) => Owner::Pin { symbol, pin },
            ("label", &[i]) => Owner::Label(i),
            ("probe", &[i]) => Owner::Probe(i),
            ("wire", &[i]) => Owner::Wire(i),
            ("sheet_symbol", &[i]) => Owner::SheetSymbol(i),
            ("sheet_pin", &[sheet, pin]) => Owner::SheetPin { sheet, pin },
            ("stack_layer", &[i]) => Owner::StackLayer(i),
            ("hole", &[i]) => Owner::Hole(i),
            ("graphic", &[i]) => Owner::Graphic(i),
            ("text", &[i]) => Owner::Text(i),
            _ => return Err(unknown()),
        })
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Owner {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Owner {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-DRAW-1.12: every owner reads back from its text, which starts with the name of its
    /// kind.
    #[test]
    fn an_owner_reads_back_from_its_text() {
        let (symbol, sheet) = (3, 4);
        let owners = [
            Owner::Component(1),
            Owner::Pad(12),
            Owner::Track(0),
            Owner::Via(5),
            Owner::Zone(6),
            Owner::Symbol(symbol),
            Owner::Field { symbol, field: 8 },
            Owner::Pin { symbol, pin: 7 },
            Owner::Label(9),
            Owner::Probe(3),
            Owner::Wire(10),
            Owner::SheetSymbol(sheet),
            Owner::SheetPin { sheet, pin: 2 },
            Owner::StackLayer(11),
            Owner::Hole(13),
            Owner::Graphic(14),
            Owner::Text(15),
        ];
        for owner in owners {
            let text = owner.to_string();
            assert_eq!(text.split('-').next(), Some(owner.kind().as_str()));
            assert_eq!(text.parse(), Ok(owner), "{text}");
            #[cfg(feature = "serde")]
            {
                let json = serde_json::to_string(&owner).unwrap();
                assert_eq!(json, format!("\"{text}\""));
                assert_eq!(serde_json::from_str::<Owner>(&json).unwrap(), owner);
            }
        }
        assert_eq!(Owner::Pad(12).to_string(), "pad-12");
        assert_eq!(Owner::Pin { symbol, pin: 7 }.to_string(), "pin-3-7");
        for bad in ["", "pad", "pad-", "pad-1-2", "pin-1", "pad--1", "part-1"] {
            let error = bad.parse::<Owner>().unwrap_err();
            assert_eq!(error.text, bad);
        }
    }
}
