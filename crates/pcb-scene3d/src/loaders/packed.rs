//! The binary form of a [`LoadedModel`], for a decoder in another process or a file of models
//! that were decoded before, and that of the parts of a STEP file.
//!
//! Little-endian: [`MAGIC`], then the materials and the meshes, each list and each name behind
//! its length as a `u32`. The parts have `PARTS` in its place. The answer of a decoder that refused
//! the file is [`REFUSED`] and the code of its [`ModelError`].

use std::io::{self, Read, Write};

use super::{LoadedModel, ModelError};
use crate::Material;
use crate::mesh::Mesh;

/// The first bytes, with the version of the form at the end.
const MAGIC: [u8; 8] = *b"PSLMODL\x02";

/// The first bytes when there is a reason instead of a model.
const REFUSED: [u8; 8] = *b"PSLFAIL\x01";

/// Values converted at a time.
const CHUNK: usize = 4096;

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn write_count(w: &mut impl Write, n: usize) -> io::Result<()> {
    let n = u32::try_from(n).map_err(|_| invalid("a list of the model is too long"))?;
    w.write_all(&n.to_le_bytes())
}

fn write_mesh(w: &mut impl Write, mesh: &Mesh) -> io::Result<()> {
    // Without `..`, so that a new field does not compile until it is written.
    let Mesh {
        name,
        material,
        pin,
        positions,
        normals,
        indices,
        // Those of a model are the component's.
        layer: _layer,
        requires: _requires,
    } = mesh;
    write_name(w, name)?;
    write_count(w, *material)?;
    // A pin without a number is none.
    write_name(w, pin.as_deref().unwrap_or_default())?;
    write_count(w, positions.len())?;
    write_words(w, positions)?;
    write_count(w, normals.len())?;
    write_words(w, normals)?;
    write_count(w, indices.len())?;
    for part in indices.chunks(CHUNK) {
        let bytes: Vec<u8> = part.iter().flat_map(|i| i.to_le_bytes()).collect();
        w.write_all(&bytes)?;
    }
    Ok(())
}

fn write_name(w: &mut impl Write, name: &str) -> io::Result<()> {
    write_count(w, name.len())?;
    w.write_all(name.as_bytes())
}

fn write_words<const N: usize>(w: &mut impl Write, values: &[[f32; N]]) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(values.len().min(CHUNK) * N * 4);
    for part in values.chunks(CHUNK) {
        bytes.clear();
        bytes.extend(part.iter().flatten().flat_map(|v| v.to_le_bytes()));
        w.write_all(&bytes)?;
    }
    Ok(())
}

fn read_count(r: &mut impl Read) -> io::Result<usize> {
    let mut bytes = [0; 4];
    r.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes) as usize)
}

/// `n` groups of `N` words. Nothing is allocated for more than the rest of the limit holds.
fn read_words<const N: usize>(
    r: &mut io::Take<impl Read>,
    n: usize,
) -> io::Result<Vec<[[u8; 4]; N]>> {
    if n as u64 > r.limit() / (N as u64 * 4) {
        return Err(invalid("the model is larger than the limit"));
    }
    let mut out = Vec::new();
    let mut bytes = vec![0; n.min(CHUNK) * N * 4];
    while out.len() < n {
        let part = (n - out.len()).min(CHUNK);
        let bytes = &mut bytes[..part * N * 4];
        r.read_exact(bytes)?;
        let (words, _) = bytes.as_chunks::<4>();
        out.extend_from_slice(words.as_chunks::<N>().0);
    }
    Ok(out)
}

fn read_points(r: &mut io::Take<impl Read>) -> io::Result<Vec<[f32; 3]>> {
    let n = read_count(r)?;
    let points = read_words::<3>(r, n)?;
    Ok(points
        .into_iter()
        .map(|p| p.map(f32::from_le_bytes))
        .collect())
}

