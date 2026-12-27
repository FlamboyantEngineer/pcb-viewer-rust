//! Which property of a part is its part number, its manufacturer or its description. The tools have no fixed fields for
//! these, so libraries name them as they like.

use std::collections::BTreeMap;

use crate::board::Component;
use crate::schematic::SchSymbol;

/// Best first. A plain part number is often the number of the house.
const PART_NUMBER: &[&str] = &[
    "mpn",
    "manufacturerpartnumber",
    "manufacturerpartnumber1",
    "manufacturerpn",
    "mfrpartnumber",
    "partnumber",
];
/// `MFN` is the maker's name in many libraries, and a number in none that is worth the risk.
const MANUFACTURER: &[&str] = &[
    "manufacturer",
    "manufacturername",
    "manufacturer1",
    "mfr",
    "mfg",
    "mfn",
];
const DESCRIPTION: &[&str] = &["description", "kidescription"];

/// The value of the first of `names` that is not empty. Names are compared by their letters and digits, without regard
/// to case: `Manufacturer_Part_Number` is `manufacturer part number`.
///
/// For a field that only one house uses:
///
/// ```
/// use std::collections::BTreeMap;
/// let part = BTreeMap::from([("House PN".to_owned(), "H-100".to_owned())]);
/// assert_eq!(ecad_model::fields::find(&part, &["house_pn", "stock number"]), Some("H-100"));
/// ```
pub fn find<'a>(properties: &'a BTreeMap<String, String>, names: &[&str]) -> Option<&'a str> {
    fn letters(name: &str) -> impl Iterator<Item = char> {
        let letters = name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase)
    }
    // A name of signs alone has no letters to compare.
    let is =
        |key: &str, name: &str| letters(key).next().is_some() && letters(key).eq(letters(name));
    // KiCad writes `~` for an empty value.
    let filled = |value: &'a String| Some(value.trim()).filter(|v| !v.is_empty() && *v != "~");
    names.iter().find_map(|name| {
        // The readers' own key comes before other spellings of it.
        properties.get(*name).and_then(filled).or_else(|| {
            let mut same = properties.iter().filter(|(key, _)| is(key, name));
            same.find_map(|(_, value)| filled(value))
        })
    })
}

/// The manufacturer's part number among the properties of a part.
///
/// ```
/// use std::collections::BTreeMap;
/// let part = [("MFN", "Yageo"), ("MPN", "RC0603FR-0710KL"), ("Part Number", "H-100")];
/// let part: BTreeMap<_, _> = part.map(|(k, v)| (k.to_owned(), v.to_owned())).into();
/// assert_eq!(ecad_model::fields::part_number(&part), Some("RC0603FR-0710KL"));
/// assert_eq!(ecad_model::fields::manufacturer(&part), Some("Yageo"));
/// ```
pub fn part_number(properties: &BTreeMap<String, String>) -> Option<&str> {
    find(properties, PART_NUMBER)
}

/// The manufacturer's name among the properties of a part.
pub fn manufacturer(properties: &BTreeMap<String, String>) -> Option<&str> {
    find(properties, MANUFACTURER)
}

/// The description among the properties of a part, symbol or footprint.
pub fn description(properties: &BTreeMap<String, String>) -> Option<&str> {
    find(properties, DESCRIPTION)
}

impl SchSymbol {
    /// One line on what the part is ([`description()`]), empty when nothing says so.
    pub fn description(&self) -> &str {
        description(&self.properties).unwrap_or_default()
    }
}

impl Component {
    /// One line on what the part is ([`description()`]), empty when nothing says so.
    pub fn description(&self) -> &str {
        description(&self.properties).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        let pairs = pairs.iter();
        pairs.map(|(k, v)| ((*k).into(), (*v).into())).collect()
    }

    #[test]
    fn the_best_name_wins_and_not_the_first_in_the_alphabet() {
        // PV-SCH-3.8
        let number = |pairs: &[(&str, &str)]| part_number(&of(pairs)).map(str::to_owned);
        let is = |s: &str| Some(s.to_owned());
        assert_eq!(number(&[("MFN", "Yageo"), ("MPN", "X1")]), is("X1"));
        assert_eq!(
            number(&[("Part Number", "H-100"), ("mpn", " X1 ")]),
            is("X1")
        );
        assert_eq!(number(&[("Part Number", "H-100")]), is("H-100"));
        let next = [("MPN", " "), ("Manufacturer_Part_Number", "X2")];
        assert_eq!(number(&next), is("X2"));
        assert_eq!(number(&[("MPN", "~"), ("MFN", "Yageo")]), None);
        assert_eq!(manufacturer(&of(&[("Mfr", "TI")])), Some("TI"));
        // The names of Altium's supplier links.
        let linked = of(&[
            ("Manufacturer 1", "TI"),
            ("Manufacturer Part Number 1", "X3"),
        ]);
        assert_eq!(part_number(&linked), Some("X3"));
        assert_eq!(manufacturer(&linked), Some("TI"));
    }

    #[test]
    fn a_house_can_look_for_its_own_field() {
        // PV-SCH-3.8
        let part = of(&[("HOUSE-PN", "H-1"), ("Größe", "L"), ("--", "x")]);
        assert_eq!(find(&part, &["House PN"]), Some("H-1"));
        assert_eq!(find(&part, &["stock", "GRÖSSE", "größe"]), Some("L"));
        assert_eq!(find(&part, &["House", "~", ""]), None);
    }

    #[test]
    fn an_empty_description_is_passed_over() {
        // PV-SCH-3.8
        let properties = of(&[("description", ""), ("ki_description", "LDO")]);
        let symbol = SchSymbol {
            properties: properties.clone(),
            ..SchSymbol::default()
        };
        assert_eq!(symbol.description(), "LDO");
        let part = Component {
            properties,
            ..Component::default()
        };
        assert_eq!(part.description(), "LDO");
        assert_eq!(Component::default().description(), "");
        let both = of(&[("Description", "as drawn"), ("description", "as read")]);
        assert_eq!(description(&both), Some("as read"));
    }
}
