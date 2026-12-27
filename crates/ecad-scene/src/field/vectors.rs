//! Arrows and lines beside the fields on surfaces.

pub(crate) mod glyphs;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use ecad_field::trace::Origin;
use ecad_field::{
    Arrows, ColorScale, FieldError, FieldInfo, Reading, Samples, SnapshotKey, Stats, StreamLines,
};

use crate::scene3d::{MeshId, Scene3dData};
use glyphs::{Dot, Glyphs, Run, Shape, heads, runs};

/// What kind of quantity vectors are. The host knows it; it only names them in the legend and in
/// probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Quantity {
    /// Any vector field, such as E, H or a heat flux.
    #[default]
    Field,
    /// A current along a surface.
    SurfaceCurrent,
    /// Power for each area, such as a Poynting vector.
    PowerFlow,
}

/// What a layer shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VectorKind {
    /// Arrows at points.
    Arrows(Quantity),
    /// Lines traced along a field. Neither a line nor how close lines lie shows a path that energy
    /// or current takes.
    Lines(Quantity),
    /// Paths the host gave, whatever they mean to it.
    SuppliedPaths,
}

impl VectorKind {
    /// Its name in the legend.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Arrows(Quantity::Field) => "Field vectors",
            Self::Arrows(Quantity::SurfaceCurrent) => "Surface current",
            Self::Arrows(Quantity::PowerFlow) => "Power flow",
            Self::Lines(Quantity::Field) => "Field lines",
            Self::Lines(Quantity::SurfaceCurrent) => "Surface current lines",
            Self::Lines(Quantity::PowerFlow) => "Power flow lines",
            Self::SuppliedPaths => "Supplied paths",
        }
    }
}

/// The colour of arrows and lines.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum VectorPaint {
    /// One sRGB colour for all.
    Flat([u8; 3]),
    /// The colour of the magnitude, as the legend shows it. A place without one is gray.
    Magnitude(ColorScale),
}

impl VectorPaint {
    /// The scale of the magnitudes, if they give the colour.
    pub fn scale(&self) -> Option<&ColorScale> {
        match self {
            Self::Flat(_) => None,
            Self::Magnitude(scale) => Some(scale),
        }
    }
}

/// How lines look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineStyle {
    /// Width on the screen in points, the same near and far.
    pub width: f32,
    /// Distance between arrowheads along a line, millimetres. 0 gives none.
    pub heads_mm: f64,
}

impl Default for LineStyle {
    /// 2 points wide, without heads.
    fn default() -> Self {
        Self {
            width: 2.0,
            heads_mm: 0.0,
        }
    }
}

/// Arrows or lines of one snapshot of one field, for one scene.
#[derive(Debug, Clone)]
pub struct VectorLayer {
    info: FieldInfo,
    snapshot: SnapshotKey,
    revision: u64,
    /// Where the instances of that scene were: arrows and lines stay in place when one moves.
    arrangement: u64,
    quantity: Quantity,
    paint: VectorPaint,
    on: Arc<[MeshId]>,
    glyphs: Arc<Glyphs>,
    /// Names the shape for the buffers made of it.
    version: u64,
    /// Whether it is drawn and probed.
    pub visible: bool,
    /// Drawn over everything and probed through everything, to look for what is hidden.
    pub on_top: bool,
}

impl VectorLayer {
    fn new(
        scene: &Scene3dData,
        info: FieldInfo,
        snapshot: SnapshotKey,
        shape: Shape,
        paint: VectorPaint,
    ) -> Self {
        static VERSIONS: AtomicU64 = AtomicU64::new(1);
        Self {
            info: FieldInfo {
                frame: snapshot.frame,
                ..info
            },
            snapshot,
            revision: scene.revision(),
            arrangement: scene.arrangement(),
            quantity: Quantity::Field,
            paint,
            on: Arc::default(),
            glyphs: Arc::new(Glyphs {
                shape,
                runs: OnceLock::new(),
                stats: OnceLock::new(),
            }),
            version: VERSIONS.fetch_add(1, Ordering::Relaxed),
            visible: true,
            on_top: false,
        }
    }

