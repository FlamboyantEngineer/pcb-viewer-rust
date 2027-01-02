//! Where the signals of a circuit simulation are on the sheets.

use ecad_model::Design;
use ecad_model::geometry::Point;
use ecad_model::schematic::{SchSymbol, Sheet, SimProbe, SimProbeKind, simulation_pairs};

use crate::{PinRef, Project, SchNet, SymbolRef};

/// Places a probe for a signal by its SPICE name: `V(/out)` on its net, `I(R1)` and `I(Q1:C)` on a pin and `P(R1)` on a
/// part. Returns the sheet instance with the probe. `None` for an expression, and for a name that the design does not
/// have. `project` is the analysis of `design`.
///
/// ngspice writes names in small letters, and KiCad gives it `_` for brackets and some other signs in names of nets. A
/// net is found by its own name first and by that spelling after it.
pub fn place_signal(design: &Design, project: &Project, signal: &str) -> Option<(usize, SimProbe)> {
    let signal = signal.trim();
    let (kind, inner) = signal.strip_suffix(')')?.split_once('(')?;
    let (kind, (instance, position)) = match kind {
        "V" | "v" => {
            let net = net_called(project, inner.trim())?;
            (SimProbeKind::Voltage, point_of_net(design, net)?)
        }
        "I" | "i" => {
            let (part, pin) = match inner.split_once(':') {
                Some((part, pin)) if !pin.trim().is_empty() => (part, Some(pin.trim())),
                Some(_) => return None,
                None => (inner, None),
            };
            (
                SimProbeKind::Current,
                point_of_pin(design, project, part, pin)?,
            )
        }
        "P" | "p" => {
            let part = uses(design, project, inner)?.next()?;
            (SimProbeKind::Power, (part.instance, part.symbol.position))
        }
        _ => return None,
    };
    let probe = SimProbe {
        kind,
        position,
        name: signal.to_owned(),
        value: String::new(),
        color: None,
        inactive: false,
        uid: None,
    };
    Some((instance, probe))
}

/// The net with a name, or else the first whose name is the same but for case, or else in SPICE.
fn net_called<'p>(project: &'p Project, name: &str) -> Option<&'p SchNet> {
    // Most names match directly. Only normalize markup when neither spelling matches.
    let nets = &project.nets;
    if let Some(net) = nets.iter().find(|net| net.name == name) {
        return Some(net);
    }
    let small = name.to_lowercase();
    let same = |net: &&SchNet| {
        if name.is_ascii() && net.name.is_ascii() {
            net.name.eq_ignore_ascii_case(name)
        } else {
            net.name.to_lowercase() == small
        }
    };
    nets.iter().find(same).or_else(|| {
        let spice = spice_name(&small);
        nets.iter()
            .find(|net| spice_name(&net.name.to_lowercase()) == spice)
    })
}

/// A net name as ngspice gives it back: in small letters, without the braces of an overbar `~{}`, a subscript `_{}` and a
/// superscript `^{}`, and with `_` for the signs that SPICE reads otherwise. The bar stays as such a sign.
fn spice_name(small: &str) -> String {
    let mut out = String::with_capacity(small.len());
    // For each open brace whether it belongs to the markup.
    let mut open = Vec::new();
    let mut chars = small.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '~' | '_' | '^' if chars.next_if_eq(&'{').is_some() => {
                open.push(true);
                if c == '~' {
                    out.push('_');
                }
            }
            '}' if open.pop() == Some(true) => {}
            '{' => {
                open.push(false);
                out.push('_');
            }
            '}' | '%' | '(' | ')' | ',' | '[' | ']' | '<' | '>' | '~' | ' ' => out.push('_'),
            _ => out.push(c),
        }
    }
    out
}

fn sheet_of(design: &Design, instance: usize) -> Option<&Sheet> {
    let schematic = design.schematic.as_ref()?;
    schematic
        .sheets
        .get(schematic.instances.get(instance)?.sheet)
}

