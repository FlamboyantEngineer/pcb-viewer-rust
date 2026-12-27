//! The colours, sizes and words of what the view draws over the scene: the cube, handles, picks and dimensions.

use std::borrow::Cow;
use std::fmt;

use ecad_field::Validity;
use egui::Color32;

use super::Axis;
use super::look::SELECTED;
use crate::field::pins::reason;
use crate::material::Link;
use crate::measure::RoundKind;

/// How the tools of a [`Scene3dView`](super::Scene3dView) look: what is drawn over the scene for turning,
/// moving, aligning and measuring. Start from the default, which is for a dark background, or from
/// [`Self::light`]:
///
/// ```
/// # use ecad_egui::{Scene3dData, Scene3dLook, Scene3dView};
/// # let mut view = Scene3dView::new(Scene3dData::default().into());
/// view.background = egui::Color32::WHITE;
/// view.look = Scene3dLook::light();
/// view.look.accent = egui::Color32::from_rgb(0x9d, 0x17, 0x4d);
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy)]
pub struct Scene3dLook {
    /// X, Y and Z, beside the view cube and on the handles of an instance.
    pub axes: [Color32; 3],
    /// The frame and the handles of a plane, and the box and the tint of the selected instance.
    pub accent: Color32,
    /// The components that the host has selected ([`Scene3dView::show`](super::Scene3dView::show)). They glow a
    /// little in it, so they are seen in the shade too.
    pub selected: Color32,
    /// The handle of an instance that is under the pointer or in the hand.
    pub hot: Color32,
    /// The source of an alignment.
    pub source: Color32,
    /// The target of an alignment.
    pub target: Color32,
    /// What a click would pick, and the dimension it would make.
    pub hovered: Color32,
    /// What was picked to measure.
    pub picked: Color32,
    /// The lines of a dimension.
    pub dimension: Color32,
    /// Text on [`Self::ground`], and the handle of a plane that is under the pointer or in the hand.
    pub ink: Color32,
    /// What lies under texts and lines to set them off from the scene. The painters make it see-through.
    pub ground: Color32,
    /// Size of the text of a dimension, in points: 13 at first. How far a drag has gone is one point larger
    /// and the text of an interface two points smaller.
    pub text_size: f32,
    /// The size of the handles, with 1 as at first. The arrows of an instance are then 92 points long, or
    /// less in a small view.
    pub handle_scale: f32,
    /// What the view writes for a [`SceneWord`]. English at first. A host with another language writes
    ///
    /// ```
    /// # use ecad_egui::scene3d::SceneWord;
    /// # use std::borrow::Cow;
    /// fn german(word: SceneWord) -> Cow<'static, str> {
    ///     match word {
    ///         SceneWord::Pending => "wird berechnet".into(),
    ///         SceneWord::Touching => "berührt oder schneidet".into(),
    ///         other => other.to_string().into(),
    ///     }
    /// }
    /// ```
    ///
    /// The names of the sides of the cube are in [`ViewCube::names`](super::ViewCube::names).
    pub translate: fn(SceneWord) -> Cow<'static, str>,
}

impl Default for Scene3dLook {
    /// For a dark background, such as that of a new view. The axes can be read on a light one too.
    fn default() -> Self {
        Self {
            axes: [
                Color32::from_rgb(0xe5, 0x48, 0x4d),
                Color32::from_rgb(0x30, 0xa4, 0x6c),
                Color32::from_rgb(0x3e, 0x7b, 0xfa),
            ],
            accent: Color32::from_rgb(0x4d, 0xc3, 0xff),
            selected: SELECTED,
            hot: Color32::from_rgb(0xff, 0xe0, 0x4d),
            source: Color32::from_rgb(0x36, 0xd6, 0xe7),
            target: Color32::from_rgb(0xff, 0x9f, 0x43),
            hovered: Color32::from_rgb(0xff, 0xf0, 0x8a),
            picked: Color32::from_rgb(0x36, 0xd6, 0xe7),
            dimension: Color32::from_rgb(0xff, 0xd1, 0x66),
            ink: Color32::WHITE,
            ground: Color32::BLACK,
            text_size: 13.0,
            handle_scale: 1.0,
            translate: english,
        }
    }
}

impl Scene3dLook {
    /// For a light background: darker colours with a light ground. The background itself is
    /// [`Scene3dView::background`](super::Scene3dView::background).
    #[must_use]
    pub fn light() -> Self {
        Self {
            axes: [
                Color32::from_rgb(0xcd, 0x2b, 0x31),
                Color32::from_rgb(0x18, 0x79, 0x4e),
                Color32::from_rgb(0x2b, 0x5c, 0xd6),
            ],
            accent: Color32::from_rgb(0x00, 0x74, 0xb0),
            hot: Color32::from_rgb(0xb4, 0x53, 0x09),
            source: Color32::from_rgb(0x0e, 0x74, 0x90),
            target: Color32::from_rgb(0xc2, 0x41, 0x0c),
            hovered: Color32::from_rgb(0x7c, 0x3a, 0xed),
            picked: Color32::from_rgb(0x0e, 0x74, 0x90),
            dimension: Color32::from_rgb(0x8a, 0x5a, 0x00),
            ink: Color32::from_rgb(0x1b, 0x1e, 0x24),
            ground: Color32::WHITE,
            ..Self::default()
        }
    }

