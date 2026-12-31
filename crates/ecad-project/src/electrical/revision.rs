//! The hash of the inputs.

use ecad_model::electrical::{Fault, Source, VERSION, is_key};

use super::Basis;
use super::gather::Gathered;

/// FNV-1a over 64 bits. The hashers of the standard library may change between versions of Rust, and a revision can be
/// saved. Each text and list is written with its length, so that no two inputs run together.
struct Digest(u64);

impl Digest {
    fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn number(&mut self, value: usize) {
        self.bytes(&(value as u64).to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.number(text.len());
        self.bytes(text.as_bytes());
    }

    fn optional(&mut self, value: Option<usize>) {
        self.number(usize::from(value.is_some()));
        self.number(value.unwrap_or_default());
    }

    fn numbers(&mut self, all: &[usize]) {
        self.number(all.len());
        for &n in all {
            self.number(n);
        }
    }

    fn faults(&mut self, faults: &[Fault]) {
        self.number(faults.len());
        for fault in faults {
            self.text(&fault.key);
            self.number(fault.objects.len());
            for object in &fault.objects {
                self.text(object);
            }
            for origin in &fault.origins {
                self.text(&origin.sheet);
                self.text(origin.uid.as_deref().unwrap_or_default());
            }
        }
    }

    fn sources(&mut self, sources: &[Source<'_>]) {
        self.number(sources.len());
        for source in sources {
            let origin = &source.origin;
            self.number(origin.level as usize);
            self.text(&origin.object);
            self.text(&origin.sheet);
            for text in [&origin.uid, &origin.pin] {
                self.optional(text.as_ref().map(String::len));
                self.text(text.as_deref().unwrap_or_default());
            }
            let properties = source.properties.iter().filter(|(key, _)| is_key(key));
            self.number(properties.clone().count());
            for (key, value) in properties {
                self.text(key);
                self.text(value);
            }
        }
    }
}

/// The revision of what was gathered from a design.
pub(super) fn of(gathered: &Gathered<'_>) -> String {
    let mut to = Digest(0xcbf2_9ce4_8422_2325);
    to.number(VERSION as usize);
    to.number(match gathered.basis {
        Basis::None => 0,
        Basis::Library => 1,
        Basis::Schematic => 2,
    });
    to.text(gathered.variant.unwrap_or_default());
    to.number(gathered.parts.len());
    for part in &gathered.parts {
        to.text(part.designator);
        to.number(usize::from(part.fitted));
        to.faults(part.fault.as_slice());
        to.number(part.symbols.len());
        for symbol in part.symbols {
            to.numbers(&[symbol.instance, symbol.symbol]);
        }
        to.sources(&part.sources);
    }
    to.number(gathered.pins.len());
    for pin in &gathered.pins {
        to.number(pin.component);
        to.number(pin.numbers.len());
        for number in &pin.numbers {
            to.text(number);
        }
        to.number(pin.symbol_pins.len());
        for drawn in &pin.symbol_pins {
            to.numbers(&[drawn.instance, drawn.symbol, drawn.pin]);
        }
        to.numbers(&pin.pads);
        to.optional(pin.net);
        to.sources(&pin.sources);
    }
    to.number(gathered.nets.len());
    for net in &gathered.nets {
        to.text(net.name);
        to.numbers(&net.board_nets);
        to.sources(&net.sources);
    }
    to.number(gathered.board_nets.len());
    for net in &gathered.board_nets {
        to.text(net.name);
        to.optional(net.net);
    }
    to.faults(&gathered.faults);
    // A library has nothing but its symbols, whose values all come from these sources.
    to.number(gathered.library.len());
    for symbol in &gathered.library {
        let mut sources = Vec::new();
        super::gather::of_symbol(symbol, "", true, &mut sources);
        to.text(&symbol.lib_id);
        to.sources(&sources);
        let others = symbol.other_units.iter().map(|u| (u.unit, &u.pins));
        for (unit, pins) in std::iter::once((symbol.unit, &symbol.pins)).chain(others) {
            to.numbers(&[unit as usize, pins.len()]);
            for pin in pins {
                let mut sources = Vec::new();
                super::gather::of_pin(symbol, pin, "", true, &mut sources);
                to.text(&pin.number);
                to.text(&pin.name);
                to.number(pin.electrical as usize);
                to.sources(&sources);
            }
        }
    }
    format!("{:016x}", to.0)
}
