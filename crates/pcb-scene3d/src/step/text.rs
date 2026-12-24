//! Changes in the text of a STEP file, statement by statement. What a change does not touch keeps
//! every byte.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::ops::Range;

use super::parts::statements;

/// What becomes of a name in a statement.
pub(crate) enum Name {
    Keep,
    /// It names these instead; several only where a list stands.
    Be(Vec<u64>),
    /// It leaves the list it stands in.
    Drop,
}

/// Records that say something about others without being part of them, and end with what they are
/// about.
const REMARKS: [&str; 5] = [
    "STYLED_ITEM",
    "OVER_RIDING_STYLED_ITEM",
    "GEOMETRIC_ITEM_SPECIFIC_USAGE",
    "ITEM_IDENTIFIED_REPRESENTATION_USAGE",
    "DRAUGHTING_MODEL_ITEM_ASSOCIATION",
];

/// Lists of things that can lose one of them, and end when they are empty.
const LISTS: [&str; 3] = [
    "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION",
    "PRESENTATION_LAYER_ASSIGNMENT",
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
        let entity = text.split_once('=').map_or("", |(_, e)| e);
        let entity = entity.trim().trim_end_matches(';').to_owned();
        self.add(&entity)
    }

    /// Whether `user` says something about `id`, rather than being made of it.
    fn only_mentions(&self, user: u64, id: u64) -> bool {
        let kind = self.kind(user);
        let used = self.uses(user);
        // What a remark is about stands at its end, after the styles; the context of a list does.
        let about = match kind.as_str() {
            "PRESENTATION_LAYER_ASSIGNMENT" => &used[..],
            "OVER_RIDING_STYLED_ITEM" => &used[used.len().saturating_sub(2)..],
            kind if REMARKS.contains(&kind) => &used[used.len().saturating_sub(1)..],
            kind if LISTS.contains(&kind) => &used[..used.len().saturating_sub(1)],
            _ => return false,
        };
        about.contains(&id)
    }

    /// Removes entities, what is said about them, and what only they used. Fails with an entity that
    /// still needs one of them.
    pub(crate) fn remove(&mut self, roots: &[u64]) -> Result<(), u64> {
        let mut open: Vec<(u64, bool)> = roots.iter().map(|id| (*id, true)).collect();
        while let Some((id, asked)) = open.pop() {
            if self.dead.contains(&id) || self.statement(id).is_empty() {
                continue;
            }
            let users = self.users(id);
            let needed =
                (users.iter()).find(|u| !self.only_mentions(**u, id) && !roots.contains(u));
            match (needed, asked) {
                (Some(user), true) => return Err(*user),
                (Some(_), false) => continue,
                (None, _) => {}
            }
            for user in users {
                let kind = self.kind(user);
                if LISTS.contains(&kind.as_str()) {
                    self.rename(user, |n| if n == id { Name::Drop } else { Name::Keep });
                    if has_empty_list(self.statement(user)) {
                        open.push((user, false));
                    }
                } else if REMARKS.contains(&kind.as_str()) {
                    if !kind.ends_with("STYLED_ITEM") {
                        self.lost.push((user, kind));
                    }
                    open.push((user, false));
                }
            }
            let used = self.uses(id);
            for used in &used {
                if let Some(users) = self.users.get_mut(used) {
                    users.remove(&id);
                }
            }
            self.dead.insert(id);
            open.extend(used.into_iter().map(|id| (id, false)));
        }
        Ok(())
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

    /// Adds entities of another file. Those that `known` has stand for entities of this one and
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
            let entity = text.split_once('=').map_or("", |(_, e)| e);
            let new = to[id];
            self.set(new, format!("#{new}={entity}"));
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

/// A text as STEP writes one, without its quotes.
pub(crate) fn string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut units = [0; 2];
    for c in text.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            _ => {
                out.push_str("\\X2\\");
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "{unit:04X}");
                }
                out.push_str("\\X0\\");
            }
        }
    }
    out
}

/// A number as STEP writes one: with a decimal point, and a capital exponent.
pub(crate) fn real(v: f64) -> String {
    // `-0.0` and what rounding leaves of a zero read better as zero.
    let v = if v.abs() < 1e-15 { 0.0 } else { v };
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
        draft.remove(&[3]).expect("nothing needs #3");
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
        draft.remove(&[4]).expect("nothing needs #4");
        assert_eq!(draft.finish(), file(""));
        let mut draft = Draft::new(&out).expect("a file");
        assert_eq!(draft.remove(&[2]), Err(4));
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
