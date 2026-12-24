//! How requests and reports are written as JSON (feature `serde`), where that differs from
//! the types: layers by their key, a frame in the axes of its request, and the size of a frame
//! spec that names none.

use ecad_draw::Pt;
use ecad_model::Layer;
use ecad_model::layer::Side;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::frame::{DEFAULT_SIDE, DEFAULT_SIDE_FIXED_SCALE};
use crate::{Frame, FrameSpec};

/// A layer written as its [`Layer::key`]. It is read from the key or from the form in which the
/// model saves layers.
struct Keyed(Layer);

/// The layer whose key is `key`.
fn from_key(key: &str) -> Option<Layer> {
    let sides = [Side::Top, Side::Bottom].into_iter().flat_map(|s| {
        [
            Layer::Silkscreen(s),
            Layer::SolderMask(s),
            Layer::SolderPaste(s),
            Layer::Adhesive(s),
            Layer::Courtyard(s),
            Layer::Fabrication(s),
        ]
    });
    let numbered =
        (0..=u8::MAX).flat_map(|n| [Layer::Copper(n), Layer::Mechanical(n), Layer::User(n)]);
    sides
        .chain([Layer::BoardOutline, Layer::KeepOut, Layer::Drill])
        .chain(numbered)
        .find(|l| l.key() == key)
}

impl Serialize for Keyed {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.key())
    }
}

impl<'de> Deserialize<'de> for Keyed {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Key(String),
            Saved(Layer),
        }
        match Form::deserialize(d)? {
            Form::Saved(layer) => Ok(Keyed(layer)),
            Form::Key(key) => from_key(&key).map(Keyed).ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "unknown layer `{key}`, expected a layer key such as `top_copper`"
                ))
            }),
        }
    }
}

/// One layer.
pub(crate) mod layer {
    use super::{Deserialize, Deserializer, Keyed, Layer, Serialize, Serializer};

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde passes the field by reference"
    )]
    pub fn serialize<S: Serializer>(layer: &Layer, s: S) -> Result<S::Ok, S::Error> {
        Keyed(*layer).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Layer, D::Error> {
        Keyed::deserialize(d).map(|k| k.0)
    }
}

/// A list of layers.
pub(crate) mod layers {
    use super::{Deserialize, Deserializer, Keyed, Layer, Serializer};

