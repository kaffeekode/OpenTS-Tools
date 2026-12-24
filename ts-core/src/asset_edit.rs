//! "Edit Assets" menu functions of the "Build List of Assets" window as pure XML transforms (`xxx_xml(&str) -> Option<String>`)
//! plus one generic file wrapper ([`edit_file`], serz round trip through `editor::open_document`/`save_document`, `.bak` kept).
//!
//! Behaviour not verified against a real RailWorks run. Assumptions made by each transform:
//!
//! * [`english_only_xml`]: every line between `</English>` and the closing `</Localisation-...>` line is dropped (this includes
//!   `<Other/>` and `<Key>`); line breaks are assumed to be LF.
//! * [`change_name_xml`]: `<Name>` plus English/French/Italian/German/Spanish and Dutch/Polish/Russian when present all get the
//!   new text (same chain as `clone.rs`).
//! * [`set_category_xml`]: if `<Category` is absent, `<Category d:type="cDeltaString">VALUE</Category>` is inserted after
//!   `</Description>`. The list of valid categories is not known; the caller passes the category.
//! * [`set_valid_in_scenarios_xml`]: explicit eTrue/eFalse setter for `<ValidInScenarios`; no further `<Category` handling.
//! * [`zero_emissive_xml`]: every `<EmissiveAsVec>` value becomes `0.0000 0.0000 0.0000 0.0000`.
use std::path::Path;

use crate::editor::{open_document, save_document};
use crate::error::Result;

fn eol_of(xml: &str) -> &'static str {
    if xml.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Start index of the opening tag `<tag` at or after `from` (tag name must be followed by space, `>` or `/`).
fn find_tag(xml: &str, from: usize, tag: &str) -> Option<usize> {
    let open = format!("<{tag}");
    let mut at = from;
    loop {
        let p = at + xml.get(at..)?.find(&open)?;
        let after = p + open.len();
        if matches!(xml.as_bytes().get(after), Some(b' ' | b'>' | b'/')) {
            return Some(p);
        }
        at = after;
    }
}

/// Replaces the text of the first non-empty-element `<tag ...>text</tag>` at or after `from`. Self-closing elements are expanded.
fn set_text_from(xml: &str, from: usize, tag: &str, value: &str) -> Option<String> {
    let p = find_tag(xml, from, tag)?;
    let gt = xml[p..].find('>')? + p + 1;
    if xml.as_bytes()[gt - 2] == b'/' {
        let head = xml[p..gt - 2].trim_end();
        return Some(format!("{}{head}>{value}</{tag}>{}", &xml[..p], &xml[gt..]));
    }
    let end = xml[gt..].find('<')? + gt;
    Some(format!("{}{}{}", &xml[..gt], value, &xml[end..]))
}

/// "Make English Only": removes everything between `</English>` and the closing `</Localisation...>` line, for every localised string.
pub fn english_only_xml(xml: &str) -> Option<String> {
    let mut out = xml.to_string();
    let mut from = 0;
    let mut changed = false;
    while let Some(p) = out[from..].find("</English>") {
        let after = from + p + "</English>".len();
        let Some(q) = out[after..].find("</Localisation") else { break };
        let q = after + q;
        let mut ls = out[..q].rfind('\n').unwrap_or(after);
        if ls > after && out.as_bytes()[ls - 1] == b'\r' {
            ls -= 1;
        }
        if ls > after {
            out.replace_range(after..ls, "");
            changed = true;
        }
        from = after;
    }
    changed.then_some(out)
}

/// "Change Name": sets `<Name>` and all language entries after it (those that exist) to `new_name`. `None` without `<Name>`.
pub fn change_name_xml(xml: &str, new_name: &str) -> Option<String> {
    let pos = find_tag(xml, 0, "Name")?;
    let mut out = xml.to_string();
    for tag in ["Name", "English", "French", "Italian", "German", "Spanish", "Dutch", "Polish", "Russian"] {
        if let Some(n) = set_text_from(&out, pos, tag, new_name) {
            out = n;
        }
    }
    Some(out)
}

