//! Schematic sheets: symbols with their pins, wires, labels and drawings.
//!
//! Like the board, everything is in sheet coordinates (Y-up, nanometres). Symbol graphics are
//! already transformed by the symbol's placement, rotation and mirroring.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::board::FlatRegion;
use crate::geometry::{
    BBox, Color, Coord, Fill, Point, Polygon, Shape, Size, Stroke, Text, finite_angle,
};

/// A whole schematic: one or more sheets.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Schematic {
    /// Sheets, one per source file; the root sheet first.
    pub sheets: Vec<Sheet>,
    /// Where each sheet is used in the hierarchy. A sheet placed twice has two instances.
    /// Empty until [`Schematic::build_instances`] runs.
    pub instances: Vec<SheetInstance>,
    /// Which name a net takes when it has both a power port and a label of its own sheet (a
    /// local or hierarchical label, a sheet entry or a port): the label's when `true`, the
    /// power port's when `false` (the default, KiCad's rule). Global
    /// labels outrank power names either way. Altium: `!PowerPortNamesTakePriority` of the
    /// project's `[Design]` section, which is off by default, so the reader sets `true` for a
    /// project without the key and for a lone SchDoc. KiCad readers leave `false`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub labels_name_nets_before_power: bool,
    /// Whether a port names its net. A port is a [`LabelKind::Global`] label with an outline
    /// ([`NetLabel::shape`] other than [`LabelShape::None`]); off-sheet connectors and other
    /// global labels without an outline are not affected. `None` (the default, KiCad's rule and
    /// older JSON): a port names its net like any global label, ahead of every other name.
    /// `Some(true)`: a port names its net only below net labels and power ports, ahead of a
    /// generated name. `Some(false)`: a port connects but never names its net. Altium:
    /// `AllowPortNetNames` of the project's `[Design]` section ("Allow Ports to Name Nets"),
    /// off by default, so the reader sets `Some(false)` for a project without the key and for
    /// a lone SchDoc. KiCad readers leave `None`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub ports_name_nets: Option<bool>,
    /// Which of two names of equal rank on different hierarchy levels names a net. `None`
    /// (the default and older JSON): the source format's own rule (KiCad: the name on the
    /// shallowest sheet; Altium: the alphabetically first). `Some(true)`: the name on the
    /// higher (shallower) sheet. `Some(false)`: the name on the lower (deeper) sheet. Altium:
    /// `NameNetsHierarchically` of the project's `[Design]` section ("Higher Level Names Take
    /// Priority"), off by default, so the reader sets `Some(false)` for a project without the
    /// key and for a lone SchDoc. KiCad readers leave `None`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub higher_level_names_win: Option<bool>,
    /// How the names on the sheets become nets. `None` (the default and older JSON): as the
    /// source tool does it, [`NetRules::of`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub net_rules: Option<NetRules>,
}

/// How a tool makes nets of the names on its sheets, for a reader whose tool differs from those
/// that [`NetRules::of`] knows. What a project can choose is on [`Schematic`] beside it.
///
/// ```
/// use ecad_model::SourceFormat;
/// use ecad_model::schematic::{NetRules, Schematic};
///
/// let rules = NetRules { ports_ignore_case: true, ..NetRules::of(SourceFormat::Other) };
/// let schematic = Schematic { net_rules: Some(rules), ..Schematic::default() };
/// assert_eq!(schematic.net_rules(SourceFormat::Other), rules);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct NetRules {
    /// When the name of a local label has the path of its sheet in front.
    pub local_path: LocalPath,
    /// The names of nets that nothing on the sheets names.
    pub generated: GeneratedNames,
    /// Whether a sheet entry also meets a port that is written in another letter case, when that
    /// match is unique.
    pub ports_ignore_case: bool,
    /// Whether a supply that is wired to a port of a child sheet is local to that sheet.
    pub ported_supply_is_local: bool,
    /// Whether a supply that is local to its sheet names a net before a local label does.
    pub local_power_before_label: bool,
    /// Whether the name on the sheet nearest the root wins among local names of one rank when
    /// [`Schematic::higher_level_names_win`] is `None`. Otherwise the alphabet decides.
    pub shallow_names_win: bool,
    /// Whether a pin with nothing at its place is listed on a net of its own,
    /// `unconnected-(U1-Pad4)`.
    pub lone_pins_are_unconnected: bool,
    /// Whether a net takes the spelling of the board net whose name differs only in letter case,
    /// when there is one such net on each side.
    pub board_spelling: bool,
}

/// When the name of a local net has the path of its sheet in front, as in `/io/SDA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LocalPath {
    /// Always.
    Always,
    /// Only when the name alone stands for several nets. A label on a sheet that is used several times first gets
    /// the name of the sheet instance behind it, as in `SDA_CH1`.
    WhenAmbiguous,
}

/// The form of the name of a net that nothing names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum GeneratedNames {
    /// `Net-(U1A-IN)` by the name of a pin, or `Net-(R1-Pad2)` by its number.
    #[cfg_attr(feature = "serde", serde(rename = "kicad"))]
    KiCad,
    /// `NetR1_2`.
    Altium,
    /// `Net-(R1-Pad2)`, always by the number of the first pin.
    Plain,
}

impl NetRules {
    /// The rules of a source tool.
    pub fn of(format: crate::SourceFormat) -> Self {
        let plain = Self {
            local_path: LocalPath::WhenAmbiguous,
            generated: GeneratedNames::Plain,
            ports_ignore_case: false,
            ported_supply_is_local: false,
            local_power_before_label: true,
            shallow_names_win: true,
            lone_pins_are_unconnected: false,
            board_spelling: false,
        };
        match format {
            crate::SourceFormat::KiCad => Self {
                local_path: LocalPath::Always,
                generated: GeneratedNames::KiCad,
                lone_pins_are_unconnected: true,
                ..plain
            },
            crate::SourceFormat::Altium => Self {
                generated: GeneratedNames::Altium,
                ports_ignore_case: true,
                ported_supply_is_local: true,
                local_power_before_label: false,
                shallow_names_win: false,
                board_spelling: true,
                ..plain
            },
            _ => plain,
        }
    }
}

impl Default for NetRules {
    /// The rules of a tool that is not known.
    fn default() -> Self {
        Self::of(crate::SourceFormat::Other)
    }
}

/// The path segment of a sheet that has neither an identifier nor a name.
const UNNAMED_SHEET: &str = "?";

/// Tells equal names apart. Each name given out has the number to try next when it comes up again.
///
/// ```
/// let mut names = ecad_model::schematic::UniqueNames::default();
/// assert_eq!(["A", "A", "B", "A"].map(|n| names.name(n.into())), ["A", "A #2", "B", "A #3"]);
/// assert!(!names.claim("B".into()));
/// ```
#[derive(Debug, Clone, Default)]
pub struct UniqueNames(HashMap<String, usize>);

impl UniqueNames {
    /// `name`, or, when it is taken, the first free one of `name #2`, `name #3` and so on.
    pub fn name(&mut self, name: String) -> String {
        let Some(&next) = self.0.get(&name) else {
            self.0.insert(name.clone(), 2);
            return name;
        };
        let mut n = next;
        let free = loop {
            let candidate = format!("{name} #{n}");
            n += 1;
            if !self.0.contains_key(&candidate) {
                break candidate;
            }
        };
        self.0.insert(name, n);
        self.0.insert(free.clone(), 2);
        free
    }

    /// Takes a name as it is. `false` when it was taken before.
    pub fn claim(&mut self, name: String) -> bool {
        match self.0.entry(name) {
            Entry::Occupied(_) => false,
            Entry::Vacant(free) => {
                free.insert(2);
                true
            }
        }
    }
}

/// The path of a further top-level sheet called `name`.
fn root_path(name: &str) -> String {
    format!("/{}", segment(None, name))
}

/// The path segment of a sheet: its uid, otherwise its name. An empty one does not count, since
/// the path would then be the parent's.
fn segment<'a>(uid: Option<&'a str>, name: &'a str) -> &'a str {
    uid.into_iter()
        .chain([name])
        .find(|s| !s.is_empty())
        .unwrap_or(UNNAMED_SHEET)
}

/// The letters KiCad and Altium name a unit with: `A` to `Z`, then `AA`, `AB` and so on; none
/// for unit 0.
pub fn unit_letters(mut unit: u32) -> String {
    let mut letters = Vec::new();
    while unit > 0 {
        unit -= 1;
        letters.push(char::from(b'A' + (unit % 26) as u8));
        unit /= 26;
    }
    letters.iter().rev().collect()
}

/// One use of a sheet in the hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct SheetInstance {
    /// Hierarchical path, `/` for the root, then one segment per sheet symbol. The segment is
    /// the sheet symbol's uid when it has one, otherwise its name (`?` when both are empty).
    /// Further top-level sheets of a flat design are roots named `/<sheet name>`.
    ///
    /// No two instances share a path: one that is taken already gets the suffix ` #2`, ` #3`, …
    /// in instance order. Read the path of a further root here rather than building it from the
    /// sheet's name.
    pub path: String,
    /// Display name: the sheet symbol's name, or the root sheet's name.
    pub name: String,
    /// Index into [`Schematic::sheets`].
    pub sheet: usize,
    /// Index of the parent instance.
    pub parent: Option<usize>,
    /// Index of the sheet symbol in the parent sheet that places this instance.
    pub symbol: Option<usize>,
}

/// Longest sheet title that is still taken for one, in bytes.
const MAX_TITLE: usize = 4096;

/// The error of [`Schematic::try_build_instances`]: the sheets place each other too often to list every use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HierarchyTooLarge;

impl std::fmt::Display for HierarchyTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Sheet expansion limit exceeded. Each source sheet is shown once. Hierarchical connections and per-instance data are incomplete.",
        )
    }
}

impl std::error::Error for HierarchyTooLarge {}

impl Schematic {
    /// How the names of this schematic become nets: its own rules, or those of the tool it is from.
    pub fn net_rules(&self, format: crate::SourceFormat) -> NetRules {
        self.net_rules.unwrap_or_else(|| NetRules::of(format))
    }

    /// Builds [`Schematic::instances`] by walking sheet symbols from the root, matching each
    /// symbol's file name against [`Sheet::file_name`]. A unique basename is accepted
    /// when the full path is absent. Cycles and missing files are skipped. File names that
    /// differ only in case are different sheets when both exist; a name that matches none
    /// exactly is compared without regard to ASCII case and skipped when it fits several.
    ///
    /// Roots are sheet 0 and every sheet that no sheet symbol of any sheet places, in sheet
    /// order. A sheet that is still unreached after all roots were walked (it is only placed
    /// from inside a cycle) becomes a root too.
    ///
    /// If expansion exceeds the limits in [`Self::try_build_instances`], each source
    /// sheet is kept once as a root. Readers should use the checked method to report this.
    pub fn build_instances(&mut self) {
        // The sheets are kept as roots then, as documented.
        let _ = self.try_build_instances();
    }

    /// Builds the same hierarchy as [`Self::build_instances`], reporting excessive expansion.
    /// Reusing a sheet twice at each level can double the instance count at each step,
    /// even without any cycles.
    ///
    /// # Errors
    ///
    /// Beyond 65,536 instances, 64 MiB of instance names and paths or 8 million ancestor
    /// checks, replaces the partial hierarchy with one root per source sheet and returns
    /// the error. Symbol indices and paths never refer to a discarded parent.
    pub fn try_build_instances(&mut self) -> Result<(), HierarchyTooLarge> {
        self.build_checked(true)
    }

