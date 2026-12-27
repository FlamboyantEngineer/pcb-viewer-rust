//! What the panels, legends and rows of controls say.

use std::fmt;

use ecad_field::LoopMode;
use pcb_scene3d::contact::{Class, PairResult};

use crate::assembly::LengthUnit;
use crate::contact::describe;
use crate::field::vectors::VectorKind;
use crate::material::{Channel, Problem, RegionState};
use crate::section::LayerHeight;

/// What a [`ContactPanel`](crate::contact::ContactPanel) writes, beside the names of bodies.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ContactWord<'a> {
    /// In place of the list, when the filter leaves nothing of it.
    NonePasses,
    /// The same when all is checked and nothing was found.
    NoneNear,
    /// The same before anything is checked.
    NotStarted,
    /// In place of the details, when no pair is picked.
    PickOne,
    /// A button that brings the pair into view.
    Focus,
    /// A button that picks no pair.
    Clear,
    /// What a pair is, in its row and as a switch of the filter.
    Class(Class),
    /// The result of a pair after its class. [`describe`] has it in English.
    Result(&'a PairResult, LengthUnit),
    /// The name of the filter by a body.
    Body,
    /// The choice of all bodies there.
    AnyBody,
    /// The name of a field.
    LargestGap,
    /// The name of a field.
    LeastOverlap,
    /// Why a picked pair has no result: it comes later.
    NotYet,
    /// The same: the body with this name is not there.
    NotInAssembly(&'a str),
    /// The body with this name was not checked, and why: the words of whoever made its geometry.
    Unchecked(&'a str, &'a str),
    /// Why a picked pair has no result: the host has left it out.
    LeftOut,
    /// The same: the boxes around the bodies are apart.
    NotNear,
    /// How many areas a pair touches in.
    Areas(usize),
    /// How many lines.
    Lines(usize),
    /// How many points.
    Points(usize),
    /// Below a pair whose class may be another one.
    Approximated,
    /// How many pairs are to be checked.
    Pending(usize),
    /// The heading of the bodies that are not or not fully checked, before how many they are.
    Bodies,
    /// How many of them have no geometry.
    WithoutGeometry(usize),
    /// How many of them are not closed.
    NotClosed(usize),
    /// The body with this name has as many open edges.
    OpenEdges(&'a str, usize),
}

impl fmt::Display for ContactWord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::NonePasses => "No pair passes the filter.",
            Self::NoneNear => "No bodies come near each other.",
            Self::NotStarted => "Nothing is checked yet.",
            Self::PickOne => "Pick a pair to see it in the scene.",
            Self::Focus => "Focus",
            Self::Clear => "Clear",
            Self::Class(class) => return class.fmt(f),
            Self::Result(pair, unit) => return f.write_str(&describe(pair, unit)),
            Self::Body => "Body",
            Self::AnyBody => "Any",
            Self::LargestGap => "Largest gap",
            Self::LeastOverlap => "Least overlap",
            Self::NotYet => "This pair is not checked yet.",
            Self::NotInAssembly(name) => return write!(f, "{name} is not in the assembly."),
            Self::Unchecked(name, why) => return write!(f, "{name} was not checked: {why}"),
            Self::LeftOut => "This pair is left out of the check.",
            Self::NotNear => "The picked bodies are not near each other.",
            Self::Areas(count) => return write!(f, "areas: {count}"),
            Self::Lines(count) => return write!(f, "lines: {count}"),
            Self::Points(count) => return write!(f, "points: {count}"),
            Self::Approximated => {
                "Round surfaces are approximated by triangles: the class may differ."
            }
            Self::Pending(count) => return write!(f, "{count} pairs not checked yet"),
            Self::Bodies => "Bodies",
            Self::WithoutGeometry(count) => return write!(f, "{count} without geometry"),
            Self::NotClosed(count) => return write!(f, "{count} not closed"),
            Self::OpenEdges(name, count) => {
                return write!(f, "{name} is not closed ({count} open edges)");
            }
        })
    }
}

