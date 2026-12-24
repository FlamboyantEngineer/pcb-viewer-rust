//! The window: the view, the legend beside it, and what a host does with the events.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::material::{Channel, Group, MaterialEvent, Others, RegionId, material_legend};
use ecad_egui::{Clip, FieldLayer, Scene3dView, color_legend};
use ecad_field::{ColorScale, FieldError, FieldInfo, Plane, Samples, Transform};
use eframe::egui::{Panel, Rect, ScrollArea, Ui};

use crate::assembly::Assembly;
use crate::map::{PAD_ON_CHIP, material_map};

/// The thickness of the first lid and of the one that replaces it.
const LIDS: [f64; 2] = [1.5, 2.5];

/// The states that a picture is taken of. The same words open the web page in one:
/// `index.html?show=isolated`.
pub const SHOTS: [&str; 11] = [
    "original",
    "materials",
    "open",
    "isolated",
    "selected",
    "thermal",
    "electrical",
    "contact",
    "replaced",
    "turned",
    "field",
];

/// The host.
pub struct App {
    /// The view.
    pub view: Scene3dView,
    /// Where it was drawn last.
    pub scene: Rect,
    assembly: Assembly,
    second_lid: bool,
    last: Option<MaterialEvent>,
    hovered: Option<RegionId>,
}

impl App {
    /// The assembly with its materials shown.
    ///
    /// # Errors
    /// When the scene or the field cannot be made.
    pub fn new() -> Result<Self, FieldError> {
        let assembly = Assembly::new(LIDS[0])?;
        let mut view = Scene3dView::new(Arc::new(assembly.data.clone()));
        view.set_materials(Some(Arc::new(material_map(&assembly))));
        view.material_view.active = true;
        view.camera.yaw = -62.0;
        view.camera.pitch = 32.0;
        view.set_fields(vec![Arc::new(height(&assembly)?)]);
        Ok(Self {
            view,
            scene: Rect::NOTHING,
            assembly,
            second_lid: false,
            last: None,
            hovered: None,
        })
    }

    /// Goes to one of [`SHOTS`]. Gives whether there is one with that name.
    ///
    /// # Errors
    /// When the scene, the field or the cut cannot be made.
    pub fn show_state(&mut self, name: &str) -> Result<bool, FieldError> {
        if !SHOTS.contains(&name) {
            return Ok(false);
        }
        *self = Self::new()?;
        let open = || Plane::across([0.0, 0.0, 0.0], [0.0, -1.0, 0.0]).map(Clip::new);
        let lid = self.regions_named("lid");
        let looks = &mut self.view.material_view;
        let material = |id: &str| Group::Material(id.into());
        match name {
            "original" | "field" => looks.active = false,
            "open" => self.view.clip = Some(open()?),
            "isolated" => {
                looks.isolated = ["silicone", "c194", "alloy-42", "silicon"]
                    .map(material)
                    .into();
            }
            "selected" => {
                looks.isolated = [material("al-6061")].into();
                looks.others = Others::Hidden;
                looks.selected = lid;
            }
            "thermal" | "electrical" => {
                looks.interfaces = true;
                looks.isolated = ["mould", "gap-pad", "copper"].map(material).into();
                if name == "thermal" {
                    looks.channel = Channel::Thermal;
                }
            }
            "contact" => {
                looks.interfaces = true;
                looks.interface = Some(PAD_ON_CHIP);
            }
            "replaced" => self.replace_lid()?,
            "turned" => {
                self.view.camera.yaw = -20.0;
                self.view.camera.pitch = 60.0;
                self.replace_lid()?;
            }
            _ => {}
        }
        if name != "field" {
            self.view.set_fields(Vec::new());
        }
        Ok(true)
    }

    fn regions_named(&self, name: &str) -> BTreeSet<RegionId> {
        let regions = self.assembly.data.regions().into_iter();
        let named = regions.filter(|r| &*r.name == name);
        named.map(|r| r.id).collect()
    }

    /// Another lid comes from somewhere else. The host keeps its map: the assignment of the old lid
    /// is out of date now, and the view says so.
    ///
    /// # Errors
    /// When the scene or the field cannot be made.
    pub fn replace_lid(&mut self) -> Result<(), FieldError> {
        self.second_lid = !self.second_lid;
        let before = std::mem::replace(
            &mut self.assembly,
            Assembly::new(LIDS[usize::from(self.second_lid)])?,
        );
        // What is as it was keeps its buffers, so that the view uploads only the lid.
        for mesh in &mut self.assembly.data.meshes {
            if let Some(old) = before.data.mesh(mesh.id)
                && old.vertices == mesh.vertices
                && old.indices == mesh.indices
            {
                mesh.vertices = Arc::clone(&old.vertices);
                mesh.indices = Arc::clone(&old.indices);
            }
        }
        self.view.set_data(Arc::new(self.assembly.data.clone()));
        let fields = if self.view.fields().is_empty() {
            Vec::new()
        } else {
            vec![Arc::new(height(&self.assembly)?)]
        };
        self.view.set_fields(fields);
        Ok(())
    }

