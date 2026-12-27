//! What the example shows of the data itself: edges, samples, gaps, the values that stand out and
//! the values along a line.

use std::sync::Arc;

use ecad_egui::assembly::LengthUnit;
use ecad_egui::field::{
    FieldLayer, Inspect, LayerGaps, LayerPlaces, MarkChoice, Pin, Profile, ProfileMark,
    ProfilePlaces, SampleMarks, gap_list, profile_plot,
};
use ecad_egui::scene3d::Scene3dView;
use ecad_egui::{FieldPlane, scene3d::Scene3dData};
use ecad_field::geometry::{length, sub};
use ecad_field::{Extreme, FieldError, Spacing, V3, Volume};
use eframe::egui::{self, Color32, RichText, Ui};

use crate::fields::{NOTICE, PAD};
use crate::heatmap::info;
use crate::state::{Compare, Covered, State};

/// Which samples are marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Marked {
    /// None.
    #[default]
    Off,
    /// All, or evenly spread ones where they are too many.
    All,
    /// Those without a value.
    Gaps,
    /// All within a millimetre of the probe.
    Near,
}

/// What the values along the line are read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Along {
    /// The surfaces with the field.
    #[default]
    Surface,
    /// The plane with values.
    Plane,
    /// The volume that planes are cut from.
    Volume,
}

/// The part of a [`State`] that is about the data itself.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Checks {
    /// `edges=on|off` and `onlygaps=on|off`.
    pub inspect: Inspect,
    /// `marks=off|all|gaps|near`.
    pub marks: Marked,
    /// `hotspots=off|high|low|size`: five of them, at least 1 mm apart.
    pub hotspots: Option<Extreme>,
    /// `profile=off` or the points of a line, `x,y,z,x,y,z` and so on.
    pub profile: Vec<V3>,
    /// `along=surface|plane|volume`.
    pub along: Along,
    /// `figure=on|off`: the views alone, with a caption and a scale bar, for a picture.
    pub figure: bool,
}

fn on_off(value: &str) -> Option<bool> {
    ["off", "on"]
        .iter()
        .position(|v| *v == value)
        .map(|i| i == 1)
}

impl Checks {
    /// Changes one setting. `None` for a key or a value it does not know.
    pub fn change(&mut self, key: &str, value: &str) -> Option<()> {
        match key {
            "edges" => self.inspect.edges = on_off(value)?,
            "onlygaps" => self.inspect.only_gaps = on_off(value)?,
            "figure" => self.figure = on_off(value)?,
            "marks" => {
                self.marks = match value {
                    "off" => Marked::Off,
                    "all" => Marked::All,
                    "gaps" => Marked::Gaps,
                    "near" => Marked::Near,
                    _ => return None,
                }
            }
            "hotspots" => {
                self.hotspots = match value {
                    "off" => None,
                    "high" => Some(Extreme::Highest),
                    "low" => Some(Extreme::Lowest),
                    "size" => Some(Extreme::Magnitude),
                    _ => return None,
                }
            }
            "along" => {
                self.along = match value {
                    "surface" => Along::Surface,
                    "plane" => Along::Plane,
                    "volume" => Along::Volume,
                    _ => return None,
                }
            }
            "profile" if value == "off" => self.profile.clear(),
            "profile" => {
                let numbers: Vec<f64> = value
                    .split(',')
                    .map(|v| v.parse().ok().filter(|v: &f64| v.is_finite()))
                    .collect::<Option<_>>()?;
                let (points, rest) = numbers.as_chunks::<3>();
                if points.len() < 2 || !rest.is_empty() {
                    return None;
                }
                self.profile = points.to_vec();
            }
            _ => return None,
        }
        Some(())
    }
}

