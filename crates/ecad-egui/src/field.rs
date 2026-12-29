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

use ecad_field::{FieldInfo, Reading, V3};

use crate::scene3d::MeshId;

mod edges;
mod gap_list;
pub(crate) mod gpu;
mod kept;
mod legend;
/// What is under a ray and what the fields say there.
pub(crate) mod pick {
    pub(crate) use ecad_scene::internal::Picker;
    pub(crate) use ecad_scene::internal::field::*;
}
pub(crate) mod pins;
mod profile_plot;
#[cfg(feature = "legend")]
mod settings;
#[cfg(feature = "legend")]
pub use settings::ScaleSettings;
pub mod vectors {
    //! Arrows and lines beside the fields on surfaces: [`ecad_scene::field::vectors`] and what draws them.
    //!
    //! [`ecad_field::arrows`] turns vectors at points into arrows and [`ecad_field::trace`] follows a
    //! field; both may run on another thread ([`TraceWork`]). A [`VectorLayer`] says what the result
    //! is and how it looks. The host gives it to a view with the [`SnapshotKey`] of what it shows now,
    //! and a layer made for another field, frame or phase is not drawn.
    //!
    //! ```
    //! use ecad_egui::field::vectors::{LineStyle, VectorLayer, VectorPaint};
    //! use ecad_egui::{Scene3dView, scene3d::Scene3dData};
    //! use ecad_field::{FieldInfo, Reading, SnapshotKey, Tracing, trace};
    //! # use std::sync::Arc;
    //! # let scene = Arc::new(Scene3dData::default());
    //!
    //! let turning = trace::from_fn(([-9.0; 3], [9.0; 3]), 0.5, |p| {
    //!     Reading::Value([-p[1] as f32, p[0] as f32, 0.0])
    //! });
    //! let now = SnapshotKey { field: 1, ..SnapshotKey::default() };
    //! let seeds = trace::line_seeds([1.0, 0.0, 2.0], [6.0, 0.0, 2.0], 6)?;
    //! let lines = trace::trace(&turning, &seeds, &Tracing::default(), now, &|| true)?;
    //! let info = FieldInfo { name: "H".into(), unit: "A/m".into(), ..FieldInfo::default() };
    //! let paint = VectorPaint::Flat([90, 200, 255]);
    //! let layer = VectorLayer::lines(&scene, info, lines, LineStyle::default(), paint)?;
    //! let mut view = Scene3dView::new(Arc::clone(&scene));
    //! view.set_vectors(vec![(Arc::new(layer), now)]);
    //! # Ok::<(), ecad_field::FieldError>(())
    //! ```

    use std::sync::Arc;

    use ecad_field::SnapshotKey;

    pub(crate) mod gpu;
    mod legend;
    pub(crate) mod pick;
    mod work;

    pub(crate) use ecad_scene::internal::vectors::*;

    pub use ecad_scene::field::vectors::*;
    pub use legend::vector_legend;
    pub use pick::{VectorItem, VectorProbe};
    pub use work::TraceWork;

    /// The layers of a view, each with the snapshot that its field shows now.
    pub(crate) type Shown = (Arc<VectorLayer>, SnapshotKey);

    /// Whether two lists would give the same picture and the same probes.
    pub(crate) fn same(a: &[Shown], b: &[Shown]) -> bool {
        let pairs = a.iter().zip(b);
        a.len() == b.len()
            && pairs.fold(true, |s, (a, b)| s && Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1)
    }
}

pub use ecad_scene::field::{
    FieldLayer, FieldPlane, Footprint, Inspect, LayerGap, LayerGaps, LayerPlaces, MarkChoice,
    Probe, Profile, ProfilePlaces, ResultSurface, SampleId, SampleMarks, Sampler, SurfaceMesh,
    SurfaceSamples, inspection,
};
pub use gap_list::gap_list;
pub use legend::color_legend;
#[cfg(feature = "legend")]
pub use legend::color_strip;
pub use pins::Pin;
pub use profile_plot::{ProfileMark, ProfilePlotEvents, profile_plot};

/// Whether two lists hold the same layers in the same order.
pub(crate) fn same_layers<T>(a: &[Arc<T>], b: &[Arc<T>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
}

/// How the meshes without a field are shown while a layer or a set of [`vectors`] is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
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

/// The mark under a point of a view.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MarkProbe {
    /// The mesh of the scene it lies on.
    pub mesh: Option<MeshId>,
    /// The field.
    pub field: FieldInfo,
    /// Which sample.
    pub sample: SampleId,
    /// Where it lies in the scene, millimetres.
    pub world: V3,
    /// Its value as the host gave it, or why there is none.
    pub reading: Reading,
}
