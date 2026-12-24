//! Records the geometry kernel misreads, put into a form it reads as the standard means them.

use std::collections::{HashMap, HashSet};

use truck_stepio::r#in::ruststep::ast::{EntityInstance, Name, Parameter, Record};

use super::{Index, args, as_f64, as_ref, refs, usable_direction, usable_reference};

/// Longest chain of curves followed to the one an edge runs along.
const MAX_CHAIN: usize = 32;

/// Whether a parameter is `.F.`.
pub(super) fn is_false(p: Option<&Parameter>) -> bool {
    matches!(p, Some(Parameter::Enumeration(v)) if v == "F")
}

/// Leaves of each curve what meshing needs.
///
/// A surface curve carries a spatial curve and alternate representations in the UV systems of
/// adjacent faces. Meshing operates in XYZ. Following a p-curve instead can require solving for
/// endpoints on a different seam or extending a periodic spline beyond its valid knots, and one
/// on a surface the kernel does not know would cost the edge although nothing uses it. An
/// intersection curve is a surface curve under another name.
///
/// An edge has its trim in its vertices, so that a trimmed curve stands for its basis curve,
/// turned when it runs against it. The edges that lost a trim are returned.
pub(super) fn simplify_curves(entities: &mut [EntityInstance]) -> HashSet<u64> {
    // The curve each surface or trimmed curve runs along, whether in its direction, and whether
    // it trims it.
    let mut along: HashMap<u64, (u64, bool, bool)> = HashMap::new();
    for entity in entities.iter_mut() {
        let EntityInstance::Simple { id, record } = entity else {
            continue;
        };
        let Parameter::List(a) = &mut record.parameter else {
            continue;
        };
        let Some(curve) = a.get(1).and_then(as_ref) else {
            continue;
        };
        match record.name.as_str() {
            "SURFACE_CURVE" | "SEAM_CURVE" | "INTERSECTION_CURVE" if a.len() == 4 => {
                if record.name == "INTERSECTION_CURVE" {
                    "SURFACE_CURVE".clone_into(&mut record.name);
                }
                a[2] = Parameter::List(Vec::new());
                a[3] = Parameter::Enumeration("CURVE_3D".to_owned());
                along.insert(*id, (curve, true, false));
            }
            "TRIMMED_CURVE" => {
                along.insert(*id, (curve, !is_false(a.get(4)), true));
            }
            _ => {}
        }
    }
    if along.is_empty() {
        return HashSet::new();
    }
    let follow = |start: u64| {
        let mut at = (start, true, false);
        for _ in 0..MAX_CHAIN {
            let Some(&(next, same, trims)) = along.get(&at.0) else {
                return Some(at);
            };
            at = (next, at.1 == same, at.2 || trims);
        }
        None
    };
    let mut trimmed = HashSet::new();
    for entity in entities {
        let EntityInstance::Simple { id, record } = entity else {
            continue;
        };
        let Parameter::List(a) = &mut record.parameter else {
            continue;
        };
        let (place, edge) = match record.name.as_str() {
            "EDGE_CURVE" => (3, true),
            "SURFACE_OF_LINEAR_EXTRUSION" | "SURFACE_OF_REVOLUTION" => (1, false),
            _ => continue,
        };
        let Some(start) = a.get(place).and_then(as_ref) else {
            continue;
        };
        let Some((curve, same, trims)) = follow(start).filter(|(curve, ..)| *curve != start) else {
            continue;
        };
        if edge {
            if !same {
                let turned = if is_false(a.get(4)) { "T" } else { "F" };
                if let Some(sense) = a.get_mut(4) {
                    *sense = Parameter::Enumeration(turned.to_owned());
                }
            }
            if trims {
                trimmed.insert(*id);
            }
        } else if !same {
            // Its surface would face the other way.
            continue;
        }
        a[place] = Parameter::Ref(Name::Entity(curve));
    }
    trimmed
}

/// STEP cones use the representation's plane-angle unit. The geometry
/// kernel always calls `tan()` with radians. Only convert when the assigned
/// 3D contexts agree, since a degree definition also references a radian.
pub(super) fn normalize_cone_angles(entities: &mut [EntityInstance]) {
    let cone = |record: &Record| record.name == "CONICAL_SURFACE";
    if !entities
        .iter()
        .any(|e| matches!(e,EntityInstance::Simple{record,..} if cone(record)))
    {
        return;
    }
    let degrees = angles_are_degrees(&Index::new(entities));
    if degrees {
        for entity in entities {
            if let EntityInstance::Simple { record, .. } = entity
                && cone(record)
                && let Parameter::List(a) = &mut record.parameter
                && let Some(angle) = a.get(3).and_then(as_f64)
            {
                a[3] = Parameter::Real(angle.to_radians());
            }
        }
    }
}