/// The words of what differs from the default, each with a space before it.
impl std::fmt::Display for Checks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, key) in [
            (self.inspect.edges, "edges"),
            (self.inspect.only_gaps, "onlygaps"),
            (self.figure, "figure"),
        ] {
            if on {
                write!(f, " {key}=on")?;
            }
        }
        match self.marks {
            Marked::Off => {}
            Marked::All => write!(f, " marks=all")?,
            Marked::Gaps => write!(f, " marks=gaps")?,
            Marked::Near => write!(f, " marks=near")?,
        }
        match self.hotspots {
            None => {}
            Some(Extreme::Highest) => write!(f, " hotspots=high")?,
            Some(Extreme::Lowest) => write!(f, " hotspots=low")?,
            Some(Extreme::Magnitude) => write!(f, " hotspots=size")?,
        }
        match self.along {
            Along::Surface => {}
            Along::Plane => write!(f, " along=plane")?,
            Along::Volume => write!(f, " along=volume")?,
        }
        if !self.profile.is_empty() {
            let numbers: Vec<_> = (self.profile.iter().flatten())
                .map(ToString::to_string)
                .collect();
            write!(f, " profile={}", numbers.join(","))?;
        }
        Ok(())
    }
}

/// What the results below were made from.
#[derive(Debug, Clone)]
struct From {
    checks: Checks,
    probe: Option<V3>,
    clip: Option<ecad_egui::Clip>,
    scene: Arc<Scene3dData>,
    layer: Option<Arc<FieldLayer>>,
    plane: Option<Arc<FieldPlane>>,
}

impl From {
    fn same(&self, other: &Self) -> bool {
        let alike = |a: &Option<Arc<FieldPlane>>, b: &Option<Arc<FieldPlane>>| match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        let layers = match (&self.layer, &other.layer) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        self.checks == other.checks
            && self.probe == other.probe
            && self.clip == other.clip
            && Arc::ptr_eq(&self.scene, &other.scene)
            && layers
            && alike(&self.plane, &other.plane)
    }
}

/// The results of the checks, made again only when what they follow from changes.
#[derive(Debug, Default)]
pub struct Checked {
    from: Option<From>,
    /// Where the samples of the layer and the places of the profile lie, for the next frame.
    places: Option<LayerPlaces>,
    along: Option<ProfilePlaces>,
    marks: Option<Arc<SampleMarks>>,
    gaps: Option<LayerGaps>,
    profile: Option<Arc<Profile>>,
    /// The place of the profile under the pointer.
    at: Option<usize>,
    line: Line,
}

/// How far a line is taken from two clicks.
#[derive(Debug, Clone, Copy, Default)]
enum Line {
    /// Clicks are not for a line.
    #[default]
    Idle,
    /// The next click is its start.
    Start,
    /// It starts here, and the next click is its end.
    End(V3),
}

/// The fields of the window that the checks look at.
pub struct Data<'a> {
    /// On the surfaces.
    pub layer: Option<&'a Arc<FieldLayer>>,
    /// On a plane.
    pub plane: Option<&'a Arc<FieldPlane>>,
    /// Between them.
    pub volume: Option<&'a Arc<dyn Volume<f32>>>,
}

impl Checked {
    /// Brings the view up to date with what `state` asks for.
    pub fn update(&mut self, view: &mut Scene3dView, state: &State, data: &Data<'_>) {
        let checks = &state.checks;
        let from = From {
            checks: checks.clone(),
            probe: state.probe.filter(|_| checks.marks == Marked::Near),
            clip: view.clip.clone(),
            scene: Arc::clone(view.data()),
            layer: data.layer.map(Arc::clone),
            plane: data.plane.map(Arc::clone),
        };
        if self.from.as_ref().is_none_or(|f| !f.same(&from)) {
            let made = self.make(&from, state, data);
            debug_assert!(made.is_ok(), "{:?}", made.as_ref().err());
            view.set_sample_marks(self.marks.iter().map(Arc::clone).collect());
            view.hotspots = made.unwrap_or_default();
            self.at = None;
            self.from = Some(from);
        }
        view.scale_bar = checks.figure;
        view.profile = self.profile.as_ref().map(|p| ProfileMark {
            profile: Arc::clone(p),
            at: self.at,
        });
    }