fn read_name(r: &mut io::Take<impl Read>) -> io::Result<String> {
    let n = read_count(r)?;
    if n as u64 > r.limit() {
        return Err(invalid("the model is larger than the limit"));
    }
    let mut bytes = Vec::new();
    r.by_ref().take(n as u64).read_to_end(&mut bytes)?;
    if bytes.len() < n {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    String::from_utf8(bytes).map_err(|_| invalid("a name of the model is not UTF-8"))
}

fn read_mesh(r: &mut io::Take<impl Read>) -> io::Result<Mesh> {
    let name = read_name(r)?;
    let material = read_count(r)?;
    let pin = Some(read_name(r)?).filter(|pin| !pin.is_empty());
    let positions = read_points(r)?;
    let normals = read_points(r)?;
    let n = read_count(r)?;
    let indices = read_words::<1>(r, n)?;
    Ok(Mesh {
        name,
        material,
        pin,
        positions,
        normals,
        indices: indices
            .into_iter()
            .map(|[i]| u32::from_le_bytes(i))
            .collect(),
        ..Mesh::default()
    })
}

fn write_refusal(w: &mut impl Write, why: ModelError) -> io::Result<()> {
    w.write_all(&REFUSED)?;
    write_name(w, &why.code())
}

/// The first bytes: whether what is expected follows, or the reason that stands in its place.
fn read_start(
    r: &mut io::Take<impl Read>,
    expected: [u8; 8],
) -> io::Result<Result<(), ModelError>> {
    let mut magic = [0; 8];
    r.read_exact(&mut magic)?;
    if magic == REFUSED {
        return Ok(Err(ModelError::from_code(&read_name(r)?)));
    }
    (magic == expected)
        .then_some(Ok(()))
        .ok_or_else(|| invalid("not a decoded model of this version"))
}

/// The rules of [`LoadedModel::validate`] for one mesh.
fn validate_mesh(m: &Mesh, materials: usize) -> Result<(), &'static str> {
    if m.material >= materials {
        return Err("a mesh has a material that does not exist");
    }
    if m.positions.len() != m.normals.len() {
        return Err("a mesh has not one normal for each position");
    }
    if !m.indices.len().is_multiple_of(3) {
        return Err("a mesh has an incomplete triangle");
    }
    if m.indices.iter().any(|&i| i as usize >= m.positions.len()) {
        return Err("a triangle has a vertex that does not exist");
    }
    let mut numbers = m.positions.iter().chain(&m.normals).flatten();
    if !numbers.all(|v| v.is_finite()) {
        return Err("a mesh has a number that is not finite");
    }
    Ok(())
}

