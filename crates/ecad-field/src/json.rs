//! How data with rules of its own is written and read (feature `serde`). What is read goes through
//! the constructors, so that bad data is an error and not a broken value.

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize, Serializer};

use crate::geometry::V3;
use crate::{
    ColorScale, FieldError, Grid2, Grid3, Interpolation, Mapping, Palette, Plane, Reading, Samples,
    Validity, Value,
};

/// A palette as it is read. The colours of a host are written, but only the host has them for as
/// long as it runs.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NamedPalette {
    Viridis,
    Magma,
    Diverging,
    Cyclic,
    Custom(IgnoredAny),
}

impl TryFrom<NamedPalette> for Palette {
    type Error = &'static str;

    fn try_from(p: NamedPalette) -> Result<Self, Self::Error> {
        Ok(match p {
            NamedPalette::Viridis => Self::Viridis,
            NamedPalette::Magma => Self::Magma,
            NamedPalette::Diverging => Self::Diverging,
            NamedPalette::Cyclic => Self::Cyclic,
            NamedPalette::Custom(_) => {
                return Err("a custom palette is set by the program and cannot be read");
            }
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RawScale {
    mapping: Mapping,
    range: (f32, f32),
    palette: Palette,
    #[serde(default)]
    unit: String,
    opacity: f32,
    #[serde(default)]
    isolines: Option<f32>,
}

impl Serialize for ColorScale {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        RawScale {
            mapping: self.mapping(),
            range: self.range(),
            palette: self.palette(),
            unit: self.unit().to_owned(),
            opacity: self.opacity(),
            isolines: self.isolines(),
        }
        .serialize(s)
    }
}

impl TryFrom<RawScale> for ColorScale {
    type Error = FieldError;

    fn try_from(r: RawScale) -> Result<Self, FieldError> {
        let (lo, hi) = r.range;
        let scale = match r.mapping {
            Mapping::Linear => Self::linear(lo, hi),
            Mapping::Log => Self::log(lo, hi),
            Mapping::Symmetric => Self::symmetric(hi),
            Mapping::Cyclic { period } => Self::cyclic(lo, period),
        }?;
        // The other bound follows from the mapping.
        if scale.range() != r.range {
            return Err(FieldError::Range);
        }
        scale
            .with_palette(r.palette)
            .with_unit(r.unit)
            .with_opacity(r.opacity)?
            .with_isolines(r.isolines)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RawPlane {
    origin: V3,
    u: V3,
    v: V3,
}

impl Serialize for Plane {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        RawPlane {
            origin: self.origin(),
            u: self.u(),
            v: self.v(),
        }
        .serialize(s)
    }
}

impl TryFrom<RawPlane> for Plane {
    type Error = FieldError;

    fn try_from(r: RawPlane) -> Result<Self, FieldError> {
        Self::with_axes(r.origin, r.u, r.v)
    }
}

/// Samples, 0 where there is no value. Those of a moment of a cycle are the numbers of it.
#[derive(Serialize, Deserialize)]
pub(crate) struct RawSamples<T> {
    values: Vec<T>,
    /// Left out when every value counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    validity: Option<Vec<Validity>>,
}

impl<T: Value + Serialize> Serialize for Samples<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let validity: Vec<_> = self.iter().map(Reading::validity).collect();
        RawSamples {
            values: self.iter().map(|r| r.value().unwrap_or_default()).collect(),
            validity: validity
                .iter()
                .any(|v| *v != Validity::Valid)
                .then_some(validity),
        }
        .serialize(s)
    }
}

impl<T: Value> TryFrom<RawSamples<T>> for Samples<T> {
    type Error = FieldError;

    fn try_from(r: RawSamples<T>) -> Result<Self, FieldError> {
        match r.validity {
            Some(validity) => Self::with_validity(r.values, validity),
            None => Ok(Self::new(r.values)),
        }
    }
}

/// A flat grid or one in space.
#[derive(Deserialize)]
#[serde(bound(
    deserialize = "T: Value + Deserialize<'de>, [usize; N]: Deserialize<'de>, [V3; N]: Deserialize<'de>"
))]
pub(crate) struct RawGrid<T, const N: usize> {
    size: [usize; N],
    origin: V3,
    step: [V3; N],
    samples: Samples<T>,
    #[serde(default)]
    interpolation: Interpolation,
}

/// [`RawGrid`] as it is written, without a copy of the samples.
#[derive(Serialize)]
#[serde(bound(serialize = "T: Value + Serialize, [usize; N]: Serialize, [V3; N]: Serialize"))]
struct GridForm<'a, T, const N: usize> {
    size: [usize; N],
    origin: V3,
    step: [V3; N],
    samples: &'a Samples<T>,
    interpolation: Interpolation,
}

impl<T: Value + Serialize> Serialize for Grid2<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        GridForm {
            size: self.size(),
            origin: self.origin(),
            step: self.step(),
            samples: self.samples(),
            interpolation: self.interpolation,
        }
        .serialize(s)
    }
}

impl<T: Value + Serialize> Serialize for Grid3<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        GridForm {
            size: self.size(),
            origin: self.origin(),
            step: self.step(),
            samples: self.samples(),
            interpolation: self.interpolation,
        }
        .serialize(s)
    }
}

impl<T: Value> TryFrom<RawGrid<T, 2>> for Grid2<T> {
    type Error = FieldError;

    fn try_from(r: RawGrid<T, 2>) -> Result<Self, FieldError> {
        let grid = Self::new(r.size, r.origin, r.step, r.samples)?;
        Ok(grid.with_interpolation(r.interpolation))
    }
}

impl<T: Value> TryFrom<RawGrid<T, 3>> for Grid3<T> {
    type Error = FieldError;

