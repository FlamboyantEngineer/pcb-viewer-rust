//! Mouse navigation shared by the 2D and the 3D view: the schemes, what each button and the
//! wheel do in them, and the texts that name those gestures.
//!
//! [`NavigationScheme::drag`] and [`NavigationScheme::wheel`] are the only table. The views act
//! on it and [`NavigationScheme::bindings`] reads the legend from it, so a legend cannot name a
//! gesture that a view does not have.

use egui::{
    Event, EventFilter, InputState, Key, Modifiers, PointerButton, Pos2, Response, Vec2, vec2,
};

/// How the pointer pans, zooms, turns and selects. A host picks one per view
/// ([`DrawingView::navigation`](crate::DrawingView::navigation),
/// [`Scene3dView::navigation`](crate::Scene3dView::navigation)).
///
/// With the feature `serde` a scheme is saved as its [`id`](Self::id); an unknown one reads as
/// the default, so that one new name does not make a host drop all its settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "String", into = "String"))]
#[non_exhaustive]
pub enum NavigationScheme {
    /// Wheel zooms. In 2D any drag pans and a Shift-drag selects a box; in 3D a left drag turns
    /// and the other buttons pan.
    #[default]
    Default,
    /// Like `KiCad`: wheel zooms, middle drag pans, left drag selects a box or turns the board.
    KiCad,
    /// Like Altium: right drag pans, Ctrl+wheel zooms, wheel scrolls, left drag selects a box.
    Altium,
    /// Like `SolidWorks`: middle drag turns, with Ctrl it pans and with Shift it zooms.
    SolidWorks,
    /// Like Fusion: middle drag pans and with Shift it turns.
    Fusion,
}

/// The kind of view a gesture is made in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewKind {
    /// A 2D view of a board or a sheet.
    Drawing,
    /// A 3D view.
    Scene,
}

/// What a gesture does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Motion {
    /// Moves the picture with the pointer.
    Pan,
    /// Zooms: up is closer.
    Zoom,
    /// Turns the 3D camera.
    Orbit,
    /// Draws a selection box in a 2D view.
    Select,
}

/// What the wheel does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WheelMotion {
    /// Zooms.
    Zoom,
    /// Scrolls up and down, and sideways on a device that has both.
    Pan,
    /// Scrolls sideways.
    Sideways,
    /// Scrolls up and down.
    UpAndDown,
}

/// One line of a navigation legend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// What it does.
    pub motion: Motion,
    /// How it is done, such as `Shift+Right drag`.
    pub gesture: String,
}

impl Motion {
    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            Motion::Pan => "Pan",
            Motion::Zoom => "Zoom",
            Motion::Orbit => "Orbit",
            Motion::Select => "Select",
        }
    }
}

impl From<String> for NavigationScheme {
    fn from(id: String) -> Self {
        Self::from_id(&id).unwrap_or_default()
    }
}

impl From<NavigationScheme> for String {
    fn from(scheme: NavigationScheme) -> Self {
        scheme.id().to_owned()
    }
}

impl NavigationScheme {
    /// Every scheme, in menu order.
    pub const ALL: [NavigationScheme; 5] = [
        NavigationScheme::Default,
        NavigationScheme::Altium,
        NavigationScheme::KiCad,
        NavigationScheme::SolidWorks,
        NavigationScheme::Fusion,
    ];