    /// Makes the map again for the assembly as it is.
    pub fn assign(&mut self) {
        let map = material_map(&self.assembly);
        self.view.set_materials(Some(Arc::new(map)));
    }

    fn controls(&mut self, ui: &mut Ui) -> Result<(), FieldError> {
        ui.horizontal_wrapped(|ui| -> Result<(), FieldError> {
            if ui.button("Replace the lid").clicked() {
                self.replace_lid()?;
            }
            if ui.button("Assign materials again").clicked() {
                self.assign();
            }
            let mut open = self.view.clip.is_some();
            if ui.checkbox(&mut open, "Cut open").changed() {
                let plane = Plane::across([0.0; 3], [0.0, -1.0, 0.0])?;
                self.view.clip = open.then(|| Clip::new(plane));
            }
            let mut field = !self.view.fields().is_empty();
            if ui.checkbox(&mut field, "Have a field").changed() {
                let fields = if field {
                    vec![Arc::new(height(&self.assembly)?)]
                } else {
                    Vec::new()
                };
                self.view.set_fields(fields);
            }
            Ok(())
        })
        .inner?;
        ui.separator();
        self.last = material_legend(ui, &mut self.view).or(self.last.take());
        if let Some(field) = self.view.fields().first()
            && !self.view.material_view.active
        {
            ui.separator();
            color_legend(ui, "Height", field.scale(), None, 160.0);
        }
        Ok(())
    }

    /// Draws one frame.
    pub fn show(&mut self, ui: &mut Ui) {
        let status = match (&self.last, self.hovered) {
            (_, Some(region)) => self.describe(region),
            (Some(event), None) => format!("Last change: {event:?}"),
            (None, None) => "Click a solid, or a contact while interfaces are shown.".to_owned(),
        };
        Panel::bottom("status").show(ui, |ui| ui.label(status));
        let side = Panel::right("materials").default_size(330.0);
        let result = side.show(ui, |ui| {
            let scroll = ScrollArea::vertical().auto_shrink(false);
            scroll.show(ui, |ui| self.controls(ui)).inner
        });
        if let Err(error) = result.inner {
            ui.label(format!("The scene could not be made: {error}"));
        }
        let selected = BTreeSet::new();
        let events = self.view.show(ui, &selected);
        self.hovered = events.region_hovered;
        self.scene = events.response.as_ref().map_or(self.scene, |r| r.rect);
        // What a click means is the host's choice. This is the usual one.
        self.last = self.view.material_view.follow(&events).or(self.last.take());
    }

    /// What the host knows of a region, for its status line.
    fn describe(&mut self, id: RegionId) -> String {
        let (Some(checked), Some(map)) = (self.view.checked_materials(), self.view.materials())
        else {
            return String::new();
        };
        let Some(region) = checked.region(id) else {
            return String::new();
        };
        let material = region.material.and_then(|m| map.materials.get(m));
        let material = material.map_or("no material", |m| &m.name);
        format!(
            "{} ({id}): {material}, {:?}",
            region.region.name, region.state
        )
    }
}

/// A field over the housing and the lid: the height in the scene. It waits while the materials are
/// shown.
fn height(assembly: &Assembly) -> Result<FieldLayer, FieldError> {
    let info = FieldInfo {
        id: "height".into(),
        name: "Height".into(),
        unit: "mm".into(),
        ..FieldInfo::default()
    };
    let mut layer = FieldLayer::new(&assembly.data, info, ColorScale::linear(-5.0, 6.5)?);
    for mesh in &assembly.data.meshes {
        if !["housing", "lid"].contains(&&*mesh.name) {
            continue;
        }
        let place = Transform::new(mesh.transform.map(f64::from))?;
        let heights = mesh.positions().map(|p| place.point(p.map(f64::from))[2]);
        let values: Vec<f32> = heights.map(|z| z as f32).collect();
        layer.on_vertices(&assembly.data, mesh.id, Samples::new(values))?;
    }
    Ok(layer)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}