    pub(super) fn axis(&self, axis: Axis) -> Color32 {
        self.axes[axis.index()]
    }

    /// The ground as opaque as `alpha` says.
    pub(crate) fn under(&self, alpha: u8) -> Color32 {
        self.ground.gamma_multiply(f32::from(alpha) / 255.0)
    }

    pub(super) fn plate(&self) -> [Color32; 2] {
        [self.ink, self.under(190)]
    }

    pub(crate) fn word(&self, word: SceneWord) -> Cow<'static, str> {
        (self.translate)(word)
    }

    pub(super) fn link(&self, link: &Link) -> Cow<'static, str> {
        match SceneWord::of(link) {
            Some(word) => self.word(word),
            None => link.to_string().into(),
        }
    }
}

/// Words that the view writes over the scene. [`Display`](fmt::Display) has them in English, and
/// [`Scene3dLook::translate`] puts others in their place.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SceneWord {
    /// In place of a value that takes longer than a frame.
    Pending,
    /// Before the last value of a dimension while the one of now is pending.
    Earlier,
    /// Below a clearance between what touches or crosses.
    Touching,
    /// After the length by which two bodies overlap.
    Thick,
    /// Before a length from the middle of what is round.
    Round(RoundKind),
    /// At a pin where there is no field.
    NoField,
    /// At a pin whose field has no value there.
    NoValue(Validity),
    /// Before how current passes an interface.
    Electrical,
    /// Before how heat passes an interface.
    Thermal,
    /// [`Link::Bonded`].
    Bonded,
    /// [`Link::Isolated`].
    Isolated,
    /// [`Link::Unresolved`].
    Unresolved,
    /// In the title of a section, between where its plane is and the side it is seen from.
    SeenFrom,
    /// There, between how far from the origin a tilted plane is and the direction of that.
    AlongDirection,
    /// In place of the scene where it cannot be drawn ([`Scene3dView::unavailable`](super::Scene3dView::unavailable)).
    NotDrawn,
}

impl SceneWord {
    /// The word for a link that has no number.
    pub(crate) fn of(link: &Link) -> Option<Self> {
        match link {
            Link::Bonded => Some(Self::Bonded),
            Link::Isolated => Some(Self::Isolated),
            Link::Unresolved => Some(Self::Unresolved),
            _ => None,
        }
    }

    fn english(self) -> &'static str {
        match self {
            Self::Pending => "being worked out",
            Self::Earlier => "was",
            Self::Touching => "touching or crossing",
            Self::Thick => "thick",
            Self::Round(kind) => kind.text(),
            Self::NoField => "no field here",
            Self::NoValue(why) => reason(why),
            Self::Electrical => "Electrical",
            Self::Thermal => "Thermal",
            Self::Bonded => "bonded",
            Self::Isolated => "isolated",
            Self::Unresolved => "unresolved",
            Self::SeenFrom => "seen from",
            Self::AlongDirection => "along",
            Self::NotDrawn => "3D is not drawn here: it needs OpenGL 3.1 or WebGL 2",
        }
    }
}

impl fmt::Display for SceneWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.english())
    }
}

pub(crate) fn english(word: SceneWord) -> Cow<'static, str> {
    word.english().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How well one colour is read on another, from 1 to 21, as WCAG 2 defines it.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let [r, g, b, _] = egui::Rgba::from(c).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    /// PV-V3D-4.16
    #[test]
    fn both_looks_are_read_on_their_background() {
        let dark = Color32::from_rgb(0x1b, 0x1e, 0x24);
        for (look, back) in [
            (Scene3dLook::default(), dark),
            (Scene3dLook::light(), Color32::WHITE),
        ] {
            let own = [
                look.accent,
                look.hot,
                look.source,
                look.target,
                look.hovered,
                look.picked,
                look.dimension,
            ];
            for color in look.axes.into_iter().chain(own) {
                assert!(contrast(color, back) >= 3.0, "{color:?} on {back:?}");
            }
            // The letters on the arrows and the text on its plate.
            for axis in look.axes {
                assert!(contrast(look.ground, axis) >= 4.5, "{axis:?}");
            }
            assert!(contrast(look.ink, look.ground) >= 7.0);
        }
        for axis in Scene3dLook::default().axes {
            assert!(contrast(axis, Color32::WHITE) >= 3.0, "{axis:?} on white");
        }
    }

    /// PV-V3D-4.17
    #[test]
    fn a_link_is_told_in_the_words_of_the_host() {
        let mut look = Scene3dLook::default();
        let against = Link::Resistance {
            value: 0.5,
            unit: "K/W".into(),
        };
        for link in [
            Link::Bonded,
            Link::Isolated,
            Link::Unresolved,
            against.clone(),
        ] {
            assert_eq!(look.link(&link), link.to_string());
        }
        look.translate = |word| format!("<{word}>").into();
        assert_eq!(look.link(&Link::Bonded), "<bonded>");
        assert_eq!(look.link(&against), "0.5 K/W");
    }
}