    /// Makes everything again and gives the hotspots.
    fn make(
        &mut self,
        from: &From,
        state: &State,
        data: &Data<'_>,
    ) -> Result<Vec<Pin>, FieldError> {
        let (scene, checks) = (&*from.scene, &from.checks);
        let layer = data.layer.filter(|_| state.on != Covered::Nothing);
        let choice = MarkChoice {
            only_gaps: checks.marks == Marked::Gaps,
            near: (checks.marks == Marked::Near).then(|| (from.probe.unwrap_or(PAD), 1.0)),
            ..MarkChoice::default()
        };
        let listed = checks.inspect.only_gaps || checks.marks == Marked::Gaps;
        let wanted = checks.marks != Marked::Off || listed || checks.hotspots.is_some();
        self.places = match (layer.filter(|_| wanted), self.places.take()) {
            (Some(layer), Some(places)) if places.fits(scene, layer) => Some(places),
            (Some(layer), _) => Some(LayerPlaces::of(scene, layer)),
            (None, _) => None,
        };
        let on_layer = layer.zip(self.places.as_ref());
        self.marks = match (checks.marks, on_layer, data.plane) {
            (Marked::Off, _, _) | (_, None, None) => None,
            (_, Some((layer, places)), _) => Some(places.marks(scene, layer, &choice)?),
            (_, None, Some(plane)) => Some(SampleMarks::of_plane(scene, plane, &choice)),
        }
        .map(Arc::new);
        self.gaps = match (on_layer, data.plane) {
            (Some((layer, places)), _) if listed => Some(places.gaps(scene, layer, 6)?),
            (None, Some(plane)) if listed => Some(plane.gaps(scene, 6)),
            _ => None,
        };
        let on_surface = match (checks.along, data.layer) {
            (Along::Surface, Some(layer)) if checks.profile.len() > 1 => Some(layer),
            _ => None,
        };
        let same_line = self.from.as_ref().is_some_and(|f| {
            f.checks.profile == checks.profile
                && f.clip == from.clip
                && Arc::ptr_eq(&f.scene, &from.scene)
        });
        let along = self.along.take().filter(|_| same_line);
        self.profile = if let Some(layer) = on_surface {
            let read = along.and_then(|a| Some((a.read(scene, layer).ok()?, a)));
            let (line, along) = if let Some(read) = read {
                read
            } else {
                let (clip, up) = (from.clip.as_ref(), [0.0, 0.0, 1.0]);
                let along = layer.profile_places(scene, clip, &checks.profile, SPACING, up, 0.3)?;
                (along.read(scene, layer)?, along)
            };
            self.along = Some(along);
            Some(line)
        } else {
            profile(from, state, data)?
        }
        .map(Arc::new);
        let found = match (checks.hotspots, on_layer, data.plane) {
            (Some(which), Some((layer, places)), _) => {
                places.hotspots(scene, layer, which, 5, 1.0)?
            }
            (Some(which), None, Some(plane)) => plane.hotspots(scene, which, 5, 1.0)?,
            _ => Vec::new(),
        };
        let pin = |(i, probe)| Pin {
            probe,
            label: format!("#{i}"),
        };
        Ok((1..).zip(found).map(pin).collect())
    }

    /// Takes a click on a surface for the line, when it was asked for.
    pub fn click(&mut self, at: Option<V3>, state: &mut State) -> bool {
        let Some(at) = at else {
            return false;
        };
        self.line = match self.line {
            Line::Idle => return false,
            Line::Start => Line::End(at),
            // The same place again makes no line.
            Line::End(first) if length(sub(first, at)) < 1e-6 => Line::End(at),
            Line::End(first) => {
                state.checks.profile = vec![first, at];
                Line::Idle
            }
        };
        true
    }

    /// The switches.
    pub fn menu(&mut self, ui: &mut Ui, state: &mut State) {
        let checks = &mut state.checks;
        ui.menu_button("Data", |ui| {
            ui.checkbox(&mut checks.inspect.edges, "Edges of the triangles");
            ui.checkbox(&mut checks.inspect.only_gaps, "Only places without a value");
            ui.separator();
            for (marks, name) in [
                (Marked::Off, "No samples"),
                (Marked::All, "All samples"),
                (Marked::Gaps, "Samples without a value"),
                (Marked::Near, "Samples near the probe"),
            ] {
                ui.radio_value(&mut checks.marks, marks, name);
            }
            ui.separator();
            for (hotspots, name) in [
                (None, "No hotspots"),
                (Some(Extreme::Highest), "Highest values"),
                (Some(Extreme::Lowest), "Lowest values"),
                (Some(Extreme::Magnitude), "Farthest from 0"),
            ] {
                ui.radio_value(&mut checks.hotspots, hotspots, name);
            }
            ui.separator();
            if ui.button("Profile between two clicks").clicked() {
                self.line = Line::Start;
                ui.close();
            }
            if ui.button("No profile").clicked() {
                checks.profile.clear();
                self.line = Line::Idle;
            }
            for (along, name) in [
                (Along::Surface, "On the surfaces"),
                (Along::Plane, "In the plane with values"),
                (Along::Volume, "In space"),
            ] {
                ui.radio_value(&mut checks.along, along, name);
            }
        });
    }