    /// Builds instances for a reader that has already resolved all sheet links
    /// relative to the project root. Compares complete paths, ignoring slash
    /// direction, and ASCII case where that leaves one sheet. A missing file cannot
    /// place a sheet from a different directory with the same basename.
    ///
    /// # Errors
    ///
    /// Uses the same limits and fallback as [`Self::try_build_instances`].
    pub fn try_build_instances_by_path(&mut self) -> Result<(), HierarchyTooLarge> {
        self.build_checked(false)
    }

    /// Whether [`Schematic::instances`] can be used as indices: every entry names a sheet, and a parent that comes
    /// before it.
    pub fn has_valid_instances(&self) -> bool {
        self.instances.iter().enumerate().all(|(i, inst)| {
            inst.sheet < self.sheets.len() && inst.parent.is_none_or(|parent| parent < i)
        })
    }

    /// Builds [`Schematic::instances`] when it is empty or invalid, by the rule for the source: complete paths for
    /// KiCad and Altium, whose readers resolve them, and file names too for others. A valid list stays as it is.
    ///
    /// Gives a `model.schematic.invalid-instance` error when the list was invalid, and a
    /// `model.schematic.instance-limit` error when the hierarchy is too large ([`Schematic::try_build_instances`]).
    pub fn ensure_instances(&mut self, format: crate::SourceFormat) -> Vec<crate::Diagnostic> {
        use crate::SourceFormat::{Altium, Eagle, Gerber, KiCad, OdbPlusPlus, OrCad, Other, Pads};
        let mut notes = Vec::new();
        if !self.has_valid_instances() {
            notes.push(crate::Diagnostic::error(
                "model.schematic.invalid-instance",
                "The saved sheet hierarchy has invalid indices. It was rebuilt from the source sheets.",
            ));
        } else if !self.instances.is_empty() {
            return notes;
        }
        let built = match format {
            KiCad | Altium => self.try_build_instances_by_path(),
            Gerber | OdbPlusPlus | OrCad | Eagle | Pads | Other => self.try_build_instances(),
        };
        if let Err(error) = built {
            let code = "model.schematic.instance-limit";
            notes.push(crate::Diagnostic::error(code, error.to_string()));
        }
        notes
    }

    /// The title that the title block of a sheet shows, with KiCad's `${NAME}` and Altium's `=Name` filled in from the
    /// other fields of the title block. `FILENAME`, `SHEETNAME` and `PROJECTNAME` are the sheet's file and name and
    /// `project`.
    ///
    /// `None` when the sheet has no title, only the placeholders `*` or `-`, or one with a name that nothing explains.
    pub fn sheet_title(&self, instance: usize, project: &str) -> Option<String> {
        let inst = self.instances.get(instance)?;
        let sheet = self.sheets.get(inst.sheet)?;
        let file = sheet
            .file_name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default();
        let name = Some(inst.name.as_str()).filter(|n| !n.trim().is_empty());
        let lookup = |key: &str| match key.to_ascii_uppercase().as_str() {
            "FILENAME" => Some(file),
            "SHEETNAME" => Some(name.unwrap_or(file)),
            "PROJECTNAME" => Some(project),
            _ => {
                let mut fields = sheet.title_block.iter();
                let field = fields.find(|(k, _)| k.eq_ignore_ascii_case(key));
                field.map(|(_, v)| v.trim())
            }
        };
        let mut title = lookup("title")?.to_owned();
        // A field can name the next one, and in a broken file itself.
        for _ in 0..16 {
            let next = if let Some(key) = title.strip_prefix('=') {
                lookup(key.trim())?.to_owned()
            } else if let Some((before, rest)) = title.split_once("${") {
                let (key, after) = rest.split_once('}')?;
                format!("{before}{}{after}", lookup(key)?)
            } else {
                let title = title.trim();
                return (!matches!(title, "" | "*" | "-")).then(|| title.to_owned());
            };
            // Each round could double a text that names itself twice.
            if next.len() > MAX_TITLE {
                return None;
            }
            title = next;
        }
        None
    }

    /// A name for every sheet instance, for a list of them: its own ([`SheetInstance::name`], or the file of the sheet
    /// when it has none), behind those of the sheets above it when several have the same (`Main / Channel`), and
    /// with a number when that is not enough (`Main / Channel (2)`). No two are equal.
    pub fn instance_titles(&self) -> Vec<String> {
        let name = |instance: &SheetInstance| {
            let file = || self.sheets.get(instance.sheet).map(|s| s.file_name.clone());
            let own = Some(instance.name.clone()).filter(|n| !n.trim().is_empty());
            own.or_else(file).unwrap_or_default()
        };
        let names: Vec<String> = self.instances.iter().map(name).collect();
        let count = |titles: &[String]| {
            let mut counts = HashMap::<String, usize>::new();
            for title in titles {
                *counts.entry(title.clone()).or_default() += 1;
            }
            counts
        };
        let uses = count(&names);
        let with_parents = |(i, name): (usize, &String)| {
            let mut title = name.clone();
            if uses.get(name).is_some_and(|&n| n > 1) {
                let mut at = i;
                // A saved list can have a loop in it.
                for _ in 0..self.instances.len() {
                    let Some(parent) = self.instances.get(at).and_then(|x| x.parent) else {
                        break;
                    };
                    let Some(above) = names.get(parent) else {
                        break;
                    };
                    title = format!("{above} / {title}");
                    at = parent;
                    if title.len() > MAX_TITLE {
                        break;
                    }
                }
            }
            title
        };
        let titles: Vec<String> = names.iter().enumerate().map(with_parents).collect();
        let uses = count(&titles);
        let mut taken: HashSet<String> = titles.iter().cloned().collect();
        let mut numbers = HashMap::<String, usize>::new();
        let numbered = titles.into_iter().map(|title| {
            if uses.get(&title).is_none_or(|&n| n < 2) {
                return title;
            }
            let number = numbers.entry(title.clone()).or_default();
            loop {
                *number += 1;
                let new = format!("{title} ({number})");
                if taken.insert(new.clone()) {
                    return new;
                }
            }
        });
        numbered.collect()
    }

    fn build_checked(&mut self, allow_basename: bool) -> Result<(), HierarchyTooLarge> {
        if self.expand_instances(65_536, 64 * 1024 * 1024, 8_000_000, allow_basename) {
            return Ok(());
        }
        let mut paths = UniqueNames::default();
        self.instances = self
            .sheets
            .iter()
            .enumerate()
            .map(|(sheet, s)| SheetInstance {
                path: if sheet == 0 {
                    "/".into()
                } else {
                    paths.name(root_path(&s.name))
                },
                name: s.name.clone(),
                sheet,
                ..SheetInstance::default()
            })
            .collect();
        Err(HierarchyTooLarge)
    }

    fn expand_instances(
        &mut self,
        max_instances: usize,
        mut bytes: usize,
        mut checks: usize,
        allow_basename: bool,
    ) -> bool {
        self.instances.clear();
        if self.sheets.is_empty() {
            return true;
        }
        let mut fits = |count: usize, path: usize, name: usize| {
            let Some(left) = bytes.checked_sub(path.saturating_add(name)) else {
                return false;
            };
            bytes = left;
            count < max_instances
        };
        if !fits(0, 1, self.sheets[0].name.len()) {
            return false;
        }
        let norm = |f: &str| f.replace('\\', "/");
        let by_file: BTreeMap<String, usize> = self
            .sheets
            .iter()
            .enumerate()
            .filter(|(_, sheet)| !sheet.file_name.is_empty())
            .map(|(i, s)| (norm(&s.file_name), i))
            .collect();
        // Names without regard to case, for symbols that match no file exactly. `None` marks a
        // name that several files share.
        let mut by_folded: BTreeMap<String, Option<usize>> = BTreeMap::new();
        let mut by_base: BTreeMap<String, Option<usize>> = BTreeMap::new();
        for (file, &i) in &by_file {
            let file = file.to_ascii_lowercase();
            if allow_basename {
                let base = file.rsplit('/').next().unwrap_or(&file).to_owned();
                by_base
                    .entry(base)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(i));
            }
            by_folded
                .entry(file)
                .and_modify(|v| *v = None)
                .or_insert(Some(i));
        }
        // Resolve each source symbol just once, even when its sheet is reused.
        let mut placed = vec![false; self.sheets.len()];
        let children: Vec<Vec<_>> = self
            .sheets
            .iter()
            .map(|s| {
                s.sheet_symbols
                    .iter()
                    .enumerate()
                    .filter_map(|(si, sym)| {
                        let file = norm(&sym.file_name);
                        let child = by_file.get(&file).copied().or_else(|| {
                            let file = file.to_ascii_lowercase();
                            let base = file.rsplit('/').next()?;
                            let folded = by_folded.get(&file).copied().flatten();
                            folded.or_else(|| by_base.get(base).copied().flatten())
                        })?;
                        placed[child] = true;
                        Some((si, child))
                    })
                    .collect()
            })
            .collect();
        let mut reached = vec![false; self.sheets.len()];
        reached[0] = true;
        let mut pending = 1..self.sheets.len();
        let mut paths = UniqueNames::default();
        self.instances.push(SheetInstance {
            path: "/".to_owned(),
            name: self.sheets[0].name.clone(),
            sheet: 0,
            parent: None,
            symbol: None,
        });
        // Further roots: sheets nothing places, walked after the first root in sheet order.
        let mut roots = (1..self.sheets.len()).filter(|&i| !placed[i]);
        let mut next = 0;
        while next < self.instances.len() {
            let sheet = self.instances[next].sheet;
            for &(si, child) in &children[sheet] {
                let sym = &self.sheets[sheet].sheet_symbols[si];
                // Refuse a sheet that already appears among this instance's ancestors.
                let mut anc = Some(next);
                let mut cyclic = false;
                while let Some(a) = anc {
                    if checks == 0 {
                        return false;
                    }
                    checks -= 1;
                    if self.instances[a].sheet == child {
                        cyclic = true;
                        break;
                    }
                    anc = self.instances[a].parent;
                }
                if cyclic {
                    continue;
                }
                let seg = segment(sym.uid.as_deref(), &sym.name);
                let parent = &self.instances[next].path;
                let prefix = if parent == "/" { "" } else { parent };
                let len = prefix.len().saturating_add(1).saturating_add(seg.len());
                if !fits(self.instances.len(), len, sym.name.len()) {
                    return false;
                }
                let path = paths.name(format!("{prefix}/{seg}"));
                reached[child] = true;
                self.instances.push(SheetInstance {
                    path,
                    name: sym.name.clone(),
                    sheet: child,
                    parent: Some(next),
                    symbol: Some(si),
                });
            }
            next += 1;
            if next < self.instances.len() {
                continue;
            }
            // Flat designs have several top sheets: walk the next sheet nothing places, then
            // any sheet left unreached (only placed from within a cycle).
            let orphan = roots.next().or_else(|| pending.find(|&i| !reached[i]));
            if let Some(orphan) = orphan {
                let len = self.sheets[orphan].name.len();
                if !fits(self.instances.len(), len.saturating_add(1), len) {
                    return false;
                }
                reached[orphan] = true;
                self.instances.push(SheetInstance {
                    path: paths.name(root_path(&self.sheets[orphan].name)),
                    name: self.sheets[orphan].name.clone(),
                    sheet: orphan,
                    parent: None,
                    symbol: None,
                });
            }
        }
        true
    }
}

