//! Electrical properties over a whole design: what each part, pin and net has, and from which object.
//!
//! [`Electrical::analyze`] joins the properties that the objects of a schematic carry
//! ([`ecad_model::electrical`]) with the nets and parts of a [`Project`]. A viewer asks it for the values of what is
//! selected, and a router for the [`NetElectrical`] of each net.
//!
//! ```
//! use ecad_model::Design;
//! use ecad_project::Project;
//! use ecad_project::electrical::{Basis, Electrical};
//!
//! let design = Design::default();
//! let electrical = Electrical::analyze(&design, &Project::analyze(&design, None));
//! assert_eq!(electrical.basis, Basis::None);
//! assert!(electrical.requests().is_empty());
//! ```
//!
//! Specification: [electrical properties](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/ELECTRICAL.md).

mod gather;
mod library;
mod revision;

use std::collections::{BTreeMap, HashMap};

use ecad_model::Design;
use ecad_model::board::NetId;
use ecad_model::electrical::{
    Endpoint, Fault, FaultKind, Level, NetElectrical, Resolved, Target, VERSION, net_electrical,
    resolve,
};
use serde::Serialize;

use crate::{PinRef, Project, SymbolRef};
use gather::{Gathered, PinTypes};
pub use library::{LibraryPinValues, LibraryValues, library_values};

/// What the answers rest on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// Nothing: there is no schematic, so no net has a value. A board alone is like this.
    #[default]
    None,
    /// A symbol library: values of symbols and their pins, and no nets.
    Library,
    /// A schematic with its nets.
    Schematic,
}

/// The values of a part.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ElectricalPart {
    /// Reference designator.
    pub designator: String,
    /// Whether the part is on the board in this variant. The pins of one that is not count for no net.
    pub fitted: bool,
    /// The units of the part.
    pub symbols: Vec<SymbolRef>,
    /// What its units and their library symbol state. Units that differ are a conflict here; each pin has the values of
    /// the unit that shows it.
    pub values: Resolved,
}

/// One end of a net: a pin of a part. Pins drawn on top of each other and one number drawn in several units are one end.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ElectricalPin {
    /// In words, such as `U3 pin 7`. Of several numbers it has the first.
    pub name: String,
    /// The part, as an index into [`Project::components`] and [`Electrical::parts`].
    pub component: usize,
    /// The numbers of the pin in natural order.
    pub numbers: Vec<String>,
    /// The drawn pins behind it.
    pub symbol_pins: Vec<PinRef>,
    /// Its pads, as indices into the pads of the board.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pads: Vec<usize>,
    /// The net, as an index into [`Project::nets`] and [`Electrical::nets`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net: Option<usize>,
    /// The values in force. What is wrong with its part or net alone is reported there.
    pub values: Resolved,
}

/// The values of a net.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ElectricalNet {
    /// Name in the schematic.
    pub name: String,
    /// The nets of the board that belong to it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub board_nets: Vec<NetId>,
    /// Its ends, as indices into [`Electrical::pins`], also those of parts that are not fitted.
    pub pins: Vec<usize>,
    /// What labels, directives and power symbols state for the whole net.
    pub values: Resolved,
    /// What follows for routing. It is empty when neither the net nor a fitted pin on it states anything.
    pub electrical: NetElectrical,
}

/// How much of a design has values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Coverage {
    /// Nets of the schematic.
    pub nets: usize,
    /// Nets with a value for routing.
    pub nets_with_values: usize,
    /// Nets with a property that is not known since objects disagree.
    pub nets_with_conflicts: usize,
    /// Pins of parts.
    pub pins: usize,
    /// Pins that have a value from themselves, their part or their net.
    pub pins_with_values: usize,
    /// Nets of the board, and those of them that have a value for routing.
    pub board_nets: usize,
    /// Nets of the board with a value for routing.
    pub board_nets_with_values: usize,
    /// Everything that is wrong, see [`Electrical::faults`].
    pub faults: usize,
}

/// Where a fault is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// An index into [`Electrical::parts`].
    Part(usize),
    /// An index into [`Electrical::pins`].
    Pin(usize),
    /// An index into [`Electrical::nets`].
    Net(usize),
    /// An index into [`Electrical::library`].
    Library(usize),
    /// None of them, such as a label on no net.
    Design,
}

