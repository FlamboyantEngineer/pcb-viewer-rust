//! Electrical facts about pins, parts and nets that routing and signal checks need: spectra, edges, swings, impedances
//! and noise budgets, with where each came from.
//!
//! A design tool keeps them as text under a key such as `em.v1.rise_time_s`, see [`CustomProperties`]. [`Property`] is
//! the list of keys, [`Value`] their typed form, [`Annotations`] the reading of one object, [`resolve()`] the choice
//! between a library, a placed part, a pin and a net, and [`NetElectrical`] what follows for a whole net. All of it is
//! pure: the same input gives the same values and the same faults in a reader, an app and a router.
//!
//! Numbers are in SI units. A value that nobody gave stays unknown; it never becomes zero.
//!
//! ```
//! use std::collections::BTreeMap;
//! use ecad_model::electrical::{Annotations, Property, Value};
//!
//! let pin = BTreeMap::from([("em.v1.rise_time_s".to_owned(), "1.5e-9".to_owned())]);
//! let read = Annotations::read(&pin);
//! assert_eq!(read.values[&Property::RiseTimeS].value, Value::Number(1.5e-9));
//! ```
//!
//! [`CustomProperties`]: crate::schematic::CustomProperties

mod annotations;
mod net;
mod resolve;
mod text;
mod value;

pub use annotations::{Annotated, Annotations, Confidence, Fault, FaultKind, Meta, SourceKind};
pub use net::{Aggressor, Assumption, Endpoint, NetElectrical, Victim, net_electrical};
pub use resolve::{Chosen, Level, Origin, Resolved, Source, Target, resolve};
pub use value::{Band, EdgeBasis, MAX_BANDS, MAX_TEXT, Role, Value};

use serde::{Deserialize, Serialize};

/// The version of the keys and of the meaning of their values.
pub const VERSION: u32 = 1;
/// What every key of this version starts with.
pub const PREFIX: &str = "em.v1.";
/// What the keys of every version start with.
const FAMILY: &str = "em.v";
/// What the key of the evidence for a value ends with.
pub(crate) const META: &str = "__meta";

/// Whether a key of a design tool belongs to this contract, of any version. Keys such as `em.view` do not.
pub fn is_key(key: &str) -> bool {
    let version = key.strip_prefix(FAMILY);
    version.is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
}

/// A property of the contract. The serde form is its name without the prefix, such as `rise_time_s`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Property {
    /// Frequencies that the pin or net carries or emits.
    Spectrum,
    /// Frequencies that disturb it.
    SusceptibilitySpectrum,
    /// Switching, PWM or clock frequency. It says nothing about the edges.
    RepetitionFrequencyHz,
    /// Rise time, between the points of [`Property::EdgeTimeBasis`].
    RiseTimeS,
    /// Fall time, between the points of [`Property::EdgeTimeBasis`].
    FallTimeS,
    /// Between which points the edge times are measured.
    EdgeTimeBasis,
    /// Low level of the driver.
    VoltageLowV,
    /// High level of the driver.
    VoltageHighV,
    /// Voltage step, peak to peak.
    VoltageSwingV,
    /// Current step, peak to peak.
    CurrentSwingA,
    /// The supply that the part runs from.
    SupplyVoltageV,
    /// Several supplies, by their names.
    SupplyRailsV,
    /// Impedance of the driver. Not that of the track.
    SourceImpedanceOhm,
    /// Input or termination of the receiver.
    LoadImpedanceOhm,
    /// Capacitance of the input.
    InputCapacitanceF,
    /// Capacitance of the driver.
    OutputCapacitanceF,
    /// Highest voltage that the receiver surely reads as low.
    ReceiverVilMaxV,
    /// Lowest voltage that the receiver surely reads as high.
    ReceiverVihMinV,
    /// Greatest induced voltage that is allowed, as a magnitude and not peak to peak.
    AllowableNoiseV,
    /// Impedance that a single track should have.
    TargetImpedanceOhm,
    /// Impedance that a differential pair should have.
    TargetDiffImpedanceOhm,
    /// Configured mode of the part.
    OperatingMode,
    /// Configured drive strength.
    DriveSetting,
    /// Configured slew rate.
    SlewSetting,
    /// IBIS file.
    IbisFile,
    /// Component in the IBIS file.
    IbisComponent,
    /// Model in the IBIS file.
    IbisModel,
    /// Pin in the IBIS file.
    IbisPin,
    /// Whether it drives, receives or neither. Apart from the pin type that the tool checks connections with.
    Role,
    /// Weight as a source of coupling. 1 is usual, 0 leaves it out of the soft costs.
    Aggressiveness,
    /// Weight as a victim of coupling. 1 is usual, 0 leaves it out of the soft costs.
    Susceptibility,
    /// Weight in the order of routing. 1 is usual.
    RoutingPriority,
}

