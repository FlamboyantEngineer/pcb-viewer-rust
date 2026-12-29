//! Fields on straight, convex, first-order elements in world millimetres.
//! Ordered node IDs, rather than position, identify the two sides of a jump.
mod shape;
pub use shape::Connectivity;

use crate::cells::{MAX_CELLS, Tree, validate_samples};
use crate::{
    FieldError, FieldInfo, Interpolation, Plane, Reading, Samples, V3, Validity, Value, Volume,
    VolumeHit, blend,
};
use shape::Shape;
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// The element ID is its ordinal in the original array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element {
    /// Stable region ID supplied by the host.
    pub region: usize,
    /// Local-to-global node map.
    pub connectivity: Connectivity,
}

/// What a value is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Association {
    /// One value per numerical node. First-order shape functions.
    Vertex,
    /// One constant value per parent element.
    Element,
}

/// Select one of the traces at an interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Only this physical region. May still be ambiguous on an internal jump.
    Region(usize),
    /// Only this original element.
    Element(usize),
}

/// Inverse map of an occupied world point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Location {
    /// Original index, even for a filtered section.
    pub element: usize,
    /// Region of that parent.
    pub region: usize,
    /// Reference coordinates in the unit tetrahedron, prism or cube.
    pub reference: V3,
}

#[derive(Debug)]
struct Geometry {
    revision: u64,
    nodes: Vec<V3>,
    elements: Vec<Element>,
    tree: Tree,
    spacing: f64,
}

/// Shared checked geometry and point index for all frames and quantities.
#[derive(Debug, Clone)]
pub struct ElementMesh(Arc<Geometry>);

impl ElementMesh {
    /// Keep independent coincident numerical vertices. The application converts
    /// its lengths to millimetres once, before building this index.
    ///
    /// # Errors
    /// Unusable sizes, non-finite nodes, missing connectivity, inverted,
    /// collapsed, nonconvex or warped elements, and intersecting interiors.
    pub fn new(
        revision: u64,
        nodes_mm: Vec<V3>,
        elements: Vec<Element>,
    ) -> Result<Self, FieldError> {
        let count = elements.len();
        if !(1..=MAX_CELLS).contains(&count)
            || nodes_mm.is_empty()
            || nodes_mm.len() > 8 * MAX_CELLS
        {
            return Err(FieldError::Size);
        }
        if !nodes_mm.as_flattened().iter().all(|v| v.is_finite()) {
            return Err(FieldError::Transform);
        }
        let shape = |i: usize| Shape {
            kind: &elements[i].connectivity,
            nodes: &nodes_mm,
        };
        let mut spacing = f64::INFINITY;
        let mut boxes = Vec::with_capacity(count);
        for (i, e) in elements.iter().enumerate() {
            for &node in e.connectivity.nodes() {
                let index = node as usize;
                if index >= nodes_mm.len() {
                    return Err(FieldError::Index {
                        index,
                        len: nodes_mm.len(),
                    });
                }
            }
            spacing = spacing.min(shape(i).check()?);
            boxes.push(shape(i).bounds());
        }
        let tree = Tree::new(&boxes, |a, b| shape(a).overlaps(shape(b)))?;
        Ok(Self(Arc::new(Geometry {
            revision,
            nodes: nodes_mm,
            elements,
            tree,
            spacing,
        })))
    }

    fn shape(&self, i: usize) -> Shape<'_> {
        Shape {
            kind: &self.elements()[i].connectivity,
            nodes: self.nodes_mm(),
        }
    }

    /// The scene revision this geometry describes.
    pub fn revision(&self) -> u64 {
        self.0.revision
    }

    /// Original vertices, in world millimetres.
    pub fn nodes_mm(&self) -> &[V3] {
        &self.0.nodes
    }

    /// Original elements, in sampling order.
    pub fn elements(&self) -> &[Element] {
        &self.0.elements
    }

    /// Check the inverse map, including the reference domain and world residual.
    /// Returns nothing for unknown parents and off-element points.
    pub fn locate(&self, element: usize, p: V3) -> Option<Location> {
        let e = self.elements().get(element)?;
        let reference = self.shape(element).reference(p)?;
        Some(Location {
            element,
            region: e.region,
            reference,
        })
    }

    /// Shortest and longest actual edge lengths, in millimetres.
    pub fn edge_range(&self, element: usize) -> Option<[f64; 2]> {
        self.elements().get(element)?;
        Some(
            self.shape(element)
                .edges()
                .map(crate::geometry::length)
                .fold([f64::INFINITY, 0.], |[lo, hi], length| {
                    [lo.min(length), hi.max(length)]
                }),
        )
    }

    /// World-space faces in their outward winding. Face IDs index
    /// [the local rings](Connectivity::faces).
    pub fn face(&self, element: usize, face: usize) -> Option<Vec<V3>> {
        let ring = self
            .elements()
            .get(element)?
            .connectivity
            .faces()
            .get(face)?;
        Some(
            ring.iter()
                .map(|&i| self.shape(element).vertex(i))
                .collect(),
        )
    }

    /// Visit whole clipped polygons using the same bounded clipper as cuboids.
    /// A shared patch is emitted once. Pass a side filter to expose its other trace.
    ///
    /// # Errors
    /// Excessive clipping work or more than [the triangle budget](crate::cells::MAX_TRIANGLES).
    pub fn sections(
        &self,
        plane: &Plane,
        visible: impl Fn(usize) -> bool,
        visit: impl FnMut(usize, &[V3]),
    ) -> Result<(), FieldError> {
        self.0
            .tree
            .sections(|i| self.shape(i), plane, visible, visit)
    }

    /// Bind one checked frame. Vector values must already use scene axes.
    ///
    /// # Errors
    /// Wrong geometry revision, sample count, nonfinite data or invalid field metadata.
    pub fn field<T: Value>(
        &self,
        revision: u64,
        info: FieldInfo,
        association: Association,
        samples: Samples<T>,
    ) -> Result<ElementField<T>, FieldError> {
        if self.revision() != revision {
            return Err(FieldError::Revision);
        }
        let expected = match association {
            Association::Element => self.elements().len(),
            Association::Vertex => self.nodes_mm().len(),
        };
        FieldError::check_length(expected, samples.len())?;
        validate_samples(&info, &samples)?;
        Ok(ElementField {
            mesh: self.clone(),
            info,
            association,
            samples,
        })
    }
}

