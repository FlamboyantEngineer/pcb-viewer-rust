//! Model files in a container: a gzip stream or a ZIP archive.
//!
//! STEP has three compressed forms. `.stpZ` is one exchange file in a ZIP archive, after ISO 10303-21:2016
//! and the recommended practice of the `CAx` Implementor Forum; KiCad and older programs write a gzip stream under the
//! same name. `.stpA` is a ZIP archive of an assembly and the files that it names. [`unpack`] tells them
//! apart by their contents, and [`pack_step`] writes the first.
//!
//! Specification: [archives](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/MODELS.md).

use std::borrow::Cow;
use std::collections::HashMap;
#[cfg(feature = "step")]
use std::collections::HashSet;

use ecad_model::board::ModelFormat;
use ecad_model::crc::crc32;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

use crate::gzip::{MAX_INFLATED, gunzip, is_gzip};
use crate::loaders::ModelError;

const TOO_LARGE: ModelError = ModelError::TooLarge("uncompressed size");

/// Bytes of the record that ends an archive, without its comment.
const END: usize = 22;
/// Bytes of an entry of the directory, without its name.
const ENTRY: usize = 46;
/// Bytes of the header before the contents of a file, without its name.
const LOCAL: usize = 30;
/// Version 2.0 of the format, the first with folders and DEFLATE.
const VERSION: u16 = 20;
/// The method of a file that is packed with DEFLATE.
const DEFLATE: u16 = 8;
/// 1980-01-01, the first day that the format has. The same model always gives the same archive.
const DATE: u16 = 0x21;

/// Whether the bytes are a ZIP archive.
pub fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Whether [`unpack`] has something to do.
pub fn is_packed(bytes: &[u8]) -> bool {
    is_gzip(bytes) || is_zip(bytes)
}

/// A model file as it is without its container, or as given when it has none. The files of a STEP assembly in a ZIP
/// archive become one file.
///
/// # Errors
///
/// [`ModelError::Damaged`] for a cut container, a wrong checksum or an unresolved STEP reference in a multi-file
/// assembly, [`ModelError::TooLarge`] when its files have more than `limit` bytes together, and [`ModelError::Unsupported`]
/// for a container in a container, a password, a packing other than DEFLATE, an archive that does not say which of its files
/// to show, and one that starts with an XML file.
/// A STEP assembly can itself name compressed parts. They share its byte limit.
pub fn unpack(bytes: &[u8], limit: usize) -> Result<Cow<'_, [u8]>, ModelError> {
    if !is_packed(bytes) {
        return Ok(Cow::Borrowed(bytes));
    }
    let mut left = limit;
    unpack_file(bytes, &mut left, true).map(Cow::Owned)
}

/// Assemblies may include a compressed part, but never another assembly of files.
fn unpack_file(bytes: &[u8], left: &mut usize, assembly: bool) -> Result<Vec<u8>, ModelError> {
    let inner = if is_gzip(bytes) {
        let inner = gunzip(bytes, *left)?;
        *left -= inner.len();
        inner
    } else {
        model_in(bytes, left, assembly)?
    };
    if is_packed(&inner) {
        return Err(ModelError::Unsupported);
    }
    Ok(inner)
}

/// [`unpack`] with the limit of all readers here.
pub(crate) fn unpacked(bytes: &[u8]) -> Result<Cow<'_, [u8]>, ModelError> {
    unpack(bytes, MAX_INFLATED)
}

/// Packs a STEP file as `.stpZ`: a ZIP archive with that one file, `<name>.stp`. Characters of `name` that a
/// file name cannot have everywhere become `_`.
///
/// # Errors
///
/// [`ModelError::TooLarge`] for a file of 4 GiB and more, which the format cannot hold.
///
/// ```
/// use pcb_scene3d::archive::{pack_step, unpack};
///
/// let step = b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n";
/// let packed = pack_step("bracket", step)?;
/// assert_eq!(unpack(&packed, 1 << 20)?, &step[..]);
/// # Ok::<(), pcb_scene3d::loaders::ModelError>(())
/// ```
pub fn pack_step(name: &str, step: &[u8]) -> Result<Vec<u8>, ModelError> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || " -_.()+".contains(c);
    let plain = |c: char| if is_plain(c) { c } else { '_' };
    let mut file: String = name.trim().chars().take(100).map(plain).collect();
    if file.trim_matches(['.', ' ']).is_empty() {
        "model".clone_into(&mut file);
    }
    file.push_str(".stp");
    let packed = miniz_oxide::deflate::compress_to_vec(step, 6);
    let length = |n: usize| {
        let n = u32::try_from(n).ok().filter(|n| *n < u32::MAX);
        n.ok_or(ModelError::TooLarge("compressed file"))
    };
    let mut about = Vec::with_capacity(26);
    for field in [VERSION, 0, DEFLATE, 0, DATE] {
        about.extend(field.to_le_bytes());
    }
    for field in [crc32(step), length(packed.len())?, length(step.len())?] {
        about.extend(field.to_le_bytes());
    }
    about.extend((file.len() as u16).to_le_bytes());
    about.extend([0; 2]);

    let mut out = Vec::with_capacity(packed.len() + 256);
    out.extend(b"PK\x03\x04");
    out.extend(&about);
    out.extend(file.as_bytes());
    out.extend(packed);
    let directory = length(out.len())?;
    out.extend(b"PK\x01\x02");
    out.extend(VERSION.to_le_bytes());
    out.extend(&about);
    // No comment, first disk, no attributes, and the header at the start of the archive.
    out.extend([0; 14]);
    out.extend(file.as_bytes());
    let size = length(out.len())? - directory;
    out.extend(b"PK\x05\x06");
    out.extend([0, 0, 0, 0, 1, 0, 1, 0]);
    out.extend(size.to_le_bytes());
    out.extend(directory.to_le_bytes());
    out.extend([0; 2]);
    Ok(out)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// A file as the directory of an archive has it.