/// What values a property takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ValueKind {
    /// A finite number of any sign.
    Number,
    /// A finite number, zero or more.
    NotNegative,
    /// A finite number above zero.
    Positive,
    /// Text.
    Text,
    /// One of [`EdgeBasis`].
    EdgeBasis,
    /// One of [`Role`].
    Role,
    /// A list of [`Band`]s.
    Spectrum,
    /// Names with a finite number each.
    Rails,
}

impl Property {
    /// All of them, in the order of the contract.
    pub const ALL: [Self; 32] = [
        Self::Spectrum,
        Self::SusceptibilitySpectrum,
        Self::RepetitionFrequencyHz,
        Self::RiseTimeS,
        Self::FallTimeS,
        Self::EdgeTimeBasis,
        Self::VoltageLowV,
        Self::VoltageHighV,
        Self::VoltageSwingV,
        Self::CurrentSwingA,
        Self::SupplyVoltageV,
        Self::SupplyRailsV,
        Self::SourceImpedanceOhm,
        Self::LoadImpedanceOhm,
        Self::InputCapacitanceF,
        Self::OutputCapacitanceF,
        Self::ReceiverVilMaxV,
        Self::ReceiverVihMinV,
        Self::AllowableNoiseV,
        Self::TargetImpedanceOhm,
        Self::TargetDiffImpedanceOhm,
        Self::OperatingMode,
        Self::DriveSetting,
        Self::SlewSetting,
        Self::IbisFile,
        Self::IbisComponent,
        Self::IbisModel,
        Self::IbisPin,
        Self::Role,
        Self::Aggressiveness,
        Self::Susceptibility,
        Self::RoutingPriority,
    ];

