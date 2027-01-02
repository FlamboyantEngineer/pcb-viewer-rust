//! Changes in the text of a STEP file, statement by statement. What a change does not touch keeps
//! every byte.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::ops::Range;

use super::parts::statements;
use crate::loaders::ModelError;

/// Reserve the remaining ids for relationships and products that the assembly adds.
pub(crate) const HIGHEST: u64 = u64::MAX / 2;

/// What becomes of a name in a statement.
pub(crate) enum Name {
    Keep,
    /// It names these instead; several only where a list stands.
    Be(Vec<u64>),
    /// It leaves the list it stands in.
    Drop,
}

/// The records that give an item its look.
const STYLES: [&str; 3] = [
    "STYLED_ITEM",
    "OVER_RIDING_STYLED_ITEM",
    "CONTEXT_DEPENDENT_OVER_RIDING_STYLED_ITEM",
];

/// Other records that say something about one entity without being part of it, and end with it.
const REMARKS: [&str; 3] = [
    "GEOMETRIC_ITEM_SPECIFIC_USAGE",
    "ITEM_IDENTIFIED_REPRESENTATION_USAGE",
    "DRAUGHTING_MODEL_ITEM_ASSOCIATION",
];

/// Lists of things that can lose one of them, and end when they are empty.
const LISTS: [&str; 5] = [
    "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION",
    "PRESENTATION_LAYER_ASSIGNMENT",
    "INVISIBILITY",
    "CONTEXT_DEPENDENT_INVISIBILITY",
    "DRAUGHTING_MODEL",
];

/// A STEP file with changes that are not written yet.
pub(crate) struct Draft<'a> {
    text: &'a str,
    spans: BTreeMap<u64, Range<usize>>,
    end: usize,
    /// Statements with another text than in the file, new ones included.
    changed: BTreeMap<u64, String>,
    dead: BTreeSet<u64>,
    /// The entities that name each one, by the text as it is now.
    users: HashMap<u64, BTreeSet<u64>>,
    next: u64,
    /// Remarks other than styles that ended with what they were about.
    pub(crate) lost: Vec<(u64, String)>,
    /// How many statements were written.
    #[cfg(test)]
    writes: usize,
}

impl<'a> Draft<'a> {
    /// `None` for a file without a data section, or that gives two entities one id.
    pub(crate) fn new(text: &'a str) -> Option<Self> {
        let found = statements(text)?;
        let count = found.spans.len();
        let spans: BTreeMap<u64, Range<usize>> = found.spans.into_iter().collect();
        if spans.len() != count {
            return None;
        }
        let next = spans.keys().next_back()?.checked_add(1)?;
        // Ids to spare, more than any edit can use.
        next.checked_add(u64::from(u32::MAX))?;
        let mut users: HashMap<u64, BTreeSet<u64>> = HashMap::new();
        for (&id, span) in &spans {
            for (_, used) in names(&text[span.clone()]).into_iter().skip(1) {
                users.entry(used).or_default().insert(id);
            }
        }
        Some(Self {
            text,
            spans,
            end: found.end,
            changed: BTreeMap::new(),
            dead: BTreeSet::new(),
            users,
            next,
            lost: Vec::new(),
            #[cfg(test)]
            writes: 0,
        })
    }

    /// The text of an entity, from `#` to `;`. Empty for one that is not there.
    pub(crate) fn statement(&self, id: u64) -> &str {
        if self.dead.contains(&id) {
            return "";
        }
        match (self.changed.get(&id), self.spans.get(&id)) {
            (Some(text), _) => text,
            (None, Some(span)) => &self.text[span.clone()],
            (None, None) => "",
        }
    }

    /// The name of an entity's record; empty for a complex one.
    pub(crate) fn kind(&self, id: u64) -> String {
        kind_of(self.statement(id)).to_owned()
    }

    fn uses(&self, id: u64) -> Vec<u64> {
        let named = names(self.statement(id)).into_iter().skip(1);
        named.map(|(_, id)| id).collect()
    }

    /// The entities that one names, in the order of its text.
    pub(super) fn names_in(&self, id: u64) -> Vec<u64> {
        self.uses(id)
    }

