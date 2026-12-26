//! Where a section lies, and the controls that move it.

use ecad_field::geometry::{V3, dot, scaled};
use ecad_field::{FieldError, Plane};
use egui::{ComboBox, DragValue, Ui};

use crate::assembly::LengthUnit;
use crate::scene3d::{OrbitCamera, PlaneEvent, Scene3dData, cut};

/// Which way a section lies.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Facing {
    /// Level, seen from above.
    #[default]
    Xy,
    /// Upright along X, seen from the front (from -Y).
    Xz,
    /// Upright along Y, seen from the right (from +X).
    Yz,
    /// Any way.
    Tilted {
        /// The angle between its normal and Z, degrees.
        tilt: f64,
        /// The direction its normal leans to, counter-clockwise from X, degrees.
        turn: f64,
    },
}

/// Where a section lies. It is plain data for a host to keep with its own state.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SectionPlane {
    /// Which way it lies.
    pub facing: Facing,
    /// The scene coordinate it is at, in millimetres: Z, Y or X. A tilted one is this far from the
    /// origin along its normal.
    pub offset: f64,
    /// Whether it is seen from the other side. What a clip takes away is on the side it is seen
    /// from.
    pub reversed: bool,
}

impl SectionPlane {
    /// The section that lies in `plane` and is seen from its front, as for one that was saved. Its
    /// turn in its own plane is that of [`Self::plane`].
    pub fn of(plane: &Plane) -> Self {
        let n = plane.normal();
        let exact = |axis: V3| dot(n, axis).abs() > 1.0 - 1e-12;
        let (facing, toward) = if exact([0.0, 0.0, 1.0]) {
            (Facing::Xy, 1.0)
        } else if exact([0.0, 1.0, 0.0]) {
            (Facing::Xz, -1.0)
        } else if exact([1.0, 0.0, 0.0]) {
            (Facing::Yz, 1.0)
        } else {
            let tilt = n[0].hypot(n[1]).atan2(n[2]).to_degrees();
            let turn = n[1].atan2(n[0]).to_degrees();
            (Facing::Tilted { tilt, turn }, 1.0)
        };
        let mut section = Self {
            facing,
            ..Self::default()
        };
        let axis = section.axis();
        section.offset = dot(plane.origin(), axis);
        section.reversed = dot(n, axis) * toward < 0.0;
        section
    }

    /// The direction in which [`Self::offset`] grows.
    pub fn axis(&self) -> V3 {
        match self.facing {
            Facing::Xy => [0.0, 0.0, 1.0],
            Facing::Xz => [0.0, 1.0, 0.0],
            Facing::Yz => [1.0, 0.0, 0.0],
            Facing::Tilted { tilt, turn } => {
                let (sin, cos) = tilt.to_radians().sin_cos();
                let (y, x) = turn.to_radians().sin_cos();
                [sin * x, sin * y, cos]
            }
        }
    }

    /// The plane, with its normal toward the side it is seen from. It keeps its axes as it moves,
    /// so what is at a place in it stays there.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when a number is not finite.
    pub fn plane(&self) -> Result<Plane, FieldError> {
        let axis = self.axis();
        let toward = match self.facing {
            Facing::Xz => -1.0,
            Facing::Xy | Facing::Yz | Facing::Tilted { .. } => 1.0,
        };
        let side = if self.reversed { -toward } else { toward };
        Plane::across(scaled(axis, self.offset), scaled(axis, side))
    }

    /// The section through the middle of a scene that opens it for a camera: what a clip takes away is on
    /// the side of the eye.
    pub fn through_middle(facing: Facing, scene: &Scene3dData, camera: &OrbitCamera) -> Self {
        let mut section = Self {
            facing,
            ..Self::default()
        };
        let axis = section.axis();
        let (low, high) = scene.bounds;
        if low[0] <= high[0] {
            let middle = [0, 1, 2].map(|k| f64::midpoint(f64::from(low[k]), f64::from(high[k])));
            section.offset = dot(middle, axis);
        }
        let (_, ahead) = camera.ray([0.0, 0.0], 1.0);
        let ahead = ahead.map(f64::from);
        section.reversed = (section.plane()).is_ok_and(|p| dot(p.normal(), ahead) > 0.0);
        section
    }

