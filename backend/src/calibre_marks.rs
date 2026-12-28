//! What Rayonne knows and Calibre has no field for. An exported library has it in
//! custom columns, and an import takes it back from there.
//!
//! These columns are recognised by a mark in their settings, which Calibre keeps,
//! and not by their label: people may have a column with the same one.

use serde_json::{json, Value};

use crate::roles::Role;

/// Key of the mark in the settings of a column.
const MARK: &str = "rayonne";

/// Marks a column that has the type of the documents.
pub const TYPE: &str = "type";

/// Marks of the columns about issues of newspapers and magazines.
pub const FREQUENCY: &str = "frequency";
pub const NUMBER: &str = "issue_number";
pub const DATE: &str = "issue_date";
pub const EDITION: &str = "issue_edition";
pub const ARTICLES: &str = "articles";

/// The mark of a column, if it is one that Rayonne made and still knows. Those of
/// the roles have their names.
pub fn mark(display: &str) -> Option<&'static str> {
    // Those of Rayonne are short. Others are not worth reading.
    if display.len() > 64 << 10 {
        return None;
    }
    let display: Value = serde_json::from_str(display).ok()?;
    let mut known = [TYPE, FREQUENCY, NUMBER, DATE, EDITION, ARTICLES]
        .into_iter()
        .chain(Role::ALL.map(Role::name));
    known.find(|known| display[MARK] == *known)
}

/// Settings of a marked column.
pub fn settings(mark: &str, description: &str, mut others: Value) -> String {
    others[MARK] = json!(mark);
    others["description"] = json!(description);
    others.to_string()
}

/// A label for a column of Rayonne that no other column has.
pub fn free_label<'a>(wanted: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let others = (2..).map(|n| format!("{wanted}_{n}"));
    std::iter::once(wanted.to_string())
        .chain(others)
        .find(|label| !taken.clone().any(|t| t.eq_ignore_ascii_case(label)))
        .expect("there is always another number")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_of_people_are_left_to_them() {
        let free = |taken: &[&str]| free_label("rayonne_type", taken.iter().copied());
        assert_eq!(free(&["genre"]), "rayonne_type");
        assert_eq!(free(&["Rayonne_Type"]), "rayonne_type_2");
        assert_eq!(free(&["rayonne_type_2", "rayonne_type"]), "rayonne_type_3");
    }

    #[test]
    fn only_marks_that_are_known_count() {
        assert_eq!(mark(&settings(TYPE, "", json!({}))), Some(TYPE));
        for display in [
            "{}",
            "",
            "[]",
            r#"{"rayonne": "later"}"#,
            r#"{"rayonne": 1}"#,
        ] {
            assert_eq!(mark(display), None, "{display}");
        }
    }
}