/// One schematic page.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Sheet {
    /// Sheet name.
    pub name: String,
    /// Source file name.
    pub file_name: String,
    /// Paper size, when the source gives one. The paper's lower-left corner is the origin
    /// unless `paper_origin` says otherwise.
    pub paper: Option<Size>,
    /// Lower-left corner of the paper in sheet coordinates.
    pub paper_origin: Point,
    /// Title block fields. Readers set the canonical lower-case keys `title`, `revision`,
    /// `date`, `company`, `comment1` … `comment9`, `sheet_number` and `sheet_count` when the
    /// source has those facts; a reader may also keep the tool's own parameter names beside
    /// them (Altium keeps every parameter under its own name for special strings).
    pub title_block: BTreeMap<String, String>,
    /// The page that each use of the sheet is, by the path of its [`SheetInstance`], where the source says so. See
    /// [`Sheet::page_number_in`] and [`Sheet::display_path_in`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub instance_pages: BTreeMap<String, InstancePage>,
    /// Placed symbols.
    pub symbols: Vec<SchSymbol>,
    /// Wires.
    pub wires: Vec<Wire>,
    /// Buses.
    pub buses: Vec<Wire>,
    /// Signal harness trunks. Unlike wires, these carry a bundle of named signals.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub harnesses: Vec<Wire>,
    /// Breakouts from a signal harness to individual wires.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub harness_connectors: Vec<HarnessConnector>,
    /// Bus entries, drawn as plain line segments.
    pub bus_entries: Vec<Wire>,
    /// Junction dots.
    pub junctions: Vec<Junction>,
    /// No-connect markers.
    pub no_connects: Vec<Point>,
    /// Net labels, power ports and ports.
    pub labels: Vec<NetLabel>,
    /// Hierarchical sheet symbols that refer to child sheets.
    pub sheet_symbols: Vec<SheetSymbol>,
    /// Free drawings.
    pub graphics: Vec<SchGraphic>,
    /// Free text.
    pub texts: Vec<Text>,
    /// Embedded images.
    pub images: Vec<SchImage>,
    /// Background color, when the source sets one.
    pub background: Option<Color>,
    /// Spacing of the visible background grid, independent of electrical snap spacing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub visible_grid: Option<Coord>,
    /// Border and title block settings saved with the sheet, when the source has them
    /// (Altium); `None` leaves the frame to the viewer's style for the source tool.
    #[cfg_attr(feature = "serde", serde(default))]
    pub frame: Option<PageFrame>,
    /// Gap between a net label's text and its wire or shape, as a fraction of the text height,
    /// when the source sets one (KiCad's project "text offset ratio").
    #[cfg_attr(feature = "serde", serde(default))]
    pub label_offset_ratio: Option<f64>,
    /// Bus aliases defined on this sheet: alias name to member names, as written (KiCad
    /// `bus_alias`). A bus label or sheet pin that names an alias carries these members.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub bus_aliases: BTreeMap<String, Vec<String>>,
    /// Text boxes: framed text that wraps to the box width (KiCad `text_box`, table cells;
    /// Altium text frames and notes). A reader that stores a box here does not also store its
    /// rectangle in `graphics` or its text in `texts`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub text_boxes: Vec<SchTextBox>,
    /// Text that links somewhere (Altium hyperlink objects; KiCad text with an `href`). Drawn
    /// like [`Sheet::texts`]; the link is for the viewer to offer. A text stored here is not
    /// also in `texts`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub hyperlinks: Vec<SchHyperlink>,
    /// Areas with a meaning beyond their drawing: compile masks, blankets and rule areas.
    /// Their outline is drawn from [`SchArea::graphic`]; it is not also in `graphics`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub areas: Vec<SchArea>,
    /// Probes of a circuit simulation: places where a signal is measured or shown. Altium has them as objects of the
    /// sheet. KiCad saves only the names of its plotted signals, so a host places them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub probes: Vec<SimProbe>,
}

/// A probe of a circuit simulation on a sheet.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SimProbe {
    /// What it measures.
    pub kind: SimProbeKind,
    /// The point that it touches: on a wire for a voltage, on a pin for a current.
    pub position: Point,
    /// The name that is shown. Empty when it has none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub name: String,
    /// The value that is shown behind the name, such as `3.3 V`. Empty when there is none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub value: String,
    /// The colour of the probe and of its curve. `None` for the one of the drawing's theme.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub color: Option<Color>,
    /// Whether the simulation leaves it out. It is drawn faded.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub inactive: bool,
    /// Identifier in the source file, if any.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub uid: Option<String>,
}

/// What a [`SimProbe`] measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum SimProbeKind {
    /// The voltage of a net.
    #[default]
    Voltage,
    /// The current into a pin.
    Current,
    /// The power of a part.
    Power,
    /// The positive side of a voltage between two nets.
    DifferencePlus,
    /// The negative side of a voltage between two nets.
    DifferenceMinus,
}

impl SimProbeKind {
    /// The sign that is drawn for it: `V`, `I`, `P`, `V+` or `V-`.
    pub fn sign(self) -> &'static str {
        match self {
            Self::Voltage => "V",
            Self::Current => "I",
            Self::Power => "P",
            Self::DifferencePlus => "V+",
            Self::DifferenceMinus => "V-",
        }
    }
}

/// One use of a sheet as a page of the printed schematic, for [`Sheet::instance_pages`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct InstancePage {
    /// The place in the hierarchy as people read it; empty when the source has none.
    pub display: String,
    /// The page number, which need not be a number.
    pub number: Option<String>,
}

/// A framed text box on a sheet or in a symbol.
///
/// The box is the axis-aligned rectangle `min`..`max` in sheet coordinates (Y-up, `min` the
/// lower-left corner, normalised by the reader so `min <= max`). `text.position` is the anchor
/// the reader already placed inside the box from the justification and the margins: left/centre/right and top/middle/bottom of the inner rectangle,
/// with `text.style.h_align` / `v_align` telling which. `text.rotation` is 0 (lines run along
/// +X) or 90 (lines run along +Y). Consumers break lines (at spaces, keeping explicit `\n`) so
/// that no line is longer than [`SchTextBox::wrap_width`], then draw the lines from the anchor.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchTextBox {
    /// Lower-left corner of the box, sheet coordinates.
    pub min: Point,
    /// Upper-right corner of the box, sheet coordinates.
    pub max: Point,
    /// Gaps between the box edge and the text, in sheet directions (not turned with the text):
    /// see [`BoxMargins`].
    pub margins: BoxMargins,
    /// The text, anchored inside the box as described on the type.
    pub text: Text,
    /// Box outline; `width < 0` draws no outline (the fill still shows).
    pub stroke: Stroke,
    /// Box fill.
    pub fill: Fill,
}

impl SchTextBox {
    /// The longest a line may be before it wraps: the inner width of the box along the text
    /// direction, `(max.x - min.x) - left - right` for horizontal text and
    /// `(max.y - min.y) - bottom - top` for text at 90°. Never negative.
    pub fn wrap_width(&self) -> Coord {
        let m = &self.margins;
        let vertical = (self.text.rotation.rem_euclid(180.0) - 90.0).abs() < 1.0;
        let w = if vertical {
            self.max
                .y
                .saturating_sub(self.min.y)
                .saturating_sub(m.bottom)
                .saturating_sub(m.top)
        } else {
            self.max
                .x
                .saturating_sub(self.min.x)
                .saturating_sub(m.left)
                .saturating_sub(m.right)
        };
        w.max(0)
    }
}

/// Inner margins of a [`SchTextBox`], nanometres, named by sheet direction: `left` at `min.x`,
/// `right` at `max.x`, `top` at `max.y`, `bottom` at `min.y`. KiCad `(margins l t r b)` of an
/// unrotated box maps one to one; KiCad's default without `margins` is `stroke_width / 2 +
/// 0.75 × text size` on every side; Altium text frames use their `TEXTMARGIN` on every side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct BoxMargins {
    /// Gap at the left edge (`min.x`).
    pub left: Coord,
    /// Gap at the top edge (`max.y`).
    pub top: Coord,
    /// Gap at the right edge (`max.x`).
    pub right: Coord,
    /// Gap at the bottom edge (`min.y`).
    pub bottom: Coord,
}

impl BoxMargins {
    /// The same margin on every side.
    pub const fn uniform(m: Coord) -> Self {
        Self {
            left: m,
            top: m,
            right: m,
            bottom: m,
        }
    }
}

/// A text that links to a URL or a document location.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchHyperlink {
    /// The text as drawn.
    pub text: Text,
    /// Target as the source writes it: a URL (`https://…`), a file, or a KiCad page link
    /// (`#2`).
    pub url: String,
}

/// What a [`SchArea`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum SchAreaKind {
    /// Altium compile mask: objects inside are left out of compilation (not in the netlist).
    /// [`Sheet::masked`] tells whether a point lies inside one.
    #[default]
    CompileMask,
    /// Altium blanket: the parameter sets attached to it apply to every net inside.
    Blanket,
    /// KiCad rule area: directive labels on its edge apply to the nets inside.
    RuleArea,
}

/// A schematic area with a meaning: a compile mask, a blanket or a rule area.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchArea {
    /// What the area does.
    pub kind: SchAreaKind,
    /// The area as drawn (a rectangle or a polygon, with the source's stroke and fill), sheet
    /// coordinates.
    pub graphic: SchGraphic,
    /// The region it covers, sheet coordinates (usually the drawn shape as a polygon).
    pub region: Polygon,
    /// Parameters the area itself carries, by name (directives attached to a blanket are
    /// [`LabelKind::Directive`] labels with their own `parameters`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub parameters: BTreeMap<String, String>,
    /// Altium compile mask drawn collapsed (only its corner triangle shows). Altium's single
    /// "Collapsed and Disabled" switch: a collapsed mask masks nothing.
    #[cfg_attr(feature = "serde", serde(default))]
    pub collapsed: bool,
}

/// The border, reference zones and title block a sheet asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PageFrame {
    /// Draw the border with its reference zones.
    pub border: bool,
    /// Draw the tool's standard title block.
    pub title_block: bool,
    /// Reference zones across.
    pub zones_x: u32,
    /// Reference zones down.
    pub zones_y: u32,
    /// Width of the zone strip between the paper edge and the drawing area.
    pub margin: Coord,
    /// Border and zone colour, when the source sets one.
    pub color: Option<Color>,
    /// Cap height of the zone labels and the standard title block's text when the source
    /// fixes it (Altium: the sheet's system font); zero lets the drawer choose.
    #[cfg_attr(feature = "serde", serde(default))]
    pub text_height: Coord,
    /// Typeface of that text when the source fixes it; `None` lets the drawer choose.
    #[cfg_attr(feature = "serde", serde(default))]
    pub text_font: Option<crate::geometry::FontFamily>,
}

impl Sheet {
    /// Records the display path and the page of one use of the sheet in [`Sheet::instance_pages`].
    pub fn set_instance_page(&mut self, path: &str, display: String, page: Option<String>) {
        let page = InstancePage {
            display,
            number: page,
        };
        self.instance_pages.insert(path.to_owned(), page);
    }

    /// What earlier versions kept in the title block for one use of the sheet, under `key:path`.
    fn title_block_in(&self, key: &str, path: &str) -> Option<&str> {
        let value = self.title_block.get(&format!("{key}:{path}"))?;
        Some(value.as_str())
    }

    /// The saved page identifier (which need not be numeric) in this instance.
    pub fn page_number_in(&self, path: &str) -> Option<&str> {
        let page = self.instance_pages.get(path);
        page.and_then(|page| page.number.as_deref())
            .or_else(|| self.title_block_in("sheet_number", path))
            .or_else(|| self.title_block.get("sheet_number").map(String::as_str))
    }

