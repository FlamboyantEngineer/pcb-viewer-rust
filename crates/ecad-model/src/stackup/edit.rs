//! Adding layers to a stack-up.

use super::{DielectricKind, FOIL, MASK, StackLayer, Stackup, copper_at, same_material};
use crate::geometry::Coord;
use crate::layer::{Layer, Side, StackEntry, StackMaterial};

/// One sheet of a common prepreg.
const SHEET: Coord = 100_000;

/// The usual thickness of a layer that is added inside or on a board.
fn usual_thickness(material: StackMaterial) -> Coord {
    match material {
        // Half an ounce of copper, which is usual inside a board.
        StackMaterial::Copper => FOIL / 2,
        StackMaterial::Dielectric
        | StackMaterial::Coverlay
        | StackMaterial::Adhesive
        | StackMaterial::Stiffener => SHEET,
        StackMaterial::SolderMask => MASK,
        StackMaterial::Silkscreen | StackMaterial::SolderPaste => 0,
    }
}

/// How copper layers are named by their place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Naming {
    /// `F.Cu`, `In1.Cu` and `B.Cu`, which are the layers themselves in a KiCad board and no names of a user.
    Kicad,
    /// The keys of the layers, as [`Stackup::standard`] has them.
    Key,
    /// `Inner 1`, for what is added to other boards.
    Inner,
}

impl Naming {
    fn name(self, layer: Layer) -> String {
        match (self, layer) {
            (Self::Kicad, Layer::TOP_COPPER) => "F.Cu".to_owned(),
            (Self::Kicad, Layer::BOTTOM_COPPER) => "B.Cu".to_owned(),
            (Self::Kicad, Layer::Copper(n)) => format!("In{n}.Cu"),
            (Self::Inner, Layer::Copper(n)) => format!("Inner {n}"),
            (Self::Kicad | Self::Key | Self::Inner, _) => layer.key(),
        }
    }

    /// The naming that gave `layer` the name it has. A name of a user belongs to none. `Inner 1` in the source may be
    /// one, so it counts for a layer that was added since only, and there with any number: the one of its place can have
    /// been taken.
    fn of(layer: &StackLayer) -> Option<Self> {
        let (place, name) = (layer.entry.layer?, &layer.entry.name);
        let number = name.strip_prefix("Inner ");
        if layer.was.is_none() && number.is_some_and(|n| n.parse::<usize>().is_ok()) {
            return Some(Self::Inner);
        }
        let mut known = [Self::Kicad, Self::Key].into_iter();
        known.find(|naming| naming.name(place) == *name)
    }
}

impl Stackup {
    /// `word` with the first number from `from` on that no layer has. Names that differ in case, spaces and signs only
    /// count as one.
    fn free_name(&self, word: &str, from: usize) -> String {
        let taken = |name: &String| {
            let mut names = self.layers.iter().map(|l| &l.entry.name);
            names.any(|other| same_material(other, name))
        };
        let mut numbered = (from..).map(|n| format!("{word} {n}"));
        let free = numbered.find(|name| !taken(name));
        free.unwrap_or_else(|| word.to_owned())
    }

    /// Whether the coats have names of KiCad, whose files have only these for the layers themselves.
    fn has_kicad_coats(&self) -> bool {
        let coats = [
            "F.Mask",
            "B.Mask",
            "F.SilkS",
            "B.SilkS",
            "F.Silkscreen",
            "B.Silkscreen",
        ];
        let mut names = self.layers.iter().map(|l| l.entry.name.as_str());
        names.any(|name| coats.contains(&name))
    }

    /// How a new copper layer is named: as the copper that is there, or as KiCad does on a board with its coats.
    fn naming(&self) -> Naming {
        let named = |naming| self.layers.iter().any(|l| Naming::of(l) == Some(naming));
        if self.has_kicad_coats() || named(Naming::Kicad) {
            Naming::Kicad
        } else if named(Naming::Key) {
            Naming::Key
        } else {
            Naming::Inner
        }
    }

    /// The name of the copper layer at `place` from the top.
    fn copper_name(&self, naming: Naming, place: usize, layer: Layer) -> String {
        let name = naming.name(layer);
        let mut names = self.layers.iter().map(|l| &l.entry.name);
        let is_free = !names.any(|other| same_material(other, &name));
        // A KiCad board has the layer under this name whatever a user calls another one.
        let is_fixed = naming == Naming::Kicad && self.has_kicad_coats();
        if naming != Naming::Inner && (is_free || is_fixed) {
            name
        } else {
            self.free_name("Inner", place)
        }
    }

    /// Gives the copper layers their numbers again, from the top, after one was added or removed. A name that only says
    /// the number, such as `In2.Cu`, follows. A name that a user chose stays.
    pub fn renumber(&mut self) {
        self.number(None);
    }

