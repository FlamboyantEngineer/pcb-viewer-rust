//! Adding layers to a stack-up.

use super::{DielectricKind, FOIL, MASK, StackLayer, Stackup};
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

impl Stackup {
    /// A name that no layer has: `word` with the first free number.
    fn free_name(&self, word: &str) -> String {
        let names: Vec<&str> = self.layers.iter().map(|l| l.entry.name.as_str()).collect();
        let mut numbered = (1..).map(|n| format!("{word} {n}"));
        let free = numbered.find(|name| !names.contains(&name.as_str()));
        free.unwrap_or_else(|| word.to_owned())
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
        let word = match material {
            StackMaterial::Copper => "Inner",
            _ => material.label(None),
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
            name: self.free_name(word),
            thickness: if material == StackMaterial::Dielectric || example.thickness <= 0 {
                usual_thickness(material)
            } else {
                example.thickness
            },
            thickness_locked: false,
            ..example
        };
        self.layers.insert(at, StackLayer { was: None, entry });
        self.renumber();
    }

    /// Adds two copper layers around the middle of the board, each with a dielectric. The thickest dielectric there gets
    /// thinner by as much when it is thick enough and not locked, so that the board stays as thick. False when there
    /// are not two copper layers to put them between.
    pub fn add_copper_pair(&mut self) -> bool {
        /// What stays of the dielectric in the middle at least.
        const LEAST: Coord = 100_000;
        let copper = self.copper();
        let middle = (copper.len().max(1) - 1) / 2;
        let (Some(&above), Some(&below)) = (copper.get(middle), copper.get(middle + 1)) else {
            return false;
        };
        let gap = self.layers.get(above + 1..below).unwrap_or_default();
        let thickest = gap.iter().enumerate();
        let thickest = thickest.max_by_key(|(_, l)| l.entry.thickness);
        let (at, was) = thickest.map_or((above, None), |(i, l)| (above + 1 + i, l.entry.kind));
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
        let before = self.thickness();
        // From below, so that the places above stay.
        self.insert(below, StackMaterial::Dielectric, kind);
        self.insert(below, StackMaterial::Copper, None);
        self.insert(above + 1, StackMaterial::Copper, None);
        self.insert(above + 1, StackMaterial::Dielectric, kind);
        let more = self.thickness() - before;
        if let Some(StackLayer { entry, .. }) = self.layers.get_mut(at + 2)
            && entry.material != StackMaterial::Copper
        {
            entry.kind = turned;
            if !entry.thickness_locked && entry.thickness - more >= LEAST {
                entry.thickness -= more;
            }
        }
        true
    }
}
