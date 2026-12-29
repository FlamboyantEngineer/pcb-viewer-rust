//! Everything the window shows, as `key=value` words.

use std::collections::BTreeSet;

use ecad_egui::Surroundings;
use ecad_egui::scene3d::{OrbitCamera, Projection, ViewPreset};
use ecad_egui::section::{Facing, SectionPlane};
use ecad_field::V3;
use ecad_model::layer::Side;

use crate::board::LAYERS;
use crate::diagnostics::Checks;
use crate::fields::{FRAMES, Field};
use crate::physics::Case;
use crate::vectors::{Length, Seeds, VectorField};

/// Which views are open. A narrow window shows one of them behind tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panes {
    /// 3D beside 2D. In a narrow window the 3D view is in front.
    Both,
    /// The 3D view alone.
    Scene,
    /// The 2D view alone.
    Drawing,
    /// 3D beside the section. In a narrow window the section alone.
    Section,
}

/// What the cut takes a part away of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cuts {
    /// Everything.
    All,
    /// The lid. The board stays whole.
    Lid,
}

/// Where the plane with values lies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sampled {
    /// There is none.
    Off,
    /// In the cut, and moving with it.
    Linked,
    /// Somewhere of its own.
    Own(SectionPlane),
}

/// What the plane with values is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The formula, at every point.
    Formula,
    /// Level layers of samples at a few heights, as some solvers give them. Between two layers the
    /// values are interpolated.
    Layers,
}

/// Whether the field is seen beside its echo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    /// The field alone.
    Off,
    /// The echo in a second 3D view with the same camera and scale.
    Pair,
    /// The field less the echo.
    Difference,
}

/// The camera of the 3D view. What is `None` follows from fitting the scene to the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    /// Angle around Z, degrees.
    pub yaw: f32,
    /// Elevation, degrees.
    pub pitch: f32,
    /// Distance from the target, millimetres.
    pub distance: Option<f32>,
    /// The scene point looked at.
    pub target: Option<[f32; 3]>,
    /// Perspective or parallel.
    pub projection: Projection,
}

/// The surfaces that get a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Covered {
    /// The copper of every layer and the walls of plated holes.
    Copper,
    /// The copper of the top layer.
    Top,
    /// Everything: board, components and lid.
    All,
    /// No surface: only the plane has values.
    Nothing,
}

/// What is drawn of a [`Case`] beside its bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    /// The colours: slices, spheres and discs.
    pub colors: bool,
    /// The field lines and the ways a law is summed along.
    pub lines: bool,
    /// The arrows.
    pub arrows: bool,
}