struct Entry {
    /// With forward slashes.
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    packed: usize,
    size: usize,
    /// Where its header is.
    at: usize,
}

impl Entry {
    /// The name without its folders.
    fn file(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or_default()
    }
}

/// `path` without `.`, `..` and empty segments. `None` when it leaves the top folder.
pub(crate) fn normalized(path: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            part => out.push(part),
        }
    }
    Some(out.join("/"))
}

/// The files of an archive. Folders are left out, and what macOS adds to each file.
fn directory(bytes: &[u8]) -> Result<Vec<Entry>, ModelError> {
    // A comment of up to 64 KiB may stand behind the last record.
    let tail = bytes.len().saturating_sub(END + usize::from(u16::MAX));
    let last = bytes[tail..]
        .windows(END)
        .rposition(|w| w.starts_with(b"PK\x05\x06"))
        .ok_or(ModelError::Damaged)?;
    let end = &bytes[tail + last..];
    let count = u16_at(end, 10).ok_or(ModelError::Damaged)?;
    let start = u32_at(end, 16).ok_or(ModelError::Damaged)?;
    if count == u16::MAX || start == u32::MAX {
        // The larger numbers of ZIP64 stand elsewhere.
        return Err(ModelError::Unsupported);
    }
    let mut rest = bytes.get(start as usize..).ok_or(ModelError::Damaged)?;
    let mut out = Vec::new();
    for _ in 0..count {
        let (mut entry, length) = entry(rest).ok_or(ModelError::Damaged)?;
        rest = rest.get(length..).ok_or(ModelError::Damaged)?;
        if entry.name.ends_with('/') {
            continue;
        }
        entry.name = normalized(&entry.name).ok_or(ModelError::Damaged)?;
        if !entry.name.starts_with("__MACOSX/") && !entry.file().starts_with("._") {
            out.push(entry);
        }
    }
    Ok(out)
}

/// The entry at the start of a part of the directory, and its length.
fn entry(bytes: &[u8]) -> Option<(Entry, usize)> {
    if !bytes.starts_with(b"PK\x01\x02") {
        return None;
    }
    let long = |at: usize| u32_at(bytes, at).map(|n| n as usize);
    let short = |at: usize| u16_at(bytes, at).map(usize::from);
    let name = bytes.get(ENTRY..ENTRY + short(28)?)?;
    let entry = Entry {
        name: String::from_utf8_lossy(name).replace('\\', "/"),
        flags: u16_at(bytes, 8)?,
        method: u16_at(bytes, 10)?,
        crc: u32_at(bytes, 16)?,
        packed: long(20)?,
        size: long(24)?,
        at: long(42)?,
    };
    Some((entry, ENTRY + name.len() + short(30)? + short(32)?))
}

/// An archive that is being read.
struct Archive<'a> {
    bytes: &'a [u8],
    /// How many bytes may still be unpacked.
    left: &'a mut usize,
}

