//! What a ray meets first in a view: the rules of [`ecad_scene::Raycaster`] with the fields around.

use ecad_field::V3;
use ecad_scene::Hit;
use ecad_scene::internal::{Seen, pick};

use super::fields::FieldFrame;
use super::{CpuMesh, Filter, Scene3dData};
use crate::field::Surroundings;
use crate::field::pick::Picker;

impl FieldFrame {
    /// The surface that a ray finds ([`ecad_scene::Raycaster::pick`]), where it is not faded for what is
    /// around it ([`Self::finds`]). A part whose field is seen through everything is found there too.
    pub fn pick(
        &self,
        data: &Scene3dData,
        shown: &Filter,
        picker: &mut Picker,
        origin: V3,
        dir: V3,
    ) -> Option<Hit> {
        let seen = Seen {
            finds: &|i, m: &CpuMesh| self.finds(m.id, self.surrounded(i) > 0.0),
            is_opaque: &|i, m: &CpuMesh| self.finds(m.id, self.surrounded(i) >= 1.0),
            is_through: &|i| self.surroundings == Surroundings::Through && self.is_covered(i),
        };
        pick(picker, data, &self.cut, shown, &seen, origin, dir)
    }
}
