//! Mouse navigation shared by the 2D and the 3D view: the schemes, what each button and the
//! wheel do in them, and the texts that name those gestures.
//!
//! [`NavigationScheme::drag`] and [`NavigationScheme::wheel`] are the only table. The views act
//! on it and [`NavigationScheme::bindings`] reads the legend from it, so a legend cannot name a
//! gesture that a view does not have.

use std::fmt;

use crate::camera::Camera2d;
use egui::response::Flags;
use egui::{
    Context, Event, EventFilter, InputState, Key, Modifiers, PointerButton, Pos2, Rect, Response,
    Vec2, vec2,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    /// What it does.
    pub motion: Motion,
    /// How it is done.
    pub gesture: Gesture,
}

/// What a hand does with the mouse. [`Display`](std::fmt::Display) names it, such as `Shift+Right drag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Gesture {
    /// The keys held.
    pub modifiers: Modifiers,
    /// What the hand moves.
    pub input: GestureInput,
}

/// The part of the mouse that makes a [`Gesture`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureInput {
    /// Turns the wheel.
    Wheel,
    /// Moves the mouse with this button down.
    Drag(PointerButton),
}

impl fmt::Display for Gesture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, key) in [
            (self.modifiers.ctrl || self.modifiers.command, "Ctrl+"),
            (self.modifiers.shift, "Shift+"),
            (self.modifiers.alt, "Alt+"),
        ] {
            if held {
                f.write_str(key)?;
            }
        }
        f.write_str(match self.input {
            GestureInput::Wheel => "Wheel",
            GestureInput::Drag(PointerButton::Primary) => "Left drag",
            GestureInput::Drag(PointerButton::Middle) => "Middle drag",
            GestureInput::Drag(PointerButton::Secondary) => "Right drag",
            GestureInput::Drag(PointerButton::Extra1) => "Back button drag",
            GestureInput::Drag(PointerButton::Extra2) => "Forward button drag",
        })
    }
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
    fn gesture(self, kind: ViewKind, motion: Motion) -> Option<Gesture> {
        const KEYS: [Modifiers; 3] = [Modifiers::NONE, Modifiers::SHIFT, Modifiers::CTRL];
        const BUTTONS: [PointerButton; 3] = [
            PointerButton::Primary,
            PointerButton::Middle,
            PointerButton::Secondary,
        ];
        let zooms = |m: &Modifiers| self.wheel(kind, *m) == WheelMotion::Zoom;
        if motion == Motion::Zoom
            && let Some(modifiers) = KEYS.into_iter().find(zooms)
        {
            let input = GestureInput::Wheel;
            return Some(Gesture { modifiers, input });
        }
        KEYS.into_iter().find_map(|modifiers| {
            let does = |b: &PointerButton| self.drag(kind, *b, modifiers) == Some(motion);
            let input = GestureInput::Drag(BUTTONS.into_iter().find(does)?);
            Some(Gesture { modifiers, input })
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

/// A button of the pointer that is held down.
#[derive(Debug, Clone, Copy)]
struct Hold {
    button: PointerButton,
    from: Pos2,
    is_drag: bool,
}

/// Takes the click at the end of a drag out of `response`. egui forgets that the pointer moved when another button
/// is pressed on the way, and then takes the end of the drag for a click. Belongs to every frame of a view.
pub(crate) fn drop_click_of_drag(response: &mut Response) {
    let id = response.id.with("holds");
    let ctx = &response.ctx;
    let mut holds: Vec<Hold> = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let (mut ends_drag, mut is_click) = (false, false);
    let most = ctx.options(|o| o.input_options.max_click_dist);
    ctx.input(|i| {
        for event in &i.events {
            let (Event::PointerMoved(at) | Event::PointerButton { pos: at, .. }) = event else {
                continue;
            };
            for hold in &mut holds {
                hold.is_drag |= hold.from.distance(*at) > most;
            }
            let Event::PointerButton {
                button, pressed, ..
            } = event
            else {
                continue;
            };
            if !pressed {
                let is_drag = holds.iter().any(|h| h.button == *button && h.is_drag);
                ends_drag |= is_drag;
                is_click |= !is_drag;
            }
            holds.retain(|h| h.button != *button);
            if *pressed {
                holds.push(Hold {
                    button: *button,
                    from: *at,
                    is_drag: false,
                });
            }
        }
        // A release outside the window is not always told.
        holds.retain(|h| i.pointer.button_down(h.button));
    });
    if let [hold] = &mut holds[..] {
        // One that is held for long is a drag too.
        hold.is_drag |= response.dragged();
    }
    ctx.data_mut(|d| {
        if holds.is_empty() {
            d.remove::<Vec<Hold>>(id);
        } else {
            d.insert_temp(id, holds);
        }
    });
    if ends_drag && !is_click {
        response.flags.remove(Flags::CLICKED);
    }
}

/// The camera motion of the drag in progress on `response`, and how far it went this frame.
/// A modifier may change it on the way (pan to orbit), but a drag that did not begin as a
/// selection box does not become one.
pub(crate) fn dragged(
    response: &Response,
    scheme: NavigationScheme,
    kind: ViewKind,
) -> Option<(Motion, Vec2)> {
    if pinching(response) {
        return None;
    }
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

/// Whether two fingers move the view, or did and one of them is still down. egui takes the first for the
/// left button, whose drag is then nobody's.
pub(crate) fn pinching(response: &Response) -> bool {
    let id = response.id.with("pinching");
    let (two, any) = (response.ctx).input(|i| (i.multi_touch().is_some(), i.any_touches()));
    response.ctx.data_mut(|d| {
        let pinching = two || any && d.get_temp(id).unwrap_or(false);
        if pinching {
            d.insert_temp(id, true);
        } else {
            d.remove::<bool>(id);
        }
        pinching
    })
}

/// The zoom factor of a drag of `delta` points that zooms.
pub(crate) fn drag_zoom(delta: Vec2) -> f32 {
    (-delta.y / 120.0).exp()
}

/// Which gestures and keys a 2D view takes for its camera and its selection box: all by default. A host that
/// uses one itself turns it off, in each frame anew if it likes, and reads
/// [`ViewEvents::response`](crate::ViewEvents::response). Clicks and the pointer are always reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Gestures {
    /// Drags with any button: to pan, to zoom and to select with a box.
    pub drag: bool,
    /// The wheel, and two fingers.
    pub wheel: bool,
    /// The arrow keys, Home, plus and minus. The arrow keys do not move the focus out of the view either way.
    pub keys: bool,
}

impl Default for Gestures {
    fn default() -> Self {
        Self {
            drag: true,
            wheel: true,
            keys: true,
        }
    }
}

/// How much one step zooms: a press of the plus key or of a button.
pub(crate) const ZOOM_STEP: f32 = 1.25;

/// What the wheel and a pinch ask for in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scroll {
    /// Zoom factor of a pinch, and of a wheel that egui itself turned into a zoom.
    pub zoom: f32,
    /// Wheel points up that zoom.
    pub zoom_points: f32,
    /// Points to pan by.
    pub pan: Vec2,
    /// The middle of two fingers, which a zoom keeps in its place.
    pub center: Option<Pos2>,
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
    let touch = i.multi_touch();
    let pinch = touch.map_or_else(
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
        center: touch.map(|t| t.center_pos),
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
    out.pan += touch.map_or(Vec2::ZERO, |t| t.translation_delta);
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

/// Gives the arrow keys to a view that has the focus: egui would move the focus with them, and the
/// next Enter would press another widget. Tab still leaves the view.
pub(crate) fn hold_arrows(view: &Response) {
    if view.has_focus() {
        let arrows = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..EventFilter::default()
        };
        view.ctx
            .memory_mut(|m| m.set_focus_lock_filter(view.id, arrows));
    }
}

/// Zooms a flat view by `factor` keeping what is under `anchor`. A factor of 1 leaves the camera as it is, to the
/// last bit: an idle view keeps what it has drawn.
pub(crate) fn zoom_flat(camera: &mut Camera2d, rect: Rect, anchor: Pos2, factor: f32) {
    if (factor - 1.0).abs() > 1e-6 {
        camera.zoom_at(rect, anchor, factor);
    }
}

/// Moves a flat view by the wheel and by two fingers. `at` is where the pointer is over it.
pub(crate) fn wheel_flat(
    camera: &mut Camera2d,
    rect: Rect,
    (ctx, at): (&Context, Pos2),
    scheme: NavigationScheme,
) {
    let speed = ctx.options(|o| o.input_options.scroll_zoom_speed);
    let scroll = ctx.input(|i| scroll(i, speed, scheme, ViewKind::Drawing));
    let factor = if (scroll.zoom - 1.0).abs() > 1e-6 {
        scroll.zoom
    } else {
        (scroll.zoom_points / 200.0).exp()
    };
    camera.pan(scroll.pan);
    zoom_flat(camera, rect, scroll.center.unwrap_or(at), factor);
}

/// Moves a flat view by the drag in progress on `response`.
pub(crate) fn drag_flat(
    camera: &mut Camera2d,
    rect: Rect,
    response: &Response,
    scheme: NavigationScheme,
) {
    match dragged(response, scheme, ViewKind::Drawing) {
        Some((Motion::Pan, d)) => camera.pan(d),
        Some((Motion::Zoom, d)) => {
            let press = response.ctx.input(|i| i.pointer.press_origin());
            zoom_flat(camera, rect, press.unwrap_or(rect.center()), drag_zoom(d));
        }
        Some((Motion::Orbit | Motion::Select, _)) | None => {}
    }
}

/// The navigation keys pressed for a view, when it takes them ([`crate::takes_keys`]).
pub(crate) fn keys(view: &Response) -> Option<Keys> {
    const STEP: f32 = 40.0;
    hold_arrows(view);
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
                zoom *= ZOOM_STEP;
            }
            if i.key_pressed(Key::Minus) {
                zoom /= ZOOM_STEP;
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
                    scheme.help().contains(&binding.gesture.to_string()),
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