    /// The name a scheme is saved under.
    pub fn id(self) -> &'static str {
        match self {
            NavigationScheme::Default => "default",
            NavigationScheme::KiCad => "kicad",
            NavigationScheme::Altium => "altium",
            NavigationScheme::SolidWorks => "solidworks",
            NavigationScheme::Fusion => "fusion",
        }
    }

    /// The scheme saved under `id`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            NavigationScheme::Default => "Default",
            NavigationScheme::KiCad => "KiCad",
            NavigationScheme::Altium => "Altium",
            NavigationScheme::SolidWorks => "SolidWorks",
            NavigationScheme::Fusion => "Fusion",
        }
    }

    /// One-line help text for a 2D view. [`Self::bindings`] gives it for either kind of view.
    pub fn help(self) -> &'static str {
        match self {
            NavigationScheme::Default => {
                "Wheel zoom · Left drag or Middle drag pan · Shift+Left drag select · Home fit"
            }
            NavigationScheme::KiCad | NavigationScheme::SolidWorks | NavigationScheme::Fusion => {
                "Wheel zoom · Middle drag pan · Left drag select · Home fit"
            }
            NavigationScheme::Altium => {
                "Ctrl+Wheel zoom · Wheel scroll · Right drag pan · Left drag select · Home fit"
            }
        }
    }

    /// What a drag with `button` does. Ctrl and Cmd count as one modifier and win over Shift.
    /// `None` for a drag that the scheme leaves alone.
    pub fn drag(self, kind: ViewKind, button: PointerButton, m: Modifiers) -> Option<Motion> {
        use Motion::{Orbit, Pan, Select, Zoom};
        use NavigationScheme::{Altium, Default, Fusion, KiCad, SolidWorks};
        use PointerButton::{Extra1, Extra2, Middle, Primary, Secondary};
        use ViewKind::{Drawing, Scene};
        let ctrl = m.ctrl || m.command;
        let shift = m.shift && !ctrl;
        match button {
            Primary => match (self, kind) {
                (Default, Drawing) if m.shift => Some(Select),
                (Default, Drawing) => Some(Pan),
                (_, Drawing) => Some(Select),
                (Default, Scene) if m.shift => Some(Pan),
                (Default | KiCad, Scene) => Some(Orbit),
                (_, Scene) => None,
            },
            Middle => Some(match (self, kind) {
                (Altium, _) => Zoom,
                (SolidWorks, _) if shift => Zoom,
                (SolidWorks, Scene) if !ctrl => Orbit,
                (Fusion, Scene) if shift => Orbit,
                (Default, Scene) if ctrl || shift => Orbit,
                _ => Pan,
            }),
            Secondary => match (self, kind) {
                (Altium, _) if ctrl => Some(Zoom),
                (Altium, Scene) if shift => Some(Orbit),
                (Default | Altium, _) | (KiCad, Drawing) => Some(Pan),
                _ => None,
            },
            Extra1 | Extra2 => None,
        }
    }

    /// What the wheel does. A pinch always zooms.
    pub fn wheel(self, kind: ViewKind, m: Modifiers) -> WheelMotion {
        use NavigationScheme::{Altium, KiCad};
        let ctrl = m.ctrl || m.command;
        let shift = m.shift && !ctrl;
        match (self, kind) {
            (Altium, _) if ctrl => WheelMotion::Zoom,
            (Altium, _) if shift => WheelMotion::Sideways,
            (Altium, _) => WheelMotion::Pan,
            (KiCad, _) if ctrl => WheelMotion::Sideways,
            (KiCad, _) if shift => WheelMotion::UpAndDown,
            (_, ViewKind::Drawing) if shift => WheelMotion::Sideways,
            _ => WheelMotion::Zoom,
        }
    }

    /// The gestures to name in a legend, one for each thing the pointer can do in such a view.
    pub fn bindings(self, kind: ViewKind) -> Vec<Binding> {
        [Motion::Pan, Motion::Zoom, Motion::Orbit, Motion::Select]
            .into_iter()
            .filter_map(|motion| {
                let gesture = self.gesture(kind, motion)?;
                Some(Binding { motion, gesture })
            })
            .collect()
    }

    /// The simplest gesture for `motion`: with the fewest modifiers, and the wheel for a zoom.
    fn gesture(self, kind: ViewKind, motion: Motion) -> Option<String> {
        const KEYS: [(&str, Modifiers); 3] = [
            ("", Modifiers::NONE),
            ("Shift+", Modifiers::SHIFT),
            ("Ctrl+", Modifiers::CTRL),
        ];
        const BUTTONS: [(&str, PointerButton); 3] = [
            ("Left", PointerButton::Primary),
            ("Middle", PointerButton::Middle),
            ("Right", PointerButton::Secondary),
        ];
        if motion == Motion::Zoom
            && let Some((key, _)) = KEYS
                .iter()
                .find(|(_, m)| self.wheel(kind, *m) == WheelMotion::Zoom)
        {
            return Some(format!("{key}Wheel"));
        }
        KEYS.iter().find_map(|(key, m)| {
            let (button, _) = BUTTONS
                .iter()
                .find(|(_, b)| self.drag(kind, *b, *m) == Some(motion))?;
            Some(format!("{key}{button} drag"))
        })
    }
}

/// Where a button was let go in this frame, each time that it was. The pointer can be elsewhere at the end of
/// it: in a slow frame the hand is on its way to the next thing.
pub(crate) fn releases(input: &InputState, of: PointerButton) -> impl Iterator<Item = Pos2> {
    input.events.iter().filter_map(move |event| match event {
        Event::PointerButton {
            pos,
            button,
            pressed: false,
            ..
        } if *button == of => Some(*pos),
        _ => None,
    })
}

/// Where the button of a click on `response` was let go. The pointer may be elsewhere since.
pub(crate) fn let_go_at(response: &Response, button: PointerButton) -> Option<Pos2> {
    let at = response.ctx.input(|i| releases(i, button).last());
    let to_layer = response.ctx.layer_transform_from_global(response.layer_id);
    // A click by a key or a program has no place of its own.
    at.map(|at| to_layer.map_or(at, |to_layer| to_layer * at))
        .or(response.interact_pointer_pos())
}

/// The camera motion of the drag in progress on `response`, and how far it went this frame.
/// A modifier may change it on the way (pan to orbit), but a drag that did not begin as a
/// selection box does not become one.
pub(crate) fn dragged(
    response: &Response,
    scheme: NavigationScheme,
    kind: ViewKind,
) -> Option<(Motion, Vec2)> {
    let m = response.ctx.input(|i| i.modifiers);
    let camera = |button, m| {
        scheme
            .drag(kind, button, m)
            .filter(|motion| *motion != Motion::Select)
    };
    [
        PointerButton::Primary,
        PointerButton::Middle,
        PointerButton::Secondary,
    ]
    .into_iter()
    .filter(|b| response.dragged_by(*b))
    .find_map(|b| {
        camera(b, m).or_else(|| {
            (scheme.drag(kind, b, m) == Some(Motion::Select))
                .then(|| camera(b, Modifiers::NONE))
                .flatten()
        })
    })
    .map(|motion| (motion, response.drag_delta()))
}