/// "Category": sets `<Category>`; if missing inserts it as a new line after `</Description>`. `None` if neither exists.
pub fn set_category_xml(xml: &str, category: &str) -> Option<String> {
    if find_tag(xml, 0, "Category").is_some() {
        return set_text_from(xml, 0, "Category", category);
    }
    let d = xml.find("</Description>")?;
    let line_start = xml[..d].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let indent: String = xml[line_start..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    let end = d + "</Description>".len();
    let eol = eol_of(xml);
    Some(format!("{}{eol}{indent}<Category d:type=\"cDeltaString\">{category}</Category>{}", &xml[..end], &xml[end..]))
}

/// "Use in Scenarios": `<ValidInScenarios>` -> `eTrue` / `eFalse`. `None` if the element is absent.
pub fn set_valid_in_scenarios_xml(xml: &str, valid: bool) -> Option<String> {
    set_text_from(xml, 0, "ValidInScenarios", if valid { "eTrue" } else { "eFalse" })
}

/// Reads `<ValidInScenarios>`: `Some(true)` for eTrue, `Some(false)` for eFalse, `None` if absent/other.
pub fn valid_in_scenarios(xml: &str) -> Option<bool> {
    let p = find_tag(xml, 0, "ValidInScenarios")?;
    let gt = xml[p..].find('>')? + p + 1;
    let end = xml[gt..].find('<')? + gt;
    match xml[gt..end].trim() {
        "eTrue" => Some(true),
        "eFalse" => Some(false),
        _ => None,
    }
}

const ZERO4: &str = "0.0000 0.0000 0.0000 0.0000";

/// "Zero EmissiveAsVec" (stop buildings glowing): every `<EmissiveAsVec>` value becomes `0.0000 0.0000 0.0000 0.0000`
/// (or each `<e>` child `0.0000` if the vector is stored as `<e>` children). `None` if there is no such element.
pub fn zero_emissive_xml(xml: &str) -> Option<String> {
    let mut out = String::with_capacity(xml.len());
    let mut at = 0;
    let mut any = false;
    while let Some(p) = find_tag(xml, at, "EmissiveAsVec") {
        let Some(gt) = xml[p..].find('>').map(|i| i + p + 1) else { break };
        if xml.as_bytes()[gt - 2] == b'/' {
            out.push_str(&xml[at..gt]);
            at = gt;
            continue;
        }
        let close = format!("</EmissiveAsVec>");
        let Some(c) = xml[gt..].find(&close).map(|i| i + gt) else { break };
        let body = &xml[gt..c];
        out.push_str(&xml[at..gt]);
        if !body.contains('<') {
            out.push_str(ZERO4);
        } else {
            // `<e ...>number</e>` children: zero each number, keep everything else.
            let mut b = String::new();
            let mut i = 0;
            while let Some(k) = find_tag(body, i, "e") {
                let Some(g) = body[k..].find('>').map(|x| x + k + 1) else { break };
                let Some(e) = body[g..].find("</e>").map(|x| x + g) else { break };
                b.push_str(&body[i..g]);
                b.push_str("0.0000");
                i = e;
            }
            b.push_str(&body[i..]);
            out.push_str(&b);
        }
        any = true;
        at = c;
    }
    out.push_str(&xml[at..]);
    any.then_some(out)
}

/// Opens `bin`, applies `f`, saves in place (a `.bak` is kept by `save_document`). Returns `Ok(false)` if `f` produced nothing
/// (not applicable to this asset, file untouched).
pub fn edit_file(bin: &Path, serz: &Path, work: &Path, f: impl Fn(&str) -> Option<String>) -> Result<bool> {
    let xml = open_document(bin, serz, work)?;
    match f(&xml) {
        Some(out) => {
            save_document(bin, &out, serz, work)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOC: &str = "<a>\r\n\t<L>\r\n\t\t<English d:type=\"cDeltaString\">X</English>\r\n\t\t<French d:type=\"cDeltaString\">Y</French>\r\n\t\t<Other/>\r\n\t\t<Key d:type=\"cDeltaString\"></Key>\r\n\t</Localisation-cUserLocalisedString>\r\n\t<Name d:type=\"cDeltaString\">N</Name>\r\n</a>";

    #[test]
    fn english_only_drops_other_languages() {
        let y = english_only_xml(LOC).unwrap();
        assert_eq!(y, "<a>\r\n\t<L>\r\n\t\t<English d:type=\"cDeltaString\">X</English>\r\n\t</Localisation-cUserLocalisedString>\r\n\t<Name d:type=\"cDeltaString\">N</Name>\r\n</a>");
        assert!(english_only_xml(&y).is_none());
    }

    #[test]
    fn rename_sets_all_languages() {
        let x = "<a><Name d:type=\"cDeltaString\">Old</Name><English>Old</English><French/><Dutch>d</Dutch></a>";
        let y = change_name_xml(x, "New").unwrap();
        assert!(y.contains(">New</Name>") && y.contains(">New</English>") && y.contains("<French d:type") == false);
        assert!(y.contains("<French>New</French>") && y.contains(">New</Dutch>"));
        assert!(change_name_xml("<a/>", "x").is_none());
    }

    #[test]
    fn category_set_and_insert() {
        let x = "<a>\n\t<Description d:type=\"cDeltaString\">d</Description>\n</a>";
        let y = set_category_xml(x, "Loco").unwrap();
        assert_eq!(y, "<a>\n\t<Description d:type=\"cDeltaString\">d</Description>\n\t<Category d:type=\"cDeltaString\">Loco</Category>\n</a>");
        assert!(set_category_xml(&y, "Wagon").unwrap().contains(">Wagon</Category>"));
        assert!(set_category_xml("<a/>", "x").is_none());
    }

    #[test]
    fn scenarios_flag() {
        let x = "<a><ValidInScenarios d:type=\"cDeltaString\">eFalse</ValidInScenarios></a>";
        assert_eq!(valid_in_scenarios(x), Some(false));
        let y = set_valid_in_scenarios_xml(x, true).unwrap();
        assert_eq!(valid_in_scenarios(&y), Some(true));
    }

    #[test]
    fn emissive_zeroed() {
        let x = "<a><EmissiveAsVec d:type=\"x\">1.0 0.5 0.2 1</EmissiveAsVec><EmissiveAsVec><e>0.3</e><e>1</e></EmissiveAsVec></a>";
        let y = zero_emissive_xml(x).unwrap();
        assert_eq!(y, "<a><EmissiveAsVec d:type=\"x\">0.0000 0.0000 0.0000 0.0000</EmissiveAsVec><EmissiveAsVec><e>0.0000</e><e>0.0000</e></EmissiveAsVec></a>");
        assert!(zero_emissive_xml("<a/>").is_none());
    }
}
