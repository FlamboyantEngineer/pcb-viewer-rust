//! Parts and where they stand, written as an assembly.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};

use ecad_model::board::ModelFormat;

use super::facets;
use super::prism::Shapes;
use crate::gzip::unpacked;
use crate::iges::{self, write};
use crate::loaders::{LoadedModel, ModelError, read_bytes, sniff_format};
use crate::math::{IDENTITY, Mat4};
use crate::step::{decode, text};

/// A part of a [`StepAssembly`], which can stand in many places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartId(usize);

/// Things that move together, such as a board with its components.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupId(usize);

/// A product in the file, by the ids of its definition and its shape.
#[derive(Debug, Clone, Copy)]
struct Product {
    definition: u64,
    shape: u64,
}

/// A thing at its place in a group.
#[derive(Debug)]
struct Placed {
    name: String,
    what: What,
    place: Mat4,
}

#[derive(Debug, Clone, Copy)]
enum What {
    Part(usize),
    Group(usize),
}

#[derive(Debug)]
struct Group {
    name: String,
    members: Vec<Placed>,
}

/// An assembly that is being put together. [`Self::finish`] gives the file.
#[derive(Debug)]
pub struct StepAssembly {
    out: String,
    last: u64,
    /// The products of each part. A file can hold several.
    parts: Vec<Vec<Product>>,
    /// The part of each file, by what is in it.
    known: HashMap<(u64, usize), usize>,
    /// The first is the assembly itself.
    groups: Vec<Group>,
}

/// The contexts that the products of the assembly share.
struct Contexts {
    product: u64,
    definition: u64,
    shape: u64,
    origin: u64,
}

impl StepAssembly {
    /// An assembly without parts.
    pub fn new(name: &str) -> Self {
        Self {
            out: String::new(),
            last: 0,
            parts: Vec::new(),
            known: HashMap::new(),
            groups: vec![Group {
                name: name.to_owned(),
                members: Vec::new(),
            }],
        }
    }

    /// Adds a group to another one, or to the assembly without one.
    ///
    /// # Panics
    ///
    /// When `within` is of another assembly.
    pub fn group(&mut self, within: Option<GroupId>, name: &str, place: &Mat4) -> GroupId {
        let id = self.groups.len();
        self.groups.push(Group {
            name: name.to_owned(),
            members: Vec::new(),
        });
        self.put(within, name, What::Group(id), place);
        GroupId(id)
    }

    /// Whether no part has been placed, even in a nested group. A board can leave
    /// an empty group when its body is hidden and none of its models can be added.
    pub fn is_empty(&self) -> bool {
        self.groups
            .iter()
            .flat_map(|group| &group.members)
            .all(|member| matches!(member.what, What::Group(_)))
    }

    /// Puts a part somewhere in a group, or in the assembly without one. The place must only move and turn:
    /// STEP has no scale there, and one in the matrix is lost. [`Self::model`] takes any matrix.
    ///
    /// # Panics
    ///
    /// When `within` is of another assembly.
    pub fn place(&mut self, within: Option<GroupId>, name: &str, part: PartId, place: &Mat4) {
        self.put(within, name, What::Part(part.0), place);
    }

    fn put(&mut self, within: Option<GroupId>, name: &str, what: What, place: &Mat4) {
        let group = within.map_or(0, |g| g.0);
        self.groups[group].members.push(Placed {
            name: name.to_owned(),
            what,
            place: *place,
        });
    }

    /// Adds the model of a file. A STEP file keeps its surfaces, colours and parts, and an IGES file its
    /// surfaces and colours; both are not looked into further than that takes. The others become flat faces
    /// ([`Self::model`]). A file with the same bytes as an earlier one is that part again.
    ///
    /// # Errors
    ///
    /// Why there is no model to add.
    pub fn model_file(
        &mut self,
        name: &str,
        bytes: &[u8],
        format: ModelFormat,
    ) -> Result<PartId, ModelError> {
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let key = (hasher.finish(), bytes.len());
        if let Some(part) = self.known.get(&key) {
            return Ok(PartId(*part));
        }
        let format = match format {
            ModelFormat::Unknown => sniff_format(&unpacked(bytes)?),
            format => format,
        };
        let part = match format {
            ModelFormat::Step => self.step(name, &decode(&unpacked(bytes)?))?,
            ModelFormat::Iges => self.step(name, &iges::to_step(bytes)?.step)?,
            _ => self.model(name, &read_bytes(bytes, format)?, &IDENTITY)?,
        };
        self.known.insert(key, part.0);
        Ok(part)
    }

    /// Adds a decoded model, moved, turned and scaled by a matrix. Each triangle becomes a flat face.
    ///
    /// # Errors
    ///
    /// [`ModelError::Empty`] without a triangle, [`ModelError::TooLarge`] with more than CAD programs can take.
    pub fn model(
        &mut self,
        name: &str,
        model: &LoadedModel,
        by: &Mat4,
    ) -> Result<PartId, ModelError> {
        let shapes = facets::shapes(name, model, by)?;
        self.shapes(name, &shapes).ok_or(ModelError::Empty)
    }

    /// Adds exact bodies as one part. `None` without any.
    pub(super) fn shapes(&mut self, name: &str, shapes: &Shapes) -> Option<PartId> {
        if shapes.bodies.is_empty() {
            return None;
        }
        let written = write::write(name, "", &shapes.bodies, &shapes.faces, false);
        self.step(name, &written.text).ok()
    }

    fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn add(&mut self, entity: &str) -> u64 {
        let id = self.next();
        self.write(id, entity);
        id
    }

    fn write(&mut self, id: u64, entity: &str) {
        let _ = writeln!(self.out, "#{id}={entity};");
    }

