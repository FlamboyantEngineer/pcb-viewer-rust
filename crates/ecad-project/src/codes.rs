//! The codes of [`Check`](crate::Check)s that project analysis finds itself. A diagnostic of the reader keeps its own.

/// A variant was asked for that the design does not have: the answers are those of the design as drawn.
pub const UNKNOWN_VARIANT: &str = "UNKNOWN_VARIANT";
/// Symbols with one designator differ in library id or value, or several footprints use it.
pub const AMBIGUOUS_REFERENCE: &str = "AMBIGUOUS_REFERENCE";
/// One unit of a part is placed twice.
pub const DUPLICATE_REFERENCE: &str = "DUPLICATE_REFERENCE";
/// A bus has too many members, and some are not connected.
pub const BUS_MEMBER_LIMIT: &str = "BUS_MEMBER_LIMIT";
/// Sheet paths are too long for the net names.
pub const SHEET_PATH_LIMIT: &str = "SHEET_PATH_LIMIT";
/// Schematic and board give different values.
pub const VALUE_MISMATCH: &str = "VALUE_MISMATCH";
/// Schematic and board give different footprints. Libraries and upper and lower case do not count.
pub const FOOTPRINT_MISMATCH: &str = "FOOTPRINT_MISMATCH";
/// Only the schematic or only the board marks a part as not populated or as excluded from the bill of materials.
pub const ASSEMBLY_MISMATCH: &str = "ASSEMBLY_MISMATCH";
/// The pins of a schematic net are on several board nets.
pub const NET_SPLIT: &str = "NET_SPLIT";
/// The pins of a board net are on several schematic nets.
pub const NET_JOINED: &str = "NET_JOINED";
/// A part is only in the schematic or only on the board.
pub const UNMATCHED_REFERENCE: &str = "UNMATCHED_REFERENCE";