impl Archive<'_> {
    fn read(&mut self, entry: &Entry) -> Result<Vec<u8>, ModelError> {
        if entry.flags & 1 == 1 || !matches!(entry.method, 0 | DEFLATE) {
            return Err(ModelError::Unsupported);
        }
        if entry.size > *self.left {
            return Err(TOO_LARGE);
        }
        if entry.method == 0 && entry.packed != entry.size {
            return Err(ModelError::Damaged);
        }
        let packed = self.contents(entry).ok_or(ModelError::Damaged)?;
        let data = if entry.method == 0 {
            packed.to_vec()
        } else {
            // More than the directory says is an error too.
            decompress_to_vec_with_limit(packed, entry.size).map_err(|_| ModelError::Damaged)?
        };
        if data.len() != entry.size || crc32(&data) != entry.crc {
            return Err(ModelError::Damaged);
        }
        *self.left -= data.len();
        Ok(data)
    }

    fn contents(&self, entry: &Entry) -> Option<&[u8]> {
        let header = self.bytes.get(entry.at..)?;
        if !header.starts_with(b"PK\x03\x04") {
            return None;
        }
        // The lengths here can differ from those of the directory.
        let names = usize::from(u16_at(header, 26)?) + usize::from(u16_at(header, 28)?);
        header.get(LOCAL + names..)?.get(..entry.packed)
    }
}

/// The model of an archive.
fn model_in(bytes: &[u8], left: &mut usize, assembly: bool) -> Result<Vec<u8>, ModelError> {
    #[cfg(feature = "step")]
    let limit = *left;
    let entries = directory(bytes)?;
    let mut archive = Archive { bytes, left };
    let is_xml = |e: &Entry| {
        let kind = e.file().rsplit_once('.').map_or("", |(_, kind)| kind);
        kind.eq_ignore_ascii_case("stpx") || kind.eq_ignore_ascii_case("xml")
    };
    let models: Vec<&Entry> = (entries.iter())
        .filter(|e| ModelFormat::from_path(&e.name) != ModelFormat::Unknown)
        .collect();
    let roots = roots(&mut archive, &entries)?;
    // An assembly in XML names files of shapes, and has none itself.
    if roots.iter().any(|e| is_xml(e)) || models.is_empty() && entries.iter().any(is_xml) {
        return Err(ModelError::Unsupported);
    }
    match (&roots[..], &models[..]) {
        ([], [one]) => archive.read(one),
        ([one], models) if models.iter().all(|m| m.name == one.name) => archive.read(one),
        ([], []) => match &entries[..] {
            [one] => archive.read(one),
            _ => Err(ModelError::Unsupported),
        },
        _ if !assembly => Err(ModelError::Unsupported),
        #[cfg(feature = "step")]
        _ => {
            let is_step = |e: &&Entry| ModelFormat::from_path(&e.name) == ModelFormat::Step;
            let mut files = roots.clone();
            let others = models.into_iter().filter(is_step);
            let first: HashSet<&str> = roots.iter().map(|r| r.name.as_str()).collect();
            files.extend(others.filter(|m| !first.contains(m.name.as_str())));
            let names: Vec<&str> = files.iter().map(|e| e.name.as_str()).collect();
            crate::step::join(&names, roots.len(), limit, |at| {
                let part = archive.read(files[at])?;
                if is_packed(&part) {
                    unpack_file(&part, archive.left, false)
                } else {
                    Ok(part)
                }
            })
        }
        #[cfg(not(feature = "step"))]
        _ => Err(ModelError::Unsupported),
    }
}

/// The files that an archive says to start with: those that `stpa.ini` lists, or the one with the name that
/// ISO 10303-21 has for it. None when it does not say.
fn roots<'a>(archive: &mut Archive, entries: &'a [Entry]) -> Result<Vec<&'a Entry>, ModelError> {
    // `None` where several files are called so.
    let mut files: HashMap<String, Option<&Entry>> = HashMap::new();
    for entry in entries {
        let place = files.entry(entry.name.to_ascii_lowercase());
        place.and_modify(|e| *e = None).or_insert(Some(entry));
    }
    let unique = |name: &str| match files.get(&name.to_ascii_lowercase()) {
        Some(None) => Err(ModelError::Damaged),
        Some(Some(entry)) => Ok(Some(*entry)),
        None => Ok(None),
    };
    if let Some(list) = unique("stpa.ini")? {
        let text = archive.read(list)?;
        let named = listed_roots(&String::from_utf8_lossy(&text), entries.len());
        if named.len() > entries.len() {
            return Err(ModelError::Damaged);
        }
        if !named.is_empty() {
            // Guessing a different root can turn a single part into the whole assembly.
            return named
                .iter()
                .map(|name| {
                    let name = normalized(name).ok_or(ModelError::Damaged)?;
                    unique(&name)?.ok_or(ModelError::Damaged)
                })
                .collect();
        }
    }
    let standard = match unique("ISO-10303.p21")? {
        Some(entry) => Some(entry),
        None => unique("ISO10303.p21")?,
    };
    Ok(standard.into_iter().collect())
}