    /// The entities that name one.
    pub(crate) fn users(&self, id: u64) -> Vec<u64> {
        self.users
            .get(&id)
            .map_or_else(Vec::new, |u| u.iter().copied().collect())
    }

    /// Adds an entity, given without its id.
    pub(crate) fn add(&mut self, entity: &str) -> u64 {
        let id = self.next;
        self.next += 1;
        self.set(id, format!("#{id}={entity};"));
        id
    }

    /// Gives an entity another text, from `#` to `;`.
    pub(crate) fn set(&mut self, id: u64, text: String) {
        #[cfg(test)]
        {
            self.writes += 1;
        }
        for used in self.uses(id) {
            if let Some(users) = self.users.get_mut(&used) {
                users.remove(&id);
            }
        }
        for (_, used) in names(&text).into_iter().skip(1) {
            self.users.entry(used).or_default().insert(id);
        }
        self.changed.insert(id, text);
    }

    /// Changes the names in a statement.
    pub(crate) fn rename(&mut self, id: u64, to: impl FnMut(u64) -> Name) {
        let text = renamed(self.statement(id), to);
        self.set(id, text);
    }

    /// Changes the record name of an entity that is not a complex one.
    pub(crate) fn become_a(&mut self, id: u64, kind: &str) {
        let text = self.statement(id);
        let old = kind_of(text);
        if !old.is_empty() {
            let text = text.replacen(old, kind, 1);
            self.set(id, text);
        }
    }

    /// Adds an entity like another, with other names in it.
    pub(crate) fn copy(&mut self, id: u64, to: impl FnMut(u64) -> Name) -> u64 {
        let text = renamed(self.statement(id), to);
        self.add(entity_of(&text))
    }

    /// What a style is for, and the style that it goes over, if it has one.
    fn styled(&self, style: u64) -> [Option<u64>; 2] {
        // The styles themselves and the contexts stand in lists.
        let mut outer = outer_names(self.statement(style)).into_iter();
        [outer.next(), outer.next()]
    }

    /// The one entity that a style or a remark is about; `None` for all else.
    pub(crate) fn subject(&self, id: u64) -> Option<u64> {
        let text = self.statement(id);
        match kind_of(text) {
            kind if STYLES.contains(&kind) => self.styled(id)[0],
            kind if REMARKS.contains(&kind) => last_name(text),
            _ => None,
        }
    }

    /// The styles that an entity has in every context: those that go over others where there are
    /// some.
    pub(crate) fn styles_of(&self, item: u64) -> Vec<u64> {
        let of_kind = |kind: &str| -> Vec<u64> {
            let mut users = self.users(item);
            users.retain(|u| kind_of(self.statement(*u)) == kind && self.subject(*u) == Some(item));
            users
        };
        let over = of_kind("OVER_RIDING_STYLED_ITEM");
        if over.is_empty() {
            of_kind("STYLED_ITEM")
        } else {
            over
        }
    }

    /// A style as an entity that goes over no other one, with other names in it.
    pub(crate) fn plain_style(&self, style: u64, mut to: impl FnMut(u64) -> Name) -> String {
        let [_, base] = self.styled(style);
        let text = renamed(self.statement(style), |n| {
            if Some(n) == base { Name::Drop } else { to(n) }
        });
        let plain = entity_of(&text).replacen(kind_of(&text), "STYLED_ITEM", 1);
        ascii(&plain).into_owned()
    }

    /// Whether `user` says something about `id`, rather than being made of it.
    fn only_mentions(&self, user: u64, id: u64) -> bool {
        let text = self.statement(user);
        match kind_of(text) {
            "PRESENTATION_LAYER_ASSIGNMENT" | "INVISIBILITY" => true,
            kind if STYLES.contains(&kind) => self.styled(user).contains(&Some(id)),
            // The context of a list stands at its end.
            kind if LISTS.contains(&kind) => last_name(text) != Some(id),
            _ => self.subject(user) == Some(id),
        }
    }

