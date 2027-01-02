//! An assembly and the files that it names, as one file.
//!
//! The file of an assembly has the products and their places. For the shape of a product it names a document, which
//! is another STEP file (recommended practice for external references of the `CAx` Implementor Forum). All files are put behind
//! each other with new ids, and the shape of a document is tied to the shape that names it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;

use ecad_model::board::ModelFormat;

use super::exchange::{self, Parameter};
use super::parts::decoded;
use super::text::Found;
use super::{Index, args, as_ref, decode, refs};
use crate::loaders::ModelError;

/// The bytes of each file by its number, with its shapes that are in others and the numbers of these.
type Files = BTreeMap<usize, (Vec<u8>, Vec<(u64, usize)>)>;

/// A shape without geometry, and the path of the file that has it. Many shapes can have one path.
struct Reference {
    shape: u64,
    path: Rc<str>,
}

/// Pairs of a shape and a document that are looked at in one file. The products and the documents of a reference, and
/// the files of a document, are lists that multiply each other.
const MAX_LINKS: usize = 1_000_000;

/// Longest path, in bytes: no name in an archive is longer.
const MAX_PATH: usize = u16::MAX as usize;

/// Makes one STEP file of those of an archive. The first `roots` of the `names` are where to start; without any it
/// is the one file that no other one names.
///
/// # Errors
///
/// [`ModelError::Damaged`] for an unresolved STEP reference, [`ModelError::Unsupported`] when no root is given and
/// there are several, and what a file is refused for.
pub(crate) fn join(
    names: &[&str],
    roots: usize,
    limit: usize,
    mut read: impl FnMut(usize) -> Result<Vec<u8>, ModelError>,
) -> Result<Vec<u8>, ModelError> {
    let mut files: Files = BTreeMap::new();
    let mut open: Vec<usize> = if roots == 0 {
        (0..names.len()).collect()
    } else {
        (0..roots).collect()
    };
    let names = Names::new(names);
    while let Some(at) = open.pop() {
        if files.contains_key(&at) {
            continue;
        }
        let bytes = read(at)?;
        let mut named = Vec::new();
        // Where each path leads, by its address: reading it again for each of its shapes takes too long.
        let mut known: HashMap<*const u8, Option<usize>> = HashMap::new();
        let references = references(&decode(&bytes))?;
        let folder = names.folder(at);
        for Reference { shape, path } in &references {
            let to = known.entry(path.as_ptr());
            let to = *to.or_insert_with(|| names.find(&folder, path).filter(|to| *to != at));
            if let Some(to) = to {
                let shape = *shape;
                named.push((shape, to));
            } else if ModelFormat::from_path(path) == ModelFormat::Step {
                // A missing drawing can be incidental. A missing shape changes the assembly.
                return Err(ModelError::Damaged);
            }
        }
        open.extend(named.iter().map(|(_, to)| *to));
        files.insert(at, (bytes, named));
    }
    let inner: BTreeSet<usize> = files
        .values()
        .flat_map(|(_, named)| named.iter().map(|(_, to)| *to))
        .collect();
    if roots == 0 && names.count() - inner.len() != 1 {
        return Err(ModelError::Unsupported);
    }
    if files.len() == 1 {
        let only = files.into_values().next();
        return only.map(|(bytes, _)| bytes).ok_or(ModelError::Empty);
    }
    let first = if roots == 0 {
        files.keys().copied().find(|at| !inner.contains(at))
    } else {
        Some(0)
    };
    write(&files, first.unwrap_or(0), &inner, limit)
}

