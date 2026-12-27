//! Why a picture or a check was refused.

use std::fmt;

/// The kinds of [`Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ErrorCode {
    /// A value of the request cannot be used.
    InvalidRequest,
    /// A capture without images.
    NoImages,
    /// More pictures than [`Limits::images`](crate::Limits::images).
    TooManyImages,
    /// The board has no such net.
    UnknownNet,
    /// The board has no such layer.
    UnknownLayer,
    /// The board has no such part.
    UnknownComponent,
    /// A return path without signal nets.
    NoNets,
    /// A frame that cannot be drawn on ([`Frame::is_valid`](crate::Frame::is_valid)).
    InvalidFrame,
    /// A window without an area.
    EmptyWindow,
    /// A scale that is not positive.
    InvalidScale,
    /// More pixels than one side, one picture or one request may have.
    ImageTooLarge,
    /// The board has no outline that encloses an area.
    NoOutline,
    /// A coupling distance of too many pixels.
    DistanceTooLarge,
    /// A picture could not be painted or written.
    RenderFailed,
    /// Text that is no SVG document.
    InvalidSvg,
}

impl ErrorCode {
    /// The code as text, which stays the same: `too_many_images`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::NoImages => "no_images",
            Self::TooManyImages => "too_many_images",
            Self::UnknownNet => "unknown_net",
            Self::UnknownLayer => "unknown_layer",
            Self::UnknownComponent => "unknown_component",
            Self::NoNets => "no_nets",
            Self::InvalidFrame => "invalid_frame",
            Self::EmptyWindow => "empty_window",
            Self::InvalidScale => "invalid_scale",
            Self::ImageTooLarge => "image_too_large",
            Self::NoOutline => "no_outline",
            Self::DistanceTooLarge => "distance_too_large",
            Self::RenderFailed => "render_failed",
            Self::InvalidSvg => "invalid_svg",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<&str> for ErrorCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// Why a capture or check could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct Error {
    /// What kind of error.
    pub code: ErrorCode,
    /// What is wrong, as a sentence that names no field.
    pub message: String,
    /// The input at fault, by its path in the JSON form of the request: `searchMm`,
    /// `frame.pxPerMm`, `images[2].nets`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub field: Option<String>,
    /// The name or index that the board does not have.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub given: Option<String>,
}

impl Error {
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: None,
            given: None,
        }
    }

    /// A value that cannot be used.
    pub(crate) fn invalid(field: &str, message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, message).at(field)
    }

    /// A net, layer or part that the board does not have.
    pub(crate) fn unknown(
        code: ErrorCode,
        what: &str,
        field: &str,
        given: impl fmt::Display,
    ) -> Self {
        Self {
            given: Some(given.to_string()),
            ..Self::new(code, format!("The board has no {what} {given}")).at(field)
        }
    }

    /// With the input at fault.
    pub(crate) fn at(mut self, field: &str) -> Self {
        self.field = Some(field.to_owned());
        self
    }

    /// With its input as a part of `outer`, such as `frame.` or `images[0].`.
    pub(crate) fn within(mut self, outer: &str) -> Self {
        self.field = self.field.map(|f| format!("{outer}{f}"));
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        match &self.field {
            Some(field) => write!(f, " ({field})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for Error {}