/// Everything the window shows.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// `case=off` or one of [`Case::key`]: a small scene instead of the board. It turns the camera
    /// to where the case is best seen from, so the words of the camera come after it.
    pub case: Option<Case>,
    /// `show=none` or some of `colors,lines,arrows`: what is drawn of the case.
    pub parts: Parts,
    /// `view=both|3d|2d|section`.
    pub panes: Panes,
    /// `side=top|bottom`: the side the 2D view looks at.
    pub side: Side,
    /// `yaw`, `pitch`, `distance`, `target=x,y,z` and `projection=perspective|parallel`.
    /// `camera=top|bottom|front|iso` sets yaw and pitch.
    pub orbit: Orbit,
    /// `center=x,y`: the board point in the middle of the 2D view, millimetres.
    pub center: Option<[f32; 2]>,
    /// `scale`: points for each millimetre in the 2D view.
    pub scale: Option<f32>,
    /// `hide=id,id`: the layers not shown, by [`LAYERS`].
    pub hidden: BTreeSet<&'static str>,
    /// `lid=on|off`.
    pub lid: bool,
    /// `components=on|off`: the boxes that stand for components.
    pub components: bool,
    /// `field=off` or one of [`Field::key`].
    pub field: Option<Field>,
    /// `on=copper|top|all|none`: what the field lies on.
    pub on: Covered,
    /// `around=solid|hidden|through` or an opacity: how the rest is shown.
    pub around: Surroundings,
    /// `light=on|off` chooses a reproducible theme for captures.
    pub light: bool,
    /// `editor=on|off` opens the scale editor.
    pub editor: bool,
    /// `isolines=on|off`.
    pub isolines: bool,
    /// `gaps=on|off`: takes values away in three places, one for each reason to have none.
    pub gaps: bool,
    /// `range=auto` or `lowest,highest`.
    pub range: Option<[f32; 2]>,
    /// `pad=off` or a pad such as `U1.9`, highlighted in both views.
    pub pad: Option<String>,
    /// `probe=off` or `x,y,z`: the scene point whose value is read.
    pub probe: Option<V3>,
    /// `arrows=off` or one of [`VectorField::key`] but `path`.
    pub arrows: Option<VectorField>,
    /// `lines=off` or one of [`VectorField::key`].
    pub lines: Option<VectorField>,
    /// `phase`: the angle of the rotating phasor, degrees from 0 up to 360.
    pub phase: f32,
    /// `retrace=on|off`: whether lines are traced again as the phase changes. If not, they go.
    pub retrace: bool,
    /// `seeds=click|line|plane|copper`: where lines start.
    pub seeds: Seeds,
    /// `length=direction|proportional|log`: how long arrows are.
    pub length: Length,
    /// `spacing`: millimetres between arrows, from 0.25 to 10.
    pub spacing: f32,
    /// `ontop=on|off`: arrows and lines over everything.
    pub on_top: bool,
    /// `cut=off|xy|xz|yz` or `tilt,turn` in degrees, `cutat` in millimetres and `cutflip=on|off`:
    /// where the scene is cut open.
    pub cut: Option<SectionPlane>,
    /// `cuts=all|lid`.
    pub cuts: Cuts,
    /// `slab=off` or the millimetres that are kept behind the cut.
    pub slab: Option<f64>,
    /// `plane=off|linked` or a direction as in `cut`, with `planeat` and `planeflip`: the plane
    /// with values of the field.
    pub plane: Sampled,
    /// `source=formula|layers`.
    pub source: Source,
    /// `handle=on|off`: the handle in the 3D view that moves the plane, or else the cut.
    pub handle: bool,
    /// `seccenter=u,v` and `secscale`: the place in the plane that is in the middle of the section
    /// view, millimetres, and its points for each millimetre. What is left out fits the scene.
    pub sec_center: Option<[f32; 2]>,
    /// See `sec_center`.
    pub sec_scale: Option<f32>,
    /// `frame`: which frame of a wave is shown, from 0. The phase of the arrows goes with it.
    pub frame: usize,
    /// `play=on|off`.
    pub play: bool,
    /// `compare=off|pair|difference`.
    pub compare: Compare,
    /// `restore=on`: writes the view as text, clears it and restores it from there, once.
    pub restore: bool,
    /// What is shown of the data itself.
    pub checks: Checks,
}

impl Default for State {
    fn default() -> Self {
        let camera = OrbitCamera::default();
        Self {
            case: None,
            parts: Parts {
                colors: true,
                lines: true,
                arrows: true,
            },
            panes: Panes::Both,
            side: Side::Top,
            orbit: Orbit {
                yaw: camera.yaw,
                pitch: camera.pitch,
                distance: None,
                target: None,
                projection: camera.projection,
            },
            center: None,
            scale: None,
            hidden: BTreeSet::new(),
            lid: false,
            components: true,
            field: None,
            on: Covered::Copper,
            around: Surroundings::Solid,
            light: false,
            editor: false,
            isolines: false,
            gaps: false,
            range: None,
            pad: None,
            probe: None,
            arrows: None,
            lines: None,
            phase: 0.0,
            retrace: true,
            seeds: Seeds::Line,
            length: Length::Direction,
            spacing: 1.0,
            on_top: false,
            cut: None,
            cuts: Cuts::All,
            slab: None,
            plane: Sampled::Off,
            source: Source::Formula,
            handle: true,
            sec_center: None,
            sec_scale: None,
            frame: 0,
            play: false,
            compare: Compare::Off,
            restore: false,
            checks: Checks::default(),
        }
    }
}

/// A word that sets nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateError {
    word: String,
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not a setting of the view: {}", self.word)
    }
}

impl std::error::Error for StateError {}