    /// Goes along with the handles of [`Self::plane`]: where they move and turn it, and back when the drag is
    /// cancelled. A level section goes to one of `heights` when that is near. Those are of level layers, so
    /// other sections do not snap to them.
    ///
    /// A commit changes nothing: the section is then where the last preview took it, or snapped.
    pub fn follow(&mut self, event: &PlaneEvent, heights: &[LayerHeight]) {
        let (plane, reach) = match event {
            PlaneEvent::Previewed { plane, reach } => (plane, Some(*reach)),
            PlaneEvent::Cancelled { plane } => (plane, None),
            PlaneEvent::Began | PlaneEvent::Committed { .. } => return,
        };
        let is_moved =
            (self.plane()).is_ok_and(|own| dot(own.normal(), plane.normal()) > 1.0 - 1e-12);
        let found = Self::of(plane);
        if !is_moved {
            *self = found;
            if let Facing::Tilted { tilt, turn } = &mut self.facing {
                (*tilt, *turn) = (rounded(*tilt, 1e9), rounded(*turn, 1e9));
            }
        }
        let at = dot(plane.origin(), self.axis());
        let near = (heights.iter())
            .filter(|_| is_moved && self.facing == Facing::Xy)
            .map(|h| h.z)
            .filter(|z| reach.is_some_and(|reach| (z - at).abs() <= reach))
            .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()));
        // A micrometre is less than anyone can see, and reads better. A turn keeps its place exactly, so
        // that a turn back ends where it began.
        let digits = if is_moved && reach.is_some() {
            1e3
        } else {
            1e9
        };
        self.offset = near.unwrap_or(rounded(at, digits));
    }

    /// Back through the origin and seen from its usual side.
    pub fn reset(&mut self) {
        self.offset = 0.0;
        self.reversed = false;
        if let Facing::Tilted { tilt, turn } = &mut self.facing {
            (*tilt, *turn) = (45.0, 0.0);
        }
    }
}

fn rounded(value: f64, digits: f64) -> f64 {
    (value * digits).round() / digits
}

/// A height that a level section snaps to.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerHeight {
    /// The name of the layer.
    pub label: String,
    /// The height in the scene, millimetres.
    pub z: f64,
}

/// The outer face of every copper layer of the scene's own board, from the top down, and the middle
/// of the board. Layers that are filtered out are not among them.
pub fn layer_heights(scene: &Scene3dData) -> Vec<LayerHeight> {
    let mut out = vec![LayerHeight {
        label: "Middle".into(),
        z: 0.0,
    }];
    for (layer, z) in cut::copper_heights(scene) {
        let label = match layer {
            "top_copper" => "Top copper".into(),
            "bottom_copper" => "Bottom copper".into(),
            other => other
                .strip_prefix("inner_copper_")
                .map_or_else(|| other.to_owned(), |n| format!("Inner copper {n}")),
        };
        out.push(LayerHeight { label, z });
    }
    out.sort_by(|a, b| b.z.total_cmp(&a.z));
    out
}

/// Controls for a section of `scene`: which way it lies, its place, the layers it can snap to, the
/// side it is seen from and the way back. Lengths are written and read in `unit`, which for a section of a
/// 3D view is its [`unit`](crate::Scene3dView::unit). Returns whether something changed.
pub fn section_controls(
    ui: &mut Ui,
    section: &mut SectionPlane,
    scene: &Scene3dData,
    unit: LengthUnit,
) -> bool {
    let before = *section;
    ui.horizontal_wrapped(|ui| {
        let name = |facing: Facing| match facing {
            Facing::Xy => "XY",
            Facing::Xz => "XZ",
            Facing::Yz => "YZ",
            Facing::Tilted { .. } => "Tilted",
        };
        let tilted = match section.facing {
            Facing::Xy | Facing::Xz | Facing::Yz => Facing::Tilted {
                tilt: 45.0,
                turn: 0.0,
            },
            facing @ Facing::Tilted { .. } => facing,
        };
        ComboBox::from_id_salt("section facing")
            .selected_text(name(section.facing))
            .width(60.0)
            .show_ui(ui, |ui| {
                for facing in [Facing::Xy, Facing::Xz, Facing::Yz, tilted] {
                    ui.selectable_value(&mut section.facing, facing, name(facing));
                }
            });
        if let Facing::Tilted { tilt, turn } = &mut section.facing {
            for (value, range, hint) in [
                (tilt, 0.0..=180.0, "Angle between the normal and Z"),
                (turn, -180.0..=180.0, "Direction the normal leans to"),
            ] {
                let drag = DragValue::new(value).range(range).speed(0.5).suffix("°");
                ui.add(drag).on_hover_text(hint);
            }
        }
        let [low, high] = reach(scene, section.axis());
        let (axis, speed) = match section.facing {
            Facing::Xy => ("Z ", 0.005),
            Facing::Xz => ("Y ", 0.02),
            Facing::Yz => ("X ", 0.02),
            Facing::Tilted { .. } => ("", 0.02),
        };
        // A micrometre, or less than two.
        let decimals = match unit {
            LengthUnit::Mm => 3,
            LengthUnit::Inch => 4,
            LengthUnit::Mil => 1,
        };
        let mut offset = unit.from_mm(section.offset);
        let drag = DragValue::new(&mut offset)
            .range(unit.from_mm(low)..=unit.from_mm(high))
            .clamp_existing_to_range(false)
            .speed(unit.from_mm(speed))
            .max_decimals(decimals)
            .prefix(axis)
            .suffix(format!(" {}", unit.symbol()));
        let drag = ui.add(drag);
        // Else it stays exactly where it is, whatever the unit rounds.
        if drag.changed() {
            section.offset = unit.to_mm(offset);
        }
        drag.on_hover_text("Drag, or click to type a place");
        if section.facing == Facing::Xy {
            ui.menu_button("Layer", |ui| {
                for height in layer_heights(scene) {
                    let z = unit.from_mm(height.z);
                    let text = format!("{}  {z:.decimals$} {}", height.label, unit.symbol());
                    if ui.button(text).clicked() {
                        section.offset = height.z;
                    }
                }
            });
        }
        if ui
            .button("Flip")
            .on_hover_text("Seen from the other side")
            .clicked()
        {
            section.reversed = !section.reversed;
        }
        if ui.button("Reset").clicked() {
            section.reset();
        }
    });
    *section != before
}