    /// Removes entities, what is said about them, and what only they used. Fails with an entity that
    /// still needs one of them.
    pub(crate) fn remove(&mut self, roots: &BTreeSet<u64>) -> Result<(), u64> {
        let mut open: Vec<u64> = roots.iter().copied().collect();
        let mut gone = Vec::new();
        // What each list loses. A list can be long, so that it is written once for all of it.
        let mut shorter: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
        while !open.is_empty() || !shorter.is_empty() {
            let Some(id) = open.pop() else {
                for (list, items) in std::mem::take(&mut shorter) {
                    let is_item = |n| items.contains(&n);
                    self.rename(list, |n| if is_item(n) { Name::Drop } else { Name::Keep });
                    if has_empty_list(self.statement(list)) {
                        open.push(list);
                    }
                }
                continue;
            };
            if self.statement(id).is_empty() {
                continue;
            }
            let users = self.users(id);
            let needed =
                (users.iter()).find(|u| !self.only_mentions(**u, id) && !roots.contains(u));
            if let Some(user) = needed {
                if roots.contains(&id) {
                    return Err(*user);
                }
                continue;
            }
            for user in users {
                let kind = self.kind(user);
                if LISTS.contains(&kind.as_str()) {
                    shorter.entry(user).or_default().insert(id);
                } else if kind == "OVER_RIDING_STYLED_ITEM" && self.subject(user) != Some(id) {
                    // The item keeps its look without the style that this one went over.
                    let plain = self.plain_style(user, |_| Name::Keep);
                    self.set(user, format!("#{user}={plain};"));
                } else if self.only_mentions(user, id) {
                    if !STYLES.contains(&kind.as_str()) {
                        self.lost.push((user, kind));
                    }
                    open.push(user);
                }
            }
            let used = self.uses(id);
            for used in &used {
                if let Some(users) = self.users.get_mut(used) {
                    users.remove(&id);
                }
            }
            self.dead.insert(id);
            gone.push(id);
            // A style can be used by one that goes over it, and stays as long as its own item.
            let is_unused = |id: &u64| self.subject(*id).is_none_or(|of| self.dead.contains(&of));
            open.extend(used.into_iter().filter(is_unused));
        }
        // What is said about a part can itself be needed.
        let needed = |id: &u64| self.users.get(id)?.first().copied();
        gone.iter().find_map(needed).map_or(Ok(()), Err)
    }

    /// The entities that some name, directly or not, themselves included. What `known` has is not
    /// followed.
    pub(crate) fn closure(&self, roots: &[u64], known: &HashMap<u64, u64>) -> BTreeSet<u64> {
        let mut out = BTreeSet::new();
        let mut open = roots.to_vec();
        while let Some(id) = open.pop() {
            let is_new = !known.contains_key(&id) && !self.statement(id).is_empty();
            if is_new && out.insert(id) {
                open.extend(self.uses(id));
            }
        }
        out
    }

    /// Adds entities of another file, in ASCII whatever that is written in. Those that `known` has stand for entities of this one and
    /// are not in `ids`. Gives the new id of each.
    pub(crate) fn import(
        &mut self,
        from: &Draft,
        ids: &BTreeSet<u64>,
        known: &HashMap<u64, u64>,
    ) -> HashMap<u64, u64> {
        let mut to = known.clone();
        for id in ids {
            to.insert(*id, self.next);
            self.next += 1;
        }
        for id in ids {
            let text = renamed(from.statement(*id), |n| {
                to.get(&n).map_or(Name::Keep, |n| Name::Be(vec![*n]))
            });
            let new = to[id];
            self.set(new, format!("#{new}={};", ascii(entity_of(&text))));
        }
        to
    }

    /// The text with the changes.
    pub(crate) fn finish(&self) -> String {
        let mut out = String::with_capacity(self.text.len());
        let mut from = 0;
        let mut places: Vec<(&u64, &Range<usize>)> = self.spans.iter().collect();
        places.sort_by_key(|(_, span)| span.start);
        for (id, span) in places {
            let dead = self.dead.contains(id);
            let changed = self.changed.get(id);
            if !dead && changed.is_none() {
                continue;
            }
            out.push_str(&self.text[from..span.start]);
            from = span.end;
            if dead {
                let rest = &self.text[from..];
                let line = rest
                    .strip_prefix("\r\n")
                    .or_else(|| rest.strip_prefix('\n'));
                from += rest.len() - line.map_or(rest.len(), str::len);
            } else if let Some(text) = changed {
                out.push_str(text);
            }
        }
        out.push_str(&self.text[from..self.end]);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        for (id, text) in &self.changed {
            if !self.spans.contains_key(id) && !self.dead.contains(id) {
                let _ = writeln!(out, "{text}");
            }
        }
        out.push_str(&self.text[self.end..]);
        out
    }
}