    pub fn serialize<S: Serializer>(layers: &[Layer], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(layers.iter().map(|l| Keyed(*l)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Layer>, D::Error> {
        Ok(Vec::<Keyed>::deserialize(d)?
            .into_iter()
            .map(|k| k.0)
            .collect())
    }
}

/// A list of layers, or `null` for the default ones.
pub(crate) mod chosen_layers {
    use super::{Deserialize, Deserializer, Keyed, Layer, Serialize, Serializer};

    #[expect(clippy::ref_option, reason = "serde passes the field by reference")]
    pub fn serialize<S: Serializer>(layers: &Option<Vec<Layer>>, s: S) -> Result<S::Ok, S::Error> {
        layers
            .as_ref()
            .map(|ls| ls.iter().map(|l| Keyed(*l)).collect::<Vec<_>>())
            .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<Layer>>, D::Error> {
        let keyed = Option::<Vec<Keyed>>::deserialize(d)?;
        Ok(keyed.map(|ls| ls.into_iter().map(|k| k.0).collect()))
    }
}

/// A [`FrameSpec`] as it is sent: without a size, the largest side follows from whether the
/// scale is fixed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(crate) struct SentFrameSpec {
    window: Option<[f32; 4]>,
    margin_mm: f32,
    max_width: Option<u32>,
    max_height: Option<u32>,
    px_per_mm: Option<f32>,
    mirrored: bool,
    y_down: bool,
}

impl Default for SentFrameSpec {
    fn default() -> Self {
        let spec = FrameSpec::default();
        Self {
            window: spec.window,
            margin_mm: spec.margin_mm,
            max_width: None,
            max_height: None,
            px_per_mm: spec.px_per_mm,
            mirrored: spec.mirrored,
            y_down: spec.y_down,
        }
    }
}

impl From<SentFrameSpec> for FrameSpec {
    fn from(s: SentFrameSpec) -> Self {
        let side = if s.px_per_mm.is_some() {
            DEFAULT_SIDE_FIXED_SCALE
        } else {
            DEFAULT_SIDE
        };
        Self {
            window: s.window,
            margin_mm: s.margin_mm,
            max_width: s.max_width.unwrap_or(side),
            max_height: s.max_height.unwrap_or(side),
            px_per_mm: s.px_per_mm,
            mirrored: s.mirrored,
            y_down: s.y_down,
        }
    }
}

/// A [`Frame`] as it is reported: its corners in the axes of the request.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportedFrame {
    min: Pt,
    max: Pt,
    px_per_mm: f32,
    /// Written for the reader; the scale says the same.
    #[serde(default)]
    mm_per_px: f32,
    width: u32,
    height: u32,
    mirrored: bool,
    #[serde(default)]
    y_down: bool,
}

impl From<Frame> for ReportedFrame {
    fn from(f: Frame) -> Self {
        let [min, max] = f.box_to_axes([f.min, f.max]);
        Self {
            min,
            max,
            px_per_mm: f.px_per_mm,
            mm_per_px: f.mm_per_px(),
            width: f.width,
            height: f.height,
            mirrored: f.mirrored,
            y_down: f.y_down,
        }
    }
}

impl From<ReportedFrame> for Frame {
    fn from(r: ReportedFrame) -> Self {
        let mut f = Self {
            min: r.min,
            max: r.max,
            px_per_mm: r.px_per_mm,
            width: r.width,
            height: r.height,
            mirrored: r.mirrored,
            y_down: r.y_down,
        };
        [f.min, f.max] = f.box_to_axes([r.min, r.max]);
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, from_value, json, to_value};

    /// PV-RAST-5.2: every layer survives as its key, and the saved form is read too.
    #[test]
    fn layers_are_written_and_read_by_key() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Holder {
            #[serde(with = "layer")]
            one: Layer,
            #[serde(with = "layers")]
            some: Vec<Layer>,
            #[serde(with = "chosen_layers")]
            chosen: Option<Vec<Layer>>,
        }
        for l in [
            Layer::TOP_COPPER,
            Layer::Copper(3),
            Layer::BOTTOM_COPPER,
            Layer::Silkscreen(Side::Bottom),
            Layer::SolderMask(Side::Top),
            Layer::SolderPaste(Side::Top),
            Layer::Adhesive(Side::Bottom),
            Layer::Courtyard(Side::Top),
            Layer::Fabrication(Side::Top),
            Layer::BoardOutline,
            Layer::Mechanical(12),
            Layer::User(1),
            Layer::KeepOut,
            Layer::Drill,
        ] {
            let held = Holder {
                one: l,
                some: vec![l],
                chosen: Some(vec![l]),
            };
            let key = l.key();
            let written = to_value(&held).unwrap();
            assert_eq!(written, json!({"one": key, "some": [key], "chosen": [key]}));
            assert_eq!(from_value::<Holder>(written).unwrap(), held);
            let saved = json!({"one": l, "some": [l], "chosen": null});
            let read: Holder = from_value(saved).unwrap();
            assert_eq!((read.one, read.some, read.chosen), (l, vec![l], None));
        }
        let wrong = from_value::<Holder>(json!({"one": "F.Cu", "some": [], "chosen": null}));
        assert!(wrong.unwrap_err().to_string().contains("F.Cu"));
    }

    /// PV-RAST-1.6: a size that is not given follows from the scale.
    #[test]
    fn the_largest_side_follows_from_the_scale_unless_it_is_given() {
        let spec = |v: Value| from_value::<FrameSpec>(v).unwrap();
        assert_eq!(spec(json!({})), FrameSpec::default());
        let fixed = spec(json!({"pxPerMm": 100, "maxHeight": 50}));
        assert_eq!((fixed.max_width, fixed.max_height), (4096, 50));
        assert_eq!(spec(to_value(&fixed).unwrap()), fixed);
        let unknown = from_value::<FrameSpec>(json!({"noImages": true})).unwrap_err();
        assert!(unknown.to_string().contains("noImages"), "{unknown}");
    }

    /// PV-RAST-1.7: a frame is written in the axes of its request and read back the same.
    #[test]
    fn a_frame_is_reported_in_the_axes_of_the_request() {
        let board = crate::raster::tests::slot_board();
        let spec = FrameSpec {
            window: Some([5.0, -15.0, 10.0, 4.0]),
            y_down: true,
            ..FrameSpec::default()
        };
        let f = Frame::for_board(&board, &spec).unwrap();
        assert_eq!((f.min[0], f.max[1]), (5.0, 15.0));
        let v = to_value(f).unwrap();
        assert_eq!(v["min"], json!([5.0, -15.0]));
        assert_eq!(v["yDown"], json!(true));
        let mm = v["mmPerPx"].as_f64().unwrap() * v["pxPerMm"].as_f64().unwrap();
        assert!((mm - 1.0).abs() < 1e-5);
        assert_eq!(from_value::<Frame>(v).unwrap(), f);
    }
}