    /// Human-readable hierarchy for the drawing sheet, falling back to the sheet name.
    pub fn display_path_in(&self, path: &str) -> &str {
        let page = self.instance_pages.get(path);
        page.map(|page| page.display.as_str())
            .or_else(|| self.title_block_in("sheet_path", path))
            .filter(|text| !text.is_empty())
            .unwrap_or(&self.name)
    }

    /// Whether `p` lies inside one of the sheet's enabled compile masks
    /// ([`SchAreaKind::CompileMask`]; a collapsed mask is Altium's "Collapsed and Disabled"
    /// state and masks nothing): inside its region's outline and outside its holes,
    /// by the even-odd rule. Points on the boundary may count either way. An object lies in
    /// the mask, and is left out of compilation, when all its connection points are masked.
    pub fn masked(&self, p: Point) -> bool {
        self.areas
            .iter()
            .filter(|a| a.kind == SchAreaKind::CompileMask && !a.collapsed)
            .filter(|a| a.region.outline.bbox().contains(p))
            .any(|a| FlatRegion::new(&a.region, 250.0).contains_point(p))
    }

    /// Bounding box of the drawing content, ignoring the paper. A text counts with its anchor.
    pub fn content_bbox(&self) -> BBox {
        let include_image =
            |b: &mut BBox, i: &SchImage| i.corners().into_iter().for_each(|p| b.include(p));
        let include_box = |b: &mut BBox, t: &SchTextBox| {
            b.include(t.min);
            b.include(t.max);
        };
        let include_label = |b: &mut BBox, l: &NetLabel| {
            b.include(l.text.position);
            for g in &l.graphics {
                b.union(&g.shape.bbox());
            }
        };
        let mut b = BBox::EMPTY;
        for s in &self.symbols {
            for g in &s.graphics {
                b.union(&g.shape.bbox());
            }
            for p in &s.pins {
                b.include(p.position);
                b.include(p.body_end());
            }
            s.images.iter().for_each(|i| include_image(&mut b, i));
            s.text_boxes.iter().for_each(|t| include_box(&mut b, t));
        }
        self.images.iter().for_each(|i| include_image(&mut b, i));
        for j in &self.junctions {
            b.include(j.position);
        }
        for p in &self.no_connects {
            b.include(*p);
        }
        for h in &self.harness_connectors {
            b.include(h.position);
            h.entries.iter().for_each(|e| b.include(e.position));
        }
        for w in self
            .wires
            .iter()
            .chain(&self.buses)
            .chain(&self.harnesses)
            .chain(&self.bus_entries)
        {
            w.points.iter().for_each(|p| b.include(*p));
        }
        self.labels.iter().for_each(|l| include_label(&mut b, l));
        for g in &self.graphics {
            b.union(&g.shape.bbox());
        }
        for t in &self.texts {
            b.include(t.position);
        }
        self.text_boxes.iter().for_each(|t| include_box(&mut b, t));
        for h in &self.hyperlinks {
            b.include(h.text.position);
        }
        for p in &self.probes {
            b.include(p.position);
        }
        for a in &self.areas {
            b.union(&a.graphic.shape.bbox());
        }
        for s in &self.sheet_symbols {
            b.include(s.position);
            b.include(Point::new(
                s.position.x.saturating_add(s.size.width),
                s.position.y.saturating_sub(s.size.height),
            ));
            s.pins.iter().for_each(|l| include_label(&mut b, l));
            for t in s.name_text.iter().chain(&s.file_text) {
                if t.visible {
                    b.include(t.position);
                }
            }
        }
        b
    }

    /// The paper rectangle, or the content box when the paper size is unknown.
    pub fn page_bbox(&self) -> BBox {
        match self.paper {
            Some(size) => BBox {
                min: self.paper_origin,
                max: self.paper_origin + Point::new(size.width, size.height),
            },
            None => self.content_bbox(),
        }
    }
}

/// A drawn shape.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchGraphic {
    /// Geometry.
    pub shape: Shape,
    /// Outline.
    pub stroke: Stroke,
    /// Fill.
    pub fill: Fill,
}

/// The `key=value` pairs of a simulation field, such as KiCad's `Sim.Pins` or `Sim.Params`.
/// Both sides may be quoted. Spaces around the separator are optional. Skip standalone words.
pub fn simulation_pairs(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut input = text.trim_start();
    while !input.is_empty() {
        let (key, value, rest) = simulation_entry(input);
        if let Some(value) = value {
            out.push((key, value));
        }
        input = rest;
    }
    out
}

/// Read one simulation field entry and return the remaining text without leading spaces.
/// Unlike the list reader, this also returns standalone words, so edits can preserve them.
pub fn simulation_entry(input: &str) -> (String, Option<String>, &str) {
    let (key, rest) = simulation_word(input.trim_start(), true);
    let rest = rest.trim_start();
    let Some(after) = rest.strip_prefix('=') else {
        return (key, None, rest);
    };
    let input = after.trim_start();
    // In "a= b = 2" the next assignment begins after the space. Keep a's empty value.
    let spaced = after.len() != input.len();
    let (value, rest) = simulation_word(input, spaced);
    let rest = rest.trim_start();
    if spaced && rest.starts_with('=') {
        (key, Some(String::new()), input)
    } else {
        (key, Some(value), rest)
    }
}

fn simulation_word(input: &str, stop_at_equals: bool) -> (String, &str) {
    let mut word = String::new();
    let mut quoted = false;
    let mut chars = input.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '\\' if quoted && chars.next_if(|&(_, c)| c == '"').is_some() => word.push('"'),
            '"' => quoted = !quoted,
            _ if !quoted && (ch.is_whitespace() || (stop_at_equals && ch == '=')) => {
                return (word, &input[i..]);
            }
            _ => word.push(ch),
        }
    }
    (word, "")
}

/// Append a key or value for a simulation field, quoting it as needed or when required by the device.
pub fn write_simulation_word(out: &mut String, text: &str, force_quotes: bool) {
    if force_quotes
        || text.is_empty()
        || text.contains(['"', '='])
        || text.contains(char::is_whitespace)
    {
        out.push('"');
        // A final backslash inside the quotes would escape the closing quote.
        let quoted = text.trim_end_matches('\\');
        for ch in quoted.chars() {
            if ch == '"' {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push('"');
        out.push_str(&text[quoted.len()..]);
    } else {
        out.push_str(text);
    }
}

/// The SPICE model of a symbol.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SimModel {
    /// Name of the `.subckt` or `.model` in the model file; empty for a plain element such as a
    /// resistor.
    pub name: String,
    /// `SUBCKT`, the `.model` type such as `NPN` or `D`, or the element letter such as `R`.
    pub kind: String,
    /// One line on what it is.
    pub description: String,
    /// The model's nodes in netlist order.
    pub nodes: Vec<SimNode>,
    /// Parameters given to this instance, by name.
    pub params: Vec<(String, String)>,
    /// File name of the model file.
    pub file: String,
    /// Contents of the model file.
    pub text: String,
}

/// A node of a [`SimModel`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SimNode {
    /// Name in the model.
    pub name: String,
    /// Number of the symbol's pin it goes to; `None` leaves it open.
    pub pin: Option<String>,
}

/// A placed symbol (one unit of a part).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct SchSymbol {
    /// Reference designator.
    pub designator: String,
    /// Value or comment.
    pub value: String,
    /// Library reference, such as `Device:R`.
    pub lib_id: String,
    /// Footprint the part uses on the board, when known, as the source writes it: it may
    /// carry a `library:` prefix (KiCad's `Resistor_SMD:R_0603_1608Metric`), unlike
    /// [`crate::board::Component::footprint`], which never does. Compare the two by the part
    /// after the last `:`.
    pub footprint: Option<String>,
    /// Other footprints that the part can have, such as those for another density, in the order of the source.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub alternate_footprints: Vec<String>,
    /// Placement origin.
    pub position: Point,
    /// Rotation, degrees counter-clockwise.
    ///
    /// The library symbol is first turned by `rotation`, then mirrored in sheet axes by
    /// `mirror_x` / `mirror_y`. [`SchSymbol::graphics`], [`SchSymbol::pins`] and
    /// [`SchSymbol::fields`] are already transformed; these three fields are informational.
    /// [`SchSymbol::local_to_sheet`] applies them to a point of the library symbol.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
    pub rotation: f64,
    /// Mirrored about the sheet's X axis after rotation (Y changes sign).
    pub mirror_x: bool,
    /// Mirrored about the sheet's Y axis after rotation (X changes sign).
    pub mirror_y: bool,
    /// Unit (part) number for multi-unit parts, starting at 1: the unit `graphics` and `pins`
    /// show, and the unit of every sheet instance not listed in `instance_units`.
    pub unit: u32,
    /// Number of units the part has, when the source says; zero when unknown.
    #[cfg_attr(feature = "serde", serde(default))]
    pub unit_count: u32,
    /// Body graphics in sheet coordinates.
    pub graphics: Vec<SchGraphic>,
    /// Pins in sheet coordinates.
    pub pins: Vec<Pin>,
    /// Fields (designator, value, others) in sheet coordinates. Hidden fields are kept with
    /// `text.visible == false`.
    pub fields: Vec<Field>,
    /// All properties, visible or not, under the tool's own key names. Readers also set the
    /// canonical lower-case keys `description` and `datasheet` when the source has those facts.
    pub properties: BTreeMap<String, String>,
    /// Excluded from the bill of materials.
    pub exclude_from_bom: bool,
    /// Excluded from the board.
    pub exclude_from_board: bool,
    /// Left out of a circuit simulation.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub exclude_from_simulation: bool,
    /// Do not populate.
    pub do_not_populate: bool,
    /// Stable identifier from the source file, if any.
    pub uid: Option<String>,
    /// Designators by sheet instance path, for sheets used more than once. Instances not listed
    /// use [`SchSymbol::designator`].
    pub instance_designators: BTreeMap<String, String>,
    /// A power symbol (KiCad `(power)` / `(power local)`): it names a net by its value through
    /// a label the reader emits ([`LabelKind::Power`], or [`LabelKind::Local`] for a local power
    /// symbol), and its hidden power pins do not join a global net by pin name.
    #[cfg_attr(feature = "serde", serde(default))]
    pub power: bool,
    /// Units by sheet instance path, for sheets used more than once whose instances show a
    /// different unit of the part (KiCad `(instances … (path … (unit n)))`). Instances not
    /// listed use [`SchSymbol::unit`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub instance_units: BTreeMap<String, u32>,
    /// Graphics and pins of the other units that `instance_units` names, placed exactly like
    /// this symbol (same position, rotation and mirroring, sheet coordinates). The unit
    /// `unit` itself is `graphics` / `pins` and is not repeated here.
    ///
    /// A library symbol (one read from a symbol library: Altium SchLib, KiCad `.kicad_sym`)
    /// lists every one of its other units here, units `1..=unit_count` except `unit`, in
    /// unit order, so a library browser, pin count or symbol diff sees the whole part.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub other_units: Vec<UnitBody>,
    /// The simulation model, for the library writers. Readers leave the tools' own fields in
    /// `properties` and do not set it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub simulation: Option<SimModel>,
    /// Images inside the symbol (Altium images owned by a component or in a library symbol),
    /// sheet coordinates, already placed.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub images: Vec<SchImage>,
    /// Text boxes inside the symbol (KiCad library `text_box`, Altium text frames and notes
    /// owned by a component), sheet coordinates, already placed.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub text_boxes: Vec<SchTextBox>,
    /// Fitting states by sheet instance path, for sheets used more than once whose instances
    /// are fitted differently as drawn (KiCad: a sheet placed both below a DNP or excluded
    /// sheet symbol and elsewhere, KS16). Instances not listed use `do_not_populate`,
    /// `exclude_from_bom` and `exclude_from_board`. Variants still apply on top
    /// ([`crate::Variant::parts`], by the instance's designator).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub instance_states: BTreeMap<String, PartStates>,
    /// Properties that the tool keeps on the symbol apart from its fields (KiCad 11 `custom_property`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub custom: Option<Box<CustomProperties>>,
}