/// What [`material_legend`](crate::material_legend) writes, beside the names that the map and the scene have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaterialWord<'a> {
    /// A switch.
    ColorByMaterial,
    /// A switch.
    OwnColors,
    /// The heading of the regions without a material.
    Missing,
    /// The heading of the regions whose material is in dispute.
    Conflicting,
    /// The heading of the regions whose material is for another geometry or revision.
    Stale,
    /// After the name of a region or of an interface.
    State(RegionState),
    /// How many regions of a group have an estimated material, after how many it has.
    Estimated(usize),
    /// The box that isolates the group with this name.
    Isolate(&'a str),
    /// Before how the regions beside an isolated group are shown.
    Others,
    /// One way to show them.
    SeeThrough,
    /// The other one.
    Hidden,
    /// A switch.
    ShowInterfaces,
    /// Before what the colours of interfaces are of.
    ColorBy,
    /// What they are of.
    Channel(Channel),
    /// The heading of the problems, with how many there are.
    DoesNotFit(usize),
    /// A problem, after the name of what has it.
    Problem(&'a Problem),
    /// How many problems are not listed.
    More(usize),
}

impl fmt::Display for MaterialWord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::ColorByMaterial => "Color by material",
            Self::OwnColors => "Use the materials' own colors",
            Self::Missing => "No material",
            Self::Conflicting => "Conflicting",
            Self::Stale => "Out of date",
            Self::State(state) => match state {
                RegionState::Assigned => "assigned",
                RegionState::Estimated => "estimated",
                RegionState::Missing => "no material",
                RegionState::Conflicting => "conflicting",
                _ => "out of date",
            },
            Self::Estimated(count) => return write!(f, "{count} estimated"),
            Self::Isolate(name) => return write!(f, "Isolate {name}"),
            Self::Others => "Others:",
            Self::SeeThrough => "see-through",
            Self::Hidden => "hidden",
            Self::ShowInterfaces => "Show interfaces",
            Self::ColorBy => "Color by:",
            Self::Channel(Channel::Electrical) => "electrical",
            Self::Channel(Channel::Thermal) => "thermal",
            Self::DoesNotFit(count) => return write!(f, "Does not fit the scene ({count})"),
            Self::Problem(problem) => return problem.fmt(f),
            Self::More(count) => return write!(f, "{count} more"),
        })
    }
}

/// What the legends, lists and plots of fields write, beside the names and units of the fields. Why there is no
/// value is in [`SceneWord::NoValue`](crate::SceneWord::NoValue).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldWord<'a> {
    /// Beside the colour of values above the scale.
    Above,
    /// Beside the colour of values below it.
    Below,
    /// Beside the sign of values that a logarithmic scale does not have, and in a plot in their place.
    NotPositive,
    /// In place of the list of gaps, when there is none.
    NoGap,
    /// After why values are missing.
    Gap {
        /// How many samples have none.
        samples: usize,
        /// The name of the surface that they are on.
        on: &'a str,
        /// The middle of them, with its unit.
        at: &'a str,
    },
    /// How many gaps are not listed.
    SmallerGaps(usize),
    /// The frame with this name, after the name of a field.
    Frame(&'a str),
    /// Below a plot, the unit of its distances.
    AlongLine(LengthUnit),
    /// In place of a plot.
    NothingAlongLine,
    /// A place of a plot.
    At {
        /// The value, or why there is none.
        value: &'a str,
        /// The distance from the start of the line, with its unit.
        distance: &'a str,
    },
    /// What a layer of arrows or lines is.
    Vectors(VectorKind),
    /// The frame that its arrows or lines are of.
    Snapshot(&'a str),
    /// The same after the name of a field.
    SnapshotOf {
        /// The name of the field.
        field: &'a str,
        /// The name of the frame.
        frame: &'a str,
    },
}

impl fmt::Display for FieldWord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::Above => "above",
            Self::Below => "below",
            Self::NotPositive => "zero or less",
            Self::NoGap => "Every sample has a value.",
            Self::Gap { samples, on, at } => return write!(f, "{samples} samples on {on} at {at}"),
            Self::SmallerGaps(count) => return write!(f, "and {count} smaller ones"),
            Self::Frame(name) => return write!(f, "frame {name}"),
            Self::AlongLine(unit) => return write!(f, "{} along the line", unit.symbol()),
            Self::NothingAlongLine => "No value along this line",
            Self::At { value, distance } => return write!(f, "{value} at {distance}"),
            Self::Vectors(kind) => kind.label(),
            Self::Snapshot(frame) => return write!(f, "Snapshot {frame}"),
            Self::SnapshotOf { field, frame } => return write!(f, "{field}, snapshot {frame}"),
        })
    }
}

