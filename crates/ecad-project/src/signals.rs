//! Where the signals of a circuit simulation are on the sheets.

use ecad_model::Design;
use ecad_model::geometry::Point;
use ecad_model::schematic::{Pin, SchSymbol, Sheet, SimProbe, SimProbeKind};

use crate::{PinRef, Project, SchNet};

/// Places a probe for a signal by its SPICE name: `V(/out)` on its net, `I(R1)` and `I(Q1:C)` on a pin and `P(R1)` on a
/// part. Returns the sheet instance with the probe. `None` for an expression, and for a name that the design does not
/// have. `project` is the analysis of `design`.
///
/// ngspice writes names in small letters, and KiCad gives it `_` for brackets and some other signs in names of nets. A
/// net is found by its own name first and by that spelling after it.
pub fn place_signal(design: &Design, project: &Project, signal: &str) -> Option<(usize, SimProbe)> {
    let signal = signal.trim();
    let (kind, inner) = signal.strip_suffix(')')?.split_once('(')?;
    let (kind, (instance, position)) = match kind.to_ascii_uppercase().as_str() {
        "V" => {
            let net = net_called(project, inner.trim())?;
            (SimProbeKind::Voltage, point_of_net(design, net)?)
        }
        "I" => {
            let (part, pin) = inner.split_once(':').unwrap_or((inner, ""));
            (SimProbeKind::Current, point_of_pin(design, part, pin)?)
        }
        "P" => (SimProbeKind::Power, point_of_part(design, inner)?),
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
    let (small, spice) = (name.to_lowercase(), spice_name(name));
    let rank = |net: &SchNet| {
        if net.name == name {
            Some(0)
        } else if net.name.to_lowercase() == small {
            Some(1)
        } else {
            (spice_name(&net.name) == spice).then_some(2)
        }
    };
    let nets = project.nets.iter();
    let found = nets.filter_map(|net| Some((rank(net)?, net)));
    found.min_by_key(|(rank, _)| *rank).map(|(_, net)| net)
}

/// A net name as ngspice gives it back: in small letters, without the braces of an overbar `~{}`, a subscript `_{}` and a
/// superscript `^{}`, and with `_` for the signs that SPICE reads otherwise. The bar stays as such a sign.
fn spice_name(name: &str) -> String {
    let small = name.to_lowercase();
    let mut out = String::new();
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
    let length = |[a, b]: &[Point; 2]| ((a.x - b.x) as f64).hypot((a.y - b.y) as f64);
    let longest = pieces.max_by(|a, b| length(a.1).total_cmp(&length(b.1)));
    if let Some((i, [a, b])) = longest {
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

/// The use of each symbol with a designator. SPICE may have a letter in front of it, as in `XU1`.
fn uses<'d>(design: &'d Design, part: &str) -> Vec<Use<'d>> {
    let Some(schematic) = &design.schematic else {
        return Vec::new();
    };
    let named = |wanted: &str| {
        let sheets = schematic.instances.iter().enumerate();
        let all = sheets.flat_map(|(i, instance)| {
            let sheet = schematic.sheets.get(instance.sheet);
            let symbols = sheet.into_iter().flat_map(|s| &s.symbols);
            symbols.map(move |symbol| Use {
                instance: i,
                path: &instance.path,
                symbol,
            })
        });
        let is_it = |u: &Use| {
            let designator = u.symbol.designator_in(u.path);
            designator.eq_ignore_ascii_case(wanted)
        };
        all.filter(is_it).collect::<Vec<_>>()
    };
    let part = part.trim();
    let found = named(part);
    if found.is_empty()
        && let Some(rest) = part.get(1..).filter(|r| !r.is_empty())
    {
        return named(rest);
    }
    found
}

/// A pin by its number, its name or the name of the SPICE node. Without one, the first pin.
fn point_of_pin(design: &Design, part: &str, pin: &str) -> Option<(usize, Point)> {
    let uses = uses(design, part);
    let pins = || {
        uses.iter().flat_map(|u| {
            let pins = u.symbol.pins_in(u.path).iter();
            pins.map(move |p| (u.instance, p))
        })
    };
    if pin.is_empty() {
        return pins().next().map(|(i, p)| (i, p.position));
    }
    // `1=C 2=B 3=E`, the pins of a KiCad model.
    let number = uses.iter().find_map(|u| {
        let all = u.symbol.properties.get("Sim.Pins")?;
        let mut pairs = all.split_whitespace().filter_map(|p| p.split_once('='));
        pairs
            .find(|(_, node)| node.eq_ignore_ascii_case(pin))
            .map(|(number, _)| number)
    });
    let find = |is: &dyn Fn(&Pin) -> bool| pins().find(|(_, p)| is(p));
    let found = match number {
        Some(number) => find(&|p| p.number == number),
        // A memory has an address `A1` and a ball `A1`, which are two pins.
        None => find(&|p| p.number.eq_ignore_ascii_case(pin))
            .or_else(|| find(&|p| p.name.eq_ignore_ascii_case(pin))),
    };
    let found = found.or_else(|| pins().next());
    found.map(|(i, p)| (i, p.position))
}

fn point_of_part(design: &Design, part: &str) -> Option<(usize, Point)> {
    let found = uses(design, part);
    found.first().map(|u| (u.instance, u.symbol.position))
}
