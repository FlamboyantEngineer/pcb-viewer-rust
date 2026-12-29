//! Fields on the surfaces of a scene: values that a host gives, where they lie, and what follows from
//! them without a view.
//!
//! A host puts samples on meshes of a scene with a [`FieldLayer`] or on a plane with a [`FieldPlane`]
//! and reads them by the rules of [`ecad_field`]: [`FieldLayer::hotspots`], [`FieldLayer::gaps`], the
//! values along a line as a [`Profile`], and one field less another as a [`Difference`]. `ecad-egui`
//! draws and probes the same layers.
//!
//! ```
//! use ecad_field::{ColorScale, Extreme, FieldInfo, Reading, Samples};
//! use ecad_scene::Scene3dData;
//! use ecad_scene::field::FieldLayer;
//! # let mut mesh = pcb_scene3d::mesh::Mesh::new("foil", 0).on(pcb_scene3d::SceneLayer::TopCopper);
//! # mesh.triangle([0.0, 0.0, 0.8], [4.0, 0.0, 0.8], [0.0, 4.0, 0.8]);
//! # let built = pcb_scene3d::Scene { meshes: vec![mesh], ..Default::default() };
//!
//! let scene = Scene3dData::board_only(&built);
//! let info = FieldInfo { name: "Test".into(), unit: "V".into(), ..FieldInfo::default() };
//! let mut layer = FieldLayer::new(&scene, info, ColorScale::linear(0.0, 5.0)?);
//! for mesh in scene.meshes.iter().filter(|m| m.layer_id() == Some("top_copper")) {
//!     let values: Vec<f32> = mesh.positions().map(|[x, _, _]| x).collect();
//!     layer.on_vertices(&scene, mesh.id, Samples::new(values))?;
//! }
//! let hottest = layer.hotspots(&scene, Extreme::Highest, 1, 0.0)?;
//! assert_eq!(hottest[0].reading, Reading::Value(4.0));
//! # Ok::<(), ecad_field::FieldError>(())
//! ```

mod cells;
mod diagnostics;
mod difference;
mod footprint;
pub mod inspection;
mod layer;
pub(crate) mod pick;
mod places;
mod plane;
mod profile;
mod sampler;
mod surface;
pub mod vectors;

pub use cells::CellSurface;
pub use diagnostics::{Inspect, LayerGap, LayerGaps, LayerPlaces, MarkChoice, SampleMarks};
pub use difference::{Compared, Difference, DifferenceError};
pub use footprint::Footprint;
pub use layer::{FieldLayer, SurfaceSamples};
pub use pick::{Probe, SampleId};
pub use plane::FieldPlane;
pub use profile::{Profile, ProfilePlaces};
pub use sampler::Sampler;
pub use surface::{ResultSurface, SurfaceMesh};
