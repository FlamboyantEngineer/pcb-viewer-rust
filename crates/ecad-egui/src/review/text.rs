//! [`ReviewState`] as text.

use std::fmt::{Display, Formatter, Result as Written, Write as _};

use ecad_field::{ColorScale, FrameId, Mapping, Palette, Plane};

use super::state::{ReviewState, SavedClip, SavedLayer, SavedPin, SavedPlane, SavedVectors, Seeds};
use crate::field::Surroundings;
use crate::scene3d::{InstanceLook, MeshId, OrbitCamera, Projection, SceneLayer, SceneState};

/// A name without anything that ends a word or an entry.
struct Name<'a>(&'a str);

impl Display for Name<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> Written {
        for c in self.0.chars() {
            if c.is_whitespace() || c.is_control() || matches!(c, ';' | '%') {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    write!(f, "%{byte:02X}")?;
                }
            } else {
                f.write_char(c)?;
            }
        }
        Ok(())
    }
}

fn name(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('%') {
        bytes.extend_from_slice(before.as_bytes());
        let digits = after.get(..2)?;
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
        rest = after.get(2..)?;
    }
    bytes.extend_from_slice(rest.as_bytes());
    String::from_utf8(bytes).ok()
}

/// Numbers with every digit and commas between them.
struct Numbers<'a, T>(&'a [T]);

impl<T: std::fmt::Debug> Display for Numbers<'_, T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> Written {
        for (i, v) in self.0.iter().enumerate() {
            let comma = if i == 0 { "" } else { "," };
            write!(f, "{comma}{v:?}")?;
        }
        Ok(())
    }
}

/// So many finite numbers.
fn numbers<T: std::str::FromStr + Copy + Into<f64>, const N: usize>(text: &str) -> Option<[T; N]> {
    let read = text.split(',').map(|v| v.parse().ok());
    let read: [T; N] = read.collect::<Option<Vec<T>>>()?.try_into().ok()?;
    read.iter().all(|v| (*v).into().is_finite()).then_some(read)
}

fn number<T: std::str::FromStr + Copy + Into<f64>>(text: &str) -> Option<T> {
    numbers::<T, 1>(text).map(|[v]| v)
}

fn counts<const N: usize>(text: &str) -> Option<[usize; N]> {
    let read = text.split(',').map(|v| v.parse().ok());
    read.collect::<Option<Vec<_>>>()?.try_into().ok()
}

fn points(text: &str) -> Option<Vec<[f64; 3]>> {
    let mut parts = text.split('/').filter(|p| !p.is_empty());
    parts.by_ref().map(numbers::<f64, 3>).collect()
}

fn on_off(text: &str) -> Option<bool> {
    match text {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn switch(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn plane(text: &str) -> Option<Plane> {
    let [ox, oy, oz, nx, ny, nz, ux, uy, uz] = numbers(text)?;
    Plane::with_u([ox, oy, oz], [nx, ny, nz], [ux, uy, uz]).ok()
}

struct PlaneText<'a>(&'a Plane);

impl Display for PlaneText<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> Written {
        let of = [self.0.origin(), self.0.normal(), self.0.u()];
        Numbers(of.as_flattened()).fmt(f)
    }
}

fn mesh(text: &str) -> Option<MeshId> {
    let mut parts = text.split('.');
    let instance = parts.next()?.parse().ok()?;
    let component = match parts.next()? {
        "-" => None,
        c => Some(c.parse().ok()?),
    };
    let index = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some(MeshId {
        instance,
        component,
        index,
    })
}

struct MeshText(MeshId);

impl Display for MeshText {
    fn fmt(&self, f: &mut Formatter<'_>) -> Written {
        write!(f, "{}.", self.0.instance)?;
        match self.0.component {
            Some(c) => write!(f, "{c}")?,
            None => write!(f, "-")?,
        }
        write!(f, ".{}", self.0.index)
    }
}

const PALETTES: [(Palette, &str); 4] = [
    (Palette::Viridis, "viridis"),
    (Palette::Magma, "magma"),
    (Palette::Diverging, "diverging"),
    (Palette::Cyclic, "cyclic"),
];

/// ` scale=` and ` unit=`, or nothing.
struct ScaleText<'a>(Option<&'a ColorScale>);