/// Whether every 3D context of the file measures plane angles in degrees.
pub(super) fn angles_are_degrees(index: &Index) -> bool {
    let mut degrees = false;
    for &id in index.records.keys() {
        let Some(context) = index.record(id, "GEOMETRIC_REPRESENTATION_CONTEXT") else {
            continue;
        };
        if !matches!(args(context).first(), Some(Parameter::Integer(3))) {
            continue;
        }
        let Some(assigned) = index.record(id, "GLOBAL_UNIT_ASSIGNED_CONTEXT") else {
            continue;
        };
        let mut units = Vec::new();
        refs(&assigned.parameter, &mut units);
        for unit in units {
            if index.record(unit, "PLANE_ANGLE_UNIT").is_none() {
                continue;
            }
            let label = index
                .record(unit, "CONVERSION_BASED_UNIT")
                .and_then(|r| args(r).first());
            if !matches!(label,
                Some(Parameter::String(name)) if name.trim().eq_ignore_ascii_case("degree"))
            {
                return false;
            }
            degrees = true;
        }
    }
    degrees
}

/// Makes the directions of the file usable by the kernel, which takes them as they are written:
/// the length of a `DIRECTION` means nothing in STEP, but would scale the geometry, and a
/// placement without a usable reference direction gets NaN for a frame, on which the mesher
/// allocates without end.
///
/// - Directions become unit vectors.
/// - An axis or reference direction of an `AXIS2_PLACEMENT_3D` that is zero, not finite or, for
///   the reference, parallel to the axis is dropped (`$`), so that its default applies.
/// - The default reference direction is X, and Y where the axis is X, which the kernel misses.
pub(super) fn normalize_directions(entities: &mut Vec<EntityInstance>) {
    for entity in entities.iter_mut() {
        if let EntityInstance::Simple { record, .. } = entity
            && record.name == "DIRECTION"
            && let Parameter::List(a) = &mut record.parameter
            && let Some(Parameter::List(ratios)) = a.get_mut(1)
        {
            make_unit(ratios);
        }
    }
    let fixes: HashMap<u64, Fix> = {
        let index = Index::new(entities);
        index
            .records
            .keys()
            .filter_map(|&id| {
                let a = args(index.record(id, "AXIS2_PLACEMENT_3D")?);
                let axis = index.direction(a.get(2));
                let drop_axis = axis.is_some_and(|z| !usable_direction(z));
                let axis = axis.filter(|_| !drop_axis).unwrap_or([0.0, 0.0, 1.0]);
                let given = index.direction(a.get(3));
                let usable = given.is_some_and(|x| usable_reference(axis, x));
                let fix = Fix {
                    drop_axis,
                    drop_reference: given.is_some() && !usable,
                    along_y: !usable && !usable_reference(axis, [1.0, 0.0, 0.0]),
                };
                (fix.drop_axis || fix.drop_reference || fix.along_y).then_some((id, fix))
            })
            .collect()
    };
    if fixes.is_empty() {
        return;
    }
    let y = fixes
        .values()
        .any(|f| f.along_y)
        .then(|| add_direction(entities, [0.0, 1.0, 0.0]));
    for entity in entities {
        if let EntityInstance::Simple { id, record } = entity
            && let Some(fix) = fixes.get(id)
            && record.name == "AXIS2_PLACEMENT_3D"
            && let Parameter::List(a) = &mut record.parameter
        {
            if fix.drop_axis
                && let Some(p) = a.get_mut(2)
            {
                *p = Parameter::NotProvided;
            }
            if (fix.drop_reference || fix.along_y)
                && let Some(p) = a.get_mut(3)
            {
                *p = y
                    .filter(|_| fix.along_y)
                    .map_or(Parameter::NotProvided, |y| Parameter::Ref(Name::Entity(y)));
            }
        }
    }
}

/// What to change in an `AXIS2_PLACEMENT_3D`.
struct Fix {
    drop_axis: bool,
    drop_reference: bool,
    /// Give it Y as its reference direction.
    along_y: bool,
}

/// Scales two or three direction ratios to unit length, unless they have it (nearly), or none.
fn make_unit(ratios: &mut [Parameter]) {
    let Some(v) = ratios.iter().map(as_f64).collect::<Option<Vec<f64>>>() else {
        return;
    };
    // The largest part first, so that its square stays in range.
    let largest = v.iter().fold(0.0_f64, |m, c| m.max(c.abs()));
    let length = largest * v.iter().map(|c| (c / largest).powi(2)).sum::<f64>().sqrt();
    if length.is_finite() && length >= 1e-9 && (length - 1.0).abs() > 1e-9 {
        for (ratio, c) in ratios.iter_mut().zip(v) {
            *ratio = Parameter::Real(c / largest / (length / largest));
        }
    }
}

/// Adds a `DIRECTION` under a free id.
fn add_direction(entities: &mut Vec<EntityInstance>, [x, y, z]: [f64; 3]) -> u64 {
    let used: HashSet<u64> = entities
        .iter()
        .map(|e| match e {
            EntityInstance::Simple { id, .. } | EntityInstance::Complex { id, .. } => *id,
        })
        .collect();
    let id = (1..=u64::MAX).find(|id| !used.contains(id)).unwrap_or(0);
    entities.push(EntityInstance::Simple {
        id,
        record: Record {
            name: "DIRECTION".to_owned(),
            parameter: Parameter::List(vec![
                Parameter::String(String::new()),
                Parameter::List([x, y, z].map(Parameter::Real).to_vec()),
            ]),
        },
    });
    id
}