/// The names under `[root files]` in a `stpa.ini`. Of more than `most` no more than one in excess.
fn listed_roots(text: &str, most: usize) -> Vec<String> {
    let mut is_inside = false;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[') {
            let section = section.trim_end_matches(']').trim();
            is_inside = section.eq_ignore_ascii_case("root files");
        } else if is_inside
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("names")
        {
            let names = value.split([',', ';']).map(|n| n.trim().trim_matches('"'));
            let names = names.map(|n| n.replace('\\', "/"));
            let names = names.map(|n| n.trim_start_matches("./").to_owned());
            let left = most + 1 - out.len().min(most + 1);
            out.extend(names.filter(|n| !n.is_empty()).take(left));
        }
    }
    out
}

#[cfg(test)]
#[path = "../tests/support/archive.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use super::fixture::zip;
    use super::*;

    const STEP: &[u8] = b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n";

    fn open(bytes: &[u8]) -> Result<Vec<u8>, ModelError> {
        unpack(bytes, 1 << 20).map(Cow::into_owned)
    }

    /// PV-MOD-9.1
    #[test]
    fn a_file_comes_out_of_either_container() {
        assert_eq!(open(STEP).as_deref(), Ok(STEP));
        let gzip = crate::gzip::tests::gzip(STEP, Some("a.stp"));
        for packed in [
            gzip.clone(),
            zip(&[("a.stp", STEP)], false),
            zip(&[("a.stp", STEP)], true),
            zip(&[("any name", STEP)], false),
            zip(
                &[
                    ("parts/", b""),
                    ("parts/a.stp", STEP),
                    ("read me.txt", b"x"),
                ],
                false,
            ),
            zip(
                &[
                    ("__MACOSX/._a.stp", b"x"),
                    ("a.stp", STEP),
                    ("._a.stp", b"x"),
                ],
                true,
            ),
        ] {
            assert!(is_packed(&packed));
            assert_eq!(open(&packed).as_deref(), Ok(STEP));
        }
        assert_eq!(
            open(&zip(&[("a.stp", &gzip)], true)),
            Err(ModelError::Unsupported)
        );
        // Bytes behind the archive are its comment.
        let mut noted = zip(&[("a.stp", STEP)], false);
        noted.extend(b"made by hand");
        assert_eq!(open(&noted).as_deref(), Ok(STEP));
    }

    /// PV-MOD-9.2
    #[test]
    fn an_archive_says_which_file_to_start_with() {
        let iso = zip(&[("ISO-10303.p21", STEP)], false);
        assert_eq!(open(&iso).as_deref(), Ok(STEP));
        let ini = "[scenegraph]\r\nNames = \"no.json\"\r\n[Root Files]\r\nNames = \"sub/a.stp\" , \"b.stp\"\r\n";
        assert_eq!(listed_roots(ini, 2), ["sub/a.stp", "b.stp"]);
        assert_eq!(listed_roots(ini, 0), ["sub/a.stp"]);
        // The shapes of an assembly in XML are in other files.
        for files in [
            &[("a.stpx", &b"<?xml"[..])][..],
            &[
                ("stpa.ini", b"[root files]\nNames = \"a.stpx\""),
                ("a.stpx", b"<?xml"),
                ("b.stp", STEP),
            ],
        ] {
            assert_eq!(open(&zip(files, false)), Err(ModelError::Unsupported));
        }
    }

    /// PV-MOD-9.5
    #[test]
    fn damaged_and_oversized_archives_are_refused() {
        let good = zip(&[("a.stp", STEP)], false);
        assert_eq!(unpack(&good, STEP.len() - 1), Err(TOO_LARGE));
        for cut in 4..good.len() {
            assert!(open(&good[..cut]).is_err(), "{cut}");
        }
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0x55;
            // What does not matter to the contents may change, the contents never do.
            if let Ok(read) = open(&bad) {
                assert!(read == STEP || at < 4, "{at}");
            }
        }
        // More than the directory says.
        let zeros = vec![0; 1 << 20];
        let mut bomb = zip(&[("a.stp", &zeros)], false);
        let size = (zeros.len() as u32).to_le_bytes();
        let at = bomb.windows(4).rposition(|w| w == size).unwrap();
        bomb[at..at + 4].copy_from_slice(&100_u32.to_le_bytes());
        assert_eq!(open(&bomb), Err(ModelError::Damaged));
        let mut locked = good;
        let entry = locked.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        locked[entry + 8] = 1;
        assert_eq!(open(&locked), Err(ModelError::Unsupported));
    }

    /// PV-MOD-9.4
    #[test]
    fn a_packed_step_file_is_a_plain_archive() {
        let packed = pack_step("Shield: top/left", STEP).unwrap();
        assert_eq!(packed, zip(&[("Shield_ top_left.stp", STEP)], false));
        assert_eq!(open(&packed).as_deref(), Ok(STEP));
        for name in ["", " ", ".."] {
            let packed = pack_step(name, STEP).unwrap();
            assert_eq!(directory(&packed).unwrap()[0].name, "model.stp", "{name}");
        }
    }
}
