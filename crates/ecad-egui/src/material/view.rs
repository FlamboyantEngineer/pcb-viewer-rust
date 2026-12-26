//! What of the materials is shown. None of it is an assignment.

use std::collections::BTreeSet;

use super::{Group, RegionId};
use crate::scene3d::Scene3dEvents;

/// Where the colours of the materials come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Coloring {
    /// From the material's id: colours that are easy to tell apart. A material keeps its colour when
    /// others are appended.
    #[default]
    Distinct,
    /// From [`Material::color`](super::Material::color), and as above without one.
    Given,
}

/// How regions are shown that are not isolated, or not part of the interface looked at.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Others {
    /// See-through, with this opacity from 0 to 1. Clicks go through them.
    Ghost(f32),
    /// Not at all.
    Hidden,
}

impl Default for Others {
    fn default() -> Self {
        Self::Ghost(0.12)
    }
}

/// Which of the two links of an interface its colour shows. The text beside it has both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Channel {
    /// For current.
    #[default]
    Electrical,
    /// For heat.
    Thermal,
}

/// How a view shows the materials. A host or its agent sets every field at any time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaterialView {
    /// Colours the scene by material. Off, the view is as it was without a map. On, fields, planes,
    /// arrows, lines, pins and wireframe wait; they are back as they were when it goes off.
    pub active: bool,
    /// Where the colours come from.
    pub coloring: Coloring,
    /// Shows these groups and the rest as [`Self::others`] says. Empty shows all.
    pub isolated: BTreeSet<Group>,
    /// How the rest is shown.
    pub others: Others,
    /// The regions that stand out while the rest fades. A name that is not in the scene stays here
    /// and has no effect.
    pub selected: BTreeSet<RegionId>,
    /// Shows the contact patches of the interfaces, over everything else.
    pub interfaces: bool,
    /// Which link their colour shows.
    pub channel: Channel,
    /// The interface looked at, by its number: both its surfaces are marked, and everything but its
    /// two regions is shown as [`Self::others`] says, whatever is isolated.
    pub interface: Option<u64>,
}

/// A change that a person made in the view or in its legend.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaterialEvent {
    /// [`MaterialView::selected`] is another set.
    Selected,
    /// [`MaterialView::isolated`] or [`MaterialView::others`] is another one.
    Isolated,
    /// [`MaterialView::interface`] is another one.
    Interface(Option<u64>),
    /// Colours or the link that interfaces show were changed, or whether they are shown.
    Look,
}

impl MaterialView {
    /// Does what a click in the view usually means: it selects the region or the interface, with
    /// Shift, Ctrl or Cmd it adds or removes a region, and beside everything it ends the selection. A
    /// host with other habits leaves this out and reads the events itself.
    pub fn follow(&mut self, events: &Scene3dEvents) -> Option<MaterialEvent> {
        if !self.active {
            return None;
        }
        if let Some(id) = events.interface_clicked {
            return self.look_at((self.interface != Some(id)).then_some(id));
        }
        match events.region_clicked? {
            Some(region) => self.select(region, events.additive),
            None if events.additive => None,
            None if self.looked_at().is_some() => self.look_at(None),
            None if self.selected.is_empty() => None,
            None => {
                self.selected.clear();
                Some(MaterialEvent::Selected)
            }
        }
    }

    /// Selects a region alone, or with `additive` adds it to the others or takes it from them.
    pub fn select(&mut self, region: RegionId, additive: bool) -> Option<MaterialEvent> {
        let before = self.selected.clone();
        if !additive {
            self.selected.clear();
            self.selected.insert(region);
        } else if !self.selected.remove(&region) {
            self.selected.insert(region);
        }
        (self.selected != before).then_some(MaterialEvent::Selected)
    }

    /// The interface looked at, while interfaces are shown.
    pub(crate) fn looked_at(&self) -> Option<u64> {
        self.interface.filter(|_| self.interfaces)
    }

    /// Looks at an interface, or at none.
    pub fn look_at(&mut self, interface: Option<u64>) -> Option<MaterialEvent> {
        let changed = self.interface != interface;
        self.interface = interface;
        changed.then_some(MaterialEvent::Interface(interface))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Feature;
    use super::*;

    /// PV-MAT-4.2: an interface that is not shown takes no click.
    #[test]
    fn a_click_beside_everything_ends_the_selection_that_is_seen() {
        let region = RegionId {
            instance: 0,
            component: None,
            feature: Feature::Mesh(1),
        };
        let mut view = MaterialView {
            active: true,
            interface: Some(7),
            selected: [region].into(),
            ..MaterialView::default()
        };
        let beside = Scene3dEvents {
            region_clicked: Some(None),
            ..Scene3dEvents::default()
        };
        let mut other = view.clone();
        assert_eq!(view.follow(&beside), Some(MaterialEvent::Selected));
        assert!(view.selected.is_empty());
        other.interfaces = true;
        assert_eq!(other.follow(&beside), Some(MaterialEvent::Interface(None)));
        assert_eq!(other.selected.len(), 1);
    }
}
