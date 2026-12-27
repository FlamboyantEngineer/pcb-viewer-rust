//! What a host saves of an assembly and sends about it, as JSON.
#![cfg(feature = "serde")]

use ecad_field::{Plane, Transform};
use ecad_scene::assembly::{AssemblyError, AssemblySettings, Pose, Shape, SuppliedFeature};
use ecad_scene::contact::clearances;
use ecad_scene::material::{Feature, GeometryRevision, RegionId};
use ecad_scene::{Clip, MeshId, Scene3dData};
use pcb_scene3d::contact::Settings;
use pcb_scene3d::loaders::LoadedModel;
use pcb_scene3d::mesh::Mesh;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn read<T: DeserializeOwned>(value: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(value)
}

fn text<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap()
}

/// A value comes back as it was.
fn stays<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    assert_eq!(&serde_json::from_str::<T>(&text(value)).unwrap(), value);
}

/// PV-ASM-4.9
#[test]
fn a_feature_comes_back_with_its_shape() {
    let shapes = [
        json!({"plane": {"point": [1.0, 2.0, 3.0], "normal": [0.0, 0.0, 1.0]}}),
        json!({"cylinder": {"point": [1.0, 2.0, 3.0], "axis": [0.0, 0.0, 1.0], "radius": 0.5}}),
        json!({"line": {"from": [1.0, 2.0, 3.0], "to": [4.0, 5.0, 6.0]}}),
        json!({"circle": {"center": [1.0, 2.0, 3.0], "axis": [0.0, 1.0, 0.0], "radius": 0.5}}),
        json!("freeform"),
        json!("ambiguous"),
    ];
    for shape in shapes {
        let name = match &shape {
            Value::Object(shape) => shape.keys().next().unwrap().clone(),
            plain => plain.as_str().unwrap().to_owned(),
        };
        let feature = json!({
            "id": "3/b/0/face12@1f",
            "kind": "face",
            "shape": shape,
            "certainty": "inferred",
        });
        let read: ecad_scene::assembly::Feature = read(feature.clone()).unwrap();
        assert_eq!(read.shape.name(), name);
        assert_eq!(serde_json::to_value(read).unwrap(), feature);
    }
}

/// PV-ASM-4.9
#[test]
fn a_shape_with_numbers_that_mean_nothing_is_not_read() {
    let cylinder = |axis: [f64; 3], radius: f64| json!({"cylinder": {"point": [0.0, 0.0, 0.0], "axis": axis, "radius": radius}});
    let turned = read::<Shape>(cylinder([0.0, 0.0, 2.0], 1.0)).unwrap();
    assert_eq!(turned.axis(), Some(([0.0; 3], [0.0, 0.0, 1.0])));
    let range = AssemblyError::Range.to_string();
    for bad in [cylinder([0.0, 0.0, 1.0], -1.0), cylinder([0.0; 3], 1.0)] {
        let error = read::<Shape>(bad.clone()).unwrap_err();
        assert!(error.to_string().contains(&range), "{error}");
        let supplied = json!({
            "number": 7, "kind": "face", "shape": bad, "triangles": [["0/b/0", 1]], "outline": [],
        });
        assert!(read::<SuppliedFeature>(supplied).is_err());
    }
}

/// PV-ASM-4.9
#[test]
fn errors_and_settings_of_an_assembly_have_names_of_their_own() {
    assert_eq!(text(&AssemblyError::UnknownFeature), r#""unknownFeature""#);
    stays(&AssemblyError::InstanceTaken);
    let mut settings = AssemblySettings::default();
    settings.locked.insert(4);
    stays(&settings);
    // What a file lacks has its default.
    assert_eq!(
        read::<AssemblySettings>(json!({"locked": [4]})).unwrap(),
        settings
    );
}

/// PV-FIELD-24.13
#[test]
fn a_clip_comes_back_with_its_planes_and_meshes() {
    let level = Plane::across([1.0, 2.0, 3.0], [0.0, 0.0, 1.0]).unwrap();
    let side = Plane::across([1.0, 2.0, 3.0], [1.0, 0.0, 0.0]).unwrap();
    stays(&Clip::new(level));
    stays(&Clip::new(level).and(side));
    // No mesh at all is not the same as every mesh.
    stays(&Clip::new(side).only(Vec::<MeshId>::new()));
    let short =
        read::<Clip>(json!({"first": {"origin": [1.0, 2.0, 3.0], "normal": [0.0, 0.0, 5.0]}}));
    assert_eq!(short.unwrap(), Clip::new(level));
    let bad = json!({"first": {"origin": [1.0, 2.0, 3.0], "normal": [0.0, 0.0, 0.0]}});
    assert!(read::<Clip>(bad).is_err());
}

/// PV-MAT-1.1
#[test]
fn the_names_of_regions_come_back() {
    for feature in [Feature::Mesh(2), Feature::Solid(7)] {
        stays(&RegionId {
            instance: 1,
            component: Some(3),
            feature,
        });
    }
    stays(&GeometryRevision(u64::MAX));
}

/// PV-CONTACT-6.10
#[test]
fn clearances_are_written_with_names_for_their_classes() {
    let block = Scene3dData::from_model(LoadedModel {
        meshes: vec![Mesh::block("block", [0.0; 3], [1.0; 3])],
        ..LoadedModel::default()
    });
    let beside = Pose::at([1.0, 0.0, 0.0]).transform().unwrap();
    let both = Scene3dData::assembled([(1, &block, Transform::IDENTITY), (2, &block, beside)]);
    let both = both.unwrap();
    let found = clearances(&both, Settings::default(), &|_| true).unwrap();
    let written = serde_json::to_value(&found).unwrap();
    assert_eq!(written["report"]["pairs"][0]["class"], "touching");
    assert_eq!(written["report"]["pairs"][0]["bodies"], json!([0, 1]));
    assert_eq!(written["bodies"][1]["instance"], 2);
}
