//! What a view shows, to come back to later.

use std::sync::Arc;

use ecad_field::{ColorScale, FrameId, Plane, Reading, V3, Validity};

use crate::field::vectors::VectorPaint;
use crate::field::{FieldLayer, Pin, Probe, Surroundings};
use crate::scene3d::{Clip, MeshId, Scene3dView, SceneState};

/// What cuts the scene open.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SavedClip {
    /// One plane or two. [`SectionPlane::of`](crate::SectionPlane::of) gives the controls of one.
    pub planes: Vec<Plane>,
    /// The meshes that are cut, or `None` for all.
    pub only: Option<Vec<MeshId>>,
}

/// A field on surfaces.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SavedLayer {
    /// [`FieldInfo::id`](ecad_field::FieldInfo::id).
    pub id: String,
    /// Whether it is shown.
    pub visible: bool,
    /// Its colours. `None` keeps those it has.
    pub scale: Option<ColorScale>,
}

/// A plane with values.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SavedPlane {
    /// [`FieldInfo::id`](ecad_field::FieldInfo::id).
    pub id: String,
    /// Where it lies.
    pub plane: Plane,
    /// Its colours. `None` keeps those it has.
    pub scale: Option<ColorScale>,
}

/// Arrows or lines.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SavedVectors {
    /// [`FieldInfo::id`](ecad_field::FieldInfo::id).
    pub id: String,
    /// Whether they are shown.
    pub visible: bool,
    /// Whether they are drawn over everything.
    pub on_top: bool,
    /// The colours of the magnitude. `None` keeps what they have.
    pub scale: Option<ColorScale>,
}

/// The place of a pin. Its value is read again from the field.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SavedPin {
    /// Text before the value.
    pub label: String,
    /// The mesh. `None` on a plane with values.
    pub mesh: Option<MeshId>,
    /// The name of the mesh, or of the field on the plane.
    pub name: String,
    /// The triangle.
    pub primitive: u32,
    /// How much each corner of it counts.
    pub weights: [f64; 3],
    /// The point in the scene, millimetres.
    pub world: V3,
}

/// Where lines start, as arguments of the functions in [`ecad_field::trace`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum Seeds {
    /// At these points, as from clicks.
    Points(Vec<V3>),
    /// [`line_seeds`](ecad_field::trace::line_seeds).
    Line {
        /// The first seed.
        from: V3,
        /// The last seed.
        to: V3,
        /// How many.
        count: usize,
    },
    /// [`plane_seeds`](ecad_field::trace::plane_seeds).
    Plane {
        /// The plane.
        plane: Plane,
        /// One corner in it.
        from: [f64; 2],
        /// The other corner.
        to: [f64; 2],
        /// How many along each side.
        count: [usize; 2],
    },
    /// [`grid_seeds`](ecad_field::trace::grid_seeds).
    Grid {
        /// The host's name for the grid.
        id: String,
        /// Every so many samples along each side.
        every: [usize; 2],
    },
}