    /// Numbers the copper, and names `new` and what follows its number.
    fn number(&mut self, new: Option<(usize, Naming)>) {
        let copper = self.copper();
        let places = copper.iter().enumerate();
        let places: Vec<_> = places
            .map(|(place, &at)| (at, place, copper_at(place, copper.len())))
            .collect();
        let is_moved =
            |&(at, _, layer): &(usize, usize, Layer)| self.layers[at].entry.layer != Some(layer);
        if !places.iter().any(is_moved) {
            return;
        }
        let mut follow = Vec::new();
        for (at, place, layer) in places {
            let added = new.filter(|(new, _)| *new == at).map(|(_, naming)| naming);
            let entry = &self.layers[at];
            if let Some(naming) = added.or_else(|| Naming::of(entry)) {
                follow.push((at, place, layer, naming));
            }
            self.layers[at].entry.layer = Some(layer);
        }
        // The old names are free before the first new one is given.
        for (at, ..) in &follow {
            self.layers[*at].entry.name.clear();
        }
        for (at, place, layer, naming) in follow {
            self.layers[at].entry.name = self.copper_name(naming, place, layer);
        }
    }

    /// Puts a layer of `material` at `at`, or at the bottom when there are not so many, and numbers the copper again.
    /// It is of the same substance as the nearest layer of its kind above, or else the first below, and as thick. A
    /// dielectric gets the thickness of one sheet instead, and copper is like the first inner layer.
    pub fn insert(&mut self, at: usize, material: StackMaterial, kind: Option<DielectricKind>) {
        let at = at.min(self.layers.len());
        let copper = self.copper();
        let alike = |l: &&StackLayer| l.entry.material == material;
        let example = if material == StackMaterial::Copper {
            let inner = copper.get(1..copper.len().saturating_sub(1));
            let first = inner.and_then(<[usize]>::first);
            first.and_then(|&i| self.layers.get(i))
        } else {
            let above = self.layers.iter().take(at).rfind(alike);
            above.or_else(|| self.layers.iter().find(alike))
        };
        let mut example = example.map(|l| l.entry.clone()).unwrap_or_default();
        // The glass styles belong to a thickness.
        example.properties.construction = None;
        let side = if copper.first().is_none_or(|&first| at <= first) {
            Side::Top
        } else {
            Side::Bottom
        };
        let naming = self.naming();
        let label = material.label(None);
        // KiCad writes `dielectric 1`.
        let alike = self.layers.iter().filter(alike);
        let small = alike.filter(|l| l.entry.name.starts_with(&label.to_lowercase()));
        let word = if small.count() > 0 {
            label.to_lowercase()
        } else {
            label.to_owned()
        };
        let entry = StackEntry {
            layer: match material {
                StackMaterial::SolderMask => Some(Layer::SolderMask(side)),
                StackMaterial::Silkscreen => Some(Layer::Silkscreen(side)),
                StackMaterial::SolderPaste => Some(Layer::SolderPaste(side)),
                _ => None,
            },
            material,
            kind: kind.filter(|_| material == StackMaterial::Dielectric),
            name: if material == StackMaterial::Copper {
                String::new()
            } else {
                self.free_name(&word, 1)
            },
            thickness: if material == StackMaterial::Dielectric || example.thickness <= 0 {
                usual_thickness(material)
            } else {
                example.thickness
            },
            thickness_locked: false,
            ..example
        };
        self.layers.insert(at, StackLayer { was: None, entry });
        self.number((material == StackMaterial::Copper).then_some((at, naming)));
    }

    /// Adds two copper layers around the middle of the board, each with a dielectric. The thickest dielectric there gets
    /// thinner by as much when it is thick enough and not locked, so that the board stays as thick. False when there
    /// are not two copper layers to put them between. The new names count from the top: `In1.Cu` and on for a KiCad
    /// board, otherwise `Inner 1` and on.
    pub fn add_copper_pair(&mut self) -> bool {
        /// What stays of the dielectric in the middle at least.
        const LEAST: Coord = 100_000;
        let copper = self.copper();
        let middle = (copper.len().max(1) - 1) / 2;
        let (Some(&above), Some(&below)) = (copper.get(middle), copper.get(middle + 1)) else {
            return false;
        };
        let thickest = (above + 1..below)
            .filter(|&i| self.layers[i].entry.material == StackMaterial::Dielectric)
            .max_by_key(|&i| self.layers[i].entry.thickness);
        let was = thickest.and_then(|i| self.layers[i].entry.kind);
        // Cores and prepregs take turns with prepreg outside. So the middle turns into the other kind, except in the
        // one core of a two-layer board.
        let other = |kind| match kind {
            DielectricKind::Core => DielectricKind::Prepreg,
            DielectricKind::Prepreg => DielectricKind::Core,
        };
        let (kind, turned) = if copper.len() == 2 {
            (was.map(other), was)
        } else {
            (was, was.map(other))
        };
        let before = self.total_thickness();
        // From above, so that the names count downwards. The first two move what is below.
        self.insert(above + 1, StackMaterial::Dielectric, kind);
        self.insert(above + 2, StackMaterial::Copper, None);
        self.insert(below + 2, StackMaterial::Copper, None);
        self.insert(below + 3, StackMaterial::Dielectric, kind);
        if let Some(at) = thickest {
            let more = self.total_thickness() - before;
            let entry = &mut self.layers[at + 2].entry;
            entry.kind = turned;
            let left = i128::from(entry.thickness) - more;
            if !entry.thickness_locked && left >= i128::from(LEAST) {
                entry.thickness = left as Coord;
            }
        }
        true
    }
}