/// One field frame. No averaging between independent traces.
#[derive(Debug, Clone)]
pub struct ElementField<T = f32> {
    mesh: ElementMesh,
    info: FieldInfo,
    association: Association,
    samples: Samples<T>,
}

const ACTIVE: f64 = 1e-10;

impl<T: Value> ElementField<T> {
    /// Checked parent geometry.
    pub fn mesh(&self) -> &ElementMesh {
        &self.mesh
    }
    /// Quantity, unit and frame.
    pub fn info(&self) -> &FieldInfo {
        &self.info
    }
    /// Interpolation contract.
    pub fn association(&self) -> Association {
        self.association
    }
    /// Original samples and their validity.
    pub fn samples(&self) -> &Samples<T> {
        &self.samples
    }

    fn basis(&self, loc: Location) -> impl Iterator<Item = (u32, f64)> + '_ {
        let c = &self.mesh.elements()[loc.element].connectivity;
        c.nodes()
            .iter()
            .copied()
            .zip(c.weights(loc.reference))
            .filter(|&(_, w)| w > ACTIVE)
    }

    fn continuous(&self, a: Location, b: Location) -> bool {
        self.association == Association::Vertex
            && self
                .basis(a)
                .all(|(i, x)| self.basis(b).any(|(j, y)| i == j && (x - y).abs() < 1e-9))
            && self.basis(a).count() == self.basis(b).count()
    }

    fn read(&self, loc: Location) -> VolumeHit<T> {
        let mut value = VolumeHit {
            reading: Reading::None(Validity::Missing),
            sample: Some(loc.element),
            interpolated: false,
        };
        if self.association == Association::Vertex {
            let mut corners = [(Reading::None(Validity::Missing), 0.); 8];
            let mut n = 0;
            for (i, w) in self.basis(loc) {
                corners[n] = (self.samples.get(i as usize), w as f32);
                n += 1;
            }
            value.reading = blend(&corners[..n]);
            value.interpolated = n > 1;
        } else {
            value.reading = self.samples.get(loc.element);
        }
        value
    }

    /// Evaluate an explicit side in millimetres. The returned ID is the parent
    /// element, also for a nodal field.
    pub fn sample_on(&self, p: V3, side: Side) -> VolumeHit<T> {
        match side {
            Side::Element(i) => self
                .mesh
                .locate(i, p)
                .map_or(VolumeHit::OUTSIDE, |loc| self.read(loc)),
            Side::Region(r) => self.sample_visible(p, |i| self.mesh.elements()[i].region == r),
        }
    }

    /// A single visible trace or no data. Even if two coincident values happen
    /// to be equal in this frame, distinct node IDs remain distinct traces.
    pub fn sample_visible(&self, p: V3, visible: impl Fn(usize) -> bool) -> VolumeHit<T> {
        let mut found = None;
        for i in self.mesh.0.tree.candidates([p, p]).filter(|&i| visible(i)) {
            if let Some(loc) = self.mesh.locate(i, p) {
                if let Some(before) = found {
                    if !self.continuous(before, loc) {
                        return VolumeHit::OUTSIDE;
                    }
                    if before.element < i {
                        continue;
                    }
                }
                found = Some(loc);
            }
        }
        found.map_or(VolumeHit::OUTSIDE, |loc| self.read(loc))
    }
}

impl<T: Value> Volume<T> for ElementField<T> {
    fn bounds(&self) -> [V3; 2] {
        self.mesh.0.tree.bounds()
    }
    fn sample(&self, p: V3) -> VolumeHit<T> {
        self.sample_visible(p, |_| true)
    }
    fn spacing(&self, _p: V3) -> f64 {
        self.mesh.0.spacing
    }
    fn interpolation(&self) -> Interpolation {
        match self.association {
            Association::Vertex => Interpolation::Linear,
            Association::Element => Interpolation::Nearest,
        }
    }
}