/// The zoom factor of a drag of `delta` points that zooms.
pub(crate) fn drag_zoom(delta: Vec2) -> f32 {
    (-delta.y / 120.0).exp()
}

/// What the wheel and a pinch ask for in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scroll {
    /// Zoom factor of a pinch, and of a wheel that egui itself turned into a zoom.
    pub zoom: f32,
    /// Wheel points up that zoom.
    pub zoom_points: f32,
    /// Points to pan by.
    pub pan: Vec2,
}

/// Reads the wheel. egui turns Ctrl+wheel into a zoom before a widget sees it; that part of the
/// zoom is told apart from a pinch, so that a scheme can give Ctrl+wheel another meaning while
/// a pinch still zooms.
pub(crate) fn scroll(
    i: &InputState,
    scroll_zoom_speed: f32,
    scheme: NavigationScheme,
    kind: ViewKind,
) -> Scroll {
    let pinch = i.multi_touch().map_or_else(
        || {
            let factors = i.events.iter().filter_map(|e| match e {
                Event::Zoom(factor) => Some(*factor),
                _ => None,
            });
            factors.product()
        },
        |touch| touch.zoom_delta,
    );
    let turned = i.zoom_delta() / pinch;
    let by_wheel = turned.is_finite() && turned > 0.0 && (turned - 1.0).abs() > 1e-6;
    let mut m = i.modifiers;
    // The wheel turns on for some frames after Ctrl is released.
    m.ctrl |= by_wheel;
    let mut out = Scroll {
        zoom: pinch,
        zoom_points: 0.0,
        pan: Vec2::ZERO,
    };
    let points = if by_wheel {
        vec2(0.0, turned.ln() / scroll_zoom_speed)
    } else {
        i.smooth_scroll_delta()
    };
    match scheme.wheel(kind, m) {
        WheelMotion::Zoom if by_wheel => out.zoom = i.zoom_delta(),
        WheelMotion::Zoom => out.zoom_points = points.y,
        WheelMotion::Pan => out.pan = points,
        WheelMotion::Sideways => out.pan = vec2(points.x + points.y, 0.0),
        WheelMotion::UpAndDown => out.pan = vec2(0.0, points.x + points.y),
    }
    out
}

/// What the keys ask for in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Keys {
    /// Home: fit.
    pub fit: bool,
    /// The arrow keys, in points.
    pub pan: Vec2,
    /// Plus and minus.
    pub zoom: f32,
}

/// The navigation keys pressed for a view, when it takes them ([`crate::takes_keys`]).
pub(crate) fn keys(view: &Response) -> Option<Keys> {
    const STEP: f32 = 40.0;
    if view.has_focus() {
        // The arrow keys belong to the view: egui would move the focus with them, and the
        // next Enter would press another widget. Tab still leaves the view.
        let arrows = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..EventFilter::default()
        };
        view.ctx
            .memory_mut(|m| m.set_focus_lock_filter(view.id, arrows));
    }
    crate::takes_keys(view).then(|| {
        view.ctx.input(|i| {
            let mut pan = Vec2::ZERO;
            for (key, step) in [
                (Key::ArrowLeft, vec2(STEP, 0.0)),
                (Key::ArrowRight, vec2(-STEP, 0.0)),
                (Key::ArrowUp, vec2(0.0, STEP)),
                (Key::ArrowDown, vec2(0.0, -STEP)),
            ] {
                if i.key_pressed(key) {
                    pan += step;
                }
            }
            let mut zoom = 1.0;
            if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) {
                zoom *= 1.25;
            }
            if i.key_pressed(Key::Minus) {
                zoom *= 0.8;
            }
            Keys {
                fit: i.key_pressed(Key::Home),
                pan,
                zoom,
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_text_names_the_gestures_of_the_table() {
        for scheme in NavigationScheme::ALL {
            for binding in scheme.bindings(ViewKind::Drawing) {
                assert!(
                    scheme.help().contains(&binding.gesture),
                    "{scheme:?}: {binding:?}"
                );
            }
        }
    }

    #[test]
    fn every_scheme_is_found_by_its_id() {
        for scheme in NavigationScheme::ALL {
            assert_eq!(NavigationScheme::from_id(scheme.id()), Some(scheme));
        }
        assert_eq!(NavigationScheme::from_id("cadence"), None);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_scheme_is_saved_by_id_and_an_unknown_one_reads_as_the_default() {
        let text = serde_json::to_string(&NavigationScheme::SolidWorks).unwrap();
        assert_eq!(text, "\"solidworks\"");
        let read = |text| serde_json::from_str::<NavigationScheme>(text).unwrap();
        assert_eq!(read("\"fusion\""), NavigationScheme::Fusion);
        assert_eq!(read("\"cadence\""), NavigationScheme::Default);
    }
}