/// The entities of a file that is taken into another one as it is.
pub(crate) struct Found<'a> {
    text: &'a str,
    pub(super) head: &'a str,
    pub(super) schema: Option<super::exchange::Schema>,
    spans: Vec<(u64, Range<usize>)>,
}

impl<'a> Found<'a> {
    /// `None` for a file without a data section, or that gives two entities one id.
    pub(crate) fn read(text: &'a str) -> Option<Self> {
        let mut spans = statements(text)?.spans;
        let head = &text[..spans.first()?.1.start];
        let schema = super::exchange::schema(head);
        spans.sort_unstable_by_key(|(id, _)| *id);
        let is_double = spans.array_windows::<2>().any(|[a, b]| a.0 == b.0);
        (!is_double).then_some(Self {
            text,
            head,
            schema,
            spans,
        })
    }

    fn statement(&self, id: u64) -> &'a str {
        let at = self.spans.binary_search_by_key(&id, |(id, _)| *id);
        at.map_or("", |at| &self.text[self.spans[at].1.clone()])
    }

    /// The newer schema, if it must be carried through to a containing file.
    pub(crate) fn ap242_schema(&self) -> Option<&'a str> {
        let schema = self.schema.as_ref()?;
        schema.is_ap242.then(|| &self.head[schema.span.clone()])
    }

    /// What says that one of these shapes is that of a product.
    pub(crate) fn definitions_of(&self, shapes: &[u64]) -> BTreeSet<u64> {
        let shapes: BTreeSet<u64> = shapes.iter().copied().collect();
        let is_one = |statement: &str| {
            kind_of(statement) == "SHAPE_DEFINITION_REPRESENTATION"
                && matches!(outer_names(statement)[..], [_, shape] if shapes.contains(&shape))
        };
        let found = self.all().filter(|(_, statement)| is_one(statement));
        found.map(|(id, _)| id).collect()
    }

    /// Check the whole range before shifting any of the ids.
    pub(crate) fn shifted_end(&self, shift: u64) -> Result<u64, ModelError> {
        let last = self.spans.last().map_or(0, |(id, _)| *id);
        shift
            .checked_add(last)
            .filter(|end| *end <= HIGHEST)
            .ok_or(ModelError::TooLarge("ids"))
    }

    fn all(&self) -> impl Iterator<Item = (u64, &'a str)> {
        let text = self.text;
        self.spans
            .iter()
            .map(move |(id, span)| (*id, &text[span.clone()]))
    }

    /// The products that are in no other one, each by its definition, with its shapes. Some programs give each body
    /// of a product a shape of its own.
    pub(crate) fn products(&self) -> Vec<(Option<u64>, Vec<u64>)> {
        let mut inner = BTreeSet::new();
        let mut shapes: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for (_, statement) in self.all() {
            let named = || outer_names(statement);
            match kind_of(statement) {
                "NEXT_ASSEMBLY_USAGE_OCCURRENCE" => inner.extend(named().get(1).copied()),
                "SHAPE_DEFINITION_REPRESENTATION" => {
                    let [of, shape] = named()[..] else { continue };
                    let of = self.statement(of);
                    let definition =
                        last_name(of).filter(|_| kind_of(of) == "PRODUCT_DEFINITION_SHAPE");
                    // That of a use of a product, or of a detail of a shape, is none of its own.
                    let is_product = |id: &u64| {
                        let kind = kind_of(self.statement(*id));
                        kind.starts_with("PRODUCT_DEFINITION") && kind != "PRODUCT_DEFINITION_SHAPE"
                    };
                    if let Some(definition) = definition.filter(is_product)
                        && !self.statement(shape).is_empty()
                    {
                        shapes.entry(definition).or_default().push(shape);
                    }
                }
                _ => {}
            }
        }
        let outer = shapes.into_iter().filter(|(id, _)| !inner.contains(id));
        outer.map(|(id, own)| (Some(id), own)).collect()
    }

    /// The representations with bodies or surfaces.
    pub(crate) fn shapes(&self) -> impl Iterator<Item = u64> {
        let is_shape = |statement: &str| {
            matches!(
                kind_of(statement),
                "ADVANCED_BREP_SHAPE_REPRESENTATION"
                    | "MANIFOLD_SURFACE_SHAPE_REPRESENTATION"
                    | "FACETED_BREP_SHAPE_REPRESENTATION"
                    | "TESSELLATED_SHAPE_REPRESENTATION"
                    | "TESSELLATED_SHAPE_REPRESENTATION_WITH_ACCURACY_PARAMETERS"
            )
        };
        let shapes = self.all().filter(move |(_, statement)| is_shape(statement));
        shapes.map(|(id, _)| id)
    }

    /// The entities with `shift` added to every id, without the id in front, in ASCII.
    pub(crate) fn shifted(&self, shift: u64) -> impl Iterator<Item = (u64, String)> {
        self.all().map(move |(id, statement)| {
            let moved = renamed(statement, |n| Name::Be(vec![n.saturating_add(shift)]));
            (id + shift, ascii(entity_of(&moved)).into_owned())
        })
    }
}

