//! "Make Selected Stock Dead" (menu Edit Rolling Stock in "Build List of Assets"). Reference result from a
//! sandbox run on `DTS_NL\RailVehicles\Vollert KR50EX\Engine\KR50EX.bin` (isolated Assets copy): a NEW file
//! `<stem>_Dead.bin` is written next to the source file (which stays untouched), in which
//! * `<Name>` gets `_Dead` appended, and English/French/Italian/German/Spanish of the DisplayName are all set to that new name,
//! * the whole `<Children>…</Children>` block (lights, beacons, … sub-entities) is removed.
//! Everything else is unchanged. Message shown afterwards: "Your rolling-stock has been modified, ensure
//! Kuju is ticked as Provider." Verified for one engine blueprint only; wagons/other layouts were not run.
use std::path::{Path, PathBuf};

use crate::editor::{open_document, save_document};
use crate::error::Result;

/// Variant codes for a copy with removed child entries: passengers only, driver only, empty.
pub const VARIANTS: [&str; 3] = ["_PO", "_DO", "_MT"];

/// Appends `suffix` to `<Name>` and sets the five display names to the result. `None` if there is no `<Name …>`.
fn rename_xml(xml: &str, suffix: &str) -> Option<String> {
    let n = xml.find("<Name ")?;
    let gt = xml[n..].find('>')? + n + 1;
    let end = xml[gt..].find('<')? + gt;
    let new_name = format!("{}{suffix}", &xml[gt..end]);
    let mut out = format!("{}{}{}", &xml[..gt], new_name, &xml[end..]);
    for lang in ["English", "French", "Italian", "German", "Spanish"] {
        let open = format!("<{lang} ");
        let Some(p) = out.find(&open) else { continue };
        let g = out[p..].find('>')? + p + 1;
        let e = out[g..].find('<')? + g;
        out = format!("{}{}{}", &out[..g], new_name, &out[e..]);
    }
    Some(out)
}

/// Removes the child entries with these positions (order of `asset_list::child_entries`) and renames the copy.
/// `None` without a `<Name>` or if a position does not exist.
pub fn remove_children_xml(xml: &str, remove: &[usize], suffix: &str) -> Option<String> {
    const OPEN: &str = "<cEntityContainerBlueprint-sChild";
    const CLOSE: &str = "</cEntityContainerBlueprint-sChild>";
    let mut spans = Vec::new();
    let mut at = 0;
    while let Some(p) = xml[at..].find(OPEN) {
        let start = at + p;
        let mut end = start + xml[start..].find(CLOSE)? + CLOSE.len();
        at = end;
        // the whole lines, if the element stands on its own
        let line = xml[..start].rfind('\n').map_or(0, |i| i + 1);
        let start = if xml[line..start].trim().is_empty() { line } else { start };
        if xml[end..].starts_with("\r\n") {
            end += 2;
        } else if xml[end..].starts_with('\n') {
            end += 1;
        }
        spans.push(start..end);
    }
    if remove.is_empty() || remove.iter().any(|&i| i >= spans.len()) {
        return None;
    }
    let mut out = xml.to_string();
    for (i, span) in spans.iter().enumerate().rev() {
        if remove.contains(&i) {
            out.replace_range(span.clone(), "");
        }
    }
    rename_xml(&out, suffix)
}

/// Writes `<stem><suffix>.bin` next to `bin` without the chosen child entries. The source stays untouched and an
/// existing file is not overwritten.
pub fn remove_children_file(bin: &Path, remove: &[usize], suffix: &str, serz: &Path, work: &Path) -> Result<PathBuf> {
    let invalid = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    let stem = bin.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let target = bin.with_file_name(format!("{stem}{suffix}.bin"));
    if target.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{} gibt es schon", target.display())).into());
    }
    let xml = open_document(bin, serz, work)?;
    let out = remove_children_xml(&xml, remove, suffix).ok_or_else(|| invalid("Child-Eintrag oder <Name> nicht gefunden"))?;
    save_document(&target, &out, serz, work)?;
    Ok(target)
}

/// Applies the Make-Dead transformation to a converted blueprint XML. `None` if there is no `<Name …>` element.
pub fn make_dead_xml(xml: &str) -> Option<String> {
    let n = xml.find("<Name ")?;
    let gt = xml[n..].find('>')? + n + 1;
    let end = xml[gt..].find('<')? + gt;
    let new_name = format!("{}_Dead", &xml[gt..end]);
    let mut out = format!("{}{}{}", &xml[..gt], new_name, &xml[end..]);
    for lang in ["English", "French", "Italian", "German", "Spanish"] {
        let open = format!("<{lang} ");
        let Some(p) = out.find(&open) else { continue };
        let g = out[p..].find('>')? + p + 1;
        let e = out[g..].find('<')? + g;
        out = format!("{}{}{}", &out[..g], new_name, &out[e..]);
    }
    if let (Some(a), Some(b)) = (out.find("<Children>"), out.find("</Children>")) {
        if b > a {
            let line_start = out[..a].rfind('\n').map(|i| i + 1).filter(|&s| out[s..a].trim().is_empty()).unwrap_or(a);
            let mut after = b + "</Children>".len();
            if out[after..].starts_with("\r\n") { after += 2 } else if out[after..].starts_with('\n') { after += 1 }
            out = format!("{}{}", &out[..line_start], &out[after..]);
        }
    }
    Some(out)
}

/// Writes `<stem>_Dead.bin` next to `bin` (not overwriting the source); returns its path.
pub fn make_dead_file(bin: &Path, serz: &Path, work: &Path) -> Result<PathBuf> {
    let xml = open_document(bin, serz, work)?;
    let dead = make_dead_xml(&xml).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "kein <Name> im Blueprint"))?;
    let stem = bin.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let target = bin.with_file_name(format!("{stem}_Dead.bin"));
    save_document(&target, &dead, serz, work)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_chosen_children_only() {
        let kid = |n: &str| format!("\t\t<cEntityContainerBlueprint-sChild d:id=\"1\">\n\t\t\t<ChildName>{n}</ChildName>\n\t\t</cEntityContainerBlueprint-sChild>\n");
        let x = format!("<a>\n<Name d:type=\"cDeltaString\">X</Name>\n\t<Children>\n{}{}{}\t</Children>\n</a>", kid("Driver"), kid("Horn"), kid("Seats"));
        let y = remove_children_xml(&x, &[0, 2], "_PO").expect("removed");
        assert!(y.contains(">X_PO</Name>") && y.contains("Horn") && !y.contains("Driver") && !y.contains("Seats"));
        assert_eq!(y.matches("<cEntityContainerBlueprint-sChild ").count(), 1);
        assert!(remove_children_xml(&x, &[3], "_PO").is_none() && remove_children_xml(&x, &[], "_PO").is_none());
    }

    #[test]
    fn renames_and_drops_children() {
        let x = "<a>\n\t<Name d:type=\"cDeltaString\">X</Name>\n\t<English d:type=\"cDeltaString\">X</English>\n\t<French d:type=\"cDeltaString\"></French>\n\t<Children>\n\t\t<c/>\n\t</Children>\n\t<Z/>\n</a>";
        let y = make_dead_xml(x).unwrap();
        assert!(y.contains(">X_Dead</Name>") && y.contains(">X_Dead</French>") && !y.contains("Children") && y.contains("<Z/>"));
    }
}