impl Display for ScaleText<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> Written {
        let Some(scale) = self.0 else {
            return Ok(());
        };
        let (lo, hi) = scale.range();
        let (kind, hi) = match scale.mapping() {
            Mapping::Linear => ("linear", hi),
            Mapping::Log => ("log", hi),
            Mapping::Symmetric => ("symmetric", hi),
            Mapping::Cyclic { period } => ("cyclic", period),
        };
        let palette = PALETTES.iter().find(|(p, _)| *p == scale.palette());
        // The text does not hold colours of the host. A scale with this name is not understood when
        // it is read, so the field keeps the one it has.
        let palette = palette.map_or("custom", |(_, name)| name);
        write!(
            f,
            " scale={kind},{lo:?},{hi:?},{palette},{:?},",
            scale.opacity()
        )?;
        match scale.isolines() {
            Some(every) => write!(f, "{every:?}")?,
            None => write!(f, "off")?,
        }
        if !scale.unit().is_empty() {
            write!(f, " unit={}", Name(scale.unit()))?;
        }
        Ok(())
    }
}

/// A scale without its unit.
fn scale(text: &str) -> Option<ColorScale> {
    let parts: Vec<_> = text.split(',').collect();
    let [kind, lo, hi, palette, opacity, isolines] = parts.try_into().ok()?;
    let [lo, hi] = [number::<f32>(lo)?, number(hi)?];
    let scale = match kind {
        "linear" => ColorScale::linear(lo, hi),
        "log" => ColorScale::log(lo, hi),
        "symmetric" if lo.to_bits() == (-hi).to_bits() => ColorScale::symmetric(hi),
        "cyclic" => ColorScale::cyclic(lo, hi),
        _ => return None,
    };
    let palette = PALETTES.iter().find(|(_, name)| *name == palette)?.0;
    let isolines = match isolines {
        "off" => None,
        every => Some(number(every)?),
    };
    let scale = scale.ok()?.with_palette(palette);
    let scale = scale.with_opacity(number(opacity)?).ok()?;
    scale.with_isolines(isolines).ok()
}