/// Properties that a tool keeps on an object without drawing them, such as KiCad 11's `custom_property`: text by name.
/// They are not the fields that a user sees on the sheet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct CustomProperties {
    /// Those of the object itself. On an item of a symbol library they are in [`CustomProperties::library`].
    pub own: BTreeMap<String, String>,
    /// Those of the library symbol or pin it was placed from, as the design holds it.
    pub library: BTreeMap<String, String>,
}

/// The fitting states of one placed part, as drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct PartStates {
    /// Do not populate.
    pub dnp: bool,
    /// Excluded from the bill of materials.
    pub exclude_from_bom: bool,
    /// Excluded from the board.
    pub exclude_from_board: bool,
}

/// The graphics and pins of one unit of a multi-unit part, for [`SchSymbol::other_units`].
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct UnitBody {
    /// Unit number, starting at 1.
    pub unit: u32,
    /// Body graphics in sheet coordinates.
    pub graphics: Vec<SchGraphic>,
    /// Pins in sheet coordinates.
    pub pins: Vec<Pin>,
}

impl SchSymbol {
    /// Maps a point of the library symbol (as drawn there, Y-up) to the sheet: turned by `rotation`, mirrored by
    /// `mirror_x` and `mirror_y`, then moved to `position`.
    ///
    /// ```
    /// use ecad_model::{Point, schematic::SchSymbol};
    /// let symbol = SchSymbol {
    ///     position: Point::from_mm(10.0, 0.0),
    ///     rotation: 90.0,
    ///     mirror_x: true,
    ///     ..SchSymbol::default()
    /// };
    /// assert_eq!(symbol.local_to_sheet(Point::from_mm(1.0, 2.0)), Point::from_mm(8.0, -1.0));
    /// ```
    pub fn local_to_sheet(&self, local: Point) -> Point {
        self.position + self.mirrored(local.rotated(Point::ZERO, finite_angle(self.rotation)))
    }

    /// The inverse of [`SchSymbol::local_to_sheet`].
    pub fn sheet_to_local(&self, sheet: Point) -> Point {
        self.mirrored(sheet - self.position)
            .rotated(Point::ZERO, -finite_angle(self.rotation))
    }

    fn mirrored(&self, Point { x, y }: Point) -> Point {
        Point::new(
            if self.mirror_y { x.saturating_neg() } else { x },
            if self.mirror_x { y.saturating_neg() } else { y },
        )
    }

    /// Maps a direction in the library symbol, such as [`Pin::direction`], to the sheet. Degrees in `[0, 360)`.
    pub fn direction_to_sheet(&self, local: f64) -> f64 {
        self.mirrored_direction(finite_angle(local) + finite_angle(self.rotation))
    }

    /// The inverse of [`SchSymbol::direction_to_sheet`].
    pub fn direction_to_local(&self, sheet: f64) -> f64 {
        let turned = self.mirrored_direction(finite_angle(sheet));
        crate::geometry::normalize_degrees(turned - finite_angle(self.rotation))
    }

    fn mirrored_direction(&self, angle: f64) -> f64 {
        let angle = if self.mirror_x { -angle } else { angle };
        let angle = if self.mirror_y { 180.0 - angle } else { angle };
        crate::geometry::normalize_degrees(angle)
    }

    /// The designator in sheet instance `path`.
    pub fn designator_in(&self, path: &str) -> &str {
        self.instance_designators
            .get(path)
            .map_or(self.designator.as_str(), String::as_str)
    }

    /// The fitting states in sheet instance `path`: its `instance_states` entry, or the
    /// symbol's own `do_not_populate`, `exclude_from_bom` and `exclude_from_board`.
    pub fn states_in(&self, path: &str) -> PartStates {
        self.instance_states
            .get(path)
            .copied()
            .unwrap_or(PartStates {
                dnp: self.do_not_populate,
                exclude_from_bom: self.exclude_from_bom,
                exclude_from_board: self.exclude_from_board,
            })
    }

    /// The unit shown in sheet instance `path`: its `instance_units` entry or [`SchSymbol::unit`].
    pub fn unit_in(&self, path: &str) -> u32 {
        self.instance_units.get(path).copied().unwrap_or(self.unit)
    }

    /// The body of the unit shown in sheet instance `path`: `None` for [`SchSymbol::unit`]
    /// itself and for a unit the reader gave no body (then `graphics` / `pins` stand in).
    fn body_in(&self, path: &str) -> Option<&UnitBody> {
        let unit = self.unit_in(path);
        if unit == self.unit {
            return None;
        }
        self.other_units.iter().find(|b| b.unit == unit)
    }

    /// Each unit of the part as a symbol of its own, this one first, without [`SchSymbol::other_units`]. For a
    /// library symbol these are all its units.
    pub fn units(&self) -> impl Iterator<Item = SchSymbol> {
        // Copy the bodies once. Cloning the entire part for each unit would
        // copy every other unit's pins and graphics just to discard them.
        let mut common = self.clone();
        let others = std::mem::take(&mut common.other_units);
        let first = UnitBody {
            unit: common.unit,
            graphics: std::mem::take(&mut common.graphics),
            pins: std::mem::take(&mut common.pins),
        };
        std::iter::repeat_n(common, 1 + others.len())
            .zip(std::iter::once(first).chain(others))
            .map(|(symbol, body)| Self {
                unit: body.unit,
                graphics: body.graphics,
                pins: body.pins,
                ..symbol
            })
    }

    /// The pins of the unit shown in sheet instance `path`. Pin indices (for example in
    /// `ecad-project`'s `PinRef`) index this slice.
    pub fn pins_in(&self, path: &str) -> &[Pin] {
        self.body_in(path).map_or(&self.pins, |b| &b.pins)
    }

    /// The pads of the pin at index `pin` of [`pins_in`](Self::pins_in), as a list to read
    /// (`1, 2, 5-6`), when it stands for more than one. Every pin of a stack gives the whole stack.
    pub fn pads_label(&self, path: &str, pin: usize) -> Option<String> {
        let own = self.pins_in(path).get(pin)?;
        if own.pad_numbers.len() > 1 {
            return Some(own.pad_numbers.join(", "));
        }
        self.stack_of(path, pin).map(|stack| stack.items.join(", "))
    }

    /// The stack that the pin at index `pin` of [`pins_in`](Self::pins_in) belongs to, when that is more than one pin.
    ///
    /// Either one pin of the file has several numbers: a reader makes a pin of every number, and only the first of
    /// them holds the stack. Or the symbol has separate pins in one place, most often with all but one hidden: they
    /// are connected as one, and the stack has all their numbers in order, three or more in a row as a range.
    pub fn stack_of(&self, path: &str, pin: usize) -> Option<Cow<'_, PinStack>> {
        let pins = self.pins_in(path);
        let own = pins.get(pin)?;
        let written = || {
            let first = pins.get(..=pin)?.iter().rposition(|p| p.stack.is_some())?;
            let start = pins.get(first)?;
            let stack = start.stack.as_deref()?;
            let same = start.position == own.position && start.name == own.name;
            (stack.count > 1 && pin - first < stack.count && same).then_some(stack)
        };
        match written() {
            Some(stack) => Some(Cow::Borrowed(stack)),
            None => pins_in_one_place(pins, own).map(Cow::Owned),
        }
    }

    /// The graphics of the unit shown in sheet instance `path`.
    pub fn graphics_in(&self, path: &str) -> &[SchGraphic] {
        self.body_in(path).map_or(&self.graphics, |b| &b.graphics)
    }
}

/// The numbers of the pins that are where `own` is, when they are several and at least one is shown. A hidden
/// pin that names its own net is no part of it.
fn pins_in_one_place(pins: &[Pin], own: &Pin) -> Option<PinStack> {
    let shown = |p: &&Pin| p.position == own.position && !p.hidden;
    let visible = pins.iter().find(shown)?;
    let joined = |p: &&Pin| {
        let own_net = p.hidden_net.is_some()
            || (p.electrical == PinElectrical::PowerIn && p.name != visible.name);
        p.position == own.position && !(p.hidden && own_net)
    };
    if !joined(&own) {
        return None;
    }
    let numbers = pins.iter().filter(joined).map(|p| p.number.as_str());
    let mut numbers: Vec<_> = numbers.filter(|n| !n.is_empty()).map(counted).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let &(prefix, first) = numbers.first().filter(|_| numbers.len() > 1)?;
    let written = |(prefix, n): (&str, Option<u64>)| match n {
        Some(n) => format!("{prefix}{n}"),
        None => prefix.to_owned(),
    };
    let next = |a: &(&str, Option<u64>), b: &(&str, Option<u64>)| {
        a.0 == b.0
            && a.1
                .and_then(|n| n.checked_add(1))
                .is_some_and(|n| b.1 == Some(n))
    };
    let mut items = Vec::new();
    for run in numbers.chunk_by(next) {
        match run {
            [from, _, .., to] => items.push(format!("{}-{}", written(*from), written(*to))),
            few => items.extend(few.iter().map(|&n| written(n))),
        }
    }
    Some(PinStack {
        items,
        lowest: written((prefix, first)),
        count: numbers.len(),
        ..PinStack::default()
    })
}

/// A pin number as the text before its last figures and their value: `A12` is `A` and 12. Figures that would not
/// be written the same again (`01`) stay text.
fn counted(number: &str) -> (&str, Option<u64>) {
    let prefix = number.trim_end_matches(|c: char| c.is_ascii_digit());
    let figures = number.strip_prefix(prefix).unwrap_or_default();
    match figures.parse() {
        Ok(n) if figures == "0" || !figures.starts_with('0') => (prefix, Some(n)),
        Ok(_) | Err(_) => (number, None),
    }
}

/// A symbol field such as the designator or value.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Field {
    /// Field name as the tool writes it, such as `Reference` (KiCad) or `Designator` (Altium).
    pub name: String,
    /// Text and placement; `text.visible` is false for a hidden field.
    pub text: Text,
    /// What the field means, independent of the tool's spelling. Readers set it with
    /// [`FieldRole::from_name`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub role: FieldRole,
    /// The field is shown as `name: value` (Altium `SHOWNAME`, KiCad `show_name`). `text`
    /// still holds the value alone; drawers add the name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub show_name: bool,
}

/// What a symbol field represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum FieldRole {
    /// The reference designator (KiCad `Reference`, Altium `Designator`).
    Reference,
    /// The value (KiCad `Value`, Altium `Comment`).
    Value,
    /// The footprint (KiCad `Footprint`).
    Footprint,
    /// The datasheet link (KiCad and Altium `Datasheet`).
    Datasheet,
    /// Any other field.
    #[default]
    Other,
}

impl FieldRole {
    /// The role of a field by its name, case-insensitively: `Reference` and `Designator` are
    /// [`FieldRole::Reference`], `Value` and `Comment` are [`FieldRole::Value`], `Footprint` and
    /// `Datasheet` their own roles, anything else [`FieldRole::Other`]. Readers share this one
    /// mapping.
    pub fn from_name(name: &str) -> Self {
        let name = name.trim();
        let is = |s: &str| name.eq_ignore_ascii_case(s);
        if is("reference") || is("designator") {
            FieldRole::Reference
        } else if is("value") || is("comment") {
            FieldRole::Value
        } else if is("footprint") {
            FieldRole::Footprint
        } else if is("datasheet") {
            FieldRole::Datasheet
        } else {
            FieldRole::Other
        }
    }
}

