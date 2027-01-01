//! From the entities of an IGES file to faces in millimetres.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::{PI, TAU};
use std::rc::Rc;

use super::curve::{Arc, Curve, polyline};
use super::records::{Entry, File, Value};
use super::spline::{Knots, Spline, SplineSurface, Weighted, weighted};
use super::surface::{Oriented, Surface, frame, turned};
use super::{LeftOut, Vec3, distance};
use crate::loaders::ModelError;
use crate::math::{
    IDENTITY, Mat4, add, apply, cross, direction, dot, is_mirrored, length, mul, normalize, scale,
};
use crate::math::{scaled, sub, translate};
use crate::step::source::Frame;

/// Entities that name each other in a chain, such as a subfigure in a subfigure.
const MAX_DEPTH: usize = 32;
/// Faces of all instances together.
const MAX_FACES: usize = 500_000;
/// Entities and their parameters that are taken over, counted again for each time one is used: a few
/// subfigures or curves that name each other can stand for more than fits in memory.
const MAX_STEPS: usize = 40_000_000;
/// Shells and instances of subfigures, also those without a face.
const MAX_GROUPS: usize = 500_000;
/// Steps for each byte of a name, every time that a body gets it: it is written for each, a letter outside ASCII
/// with up to twelve characters.
const NAME_STEPS: usize = 4;
/// How far from the origin a face may be, millimetres.
const FARTHEST: f64 = 1e6;

/// Millimetres of each unit that has a number. 3 is for a unit with a name only.
const UNITS: [f64; 11] = [
    25.4,
    1.0,
    0.0,
    304.8,
    1_609_344.0,
    1000.0,
    1e6,
    0.0254,
    0.001,
    10.0,
    0.000_025_4,
];

/// A face as the file has it.
#[derive(Debug)]
pub(crate) struct Face {
    pub surface: Oriented,
    pub loops: Vec<Vec<Curve>>,
    pub color: Option<[f32; 3]>,
    /// Its place among [`Model::groups`].
    pub group: usize,
}

/// Faces that can hang together: those of one shell or of one instance of a part, or all that the file has
/// on their own.
#[derive(Debug, Default)]
pub(super) struct Group {
    pub name: String,
    /// The solid whose shell it is.
    pub solid: Option<usize>,
    /// Whether it is the wall of a hollow in that solid.
    pub is_void: bool,
}

#[derive(Debug, Default)]
pub(super) struct Model {
    pub name: String,
    pub faces: Vec<Face>,
    pub groups: Vec<Group>,
    pub left_out: Vec<LeftOut>,
}

/// Where an entity goes and what it takes over from those that hold it.
#[derive(Clone, Copy)]
struct Place {
    matrix: Mat4,
    color: Option<[f32; 3]>,
    group: usize,
    depth: usize,
}

impl Place {
    /// What a length becomes.
    fn scale(&self) -> f64 {
        length(direction(&self.matrix, [1.0, 0.0, 0.0]))
    }
}

/// The parameters of an entity.
#[derive(Clone)]
struct Values(Rc<Vec<Value>>);

impl Values {
    /// A number, 0 where none is given.
    fn number(&self, i: usize) -> Option<f64> {
        match self.0.get(i)? {
            Value::Number(v) => Some(*v),
            Value::Default => Some(0.0),
            Value::Text(_) => None,
        }
    }

    fn whole(&self, i: usize) -> Option<i64> {
        let v = self.number(i)?;
        (v.fract() == 0.0 && v.abs() < 1e15).then_some(v as i64)
    }

    /// A number of things that the parameters list.
    fn count(&self, i: usize) -> Option<usize> {
        let n = usize::try_from(self.whole(i)?).ok()?;
        (n <= self.0.len()).then_some(n)
    }

    fn point(&self, i: usize) -> Option<Vec3> {
        Some([self.number(i)?, self.number(i + 1)?, self.number(i + 2)?])
    }

    fn numbers(&self, from: usize, count: usize) -> Option<Vec<f64>> {
        (from..from.checked_add(count)?)
            .map(|i| self.number(i))
            .collect()
    }
}

struct Reader<'a> {
    file: &'a File,
    read: HashMap<i64, Values>,
    out: Model,
    left_out: BTreeMap<(i64, i64), usize>,
    solids: usize,
    steps: usize,
}

/// Reads all faces that the file shows.
pub(super) fn read(file: &File) -> Result<Model, ModelError> {
    let text = |i: usize| match file.global.get(i) {
        Some(Value::Text(text)) => text.trim(),
        _ => "",
    };
    let number = |i: usize| match file.global.get(i) {
        Some(Value::Number(v)) => Some(*v),
        _ => None,
    };
    let unit = match number(13) {
        Some(3.0) => named_unit(text(14)),
        Some(flag) => UNITS.get((flag as usize).wrapping_sub(1)).copied(),
        None => Some(UNITS[0]),
    };
    let unit = unit.ok_or(ModelError::Unsupported)?;
    // The size in the file over the real one.
    let size = number(12).filter(|v| *v > 0.0).unwrap_or(1.0);
    let k = unit / size;
    let mut reader = Reader {
        file,
        read: HashMap::new(),
        out: Model {
            name: text(2).to_owned(),
            groups: vec![Group::default()],
            ..Model::default()
        },
        left_out: BTreeMap::new(),
        solids: 0,
        steps: 0,
    };
    let held = reader.held();
    let place = Place {
        matrix: scale(k, k, k),
        color: None,
        group: 0,
        depth: 0,
    };
    for (id, _) in file.entries().filter(|(id, _)| !held.contains(id)) {
        reader.entity(id, place)?;
    }
    file.check()?;
    if reader.steps > MAX_STEPS {
        return Err(ModelError::TooLarge("nesting"));
    }
    let Reader {
        mut out, left_out, ..
    } = reader;
    let left_out = left_out.into_iter();
    out.left_out = left_out
        .map(|((kind, form), count)| LeftOut { kind, form, count })
        .collect();
    Ok(out)
}