    fn try_from(r: RawGrid<T, 3>) -> Result<Self, FieldError> {
        let grid = Self::new(r.size, r.origin, r.step, r.samples)?;
        Ok(grid.with_interpolation(r.interpolation))
    }
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::{Value as Json, from_value, json, to_value};

    use super::*;
    use crate::{Extreme, Hotspot, ProfilePoint, Spacing, Stats, hotspots, profile};

    /// The same value after a trip through text.
    fn again<V: Serialize + DeserializeOwned>(v: &V) -> V {
        let text = serde_json::to_string(v).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn block() -> Grid3 {
        let readings = (0..8_u8).map(|i| match i {
            3 => Reading::None(Validity::Masked),
            i => Reading::Value(f32::from(i) / 7.0),
        });
        let step = [[0.1, 0.0, 0.0], [0.0, 0.3, 0.0], [0.0, 0.1, 1.0]];
        Grid3::new(
            [2; 3],
            [1.0, 2.0, 3.0],
            step,
            Samples::from_readings(readings),
        )
        .unwrap()
        .with_interpolation(Interpolation::Nearest)
    }

    /// PV-FIELD-1.9: scales, planes and grids are the same after a trip through JSON.
    #[test]
    fn data_survives_json() {
        let scales = [
            ColorScale::linear(-0.1, 0.7).unwrap(),
            ColorScale::log(1e-3, 10.0).unwrap(),
            ColorScale::symmetric(0.3).unwrap(),
            ColorScale::cyclic(-180.1, 360.0).unwrap(),
        ];
        for scale in scales {
            let scale = scale
                .with_palette(Palette::Magma)
                .with_unit("mT")
                .with_opacity(0.4)
                .and_then(|s| s.with_isolines(Some(3.0)))
                .unwrap();
            assert_eq!(again(&scale), scale);
        }
        let plane = Plane::across([0.1, 0.2, 0.3], [0.3, -0.2, 0.7]).unwrap();
        assert_eq!(again(&plane), plane);

        let volume = block();
        let back = again(&volume);
        assert_eq!(
            (back.size(), back.origin()),
            (volume.size(), volume.origin())
        );
        assert_eq!(back.step(), volume.step());
        assert_eq!(back.interpolation, Interpolation::Nearest);
        let read = |s: &Samples| s.iter().collect::<Vec<_>>();
        assert_eq!(read(back.samples()), read(volume.samples()));

        let field = Samples::new(vec![[1.0_f32, 2.0, 3.0], [f32::NAN, 0.0, 0.0]]);
        let steps = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let flat = Grid2::new([2, 1], [0.0; 3], steps, field).unwrap();
        let back = again(&flat);
        assert_eq!(back.samples().get(0), Reading::Value([1.0, 2.0, 3.0]));
        assert_eq!(back.samples().get(1), Reading::None(Validity::NotFinite));
    }

    /// PV-FIELD-1.9: a host sends on what it found.
    #[test]
    fn results_survive_json() {
        let volume = block();
        let positions: Vec<_> = (0..8).filter_map(|i| volume.position(i)).collect();
        let found = hotspots(&positions, volume.samples(), Extreme::Highest, 3, 0.0).unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(again::<Vec<Hotspot>>(&found), found);
        let path = [positions[0], positions[3], positions[7]];
        let line = profile(&volume, &path, Spacing::Count(5)).unwrap();
        assert_eq!(again::<Vec<ProfilePoint>>(&line), line);
        let written = to_value(&line).unwrap();
        assert!(
            written
                .to_string()
                .contains(r#""reading":{"none":"masked"}"#),
            "{written}"
        );
        let stats = Stats::of(volume.samples().iter());
        assert_eq!(again(&stats), stats);
        let ticks = ColorScale::linear(0.0, 1.0).unwrap().ticks(5);
        assert_eq!(again(&ticks), ticks);
    }

    /// PV-FIELD-1.9: what a constructor refuses cannot be read either.
    #[test]
    fn bad_data_is_an_error() {
        let refused = |v: Result<(), serde_json::Error>, why: &FieldError| {
            let e = v.unwrap_err().to_string();
            assert!(e.contains(&why.to_string()), "{e}");
        };
        let mut grid = to_value(block()).unwrap();
        grid["size"] = json!([2, 2, 3]);
        let length = FieldError::Length {
            expected: 12,
            got: 8,
        };
        refused(from_value::<Grid3>(grid).map(drop), &length);
        let skew = json!({"origin": [0, 0, 0], "u": [1, 0, 0], "v": [1, 1, 0]});
        refused(from_value::<Plane>(skew).map(drop), &FieldError::Transform);
        let scale = |mapping: Json, range: Json| {
            let v = json!({"mapping": mapping, "range": range, "palette": "viridis", "opacity": 1});
            from_value::<ColorScale>(v).map(drop)
        };
        assert!(scale(json!("linear"), json!([0, 1])).is_ok());
        refused(scale(json!("log"), json!([0, 1])), &FieldError::Range);
        refused(scale(json!("symmetric"), json!([0, 1])), &FieldError::Range);
        let short = json!({"values": [1.0, 2.0], "validity": ["valid"]});
        let length = FieldError::Length {
            expected: 2,
            got: 1,
        };
        refused(from_value::<Samples>(short).map(drop), &length);
        let own = to_value(Palette::Custom(&[[1, 2, 3], [4, 5, 6]])).unwrap();
        assert_eq!(own, json!({"custom": [[1, 2, 3], [4, 5, 6]]}));
        let e = from_value::<Palette>(own).unwrap_err().to_string();
        assert!(e.contains("custom palette"), "{e}");
    }
}