/// What a 3D view shows of its fields, and how, without a sample: names, places and scales. It is
/// plain data for a host to keep, and has a text form that a person can read.
///
/// A host takes it with [`Self::of`], and adds the frame and the seeds, which a view does not know. One that
/// keeps it in a form of its own fills the lists of a default state. To
/// come back it makes the layers that are named for that frame, gives them to the view and calls
/// [`Self::apply`].
///
/// ```
/// # use std::sync::Arc;
/// # use ecad_egui::{Scene3dData, Scene3dView};
/// use ecad_egui::review::ReviewState;
/// use ecad_field::FrameId;
///
/// # let scene = Arc::new(Scene3dData::default());
/// # let mut view = Scene3dView::new(scene);
/// let mut state = ReviewState::of(&view);
/// state.frame = Some(FrameId { index: 3, phase: Some(135.0), ..FrameId::default() });
/// let text = state.to_string();
///
/// let (read, unknown) = ReviewState::parse(&text);
/// assert_eq!((&read, unknown.len()), (&state, 0));
/// for lost in read.apply(&mut view) {
///     println!("{lost}");
/// }
/// ```
///
/// # Text
///
/// One entry in a line, or after a `;`: its kind, then `key=value` words. Numbers have every digit.
/// In names, space, `;` and `%` are written as `%20`, `%3B` and `%25`. An entry that is left out is
/// not set, except that lists are empty.
///
/// ```text
/// field-view version=1
/// scene revision=7
/// frame index=3 time=1.5e-9 frequency=2400000000.0 phase=135.0
/// camera target=0.0,0.0,0.0 yaw=-60.0 pitch=45.0 distance=40.0 fov=35.0 projection=perspective
/// around ghost=0.15
/// show others=on top_soldermask=off models=off show_copper=off wireframe=on
/// part instance=2 pickable=off opacity=0.15 without=4,7
/// clip plane=0.0,2.0,0.0,0.0,-1.0,0.0,1.0,0.0,0.0 only=0.-.12,0.4.0
/// layer id=e-field visible=on scale=log,0.1,100.0,viridis,1.0,off unit=V/m
/// plane id=e-field at=0.0,0.0,1.4,0.0,0.0,1.0,1.0,0.0,0.0 scale=linear,0.0,5.0,magma,1.0,0.5 unit=V/m
/// vectors id=current visible=on ontop=off
/// pin label=U1.9 on=0.-.3 name=copper_top primitive=12 weights=0.2,0.3,0.5 world=7.8,-0.75,0.8
/// seeds line=0.0,0.0,1.0,5.0,0.0,1.0 count=8
/// ```
///
/// A plane is a point in it, its normal and the direction of its first axis. A scale is its mapping
/// (`linear`, `log`, `symmetric` or `cyclic`), its bounds, its palette, its opacity and its distance
/// of isolines. A mesh is its instance, component and index. `around` is `solid=on`,
/// `hidden=on`, `through=on` or `ghost` with an opacity. `show` has the layers, and those of the switches
/// `show_components`, `show_board`, `show_copper` and `wireframe` that are not as in a new view. `part` has what
/// is not as usual of the look of an instance: `visible`, `pickable`, `board`, `opacity`, and `without` its hidden
/// components. Seeds are `points`, `line`, `plane` or `grid`.
///
/// With the feature `serde` it is saved in any other form too. What such a form lacks is as in a default state, and a
/// scale or a plane that cannot be is refused.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct ReviewState {
    /// [`Scene3dData::revision`](crate::Scene3dData::revision). Pins and a clip of chosen meshes hold
    /// for that geometry only. Give scenes a revision of your own, as the ones they get by themselves
    /// start again with the program.
    pub scene: Option<u64>,
    /// The frame shown.
    pub frame: Option<FrameId>,
    /// The camera, the layers, the switches and the looks of the instances ([`Scene3dView::state`]).
    pub view: SceneState,
    /// How bodies without a field are shown.
    pub around: Surroundings,
    /// The cut.
    pub clip: Option<SavedClip>,
    /// The fields on surfaces.
    pub layers: Vec<SavedLayer>,
    /// The planes with values.
    pub planes: Vec<SavedPlane>,
    /// The arrows and lines.
    pub vectors: Vec<SavedVectors>,
    /// The pins.
    pub pins: Vec<SavedPin>,
    /// Where lines start.
    pub seeds: Vec<Seeds>,
}

/// Something of a [`ReviewState`] that a view does not have.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotRestored {
    /// The view shows other geometry.
    Scene {
        /// The revision saved.
        saved: u64,
        /// The revision shown.
        shown: u64,
    },
    /// The cut, which is of chosen meshes of other geometry.
    Clip,
    /// No field on surfaces has this identifier.
    Layer(String),
    /// No plane with values has this identifier at that place.
    Plane(String),
    /// No arrows or lines have this identifier.
    Vectors(String),
    /// The place of a pin is not in the scene: its label and the name of its mesh.
    Pin(String, String),
}