/// The files behind each other, with the header of the first.
fn write(
    files: &Files,
    first: usize,
    inner: &BTreeSet<usize>,
    limit: usize,
) -> Result<Vec<u8>, ModelError> {
    // Relationships and longer ids can make the result larger than all its inputs.
    let check = |text: &str| {
        (text.len() <= limit)
            .then_some(())
            .ok_or(ModelError::TooLarge("uncompressed size"))
    };
    let mut out = String::new();
    let mut older_schema = None;
    let mut last = 0_u64;
    let mut shifts = HashMap::new();
    // The shapes of each file, by the ids that they have now.
    let mut shapes: HashMap<usize, Vec<u64>> = HashMap::new();
    let others = files.keys().copied().filter(|at| *at != first);
    for at in std::iter::once(first).chain(others) {
        let Some((bytes, _)) = files.get(&at) else {
            continue;
        };
        let text = decode(bytes);
        let found = Found::read(&text).ok_or(ModelError::Damaged)?;
        let end = found.shifted_end(last)?;
        if at == first {
            out.push_str(found.head);
            if found.ap242_schema().is_none() {
                older_schema = found.schema.as_ref().map(|s| s.span.clone());
            }
        } else if let Some(newer) = found.ap242_schema()
            && let Some(older) = older_schema.take()
        {
            // The joined file has one section. Let it inherit the new schema
            // instead of naming the old one a second time in DATA.
            if let Some(section) = exchange::data_arguments(&out, older.end) {
                out.replace_range(section, "");
            }
            out.replace_range(older, newer);
        }
        let mut own: Vec<u64> = found.products().into_iter().flat_map(|(_, s)| s).collect();
        // The product of the file is the one of the assembly that names it, which has the shape already.
        let doubled = if inner.contains(&at) {
            found.definitions_of(&own)
        } else {
            BTreeSet::new()
        };
        if own.is_empty() {
            own = found.shapes().collect();
            if own.is_empty() && inner.contains(&at) {
                return Err(ModelError::Damaged);
            }
        }
        for (id, entity) in found.shifted(last) {
            if !doubled.contains(&(id - last)) {
                let _ = writeln!(out, "#{id}={entity};");
                check(&out)?;
            }
        }
        shapes.insert(at, own.into_iter().map(|s| s + last).collect());
        shifts.insert(at, last);
        last = end;
    }
    for (at, (_, named)) in files {
        for (shape, to) in named {
            for other in &shapes[to] {
                last += 1;
                let shape = shape + shifts[at];
                let _ = writeln!(
                    out,
                    "#{last}=SHAPE_REPRESENTATION_RELATIONSHIP('','',#{shape},#{other});"
                );
                check(&out)?;
            }
        }
    }
    out.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    check(&out)?;
    Ok(out.into_bytes())
}

/// An assembly may refer to the plain file even when its part is compressed.
fn plain(name: &str) -> &str {
    if let Some((stem, ext)) = name.rsplit_once('.')
        && ext.eq_ignore_ascii_case("gz")
    {
        return stem;
    }
    name.strip_suffix(['z', 'Z']).unwrap_or(name)
}

/// A part of a path.
struct Step<'a> {
    name: &'a str,
    /// The number of the folder that it is in, and its own if it is one. `None` for one that no file is in.
    within: Option<usize>,
    own: Option<usize>,
}

/// Files by their names without case, or `None` where several are called so.
type ByName<K> = HashMap<K, Option<usize>>;

/// The files of an archive by their names.
struct Names<'a> {
    paths: &'a [&'a str],
    /// The number of each folder by that of the one around it, 0 for the whole archive, and its name without case. A path
    /// is followed from the folder of its file, whose own length then does not count for each.
    folders: HashMap<(usize, String), usize>,
    /// By folder and name, and by folder and name without the ending of a compressed file.
    there: [ByName<(usize, String)>; 2],
    /// The same in any folder.
    anywhere: [ByName<String>; 2],
}

