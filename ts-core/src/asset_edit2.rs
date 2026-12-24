//! "Edit Assets" functions on geometry files: Change LODs and Correct Selected Smoke Stack.
//! Behaviour not verified against a real RailWorks run; the rules used are:
//!
//! * **Change LODs**. The LOD values are NOT in the blueprint: per selected blueprint the `<GeometryID` text
//!   (`Prov\Prod\Folder\[00]name`) gives `Assets\Prov\Prod\Folder\name.GeoPcDx`, which is serz-converted (copy in
//!   `TempFiles`) and edited in its `<LOD>` blocks. Two inputs: new minimum and new maximum.
//!   Values: every `<e ...>value</e>` inside every `<LOD>..</LOD>`, in order, a block ends at the first value 0. The smallest
//!   (`idxMin`) and largest (`idxMax`) value are set to the typed min/max (`Format(.., "####.0000")`); `oldRange = max - min`,
//!   `newRange = newMax - newMin`; every other value becomes `v' = newMin + v / oldRange * newRange` (note: no `- oldMin`
//!   term), formatted as `####.0000`; then clamped: if `newMax < v'` the text becomes the raw max text, if `newMin > v'` the
//!   raw min text. The values are written back in order, the GeoPcDx gets a numbered `.bak` and is replaced by the re-serz'd file.
//!   Assumptions: the first smallest/largest value is taken; `oldRange == 0` only sets the min/max entries; every `<e>` is
//!   taken once. GeoPcDx inside `.ap` archives are not handled (loose files only).
//! * **Correct Selected Smoke Stack**: per asset `Replace(xml, ">" & name & "<", ">Main Smoke Stack<", 1, 1)`, implemented
//!   as [`rename_smoke_stack_xml`] with the name passed by the caller.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::editor::{backup_numbered, open_document};
use crate::error::{Error, Result};

/// Script name written by "Add Wagon Script".
pub const WAGON_SCRIPT_NAME: &str = "1_WagonScript/wag_script_drb";
/// New name set by "Correct Selected Smoke Stack".
pub const SMOKE_NAME: &str = "Main Smoke Stack";

/// Generic serz round trip with a `.bak` (same as `asset_edit::edit_file`).
pub fn edit_file(bin: &Path, serz: &Path, work: &Path, f: impl Fn(&str) -> Option<String>) -> Result<bool> {
    crate::asset_edit::edit_file(bin, serz, work, f)
}

fn io_err(msg: impl Into<String>) -> Error {
    Error::Io(std::io::Error::other(msg.into()))
}

/// Start index of the opening tag `<tag` at or after `from` (name followed by space, `>` or `/`).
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

/// Byte range of the text of the first non-empty `<tag ...>text</tag>` at or after `from`.
fn text_range(xml: &str, from: usize, tag: &str) -> Option<(usize, usize)> {
    let p = find_tag(xml, from, tag)?;
    let gt = xml[p..].find('>')? + p + 1;
    if xml.as_bytes()[gt - 2] == b'/' {
        return None;
    }
    let end = xml[gt..].find('<')? + gt;
    Some((gt, end))
}

fn element_text(xml: &str, from: usize, tag: &str) -> Option<String> {
    text_range(xml, from, tag).map(|(a, b)| xml[a..b].trim().to_string())
}

// ---------------------------------------------------------------------------------------------------------------------------
// Change LODs
// ---------------------------------------------------------------------------------------------------------------------------

/// One `<e>` value of a `<LOD>` block: byte range of its text and the numeric value.
#[derive(Debug, Clone, PartialEq)]
pub struct LodEntry {
    pub start: usize,
    pub end: usize,
    pub value: f64,
}

/// All LOD values of a GeoPcDx XML in file order (see module docs: a block ends at the first value 0).
pub fn lod_entries(xml: &str) -> Vec<LodEntry> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = xml[from..].find("<LOD>") {
        let b = from + p + "<LOD>".len();
        let e = xml[b..].find("</LOD>").map(|i| b + i).unwrap_or(xml.len());
        let mut at = b;
        while let Some(q) = xml[at..e].find("<e") {
            let tag = at + q;
            if !matches!(xml.as_bytes().get(tag + 2), Some(b' ' | b'>')) {
                at = tag + 2;
                continue;
            }
            let Some(gt) = xml[tag..e].find('>') else { break };
            let vs = tag + gt + 1;
            if xml.as_bytes()[vs - 2] == b'/' {
                at = vs;
                continue;
            }
            let Some(ce) = xml[vs..e].find("</e>") else { break };
            let value = xml[vs..vs + ce].trim().parse::<f64>().unwrap_or(0.0);
            if value == 0.0 {
                break;
            }
            out.push(LodEntry { start: vs, end: vs + ce, value });
            at = vs + ce + "</e>".len();
        }
        from = e;
    }
    out
}

