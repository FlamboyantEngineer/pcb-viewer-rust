//! Where two regions meet, and what the host decided about it.

use std::fmt;
use std::sync::Arc;

use ecad_field::geometry::{cross, length, sub};

use super::look::period;
use super::{Feature, GeometryRevision, Part, Region, RegionId};
use crate::scene3d::{MeshId, Scene3dData};

/// How heat or current passes an interface, as the host decided it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Link {
    /// As through one piece.
    Bonded,
    /// Not at all.
    Isolated,
    /// Against a resistance.
    Resistance {
        /// How much.
        value: f64,
        /// Its unit, such as `K/W`.
        unit: Arc<str>,
    },
    /// Not decided yet.
    Unresolved,
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bonded => f.write_str("bonded"),
            Self::Isolated => f.write_str("isolated"),
            Self::Resistance { value, unit } => write!(f, "{value} {unit}"),
            Self::Unresolved => f.write_str("unresolved"),
        }
    }
}

/// One of the two regions of an interface.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InterfaceSide {
    /// The region.
    pub region: RegionId,
    /// The surface that takes part. Empty for all of the region.
    pub faces: Vec<Part>,
    /// The geometry of `faces`, or of the region without any, that the interface was made for.
    pub geometry: GeometryRevision,
}

impl InterfaceSide {
    /// All of a region.
    pub fn whole(region: &Region) -> Self {
        Self {
            region: region.id,
            faces: Vec::new(),
            geometry: region.geometry,
        }
    }

    /// Some faces of a region. `None` when one is not in the scene.
    pub fn faces(scene: &Scene3dData, region: RegionId, faces: Vec<Part>) -> Option<Self> {
        Some(Self {
            region,
            geometry: scene.geometry_of(&faces)?,
            faces,
        })
    }
}

/// The area in which two regions touch, as something else has found it.
#[derive(Debug, Clone, PartialEq)]
pub struct ContactPatch {
    /// Convex pieces, in scene millimetres.
    pub polygons: Vec<Vec<[f64; 3]>>,
    /// Where the regions were when it was found.
    places: Option<[[f32; 16]; 2]>,
}

/// How far a number of a transform may be off after a move and back.
const SAME_PLACE: f32 = 1e-4;

impl ContactPatch {
    /// A patch found in `scene` between two sides. When one of them moves afterwards the patch is
    /// out of date and no longer drawn.
    pub fn new(
        scene: &Scene3dData,
        sides: &[InterfaceSide; 2],
        polygons: Vec<Vec<[f64; 3]>>,
    ) -> Self {
        Self {
            polygons,
            places: places(scene, sides).and_then(|[a, b]| {
                let place = |i: usize| scene.meshes.get(i).map(|m| m.transform);
                Some([place(a)?, place(b)?])
            }),
        }
    }

    /// The distance between its stripes, in millimetres.
    pub(crate) fn step(&self) -> f64 {
        let corner =
            |p: &[f64; 3], a: &[f64; 3], b: &[f64; 3]| length(cross(sub(*a, *p), sub(*b, *p)));
        let sizes = self.polygons.iter().filter_map(|polygon| {
            let (first, rest) = polygon.split_first()?;
            let pairs = rest.iter().zip(rest.iter().skip(1));
            Some(pairs.map(|(a, b)| corner(first, a, b)).sum::<f64>() / 2.0)
        });
        f64::from(period(sizes.sum()))
    }

    /// Whether the sides, which are at `now`, are where they were.
    pub(super) fn holds(&self, now: &[[f32; 16]; 2]) -> bool {
        self.places.is_some_and(|then| {
            let mut pairs = then.as_flattened().iter().zip(now.as_flattened());
            pairs.all(|(a, b)| (a - b).abs() <= SAME_PLACE)
        })
    }
}

/// The mesh that tells where a side is: that of its first face. Without faces it is the mesh that the
/// region names, or the first one of its component or instance.
fn place_of(scene: &Scene3dData, side: &InterfaceSide) -> Option<usize> {
    let RegionId {
        instance,
        component,
        feature,
    } = side.region;
    let mut meshes = scene.meshes.iter();
    match (side.faces.first(), feature) {
        (Some(face), _) => meshes.position(|m| m.id == face.mesh),
        (None, Feature::Mesh(index)) => meshes.position(|m| {
            m.id == MeshId {
                instance,
                component,
                index,
            }
        }),
        (None, Feature::Layer(_) | Feature::Solid(_) | Feature::Face(_)) => {
            meshes.position(|m| (m.id.instance, m.id.component) == (instance, component))
        }
    }
}

/// The places in the scene of the meshes that tell where both sides are.
pub(super) fn places(scene: &Scene3dData, sides: &[InterfaceSide; 2]) -> Option<[usize; 2]> {
    Some([place_of(scene, &sides[0])?, place_of(scene, &sides[1])?])
}

/// Two regions that meet. The two links do not depend on each other: a pad can carry heat and
/// keep current out.
#[derive(Debug, Clone, PartialEq)]
pub struct Interface {
    /// The host's number for it, once each.
    pub id: u64,
    /// Its name for a person.
    pub name: Arc<str>,
    /// The regions.
    pub sides: [InterfaceSide; 2],
    /// For current.
    pub electrical: Link,
    /// For heat.
    pub thermal: Link,
    /// Where they touch, when something has found it.
    pub patch: Option<ContactPatch>,
    /// Where it comes from, for a person.
    pub provenance: Option<Arc<str>>,
}

/// How a [`Link`] is drawn, beside its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Bonded,
    Isolated,
    Resistance,
    Unresolved,
}

impl From<&Link> for Mark {
    fn from(link: &Link) -> Self {
        match link {
            Link::Bonded => Self::Bonded,
            Link::Isolated => Self::Isolated,
            Link::Resistance { .. } => Self::Resistance,
            Link::Unresolved => Self::Unresolved,
        }
    }
}