/// The middle of the longest piece of wire, otherwise a label or a pin.
fn point_of_net(design: &Design, net: &SchNet) -> Option<(usize, Point)> {
    let first = net.wires.iter().map(|w| w.0).min();
    let wires = net.wires.iter().filter(|w| Some(w.0) == first);
    let pieces = wires.filter_map(|&(i, w)| Some((i, sheet_of(design, i)?.wires.get(w)?)));
    let pieces = pieces.flat_map(|(i, wire)| wire.points.array_windows::<2>().map(move |p| (i, p)));
    let lengths = pieces.map(|(i, [a, b])| (i, [a, b], a.distance(*b)));
    if let Some((i, [a, b], _)) = lengths.max_by(|a, b| a.2.total_cmp(&b.2)) {
        return Some((
            i,
            Point::new(i64::midpoint(a.x, b.x), i64::midpoint(a.y, b.y)),
        ));
    }
    let mut labels = net.labels.iter();
    let label =
        labels.find_map(|&(i, l)| Some((i, sheet_of(design, i)?.labels.get(l)?.text.position)));
    label.or_else(|| {
        net.pins
            .iter()
            .find_map(|p| Some((p.instance, pin_position(design, *p)?)))
    })
}

fn pin_position(design: &Design, pin: PinRef) -> Option<Point> {
    let instance = design.schematic.as_ref()?.instances.get(pin.instance)?;
    let symbol = sheet_of(design, pin.instance)?.symbols.get(pin.symbol)?;
    Some(symbol.pins_in(&instance.path).get(pin.pin)?.position)
}

/// A symbol on a sheet instance.
#[derive(Clone, Copy)]
struct Use<'d> {
    instance: usize,
    /// The path of the instance, which says what unit the symbol shows there.
    path: &'d str,
    symbol: &'d SchSymbol,
}

/// Use the analyzed placements so a masked symbol cannot capture another part's probe.
/// SPICE may add a letter to the designator, as in `XU1`.
fn uses<'d>(
    design: &'d Design,
    project: &'d Project,
    part: &str,
) -> Option<impl Iterator<Item = Use<'d>> + Clone> {
    let schematic = design.schematic.as_ref()?;
    let named = |wanted: &str| {
        project
            .components
            .iter()
            .find(|row| !row.symbols.is_empty() && row.designator.eq_ignore_ascii_case(wanted))
    };
    let part = part.trim();
    let row =
        named(part).or_else(|| named(part.strip_prefix(|c: char| c.is_ascii_alphabetic())?))?;
    Some(
        row.symbols
            .iter()
            .filter_map(move |&SymbolRef { instance, symbol }| {
                let sheet = schematic.instances.get(instance)?;
                Some(Use {
                    instance,
                    path: &sheet.path,
                    symbol: schematic.sheets.get(sheet.sheet)?.symbols.get(symbol)?,
                })
            }),
    )
}

/// A pin by the SPICE node, its number or its name. Only a current without a selector uses the first pin.
fn point_of_pin(
    design: &Design,
    project: &Project,
    part: &str,
    pin: Option<&str>,
) -> Option<(usize, Point)> {
    let mut symbols = uses(design, project, part)?;
    let mut pins = symbols.clone().flat_map(|u| {
        let pins = u.symbol.pins_in(u.path).iter();
        pins.map(move |p| (u.instance, p))
    });
    let Some(pin) = pin else {
        return pins.next().map(|(i, p)| (i, p.position));
    };
    // `1=C 2=B 3=E`, the pins of a KiCad model.
    let number = symbols.find_map(|u| {
        let all = u.symbol.properties.get("Sim.Pins")?;
        simulation_pairs(all)
            .into_iter()
            .find(|(_, node)| node.eq_ignore_ascii_case(pin))
            .map(|(number, _)| number)
    });
    let found = match number {
        Some(number) => pins.find(|(_, p)| p.number == number),
        // A memory has an address `A1` and a ball `A1`, which are two pins.
        None => pins
            .clone()
            .find(|(_, p)| p.number.eq_ignore_ascii_case(pin))
            .or_else(|| pins.find(|(_, p)| p.name.eq_ignore_ascii_case(pin))),
    };
    found.map(|(i, p)| (i, p.position))
}