/// The name of the record in a statement, empty for a complex entity.
fn kind_of(statement: &str) -> &str {
    let entity = statement
        .split_once('=')
        .map_or("", |(_, e)| e)
        .trim_start();
    entity
        .split(['(', ' ', '\n', '\r', '\t'])
        .next()
        .unwrap_or("")
}

/// A statement without its name and end.
fn entity_of(statement: &str) -> &str {
    let entity = statement.split_once('=').map_or("", |(_, e)| e);
    entity.trim().trim_end_matches(';')
}

/// The last entity that a statement names.
pub(crate) fn last_name(statement: &str) -> Option<u64> {
    let at = statement.rfind('#')? + 1;
    let digits = statement[at..].bytes().take_while(u8::is_ascii_digit);
    statement[at..at + digits.count()].parse().ok()
}

/// The entities that the record of a statement names itself, not in a list or another record.
fn outer_names(statement: &str) -> Vec<u64> {
    let mut depth = 0;
    let mut from = 0;
    let mut quoted = false;
    let mut out = Vec::new();
    for (at, id) in names(statement) {
        for b in statement[from..at.start].bytes() {
            match b {
                b'\'' => quoted = !quoted,
                b'(' if !quoted => depth += 1,
                b')' if !quoted => depth -= 1,
                _ => {}
            }
        }
        from = at.end;
        if depth == 1 {
            out.push(id);
        }
    }
    out
}

/// The entity names in a statement and where they stand, outside strings and comments; the first is
/// its own.
fn names(statement: &str) -> Vec<(Range<usize>, u64)> {
    let bytes = statement.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\'' | b'"' => {
                let end = bytes[i + 1..].iter().position(|c| *c == b);
                i += end.map_or(bytes.len(), |e| e + 2);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = statement[i + 2..].find("*/");
                i += end.map_or(bytes.len(), |e| e + 4);
            }
            b'#' => {
                let digits = bytes[i + 1..].iter().take_while(|c| c.is_ascii_digit());
                let end = i + 1 + digits.count();
                if let Ok(id) = statement[i + 1..end].parse() {
                    out.push((i..end, id));
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    out
}

fn renamed(statement: &str, mut to: impl FnMut(u64) -> Name) -> String {
    let mut out = String::with_capacity(statement.len());
    let mut from = 0;
    for (span, id) in names(statement).into_iter().skip(1) {
        match to(id) {
            Name::Keep => {}
            Name::Be(ids) if !ids.is_empty() => {
                out.push_str(&statement[from..span.start]);
                let ids: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
                out.push_str(&ids.join(","));
                from = span.end;
            }
            Name::Drop | Name::Be(_) => {
                out.push_str(&statement[from..span.start]);
                from = span.end;
                let rest = statement[from..].trim_start();
                if let Some(after) = rest.strip_prefix(',') {
                    from = statement.len() - after.len();
                } else {
                    let kept = out.trim_end();
                    let kept = kept.strip_suffix(',').unwrap_or(kept).len();
                    out.truncate(kept);
                }
            }
        }
    }
    out.push_str(&statement[from..]);
    out
}

fn has_empty_list(statement: &str) -> bool {
    let mut open = false;
    let mut quoted = false;
    for c in statement.chars() {
        match c {
            '\'' => {
                quoted = !quoted;
                open = false;
            }
            _ if quoted || c.is_whitespace() => {}
            ')' if open => return true,
            _ => open = c == '(',
        }
    }
    false
}

/// A character of a string by its number, as any reader knows it.
fn escape(c: char, out: &mut String) {
    out.push_str("\\X2\\");
    for unit in c.encode_utf16(&mut [0; 2]) {
        let _ = write!(out, "{unit:04X}");
    }
    out.push_str("\\X0\\");
}

/// Statements without the characters that an old alphabet does not have.
fn ascii(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            escape(c, &mut out);
        }
    }
    Cow::Owned(out)
}