/// VB `Format(v, "####.0000")`: four decimals, no leading zero for |v| < 1.
pub fn format_lod(v: f64) -> String {
    let s = format!("{:.4}", v.abs());
    let s = match s.strip_prefix("0.") {
        Some(rest) => format!(".{rest}"),
        None => s,
    };
    if v < 0.0 && s.chars().any(|c| c.is_ascii_digit() && c != '0') { format!("-{s}") } else { s }
}

fn parse_dialog(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse::<f64>().ok()
}

/// "Change LODs" on a GeoPcDx XML: rescales all LOD values into `[min_text, max_text]` (rule in the module docs).
/// `None` if a text is not a number, there is no LOD value, or nothing changes.
pub fn change_lods_xml(xml: &str, min_text: &str, max_text: &str) -> Option<String> {
    let (new_min, new_max) = (parse_dialog(min_text)?, parse_dialog(max_text)?);
    let entries = lod_entries(xml);
    if entries.is_empty() {
        return None;
    }
    let mut imin = 0;
    let mut imax = 0;
    for (i, e) in entries.iter().enumerate() {
        if e.value < entries[imin].value {
            imin = i;
        }
        if e.value > entries[imax].value {
            imax = i;
        }
    }
    let (old_min, old_max) = (entries[imin].value, entries[imax].value);
    let (old_range, new_range) = (old_max - old_min, new_max - new_min);
    let mut texts: Vec<String> = entries.iter().map(|e| xml[e.start..e.end].to_string()).collect();
    let mut done = vec![false; entries.len()];
    texts[imin] = format_lod(new_min);
    done[imin] = true;
    texts[imax] = format_lod(new_max);
    done[imax] = true;
    if old_range != 0.0 {
        for (i, e) in entries.iter().enumerate() {
            if done[i] {
                continue;
            }
            let v = new_min + e.value / old_range * new_range;
            let mut s = format_lod(v);
            let sv = parse_dialog(&s).unwrap_or(v);
            if new_max < sv {
                s = max_text.trim().to_string();
            }
            let sv = parse_dialog(&s).unwrap_or(sv);
            if new_min > sv {
                s = min_text.trim().to_string();
            }
            texts[i] = s;
        }
    }
    let mut out = xml.to_string();
    for (e, t) in entries.iter().zip(&texts).rev() {
        out.replace_range(e.start..e.end, t);
    }
    (out != xml).then_some(out)
}

/// Strips the LOD marker `[NN]` from a GeometryID text (`Prov\Prod\[00]name` -> `Prov\Prod\name`).
fn strip_lod_marker(id: &str) -> String {
    match (id.find('['), id.find(']')) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &id[..a], &id[b + 1..]),
        _ => id.to_string(),
    }
}

/// `Prov\Prod\Folder\name` (without extension, without `[00]`) of the first `<GeometryID>` of a blueprint XML.
pub fn geometry_rel(bp_xml: &str) -> Option<String> {
    let id = element_text(bp_xml, 0, "GeometryID")?;
    let rel = strip_lod_marker(&id).replace('/', "\\");
    (!rel.is_empty()).then_some(rel)
}