/// Electrical type of a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PinElectrical {
    /// Input.
    Input,
    /// Output.
    Output,
    /// Bidirectional.
    Bidirectional,
    /// Tri-state.
    TriState,
    /// Passive.
    #[default]
    Passive,
    /// Unspecified.
    Unspecified,
    /// Power input.
    PowerIn,
    /// Power output.
    PowerOut,
    /// Open collector.
    OpenCollector,
    /// Open emitter.
    OpenEmitter,
    /// Not connected.
    NoConnect,
    /// Free.
    Free,
}

/// Decoration drawn on a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PinDecoration {
    /// A plain line.
    #[default]
    Line,
    /// An inversion bubble.
    Inverted,
    /// A clock wedge.
    Clock,
    /// Bubble and clock.
    InvertedClock,
    /// Active-low input marker.
    InputLow,
    /// Active-low output marker.
    OutputLow,
    /// Falling-edge clock: the clock wedge drawn outside the body on the pin line (KiCad
    /// `edge_clock_high`; Altium outer-edge clock).
    FallingEdgeClock,
    /// Active-low clock: the clock wedge inside the body plus the active-low input triangle
    /// outside it (KiCad `clock_low`; Altium inner-edge clock with an outer-edge active-low
    /// input).
    ClockLow,
    /// Non-logic cross.
    NonLogic,
}

/// A symbol pin.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Pin {
    /// Logical pin number shown on the schematic.
    pub number: String,
    /// Physical pads for this logical pin. An empty mapping uses its own number. In the Altium
    /// style a sheet shows them in place of the number.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub pad_numbers: Vec<String>,
    /// Pin name; `~` or empty for none.
    pub name: String,
    /// What the pin does, in the words of the library, such as `Active-low reset`. Empty when it says nothing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub description: String,
    /// The electrical connection point (the outer end of the pin).
    pub position: Point,
    /// Direction from the connection point toward the symbol body, degrees.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
    pub direction: f64,
    /// Pin length.
    pub length: Coord,
    /// Electrical type.
    pub electrical: PinElectrical,
    /// Graphic decoration.
    pub decoration: PinDecoration,
    /// Hidden pin.
    pub hidden: bool,
    /// Explicit connection for a hidden pin (Altium `HiddenNetName`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub hidden_net: Option<String>,
    /// Whether the name is drawn.
    pub show_name: bool,
    /// Whether the number is drawn.
    pub show_number: bool,
    /// Offset of the name inside the body; zero puts the name outside along the pin.
    /// An Altium custom name margin is stored as read and may be zero or negative: it is
    /// then a signed distance from the body end, negative toward the pin.
    pub name_offset: Coord,
    /// Name text height.
    pub name_size: Coord,
    /// Number text height.
    pub number_size: Coord,
    /// Explicit color.
    pub color: Option<Color>,
    /// Line width of the decoration marks (bubble, clock wedge, low triangles), when the
    /// tool sets one (Altium `SYMBOL_LINEWIDTH`). `None` draws them with the pin's line.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub decoration_width: Option<Coord>,
    /// Set on the first pin of a KiCad stack, one drawn pin that stands for several: what the
    /// sheet writes in place of the number. The other pins of the stack follow it in the list.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub stack: Option<Box<PinStack>>,
    /// Properties that the tool keeps on the pin (KiCad 11 `custom_property`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub custom: Option<Box<CustomProperties>>,
}

/// The numbers of a KiCad stacked pin such as `[1,2,5-6]`, and how the sheet shows them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PinStack {
    /// The items of the list as written, without escapes. A range stays one item (`5-6`).
    pub items: Vec<String>,
    /// The lowest number, for the displays that show one.
    pub lowest: String,
    /// How many numbers the items stand for.
    pub count: usize,
    /// How much of the list is drawn.
    pub display: StackDisplay,
    /// Whether the stack icon is drawn beside the pin name as well.
    pub icon_on_name: bool,
    /// Whether the symbol is placed so that a list of several lines goes on the other side of the
    /// pin: it stays on the side of the symbol where its author saw it.
    pub flipped: bool,
}

/// How much of a stacked pin number a sheet shows (KiCad `number_display`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum StackDisplay {
    /// All numbers, on one line where they fit along the pin, else one below the other.
    #[default]
    All,
    /// The lowest number only.
    First,
    /// The lowest number and the stack icon.
    FirstAndIcon,
    /// The lowest number, the stack icon and how many numbers there are.
    FirstAndCount,
    /// The stack icon only.
    IconOnly,
}

impl Pin {
    /// Physical pad numbers, including the implicit identity mapping.
    pub fn pad_numbers(&self) -> &[String] {
        if self.pad_numbers.is_empty() {
            std::slice::from_ref(&self.number)
        } else {
            &self.pad_numbers
        }
    }

    /// The inner end of the pin, where it meets the symbol body.
    pub fn body_end(&self) -> Point {
        let (sin, cos) = finite_angle(self.direction).to_radians().sin_cos();
        Point::from_f64(
            self.position.x as f64 + self.length as f64 * cos,
            self.position.y as f64 + self.length as f64 * sin,
        )
    }
}

/// A bundle split into signal wires at a harness connector.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct HarnessConnector {
    /// Position of the contact with the trunk.
    pub position: Point,
    /// The harness definition, independent of whether the text is shown.
    pub harness_type: String,
    /// The individual wire contacts, matched by member name.
    pub entries: Vec<HarnessEntry>,
}

/// A single signal in a harness connector.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct HarnessEntry {
    /// Member name within the harness type.
    pub name: String,
    /// Electrical contact with the individual signal wire.
    pub position: Point,
}

/// A wire, bus or bus entry: a polyline.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Wire {
    /// Vertices.
    pub points: Vec<Point>,
    /// Stroke; width zero uses the theme default.
    pub stroke: Stroke,
}

/// A junction dot.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Junction {
    /// Center.
    pub position: Point,
    /// Diameter; zero uses the theme default.
    pub diameter: Coord,
    /// Explicit color.
    pub color: Option<Color>,
}

/// What a label means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LabelKind {
    /// Names the net on this sheet.
    #[default]
    Local,
    /// Names a net across all sheets.
    Global,
    /// Connects to a sheet pin of the parent sheet.
    Hierarchical,
    /// A power or ground port.
    Power,
    /// A pin on a hierarchical sheet symbol.
    SheetPin,
    /// A directive: a flag that carries text and parameters and names no net (KiCad
    /// `directive_label` / `netclass_flag`, Altium parameter sets and specific No-ERC marks,
    /// whose suppressed checks go in [`NetLabel::parameters`]).
    Directive,
}

/// Outline drawn around a port label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LabelShape {
    /// No outline.
    #[default]
    None,
    /// Input arrow.
    Input,
    /// Output arrow.
    Output,
    /// Double arrow.
    Bidirectional,
    /// Tri-state.
    TriState,
    /// Plain box.
    Passive,
    /// Power bar (VCC style).
    PowerBar,
    /// Power arrow.
    PowerArrow,
    /// Power circle.
    PowerCircle,
    /// Wave.
    PowerWave,
    /// Ground (three bars).
    Ground,
    /// Signal ground (triangle).
    SignalGround,
    /// Earth.
    Earth,
}

impl LabelShape {
    /// Whether this is a power port's symbol (bar, arrow, circle, wave or one of the grounds).
    /// A [`LabelKind::Local`] label with such a shape is a power name confined to its sheet: an
    /// Altium power port under the strict hierarchical scope, or the hidden label of a KiCad
    /// `(power local)` symbol, which KiCad readers mark with [`LabelShape::PowerBar`].
    pub fn is_power(self) -> bool {
        matches!(
            self,
            Self::PowerBar
                | Self::PowerArrow
                | Self::PowerCircle
                | Self::PowerWave
                | Self::Ground
                | Self::SignalGround
                | Self::Earth
        )
    }
}

/// A net label, port or power symbol.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct NetLabel {
    /// Kind of label.
    pub kind: LabelKind,
    /// Shape of the outline. On a [`LabelKind::Local`] label a power shape
    /// ([`LabelShape::is_power`]) marks a power name confined to its sheet.
    #[cfg_attr(feature = "serde", serde(default))]
    pub shape: LabelShape,
    /// Net name and placement. `text.position` is the connection point. For labels drawn with an
    /// outline (ports, global, hierarchical and sheet pins), `text.rotation` is the direction the
    /// label extends from the connection point.
    pub text: Text,
    /// Extra graphics already in sheet coordinates, including authored port and sheet entry
    /// outlines. A supplied outline replaces the default label box.
    #[cfg_attr(feature = "serde", serde(default))]
    pub graphics: Vec<SchGraphic>,
    /// Length from the connection point to the opposite edge of a port or sheet entry, or
    /// the text offset for a power symbol or directive. `None` sizes the outline to the text.
    pub length: Option<Coord>,
    /// Parameters a [`LabelKind::Directive`] carries, by name, as the source writes them
    /// (Altium parameter set children such as `DifferentialPair` = `True` or `Net Class Name`;
    /// KiCad directive label fields such as `Netclass`). A specific Altium No-ERC stores
    /// `NoErc` = the suppressed error kinds as written. On a signal harness,
    /// ports and sheet pins store the definition name under `HarnessType`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub parameters: BTreeMap<String, String>,
    /// Stable identifier from the source file, if any.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub uid: Option<String>,
    /// Properties that the tool keeps on the label apart from its fields (KiCad 11 `custom_property`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub custom: BTreeMap<String, String>,
}

impl NetLabel {
    /// A label without an outline.
    pub fn new(kind: LabelKind, text: Text) -> Self {
        Self {
            kind,
            shape: LabelShape::None,
            text,
            graphics: Vec::new(),
            length: None,
            parameters: BTreeMap::new(),
            uid: None,
            custom: BTreeMap::new(),
        }
    }

    /// Type of the bundle carried by this port or sheet pin, if any.
    pub fn harness_type(&self) -> Option<&str> {
        if matches!(
            self.kind,
            LabelKind::Global | LabelKind::Hierarchical | LabelKind::SheetPin
        ) {
            self.parameters
                .get("HarnessType")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
        } else {
            None
        }
    }

    /// Places the name relative to the source's explicit flag, power or directive artwork.
    /// The electrical anchor in the original text is left unchanged for connectivity.
    pub fn artwork_text(&self) -> Option<Text> {
        use crate::geometry::{HAlign, VAlign, mil, normalize_degrees};
        let length = self.length?;
        if self.graphics.is_empty() {
            return None;
        }
        let mut text = self.text.clone();
        let anchor = text.position;
        text.rotation = finite_angle(text.rotation);
        let angle = normalize_degrees(text.rotation);
        let offset = match self.kind {
            LabelKind::SheetPin => {
                text.style.h_align = HAlign::Left;
                text.style.v_align = VAlign::Middle;
                length.saturating_add(mil(25.0))
            }
            // Resolving a port against the parent sheet changes its electrical scope,
            // while its authored flag and the caption inside it stay the same.
            LabelKind::Global | LabelKind::Hierarchical if self.shape != LabelShape::None => {
                text.style.h_align = HAlign::Center;
                text.style.v_align = VAlign::Middle;
                length / 2
            }
            LabelKind::Local if !self.shape.is_power() => return None,
            LabelKind::Hierarchical => return None,
            // A power port whose name is confined to its sheet is drawn as any other.
            LabelKind::Power | LabelKind::Local | LabelKind::Global | LabelKind::Directive => {
                text.rotation = 0.0;
                (text.style.h_align, text.style.v_align) = match (angle / 90.0).round() as i64 {
                    1 => (HAlign::Center, VAlign::Bottom),
                    2 => (HAlign::Right, VAlign::Middle),
                    3 => (HAlign::Center, VAlign::Top),
                    _ => (HAlign::Left, VAlign::Middle),
                };
                length
            }
        };
        text.position = (anchor + Point::new(offset, 0)).rotated(anchor, angle);
        if text.rotation != 0.0 && angle > 90.0 && angle <= 270.0 {
            text.rotation = angle - 180.0;
            if text.style.h_align == HAlign::Left {
                text.style.h_align = HAlign::Right;
            }
        }
        Some(text)
    }
}