    /// Arrows made of the field, frame and phase that `snapshot` names. The frame of `info` is set
    /// to that of the snapshot. A vector of 0 is a dot.
    pub fn arrows(
        scene: &Scene3dData,
        info: FieldInfo,
        snapshot: SnapshotKey,
        arrows: Arrows,
        paint: VectorPaint,
    ) -> Self {
        Self::new(scene, info, snapshot, Shape::Arrows(arrows), paint)
    }

    /// Traced lines or paths of the host. They carry their own snapshot, and the frame of `info` is
    /// set to its frame.
    ///
    /// # Errors
    /// [`FieldError::Range`] when the width is not from 0.5 to 20 points or the distance of the
    /// heads is not usable, [`FieldError::Length`] when a line has not one magnitude for each
    /// point.
    pub fn lines(
        scene: &Scene3dData,
        info: FieldInfo,
        lines: StreamLines,
        style: LineStyle,
        paint: VectorPaint,
    ) -> Result<Self, FieldError> {
        let apart = style.heads_mm.is_finite() && style.heads_mm >= 0.0;
        if !apart || !(0.5..=20.0).contains(&style.width) {
            return Err(FieldError::Range);
        }
        for line in &lines.lines {
            let expected = line.points.len();
            if let Some(got) = line.magnitudes.as_ref().map(Samples::len)
                && got != expected
            {
                return Err(FieldError::Length { expected, got });
            }
        }
        let snapshot = lines.snapshot;
        let mut shape = Shape::Lines {
            made: lines,
            style,
            heads: Vec::new(),
        };
        let made = heads(&shape, style.heads_mm);
        if let Shape::Lines { heads, .. } = &mut shape {
            *heads = made;
        }
        Ok(Self::new(scene, info, snapshot, shape, paint))
    }

    /// The marks of samples, for [`super::SampleMarks`].
    #[doc(hidden)]
    pub fn dots(scene: &Scene3dData, info: FieldInfo, dots: Vec<Dot>, scale: ColorScale) -> Self {
        let snapshot = SnapshotKey {
            frame: info.frame,
            ..SnapshotKey::default()
        };
        let paint = VectorPaint::Magnitude(scale);
        Self::new(scene, info, snapshot, Shape::Dots(dots), paint)
    }

    /// The same, named as this kind of quantity. Supplied paths stay supplied paths.
    #[must_use]
    pub fn with_quantity(mut self, quantity: Quantity) -> Self {
        self.quantity = quantity;
        self
    }

    /// The same in other colours. Nothing is uploaded again.
    #[must_use]
    pub fn with_paint(mut self, paint: VectorPaint) -> Self {
        self.paint = paint;
        self
    }

    /// The same, shown only while one of these meshes is, as for a current on a layer of copper.
    /// Without meshes it is always shown.
    #[must_use]
    pub fn on_meshes(mut self, meshes: impl Into<Arc<[MeshId]>>) -> Self {
        self.on = meshes.into();
        self
    }

    /// The meshes it belongs to.
    pub fn meshes(&self) -> &[MeshId] {
        &self.on
    }

    /// What the field is.
    pub fn info(&self) -> &FieldInfo {
        &self.info
    }

    /// The field, frame and phase it was made of.
    pub fn snapshot(&self) -> SnapshotKey {
        self.snapshot
    }

    /// The scene it was made for.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Its colours.
    pub fn paint(&self) -> &VectorPaint {
        &self.paint
    }

    /// What it shows.
    pub fn kind(&self) -> VectorKind {
        match self.shape() {
            Shape::Arrows(_) | Shape::Dots(_) => VectorKind::Arrows(self.quantity),
            Shape::Lines { made, .. } => match made.origin {
                Origin::Traced => VectorKind::Lines(self.quantity),
                Origin::Supplied => VectorKind::SuppliedPaths,
            },
        }
    }

    /// Counts and bounds of the magnitudes, for an automatic scale and the legend.
    pub fn stats(&self) -> Stats {
        *self.glyphs.stats.get_or_init(|| match self.shape() {
            Shape::Arrows(a) => {
                let zero = a.zero.iter().map(|_| 0.0);
                let all = a.items.iter().map(|a| a.magnitude).chain(zero);
                Stats::of(all.map(Reading::Value))
            }
            Shape::Dots(dots) => Stats::of(dots.iter().map(|d| d.reading)),
            Shape::Lines { made, .. } => {
                let lines = made.lines.iter().filter_map(|l| l.magnitudes.as_ref());
                Stats::of(lines.flat_map(Samples::iter))
            }
        })
    }

