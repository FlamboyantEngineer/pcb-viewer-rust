//! Which kinds of owners the pointer can pick in a view.

use ecad_draw::Owner;

/// A set of owner kinds, for [`DrawingView::pickable`](super::DrawingView::pickable).
///
/// ```
/// use ecad_egui::OwnerKinds;
///
/// // A selection filter with the parts switched off.
/// let kinds = OwnerKinds::ALL.with(OwnerKinds::COMPONENTS, false);
/// assert!(!kinds.contains(ecad_draw::Owner::Component(0)));
/// assert!(kinds.contains(ecad_draw::Owner::Track(0)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OwnerKinds(u16);

impl OwnerKinds {
    /// Nothing.
    pub const NONE: Self = Self(0);
    /// Everything.
    pub const ALL: Self = Self(u16::MAX);
    /// Board components.
    pub const COMPONENTS: Self = Self(1);
    /// Board pads.
    pub const PADS: Self = Self(1 << 1);
    /// Tracks.
    pub const TRACKS: Self = Self(1 << 2);
    /// Vias.
    pub const VIAS: Self = Self(1 << 3);
    /// Copper zones.
    pub const ZONES: Self = Self(1 << 4);
    /// Tracks, vias and zones.
    pub const ROUTING: Self = Self(Self::TRACKS.0 | Self::VIAS.0 | Self::ZONES.0);
    /// Schematic symbols.
    pub const SYMBOLS: Self = Self(1 << 5);
    /// Text fields of symbols.
    pub const FIELDS: Self = Self(1 << 6);
    /// Pins of symbols.
    pub const PINS: Self = Self(1 << 7);
    /// Net labels and ports.
    pub const LABELS: Self = Self(1 << 8);
    /// Wires.
    pub const WIRES: Self = Self(1 << 9);
    /// Links to other sheets.
    pub const SHEET_SYMBOLS: Self = Self(1 << 10);
    /// Pins of links to other sheets.
    pub const SHEET_PINS: Self = Self(1 << 11);

    /// This set with `kinds` in it or not.
    #[must_use]
    pub const fn with(self, kinds: Self, on: bool) -> Self {
        Self(if on {
            self.0 | kinds.0
        } else {
            self.0 & !kinds.0
        })
    }

    /// Whether an owner is of one of these kinds.
    pub const fn contains(self, owner: Owner) -> bool {
        let kind = match owner {
            Owner::Component(_) => Self::COMPONENTS,
            Owner::Pad(_) => Self::PADS,
            Owner::Track(_) => Self::TRACKS,
            Owner::Via(_) => Self::VIAS,
            Owner::Zone(_) => Self::ZONES,
            Owner::Symbol(_) => Self::SYMBOLS,
            Owner::Field { .. } => Self::FIELDS,
            Owner::Pin { .. } => Self::PINS,
            Owner::Label(_) => Self::LABELS,
            Owner::Wire(_) => Self::WIRES,
            Owner::SheetSymbol(_) => Self::SHEET_SYMBOLS,
            Owner::SheetPin { .. } => Self::SHEET_PINS,
        };
        self.0 & kind.0 != 0
    }
}