/// A hierarchical sheet symbol.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct SheetSymbol {
    /// Top-left corner.
    pub position: Point,
    /// Width and height, extending right and down from `position`.
    pub size: Size,
    /// Sheet name.
    pub name: String,
    /// Child file name.
    pub file_name: String,
    /// Stable identifier from the source file, if any.
    pub uid: Option<String>,
    /// Reusable device or managed library sheet, drawn with a reuse watermark.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub device_sheet: bool,
    /// Sheet entries, as labels of kind [`LabelKind::SheetPin`].
    pub pins: Vec<NetLabel>,
    /// Outline stroke.
    pub stroke: Stroke,
    /// Fill.
    pub fill: Fill,
    /// The sheet name as placed on the page, when the source places it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub name_text: Option<Text>,
    /// The file name as placed on the page, when the source places it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub file_text: Option<Text>,
}

/// An embedded image.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchImage {
    /// Lower-left corner.
    pub min: Point,
    /// Upper-right corner.
    pub max: Point,
    /// MIME type such as `image/png`.
    pub mime: String,
    /// Image bytes. The serde form writes them as base64 text; JSON written before round 2
    /// has none and reads back with an empty `data`.
    #[cfg_attr(feature = "serde", serde(default, with = "crate::serde_util::bytes"))]
    pub data: Vec<u8>,
    /// Rotation of the image about the centre of `min`..`max`, degrees counter-clockwise
    /// (sheet frame, Y-up). `min`/`max` are the corners of the image *before* it is turned,
    /// so `max.x - min.x` is always the width of the picture's own top row; the image covers
    /// that rectangle turned by `rotation`. `0` (the default) is upright. KiCad 11 `(rotate a)`
    /// with KiCad's clockwise-on-screen angle negated.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "crate::serde_util::is_zero",
            with = "crate::serde_util::angle"
        )
    )]
    pub rotation: f64,
    /// Opacity in `[0, 1]`, `1` (the default) opaque (KiCad 11 `(opacity x)`). Consumers clamp
    /// it to `[0, 1]` and treat a non-finite value as `1`.
    #[cfg_attr(
        feature = "serde",
        serde(
            default = "crate::serde_util::one",
            skip_serializing_if = "crate::serde_util::is_one",
            with = "crate::serde_util::angle"
        )
    )]
    pub opacity: f64,
}

impl Default for SchImage {
    fn default() -> Self {
        Self {
            min: Point::ZERO,
            max: Point::ZERO,
            mime: String::new(),
            data: Vec::new(),
            rotation: 0.0,
            opacity: 1.0,
        }
    }
}

impl SchImage {
    /// The image's corners as drawn (`rotation` applied), counter-clockwise from the
    /// unrotated lower-left corner.
    pub fn corners(&self) -> [Point; 4] {
        let c = Point::new(
            self.min.x.midpoint(self.max.x),
            self.min.y.midpoint(self.max.y),
        );
        let pts = [
            self.min,
            Point::new(self.max.x, self.min.y),
            self.max,
            Point::new(self.min.x, self.max.y),
        ];
        if self.rotation == 0.0 || !self.rotation.is_finite() {
            pts
        } else {
            pts.map(|p| p.rotated(c, self.rotation))
        }
    }