fn named_unit(name: &str) -> Option<f64> {
    Some(match name.to_ascii_uppercase().as_str() {
        "IN" | "INCH" | "" => 25.4,
        "MM" => 1.0,
        "FT" => 304.8,
        "MI" => 1_609_344.0,
        "M" => 1000.0,
        "KM" => 1e6,
        "MIL" => 0.0254,
        "UM" => 0.001,
        "CM" => 10.0,
        "UIN" => 0.000_025_4,
        _ => return None,
    })
}

impl Reader<'_> {
    fn values(&mut self, id: i64) -> Option<(Entry, Values)> {
        let entry = *self.file.entry(id)?;
        if let Some(known) = self.read.get(&id) {
            return Some((entry, known.clone()));
        }
        let values = Values(Rc::new(self.file.parameters(&entry)?));
        self.read.insert(id, values.clone());
        Some((entry, values))
    }

    /// The entities that others hold, which do not stand in the file on their own.
    fn held(&mut self) -> HashSet<i64> {
        let mut out = HashSet::new();
        let ids: Vec<(i64, i64)> = self.file.entries().map(|(id, e)| (id, e.kind)).collect();
        for (id, kind) in ids {
            // Where the pointers are: single ones, and lists as the place of their length, the
            // first pointer and the step to the next one.
            let (single, lists): (&[usize], &[[usize; 3]]) = match kind {
                118 | 120 => (&[0, 1], &[]),
                122 | 144 | 430 | 510 => (&[0], &[]),
                // Before the pointers stands how the curve was made.
                142 => (&[1, 2, 3], &[]),
                140 => (&[4], &[]),
                143 => (&[1], &[[2, 3, 1]]),
                184 => (&[], &[[0, 1, 1]]),
                186 => (&[0], &[[2, 3, 2]]),
                308 => (&[], &[[2, 3, 1]]),
                514 => (&[], &[[0, 1, 2]]),
                _ => continue,
            };
            let Some((_, values)) = self.values(id) else {
                continue;
            };
            out.extend(single.iter().filter_map(|i| values.whole(*i)));
            for [length, first, step] in lists {
                let n = values.count(*length).unwrap_or(0);
                out.extend((0..n).filter_map(|k| values.whole(first + k * step)));
            }
        }
        out
    }

    /// Counts work. `None` when there was too much.
    fn spend(&mut self, steps: usize) -> Option<()> {
        self.steps = self.steps.saturating_add(steps);
        (self.steps <= MAX_STEPS).then_some(())
    }

    fn leave_out(&mut self, entry: &Entry) {
        *self.left_out.entry((entry.kind, entry.form)).or_default() += 1;
    }

    /// Takes over what an entity adds to the model. Curves, notes and views add nothing.
    fn entity(&mut self, id: i64, place: Place) -> Result<(), ModelError> {
        if place.depth > MAX_DEPTH || self.spend(1).is_none() {
            return Err(ModelError::TooLarge("nesting"));
        }
        let Some(entry) = self.file.entry(id).copied() else {
            return Ok(());
        };
        if entry.is_hidden {
            return Ok(());
        }
        let done = match entry.kind {
            186 => self.solid(id, place)?,
            514 => self.shell(id, place)?,
            510 | 143 | 144 | 108 | 114 | 118 | 120 | 122 | 128 | 140 => self.face(id, place)?,
            408 | 430 => self.instance(id, place)?,
            184 => self.assembly(id, place)?,
            // Solids by their measures, and surfaces that need another entity to end somewhere.
            150..=182 | 190..=198 => None,
            _ => Some(()),
        };
        if done.is_none() {
            self.leave_out(&entry);
        }
        Ok(())
    }

    /// The place of an entity in the place of the one that holds it.
    fn within(&mut self, entry: &Entry, place: Place) -> Option<Place> {
        let mut matrix = IDENTITY;
        let mut next = entry.matrix;
        for depth in 0.. {
            if next == 0 {
                break;
            }
            if depth > MAX_DEPTH {
                return None;
            }
            let (outer, v) = self.values(next)?;
            if outer.kind != 124 {
                return None;
            }
            let v = v.numbers(0, 12)?;
            let own = [
                v[0], v[4], v[8], 0.0, v[1], v[5], v[9], 0.0, v[2], v[6], v[10], 0.0, v[3], v[7],
                v[11], 1.0,
            ];
            // Turned and mirrored only, as the standard has it.
            let sides = [0, 4, 8].map(|i| [own[i], own[i + 1], own[i + 2]]);
            let is_even =
                |a: usize, b: usize, want: f64| (dot(sides[a], sides[b]) - want).abs() < 1e-3;
            if !(0..3).all(|k| is_even(k, k, 1.0) && is_even(k, (k + 1) % 3, 0.0)) {
                return None;
            }
            matrix = mul(&own, &matrix);
            next = outer.matrix;
        }
        Some(Place {
            matrix: mul(&place.matrix, &matrix),
            color: self.color(entry).or(place.color),
            depth: place.depth + 1,
            ..place
        })
    }

    fn color(&mut self, entry: &Entry) -> Option<[f32; 3]> {
        const COLORS: [[f32; 3]; 8] = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 1.0, 0.0],
            [1.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
        ];
        if entry.color >= 0 {
            return COLORS.get(usize::try_from(entry.color - 1).ok()?).copied();
        }
        let (own, values) = self.values(-entry.color)?;
        let share = |v: f64| (v / 100.0).clamp(0.0, 1.0) as f32;
        (own.kind == 314).then_some(values.point(0)?.map(share))
    }

    /// The name that a property gives. The pointers to properties stand behind the `own` parameters of
    /// the entity and those to associations.
    fn name(&mut self, values: &Values, own: usize) -> Option<String> {
        let first = own.checked_add(values.count(own)?)?.checked_add(1)?;
        let count = values.count(first)?;
        self.spend(count)?;
        for i in 1..=count {
            let Some((property, v)) = self.values(values.whole(first + i)?) else {
                continue;
            };
            if (property.kind, property.form) == (406, 15)
                && let Some(Value::Text(name)) = v.0.get(1)
            {
                return Some(name.trim().to_owned());
            }
        }
        None
    }

    fn group(&mut self, group: Group) -> Result<usize, ModelError> {
        let steps = group.name.len().saturating_mul(NAME_STEPS);
        if self.out.groups.len() >= MAX_GROUPS || self.spend(steps).is_none() {
            return Err(ModelError::TooLarge("nesting"));
        }
        self.out.groups.push(group);
        Ok(self.out.groups.len() - 1)
    }

    fn solid(&mut self, id: i64, place: Place) -> Result<Option<()>, ModelError> {
        let Some((entry, values)) = self.values(id) else {
            return Ok(None);
        };
        let Some((place, voids)) = self.within(&entry, place).zip(values.count(2)) else {
            return Ok(None);
        };
        let holder = self.out.groups[place.group].name.clone();
        let name = self.name(&values, 3 + 2 * voids).unwrap_or(holder);
        self.solids += 1;
        let solid = Some(self.solids);
        let mut done = Some(());
        for k in 0..=voids {
            let at = if k == 0 { 0 } else { 1 + 2 * k };
            let group = self.group(Group {
                name: name.clone(),
                solid,
                is_void: k > 0,
            })?;
            let read = match values.whole(at) {
                Some(shell) => self.faces(shell, Place { group, ..place })?,
                None => None,
            };
            done = done.and(read);
        }
        Ok(done)
    }

    /// A shell outside of a solid.
    fn shell(&mut self, id: i64, place: Place) -> Result<Option<()>, ModelError> {
        let name = self.out.groups[place.group].name.clone();
        let group = self.group(Group {
            name,
            ..Group::default()
        })?;
        self.faces(id, Place { group, ..place })
    }

    /// The faces of a shell.
    fn faces(&mut self, id: i64, place: Place) -> Result<Option<()>, ModelError> {
        let Some((entry, values)) = self.values(id).filter(|(e, _)| e.kind == 514) else {
            return Ok(None);
        };
        let Some((place, count)) = self.within(&entry, place).zip(values.count(0)) else {
            return Ok(None);
        };
        for k in 0..count {
            let Some(face) = values.whole(1 + 2 * k) else {
                return Ok(None);
            };
            self.entity(face, place)?;
        }
        Ok(Some(()))
    }

    /// An instance of a subfigure or of a solid.
    fn instance(&mut self, id: i64, place: Place) -> Result<Option<()>, ModelError> {
        let Some((entry, values)) = self.values(id) else {
            return Ok(None);
        };
        let Some((mut place, target)) = self.within(&entry, place).zip(values.whole(0)) else {
            return Ok(None);
        };
        if entry.kind == 430 {
            self.entity(target, place)?;
            return Ok(Some(()));
        }
        let own = (values.point(1), self.values(target));
        let (Some([x, y, z]), Some((definition, parts))) = own else {
            return Ok(None);
        };
        let size = values.number(4).filter(|s| *s > 0.0).unwrap_or(1.0);
        let own = mul(&translate(x, y, z), &scale(size, size, size));
        place.matrix = mul(&place.matrix, &own);
        if definition.kind != 308 {
            return Ok(None);
        }
        let Some((mut place, count)) = self.within(&definition, place).zip(parts.count(2)) else {
            return Ok(None);
        };
        let name = match parts.0.get(1) {
            Some(Value::Text(name)) => name.trim().to_owned(),
            _ => String::new(),
        };
        place.group = self.group(Group {
            name,
            ..Group::default()
        })?;
        for k in 0..count {
            if let Some(part) = parts.whole(3 + k) {
                self.entity(part, place)?;
            }
        }
        Ok(Some(()))
    }

    /// Solids with a matrix for each.
    fn assembly(&mut self, id: i64, place: Place) -> Result<Option<()>, ModelError> {
        let Some((entry, values)) = self.values(id) else {
            return Ok(None);
        };
        let Some((place, count)) = self.within(&entry, place).zip(values.count(0)) else {
            return Ok(None);
        };
        for k in 0..count {
            let own = values.whole(1 + k).zip(values.whole(1 + count + k));
            let Some((part, matrix)) = own else {
                return Ok(None);
            };
            let placed = Entry {
                matrix,
                color: 0,
                ..entry
            };
            let Some(place) = self.within(&placed, place) else {
                return Ok(None);
            };
            self.entity(part, place)?;
        }
        Ok(Some(()))
    }

    fn face(&mut self, id: i64, place: Place) -> Result<Option<()>, ModelError> {
        let Some((surface, loops, color)) = self.outlined(id, place) else {
            return Ok(None);
        };
        if self.out.faces.len() >= MAX_FACES {
            return Err(ModelError::TooLarge("faces"));
        }
        let loops: Vec<_> = (loops.into_iter())
            .map(chained)
            .filter(|l| !l.is_empty())
            .collect();
        let is_near = |p: Vec3| p.iter().all(|v| v.abs() <= FARTHEST);
        let mut curves = loops.iter().flatten();
        if loops.is_empty() || !curves.all(|c| c.steps().iter().all(|t| is_near(c.at(*t)))) {
            return Ok(None);
        }
        self.out.faces.push(Face {
            surface,
            loops,
            color,
            group: place.group,
        });
        Ok(Some(()))
    }

    /// The surface of a face, its loops and its colour.
    fn outlined(&mut self, id: i64, place: Place) -> Option<Outlined> {
        let (entry, values) = self.values(id)?;
        let own = self.within(&entry, place)?;
        let mut loops = Vec::new();
        let surface = match entry.kind {
            510 => {
                for k in 0..values.count(1)? {
                    loops.push(self.edge_loop(values.whole(3 + k)?, own)?);
                }
                // A loop that is a point, such as the tip of a cone.
                loops.retain(|l| !l.is_empty());
                values.whole(0)?
            }
            143 => {
                for k in 0..values.count(2)? {
                    loops.push(self.boundary(values.whole(3 + k)?, own)?);
                }
                values.whole(1)?
            }
            144 => {
                let inner = (0..values.count(2)?).map(|k| values.whole(4 + k));
                let outer = values.whole(3).filter(|_| values.whole(1) == Some(1));
                for id in outer.map(Some).into_iter().chain(inner) {
                    loops.push(self.curve_on_surface(id?, own)?);
                }
                if outer.is_none() {
                    let (surface, border) = self.surface(values.whole(0)?, own)?;
                    loops.insert(0, border()?);
                    return Some((surface, loops, self.face_color(values.whole(0)?, own)));
                }
                values.whole(0)?
            }
            108 if entry.form == 1 => {
                loops.push(self.curve(values.whole(4)?, own)?);
                id
            }
            _ => {
                let (surface, border) = self.surface(id, place)?;
                return Some((surface, vec![border()?], own.color));
            }
        };
        let at = if surface == id { place } else { own };
        let (found, border) = self.surface(surface, at)?;
        if loops.is_empty() {
            loops.push(border()?);
        }
        Some((found, loops, self.face_color(surface, own)))
    }

    /// The colour of a face, or else that of its surface.
    fn face_color(&mut self, surface: i64, place: Place) -> Option<[f32; 3]> {
        let own = self.file.entry(surface).copied();
        place.color.or_else(|| self.color(&own?))
    }

    /// The outline of an entity 142, as the curve in space.
    fn curve_on_surface(&mut self, id: i64, place: Place) -> Option<Vec<Curve>> {
        let (entry, values) = self.values(id)?;
        let place = self.within(&entry, place)?;
        (entry.kind == 142).then_some(())?;
        self.curve(values.whole(3)?, place)
    }

    /// The outline of an entity 141.
    fn boundary(&mut self, id: i64, place: Place) -> Option<Vec<Curve>> {
        let (entry, values) = self.values(id)?;
        let place = self.within(&entry, place)?;
        (entry.kind == 141).then_some(())?;
        let mut out = Vec::new();
        let mut i = 4;
        for _ in 0..values.count(3)? {
            let own = self.curve(values.whole(i)?, place)?;
            out.extend(if values.whole(i + 1)? == 2 {
                back(&own)
            } else {
                own
            });
            i += 3 + values.count(i + 2)?;
        }
        Some(out)
    }

    /// The edges of an entity 508.
    fn edge_loop(&mut self, id: i64, place: Place) -> Option<Vec<Curve>> {
        let (entry, values) = self.values(id)?;
        let place = self.within(&entry, place)?;
        (entry.kind == 508).then_some(())?;
        self.spend(values.0.len())?;
        let mut out = Vec::new();
        let mut i = 1;
        for _ in 0..values.count(0)? {
            let is_vertex = values.whole(i)? == 1;
            let (list, number) = (
                values.whole(i + 1)?,
                usize::try_from(values.whole(i + 2)?).ok()?,
            );
            let is_along = values.whole(i + 3)? != 0;
            i += 5 + 2 * values.count(i + 4)?;
            if is_vertex {
                continue;
            }
            let (edges, listed) = self.values(list)?;
            (edges.kind == 504).then_some(())?;
            let place = self.within(&edges, place)?;
            let own = self.curve(listed.whole(1 + 5 * number.checked_sub(1)?)?, place)?;
            out.extend(if is_along { own } else { back(&own) });
        }
        Some(out)
    }

    /// The pieces of a curve one after the other.
    fn curve(&mut self, id: i64, place: Place) -> Option<Vec<Curve>> {
        if place.depth > MAX_DEPTH {
            return None;
        }
        let (entry, v) = self.values(id)?;
        self.spend(1 + v.0.len())?;
        let place = self.within(&entry, place)?;
        let mut out = match entry.kind {
            100 => {
                let z = v.number(0)?;
                let at = |i: usize| Some([v.number(i)?, v.number(i + 1)?, z]);
                let (center, start, end) = (at(1)?, at(3)?, at(5)?);
                let x = sub(start, center);
                let radius = length(x);
                let turn = angle(center, start, end);
                // An arc that ends where it starts is a whole circle.
                let to = if turn * radius < 1e-7 { TAU } else { turn };
                (radius > 0.0).then_some(())?;
                vec![Curve::Arc(Arc {
                    center,
                    x,
                    y: [-x[1], x[0], 0.0],
                    from: 0.0,
                    to,
                })]
            }
            102 => {
                let mut out = Vec::new();
                for k in 0..v.count(0)? {
                    let part = v.whole(1 + k)?;
                    // Points can stand between the curves.
                    if !matches!(self.file.entry(part)?.kind, 116 | 132) {
                        out.extend(self.curve(part, place)?);
                    }
                }
                return Some(out);
            }
            104 => conic(&v)?,
            106 => {
                let (width, first) = match v.whole(0)? {
                    1 => (2, 3),
                    2 => (3, 2),
                    3 => (6, 2),
                    _ => return None,
                };
                let height = if width == 2 { v.number(2)? } else { 0.0 };
                let point = |k: usize| {
                    let i = first + k * width;
                    let z = if width == 2 { height } else { v.number(i + 2)? };
                    Some([v.number(i)?, v.number(i + 1)?, z])
                };
                let points: Vec<Vec3> = (0..v.count(1)?).map(point).collect::<Option<_>>()?;
                polyline(&points)
            }
            110 if entry.form == 0 => vec![Curve::Line([v.point(0)?, v.point(3)?])],
            112 => vec![Curve::Spline(power_curve(&v)?)],
            126 => {
                let (top, degree) = (v.count(0)?, v.count(1)?);
                let knots = v.numbers(6, top + degree + 2)?;
                let first = 6 + knots.len();
                let point = |k: usize| {
                    let w = v.number(first + k)?;
                    Some(weighted(v.point(first + top + 1 + 3 * k)?, w))
                };
                let points: Vec<Weighted> = (0..=top).map(point).collect::<Option<_>>()?;
                let end = first + 4 * (top + 1);
                let range = (v.number(end)?, v.number(end + 1)?);
                let knots = Knots::new(degree, knots, points.len())?;
                vec![Curve::Spline(Spline::new(knots, points, range)?)]
            }
            _ => return None,
        };
        for curve in &mut out {
            curve.transform(&place.matrix);
        }
        let finite = |c: &Curve| c.ends().iter().flatten().all(|v| v.is_finite());
        if !out.iter().all(finite) {
            return None;
        }
        Some(out.into_iter().flat_map(Curve::simplified).collect())
    }

    /// A curve in one piece.
    fn single(&mut self, id: i64, place: Place) -> Option<Curve> {
        let mut all = self.curve(id, place)?;
        let first = all.pop()?;
        all.is_empty().then_some(first)
    }

    /// An entity 116 or 123 as a point or direction.
    fn triple(&mut self, id: i64) -> Option<Vec3> {
        let (entry, v) = self.values(id)?;
        let v = v.point(0)?;
        match entry.kind {
            116 | 123 => Some(v),
            _ => None,
        }
    }

    /// The frame of a surface that names a point, an axis and maybe a direction.
    fn axes(&mut self, [origin, axis, reference]: [Option<i64>; 3], place: Place) -> Option<Frame> {
        let m = &place.matrix;
        let origin = apply(m, self.triple(origin?)?);
        let axis = match axis.filter(|id| *id != 0) {
            Some(id) => self.triple(id)?,
            None => [0.0, 0.0, 1.0],
        };
        let axis = direction(m, axis);
        (length(axis) > 0.0).then_some(())?;
        let mut out = frame(origin, axis);
        if let Some(id) = reference.filter(|id| *id != 0) {
            let along = direction(m, self.triple(id)?);
            let across = sub(along, scaled(out.axis, dot(along, out.axis)));
            if length(across) > 1e-6 * length(along) {
                out.reference = normalize(across);
            }
        }
        Some(out)
    }

    /// A surface, and its own border for a face that names no other.
    fn surface(&mut self, id: i64, place: Place) -> Option<(Oriented, Border)> {
        if place.depth > MAX_DEPTH {
            return None;
        }
        let (entry, v) = self.values(id)?;
        self.spend(1 + v.0.len())?;
        let place = self.within(&entry, place)?;
        let m = place.matrix;
        let is_mirrored = is_mirrored(&place.matrix);
        let endless: Border = Box::new(|| None);
        let simple = |surface: Surface| Oriented {
            surface,
            is_opposed: is_mirrored,
        };
        // Where the fields of an entity 19x have its direction of reference, if its form has one.
        let aside = |i: usize| (entry.form == 1).then(|| v.whole(i)).flatten();
        let length_at = |i: usize| v.number(i).map(|r| r * place.scale()).filter(|r| *r > 0.0);
        Some(match entry.kind {
            108 => {
                let normal = v.point(0)?;
                let size = dot(normal, normal);
                (size > 0.0).then_some(())?;
                let origin = apply(&m, scaled(normal, v.number(3)? / size));
                let plane = frame(origin, direction(&m, normal));
                (simple(Surface::Plane(plane)), endless)
            }
            190 => {
                let plane = self.axes([v.whole(0), v.whole(1), aside(2)], place)?;
                (simple(Surface::Plane(plane)), endless)
            }
            192 => {
                let frame = self.axes([v.whole(0), v.whole(1), aside(3)], place)?;
                let radius = length_at(2)?;
                (simple(Surface::Cylinder { frame, radius }), endless)
            }
            194 => {
                let frame = self.axes([v.whole(0), v.whole(1), aside(4)], place)?;
                let half_angle = v.number(3)?.to_radians();
                (0.0 < half_angle && half_angle < PI / 2.0).then_some(())?;
                let radius = v.number(2)? * place.scale();
                let cone = Surface::Cone {
                    frame,
                    radius,
                    half_angle,
                };
                ((radius >= 0.0).then(|| simple(cone))?, endless)
            }
            196 => {
                let axis = (entry.form == 1).then(|| v.whole(2)).flatten();
                let frame = self.axes([v.whole(0), axis, aside(3)], place)?;
                let radius = length_at(1)?;
                (simple(Surface::Sphere { frame, radius }), endless)
            }
            198 => {
                let frame = self.axes([v.whole(0), v.whole(1), aside(4)], place)?;
                let (major, minor) = (length_at(2)?, length_at(3)?);
                (major > minor).then_some(())?;
                let torus = Surface::Torus {
                    frame,
                    major,
                    minor,
                };
                (simple(torus), endless)
            }
            114 => bordered(power_surface(&v, &m)?),
            118 => {
                let a = self.single(v.whole(0)?, place)?;
                let b = self.single(v.whole(1)?, place)?;
                let b = if v.whole(2)? == 1 { b.reversed() } else { b };
                bordered(SplineSurface::ruled(&a.spline()?, &b.spline()?))
            }
            120 => {
                let Curve::Line([from, to]) = self.single(v.whole(0)?, place)? else {
                    return None;
                };
                let axis = sub(to, from);
                (length(axis) > 0.0).then_some(())?;
                // Left about the axis is right about its picture in a mirror.
                let axis = frame(from, axis.map(|v| if is_mirrored { -v } else { v }));
                let curve = self.single(v.whole(1)?, place)?;
                let turn = (v.number(2)?, v.number(3)?);
                let surface = Oriented::revolved(&curve, axis);
                (
                    surface,
                    Box::new(move || turned_border(&curve, &axis, turn)),
                )
            }
            122 => {
                let curve = self.single(v.whole(0)?, place)?;
                let along = sub(apply(&m, v.point(1)?), curve.ends()[0]);
                let a = curve.spline()?;
                let mut b = a.clone();
                b.transform(&translate(along[0], along[1], along[2]));
                bordered(SplineSurface::ruled(&a, &b))
            }
            128 => bordered(spline_surface(&v, &m)?),
            140 => {
                let (base, _) = self.surface(v.whole(4)?, place)?;
                let toward = direction(&m, v.point(0)?);
                let by = v.number(3)? * place.scale();
                (offset(&base, toward, by)?, endless)
            }
            _ => return None,
        })
    }
}