/// The electrical properties of a design in one variant.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Electrical {
    /// Version of the property contract.
    pub version: u32,
    /// A hash of all that the answers depend on, see [`revision`].
    pub revision: String,
    /// The variant, as in [`Project::variant`].
    pub variant: Option<String>,
    /// What the answers rest on.
    pub basis: Basis,
    /// By component, in the order of [`Project::components`].
    pub parts: Vec<ElectricalPart>,
    /// The pins of all parts, by part and number.
    pub pins: Vec<ElectricalPin>,
    /// By net, in the order of [`Project::nets`].
    pub nets: Vec<ElectricalNet>,
    /// For each net of the board its net in [`Electrical::nets`].
    pub board_nets: Vec<Option<usize>>,
    /// For a symbol library: its symbols, in the order of [`Design::symbols`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub library: Vec<LibraryValues>,
    /// What is wrong with objects that belong to no part, pin or net of the lists.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_faults: Vec<Fault>,
    /// How much of the design has values.
    pub coverage: Coverage,
    #[serde(skip)]
    of_pin: HashMap<PinRef, usize>,
    #[serde(skip)]
    of_pad: HashMap<usize, usize>,
    #[serde(skip)]
    of_name: HashMap<String, usize>,
    #[serde(skip)]
    of_board_name: HashMap<String, NetId>,
}

/// A hash of all that [`Electrical::analyze`] depends on: the properties of the contract, the parts, pins and nets and how
/// the board joins them. Values are stale when it is no longer that of [`Electrical::revision`].
pub fn revision(design: &Design, project: &Project) -> String {
    let types = PinTypes::new();
    revision::of(&Gathered::new(design, project, &types))
}

impl Electrical {
    /// Finds the values of all parts, pins and nets. `project` is the analysis of `design`, in the variant that is asked
    /// for.
    pub fn analyze(design: &Design, project: &Project) -> Self {
        let types = PinTypes::new();
        let gathered = Gathered::new(design, project, &types);
        let mut out = Self {
            version: VERSION,
            revision: revision::of(&gathered),
            variant: project.variant.clone(),
            basis: gathered.basis,
            of_name: names(gathered.nets.iter().map(|n| n.name)),
            of_board_name: names(gathered.board_nets.iter().map(|n| n.name)),
            library: gathered.library.iter().map(|s| library_values(s)).collect(),
            other_faults: gathered.faults.clone(),
            ..Self::default()
        };
        for part in &gathered.parts {
            let mut values = resolve(&part.sources, Target::Endpoint);
            values.faults.extend(part.fault.clone());
            out.parts.push(ElectricalPart {
                designator: part.designator.to_owned(),
                fitted: part.fitted,
                symbols: part.symbols.to_vec(),
                values,
            });
        }
        for (i, pin) in gathered.pins.iter().enumerate() {
            let mut values = resolve(&pin.sources, Target::Endpoint);
            values.faults.retain(is_of_pin);
            out.of_pin.extend(pin.symbol_pins.iter().map(|p| (*p, i)));
            out.of_pad.extend(pin.pads.iter().map(|p| (*p, i)));
            out.pins.push(ElectricalPin {
                name: pin.name.clone(),
                component: pin.component,
                numbers: pin.numbers.clone(),
                symbol_pins: pin.symbol_pins.clone(),
                pads: pin.pads.clone(),
                net: pin.net,
                values,
            });
        }
        for net in &gathered.nets {
            let values = resolve(&net.sources, Target::Net);
            let ends = net.pins.iter().filter_map(|&i| out.pins.get(i));
            let fitted = |p: &&ElectricalPin| out.parts.get(p.component).is_some_and(|c| c.fitted);
            let ends: Vec<_> = ends
                .filter(fitted)
                .map(|pin| Endpoint {
                    name: &pin.name,
                    values: &pin.values,
                })
                .collect();
            let electrical = Some(net_electrical(&values, &ends)).filter(|e| !e.is_empty());
            out.nets.push(ElectricalNet {
                name: net.name.to_owned(),
                board_nets: net.board_nets.clone(),
                pins: net.pins.clone(),
                values,
                electrical: electrical.unwrap_or_default(),
            });
        }
        out.board_nets = gathered.board_nets.iter().map(|n| n.net).collect();
        out.coverage = out.covered();
        out
    }

    /// The end of a net that a drawn pin belongs to. A pin of a power symbol is none.
    pub fn pin(&self, pin: PinRef) -> Option<&ElectricalPin> {
        self.pins.get(*self.of_pin.get(&pin)?)
    }