/// A text as STEP writes one, without its quotes.
pub(crate) fn string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            _ => escape(c, &mut out),
        }
    }
    out
}

/// A number as STEP writes one: with a decimal point, and a capital exponent.
pub(crate) fn real(v: f64) -> String {
    // `-0.0` and what rounding leaves of a zero read better as zero.
    exact(if v.abs() < 1e-15 { 0.0 } else { v })
}

/// [`real`] with every digit, such as for a knot or a weight.
pub(crate) fn exact(v: f64) -> String {
    let text = format!("{v:?}");
    match text.split_once('e') {
        Some((digits, exponent)) if digits.contains('.') => format!("{digits}E{exponent}"),
        Some((digits, exponent)) => format!("{digits}.E{exponent}"),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(data: &str) -> String {
        format!("ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n{data}ENDSEC;\nEND-ISO-10303-21;\n")
    }

    /// PV-REPAIR-3.3
    #[test]
    fn names_in_strings_and_comments_are_left_alone() {
        let text = "#7 = A('#1, it''s #2', /* #3 */ (#4, #5), \"0F\", #4);";
        let ids: Vec<u64> = names(text).into_iter().map(|(_, id)| id).collect();
        assert_eq!(ids, [7, 4, 5, 4]);
        let to = |n| {
            if n == 4 {
                Name::Be(vec![40, 41])
            } else {
                Name::Drop
            }
        };
        assert_eq!(
            renamed(text, to),
            "#7 = A('#1, it''s #2', /* #3 */ (#40,#41), \"0F\", #40,#41);"
        );
        assert_eq!(
            renamed("#1=L((#2,#3));", |n| if n == 2 {
                Name::Drop
            } else {
                Name::Keep
            }),
            "#1=L((#3));"
        );
    }

    /// PV-REPAIR-3.3
    #[test]
    fn removing_takes_what_nothing_else_uses_and_what_was_said_about_it() {
        let text = file(
            "#1=P('a');\n#2=P('b');\n#3=FACE((#1,#2));\n#4=FACE((#2));\n#5=C('red');\n\
             #6=STYLED_ITEM('',(#5),#3);\n#7=STYLED_ITEM('',(#5),#4);\n\
             #8=DRAUGHTING_MODEL('',(#6,#7),#9);\n#9=CONTEXT();\n",
        );
        let mut draft = Draft::new(&text).expect("a file");
        draft.remove(&[3].into()).expect("nothing needs #3");
        let out = draft.finish();
        assert_eq!(
            out,
            file(
                "#2=P('b');\n#4=FACE((#2));\n#5=C('red');\n#7=STYLED_ITEM('',(#5),#4);\n\
                 #8=DRAUGHTING_MODEL('',(#7),#9);\n#9=CONTEXT();\n"
            )
        );
        // The last styled item takes the list with it.
        let mut draft = Draft::new(&out).expect("a file");
        draft.remove(&[4].into()).expect("nothing needs #4");
        assert_eq!(draft.finish(), file(""));
        let mut draft = Draft::new(&out).expect("a file");
        assert_eq!(draft.remove(&[2].into()), Err(4));
    }

    /// PV-REPAIR-3.3
    #[test]
    fn a_colour_goes_with_what_it_is_for_and_not_with_what_goes_over_it() {
        let text = file(
            "#1=C('red');\n#2=C('blue');\n#3=FACE();\n#4=FACE();\n#5=BODY((#3,#4));\n\
             #6=STYLED_ITEM('',(#1),#5);\n#7=OVER_RIDING_STYLED_ITEM('',(#2),#3,#6);\n\
             #8=INVISIBILITY((#6));\n#9=DRAUGHTING_MODEL('',(#6,#7),#10);\n#10=CONTEXT();\n",
        );
        // The face goes, and with it only its own.
        let mut draft = Draft::new(&text).expect("a file");
        draft.rename(5, |n| if n == 3 { Name::Drop } else { Name::Keep });
        draft.remove(&[3].into()).expect("nothing needs #3");
        assert_eq!(
            draft.finish(),
            file(
                "#1=C('red');\n#4=FACE();\n#5=BODY((#4));\n#6=STYLED_ITEM('',(#1),#5);\n\
                 #8=INVISIBILITY((#6));\n#9=DRAUGHTING_MODEL('',(#6),#10);\n#10=CONTEXT();\n"
            )
        );
        // The body goes and a face stays, in its own colour.
        let with_user = text.replace("ENDSEC;\nEND-", "#11=SHELL((#3));\nENDSEC;\nEND-");
        let mut draft = Draft::new(&with_user).expect("a file");
        draft.remove(&[5].into()).expect("nothing needs #5");
        assert_eq!(
            draft.finish(),
            file(
                "#2=C('blue');\n#3=FACE();\n#7=STYLED_ITEM('',(#2),#3);\n\
                 #9=DRAUGHTING_MODEL('',(#7),#10);\n#10=CONTEXT();\n#11=SHELL((#3));\n"
            )
        );
        // What needs the colour stops the edit.
        let with_user = text.replace("ENDSEC;\nEND-", "#11=CALLOUT((#6));\nENDSEC;\nEND-");
        let mut draft = Draft::new(&with_user).expect("a file");
        assert_eq!(draft.remove(&[5].into()), Err(6));
    }

    /// PV-REPAIR-3.3
    #[test]
    fn a_long_list_is_written_once_whatever_it_loses() {
        let count = 2000;
        let mut data = String::from("#1=CONTEXT();\n");
        let ids = |from: u64| -> Vec<u64> { (0..count).map(|i| from + 2 * i).collect() };
        for id in ids(10) {
            let _ = write!(
                data,
                "#{id}=BODY();\n#{}=STYLED_ITEM('',(),#{id});\n",
                id + 1
            );
        }
        let list = |ids: &[u64]| {
            let ids: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
            ids.join(",")
        };
        let styles = list(&ids(11));
        let text = file(&format!("{data}#2=DRAUGHTING_MODEL('',({styles}),#1);\n"));
        let mut draft = Draft::new(&text).expect("a file");
        let gone: BTreeSet<u64> = ids(10).into_iter().skip(1).collect();
        draft.remove(&gone).expect("nothing needs them");
        assert_eq!(draft.writes, 1);
        assert_eq!(
            draft.finish(),
            file(
                "#1=CONTEXT();\n#10=BODY();\n#11=STYLED_ITEM('',(),#10);\n\
                 #2=DRAUGHTING_MODEL('',(#11),#1);\n"
            )
        );
    }

    /// PV-REPAIR-3.3
    #[test]
    fn two_entities_with_one_id_cannot_be_edited() {
        assert!(Draft::new(&file("#1=P();\n#1=P();\n")).is_none());
    }

    #[test]
    fn numbers_have_a_point_and_a_capital_exponent() {
        for (v, want) in [
            (1.0, "1.0"),
            (-0.0, "0.0"),
            (1e-7, "1.E-7"),
            (1.25e-9, "1.25E-9"),
            (12.5, "12.5"),
        ] {
            assert_eq!(real(v), want);
            assert!((want.parse::<f64>().expect("a number") - v).abs() < 1e-20);
        }
    }
}
