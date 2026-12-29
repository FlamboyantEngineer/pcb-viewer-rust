//! Native inspection lab. Captures the same cut and highlighted cell in two themes.

use std::{collections::BTreeSet, path::PathBuf, process::ExitCode, sync::Arc};

use ecad_egui::{
    Clip, OrbitCamera, Projection, Scene3dData, Scene3dLook, Scene3dView, Section, SectionView,
    field::{
        color_legend,
        inspection::{CellTag, Inspection, Mode, Options},
    },
    scene3d::{SetupAnchor, SetupMarker},
};
use ecad_field::{CellMesh, Cuboid, FieldError, Plane, Transform};
use eframe::egui::{Color32, Theme, Ui};
use viewer_shell::{Outcome, Pictures, Script};

const SIZE: [f32; 2] = [1280., 650.];

struct Lab {
    scene: Scene3dView,
    section: SectionView,
    inspection: Inspection,
    plane: Plane,
    cells: usize,
    selected: usize,
    theme: Theme,
}

impl Lab {
    fn new(theme: Theme, large: bool) -> Result<Self, FieldError> {
        let mut section = SectionView::default();
        let [nx, ny, nz]: [usize; 3] = if large { [120, 65, 24] } else { [36, 21, 12] };
        let mut tags = Vec::new();
        let mut boxes = Vec::new();
        let mut z = 0.;
        for k in 0..nz {
            let thickness = [1., 0.5, 0.25, 0.75][k % 4];
            for j in 0..ny {
                for i in 0..nx {
                    let center_mm = [
                        i as f64 + 0.5 - nx as f64 / 2.,
                        j as f64 - (ny / 2) as f64,
                        z + thickness / 2.,
                    ];
                    boxes.push(Cuboid {
                        center_mm,
                        axes: Transform::IDENTITY.axes(),
                        size_mm: [1., 1., thickness],
                    });
                    let sides = [
                        i == 0,
                        i + 1 == nx,
                        j == 0,
                        j + 1 == ny,
                        k == 0,
                        k + 1 == nz,
                    ]
                    .into_iter()
                    .enumerate()
                    .fold(0, |bits, (side, exposed)| {
                        bits | (u8::from(exposed) << side)
                    });
                    tags.push(CellTag {
                        body: k,
                        material: Some(k % 4),
                        sides,
                        visible: true,
                    });
                }
            }
            z += thickness;
        }
        // A field-only scene has no physical meshes from which to infer the camera depths.
        let mut data = Scene3dData::default();
        let [x, y] = [nx, ny].map(|n| n as f32 / 2.);
        data.bounds = ([-x, -y, 0.], [x, y, z as f32]);
        let data = Arc::new(data);
        let mut scene = Scene3dView::new(Arc::clone(&data));
        let mesh = CellMesh::new(data.revision(), boxes)?;
        let plane = Plane::with_u([0.; 3], [0., -1., 0.], [1., 0., 0.])?;
        let selected = (nz / 3 * ny + ny / 2) * nx + nx / 3;
        let accent = [248, 95, 32];
        let (mode, ink) = if theme == Theme::Light {
            let background = Color32::from_rgb(248, 249, 251);
            scene.background = background;
            section.background = background;
            scene.look = Scene3dLook::light();
            section.look = Scene3dLook::light();
            (Mode::Wire, [36, 68, 90])
        } else {
            (Mode::Aspect, [24, 34, 52])
        };
        let options = Options {
            mode,
            selected: Some((selected, None)),
            plane: Some(plane),
            ink,
            accent,
            ..Options::default()
        };
        let inspection = Inspection::new(&data, &mesh, &tags, &options)?;
        scene.set_fields(inspection.layers.clone());
        scene.set_field_planes(inspection.planes.clone());
        scene.clip = Some(Clip::new(plane));
        let mut camera = OrbitCamera::default();
        camera.projection = Projection::Parallel;
        camera.target = [0., ny as f32 / 4., z as f32 / 2.];
        camera.distance = nx as f32 * 2.05;
        camera.pitch = 30.;
        camera.yaw = -58.;
        scene.restore_camera(camera);
        let chosen = mesh.cells()[selected];
        let mut center = chosen.center_mm;
        center[2] += chosen.size_mm[2] / 2.;
        scene.setup.push(SetupMarker {
            id: format!("contact-{selected}"),
            label: "Contact center (1 mm\u{b2})".into(),
            anchor: SetupAnchor::World(center),
            color: Color32::from_rgb(accent[0], accent[1], accent[2]),
            enabled: true,
            selected: true,
        });
        Ok(Self {
            scene,
            section,
            inspection,
            plane,
            cells: mesh.cells().len(),
            selected,
            theme,
        })
    }