    /// What is to be said about the checks: how many samples are marked, and what to click.
    pub fn note(&self) -> Option<String> {
        match self.line {
            Line::Start => return Some("Click where the line starts.".into()),
            Line::End(_) => return Some("Click where the line ends.".into()),
            Line::Idle => {}
        }
        let marks = self.marks.as_ref()?;
        Some(format!("{} marked", marks.note()))
    }

    /// The plot of the profile, when there is one.
    pub fn plot(&mut self, ui: &mut Ui, layer: Option<&Arc<FieldLayer>>, width: f32) {
        let Some(profile) = &self.profile else {
            return;
        };
        let like = layer.map(|l| l.scale());
        let events = profile_plot(ui, profile, like, LengthUnit::Mm, egui::vec2(width, 130.0));
        if self.at != events.hovered {
            self.at = events.hovered;
            ui.ctx().request_repaint();
        }
    }

    /// Whether there is a plot to show.
    pub fn has_plot(&self) -> bool {
        self.profile.is_some()
    }

    /// The list of the places without a value, over the upper right corner of the 3D view. Gives the
    /// place of one that is clicked.
    pub fn list(&self, ui: &Ui, area: egui::Rect) -> Option<V3> {
        let gaps = self.gaps.as_ref()?;
        let shown = egui::Area::new(ui.scope_id().with("gaps"))
            .fixed_pos(area.right_top() + egui::vec2(-10.0, 10.0))
            .pivot(egui::Align2::RIGHT_TOP)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        // As wide as the longest line, in a narrow window as wide as that.
                        ui.set_max_width((area.width() - 40.0).min(480.0));
                        gap_list(ui, gaps, LengthUnit::Mm)
                    })
                    .inner
            });
        Some(gaps.regions.get(shown.inner?)?.region.at)
    }
}

/// The places of a profile.
const SPACING: Spacing = Spacing::Count(600);

/// The line asked for, but for one on the surfaces. `None` without one, or without what it is to be read from.
fn profile(from: &From, state: &State, data: &Data<'_>) -> Result<Option<Profile>, FieldError> {
    let path = &from.checks.profile;
    if path.len() < 2 {
        return Ok(None);
    }
    Ok(match (from.checks.along, data) {
        (Along::Plane, Data { plane: Some(p), .. }) => {
            Some(p.profile(&from.scene, path, SPACING)?)
        }
        (
            Along::Volume,
            Data {
                volume: Some(v), ..
            },
        ) => {
            let info = state.field.map(|f| info(f, state.frame));
            let info = info.unwrap_or_default();
            Some(Profile::of_volume(info, &***v, path, SPACING)?)
        }
        _ => None,
    })
}

/// What a picture has to say by itself: the field, its frame and that it is a test.
pub fn caption(ui: &Ui, area: egui::Rect, state: &State) {
    let Some(field) = state.field else {
        return;
    };
    let mut info = info(field, state.frame);
    if state.compare == Compare::Difference {
        info.name = format!("{} less the echo", info.name);
    }
    egui::Area::new(ui.scope_id().with("caption"))
        .fixed_pos(area.left_top() + egui::vec2(10.0, 10.0))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(area.width() - 40.0);
                let unit = if info.unit.is_empty() {
                    "no unit".to_owned()
                } else {
                    format!("in {}", info.unit)
                };
                ui.label(RichText::new(format!("{}, {unit}", info.name)).strong());
                ui.label(format!("Frame {}", info.frame.label()));
                ui.label(RichText::new(NOTICE).color(Color32::ORANGE));
            });
        });
}
