//! Everything the window shows, as `key=value` words.

use std::collections::BTreeSet;

use ecad_egui::Surroundings;
use ecad_egui::scene3d::{OrbitCamera, Projection, ViewPreset};
use ecad_field::V3;
use ecad_model::layer::Side;

use crate::board::LAYERS;
use crate::fields::Field;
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
}

/// Everything the window shows.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// `view=both|3d|2d`.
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
    /// `on=copper|top|all`: what the field lies on.
    pub on: Covered,
    /// `around=solid|hidden|through` or an opacity: how the rest is shown.
    pub around: Surroundings,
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
}

impl Default for State {
    fn default() -> Self {
        let camera = OrbitCamera::default();
        Self {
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

fn on_off(value: &str) -> Option<bool> {
    match value {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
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

impl State {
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
            "view" => {
                self.panes = match value {
                    "both" => Panes::Both,
                    "3d" => Panes::Scene,
                    "2d" => Panes::Drawing,
                    _ => return None,
                }
            }
            "side" => {
                self.side = match value {
                    "top" => Side::Top,
                    "bottom" => Side::Bottom,
                    _ => return None,
                }
            }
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
            "projection" => {
                self.orbit.projection = match value {
                    "perspective" => Projection::Perspective,
                    "parallel" => Projection::Parallel,
                    _ => return None,
                }
            }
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
            "on" => {
                self.on = match value {
                    "copper" => Covered::Copper,
                    "top" => Covered::Top,
                    "all" => Covered::All,
                    _ => return None,
                }
            }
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
            "seeds" => {
                self.seeds = match value {
                    "click" => Seeds::Click,
                    "line" => Seeds::Line,
                    "plane" => Seeds::Plane,
                    "copper" => Seeds::Copper,
                    _ => return None,
                }
            }
            "length" => {
                self.length = match value {
                    "direction" => Length::Direction,
                    "proportional" => Length::Proportional,
                    "log" => Length::Log,
                    _ => return None,
                }
            }
            "spacing" => self.spacing = number(value).filter(|v| (0.25..=10.0).contains(v))?,
            "ontop" => self.on_top = on_off(value)?,
            _ => return None,
        }
        Some(())
    }
}

/// The words that set this state from the default one.
impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let on = |v: bool| if v { "on" } else { "off" };
        let view = match self.panes {
            Panes::Both => "both",
            Panes::Scene => "3d",
            Panes::Drawing => "2d",
        };
        let side = match self.side {
            Side::Top => "top",
            Side::Bottom => "bottom",
        };
        write!(f, "view={view} side={side}")?;
        write!(f, " yaw={} pitch={}", self.orbit.yaw, self.orbit.pitch)?;
        if let Some(distance) = self.orbit.distance {
            write!(f, " distance={distance}")?;
        }
        if let Some([x, y, z]) = self.orbit.target {
            write!(f, " target={x},{y},{z}")?;
        }
        if self.orbit.projection == Projection::Parallel {
            write!(f, " projection=parallel")?;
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
        let covered = match self.on {
            Covered::Copper => "copper",
            Covered::Top => "top",
            Covered::All => "all",
        };
        write!(f, " on={covered} around=")?;
        match self.around {
            Surroundings::Solid => write!(f, "solid")?,
            Surroundings::Hidden => write!(f, "hidden")?,
            Surroundings::Through => write!(f, "through")?,
            Surroundings::Ghost(opacity) => write!(f, "{opacity}")?,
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
        let seeds = match self.seeds {
            Seeds::Click => "click",
            Seeds::Line => "line",
            Seeds::Plane => "plane",
            Seeds::Copper => "copper",
        };
        let length = match self.length {
            Length::Direction => "direction",
            Length::Proportional => "proportional",
            Length::Log => "log",
        };
        write!(f, " phase={} retrace={}", self.phase, on(self.retrace))?;
        write!(f, " seeds={seeds} length={length} spacing={}", self.spacing)?;
        write!(f, " ontop={}", on(self.on_top))?;
        Ok(())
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
                     components=off field=phase on=all around=0.25 isolines=on gaps=on \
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

    #[test]
    fn words_that_mean_nothing_are_refused() {
        for word in [
            "lid",
            "lid=yes",
            "colour=red",
            "field=heat",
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