impl LoadedModel {
    /// What is wrong with the model, if anything: each mesh has to name a material that exists,
    /// have a normal for each position and whole triangles of its own vertices, and every number
    /// has to be finite.
    ///
    /// # Errors
    ///
    /// The first of these rules that is broken.
    pub fn validate(&self) -> Result<(), &'static str> {
        let finite = |m: &Material| {
            let numbers = [m.metallic, m.roughness];
            m.color.iter().chain(&numbers).all(|v| v.is_finite())
        };
        if !self.materials.iter().all(finite) {
            return Err("a material has a number that is not finite");
        }
        let materials = self.materials.len();
        self.meshes
            .iter()
            .try_for_each(|m| validate_mesh(m, materials))
    }

    /// Writes the model in the binary form that [`Self::read_from`] reads. The form carries a
    /// version, so it can be kept in a file, and is the same on every machine.
    ///
    /// # Errors
    ///
    /// When `w` fails, or a list has more than `u32::MAX` entries.
    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        let Self { materials, meshes } = self;
        w.write_all(&MAGIC)?;
        write_count(w, materials.len())?;
        for material in materials {
            // Without `..`, so that a new field does not compile until it is written.
            let Material {
                name,
                color,
                metallic,
                roughness,
            } = material;
            write_name(w, name)?;
            write_words(w, &[*color])?;
            write_words(w, &[[*metallic, *roughness]])?;
        }
        write_count(w, meshes.len())?;
        meshes.iter().try_for_each(|mesh| write_mesh(w, mesh))
    }

    /// Reads a model that [`Self::write_to`] wrote, from at most `limit` bytes, and checks it with
    /// [`Self::validate`]. Damaged bytes give an error and never more memory than about twice
    /// `limit`. Bytes after the model are left in `r`.
    ///
    /// # Errors
    ///
    /// When `r` fails or ends early, the bytes are of another form or version, the model is
    /// larger than `limit` or it is not valid.
    pub fn read_from(r: impl Read, limit: u64) -> io::Result<Self> {
        Self::read_answer(r, limit)?.map_err(|_| invalid("a refusal in place of a model"))
    }

    /// Writes what a decoder says of a file: the model as [`Self::write_to`] does, or why there is none.
    /// [`Self::read_answer`] reads it. For a program that has its models decoded in another process.
    ///
    /// # Errors
    ///
    /// As [`Self::write_to`].
    pub fn write_answer(answer: &Result<Self, ModelError>, w: &mut impl Write) -> io::Result<()> {
        match answer {
            Ok(model) => model.write_to(w),
            Err(why) => write_refusal(w, *why),
        }
    }

    /// Reads what [`Self::write_answer`] wrote, as [`Self::read_from`] reads a model.
    ///
    /// # Errors
    ///
    /// As [`Self::read_from`]. The refusal of a file is no error of this kind.
    pub fn read_answer(r: impl Read, limit: u64) -> io::Result<Result<Self, ModelError>> {
        let mut r = r.take(limit);
        if let Err(why) = read_start(&mut r, MAGIC)? {
            return Ok(Err(why));
        }
        let mut model = Self::default();
        for _ in 0..read_count(&mut r)? {
            let name = read_name(&mut r)?;
            let values = read_words::<6>(&mut r, 1)?;
            let [red, green, blue, alpha, metallic, roughness] = values
                .first()
                .map_or([0.0; 6], |v| v.map(f32::from_le_bytes));
            model.materials.push(Material {
                name,
                color: [red, green, blue, alpha],
                metallic,
                roughness,
            });
        }
        for _ in 0..read_count(&mut r)? {
            model.meshes.push(read_mesh(&mut r)?);
        }
        model.validate().map_err(invalid)?;
        Ok(Ok(model))
    }
}

#[cfg(feature = "step")]
pub(crate) mod parts {
    use super::{
        Read, Write, invalid, io, read_count, read_mesh, read_name, read_start, read_words,
        validate_mesh, write_count, write_mesh, write_name, write_refusal, write_words,
    };
    use crate::loaders::ModelError;
    use crate::step::StepPart;

    /// [`super::MAGIC`] for the parts of a STEP file.
    const PARTS: [u8; 8] = *b"PSLPART\x02";

    pub(crate) fn write_answer(
        answer: &Result<Vec<StepPart>, ModelError>,
        w: &mut impl Write,
    ) -> io::Result<()> {
        let parts = match answer {
            Ok(parts) => parts,
            Err(why) => return write_refusal(w, *why),
        };
        w.write_all(&PARTS)?;
        write_count(w, parts.len())?;
        for part in parts {
            let StepPart {
                id,
                name,
                color,
                mesh,
                faces,
            } = part;
            write_name(w, id)?;
            write_name(w, name)?;
            write_count(w, usize::from(color.is_some()))?;
            write_words(w, color.as_slice())?;
            write_mesh(w, mesh)?;
            write_count(w, faces.len())?;
            for face in faces {
                w.write_all(&face.to_le_bytes())?;
            }
        }
        Ok(())
    }