impl std::fmt::Display for NotRestored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Scene { saved, shown } => write!(
                f,
                "the view was saved for revision {saved} of the geometry, not {shown}"
            ),
            Self::Clip => write!(f, "the cut is of bodies of other geometry"),
            Self::Layer(id) => write!(f, "there is no field '{id}' on surfaces"),
            Self::Plane(id) => write!(f, "there is no plane with values of '{id}' there"),
            Self::Vectors(id) => write!(f, "there are no arrows or lines '{id}'"),
            Self::Pin(label, name) => {
                write!(f, "the place of pin '{label}' on '{name}' was not found")
            }
        }
    }
}

/// The place in `items` of what is saved under an identifier for the `n`th time.
fn nth<'a, T>(
    items: &'a [T],
    id: impl Fn(&'a T) -> &'a str,
    wanted: (&str, usize),
) -> Option<usize> {
    let mut same = (0..items.len()).filter(|&i| id(&items[i]) == wanted.0);
    same.nth(wanted.1)
}

/// Each identifier with how many times it came before.
fn counted<'a>(ids: impl Iterator<Item = &'a str>) -> impl Iterator<Item = (&'a str, usize)> {
    let mut seen = std::collections::HashMap::new();
    ids.map(move |id| {
        let n = seen.entry(id).or_insert(0);
        *n += 1;
        (id, *n - 1)
    })
}

fn colored(layer: &Arc<FieldLayer>, saved: &SavedLayer) -> Arc<FieldLayer> {
    let scale = saved.scale.as_ref().filter(|s| *s != layer.scale());
    if scale.is_none() && layer.visible == saved.visible {
        return Arc::clone(layer);
    }
    let mut made = (**layer).clone();
    if let Some(scale) = scale {
        made = made.with_scale(scale.clone());
    }
    made.visible = saved.visible;
    Arc::new(made)
}

impl SavedPin {
    fn of(pin: &Pin) -> Self {
        let probe = &pin.probe;
        Self {
            label: pin.label.clone(),
            mesh: probe.mesh,
            name: (*probe.name).to_owned(),
            primitive: probe.primitive,
            weights: probe.weights,
            world: probe.world,
        }
    }

    fn find(&self, view: &mut Scene3dView) -> Option<Pin> {
        let mut place = Probe {
            mesh: self.mesh,
            name: self.name.as_str().into(),
            layer: None,
            primitive: self.primitive,
            weights: self.weights,
            world: self.world,
            local: self.world,
            field: None,
            reading: Reading::None(Validity::Missing),
            sample: None,
            interpolated: false,
            cut_face: false,
        };
        place = place.within(view.data());
        view.read_again(&place).map(|probe| Pin {
            probe,
            label: self.label.clone(),
        })
    }
}

impl ReviewState {
    /// What a view shows now. The frame and the seeds are the host's to add.
    pub fn of(view: &Scene3dView) -> Self {
        let layers = view.fields().iter().map(|l| SavedLayer {
            id: l.info().id.clone(),
            visible: l.visible,
            scale: Some(l.scale().clone()),
        });
        let planes = view.field_planes().iter().map(|p| SavedPlane {
            id: p.info().id.clone(),
            plane: *p.plane(),
            scale: Some(p.scale().clone()),
        });
        let vectors = view.vectors().iter().map(|(l, _)| SavedVectors {
            id: l.info().id.clone(),
            visible: l.visible,
            on_top: l.on_top,
            scale: l.paint().scale().cloned(),
        });
        Self {
            scene: Some(view.data().revision()),
            frame: None,
            view: view.state(),
            around: view.surroundings,
            clip: view.clip.as_ref().map(|c| SavedClip {
                planes: c.planes().copied().collect(),
                only: c.only_meshes().map(|m| m.copied().collect()),
            }),
            layers: layers.collect(),
            planes: planes.collect(),
            vectors: vectors.collect(),
            pins: view.pins.iter().map(SavedPin::of).collect(),
            seeds: Vec::new(),
        }
    }