    /// Takes over all entities of a STEP file with ids of their own.
    fn step(&mut self, name: &str, file: &str) -> Result<PartId, ModelError> {
        let found = text::Found::read(file).ok_or(ModelError::Damaged)?;
        let mut products = found.products();
        if products.is_empty() {
            // A file of a shape alone gets the product that an assembly needs.
            products = found.shapes().map(|shape| (None, shape)).collect();
        }
        if products.is_empty() {
            return Err(ModelError::Empty);
        }
        let shift = self.last;
        let last = shift
            .checked_add(found.last())
            // Ids for what the assembly adds behind this file are left.
            .filter(|last| *last <= u64::MAX / 2)
            .ok_or(ModelError::TooLarge("ids"))?;
        self.last = last;
        for (id, entity) in found.shifted(shift) {
            self.write(id, &entity);
        }
        let mut part = Vec::with_capacity(products.len());
        for (definition, shape) in products {
            let shape = shape + shift;
            let definition = if let Some(definition) = definition {
                definition + shift
            } else {
                let contexts = self.product_contexts();
                self.product(name, shape, contexts)
            };
            part.push(Product { definition, shape });
        }
        self.parts.push(part);
        Ok(PartId(self.parts.len() - 1))
    }

    fn product_contexts(&mut self) -> (u64, u64) {
        let app = self.add("APPLICATION_CONTEXT('automotive design')");
        self.add(&format!(
            "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"
        ));
        let product = self.add(&format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
        let definition = self.add(&format!(
            "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
        ));
        (product, definition)
    }

    /// Writes a product with a shape. Gives its definition.
    fn product(&mut self, name: &str, shape: u64, (product, definition): (u64, u64)) -> u64 {
        let title = write::quoted(name);
        let product = self.add(&format!("PRODUCT({title},{title},'',(#{product}))"));
        self.add(&format!(
            "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{product}))"
        ));
        let formation = self.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
        let own = self.add(&format!(
            "PRODUCT_DEFINITION('design','',#{formation},#{definition})"
        ));
        let of = self.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{own})"));
        self.add(&format!("SHAPE_DEFINITION_REPRESENTATION(#{of},#{shape})"));
        own
    }

    fn placement(&mut self, m: &Mat4) -> u64 {
        let triple =
            |v: &[f64]| write::real(v[0]) + "," + &write::real(v[1]) + "," + &write::real(v[2]);
        let origin = self.add(&format!("CARTESIAN_POINT('',({}))", triple(&m[12..15])));
        let axis = self.add(&format!("DIRECTION('',({}))", triple(&m[8..11])));
        let across = self.add(&format!("DIRECTION('',({}))", triple(&m[0..3])));
        self.add(&format!(
            "AXIS2_PLACEMENT_3D('',#{origin},#{axis},#{across})"
        ))
    }

    /// Writes a group after those in it.
    fn write_group(&mut self, at: usize, contexts: &Contexts, count: &mut usize) -> Product {
        let group = std::mem::replace(
            &mut self.groups[at],
            Group {
                name: String::new(),
                members: Vec::new(),
            },
        );
        let mut members = Vec::new();
        for member in group.members {
            let products = match member.what {
                What::Part(part) => self.parts[part].clone(),
                What::Group(inner) => vec![self.write_group(inner, contexts, count)],
            };
            let place = self.placement(&member.place);
            members.push((member.name, products, place));
        }
        let mut places = vec![contexts.origin];
        places.extend(members.iter().map(|(_, _, place)| *place));
        let shape = self.add(&format!(
            "SHAPE_REPRESENTATION({},({}),#{})",
            write::quoted(&group.name),
            write::refs(&places),
            contexts.shape
        ));
        let shared = (contexts.product, contexts.definition);
        let definition = self.product(&group.name, shape, shared);
        for (name, products, place) in members {
            for product in products {
                *count += 1;
                let usage = self.add(&format!(
                    "NEXT_ASSEMBLY_USAGE_OCCURRENCE('{count}',{},'',#{definition},#{},$)",
                    write::quoted(&name),
                    product.definition
                ));
                let of = self.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{usage})"));
                let from = self.add(&format!(
                    "ITEM_DEFINED_TRANSFORMATION('','',#{},#{place})",
                    contexts.origin
                ));
                let relation = self.add(&format!(
                    "(REPRESENTATION_RELATIONSHIP('','',#{},#{shape})\
                     REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{from})\
                     SHAPE_REPRESENTATION_RELATIONSHIP())",
                    product.shape
                ));
                self.add(&format!(
                    "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{relation},#{of})"
                ));
            }
        }
        Product { definition, shape }
    }

    /// The file.
    pub fn finish(mut self) -> Vec<u8> {
        let title = write::quoted(&self.groups[0].name);
        let (product, definition) = self.product_contexts();
        let mm = self.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let radian = self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
        let steradian = self.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
        let near = self.add(&format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-03),#{mm},'distance_accuracy_value','')"
        ));
        let shape = self.add(&format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{near}))\
             GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},#{radian},#{steradian}))REPRESENTATION_CONTEXT('',''))"
        ));
        let origin = self.placement(&IDENTITY);
        let contexts = Contexts {
            product,
            definition,
            shape,
            origin,
        };
        self.write_group(0, &contexts, &mut 0);
        let mut file = format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\n\
             FILE_NAME({title},'1970-01-01T00:00:00',(''),(''),'pcb-scene3d','pcb-scene3d','');\n\
             FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\nENDSEC;\nDATA;\n"
        );
        file.push_str(&self.out);
        file.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
        file.into_bytes()
    }
}