/// From where to where a scene reaches along an axis, with a little room.
fn reach(scene: &Scene3dData, axis: V3) -> [f64; 2] {
    let (low, high) = scene.bounds;
    if low[0] > high[0] {
        return [-1e3, 1e3];
    }
    let end = |far: bool| {
        (0..3).fold(0.0, |sum, k| {
            let v = if (axis[k] > 0.0) == far {
                high[k]
            } else {
                low[k]
            };
            sum + axis[k] * f64::from(v)
        })
    };
    let (from, to) = (end(false), end(true));
    let more = (to - from) * 0.1 + 0.1;
    [from - more, to + more]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(facing: Facing, offset: f64, reversed: bool) -> Plane {
        let section = SectionPlane {
            facing,
            offset,
            reversed,
        };
        section.plane().unwrap()
    }

    #[test]
    fn each_section_is_seen_the_way_a_drawing_shows_it() {
        for (facing, u, v) in [
            (Facing::Xy, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            (Facing::Xz, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            (Facing::Yz, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ] {
            let plane = at(facing, 2.5, false);
            let near = |a: V3, b: V3| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-12);
            assert!(near(plane.u(), u) && near(plane.v(), v), "{plane:?}");
            let turned = at(facing, 2.5, true);
            assert!(near(turned.normal(), scaled(plane.normal(), -1.0)));
            assert!(turned.distance(plane.origin()).abs() < 1e-12, "same place");
            // A place in the plane stays as the plane moves.
            let p = plane.project([1.0, 2.0, 3.0]);
            let further = at(facing, -7.0, false).project([1.0, 2.0, 3.0]);
            assert!((p[0] - further[0]).abs() + (p[1] - further[1]).abs() < 1e-12);
        }
        let tilted = Facing::Tilted {
            tilt: 90.0,
            turn: 90.0,
        };
        assert!((at(tilted, 1.0, false).normal()[1] - 1.0).abs() < 1e-12);
        let nowhere = SectionPlane {
            offset: f64::NAN,
            ..SectionPlane::default()
        };
        assert_eq!(nowhere.plane(), Err(FieldError::Transform));
    }

    #[test]
    fn a_section_is_found_again_from_its_plane() {
        let tilted = |tilt, turn| Facing::Tilted { tilt, turn };
        for facing in [Facing::Xy, Facing::Xz, Facing::Yz, tilted(30.0, -75.0)] {
            for reversed in [false, true] {
                let plane = at(facing, -1.25, reversed);
                let found = SectionPlane::of(&plane);
                let again = found.plane().unwrap();
                assert!(dot(again.normal(), plane.normal()) > 1.0 - 1e-12);
                assert!(again.distance(plane.origin()).abs() < 1e-9, "{found:?}");
                if !matches!(facing, Facing::Tilted { .. }) {
                    assert_eq!((found.facing, found.reversed), (facing, reversed));
                    assert_eq!(found.offset, -1.25);
                }
            }
        }
    }

    #[test]
    fn a_dragged_section_snaps_to_layers_in_reach_and_only_when_level() {
        let heights = [0.79, 0.0, -0.79].map(|z| LayerHeight {
            label: String::new(),
            z,
        });
        let dragged = |section: SectionPlane, by: f64, reach: f64| {
            let plane = section.plane().unwrap();
            let mut section = section;
            // The normal may point the other way.
            let by = by * dot(plane.normal(), section.axis());
            let plane = plane.moved(by);
            section.follow(&PlaneEvent::Previewed { plane, reach }, &heights);
            section.offset
        };
        let level = SectionPlane {
            offset: 0.5,
            ..SectionPlane::default()
        };
        assert_eq!(dragged(level, 0.25, 0.1), 0.79);
        assert_eq!(dragged(level, 0.25, 0.01), 0.75);
        assert_eq!(dragged(level, -0.45, 0.1), 0.0);
        let turned = SectionPlane {
            reversed: true,
            ..level
        };
        assert_eq!(dragged(turned, 0.25, 0.1), 0.79);
        let upright = SectionPlane {
            facing: Facing::Xz,
            ..level
        };
        assert_eq!(dragged(upright, 0.25, 0.1), 0.75);
        let mut back = turned;
        back.reset();
        assert_eq!(back, SectionPlane::default());
    }
}