/// A surface, the loops of a face on it, and the colour of that.
type Outlined = (Oriented, Vec<Vec<Curve>>, Option<[f32; 3]>);

/// Gives the border of a surface that has one.
type Border = Box<dyn FnOnce() -> Option<Vec<Curve>>>;

/// A spline surface with its four sides, to the left about its normal.
fn bordered(surface: SplineSurface) -> (Oriented, Border) {
    let sides = [
        surface.row_edge(false),
        surface.column_edge(true),
        surface.row_edge(true).reversed(),
        surface.column_edge(false).reversed(),
    ];
    let border = move || {
        let sides = sides.into_iter().map(Curve::Spline);
        Some(sides.flat_map(Curve::simplified).collect())
    };
    (Oriented::of_spline(surface), Box::new(border))
}

/// The border of the surface that a curve makes when it turns from one angle to another.
fn turned_border(curve: &Curve, axis: &Frame, (from, to): (f64, f64)) -> Option<Vec<Curve>> {
    (to > from && to - from <= TAU + 1e-6).then_some(())?;
    let at = |angle: f64| {
        let mut out = curve.clone();
        // The matrix of the turn, from where it takes the origin and the unit vectors.
        let origin = turned(axis, [0.0; 3], angle);
        let side = |k: usize| {
            let mut unit = [0.0; 3];
            unit[k] = 1.0;
            sub(turned(axis, unit, angle), origin)
        };
        let ([a, b, c], o) = ([side(0), side(1), side(2)], origin);
        out.transform(&[
            a[0], a[1], a[2], 0.0, b[0], b[1], b[2], 0.0, c[0], c[1], c[2], 0.0, o[0], o[1], o[2],
            1.0,
        ]);
        out
    };
    let around = |p: Vec3| {
        let height = dot(sub(p, axis.origin), axis.axis);
        let center = add(axis.origin, scaled(axis.axis, height));
        let x = sub(p, center);
        Curve::Arc(Arc {
            center,
            x,
            y: cross(axis.axis, x),
            from,
            to,
        })
    };
    let [start, end] = curve.ends();
    Some(vec![
        at(from),
        around(end),
        at(to).reversed(),
        around(start).reversed(),
    ])
}