/// The words of a setting with what each stands for, both to read and to write it.
pub(crate) type Words<T, const N: usize> = [(&'static str, T); N];

/// What a word stands for.
pub(crate) fn named<T: Copy>(words: &[(&str, T)], value: &str) -> Option<T> {
    let mut words = words.iter();
    words.find(|(word, _)| *word == value).map(|(_, of)| *of)
}

/// The word for a value.
pub(crate) fn word<T: Copy + PartialEq>(words: &[(&'static str, T)], value: T) -> &'static str {
    let mut words = words.iter();
    words
        .find(|(_, of)| *of == value)
        .map_or("", |(word, _)| *word)
}

const PANES: Words<Panes, 4> = [
    ("both", Panes::Both),
    ("3d", Panes::Scene),
    ("2d", Panes::Drawing),
    ("section", Panes::Section),
];
const SIDES: Words<Side, 2> = [("top", Side::Top), ("bottom", Side::Bottom)];
const PROJECTIONS: Words<Projection, 2> = [
    ("perspective", Projection::Perspective),
    ("parallel", Projection::Parallel),
];
const COVERED: Words<Covered, 4> = [
    ("copper", Covered::Copper),
    ("top", Covered::Top),
    ("all", Covered::All),
    ("none", Covered::Nothing),
];
const SEEDS: Words<Seeds, 4> = [
    ("click", Seeds::Click),
    ("line", Seeds::Line),
    ("plane", Seeds::Plane),
    ("copper", Seeds::Copper),
];
const LENGTHS: Words<Length, 3> = [
    ("direction", Length::Direction),
    ("proportional", Length::Proportional),
    ("log", Length::Log),
];
const CUTS: Words<Cuts, 2> = [("all", Cuts::All), ("lid", Cuts::Lid)];
const SOURCES: Words<Source, 2> = [("formula", Source::Formula), ("layers", Source::Layers)];
const COMPARES: Words<Compare, 3> = [
    ("off", Compare::Off),
    ("pair", Compare::Pair),
    ("difference", Compare::Difference),
];
const SWITCH: Words<bool, 2> = [("on", true), ("off", false)];

pub(crate) fn on_off(value: &str) -> Option<bool> {
    named(&SWITCH, value)
}

fn numbers<T: std::str::FromStr + Copy + Into<f64>, const N: usize>(value: &str) -> Option<[T; N]> {
    let read: Vec<T> = value
        .split(',')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let read: [T; N] = read.try_into().ok()?;
    read.iter().all(|v| (*v).into().is_finite()).then_some(read)
}

fn vector(value: &str) -> Option<VectorField> {
    VectorField::ALL.into_iter().find(|f| f.key() == value)
}

fn number(value: &str) -> Option<f32> {
    numbers::<f32, 1>(value).map(|[v]| v)
}

fn positive(value: &str) -> Option<f32> {
    number(value).filter(|v| *v > 0.0)
}

/// A direction of a section: `xy`, `xz`, `yz` or `tilt,turn`.
fn facing(value: &str) -> Option<Facing> {
    Some(match value {
        "xy" => Facing::Xy,
        "xz" => Facing::Xz,
        "yz" => Facing::Yz,
        angles => {
            let [tilt, turn] = numbers(angles)?;
            Facing::Tilted { tilt, turn }
        }
    })
}

fn turned(section: SectionPlane, value: &str) -> Option<SectionPlane> {
    let facing = facing(value)?;
    Some(SectionPlane { facing, ..section })
}

/// The words of a section, with `key` before each.
fn write_section(
    f: &mut std::fmt::Formatter<'_>,
    key: &str,
    section: &SectionPlane,
) -> std::fmt::Result {
    match section.facing {
        Facing::Xy => write!(f, " {key}=xy")?,
        Facing::Xz => write!(f, " {key}=xz")?,
        Facing::Yz => write!(f, " {key}=yz")?,
        Facing::Tilted { tilt, turn } => write!(f, " {key}={tilt},{turn}")?,
    }
    write!(f, " {key}at={}", section.offset)?;
    if section.reversed {
        write!(f, " {key}flip=on")?;
    }
    Ok(())
}

impl State {
    /// The section the 2D view of it shows: the plane with values, or else the cut.
    pub fn section(&self) -> Option<SectionPlane> {
        match self.plane {
            Sampled::Own(section) => Some(section),
            Sampled::Linked | Sampled::Off => self.cut,
        }
    }

    fn own_plane(&mut self) -> Option<&mut SectionPlane> {
        match &mut self.plane {
            Sampled::Own(section) => Some(section),
            Sampled::Linked | Sampled::Off => None,
        }
    }

    /// Goes to a case or back to the board, with the camera and the clock where it starts.
    pub fn open(&mut self, case: Option<Case>) {
        let plain = Self::default();
        self.case = case;
        self.orbit = plain.orbit;
        if let Some(case) = case {
            [self.orbit.yaw, self.orbit.pitch] = case.seen_from();
        }
        self.frame = 0;
        self.play = case.is_some_and(Case::moves);
    }

    /// Changes one setting, given as `key=value`.
    ///
    /// # Errors
    /// [`StateError`] when there is no such key or the value is not one of its values. Nothing is
    /// changed then.
    pub fn set(&mut self, word: &str) -> Result<(), StateError> {
        word.split_once('=')
            .and_then(|(key, value)| self.change(key, value))
            .ok_or_else(|| StateError {
                word: word.to_owned(),
            })
    }

    fn change(&mut self, key: &str, value: &str) -> Option<()> {
        match key {
            "case" if value == "off" => self.open(None),
            "case" => self.open(Some(Case::all().find(|c| c.key() == value)?)),
            "show" => {
                let mut parts = Parts {
                    colors: false,
                    lines: false,
                    arrows: false,
                };
                for word in value.split(',').filter(|_| value != "none") {
                    match word {
                        "colors" => parts.colors = true,
                        "lines" => parts.lines = true,
                        "arrows" => parts.arrows = true,
                        _ => return None,
                    }
                }
                self.parts = parts;
            }
            "view" => self.panes = named(&PANES, value)?,
            "side" => self.side = named(&SIDES, value)?,
            "camera" => {
                let mut camera = OrbitCamera::default();
                camera.preset(match value {
                    "top" => ViewPreset::Top,
                    "bottom" => ViewPreset::Bottom,
                    "front" => ViewPreset::Front,
                    "iso" => ViewPreset::Iso,
                    _ => return None,
                });
                (self.orbit.yaw, self.orbit.pitch) = (camera.yaw, camera.pitch);
            }
            "yaw" => self.orbit.yaw = number(value)?,
            "pitch" => self.orbit.pitch = number(value).filter(|v| v.abs() <= 89.9)?,
            "distance" => self.orbit.distance = Some(positive(value)?),
            "target" => self.orbit.target = Some(numbers(value)?),
            "projection" => self.orbit.projection = named(&PROJECTIONS, value)?,
            "center" => self.center = Some(numbers(value)?),
            "scale" => self.scale = Some(positive(value)?),
            "hide" => {
                self.hidden = value
                    .split(',')
                    .filter(|id| !id.is_empty())
                    .map(|id| LAYERS.iter().find(|l| l.id == id).map(|l| l.id))
                    .collect::<Option<_>>()?;
            }
            "lid" => self.lid = on_off(value)?,
            "components" => self.components = on_off(value)?,
            "field" if value == "off" => self.field = None,
            "field" => self.field = Some(*Field::ALL.iter().find(|f| f.key() == value)?),
            "on" => self.on = named(&COVERED, value)?,
            "around" => {
                self.around = match value {
                    "solid" => Surroundings::Solid,
                    "hidden" => Surroundings::Hidden,
                    "through" => Surroundings::Through,
                    opacity => {
                        Surroundings::Ghost(number(opacity).filter(|v| (0.0..=1.0).contains(v))?)
                    }
                }
            }
            "light" => self.light = on_off(value)?,
            "editor" => self.editor = on_off(value)?,
            "isolines" => self.isolines = on_off(value)?,
            "gaps" => self.gaps = on_off(value)?,
            "range" if value == "auto" => self.range = None,
            "range" => self.range = Some(numbers(value).filter(|[lo, hi]| lo < hi)?),
            "pad" => self.pad = (value != "off").then(|| value.to_owned()),
            "probe" if value == "off" => self.probe = None,
            "probe" => self.probe = Some(numbers(value)?),
            "arrows" if value == "off" => self.arrows = None,
            "arrows" => {
                self.arrows = Some(vector(value).filter(|f| *f != VectorField::Path)?);
            }
            "lines" if value == "off" => self.lines = None,
            "lines" => self.lines = Some(vector(value)?),
            "phase" => self.phase = number(value).filter(|v| (0.0..360.0).contains(v))?,
            "retrace" => self.retrace = on_off(value)?,
            "seeds" => self.seeds = named(&SEEDS, value)?,
            "length" => self.length = named(&LENGTHS, value)?,
            "spacing" => self.spacing = number(value).filter(|v| (0.25..=10.0).contains(v))?,
            "ontop" => self.on_top = on_off(value)?,
            "cut" if value == "off" => self.cut = None,
            "cut" => self.cut = Some(turned(self.cut.unwrap_or_default(), value)?),
            "cutat" => self.cut.as_mut()?.offset = numbers::<f64, 1>(value)?[0],
            "cutflip" => self.cut.as_mut()?.reversed = on_off(value)?,
            "cuts" => self.cuts = named(&CUTS, value)?,
            "slab" if value == "off" => self.slab = None,
            "slab" => self.slab = Some(numbers::<f64, 1>(value).filter(|[v]| *v > 0.0)?[0]),
            "plane" if value == "off" => self.plane = Sampled::Off,
            "plane" if value == "linked" => self.plane = Sampled::Linked,
            "plane" => {
                let own = self.own_plane().copied().unwrap_or_default();
                self.plane = Sampled::Own(turned(own, value)?);
            }
            "planeat" => self.own_plane()?.offset = numbers::<f64, 1>(value)?[0],
            "planeflip" => self.own_plane()?.reversed = on_off(value)?,
            "source" => self.source = named(&SOURCES, value)?,
            "seccenter" => self.sec_center = Some(numbers(value)?),
            "secscale" => self.sec_scale = Some(positive(value)?),
            "frame" => self.frame = value.parse().ok().filter(|i| *i < FRAMES)?,
            "play" => self.play = on_off(value)?,
            "compare" => self.compare = named(&COMPARES, value)?,
            "restore" => self.restore = on_off(value)?,
            "handle" => self.handle = on_off(value)?,
            _ => return self.checks.change(key, value),
        }
        Some(())
    }
}

/// The words that set this state from the default one.
impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let on = |v| word(&SWITCH, v);
        let view = word(&PANES, self.panes);
        let side = word(&SIDES, self.side);
        if let Some(case) = self.case {
            write!(f, "case={} ", case.key())?;
        }
        let Parts {
            colors,
            lines,
            arrows,
        } = self.parts;
        if !(colors && lines && arrows) {
            let words = [(colors, "colors"), (lines, "lines"), (arrows, "arrows")];
            let words = words.into_iter().filter(|(on, _)| *on).map(|(_, w)| w);
            let words = words.collect::<Vec<_>>().join(",");
            let words = if words.is_empty() { "none" } else { &words };
            write!(f, "show={words} ")?;
        }
        write!(f, "view={view} side={side}")?;
        write!(f, " yaw={} pitch={}", self.orbit.yaw, self.orbit.pitch)?;
        if let Some(distance) = self.orbit.distance {
            write!(f, " distance={distance}")?;
        }
        if let Some([x, y, z]) = self.orbit.target {
            write!(f, " target={x},{y},{z}")?;
        }
        if self.orbit.projection != Projection::Perspective {
            let projection = word(&PROJECTIONS, self.orbit.projection);
            write!(f, " projection={projection}")?;
        }
        if let Some([x, y]) = self.center {
            write!(f, " center={x},{y}")?;
        }
        if let Some(scale) = self.scale {
            write!(f, " scale={scale}")?;
        }
        if !self.hidden.is_empty() {
            let ids: Vec<_> = self.hidden.iter().copied().collect();
            write!(f, " hide={}", ids.join(","))?;
        }
        write!(
            f,
            " lid={} components={}",
            on(self.lid),
            on(self.components)
        )?;
        if let Some(field) = self.field {
            write!(f, " field={}", field.key())?;
        }
        let covered = word(&COVERED, self.on);
        write!(f, " on={covered} around=")?;
        match self.around {
            Surroundings::Solid => write!(f, "solid")?,
            Surroundings::Hidden => write!(f, "hidden")?,
            Surroundings::Through => write!(f, "through")?,
            Surroundings::Ghost(opacity) => write!(f, "{opacity}")?,
        }
        if self.light {
            write!(f, " light=on")?;
        }
        if self.editor {
            write!(f, " editor=on")?;
        }
        write!(f, " isolines={} gaps={}", on(self.isolines), on(self.gaps))?;
        if let Some([lo, hi]) = self.range {
            write!(f, " range={lo},{hi}")?;
        }
        if let Some(pad) = &self.pad {
            write!(f, " pad={pad}")?;
        }
        if let Some([x, y, z]) = self.probe {
            write!(f, " probe={x},{y},{z}")?;
        }
        if let Some(arrows) = self.arrows {
            write!(f, " arrows={}", arrows.key())?;
        }
        if let Some(lines) = self.lines {
            write!(f, " lines={}", lines.key())?;
        }
        let seeds = word(&SEEDS, self.seeds);
        let length = word(&LENGTHS, self.length);
        write!(f, " phase={} retrace={}", self.phase, on(self.retrace))?;
        write!(f, " seeds={seeds} length={length} spacing={}", self.spacing)?;
        write!(f, " ontop={}", on(self.on_top))?;
        if let Some(cut) = &self.cut {
            write_section(f, "cut", cut)?;
        }
        if self.cuts != Cuts::All {
            write!(f, " cuts={}", word(&CUTS, self.cuts))?;
        }
        if let Some(slab) = self.slab {
            write!(f, " slab={slab}")?;
        }
        match &self.plane {
            Sampled::Off => {}
            Sampled::Linked => write!(f, " plane=linked")?,
            Sampled::Own(section) => write_section(f, "plane", section)?,
        }
        if self.source != Source::Formula {
            write!(f, " source={}", word(&SOURCES, self.source))?;
        }
        if !self.handle {
            write!(f, " handle=off")?;
        }
        if let Some([u, v]) = self.sec_center {
            write!(f, " seccenter={u},{v}")?;
        }
        if let Some(scale) = self.sec_scale {
            write!(f, " secscale={scale}")?;
        }
        if self.frame > 0 || self.play {
            write!(f, " frame={} play={}", self.frame, on(self.play))?;
        }
        if self.compare != Compare::Off {
            write!(f, " compare={}", word(&COMPARES, self.compare))?;
        }
        if self.restore {
            write!(f, " restore=on")?;
        }
        write!(f, "{}", self.checks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(words: &str) -> Result<State, StateError> {
        let mut state = State::default();
        words.split_whitespace().try_for_each(|w| state.set(w))?;
        Ok(state)
    }

    #[test]
    fn a_state_reads_back_from_its_own_text() {
        let words = "view=2d side=bottom yaw=12.5 pitch=-30 distance=41 target=1,-2,0.5 \
                     projection=parallel center=110,-90.25 scale=30 hide=top_copper,vias lid=on \
                     components=off field=phase on=all around=0.25 light=on editor=on isolines=on gaps=on \
                     range=-90,90 pad=U1.9 probe=7.8,-0.75,0.8 arrows=current lines=poles \
                     phase=45.5 retrace=off seeds=plane length=log spacing=0.5 ontop=on";
        let state = read(words).unwrap();
        assert_eq!(state.hidden, BTreeSet::from(["top_copper", "vias"]));
        assert_eq!(state.probe, Some([7.8, -0.75, 0.8]));
        assert_eq!(state.field, Some(Field::Phase));
        assert_eq!(read(&state.to_string()).unwrap(), state);
        let plain = State::default();
        assert_eq!(read(&plain.to_string()).unwrap(), plain);
    }

    /// Every word of a setting is written as it was read, and none is written as nothing.
    #[test]
    fn every_word_of_a_setting_reads_back() {
        for words in [
            "view=both view=3d view=2d view=section side=top side=bottom",
            "projection=perspective projection=parallel on=copper on=top on=all on=none",
            "seeds=click seeds=line seeds=plane seeds=copper cuts=all cuts=lid",
            "length=direction length=proportional length=log source=formula source=layers",
            "compare=off compare=pair compare=difference",
            "marks=off marks=all marks=gaps marks=near along=surface along=plane along=volume",
            "hotspots=off hotspots=high hotspots=low hotspots=size",
        ] {
            for word in words.split(' ') {
                let state = read(word).unwrap();
                let written = state.to_string();
                assert_eq!(read(&written).unwrap(), state, "{word}");
                let is_plain = state == State::default();
                let named = written.split(' ').any(|w| w == word);
                assert!(is_plain || named, "{word} in {written}");
            }
        }
    }

    #[test]
    fn a_case_reads_back_and_starts_with_its_own_camera() {
        for case in Case::all() {
            let state = read(&format!("yaw=3 case={}", case.key())).unwrap();
            assert_eq!([state.orbit.yaw, state.orbit.pitch], case.seen_from());
            assert_eq!(state.play, case.moves());
            assert_eq!(read(&state.to_string()).unwrap(), state);
        }
        let words = "case=induction show=arrows yaw=12 distance=40 frame=7 play=off";
        let state = read(words).unwrap();
        assert_eq!((state.orbit.yaw, state.frame, state.play), (12.0, 7, false));
        assert_eq!(read(&state.to_string()).unwrap(), state);
        let nothing = read("case=coil show=none").unwrap();
        assert_eq!(read(&nothing.to_string()).unwrap(), nothing);
        let back = read("case=wave case=off").unwrap();
        assert_eq!(back, State::default());
        for word in ["case=maxwell", "show=", "show=colors,smoke"] {
            assert!(read(word).is_err(), "{word}");
        }
    }

    #[test]
    fn a_section_reads_back_and_its_place_needs_a_direction_first() {
        let words = "view=section on=none cut=xz cutat=-0.75 cutflip=on cuts=lid slab=2.5 \
                     plane=40,-120 planeat=1.25 source=layers handle=off seccenter=1,-2.5 secscale=80 \
                     frame=5 play=on compare=pair restore=on";
        let state = read(words).unwrap();
        let own = SectionPlane {
            facing: Facing::Tilted {
                tilt: 40.0,
                turn: -120.0,
            },
            offset: 1.25,
            reversed: false,
        };
        assert_eq!(state.section(), Some(own));
        assert_eq!(read(&state.to_string()).unwrap(), state);
        let linked = read("cut=yz cutat=2 plane=linked").unwrap();
        assert_eq!(linked.section(), linked.cut);
        assert_eq!(read(&linked.to_string()).unwrap(), linked);
        // Another direction keeps the place.
        assert_eq!(
            read("cut=yz cutat=2 cut=xy").unwrap().cut.unwrap().offset,
            2.0
        );
        for word in ["cutat=1", "planeat=1", "slab=0", "cut=xx", "plane=1"] {
            assert!(read(word).is_err(), "{word}");
        }
    }

    #[test]
    fn what_is_shown_of_the_data_reads_back() {
        let words = "edges=on onlygaps=on marks=near hotspots=size along=volume figure=on \
                     profile=1,2,0.8,-3.5,2,0.8,0,0,1";
        let state = read(words).unwrap();
        assert_eq!(state.checks.profile[1], [-3.5, 2.0, 0.8]);
        assert_eq!(read(&state.to_string()).unwrap(), state);
        for word in [
            "edges=yes",
            "marks=some",
            "profile=1,2,3",
            "profile=1,2,3,4",
        ] {
            assert!(read(word).is_err(), "{word}");
        }
    }

    #[test]
    fn words_that_mean_nothing_are_refused() {
        for word in [
            "lid",
            "lid=yes",
            "colour=red",
            "field=warmth",
            "around=2",
            "range=1,1",
            "distance=0",
            "distance=NaN",
            "target=1,2",
            "probe=1,2,inf",
            "hide=copper",
            "pitch=90",
            "phase=360",
            "arrows=path",
            "spacing=0",
        ] {
            let mut state = State::default();
            let error = state.set(word).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("not a setting of the view: {word}")
            );
            assert_eq!(state, State::default());
        }
    }

    #[test]
    fn a_preset_sets_the_angles_and_the_last_word_wins() {
        let state = read("camera=top yaw=10 field=bump field=off").unwrap();
        assert_eq!((state.orbit.yaw, state.orbit.pitch), (10.0, 89.9));
        assert_eq!(state.field, None);
    }
}
