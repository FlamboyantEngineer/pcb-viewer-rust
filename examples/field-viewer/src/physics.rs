//! Fields of simple things, computed from the laws of physics: a coil, a trace, capacitors, and one
//! small scene for each of Maxwell's equations. None of it needs a board or a file.
//!
//! [`electric`] and [`magnetic`] hold the physics, [`cases`] turns it into a [`lesson::Lesson`], and
//! [`stage`] shows that.

mod cases;
pub mod electric;
mod lesson;
pub mod magnetic;
mod solids;
pub mod stage;

/// One of the scenes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    /// A coil with a current.
    Coil,
    /// A single trace on a board with a current.
    Trace,
    /// A capacitor of two plates.
    Plates,
    /// Two long traces on a board as a capacitor.
    Traces,
    /// Gauss's law.
    Charge,
    /// Gauss's law for magnetism.
    Magnet,
    /// Faraday's law.
    Induction,
    /// The law of Ampère and Maxwell.
    Displacement,
    /// All of them together.
    Wave,
}

/// What a case says beside its picture.
#[derive(Debug, Clone, Copy)]
pub struct Text {
    /// Its name in the list and above the text.
    pub title: &'static str,
    /// The law it shows.
    pub law: &'static str,
    /// What there is to see.
    pub says: &'static str,
    /// How the numbers were found and what was left out.
    pub from: &'static str,
}

impl Case {
    /// Things, in the order of the list.
    pub const THINGS: [Self; 4] = [Self::Coil, Self::Trace, Self::Plates, Self::Traces];
    /// Maxwell's equations.
    pub const MAXWELL: [Self; 5] = [
        Self::Charge,
        Self::Magnet,
        Self::Induction,
        Self::Displacement,
        Self::Wave,
    ];

    /// Every case.
    pub fn all() -> impl Iterator<Item = Self> {
        Self::THINGS.into_iter().chain(Self::MAXWELL)
    }

    /// Its word in a [`State`](crate::State).
    pub fn key(self) -> &'static str {
        match self {
            Self::Coil => "coil",
            Self::Trace => "trace",
            Self::Plates => "plates",
            Self::Traces => "traces",
            Self::Charge => "charge",
            Self::Magnet => "magnet",
            Self::Induction => "induction",
            Self::Displacement => "displacement",
            Self::Wave => "wave",
        }
    }

    /// Whether its field changes with time.
    pub fn moves(self) -> bool {
        match self {
            Self::Induction | Self::Displacement | Self::Wave => true,
            Self::Coil
            | Self::Trace
            | Self::Plates
            | Self::Traces
            | Self::Charge
            | Self::Magnet => false,
        }
    }

    /// Yaw and pitch it is first seen from, degrees.
    pub fn seen_from(self) -> [f32; 2] {
        match self {
            Self::Coil => [-72.0, 20.0],
            Self::Trace | Self::Traces => [36.0, 34.0],
            Self::Plates => [-68.0, 14.0],
            Self::Charge => [-75.0, 18.0],
            Self::Magnet => [-70.0, 10.0],
            Self::Induction => [-60.0, 32.0],
            Self::Displacement => [-66.0, 16.0],
            Self::Wave => [-62.0, 24.0],
        }
    }

    /// What it says.
    pub fn text(self) -> Text {
        match self {
            Self::Coil => Text {
                title: "Coil with a current",
                law: "dB = μ₀ I dl × r / (4π r³)",
                says: "1 A flows through eight turns. Inside, the fields of all turns add up to a \
                       strong and nearly even field along the axis. Outside, the lines spread, \
                       turn around and come back in at the other end.",
                from: "The law of Biot and Savart, summed over the turns. The field of the two leads \
                       is left out.",
            },
            Self::Trace => Text {
                title: "Single trace on a board",
                law: "∮ B · dl = μ₀ I",
                says: "1 A flows along a trace 2 mm wide. The field circles the trace, strongest at \
                       its edges and weaker with distance. The laminate is not magnetic, so the \
                       field passes through the board as through air.",
                from: "The exact field of a thin, endless strip with an even current. The board is \
                       cut open at the coloured plane.",
            },
            Self::Plates => Text {
                title: "Two-plate capacitor",
                law: "C = Q / V",
                says: "100 V between two plates of 12 × 12 mm, 4 mm apart. Between the plates the \
                       field is nearly even. At the edges it is strongest and bulges out, which \
                       is why the capacitance is above that of the simple formula.",
                from: "The charge on 10 × 10 pieces of each plate, solved so that both have their \
                       voltage all over. In air, with no wires.",
            },
            Self::Traces => Text {
                title: "Two traces as a capacitor",
                law: "C = Q / V",
                says: "5 V between two traces 1 mm wide with a gap of 1 mm. The field jumps the gap \
                       and arches through the air and through the board. The laminate (εr 4.4) \
                       polarises, which weakens the field in it and raises the capacitance.",
                from: "The charge on the traces and on the faces of the board, solved in \
                       cross-section. The traces are long, so their ends are left out. The board \
                       is cut open at the coloured plane.",
            },
            Self::Charge => Text {
                title: "1. Gauss's law",
                law: "∮ E · dA = Q / ε₀",
                says: "Electric field lines start at positive charge. Red is where the field leaves \
                       a closed surface, blue is where it enters. The left sphere holds the charge, \
                       and what leaves it in total depends only on that charge, not on where it \
                       sits. The right sphere holds none: all that enters leaves again.",
                from: "A point charge of 10 pC in empty space. The totals are summed over the \
                       spheres.",
            },
            Self::Magnet => Text {
                title: "2. Gauss's law for magnetism",
                law: "∮ B · dA = 0",
                says: "There is no magnetic charge. The sphere holds the north pole of a bar magnet, \
                       yet as much field enters it from below, through the magnet, as leaves it all \
                       around. Every line is a closed loop.",
                from: "The exact field of an evenly magnetised bar. Lines that leave the picture \
                       close outside of it.",
            },
            Self::Induction => Text {
                title: "3. Faraday's law",
                law: "∮ E · dl = − dΦ/dt",
                says: "A magnetic field that changes makes an electric field that circles it. The \
                       field B points up and down in the round core. E is strongest when B passes \
                       through zero, where it changes fastest, and drives a current in the loop \
                       although B never touches the wire.",
                from: "A long core with an even field of 100 mT at 1 kHz. Slow enough to leave out \
                       waves.",
            },
            Self::Displacement => Text {
                title: "4. Ampère's law with Maxwell's term",
                law: "∮ B · dl = μ₀ (I + ε₀ dΦ/dt)",
                says: "A current charges a round capacitor. B circles the wire. No charge crosses \
                       the gap, yet B circles the gap just the same: there the changing electric \
                       field takes the place of the current.",
                from: "1 mA at 10 MHz, with an even field in the gap and none beside it.",
            },
            Self::Wave => Text {
                title: "5. All together: a wave",
                law: "∂E/∂x = ∂B/∂t,   ∂B/∂x = μ₀ε₀ ∂E/∂t",
                says: "A changing B makes E, and a changing E makes B. Far from any charge the two \
                       keep each other going and travel as a wave, at right angles to each other and \
                       to the way they go. Its speed 1/√(μ₀ε₀) is the speed of light.",
                from: "A flat wave of 100 V/m and 20 mm wavelength, which is 15 GHz. E points along \
                       z and B along y.",
            },
        }
    }
}