/// The surface at a distance, on the side that `toward` points to.
fn offset(base: &Oriented, toward: Vec3, by: f64) -> Option<Oriented> {
    let Surface::Plane(frame) = base.surface else {
        return None;
    };
    let side = dot(frame.axis, toward).signum();
    Some(Oriented {
        surface: Surface::Plane(Frame {
            origin: add(frame.origin, scaled(frame.axis, side * by)),
            ..frame
        }),
        is_opposed: base.is_opposed,
    })
}

/// From `a` to the left to `b`, seen from above.
fn angle(center: Vec3, a: Vec3, b: Vec3) -> f64 {
    let [a, b] = [a, b].map(|p| (p[1] - center[1]).atan2(p[0] - center[0]));
    (b - a).rem_euclid(TAU)
}

fn back(curves: &[Curve]) -> Vec<Curve> {
    curves.iter().rev().map(Curve::reversed).collect()
}

/// A loop in which each curve starts where the one before it ends. One that runs the other way is
/// turned, and a gap that no sewing closes gets a line.
fn chained(curves: Vec<Curve>) -> Vec<Curve> {
    let size = |c: &Curve| {
        c.steps()
            .windows(2)
            .map(|w| distance(c.at(w[0]), c.at(w[1])))
            .sum::<f64>()
    };
    let mut curves: Vec<Curve> = curves.into_iter().filter(|c| size(c) > 1e-6).collect();
    let near = |p: Vec3, c: &Curve| {
        c.ends()
            .map(|e| distance(p, e))
            .into_iter()
            .fold(f64::INFINITY, f64::min)
    };
    if let [first, second, ..] = curves.as_mut_slice() {
        let [start, end] = first.ends();
        if near(end, second) > near(start, second) + 1e-3 {
            *first = first.reversed();
        }
    }
    let mut out: Vec<Curve> = Vec::with_capacity(curves.len());
    let close = |out: &mut Vec<Curve>, from: Vec3, to: Vec3| {
        if distance(from, to) > super::sew::WIDEST {
            out.push(Curve::Line([from, to]));
        }
    };
    for curve in curves {
        let Some(last) = out.last().map(|c| c.ends()[1]) else {
            out.push(curve);
            continue;
        };
        let [start, end] = curve.ends();
        let curve = if distance(last, end) + 1e-3 < distance(last, start) {
            curve.reversed()
        } else {
            curve
        };
        close(&mut out, last, curve.ends()[0]);
        out.push(curve);
    }
    if let (Some(first), Some(last)) = (out.first(), out.last()) {
        let (from, to) = (last.ends()[1], first.ends()[0]);
        close(&mut out, from, to);
    }
    out
}