fn run_serz(serz: &Path, src: &Path, dest: &Path, kind: &str) -> Result<()> {
    let _ = fs::remove_file(dest);
    let mut cmd = Command::new(serz);
    cmd.arg(src).arg(format!("/{kind}:{}", dest.display()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output()?;
    if !out.status.success() || fs::metadata(dest).map(|m| m.len() == 0).unwrap_or(true) {
        return Err(io_err(format!("serz failed for {}: {}", src.display(), String::from_utf8_lossy(&out.stdout))));
    }
    Ok(())
}

/// Full "Change LODs" for one blueprint: finds its GeoPcDx below `assets`, rescales the LODs, keeps a numbered `.bak`.
/// `Ok(false)`: no GeometryID / geometry file missing / nothing to change.
pub fn change_lods_file(assets: &Path, bp: &Path, serz: &Path, work: &Path, min_text: &str, max_text: &str) -> Result<bool> {
    let xml = open_document(bp, serz, work)?;
    let Some(rel) = geometry_rel(&xml) else { return Ok(false) };
    let mut geo = assets.join(rel.replace('\\', "/")).into_os_string();
    geo.push(".GeoPcDx");
    let geo = PathBuf::from(geo);
    if !geo.is_file() {
        return Ok(false);
    }
    fs::create_dir_all(work)?;
    let (src, gxml, gbin) = (work.join("lod_in.bin"), work.join("lod.xml"), work.join("lod_out.bin"));
    fs::copy(&geo, &src)?;
    run_serz(serz, &src, &gxml, "xml")?;
    let text = String::from_utf8_lossy(&fs::read(&gxml)?).into_owned();
    let Some(new) = change_lods_xml(&text, min_text, max_text) else { return Ok(false) };
    fs::write(&gxml, new)?;
    run_serz(serz, &gxml, &gbin, "bin")?;
    backup_numbered(&geo)?;
    fs::copy(&gbin, &geo)?;
    Ok(true)
}

// ---------------------------------------------------------------------------------------------------------------------------
// Smoke stack
// ---------------------------------------------------------------------------------------------------------------------------

/// "Correct Selected Smoke Stack": first `>old_name<` becomes `>Main Smoke Stack<`. `None` if absent or already that name.
pub fn rename_smoke_stack_xml(xml: &str, old_name: &str) -> Option<String> {
    let old_name = old_name.trim();
    if old_name.is_empty() || old_name == SMOKE_NAME {
        return None;
    }
    let find = format!(">{old_name}<");
    let p = xml.find(&find)?;
    let mut out = xml.to_string();
    out.replace_range(p..p + find.len(), &format!(">{SMOKE_NAME}<"));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(vals: &[&[&str]]) -> String {
        let mut s = String::from("<cHcGeometry>\r\n");
        for blk in vals {
            s.push_str("\t<LOD>\r\n");
            for v in *blk {
                s.push_str(&format!("\t\t<e d:type=\"sFloat32\" d:precision=\"string\">{v}</e>\r\n"));
            }
            s.push_str("\t</LOD>\r\n");
        }
        s.push_str("</cHcGeometry>");
        s
    }

    #[test]
    fn lod_values_are_read_in_order_and_stop_at_zero() {
        let x = geo(&[&["50", "150"], &["500", "0", "7"]]);
        let v: Vec<f64> = lod_entries(&x).iter().map(|e| e.value).collect();
        assert_eq!(v, vec![50.0, 150.0, 500.0]);
    }

    #[test]
    fn format_matches_vb() {
        assert_eq!(format_lod(150.0), "150.0000");
        assert_eq!(format_lod(0.5), ".5000");
        assert_eq!(format_lod(-2.25), "-2.2500");
        assert_eq!(format_lod(12.34567), "12.3457");
    }

    #[test]
    fn change_lods_rescales_literal_rule_and_sets_min_max() {
        let x = geo(&[&["50", "150"], &["250", "500"]]);
        let y = change_lods_xml(&x, "100", "1000").unwrap();
        let v: Vec<String> = lod_entries(&y).iter().map(|e| y[e.start..e.end].to_string()).collect();
        // old range 450, new range 900: 150 -> 100 + 150/450*900 = 400, 250 -> 100 + 250/450*900 = 600
        assert_eq!(v, vec!["100.0000", "400.0000", "600.0000", "1000.0000"]);
    }

    #[test]
    fn change_lods_clamps_and_handles_equal_values() {
        // 250 -> 10 + 250/200*20 = 35 > newMax 30 -> clamped to the raw max text
        let x = geo(&[&["100", "250", "300"]]);
        let y = change_lods_xml(&x, "10", "30").unwrap();
        let v: Vec<String> = lod_entries(&y).iter().map(|e| y[e.start..e.end].to_string()).collect();
        assert_eq!(v, vec!["10.0000", "30", "30.0000"]);
        let z = geo(&[&["80", "80"]]);
        assert!(change_lods_xml(&z, "1", "9").is_some());
        assert!(change_lods_xml(&z, "x", "9").is_none());
        assert!(change_lods_xml("<a/>", "1", "9").is_none());
    }

    #[test]
    fn geometry_path_strips_lod_marker() {
        let bp = "<a><GeometryID d:type=\"cDeltaString\">DTG\\Pack\\Loco\\[00]body</GeometryID></a>";
        assert_eq!(geometry_rel(bp).unwrap(), "DTG\\Pack\\Loco\\body");
        assert!(geometry_rel("<a/>").is_none());
    }

    #[test]
    fn smoke_stack_rename() {
        let x = "<a><Name>Stack 2</Name><b>Stack 2</b></a>";
        assert_eq!(rename_smoke_stack_xml(x, "Stack 2").unwrap(), "<a><Name>Main Smoke Stack</Name><b>Stack 2</b></a>");
        assert!(rename_smoke_stack_xml(x, "nope").is_none());
        assert!(rename_smoke_stack_xml(x, SMOKE_NAME).is_none());
    }
}
