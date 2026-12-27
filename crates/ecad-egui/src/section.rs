//! Sections through a scene: a plane to move about, and a 2D view of what lies in it.
//!
//! One [`SectionPlane`] can drive three things, each of them alone or together: the
//! [`Clip`](crate::Clip) that opens the scene, a [`FieldPlane`](crate::FieldPlane) with values on it
//! and a [`SectionView`].
//!
//! ```
//! # use std::sync::Arc;
//! # use ecad_egui::{Scene3dData, Scene3dEvents, Scene3dView};
//! use ecad_egui::section::{Facing, SectionPlane, layer_heights};
//! use ecad_egui::{Clip, PlaneHandle};
//!
//! # let scene = Arc::new(Scene3dData::default());
//! # let mut view = Scene3dView::new(Arc::clone(&scene));
//! let mut section = SectionPlane { facing: Facing::Xz, offset: 2.0, ..SectionPlane::default() };
//! let plane = section.plane()?;
//! view.clip = Some(Clip::new(plane));
//! view.plane_handle = Some(PlaneHandle::turning(plane));
//! # let events = Scene3dEvents::default();
//! // After `view.show`:
//! let heights: Vec<f64> = layer_heights(&scene).iter().map(|height| height.z).collect();
//! for event in &events.plane {
//!     section.follow(event, &heights);
//! }
//! # Ok::<(), ecad_field::FieldError>(())
//! ```

mod controls;
mod faces;
mod raster;
mod view;

pub(crate) use view::paint_bar;

pub use controls::section_controls;
pub use ecad_scene::section::*;
pub use view::{Section, SectionEvents, SectionView};