/// An entity 104: the part of `Ax² + Bxy + Cy² + Dx + Ey + F = 0` between two points.
fn conic(v: &Values) -> Option<Vec<Curve>> {
    let k = v.numbers(0, 6)?;
    let [a, b, c, d, e, f] = *k.first_chunk::<6>()?;
    let z = v.number(6)?;
    let at = |i: usize| Some([v.number(i)?, v.number(i + 1)?, z]);
    let (start, end) = (at(7)?, at(9)?);
    let bend = 4.0 * a * c - b * b;
    let size = a.abs().max(b.abs()).max(c.abs());
    if bend > 1e-9 * size * size {
        let x = (b * e - 2.0 * c * d) / bend;
        let y = (b * d - 2.0 * a * e) / bend;
        // The value at the centre.
        let level = -(f + f64::midpoint(d * x, e * y));
        let turn = 0.5 * b.atan2(a - c);
        let (s, t) = turn.sin_cos();
        let along = a * t * t + b * s * t + c * s * s;
        let across = a * s * s - b * s * t + c * t * t;
        let (p, q) = ((level / along).sqrt(), (level / across).sqrt());
        (p.is_finite() && q.is_finite() && p > 0.0 && q > 0.0).then_some(())?;
        let center = [x, y, z];
        let parameter = |r: Vec3| {
            let (dx, dy) = (r[0] - x, r[1] - y);
            ((dy * t - dx * s) / q).atan2((dx * t + dy * s) / p)
        };
        let from = parameter(start);
        let sweep = (parameter(end) - from).rem_euclid(TAU);
        let sweep = if sweep * p.max(q) < 1e-7 { TAU } else { sweep };
        return Some(vec![Curve::Arc(Arc {
            center,
            x: [p * t, p * s, 0.0],
            y: [-q * s, q * t, 0.0],
            from,
            to: from + sweep,
        })]);
    }
    // A parabola or hyperbola is one rational piece. Its middle control point is where the tangents
    // at both ends meet.
    let slope = |r: Vec3| [2.0 * a * r[0] + b * r[1] + d, b * r[0] + 2.0 * c * r[1] + e];
    let (m, n) = (slope(start), slope(end));
    let (g, h) = (
        m[0] * start[0] + m[1] * start[1],
        n[0] * end[0] + n[1] * end[1],
    );
    let det = m[0] * n[1] - m[1] * n[0];
    let corner = [(g * n[1] - m[1] * h) / det, (m[0] * h - g * n[0]) / det, z];
    corner[0].is_finite().then_some(())?;
    corner[1].is_finite().then_some(())?;
    let middle = scaled(add(start, end), 0.5);
    // Where the way from the middle of the chord to the corner crosses the curve.
    let value =
        |r: Vec3| a * r[0] * r[0] + b * r[0] * r[1] + c * r[1] * r[1] + d * r[0] + e * r[1] + f;
    let to = |t: f64| add(middle, scaled(sub(corner, middle), t));
    let (at_middle, at_corner) = (value(middle), value(corner));
    (at_middle * at_corner < 0.0).then_some(())?;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..100 {
        let t = f64::midpoint(low, high);
        if value(to(t)) * at_middle > 0.0 {
            low = t;
        } else {
            high = t;
        }
    }
    let points = vec![
        weighted(start, 1.0),
        weighted(corner, low / (1.0 - low)),
        weighted(end, 1.0),
    ];
    let knots = Knots::new(2, vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], 3)?;
    Some(vec![Curve::Spline(Spline::new(knots, points, (0.0, 1.0))?)])
}