impl<'a> Names<'a> {
    fn new(names: &'a [&'a str]) -> Self {
        fn add<K: std::hash::Hash + Eq>(files: &mut ByName<K>, key: K, file: usize) {
            let place = files.entry(key);
            place.and_modify(|i| *i = None).or_insert(Some(file));
        }
        let mut out = Self {
            paths: names,
            folders: HashMap::new(),
            there: Default::default(),
            anywhere: Default::default(),
        };
        for (i, path) in names.iter().enumerate() {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            let mut within = 0;
            for part in folder.split('/').filter(|part| !part.is_empty()) {
                let next = out.folders.len() + 1;
                let key = (within, part.to_ascii_lowercase());
                within = *out.folders.entry(key).or_insert(next);
            }
            let keys = [name, plain(name)].map(str::to_ascii_lowercase);
            for (place, key) in keys.into_iter().enumerate() {
                add(&mut out.there[place], (within, key.clone()), i);
                add(&mut out.anywhere[place], key, i);
            }
        }
        out
    }

    fn count(&self) -> usize {
        self.paths.len()
    }

    /// The path of the folder of a file.
    fn folder(&self, file: usize) -> Vec<Step<'a>> {
        let (folder, _) = self.paths[file].rsplit_once('/').unwrap_or_default();
        // A path that leads out of the archive leads nowhere.
        self.follow(&[], folder).unwrap_or_default().1
    }

    /// Follows a path from a folder: how much of the way to the folder it keeps, and what it adds to that.
    fn follow<'p>(&self, folder: &[Step], path: &'p str) -> Option<(usize, Vec<Step<'p>>)> {
        let mut kept = folder.len();
        let mut added: Vec<Step> = Vec::new();
        for name in path.split('/') {
            match name {
                "" | "." => {}
                ".." => {
                    if added.pop().is_none() {
                        kept = kept.checked_sub(1)?;
                    }
                }
                name => {
                    let around = match added.last() {
                        Some(step) => step.own,
                        None => (folder[..kept].last()).map_or(Some(0), |step| step.own),
                    };
                    let key = around.map(|around| (around, name.to_ascii_lowercase()));
                    added.push(Step {
                        name,
                        within: around,
                        own: key.and_then(|key| self.folders.get(&key).copied()),
                    });
                }
            }
        }
        Some((kept, added))
    }

    /// The file that a path in a folder means: the one there, or else the one with that name wherever it is.
    fn find(&self, folder: &[Step], path: &str) -> Option<usize> {
        let path = path.replace('\\', "/");
        let (kept, added) = self.follow(folder, &path)?;
        let last = added.last().or_else(|| folder[..kept].last())?;
        let keys = [last.name, plain(last.name)].map(str::to_ascii_lowercase);
        // Only move to a weaker match if none exist at this level. Two parts
        // with the same spelling must not be selected by ZIP directory order.
        let there = last.within.and_then(|within| {
            let mut levels = self.there.iter().zip(&keys);
            levels.find_map(|(files, key)| files.get(&(within, key.clone())))
        });
        let anywhere = || {
            let mut levels = self.anywhere.iter().zip(&keys);
            levels.find_map(|(files, key)| files.get(key))
        };
        there.or_else(anywhere).copied().flatten()
    }
}

fn text<'a>(p: Option<&'a Parameter>) -> Option<&'a str> {
    match p? {
        Parameter::String(s) => Some(s.trim()).filter(|s| !s.is_empty()),
        Parameter::Typed(value) => text(Some(value)),
        _ => None,
    }
}