impl Display for ReviewState {
    fn fmt(&self, f: &mut Formatter<'_>) -> Written {
        write!(f, "field-view version=1")?;
        if let Some(revision) = self.scene {
            write!(f, "\nscene revision={revision}")?;
        }
        if let Some(frame) = &self.frame {
            write!(f, "\nframe index={}", frame.index)?;
            for (key, value) in frame_parts(frame) {
                if let Some(v) = value {
                    write!(f, " {key}={v:?}")?;
                }
            }
        }
        if let Some(camera) = &self.view.camera {
            let projection = match camera.projection {
                Projection::Perspective => "perspective",
                Projection::Parallel => "parallel",
            };
            write!(f, "\ncamera target={}", Numbers(&camera.target))?;
            write!(f, " yaw={:?} pitch={:?}", camera.yaw, camera.pitch)?;
            if camera.roll != 0.0 {
                write!(f, " roll={:?}", camera.roll)?;
            }
            write!(f, " distance={:?} fov={:?}", camera.distance, camera.fov)?;
            write!(f, " projection={projection}")?;
        }
        match self.around {
            Surroundings::Solid => {}
            Surroundings::Ghost(opacity) => write!(f, "\naround ghost={opacity:?}")?,
            Surroundings::Hidden => write!(f, "\naround hidden=on")?,
            Surroundings::Through => write!(f, "\naround through=on")?,
        }
        let (mut view, mut new) = (self.view.clone(), SceneState::default());
        let is_new = view.layers == new.layers;
        let layers = self.view.layers.chosen();
        let mut words: Vec<_> = layers.map(|(layer, on)| (layer.id(), on)).collect();
        let changed = switches(&mut view).into_iter().zip(switches(&mut new));
        let changed = changed.filter(|((_, on), (_, usual))| on != usual);
        words.extend(changed.map(|((name, on), _)| (name.into(), *on)));
        if !(is_new && words.is_empty()) {
            write!(f, "\nshow others={}", switch(self.view.layers.others()))?;
            (words.iter()).try_for_each(|(name, on)| write!(f, " {name}={}", switch(*on)))?;
        }
        for (instance, look) in &self.view.instances {
            write_look(f, *instance, look)?;
        }
        if let Some(clip) = &self.clip {
            write!(f, "\nclip")?;
            for plane in &clip.planes {
                write!(f, " plane={}", PlaneText(plane))?;
            }
            if let Some(only) = &clip.only {
                let only: Vec<_> = only.iter().map(|m| MeshText(*m).to_string()).collect();
                write!(f, " only={}", only.join(","))?;
            }
        }
        for l in &self.layers {
            write!(
                f,
                "\nlayer id={} visible={}",
                Name(&l.id),
                switch(l.visible)
            )?;
            ScaleText(l.scale.as_ref()).fmt(f)?;
        }
        for p in &self.planes {
            write!(f, "\nplane id={} at={}", Name(&p.id), PlaneText(&p.plane))?;
            ScaleText(p.scale.as_ref()).fmt(f)?;
        }
        for v in &self.vectors {
            let (visible, on_top) = (switch(v.visible), switch(v.on_top));
            write!(f, "\nvectors id={}", Name(&v.id))?;
            write!(f, " visible={visible} ontop={on_top}")?;
            ScaleText(v.scale.as_ref()).fmt(f)?;
        }
        for p in &self.pins {
            write!(f, "\npin label={}", Name(&p.label))?;
            if let Some(mesh) = p.mesh {
                write!(f, " on={}", MeshText(mesh))?;
            }
            write!(f, " name={} primitive={}", Name(&p.name), p.primitive)?;
            write!(f, " weights={}", Numbers(&p.weights))?;
            write!(f, " world={}", Numbers(&p.world))?;
        }
        self.seeds.iter().try_for_each(|s| write_seeds(f, s))
    }
}

/// What is not as usual of the look of an instance.
fn write_look(f: &mut Formatter<'_>, instance: u32, look: &InstanceLook) -> Written {
    write!(f, "\npart instance={instance}")?;
    for (name, on) in [
        ("visible", look.visible),
        ("pickable", look.pickable),
        ("board", look.board_visible),
    ] {
        if !on {
            write!(f, " {name}=off")?;
        }
    }
    if look.opacity.to_bits() != 1.0_f32.to_bits() {
        write!(f, " opacity={:?}", look.opacity)?;
    }
    if !look.hidden_components.is_empty() {
        let numbers = look.hidden_components.iter().map(ToString::to_string);
        write!(f, " without={}", numbers.collect::<Vec<_>>().join(","))?;
    }
    Ok(())
}

fn look(words: &mut Words<'_>) -> InstanceLook {
    let list = |v: &str| v.split(',').map(|n| n.parse().ok()).collect();
    let mut on = |key| words.take(key, on_off).unwrap_or(true);
    let (visible, pickable, board_visible) = (on("visible"), on("pickable"), on("board"));
    InstanceLook {
        visible,
        opacity: words.take("opacity", number).unwrap_or(1.0),
        pickable,
        board_visible,
        hidden_components: words.take("without", list).unwrap_or_default(),
    }
}