/// The control points of a cubic from its coefficients, over a piece of this length.
fn bezier(c: [Vec3; 4], length: f64) -> [Vec3; 4] {
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| scaled(c[i], length.powi(i as i32)));
    let sum = |parts: [Vec3; 4], k: [f64; 4]| -> Vec3 {
        std::array::from_fn(|i| (0..4).map(|j| parts[j][i] * k[j]).sum())
    };
    let third = 1.0 / 3.0;
    [
        a,
        sum([a, b, c, d], [1.0, third, 0.0, 0.0]),
        sum([a, b, c, d], [1.0, 2.0 * third, third, 0.0]),
        sum([a, b, c, d], [1.0; 4]),
    ]
}

/// The knots of cubic pieces that meet at these parameters.
fn cubic_knots(breaks: &[f64]) -> Option<Knots> {
    let last = breaks.len().checked_sub(1)?;
    let knots = (breaks.iter().enumerate())
        .flat_map(|(i, t)| std::iter::repeat_n(*t, if i == 0 || i == last { 4 } else { 3 }));
    Knots::new(3, knots.collect(), 3 * last + 1)
}

/// An entity 112: pieces of cubics by their coefficients.
fn power_curve(v: &Values) -> Option<Spline> {
    let count = v.count(3)?;
    let breaks = v.numbers(4, count + 1)?;
    let first = 4 + breaks.len();
    let mut points: Vec<Weighted> = Vec::new();
    for (piece, ends) in breaks.windows(2).enumerate() {
        let k = v.numbers(first + 12 * piece, 12)?;
        let c = [0, 1, 2, 3].map(|i| [k[i], k[4 + i], k[8 + i]]);
        let own = bezier(c, ends[1] - ends[0]);
        points.extend(
            own.iter()
                .skip(usize::from(piece > 0))
                .map(|p| weighted(*p, 1.0)),
        );
    }
    let knots = cubic_knots(&breaks)?;
    let range = knots.range();
    Spline::new(knots, points, range)
}

