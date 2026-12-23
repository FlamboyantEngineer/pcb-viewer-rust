//! The binary form of a [`LoadedModel`], for a decoder in another process or a file of models
//! that were decoded before.
//!
//! Little-endian: [`MAGIC`], then the materials and the meshes, each list and each name behind
//! its length as a `u32`.

use std::io::{self, Read, Write};

use super::LoadedModel;
use crate::Material;
use crate::mesh::Mesh;

/// The first bytes, with the version of the form at the end.
const MAGIC: [u8; 8] = *b"PSLMODL\x01";

/// Values converted at a time.
const CHUNK: usize = 4096;

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn write_count(w: &mut impl Write, n: usize) -> io::Result<()> {
    let n = u32::try_from(n).map_err(|_| invalid("a list of the model is too long"))?;
    w.write_all(&n.to_le_bytes())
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
        for m in &self.meshes {
            if m.material >= self.materials.len() {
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
        }
        Ok(())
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
        for mesh in meshes {
            let Mesh {
                name,
                material,
                positions,
                normals,
                indices,
            } = mesh;
            write_name(w, name)?;
            write_count(w, *material)?;
            write_count(w, positions.len())?;
            write_words(w, positions)?;
            write_count(w, normals.len())?;
            write_words(w, normals)?;
            write_count(w, indices.len())?;
            for part in indices.chunks(CHUNK) {
                let bytes: Vec<u8> = part.iter().flat_map(|i| i.to_le_bytes()).collect();
                w.write_all(&bytes)?;
            }
        }
        Ok(())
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
        let mut r = r.take(limit);
        let mut magic = [0; MAGIC.len()];
        r.read_exact(&mut magic)?;
        if magic != MAGIC {
            return Err(invalid("not a decoded model of this version"));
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
            let name = read_name(&mut r)?;
            let material = read_count(&mut r)?;
            let positions = read_points(&mut r)?;
            let normals = read_points(&mut r)?;
            let n = read_count(&mut r)?;
            let indices = read_words::<1>(&mut r, n)?;
            model.meshes.push(Mesh {
                name,
                material,
                positions,
                normals,
                indices: indices
                    .into_iter()
                    .map(|[i]| u32::from_le_bytes(i))
                    .collect(),
            });
        }
        model.validate().map_err(invalid)?;
        Ok(model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> LoadedModel {
        let mut lead = Mesh::new("lead", 1);
        lead.triangle([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.25]);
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