/// The shapes of a file that are in others.
fn references(file: &str) -> Result<Vec<Reference>, ModelError> {
    if !file.contains("DOCUMENT_FILE") {
        return Ok(Vec::new());
    }
    let entities = exchange::read(file)?;
    let index = Index::new(&entities);
    let id_at = |r: &exchange::Record, i: usize| args(r).get(i).and_then(as_ref);
    let listed = |r: &exchange::Record, i: usize| {
        let mut out = Vec::new();
        if let Some(p) = args(r).get(i) {
            refs(p, &mut out);
        }
        out
    };
    // The path of each document that is a file.
    let mut paths: BTreeMap<u64, Rc<str>> = BTreeMap::new();
    let checked = |path: String| -> Result<Rc<str>, ModelError> {
        (path.len() <= MAX_PATH)
            .then(|| path.into())
            .ok_or(ModelError::Damaged)
    };
    // What stands for a document of the kind that is a product of its own: its versions, and the files of these.
    let mut versions: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut contents: HashMap<u64, Vec<u64>> = HashMap::new();
    // The shapes of each product.
    let mut shapes: HashMap<u64, Vec<u64>> = HashMap::new();
    for (id, records) in index.records.iter() {
        for r in records {
            match &*r.name {
                "DOCUMENT_FILE" => {
                    // The external identification can supply the whole path, even for an empty id.
                    let path = text(args(r).first()).unwrap_or_default();
                    paths.insert(id, checked(decoded(path))?);
                }
                "DOCUMENT_PRODUCT_EQUIVALENCE" => {
                    if let (Some(document), Some(version)) = (id_at(r, 2), id_at(r, 3)) {
                        versions.entry(document).or_default().push(version);
                    }
                }
                "PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS" => {
                    if let Some(version) = id_at(r, 2) {
                        contents.entry(version).or_default().extend(listed(r, 4));
                    }
                }
                "NEXT_ASSEMBLY_USAGE_OCCURRENCE" => {
                    // A placed child needs a shape link. A document can also be a
                    // product of its own, with no placement and no shape.
                    if let Some(child) = id_at(r, 4) {
                        shapes.entry(child).or_default();
                    }
                }
                "SHAPE_DEFINITION_REPRESENTATION" => {
                    let of = id_at(r, 0).and_then(|s| index.record(s, "PRODUCT_DEFINITION_SHAPE"));
                    if let (Some(product), Some(shape)) =
                        (of.and_then(|r| id_at(r, 2)), id_at(r, 1))
                    {
                        shapes.entry(product).or_default().push(shape);
                    }
                }
                _ => {}
            }
        }
    }
    // A name given to the document counts before its own, and has the folder.
    for r in index
        .all()
        .filter(|r| r.name == "APPLIED_EXTERNAL_IDENTIFICATION_ASSIGNMENT")
    {
        let source = id_at(r, 2).and_then(|s| index.record(s, "EXTERNAL_SOURCE"));
        let folder = source
            .and_then(|s| text(args(s).first()))
            .unwrap_or_default();
        // Decode first so reverse soliduses in STEP escapes cannot act as path separators.
        let folder = decoded(folder);
        let name = decoded(text(args(r).first()).unwrap_or_default());
        // An external source can already include the file name. Keep the path
        // so a part of the same name beside the assembly cannot take its place.
        let leaf = folder.rsplit(['/', '\\']).next().unwrap_or_default();
        let path = if name.is_empty() || leaf.eq_ignore_ascii_case(&name) {
            folder
        } else if folder.is_empty() || name.contains(['/', '\\']) {
            name
        } else {
            format!("{}/{name}", folder.trim_end_matches(['/', '\\']))
        };
        if path.is_empty() {
            continue;
        }
        let path = checked(path)?;
        for document in listed(r, 3) {
            if let Some(known) = paths.get_mut(&document) {
                *known = Rc::clone(&path);
            }
        }
    }
    paths.retain(|_, path| !path.is_empty());
    let mut left = MAX_LINKS;
    let mut look_at = |links: usize| -> Result<(), ModelError> {
        left = (left.checked_sub(links)).ok_or(ModelError::TooLarge("references"))?;
        Ok(())
    };
    let files_of = |document: u64| {
        let versions = versions.get(&document).into_iter().flatten();
        let within = versions.filter_map(|v| contents.get(v)).flatten().copied();
        within.chain([document]).take(MAX_LINKS + 1)
    };
    let mut found: BTreeSet<(u64, u64)> = BTreeSet::new();
    for (id, records) in index.records.iter() {
        for r in records {
            let (products, document) = match &*r.name {
                "APPLIED_DOCUMENT_REFERENCE" => match id_at(r, 0) {
                    Some(document) => (listed(r, 2), Some(document)),
                    None => continue,
                },
                "PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS" => (vec![id], None),
                "PROPERTY_DEFINITION_REPRESENTATION" => {
                    let of = id_at(r, 0).and_then(|p| index.record(p, "PROPERTY_DEFINITION"));
                    let of = of.filter(|p| text(args(p).first()) == Some("external definition"));
                    if let (Some(document), Some(shape)) =
                        (of.and_then(|p| id_at(p, 2)), id_at(r, 1))
                    {
                        look_at(1)?;
                        found.insert((shape, document));
                    }
                    continue;
                }
                _ => continue,
            };
            let linked: Vec<_> = products.iter().filter_map(|p| shapes.get(p)).collect();
            if linked.is_empty() {
                continue;
            }
            let documents: Vec<u64> = match document {
                Some(document) => {
                    // One version is usual. More of them may have no files.
                    let versions = versions.get(&document).map_or(0, Vec::len);
                    look_at(versions.saturating_sub(1))?;
                    files_of(document).collect()
                }
                None => listed(r, 4),
            };
            let shapes = linked
                .iter()
                .map(|s| s.len().max(1))
                .fold(0, usize::saturating_add);
            look_at(documents.len().saturating_mul(shapes))?;
            for linked in linked {
                if linked.is_empty()
                    && documents
                        .iter()
                        .filter_map(|d| paths.get(d))
                        .any(|path| ModelFormat::from_path(path) == ModelFormat::Step)
                {
                    return Err(ModelError::Damaged);
                }
                for shape in linked {
                    found.extend(documents.iter().map(|d| (*shape, *d)));
                }
            }
        }
    }
    // The document of a product whose shape is here is another form of it, such as the file of a CAD program.
    let mut named = Vec::new();
    // Of a shape with many documents: whether it is a representation, and whether it has nothing but frames.
    let mut last = None;
    for (shape, document) in found {
        let Some(path) = paths.get(&document) else {
            continue;
        };
        let (is_shape, is_empty) = match last {
            Some((known, kind)) if known == shape => kind,
            _ => kind_of(&index, shape),
        };
        last = Some((shape, (is_shape, is_empty)));
        if !is_shape {
            if ModelFormat::from_path(path) == ModelFormat::Step {
                return Err(ModelError::Damaged);
            }
            continue;
        }
        if is_empty {
            let path = Rc::clone(path);
            named.push(Reference { shape, path });
        }
    }
    Ok(named)
}