    #[doc(hidden)]
    pub fn version(&self) -> u64 {
        self.version
    }

    #[doc(hidden)]
    pub fn shape(&self) -> &Shape {
        &self.glyphs.shape
    }

    /// Its glyphs in runs with a ball around each, to pass over most of them at once.
    #[doc(hidden)]
    pub fn runs(&self) -> &[Run] {
        self.glyphs.runs.get_or_init(|| runs(self.shape()))
    }

    /// Tells whether any layer with this shape is left.
    #[doc(hidden)]
    pub fn held(&self) -> Weak<Glyphs> {
        Arc::downgrade(&self.glyphs)
    }

    /// Whether it may be shown in this scene while `now` is what the host shows.
    #[doc(hidden)]
    pub fn is_current(&self, now: &SnapshotKey, scene: &Scene3dData) -> bool {
        let made_for = (self.revision, self.arrangement);
        self.snapshot == *now && made_for == (scene.revision(), scene.arrangement())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_field::V3;
    use ecad_field::arrows::Arrow;

    fn lines(points: Vec<V3>, heads_mm: f64) -> VectorLayer {
        let sizes = Samples::new(points.iter().map(|p| p[0] as f32).collect::<Vec<_>>());
        let made = StreamLines::supplied(vec![(points, Some(sizes))], SnapshotKey::default());
        let style = LineStyle {
            heads_mm,
            ..LineStyle::default()
        };
        let paint = VectorPaint::Flat([0; 3]);
        let info = FieldInfo::default();
        VectorLayer::lines(&Scene3dData::default(), info, made.unwrap(), style, paint).unwrap()
    }

    #[test]
    fn heads_stand_evenly_along_a_line_and_across_its_points() {
        let l = lines(
            vec![[0.0; 3], [1.5, 0.0, 0.0], [1.5; 3], [5.5, 1.5, 1.5]],
            1.0,
        );
        let heads = l.shape().heads();
        // 1.5 + 1.5√2 + 4 millimetres long, the first head at half a millimetre.
        assert_eq!(heads.len(), 8);
        assert_eq!(heads[0].at, [0.5, 0.0, 0.0]);
        assert_eq!(heads[0].reading, Reading::Value(0.5));
        assert_eq!(heads[1].at, [1.5, 0.0, 0.0]);
        assert_eq!(heads[7].along, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn many_heads_stand_farther_apart_instead() {
        let l = lines(vec![[0.0; 3], [1e6, 0.0, 0.0]], 1e-6);
        let n = l.shape().heads().len();
        assert!((49_000..=50_001).contains(&n), "{n}");
    }

    #[test]
    fn magnitudes_are_counted_once_for_a_layer_and_its_copies() {
        let made = lines(vec![[1.0; 3], [2.0; 3]], 0.0);
        let copy = made.clone().with_paint(VectorPaint::Flat([9; 3]));
        let stats = made.stats();
        assert_eq!(stats.bounds, Some((1.0, 2.0)));
        assert_eq!(copy.glyphs.stats.get(), Some(&stats));
    }

    #[test]
    fn numbers_that_cannot_be_drawn_are_left_out() {
        let l = lines(
            vec![[0.0; 3], [1.0; 3], [1e300; 3], [2.0; 3], [3.0; 3]],
            0.0,
        );
        let drawn: Vec<_> = l.shape().segments().map(|s| s.first).collect();
        assert_eq!(drawn, [0, 3]);
        let arrow = |vector| Arrow {
            from: [0.0; 3],
            vector,
            magnitude: 1.0,
            sample: 0,
            at: [0.0; 3],
            shortened: false,
        };
        let arrows = Arrows {
            items: [[0.0; 3], [f64::NAN; 3], [1e-300; 3], [1.0; 3]]
                .map(arrow)
                .to_vec(),
            ..Arrows::default()
        };
        assert_eq!(Shape::Arrows(arrows).arrows().count(), 1);
    }
}