    pub(crate) fn read_answer(
        r: impl Read,
        limit: u64,
    ) -> io::Result<Result<Vec<StepPart>, ModelError>> {
        let mut r = r.take(limit);
        if let Err(why) = read_start(&mut r, PARTS)? {
            return Ok(Err(why));
        }
        let mut out = Vec::new();
        for _ in 0..read_count(&mut r)? {
            let id = read_name(&mut r)?;
            let name = read_name(&mut r)?;
            let colors = read_count(&mut r)?;
            if colors > 1 {
                return Err(invalid("a part has more than one colour"));
            }
            let color = read_words::<4>(&mut r, colors)?.pop();
            let color = color.map(|c| c.map(f32::from_le_bytes));
            if color.iter().flatten().any(|v| !v.is_finite()) {
                return Err(invalid("a colour has a number that is not finite"));
            }
            let mesh = read_mesh(&mut r)?;
            // A part has no list of materials: its mesh keeps the first place.
            validate_mesh(&mesh, 1).map_err(invalid)?;
            let n = read_count(&mut r)?;
            let faces = read_words::<2>(&mut r, n)?;
            let number = |[low, high]: [[u8; 4]; 2]| {
                u64::from(u32::from_le_bytes(low)) | u64::from(u32::from_le_bytes(high)) << 32
            };
            out.push(StepPart {
                id,
                name,
                color,
                mesh,
                faces: faces.into_iter().map(number).collect(),
            });
        }
        Ok(Ok(out))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::mesh::Mesh;

        fn sample() -> Vec<StepPart> {
            let mut mesh = Mesh::new("", 0);
            mesh.triangle([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.25]);
            let body = StepPart {
                id: "1".into(),
                name: "Gehäuse".into(),
                color: None,
                mesh,
                faces: vec![7, u64::MAX - 1],
            };
            let pin = StepPart {
                id: "1.1".into(),
                color: Some([0.8, 0.7, 0.6, 1.0]),
                faces: Vec::new(),
                ..body.clone()
            };
            vec![body, pin]
        }

        fn packed(parts: &[StepPart]) -> Vec<u8> {
            let mut bytes = Vec::new();
            write_answer(&Ok(parts.to_vec()), &mut bytes).unwrap();
            bytes
        }

        fn read(bytes: &[u8], limit: u64) -> io::Result<Vec<StepPart>> {
            read_answer(bytes, limit).map(Result::unwrap)
        }

        /// PV-MOD-7.3
        #[test]
        fn parts_are_read_back_as_they_were_written() {
            let parts = sample();
            let bytes = packed(&parts);
            let limit = bytes.len() as u64;
            assert_eq!(read(&bytes[..], limit).unwrap(), parts);
            assert!(read(&bytes[..], limit - 1).is_err());
            for end in 0..bytes.len() {
                assert!(read(&bytes[..end], limit).is_err(), "cut at {end}");
            }
        }

        /// PV-MOD-7.3
        #[test]
        fn parts_that_break_a_rule_are_refused() {
            let broken: [fn(&mut StepPart); 4] = [
                |p| p.color = Some([f32::NAN; 4]),
                |p| p.mesh.indices[0] = 9,
                |p| p.mesh.material = 1,
                |p| p.mesh.positions[0][0] = f32::INFINITY,
            ];
            for (i, damage) in broken.iter().enumerate() {
                let mut parts = sample();
                damage(&mut parts[1]);
                assert!(read(&packed(&parts)[..], 1 << 20).is_err(), "case {i}");
            }
            assert!(
                crate::loaders::LoadedModel::read_from(&packed(&sample())[..], 1 << 20).is_err()
            );
        }

        /// PV-MOD-7.5
        #[test]
        fn a_refusal_stands_in_place_of_the_parts() {
            let mut bytes = Vec::new();
            write_answer(&Err(ModelError::Empty), &mut bytes).unwrap();
            assert_eq!(read_answer(&bytes[..], 99).unwrap(), Err(ModelError::Empty));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> LoadedModel {
        let mut lead = Mesh::new("lead", 1);
        lead.triangle([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.25]);
        lead.pin = Some("A2".into());
        let mut body = Mesh::new("Gehäuse", 0);
        // More vertices than are converted at a time.
        for i in 0..CHUNK {
            let x = i as f64;
            body.triangle([x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x, 1.0, 0.0]);
        }
        let material = |name: &str, metallic| Material {
            name: name.into(),
            color: [0.8, 0.7, 0.6, 0.5],
            metallic,
            roughness: 0.2,
        };
        LoadedModel {
            materials: vec![material("resin", 0.0), material("tin", 1.0)],
            meshes: vec![lead, body, Mesh::new("", 0)],
        }
    }

    fn packed(model: &LoadedModel) -> Vec<u8> {
        let mut bytes = Vec::new();
        model.write_to(&mut bytes).unwrap();
        bytes
    }

    fn read(bytes: &[u8]) -> io::Result<LoadedModel> {
        LoadedModel::read_from(bytes, 1 << 24)
    }

    /// PV-MOD-7.1
    #[test]
    fn a_decoded_model_is_read_back_as_it_was_written() {
        for model in [sample(), LoadedModel::default()] {
            let mut bytes = packed(&model);
            assert_eq!(read(&bytes).unwrap(), model);
            bytes.extend(b"next");
            let mut rest = bytes.as_slice();
            assert_eq!(LoadedModel::read_from(&mut rest, 1 << 24).unwrap(), model);
            assert_eq!(rest, b"next", "what follows is left for the caller");
        }
    }

    /// PV-MOD-7.5
    #[test]
    fn an_answer_says_why_there_is_no_model() {
        let mut bytes = Vec::new();
        for why in [
            ModelError::Unsupported,
            ModelError::Damaged,
            ModelError::DamagedAt { line: 12 },
            ModelError::Empty,
            ModelError::TooLarge("triangles"),
            ModelError::TooLarge("bytes"),
        ] {
            bytes.clear();
            LoadedModel::write_answer(&Err(why), &mut bytes).unwrap();
            assert_eq!(LoadedModel::read_answer(&bytes[..], 99).unwrap(), Err(why));
            for end in 0..bytes.len() {
                assert!(LoadedModel::read_answer(&bytes[..end], 99).is_err());
            }
            // One that wants a model alone gets none.
            assert!(read(&bytes).is_err());
        }
        let answer = Ok(sample());
        bytes.clear();
        LoadedModel::write_answer(&answer, &mut bytes).unwrap();
        assert_eq!(bytes, packed(&sample()), "a model is written as before");
        assert_eq!(
            LoadedModel::read_answer(&bytes[..], 1 << 24).unwrap(),
            answer
        );
    }

    /// PV-MOD-7.2
    #[test]
    fn a_cut_or_oversized_message_is_an_error() {
        let mut small = sample();
        small.meshes.truncate(1);
        let bytes = packed(&small);
        for end in 0..bytes.len() {
            assert!(read(&bytes[..end]).is_err(), "cut at {end}");
        }
        let limit = bytes.len() as u64;
        assert!(LoadedModel::read_from(&bytes[..], limit).is_ok());
        assert!(LoadedModel::read_from(&bytes[..], limit - 1).is_err());
        // A length far beyond the data allocates nothing for it.
        for count in [&[1, 0, 0, 0, 255, 255, 255, 255][..], &[255; 4]] {
            let mut bytes = MAGIC.to_vec();
            bytes.extend(count);
            assert!(read(&bytes).is_err());
        }
        let mut old = bytes;
        old[7] = 0;
        assert!(read(&old).is_err(), "another version");
    }

    /// PV-MOD-7.2
    #[test]
    fn a_model_that_breaks_a_rule_is_refused() {
        let broken: [fn(&mut LoadedModel); 6] = [
            |m| m.meshes[0].indices[0] = 5,
            |m| m.meshes[0].indices.truncate(2),
            |m| m.meshes[0].normals.truncate(2),
            |m| m.meshes[0].material = 2,
            |m| m.meshes[0].positions[1][2] = f32::NAN,
            |m| m.materials[1].roughness = f32::INFINITY,
        ];
        assert_eq!(sample().validate(), Ok(()));
        for (i, damage) in broken.iter().enumerate() {
            let mut model = sample();
            damage(&mut model);
            let why = model.validate().unwrap_err();
            let refused = read(&packed(&model)).unwrap_err();
            assert_eq!(refused.to_string(), why, "case {i}");
        }
    }
}