/// Whether an entity is a representation, and whether that has nothing but frames.
fn kind_of(index: &Index, shape: u64) -> (bool, bool) {
    let records = index.records.of(shape);
    let representations = || records.iter().filter(|r| super::is_representation(r));
    let mut items = Vec::new();
    for list in representations().filter_map(|r| args(r).get(1)) {
        refs(list, &mut items);
    }
    let mut items = items.into_iter();
    let is_empty = items.all(|i| index.record(i, "AXIS2_PLACEMENT_3D").is_some());
    (representations().next().is_some(), is_empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-MOD-9.3: a path is followed from the folder of its file, and else its name counts.
    #[test]
    fn a_path_means_the_file_there_or_the_only_one_with_its_name() {
        let names = [
            "Top/whole.stp",
            "top/pin.stp",
            "top/sub/pin.stp",
            "other/lid.stpz",
            "other/pin.stp",
            "one/box.stp.gz",
            "two/box.stp",
        ];
        let names = Names::new(&names);
        for (from, path, file) in [
            (0, "pin.stp", Some(1)),
            (0, "PIN.STP", Some(1)),
            (0, "./sub//pin.stp", Some(2)),
            (0, "sub\\pin.stp", Some(2)),
            (0, "sub/../pin.stp", Some(1)),
            (0, "../other/pin.stp", Some(4)),
            (0, "../../pin.stp", None),
            (0, "nowhere/../pin.stp", Some(1)),
            (0, "nowhere/pin.stp", None),
            (0, "nowhere/lid.stp", Some(3)),
            (0, "lid.stpz", Some(3)),
            (2, "../whole.stp", Some(0)),
            (4, "lid.stp", Some(3)),
            (5, "box.stp", Some(5)),
            (0, "box.stp", Some(6)),
            (0, "box.stp.gz", Some(5)),
            (0, "..", None),
            (0, "", None),
        ] {
            assert_eq!(names.find(&names.folder(from), path), file, "{from} {path}");
        }
    }

    /// PV-MOD-6.1: a folder is not read again for each path in it.
    #[test]
    fn a_path_in_a_deep_folder_keeps_only_its_own_parts() {
        let root = format!("{}root.stp", "deep/".repeat(1000));
        let names = [root.as_str()];
        let names = Names::new(&names);
        let folder = names.folder(0);
        assert_eq!(folder.len(), 1000);
        let (kept, added) = names.follow(&folder, "../a/b.pdf").unwrap();
        assert_eq!((kept, added.len()), (999, 2));
    }
}