    fn show(&mut self, ui: &mut Ui) {
        ui.ctx().set_theme(self.theme);
        let inspection = &self.inspection;
        ui.horizontal(|ui| {
            ui.heading("Numerical cells");
            ui.separator();
            ui.label(format!("{} cells", self.cells));
            ui.separator();
            ui.label(format!(
                "{} of {} surface outlines",
                inspection.shown_sides, inspection.total_sides
            ));
            ui.separator();
            ui.label(format!("Selected cell {}", self.selected));
        });
        ui.separator();
        if let Some((name, scale, stats)) = inspection.legend() {
            eframe::egui::Panel::right("legend")
                .exact_size(134.)
                .show(ui, |ui| {
                    color_legend(ui, name, scale, Some(&stats), ui.available_height() * 0.75);
                });
        }
        ui.columns(2, |columns| {
            columns[0].label("Clipped mesh");
            self.scene.show(&mut columns[0], &BTreeSet::new());
            columns[1].label("XZ section at Y = 0 mm");
            self.section.show(
                &mut columns[1],
                &Section {
                    scene: self.scene.data(),
                    plane: &self.plane,
                    field: inspection.planes.first(),
                    pins: &[],
                },
            );
        });
    }
}

struct Shots {
    folder: PathBuf,
    pictures: Pictures,
    frame: usize,
    saved: Vec<PathBuf>,
    lab: Lab,
}

impl Script for Shots {
    fn step(&mut self, ui: &mut Ui, _: &mut eframe::Frame) -> Result<Option<String>, String> {
        const NAMES: [&str; 4] = ["cells-light", "cells-dark", "large-light", "large-dark"];
        if let Some(image) = self.pictures.take()? {
            if self.lab.scene.fields_unavailable() || self.lab.section.field_unavailable() {
                return Err("Field rendering unavailable".into());
            }
            self.saved.push(viewer_shell::save(
                &self.folder,
                NAMES[self.saved.len()],
                &image,
            )?);
            let next = self.saved.len();
            if next == NAMES.len() {
                return Ok(Some(viewer_shell::lines(&self.saved)));
            }
            let theme = if next.is_multiple_of(2) {
                Theme::Light
            } else {
                Theme::Dark
            };
            self.lab = Lab::new(theme, next >= 2).map_err(|e| e.to_string())?;
            self.frame = 0;
        }
        eframe::egui::CentralPanel::default().show(ui, |ui| self.lab.show(ui));
        if self.pictures.sized(ui.ctx(), SIZE, 1.) {
            self.frame += 1;
            if self.frame == 8 {
                self.pictures.request(ui.ctx());
            }
        }
        Ok(None)
    }
}

fn capture() -> Outcome {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("Give an output directory for the four screenshots")?;
    let shots = Shots {
        folder: viewer_shell::folder(path)?,
        pictures: Pictures::default(),
        frame: 0,
        saved: Vec::new(),
        lab: Lab::new(Theme::Light, false).map_err(|e| e.to_string())?,
    };
    viewer_shell::run(
        "cell-inspection",
        viewer_shell::options("Numerical cells", SIZE),
        shots,
    )
}

fn main() -> ExitCode {
    viewer_shell::exit(capture())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_contact_keeps_its_centroid_and_area_in_the_section() {
        let lab = Lab::new(Theme::Dark, false).unwrap();
        let mark = &lab.scene.setup[0];
        assert!(mark.selected && mark.enabled);
        assert_eq!(mark.label, "Contact center (1 mm\u{b2})");
        assert_eq!(mark.anchor, SetupAnchor::World([-5.5, 0., 3.5]));
        assert_eq!(lab.inspection.planes.len(), 1);
        assert_eq!(lab.inspection.total_sides, 2880);
    }
}
