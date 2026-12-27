//! Fields on the surfaces of a scene: heatmaps in the 3D and 2D views and probes that read the
//! host's own numbers.
//!
//! A host puts samples on meshes of a scene with a [`FieldLayer`] and gives the layer to
//! [`Scene3dView::set_fields`](crate::Scene3dView::set_fields) or
//! [`DrawingView::set_fields`](crate::DrawingView::set_fields). Both draw and read it by the rules of
//! [`ecad_field`]; a value is never taken from a drawn colour. A [`FieldPlane`] shows values on a
//! plane of its own, for [`Scene3dView::set_field_planes`](crate::Scene3dView::set_field_planes)
//! and [`SectionView`](crate::SectionView).
//!
//! To look at the data itself there are [`Inspect`], [`SampleMarks`], [`FieldLayer::gaps`],
//! [`FieldLayer::hotspots`] and the values along a line, a [`Profile`].
//!
//! ```
//! use ecad_egui::field::FieldLayer;
//! use ecad_egui::scene3d::Scene3dData;
//! use ecad_field::{ColorScale, FieldInfo, Samples};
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
//! # Ok::<(), ecad_field::FieldError>(())
//! ```

use std::sync::Arc;

pub(crate) mod diagnostics;
mod edges;
mod footprint;
pub(crate) mod gpu;
mod kept;
mod layer;
mod legend;
pub(crate) mod pick;
pub(crate) mod pins;
mod places;
pub(crate) mod plane;
pub(crate) mod profile;
mod sampler;
mod surface;
pub mod vectors;

pub use diagnostics::{
    Inspect, LayerGap, LayerGaps, LayerPlaces, MarkChoice, MarkProbe, SampleMarks, gap_list,
};
pub use footprint::Footprint;
pub(crate) use layer::Part;
pub use layer::{FieldLayer, SurfaceSamples};
pub use legend::color_legend;
pub use pick::{Probe, SampleId};
pub use pins::Pin;
pub use plane::FieldPlane;
pub use profile::{Profile, ProfileMark, ProfilePlaces, ProfilePlotEvents, profile_plot};
pub use sampler::Sampler;
pub use surface::{ResultSurface, SurfaceMesh};

/// Whether two lists hold the same layers in the same order.
pub(crate) fn same_layers<T>(a: &[Arc<T>], b: &[Arc<T>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
}

/// How the meshes without a field are shown while a layer or a set of [`vectors`] is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Surroundings {
    /// As without a field. They hide what is behind them.
    #[default]
    Solid,
    /// See-through, with this opacity from 0 to 1. Probes go through them.
    Ghost(f32),
    /// Not at all.
    Hidden,
    /// As they are, with the fields drawn over them wherever they lie: the view looks through
    /// the board. Probes read the field nearest to the eye.
    Through,
}
