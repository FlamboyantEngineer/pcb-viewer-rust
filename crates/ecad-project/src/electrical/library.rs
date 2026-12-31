//! Values of the symbols of a library.

use ecad_model::electrical::{Fault, Resolved, Source, Target, resolve};
use ecad_model::nets::is_ground;
use ecad_model::schematic::SchSymbol;
use serde::Serialize;

use super::gather::{PinTypes, of_pin, of_symbol};

/// What a symbol states, on a sheet or in a library, without a net.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryValues {
    /// Library reference.
    pub lib_id: String,
    /// The values of the symbol.
    pub values: Resolved,
    /// The pins of all its units, unit by unit in the order of the symbol.
    pub pins: Vec<LibraryPinValues>,
}

/// The values of a pin of a symbol.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryPinValues {
    /// The unit that shows it.
    pub unit: u32,
    /// Its index in the pins of that unit.
    pub pin: usize,
    /// Its number.
    pub number: String,
    /// The values in force. What is wrong with the symbol alone is reported there.
    pub values: Resolved,
}

impl LibraryValues {
    /// Everything that is wrong with the symbol and its pins.
    pub fn faults(&self) -> impl Iterator<Item = &Fault> {
        let pins = self.pins.iter().flat_map(|p| &p.values.faults);
        self.values.faults.iter().chain(pins)
    }
}

/// The values of a symbol and of its pins, for a view of one symbol.
pub fn library_values(symbol: &SchSymbol) -> LibraryValues {
    let types = PinTypes::new();
    let mut of_all: Vec<Source<'_>> = Vec::new();
    of_symbol(symbol, "", true, &mut of_all);
    let units = std::iter::once((symbol.unit, &symbol.pins))
        .chain(symbol.other_units.iter().map(|u| (u.unit, &u.pins)));
    let mut pins = Vec::new();
    for (unit, all) in units {
        for (index, pin) in all.iter().enumerate() {
            let mut sources = of_all.clone();
            of_pin(symbol, pin, "", true, &mut sources);
            if !sources.is_empty() {
                sources.extend(types.source(pin.electrical, false, is_ground(&pin.name)));
            }
            let mut values = resolve(&sources, Target::Endpoint);
            values.faults.retain(super::is_of_pin);
            pins.push(LibraryPinValues {
                unit,
                pin: index,
                number: pin.number.clone(),
                values,
            });
        }
    }
    LibraryValues {
        lib_id: symbol.lib_id.clone(),
        values: resolve(&of_all, Target::Endpoint),
        pins,
    }
}