/// The switches of a view with their names.
fn switches(of: &mut SceneState) -> [(&'static str, &mut bool); 4] {
    [
        ("show_components", &mut of.show_components),
        ("show_board", &mut of.show_board),
        ("show_copper", &mut of.show_copper),
        ("wireframe", &mut of.wireframe),
    ]
}

fn write_seeds(f: &mut Formatter<'_>, seeds: &Seeds) -> Written {
    match seeds {
        Seeds::Points(points) => {
            let points: Vec<_> = points.iter().map(|p| Numbers(p).to_string()).collect();
            write!(f, "\nseeds points={}", points.join("/"))
        }
        Seeds::Line { from, to, count } => {
            let ends = [*from, *to];
            write!(
                f,
                "\nseeds line={} count={count}",
                Numbers(ends.as_flattened())
            )
        }
        Seeds::Plane {
            plane,
            from,
            to,
            count,
        } => {
            write!(
                f,
                "\nseeds plane={} from={}",
                PlaneText(plane),
                Numbers(from)
            )?;
            write!(f, " to={} count={}", Numbers(to), Numbers(count))
        }
        Seeds::Grid { id, every } => {
            write!(f, "\nseeds grid={} every={}", Name(id), Numbers(every))
        }
    }
}

fn frame_parts(frame: &FrameId) -> [(&'static str, Option<f64>); 3] {
    [
        ("time", frame.time),
        ("frequency", frame.frequency),
        ("phase", frame.phase),
    ]
}

/// The words of an entry. Those that were not understood are left.
struct Words<'a> {
    words: Vec<&'a str>,
}

impl<'a> Words<'a> {
    fn has(&self, key: &str) -> bool {
        let keys = self.words.iter().filter_map(|w| w.split_once('='));
        keys.map(|(k, _)| k).any(|k| k == key)
    }

    /// The value of a key, once it reads as what it has to be.
    fn take<T>(&mut self, key: &str, read: impl Fn(&'a str) -> Option<T>) -> Option<T> {
        let found = self.words.iter().enumerate().find_map(|(i, word)| {
            let (k, value) = word.split_once('=')?;
            Some((i, read(value).filter(|_| k == key)?))
        });
        let (i, value) = found?;
        self.words.remove(i);
        Some(value)
    }

    fn scale(&mut self) -> Option<ColorScale> {
        let scale = self.take("scale", scale)?;
        let unit = self.take("unit", name).unwrap_or_default();
        Some(scale.with_unit(unit))
    }
}

fn camera(words: &mut Words<'_>) -> Option<OrbitCamera> {
    let positive = |v: &str| number::<f32>(v).filter(|v| *v > 0.0);
    let mut camera = OrbitCamera::default();
    camera.target = words.take("target", numbers)?;
    camera.yaw = words.take("yaw", number)?;
    camera.pitch = words.take("pitch", number)?;
    camera.roll = words.take("roll", number).unwrap_or_default();
    camera.distance = words.take("distance", positive)?;
    camera.fov = words.take("fov", |v| positive(v).filter(|v| *v < 180.0))?;
    camera.projection = words.take("projection", |v| match v {
        "perspective" => Some(Projection::Perspective),
        "parallel" => Some(Projection::Parallel),
        _ => None,
    })?;
    Some(camera)
}

fn clip(words: &mut Words<'_>) -> Option<SavedClip> {
    let first = words.take("plane", plane)?;
    let second = words.take("plane", plane);
    let list = |v: &str| {
        let ids = v.split(',').filter(|id| !id.is_empty());
        ids.map(mesh).collect::<Option<Vec<_>>>()
    };
    Some(SavedClip {
        planes: std::iter::once(first).chain(second).collect(),
        // Bodies that cannot be read must not turn into all of them.
        only: if words.has("only") {
            Some(words.take("only", list)?)
        } else {
            None
        },
    })
}

fn pin(words: &mut Words<'_>) -> Option<SavedPin> {
    Some(SavedPin {
        label: words.take("label", name).unwrap_or_default(),
        mesh: if words.has("on") {
            Some(words.take("on", mesh)?)
        } else {
            None
        },
        name: words.take("name", name)?,
        primitive: words.take("primitive", |v| v.parse().ok())?,
        weights: words.take("weights", numbers)?,
        world: words.take("world", numbers)?,
    })
}

fn seeds(words: &mut Words<'_>) -> Option<Seeds> {
    let one = |v| counts::<1>(v).map(|[n]| n);
    if let Some(points) = words.take("points", points) {
        return Some(Seeds::Points(points));
    }
    if let Some([a, b, c, d, e, g]) = words.take("line", numbers) {
        return Some(Seeds::Line {
            from: [a, b, c],
            to: [d, e, g],
            count: words.take("count", one)?,
        });
    }
    if let Some(plane) = words.take("plane", plane) {
        return Some(Seeds::Plane {
            plane,
            from: words.take("from", numbers)?,
            to: words.take("to", numbers)?,
            count: words.take("count", counts)?,
        });
    }
    Some(Seeds::Grid {
        id: words.take("grid", name)?,
        every: words.take("every", counts)?,
    })
}

impl ReviewState {
    /// Reads the text form. What is not understood, as from a later version or a hand that slipped,
    /// is left out and given back beside the state: a whole entry when it cannot be used, otherwise
    /// the words of it that mean nothing.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut state = Self::default();
        let mut unknown = Vec::new();
        for entry in text.split(['\n', ';']).map(str::trim) {
            let mut words = entry.split_whitespace();
            let Some(kind) = words.next() else {
                continue;
            };
            let mut words = Words {
                words: words.collect(),
            };
            if state.entry(kind, &mut words).is_none() {
                unknown.push(entry.to_owned());
            } else {
                let left = words.words.into_iter();
                unknown.extend(left.map(|word| format!("{kind} {word}")));
            }
        }
        (state, unknown)
    }

    /// Takes one entry in. `None` when it cannot be used.
    fn entry(&mut self, kind: &str, words: &mut Words<'_>) -> Option<()> {
        match kind {
            // A later version may have more entries. They are reported one by one.
            "field-view" => words.words.clear(),
            "scene" => self.scene = Some(words.take("revision", |v| v.parse().ok())?),
            "frame" => {
                let part = |v: &str| v.parse::<f64>().ok();
                let mut frame = FrameId {
                    index: words.take("index", |v| v.parse().ok())?,
                    ..FrameId::default()
                };
                frame.time = words.take("time", part);
                frame.frequency = words.take("frequency", part);
                frame.phase = words.take("phase", part);
                // With a part missing it would name another frame.
                words.words.is_empty().then_some(())?;
                self.frame = Some(frame);
            }
            "camera" => self.view.camera = Some(camera(words)?),
            "around" => {
                let on = |v| on_off(v).filter(|on| *on);
                let ghost = |v: &str| number(v).filter(|v| (0.0..=1.0).contains(v));
                self.around = if let Some(opacity) = words.take("ghost", ghost) {
                    Surroundings::Ghost(opacity)
                } else if words.take("hidden", on).is_some() {
                    Surroundings::Hidden
                } else if words.take("through", on).is_some() {
                    Surroundings::Through
                } else {
                    words.take("solid", on)?;
                    Surroundings::Solid
                };
            }
            "show" => {
                let mut view = SceneState::default();
                view.camera = self.view.camera;
                view.instances = std::mem::take(&mut self.view.instances);
                let layers = &mut view.layers;
                layers.set_all(words.take("others", on_off).unwrap_or(true));
                words.words.retain(|word| {
                    let read = (word.split_once('='))
                        .and_then(|(layer, shown)| SceneLayer::from_id(layer).zip(on_off(shown)));
                    if let Some((layer, shown)) = read {
                        layers.set(layer, shown);
                    }
                    read.is_none()
                });
                for (name, on) in switches(&mut view) {
                    *on = words.take(name, on_off).unwrap_or(*on);
                }
                self.view = view;
            }
            "part" => {
                let instance = words.take("instance", |v| v.parse().ok())?;
                self.view.instances.insert(instance, look(words));
            }
            "clip" => self.clip = Some(clip(words)?),
            "layer" => self.layers.push(SavedLayer {
                id: words.take("id", name)?,
                visible: words.take("visible", on_off).unwrap_or(true),
                scale: words.scale(),
            }),
            "plane" => self.planes.push(SavedPlane {
                id: words.take("id", name)?,
                plane: words.take("at", plane)?,
                scale: words.scale(),
            }),
            "vectors" => self.vectors.push(SavedVectors {
                id: words.take("id", name)?,
                visible: words.take("visible", on_off).unwrap_or(true),
                on_top: words.take("ontop", on_off).unwrap_or(false),
                scale: words.scale(),
            }),
            "pin" => self.pins.push(pin(words)?),
            "seeds" => self.seeds.push(seeds(words)?),
            _ => return None,
        }
        Some(())
    }
}
