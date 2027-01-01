//! Where the signals of a circuit simulation are on the sheets.

use ecad_model::Design;
use ecad_model::geometry::Point;
use ecad_model::schematic::{Sheet, SimProbe, SimProbeKind};

use crate::{PinRef, Project, SchNet};

/// Places a probe for a signal by its SPICE name: `V(/out)` on its net, `I(R1)` and `I(Q1:C)` on a pin and `P(R1)` on a
/// part. Returns the sheet instance with the probe. `None` for an expression, and for a name that the design does not
/// have. `project` is the analysis of `design`.
///
/// ngspice writes names in small letters and has `_` for brackets in names of nets; both spellings are found.
pub fn place_signal(design: &Design, project: &Project, signal: &str) -> Option<(usize, SimProbe)> {
    let signal = signal.trim();
    let (kind, inner) = signal.strip_suffix(')')?.split_once('(')?;
    let (kind, (instance, position)) = match kind.to_ascii_uppercase().as_str() {
        "V" => {
            let wanted = folded(inner);
            let net = project.nets.iter().find(|n| folded(&n.name) == wanted)?;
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

fn folded(name: &str) -> String {
    let plain = |c: char| {
        if matches!(c, '(' | ')' | ' ' | '[' | ']' | '{' | '}') {
            '_'
        } else {
            c
        }
    };
    name.trim().to_lowercase().chars().map(plain).collect()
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
    let symbol = sheet_of(design, pin.instance)?.symbols.get(pin.symbol)?;
    Some(symbol.pins.get(pin.pin)?.position)
}

/// The use of each symbol with a designator. SPICE may have a letter in front of it, as in `XU1`.
fn uses<'d>(design: &'d Design, part: &str) -> Vec<(usize, &'d ecad_model::schematic::SchSymbol)> {
    let Some(schematic) = &design.schematic else {
        return Vec::new();
    };
    let named = |wanted: &str| {
        let sheets = schematic.instances.iter().enumerate();
        let all = sheets.flat_map(|(i, instance)| {
            let sheet = schematic.sheets.get(instance.sheet);
            let symbols = sheet.into_iter().flat_map(|s| &s.symbols);
            symbols.map(move |s| (i, instance.path.as_str(), s))
        });
        let same = all.filter(|(_, path, s)| s.designator_in(path).eq_ignore_ascii_case(wanted));
        same.map(|(i, _, s)| (i, s)).collect::<Vec<_>>()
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
        uses.iter()
            .flat_map(|(i, s)| s.pins.iter().map(move |p| (*i, *s, p)))
    };
    if pin.is_empty() {
        return pins().next().map(|(i, _, p)| (i, p.position));
    }
    // `1=C 2=B 3=E`, the pins of a KiCad model.
    let number = uses.iter().find_map(|(_, s)| {
        let all = s.properties.get("Sim.Pins")?;
        let mut pairs = all.split_whitespace().filter_map(|p| p.split_once('='));
        pairs
            .find(|(_, node)| node.eq_ignore_ascii_case(pin))
            .map(|(number, _)| number)
    });
    let is = |p: &ecad_model::schematic::Pin| match number {
        Some(number) => p.number == number,
        None => p.number.eq_ignore_ascii_case(pin) || p.name.eq_ignore_ascii_case(pin),
    };
    let found = pins().find(|(_, _, p)| is(p)).or_else(|| pins().next());
    found.map(|(i, _, p)| (i, p.position))
}

fn point_of_part(design: &Design, part: &str) -> Option<(usize, Point)> {
    let found = uses(design, part);
    found.first().map(|(i, s)| (*i, s.position))
}
