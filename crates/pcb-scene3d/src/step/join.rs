//! An assembly and the files that it names, as one file.
//!
//! The file of an assembly has the products and their places. For the shape of a product it names a document, which
//! is another STEP file (recommended practice for external references of the `CAx` Implementor Forum). All files are put behind
//! each other with new ids, and the shape of a document is tied to the shape that names it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use ecad_model::board::ModelFormat;

use super::exchange::{self, Parameter};
use super::text::Found;
use super::{Index, args, as_ref, decode, refs};
use crate::archive::{is_packed, normalized};
use crate::loaders::ModelError;

/// Ids that are left for what stands behind the files.
const HIGHEST: u64 = u64::MAX / 2;

/// The bytes of each file by its number, with its shapes that are in others and the numbers of these.
type Files = BTreeMap<usize, (Vec<u8>, Vec<(u64, usize)>)>;

/// A shape without geometry, and the path of the file that has it.
struct Reference {
    shape: u64,
    path: String,
}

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
    mut read: impl FnMut(usize) -> Result<Vec<u8>, ModelError>,
) -> Result<Vec<u8>, ModelError> {
    let mut files: Files = BTreeMap::new();
    let mut open: Vec<usize> = if roots == 0 {
        (0..names.len()).collect()
    } else {
        (0..roots).collect()
    };
    while let Some(at) = open.pop() {
        if files.contains_key(&at) {
            continue;
        }
        let mut bytes = read(at)?;
        if is_packed(&bytes) {
            bytes = crate::archive::unpacked(&bytes)?.into_owned();
        }
        let mut named = Vec::new();
        for Reference { shape, path } in references(&decode(&bytes))? {
            if let Some(to) = find(names, names[at], &path).filter(|to| *to != at) {
                named.push((shape, to));
            } else if ModelFormat::from_path(&path) == ModelFormat::Step {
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
    if roots == 0 && names.len() - inner.len() != 1 {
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
    write(&files, first.unwrap_or(0))
}

/// The files behind each other, with the header of the first.
fn write(files: &Files, first: usize) -> Result<Vec<u8>, ModelError> {
    let is_inner = |at: usize| {
        files
            .values()
            .any(|(_, named)| named.iter().any(|n| n.1 == at))
    };
    let mut out = String::new();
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
        if at == first {
            out.push_str(found.head());
        }
        let mut own: Vec<u64> = found.products().into_iter().map(|(_, s)| s).collect();
        // The product of the file is the one of the assembly that names it, which has the shape already.
        let doubled = if is_inner(at) {
            found.definitions_of(&own)
        } else {
            BTreeSet::new()
        };
        if own.is_empty() {
            own = found.shapes().collect();
        }
        for (id, entity) in found.shifted(last) {
            if !doubled.contains(&(id - last)) {
                let _ = writeln!(out, "#{id}={entity};");
            }
        }
        shapes.insert(at, own.into_iter().map(|s| s + last).collect());
        shifts.insert(at, last);
        last = last
            .checked_add(found.last())
            .filter(|last| *last <= HIGHEST)
            .ok_or(ModelError::TooLarge("ids"))?;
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
            }
        }
    }
    out.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    Ok(out.into_bytes())
}

/// The file that a path in the file `from` means: the one there, or else the one with that name wherever it is.
fn find(names: &[&str], from: &str, path: &str) -> Option<usize> {
    let path = path.replace('\\', "/");
    let folder = from.rfind('/').map_or("", |end| &from[..=end]);
    let there = normalized(&format!("{folder}{path}"))?;
    let is_packed_form = |name: &str| {
        // References name the plain file also where it is compressed.
        let plain = |n: &str| {
            let n = n.to_ascii_lowercase();
            n.strip_suffix(".gz").map_or_else(
                || n.strip_suffix('z').map_or(n.clone(), str::to_owned),
                str::to_owned,
            )
        };
        plain(name) == plain(&there)
    };
    let last = |name: &str| {
        name.rsplit('/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    names
        .iter()
        .position(|n| n.eq_ignore_ascii_case(&there))
        .or_else(|| names.iter().position(|n| is_packed_form(n)))
        .or_else(|| {
            let mut same = (0..names.len()).filter(|i| last(names[*i]) == last(&path));
            same.next().filter(|_| same.next().is_none())
        })
}

fn text(p: Option<&Parameter>) -> Option<&str> {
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
    let mut paths: BTreeMap<u64, String> = BTreeMap::new();
    // What stands for a document of the kind that is a product of its own: its versions, and the files of these.
    let mut versions: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut contents: HashMap<u64, Vec<u64>> = HashMap::new();
    // The shapes of each product.
    let mut shapes: HashMap<u64, Vec<u64>> = HashMap::new();
    for (&id, records) in &index.records {
        for r in *records {
            match r.name.as_str() {
                "DOCUMENT_FILE" => {
                    if let Some(path) = text(args(r).first()) {
                        paths.entry(id).or_insert_with(|| path.to_owned());
                    }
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
        let name = text(args(r).first()).unwrap_or_default();
        let is_whole = folder.is_empty() || name.contains(['/', '\\']) || folder.ends_with(name);
        let path = match (name.is_empty(), is_whole) {
            (true, _) => folder.to_owned(),
            (false, true) => name.to_owned(),
            (false, false) => format!("{}/{name}", folder.trim_end_matches(['/', '\\'])),
        };
        if path.is_empty() {
            continue;
        }
        for document in listed(r, 3) {
            if let Some(known) = paths.get_mut(&document) {
                known.clone_from(&path);
            }
        }
    }
    let files_of = |document: u64| {
        let versions = versions.get(&document).into_iter().flatten();
        let within = versions.filter_map(|v| contents.get(v)).flatten().copied();
        within.chain([document]).collect::<Vec<_>>()
    };
    let mut found: BTreeSet<(u64, u64)> = BTreeSet::new();
    for (&id, records) in &index.records {
        for r in *records {
            let (products, documents) = match r.name.as_str() {
                "APPLIED_DOCUMENT_REFERENCE" => {
                    let document = id_at(r, 0).into_iter().flat_map(files_of);
                    (listed(r, 2), document.collect())
                }
                "PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS" => (vec![id], listed(r, 4)),
                "PROPERTY_DEFINITION_REPRESENTATION" => {
                    let of = id_at(r, 0).and_then(|p| index.record(p, "PROPERTY_DEFINITION"));
                    let of = of.filter(|p| text(args(p).first()) == Some("external definition"));
                    if let (Some(document), Some(shape)) =
                        (of.and_then(|p| id_at(p, 2)), id_at(r, 1))
                    {
                        found.insert((shape, document));
                    }
                    continue;
                }
                _ => continue,
            };
            for shape in products.iter().filter_map(|p| shapes.get(p)).flatten() {
                found.extend(documents.iter().map(|d| (*shape, *d)));
            }
        }
    }
    // The document of a product whose shape is here is another form of it, such as the file of a CAD program.
    let is_bare = |shape: u64| {
        let records = index.records.get(&shape).copied().unwrap_or_default();
        let items = records.iter().filter(|r| super::is_representation(r));
        let mut items = items.flat_map(|r| listed(r, 1));
        items.all(|i| index.record(i, "AXIS2_PLACEMENT_3D").is_some())
    };
    let named = found.into_iter().filter(|(shape, _)| is_bare(*shape));
    let named = named.filter_map(|(shape, document)| {
        let path = super::parts::decoded(paths.get(&document)?);
        Some(Reference { shape, path })
    });
    Ok(named.collect())
}