    /// Gives a view the camera, the switches, the looks of the instances, the cut, the surroundings, the layers shown and the pins, and
    /// its fields, planes, arrows and lines their scales and visibility, by their identifiers. What it has beyond that stays as
    /// it is. Pins are read from the fields the view has now. Returns what was not found.
    ///
    /// No buffer is uploaded again for it.
    pub fn apply(&self, view: &mut Scene3dView) -> Vec<NotRestored> {
        let mut lost = Vec::new();
        let shown = view.data().revision();
        let same_scene = self.scene.is_none_or(|saved| saved == shown);
        if let Some(saved) = self.scene.filter(|_| !same_scene) {
            lost.push(NotRestored::Scene { saved, shown });
        }
        let mut state = self.view.clone();
        state.camera = state.camera.or(view.state().camera);
        view.restore(state);
        view.surroundings = self.around;
        let clip = self.clip.as_ref();
        if clip.is_some_and(|c| c.only.is_some()) && !same_scene {
            view.clip = None;
            lost.push(NotRestored::Clip);
        } else {
            view.clip = clip.and_then(SavedClip::clip);
        }

        let mut layers = view.fields().to_vec();
        let ids = counted(self.layers.iter().map(|l| l.id.as_str()));
        for (saved, wanted) in self.layers.iter().zip(ids) {
            match nth(&layers, |l| &l.info().id, wanted) {
                Some(i) => layers[i] = colored(&layers[i], saved),
                None => lost.push(NotRestored::Layer(saved.id.clone())),
            }
        }
        view.set_fields(layers);

        let mut planes = view.field_planes().to_vec();
        for saved in &self.planes {
            let there =
                |p: &Arc<crate::FieldPlane>| p.info().id == saved.id && p.lies_in(&saved.plane);
            let Some(i) = planes.iter().position(there) else {
                lost.push(NotRestored::Plane(saved.id.clone()));
                continue;
            };
            if let Some(scale) = saved.scale.as_ref().filter(|s| *s != planes[i].scale()) {
                planes[i] = Arc::new((*planes[i]).clone().with_scale(scale.clone()));
            }
        }
        view.set_field_planes(planes);

        let mut vectors = view.vectors().to_vec();
        let ids = counted(self.vectors.iter().map(|l| l.id.as_str()));
        for (saved, wanted) in self.vectors.iter().zip(ids) {
            let Some(i) = nth(&vectors, |(l, _)| &l.info().id, wanted) else {
                lost.push(NotRestored::Vectors(saved.id.clone()));
                continue;
            };
            let layer = &mut vectors[i].0;
            let paint = saved.scale.clone().map(VectorPaint::Magnitude);
            let paint = paint.filter(|p| p != layer.paint());
            if paint.is_some() || (layer.visible, layer.on_top) != (saved.visible, saved.on_top) {
                let mut made = (**layer).clone();
                if let Some(paint) = paint {
                    made = made.with_paint(paint);
                }
                (made.visible, made.on_top) = (saved.visible, saved.on_top);
                *layer = Arc::new(made);
            }
        }
        view.set_vectors(vectors);
        lost.extend(self.apply_pins(view));
        lost
    }

    /// Gives a view the pins alone, as after more of its components were loaded. Returns those whose
    /// place is not there.
    pub fn apply_pins(&self, view: &mut Scene3dView) -> Vec<NotRestored> {
        let same_scene = self
            .scene
            .is_none_or(|saved| saved == view.data().revision());
        let mut lost = Vec::new();
        let mut pins = Vec::new();
        for saved in &self.pins {
            // A plane with values lies in the scene, whatever is around it.
            let usable = same_scene || saved.mesh.is_none();
            match usable.then(|| saved.find(view)).flatten() {
                Some(pin) => pins.push(pin),
                None => lost.push(NotRestored::Pin(saved.label.clone(), saved.name.clone())),
            }
        }
        view.pins = pins;
        lost
    }
}

impl SavedClip {
    /// The same as a view takes it. `None` without a plane.
    pub fn clip(&self) -> Option<Clip> {
        let mut clip = Clip::new(*self.planes.first()?);
        if let Some(second) = self.planes.get(1) {
            clip = clip.and(*second);
        }
        Some(match &self.only {
            Some(only) => clip.only(only.iter().copied()),
            None => clip,
        })
    }
}