    /// [`SchImage::opacity`] as drawn: clamped to `[0, 1]`, `1` when not finite.
    pub fn effective_opacity(&self) -> f64 {
        if self.opacity.is_finite() {
            self.opacity.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulation_fields_keep_quoted_pin_numbers_and_node_names() {
        let pairs = simulation_pairs(r#""1=2"  = "out \"A\""  ignore  "A B"=IN 3= 4 = VCC"#);
        let expected = [("1=2", "out \"A\""), ("A B", "IN"), ("3", ""), ("4", "VCC")];
        assert_eq!(pairs, expected.map(|(k, v)| (k.to_owned(), v.to_owned())));
    }

    #[test]
    fn compile_masks_cover_points_inside_their_region() {
        use crate::geometry::{Contour, mm};
        let area = |kind, a: Point, b: Point, collapsed| SchArea {
            kind,
            graphic: SchGraphic {
                shape: Shape::Rect {
                    min: a,
                    max: b,
                    corner_radius: 0,
                },
                stroke: Stroke::default(),
                fill: Fill::None,
            },
            region: Polygon::simple(Contour::rect(a, b)),
            parameters: BTreeMap::new(),
            collapsed,
        };
        let mut s = Sheet::default();
        s.areas.push(area(
            SchAreaKind::Blanket,
            Point::ZERO,
            Point::from_mm(10.0, 10.0),
            false,
        ));
        assert!(
            !s.masked(Point::from_mm(5.0, 5.0)),
            "a blanket masks nothing"
        );
        s.areas.push(area(
            SchAreaKind::CompileMask,
            Point::from_mm(20.0, 0.0),
            Point::from_mm(30.0, 10.0),
            true,
        ));
        // M4-3: Altium's collapsed state is "Collapsed and Disabled".
        assert!(
            !s.masked(Point::new(mm(25.0), mm(5.0))),
            "collapsed masks are disabled"
        );
        assert!(!s.masked(Point::from_mm(35.0, 5.0)));
        assert!(!s.masked(Point::from_mm(5.0, 5.0)));
    }

    fn sheet(name: &str, children: &[&str]) -> Sheet {
        Sheet {
            name: name.into(),
            file_name: format!("{name}.sch"),
            sheet_symbols: children
                .iter()
                .map(|c| SheetSymbol {
                    name: (*c).into(),
                    file_name: format!("{c}.sch"),
                    ..SheetSymbol::default()
                })
                .collect(),
            ..Sheet::default()
        }
    }

    fn paths(s: &Schematic) -> Vec<&str> {
        s.instances.iter().map(|i| i.path.as_str()).collect()
    }

    #[test]
    fn repeated_sheets_cannot_grow_the_hierarchy_without_bound() {
        let mut s = Schematic::default();
        for level in 0..20 {
            let next = (level + 1).to_string();
            s.sheets.push(sheet(&level.to_string(), &[&next, &next]));
        }
        assert!(s.try_build_instances().is_err());
        assert_eq!(s.instances.len(), s.sheets.len());
        assert!(
            s.instances
                .iter()
                .enumerate()
                .all(|(i, x)| { x.sheet == i && x.parent.is_none() && x.symbol.is_none() })
        );
        s.sheets.truncate(2);
        assert!(!s.expand_instances(10, 3, 100, true));
        assert!(!s.expand_instances(10, 100, 1, true));
        s.try_build_instances().unwrap();
        assert_eq!(s.instances.len(), 3);
    }

    #[test]
    fn a_sheet_placed_by_a_later_root_is_not_a_root() {
        let mut s = Schematic {
            sheets: vec![
                sheet("Top1", &[]),
                sheet("Child2", &[]),
                sheet("Top2", &["Child2"]),
            ],
            ..Schematic::default()
        };
        s.build_instances();
        assert_eq!(paths(&s), ["/", "/Top2", "/Top2/Child2"]);
        assert_eq!(s.instances.iter().filter(|i| i.sheet == 1).count(), 1);
    }

    #[test]
    fn a_sheet_reached_only_through_a_cycle_still_gets_an_instance() {
        let mut s = Schematic {
            sheets: vec![sheet("Root", &[]), sheet("A", &["B"]), sheet("B", &["A"])],
            ..Schematic::default()
        };
        s.build_instances();
        assert_eq!(paths(&s), ["/", "/A", "/A/B"]);
    }

    #[test]
    fn resolved_paths_do_not_substitute_other_directories_or_unnamed_sheets() {
        let mut root = sheet("Root", &["correct", "missing", "child", "unnamed"]);
        root.sheet_symbols[0].file_name = r"X\CHILD.sch".into();
        root.sheet_symbols[1].file_name = "z/child.sch".into();
        root.sheet_symbols[3].file_name.clear();
        let mut child = sheet("Child", &[]);
        child.file_name = "x/child.sch".into();
        let mut unknown = sheet("Unknown", &[]);
        unknown.file_name.clear();
        let mut s = Schematic {
            sheets: vec![root, child, unknown],
            ..Schematic::default()
        };
        s.try_build_instances_by_path().unwrap();
        assert_eq!(paths(&s), ["/", "/correct", "/Unknown"]);
    }

    #[test]
    fn bare_file_names_only_match_when_unambiguous() {
        let mut a = sheet("A", &[]);
        a.file_name = "x/child.sch".into();
        let mut b = sheet("B", &[]);
        b.file_name = "y/child.sch".into();
        let mut root = sheet("Root", &["child"]);
        root.sheet_symbols[0].file_name = "z/child.sch".into();
        let mut s = Schematic {
            sheets: vec![root, a, b],
            ..Schematic::default()
        };
        s.build_instances();
        // Neither A nor B is the root's child: both become roots of their own.
        assert_eq!(paths(&s), ["/", "/A", "/B"]);
        s.sheets.pop();
        s.build_instances();
        assert_eq!(paths(&s), ["/", "/child"]);
    }

    #[test]
    fn the_hierarchy_diagnostics_have_the_form_of_all_codes() {
        // PV-SCH-2.6, PV-CONV-9.4
        // Each sheet places the next one twice, from a root that the list does not name.
        let mut s = Schematic {
            sheets: (0..18)
                .map(|i| {
                    let next = format!("{}.kicad_sch", i + 1);
                    sheet(&format!("{i}.kicad_sch"), &[&next, &next])
                })
                .collect(),
            instances: vec![SheetInstance {
                sheet: 99,
                ..SheetInstance::default()
            }],
            ..Schematic::default()
        };
        let notes = s.ensure_instances(crate::SourceFormat::KiCad);
        let codes: Vec<_> = notes.iter().map(|n| n.code.as_str()).collect();
        assert_eq!(
            codes,
            [
                "model.schematic.invalid-instance",
                "model.schematic.instance-limit"
            ]
        );
        assert_eq!(s.try_build_instances(), Err(HierarchyTooLarge));
        assert_eq!(notes[1].message, HierarchyTooLarge.to_string());
    }

    #[test]
    fn pages_of_a_repeated_sheet_stay_out_of_the_title_block() {
        // PV-SCH-1.4
        let mut sheet = Sheet {
            name: "Channel".into(),
            ..Sheet::default()
        };
        sheet.title_block.insert("sheet_number".into(), "9".into());
        let shown = sheet.title_block.clone();
        sheet.set_instance_page("/a", "/Channel A".into(), Some("2".into()));
        sheet.set_instance_page("/b", "/Channel B".into(), None);
        assert_eq!(sheet.title_block, shown);
        assert_eq!(sheet.page_number_in("/a"), Some("2"));
        assert_eq!(sheet.page_number_in("/b"), Some("9"));
        assert_eq!(sheet.display_path_in("/b"), "/Channel B");
        assert_eq!(sheet.display_path_in("/c"), "Channel");
        // Designs saved earlier have them there.
        let mut old = Sheet::default();
        let fields = [("sheet_number:/a", "2"), ("sheet_path:/a", "/Channel A")];
        old.title_block
            .extend(fields.map(|(k, v)| (k.into(), v.into())));
        assert_eq!(old.page_number_in("/a"), Some("2"));
        assert_eq!(old.display_path_in("/a"), "/Channel A");
    }

    #[test]
    fn a_library_point_maps_to_the_sheet_and_back() {
        // PV-SCH-3.10
        let pin = Pin {
            position: Point::new(300, 100),
            direction: 30.0,
            length: 1000,
            ..Pin::default()
        };
        for rotation in [0.0, 90.0, 180.0, 270.0] {
            for (mirror_x, mirror_y) in [(false, false), (true, false), (false, true), (true, true)]
            {
                let symbol = SchSymbol {
                    position: Point::new(5000, -700),
                    rotation,
                    mirror_x,
                    mirror_y,
                    ..SchSymbol::default()
                };
                let placed = Pin {
                    position: symbol.local_to_sheet(pin.position),
                    direction: symbol.direction_to_sheet(pin.direction),
                    ..pin.clone()
                };
                assert_eq!(symbol.sheet_to_local(placed.position), pin.position);
                let back = symbol.direction_to_local(placed.direction);
                assert!((back - pin.direction).abs() < 1e-9);
                // The direction leads to where the inner end goes.
                let end = symbol.local_to_sheet(pin.body_end()) - placed.body_end();
                assert!(end.x.abs() <= 1 && end.y.abs() <= 1, "{end:?}");
            }
        }
    }

    #[test]
    fn field_roles_by_name() {
        for (name, role) in [
            ("Reference", FieldRole::Reference),
            ("DESIGNATOR", FieldRole::Reference),
            ("value", FieldRole::Value),
            ("Comment", FieldRole::Value),
            ("Footprint", FieldRole::Footprint),
            ("Datasheet", FieldRole::Datasheet),
            ("MPN", FieldRole::Other),
        ] {
            assert_eq!(FieldRole::from_name(name), role, "{name}");
        }
    }

    #[test]
    fn instances_show_their_own_unit() {
        let pin = |n: &str| Pin {
            number: n.into(),
            ..Pin::default()
        };
        let sym = SchSymbol {
            unit: 1,
            pins: vec![pin("1"), pin("2")],
            instance_units: [("/a".to_owned(), 2), ("/b".to_owned(), 3)].into(),
            other_units: vec![UnitBody {
                unit: 2,
                graphics: Vec::new(),
                pins: vec![pin("5"), pin("6"), pin("7")],
            }],
            ..SchSymbol::default()
        };
        assert_eq!(sym.unit_in("/"), 1);
        assert_eq!(sym.unit_in("/a"), 2);
        assert_eq!(sym.pins_in("/").len(), 2);
        assert_eq!(sym.pins_in("/a")[0].number, "5");
        // Unit 3 has no body: the drawn unit stands in.
        assert_eq!(sym.unit_in("/b"), 3);
        assert_eq!(sym.pins_in("/b")[0].number, "1");
        assert!(sym.graphics_in("/a").is_empty(), "unit 2 has no graphics");
    }

    /// KS16: a sheet instance can fit a part differently as drawn.
    #[test]
    fn instances_have_their_own_fitting_states() {
        let under_dnp = PartStates {
            dnp: true,
            exclude_from_bom: true,
            ..PartStates::default()
        };
        let sym = SchSymbol {
            exclude_from_board: true,
            instance_states: [("/dnp".to_owned(), under_dnp)].into(),
            ..SchSymbol::default()
        };
        assert_eq!(sym.states_in("/dnp"), under_dnp);
        assert_eq!(
            sym.states_in("/fitted"),
            PartStates {
                exclude_from_board: true,
                ..PartStates::default()
            }
        );
    }

    #[test]
    fn text_boxes_wrap_inside_their_margins() {
        let text = |rotation: f64| Text {
            rotation,
            ..Text::new("a b c", Point::ZERO)
        };
        let mut b = SchTextBox {
            min: Point::new(0, 0),
            max: Point::new(40_000, 10_000),
            margins: BoxMargins {
                left: 1_000,
                top: 2_000,
                right: 3_000,
                bottom: 4_000,
            },
            text: text(0.0),
            stroke: Stroke::default(),
            fill: Fill::None,
        };
        assert_eq!(b.wrap_width(), 36_000);
        b.text = text(90.0);
        assert_eq!(b.wrap_width(), 4_000);
        b.margins = BoxMargins::uniform(6_000);
        assert_eq!(b.wrap_width(), 0);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn images_and_directive_parameters_round_trip() {
        let mut sheet = Sheet::default();
        sheet.images.push(SchImage {
            min: Point::ZERO,
            max: Point::new(10, 10),
            mime: "image/png".into(),
            data: vec![0x89, b'P', b'N', b'G', 0, 255],
            ..SchImage::default()
        });
        sheet.labels.push(NetLabel {
            parameters: [("DifferentialPair".to_owned(), "True".to_owned())].into(),
            ..NetLabel::new(LabelKind::Directive, Text::new("DiffPair", Point::ZERO))
        });
        let json = serde_json::to_string(&sheet).unwrap();
        let back: Sheet = serde_json::from_str(&json).unwrap();
        assert_eq!(back, sheet);
        // Earlier versions wrote neither the bytes nor the parameters.
        let old = json
            .replace(r#","data":"iVBORwD/""#, "")
            .replace(r#","parameters":{"DifferentialPair":"True"}"#, "");
        assert_ne!(old, json);
        let back: Sheet = serde_json::from_str(&old).unwrap();
        assert!(back.images[0].data.is_empty() && back.labels[0].parameters.is_empty());
    }

    /// S5-7 / AS5-4 / AS6-1: image rotation and opacity and the net naming flags round-trip, are left
    /// out at their defaults and read back as defaults from older JSON.
    #[cfg(feature = "serde")]
    #[test]
    fn image_rotation_opacity_and_label_priority_round_trip() {
        let mut s = Schematic::default();
        let mut sheet = Sheet::default();
        sheet.images.push(SchImage {
            min: Point::new(-20, -10),
            max: Point::new(20, 10),
            mime: "image/png".into(),
            rotation: 90.0,
            opacity: 0.5,
            ..SchImage::default()
        });
        s.sheets.push(sheet);
        s.labels_name_nets_before_power = true;
        s.ports_name_nets = Some(false);
        s.higher_level_names_win = Some(true);
        s.net_rules = Some(NetRules::of(crate::SourceFormat::KiCad));
        let json = serde_json::to_string(&s).unwrap();
        let back: Schematic = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        let corners = back.sheets[0].images[0].corners();
        assert_eq!(corners[0], Point::new(10, -20), "{corners:?}");
        let plain = serde_json::to_string(&Schematic {
            sheets: vec![Sheet {
                images: vec![SchImage::default()],
                ..Sheet::default()
            }],
            ..Schematic::default()
        })
        .unwrap();
        for key in [
            "rotation",
            "opacity",
            "labels_name_nets_before_power",
            "ports_name_nets",
            "higher_level_names_win",
            "net_rules",
        ] {
            assert!(!plain.contains(key), "{plain}");
        }
        let back: Schematic = serde_json::from_str(&plain).unwrap();
        assert!(!back.labels_name_nets_before_power);
        assert_eq!(
            (back.ports_name_nets, back.higher_level_names_win),
            (None, None)
        );
        let img = &back.sheets[0].images[0];
        assert!(
            img.rotation.abs() < f64::EPSILON && (img.opacity - 1.0).abs() < f64::EPSILON,
            "{img:?}"
        );
    }

    /// PV-SCH-4.8: every pin of a stack names all its pads, a mapped pin its own, others none.
    #[test]
    fn a_pin_with_several_pads_names_them() {
        let pin = |number: &str, x| Pin {
            number: number.into(),
            position: Point::new(x, 0),
            ..Pin::default()
        };
        let mut sym = SchSymbol {
            pins: vec![
                pin("1", 0),
                pin("2", 0),
                pin("9", 1),
                pin("3", 5),
                pin("4", 6),
            ],
            ..SchSymbol::default()
        };
        sym.pins[0].stack = Some(Box::new(PinStack {
            items: vec!["1".into(), "2".into()],
            lowest: "1".into(),
            count: 2,
            ..PinStack::default()
        }));
        sym.pins[3].pad_numbers = vec!["5".into(), "7".into()];
        let labels: Vec<_> = (0..6).map(|i| sym.pads_label("/", i)).collect();
        let labels: Vec<_> = labels.iter().map(Option::as_deref).collect();
        let pads = Some("1, 2");
        assert_eq!(labels, [pads, pads, None, Some("5, 7"), None, None]);
    }

    /// PV-SCH-4.10: separate pins in one place are a stack, whichever of them is asked for.
    #[test]
    fn pins_in_one_place_are_a_stack() {
        let pin = |number: &str, hidden| Pin {
            number: number.into(),
            name: "GND".into(),
            hidden,
            ..Pin::default()
        };
        let label = |pins: &[Pin], at| {
            let pins = pins.to_vec();
            let sym = SchSymbol {
                pins,
                ..SchSymbol::default()
            };
            sym.pads_label("/", at)
        };
        let mut pins = ["B12", "A1", "10", "2", "A12", "11", "12", "B1", "1"].map(|n| pin(n, true));
        pins[3].hidden = false;
        for at in 0..pins.len() {
            let list = label(&pins, at);
            assert_eq!(list.as_deref(), Some("1, 2, 10-12, A1, A12, B1, B12"));
        }
        // Figures with zeros in front are no range, and a number that two pins have counts once.
        let zeros = ["01", "02", "03", "03"].map(|n| pin(n, false));
        assert_eq!(label(&zeros, 0).as_deref(), Some("01, 02, 03"));
        assert_eq!(label(&zeros[2..], 0), None);

        // A hidden supply pin with another name is on the net of that name, not on this one.
        let mut supply = [pin("1", false), pin("2", true), pin("3", true)];
        supply[2].name = "VCC".into();
        supply[2].electrical = PinElectrical::PowerIn;
        assert_eq!(label(&supply, 0).as_deref(), Some("1, 2"));
        assert_eq!(label(&supply, 2), None);
        // Pins that are all hidden are shown nowhere.
        assert_eq!(label(&supply[1..], 0), None);
    }

    #[test]
    #[cfg(feature = "serde")]
    fn older_sheets_keep_identity_mapping_and_no_harness_contacts() {
        let mut sheet = Sheet::default();
        sheet.symbols.push(SchSymbol {
            pins: vec![Pin {
                number: "4".into(),
                ..Pin::default()
            }],
            ..SchSymbol::default()
        });
        let json = serde_json::to_string(&sheet).unwrap();
        assert!(
            !json.contains("pad_numbers")
                && !json.contains("stack")
                && !json.contains("harness_connectors")
        );
        let mut back: Sheet = serde_json::from_str(&json).unwrap();
        assert_eq!(back.symbols[0].pins[0].pad_numbers(), ["4"]);
        back.symbols[0].pins[0].pad_numbers = vec!["5".into(), "7".into()];
        back.harness_connectors.push(HarnessConnector {
            position: Point::ZERO,
            harness_type: "Pair".into(),
            entries: vec![HarnessEntry {
                position: Point::ZERO,
                name: "A".into(),
            }],
        });
        assert_eq!(
            serde_json::from_str::<Sheet>(&serde_json::to_string(&back).unwrap()).unwrap(),
            back
        );
    }
}