/// An entity 114: patches of cubics by their coefficients.
fn power_surface(v: &Values, m: &Mat4) -> Option<SplineSurface> {
    let (rows, columns) = (v.count(2)?, v.count(3)?);
    let us = v.numbers(4, rows + 1)?;
    let vs = v.numbers(5 + rows, columns + 1)?;
    let first = 6 + rows + columns;
    // All patches are there before there is room for them.
    let patches = (rows.checked_sub(1)?.checked_mul(columns + 1)?).checked_add(columns)?;
    v.0.get(
        first
            .checked_add(patches.checked_mul(48)?)?
            .checked_sub(1)?,
    )?;
    let mut points = vec![vec![[0.0; 4]; 3 * columns + 1]; 3 * rows + 1];
    for i in 0..rows {
        for j in 0..columns {
            // Behind the patches of each row there is one that has no meaning.
            let at = first + 48 * (i * (columns + 1) + j);
            let k = v.numbers(at, 48)?;
            // First along u for each power of v, then along v.
            let along = [0, 1, 2, 3].map(|q| {
                let c = [0, 1, 2, 3].map(|p| [0, 16, 32].map(|axis| k[axis + 4 * q + p]));
                bezier(c, us[i + 1] - us[i])
            });
            for p in 0..4 {
                let across = bezier([0, 1, 2, 3].map(|q| along[q][p]), vs[j + 1] - vs[j]);
                for (q, point) in across.into_iter().enumerate() {
                    points[3 * i + p][3 * j + q] = weighted(apply(m, point), 1.0);
                }
            }
        }
    }
    let (u, v) = (cubic_knots(&us)?, cubic_knots(&vs)?);
    let ranges = [u.range(), v.range()];
    SplineSurface::new(u, v, points, ranges)
}

/// An entity 128.
fn spline_surface(v: &Values, m: &Mat4) -> Option<SplineSurface> {
    let (rows, columns) = (v.count(0)? + 1, v.count(1)? + 1);
    let (p, q) = (v.count(2)?, v.count(3)?);
    let us = v.numbers(9, rows + p + 1)?;
    let vs = v.numbers(9 + us.len(), columns + q + 1)?;
    let weights = 9 + us.len() + vs.len();
    let count = rows.checked_mul(columns)?;
    let places = weights.checked_add(count)?;
    let point = |i: usize, j: usize| {
        let k = i + j * rows;
        Some(weighted(
            apply(m, v.point(places + 3 * k)?),
            v.number(weights + k)?,
        ))
    };
    let points: Option<Vec<Vec<Weighted>>> = (0..rows)
        .map(|i| (0..columns).map(|j| point(i, j)).collect())
        .collect();
    let end = places + 3 * count;
    let range = |i: usize| Some((v.number(end + i)?, v.number(end + i + 1)?));
    let (u, w) = (Knots::new(p, us, rows)?, Knots::new(q, vs, columns)?);
    SplineSurface::new(u, w, points?, [range(0)?, range(2)?])
}
