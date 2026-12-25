//! Names for the objects of a board or sheet, for whoever draws, picks or selects them: the
//! object by its index, what kind of object it is, and what lies behind it.

use crate::Board;

/// An object of a board or of a sheet, such as the one a drawn primitive belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
}

/// The kind of object an [`Owner`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
}

/// A set of [`OwnerKind`]s: what a pointer may pick. Small and hashable, so that it can be part
/// of the key of a cached hit test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OwnerKinds(u16);

impl OwnerKinds {
    /// Every kind.
    pub const ALL: OwnerKinds = OwnerKinds(u16::MAX);
    /// No kind.
    pub const NONE: OwnerKinds = OwnerKinds(0);

    /// This set with `kind`, or without it.
    #[must_use]
    pub fn set(self, kind: OwnerKind, included: bool) -> OwnerKinds {
        let bit = 1 << kind as u16;
        OwnerKinds(if included {
            self.0 | bit
        } else {
            self.0 & !bit
        })
    }

    /// Whether `owner` is of one of these kinds.
    pub fn allow(self, owner: Owner) -> bool {
        self.0 & (1 << owner.kind() as u16) != 0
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
        }
    }

    /// The net of a pad, track, via or zone, by index in `Board::nets`. `None` for an object
    /// without a net, one that `board` does not have, a component and everything on a sheet.
    pub fn net(self, board: &Board) -> Option<usize> {
        match self {
            Owner::Pad(i) => board.pads.get(i)?.net,
            Owner::Track(i) => board.tracks.get(i)?.net,
            Owner::Via(i) => board.vias.get(i)?.net,
            Owner::Zone(i) => board.zones.get(i)?.net,
            _ => None,
        }
    }

    /// The component this is or belongs to, by index in `Board::components`: that of a pad, and
    /// of a track or zone that is part of a footprint. `None` for an object that belongs to no
    /// component, one that `board` does not have, a via and everything on a sheet.
    pub fn component(self, board: &Board) -> Option<usize> {
        match self {
            Owner::Component(i) => Some(i),
            Owner::Pad(i) => board.pads.get(i)?.component,
            Owner::Track(i) => board.tracks.get(i)?.component,
            Owner::Zone(i) => board.zones.get(i)?.component,
            _ => None,
        }
        .filter(|&i| i < board.components.len())
    }
}