    /// The name without the prefix, such as `rise_time_s`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Spectrum => "spectrum",
            Self::SusceptibilitySpectrum => "susceptibility_spectrum",
            Self::RepetitionFrequencyHz => "repetition_frequency_hz",
            Self::RiseTimeS => "rise_time_s",
            Self::FallTimeS => "fall_time_s",
            Self::EdgeTimeBasis => "edge_time_basis",
            Self::VoltageLowV => "voltage_low_v",
            Self::VoltageHighV => "voltage_high_v",
            Self::VoltageSwingV => "voltage_swing_v",
            Self::CurrentSwingA => "current_swing_a",
            Self::SupplyVoltageV => "supply_voltage_v",
            Self::SupplyRailsV => "supply_rails_v",
            Self::SourceImpedanceOhm => "source_impedance_ohm",
            Self::LoadImpedanceOhm => "load_impedance_ohm",
            Self::InputCapacitanceF => "input_capacitance_f",
            Self::OutputCapacitanceF => "output_capacitance_f",
            Self::ReceiverVilMaxV => "receiver_vil_max_v",
            Self::ReceiverVihMinV => "receiver_vih_min_v",
            Self::AllowableNoiseV => "allowable_noise_v",
            Self::TargetImpedanceOhm => "target_impedance_ohm",
            Self::TargetDiffImpedanceOhm => "target_diff_impedance_ohm",
            Self::OperatingMode => "operating_mode",
            Self::DriveSetting => "drive_setting",
            Self::SlewSetting => "slew_setting",
            Self::IbisFile => "ibis_file",
            Self::IbisComponent => "ibis_component",
            Self::IbisModel => "ibis_model",
            Self::IbisPin => "ibis_pin",
            Self::Role => "role",
            Self::Aggressiveness => "aggressiveness",
            Self::Susceptibility => "susceptibility",
            Self::RoutingPriority => "routing_priority",
        }
    }

    /// The key in the design tool, such as `em.v1.rise_time_s`.
    pub fn key(self) -> String {
        format!("{PREFIX}{}", self.name())
    }

    /// The key of the evidence for the value, such as `em.v1.rise_time_s__meta`.
    pub fn meta_key(self) -> String {
        format!("{PREFIX}{}{META}", self.name())
    }

    /// The property with this name. Names are case-sensitive.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The property with this key. Neither the key of evidence nor that of another version has one.
    pub fn from_key(key: &str) -> Option<Self> {
        key.strip_prefix(PREFIX).and_then(Self::from_name)
    }

    /// What values it takes.
    pub fn kind(self) -> ValueKind {
        match self {
            Self::Spectrum | Self::SusceptibilitySpectrum => ValueKind::Spectrum,
            Self::RepetitionFrequencyHz
            | Self::VoltageSwingV
            | Self::CurrentSwingA
            | Self::SourceImpedanceOhm
            | Self::InputCapacitanceF
            | Self::OutputCapacitanceF
            | Self::Aggressiveness
            | Self::Susceptibility
            | Self::RoutingPriority => ValueKind::NotNegative,
            Self::RiseTimeS
            | Self::FallTimeS
            | Self::LoadImpedanceOhm
            | Self::AllowableNoiseV
            | Self::TargetImpedanceOhm
            | Self::TargetDiffImpedanceOhm => ValueKind::Positive,
            Self::VoltageLowV
            | Self::VoltageHighV
            | Self::SupplyVoltageV
            | Self::ReceiverVilMaxV
            | Self::ReceiverVihMinV => ValueKind::Number,
            Self::SupplyRailsV => ValueKind::Rails,
            Self::EdgeTimeBasis => ValueKind::EdgeBasis,
            Self::Role => ValueKind::Role,
            Self::OperatingMode
            | Self::DriveSetting
            | Self::SlewSetting
            | Self::IbisFile
            | Self::IbisComponent
            | Self::IbisModel
            | Self::IbisPin => ValueKind::Text,
        }
    }

    /// The SI unit of a number, `None` for a plain one and for text.
    pub fn unit(self) -> Option<&'static str> {
        match self {
            Self::Spectrum | Self::SusceptibilitySpectrum | Self::RepetitionFrequencyHz => {
                Some("Hz")
            }
            Self::RiseTimeS | Self::FallTimeS => Some("s"),
            Self::VoltageLowV
            | Self::VoltageHighV
            | Self::VoltageSwingV
            | Self::SupplyVoltageV
            | Self::SupplyRailsV
            | Self::ReceiverVilMaxV
            | Self::ReceiverVihMinV
            | Self::AllowableNoiseV => Some("V"),
            Self::CurrentSwingA => Some("A"),
            Self::SourceImpedanceOhm
            | Self::LoadImpedanceOhm
            | Self::TargetImpedanceOhm
            | Self::TargetDiffImpedanceOhm => Some("Ω"),
            Self::InputCapacitanceF | Self::OutputCapacitanceF => Some("F"),
            Self::EdgeTimeBasis
            | Self::OperatingMode
            | Self::DriveSetting
            | Self::SlewSetting
            | Self::IbisFile
            | Self::IbisComponent
            | Self::IbisModel
            | Self::IbisPin
            | Self::Role
            | Self::Aggressiveness
            | Self::Susceptibility
            | Self::RoutingPriority => None,
        }
    }

    /// Whether it describes the whole part or how it is set up rather than the signal of a pin. Only these hold for the
    /// supply pins of a part when its symbol states them.
    pub fn of_part(self) -> bool {
        matches!(
            self,
            Self::SupplyVoltageV
                | Self::SupplyRailsV
                | Self::OperatingMode
                | Self::DriveSetting
                | Self::SlewSetting
                | Self::IbisFile
                | Self::IbisComponent
        )
    }

    /// Whether a label or directive may state it for a whole net. What belongs to one end of a net, such as the
    /// impedance of a driver, cannot be said for all of its pins at once.
    pub fn of_net(self) -> bool {
        matches!(
            self,
            Self::Spectrum
                | Self::SusceptibilitySpectrum
                | Self::RepetitionFrequencyHz
                | Self::AllowableNoiseV
                | Self::TargetImpedanceOhm
                | Self::TargetDiffImpedanceOhm
                | Self::OperatingMode
                | Self::Aggressiveness
                | Self::Susceptibility
                | Self::RoutingPriority
        )
    }
}

/// Properties that make an object a source of coupling.
pub(crate) const SOURCE: [Property; 8] = [
    Property::Spectrum,
    Property::RepetitionFrequencyHz,
    Property::RiseTimeS,
    Property::FallTimeS,
    Property::VoltageSwingV,
    Property::VoltageHighV,
    Property::CurrentSwingA,
    Property::SourceImpedanceOhm,
];
/// Properties that make an object a victim of it.
pub(crate) const LOAD: [Property; 6] = [
    Property::SusceptibilitySpectrum,
    Property::LoadImpedanceOhm,
    Property::InputCapacitanceF,
    Property::ReceiverVilMaxV,
    Property::ReceiverVihMinV,
    Property::AllowableNoiseV,
];

impl std::fmt::Display for Property {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