    /// The end of a net that a pad belongs to, by its index in the pads of the board. A pad without a pin in the
    /// schematic has none; its net can still have values.
    pub fn pad(&self, pad: usize) -> Option<&ElectricalPin> {
        self.pins.get(*self.of_pad.get(&pad)?)
    }

    /// The values of a part, by its index in [`Project::components`].
    pub fn part(&self, component: usize) -> Option<&ElectricalPart> {
        self.parts.get(component)
    }

    /// The net with this name in the schematic.
    pub fn net(&self, name: &str) -> Option<&ElectricalNet> {
        self.nets.get(*self.of_name.get(name)?)
    }

    /// The net of the schematic that a net of the board belongs to.
    pub fn board_net(&self, net: NetId) -> Option<&ElectricalNet> {
        self.nets.get((*self.board_nets.get(net)?)?)
    }

    /// [`Electrical::board_net`] by the name on the board, which need not be that in the schematic.
    pub fn board_net_named(&self, name: &str) -> Option<&ElectricalNet> {
        self.board_net(*self.of_board_name.get(name)?)
    }

    /// What routing needs to know, by the name of the net in the schematic. Nets without values are left out.
    pub fn requests(&self) -> BTreeMap<&str, &NetElectrical> {
        let nets = self.nets.iter().filter(|n| !n.electrical.is_empty());
        nets.map(|n| (n.name.as_str(), &n.electrical)).collect()
    }

    /// What routing needs to know, by the net of the board. Nets without values are left out.
    pub fn board_requests(&self) -> BTreeMap<NetId, &NetElectrical> {
        let nets = (0..self.board_nets.len()).filter_map(|i| Some((i, self.board_net(i)?)));
        nets.map(|(i, n)| (i, &n.electrical))
            .filter(|(_, e)| !e.is_empty())
            .collect()
    }

    /// Everything that is wrong, with its place.
    pub fn faults(&self) -> impl Iterator<Item = (Place, &Fault)> {
        fn at<'a>(
            all: impl Iterator<Item = &'a Resolved>,
            place: fn(usize) -> Place,
        ) -> impl Iterator<Item = (Place, &'a Fault)> {
            let all = all.enumerate();
            all.flat_map(move |(i, values)| values.faults.iter().map(move |f| (place(i), f)))
        }
        let library = self.library.iter().enumerate();
        let library = library.flat_map(|(i, s)| s.faults().map(move |f| (Place::Library(i), f)));
        at(self.parts.iter().map(|p| &p.values), Place::Part)
            .chain(at(self.pins.iter().map(|p| &p.values), Place::Pin))
            .chain(at(self.nets.iter().map(|n| &n.values), Place::Net))
            .chain(library)
            .chain(self.other_faults.iter().map(|f| (Place::Design, f)))
    }

    fn covered(&self) -> Coverage {
        let known = |n: &ElectricalNet| !n.electrical.from.is_empty();
        let nets = self.nets.iter();
        let disputed = nets.clone().filter(|n| !n.electrical.conflicts.is_empty());
        let stated = |p: &&ElectricalPin| {
            let mut all = p.values.values.values().flat_map(|c| &c.origins);
            all.any(|o| o.level != Level::PinType)
        };
        let on_board = (0..self.board_nets.len()).filter_map(|i| self.board_net(i));
        Coverage {
            nets: self.nets.len(),
            nets_with_values: nets.filter(|n| known(n)).count(),
            nets_with_conflicts: disputed.count(),
            pins: self.pins.len(),
            pins_with_values: self.pins.iter().filter(stated).count(),
            board_nets: self.board_nets.len(),
            board_nets_with_values: on_board.filter(|n| known(n)).count(),
            faults: self.faults().count(),
        }
    }
}

/// The first index of each name.
fn names<'a>(all: impl Iterator<Item = &'a str>) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    for (i, name) in all.enumerate().filter(|(_, name)| !name.is_empty()) {
        out.entry(name.to_owned()).or_insert(i);
    }
    out
}

/// Whether a fault concerns the pin and not only its symbol or its net, where it is reported once for all pins.
fn is_of_pin(fault: &Fault) -> bool {
    let has = |of: fn(Level) -> bool| fault.origins.iter().any(|o| of(o.level));
    has(|level| matches!(level, Level::LibraryPin | Level::Pin))
        // The default of a class and the value of a symbol meet only at a pin.
        || (fault.kind == FaultKind::Inconsistent
            && has(|level| level == Level::ClassDefault)
            && has(|level| matches!(level, Level::LibrarySymbol | Level::Symbol)))
}