/// What the form of a generator says beside the labels of its parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormWord<'a> {
    /// The section of the parameters without a group.
    Values,
    /// The card of the parameters that few need.
    More,
    /// The button for one more row, such as a layer.
    Add(&'a str),
    /// The button that moves this row before the one above it.
    MoveUp(&'a str),
    /// The button that takes this row away.
    Remove(&'a str),
    /// In the summary of a row: its text with this label is empty.
    Without(&'a str),
}

impl fmt::Display for FormWord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Values => f.write_str("Values"),
            Self::More => f.write_str("More"),
            Self::Add(row) => write!(f, "Add {row}"),
            Self::MoveUp(row) => write!(f, "Move {row} up"),
            Self::Remove(row) => write!(f, "Remove {row}"),
            Self::Without(label) => write!(f, "no {}", label.to_lowercase()),
        }
    }
}

/// What the controls of a sequence of frames write, and a view while a frame is on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlayWord<'a> {
    /// What a button does.
    FrameBack,
    /// What a button does.
    FrameOn,
    /// A button.
    Play,
    /// The same button while it plays.
    Pause,
    /// What a list is for.
    Speed,
    /// What follows the last frame.
    Loop(LoopMode),
    /// The name of a frame with every digit, and how many frames there are.
    FrameOf(&'a str, usize),
    /// In a view whose frame is on its way.
    Loading,
    /// In a view whose frame could not be loaded.
    NotAvailable,
}

impl fmt::Display for PlayWord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::FrameBack => "One frame back",
            Self::FrameOn => "One frame on",
            Self::Play => "Play",
            Self::Pause => "Pause",
            Self::Speed => "Speed",
            Self::Loop(LoopMode::Once) => "Once",
            Self::Loop(LoopMode::Repeat) => "Repeat",
            Self::Loop(LoopMode::Bounce) => "Back and forth",
            Self::FrameOf(name, count) => return write!(f, "{name}, of {count} frames"),
            Self::Loading => "Loading",
            Self::NotAvailable => "Not available",
        })
    }
}

/// What [`section_controls`](crate::section_controls) writes, beside the names of axes and planes.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum SectionWord<'a> {
    /// The choice of a plane that lies along no two axes.
    Tilted,
    /// What a field is for.
    Tilt,
    /// What a field is for.
    Turn,
    /// How the place of the plane is changed.
    AboutPlace,
    /// The menu of heights in a board.
    Layer,
    /// An entry there.
    Height(&'a LayerHeight),
    /// A button.
    Flip,
    /// What it does.
    AboutFlip,
    /// A button.
    Reset,
}

impl fmt::Display for SectionWord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::Tilted => "Tilted",
            Self::Tilt => "Angle between the normal and Z",
            Self::Turn => "Direction the normal leans to",
            Self::AboutPlace => "Drag, or click to type a place",
            Self::Layer => "Layer",
            Self::Height(height) => return height.fmt(f),
            Self::Flip => "Flip",
            Self::AboutFlip => "Seen from the other side",
            Self::Reset => "Reset",
        })
    }
}

macro_rules! view_words {
    ($($word:ident => $variant:ident),*) => {$(
        impl<'a> From<$word<'a>> for super::ViewWord<'a> {
            fn from(word: $word<'a>) -> Self {
                Self::$variant(word)
            }
        }
    )*};
}

view_words!(
    ContactWord => Contact,
    MaterialWord => Material,
    FieldWord => Field,
    FormWord => Form,
    PlayWord => Play,
    SectionWord => Section
);
