//! Helpers of the "Build List of Assets" page: the "Show files used" report, the blueprint reference test used by
//! "Where is it used?", "Delete Selected Folders" and "Print List". Pure functions; the exact output layout of the report
//! is only text for the user.
//!
//! * Show files used: the tags walked are GeometryID(.GeoPcDx), CollisionGeometryID, InteriorGeometryID, AnimSet
//!   AnimationName(.ban), BogieAudioControlName / CouplingAudioControlName (.proxyxml), the Provider/Product/BlueprintID
//!   triples of FrontCoupling, RearCoupling, BogeyBlueprint, HeadOutCameraBlueprint, Primary/SecondaryNamedTextureSet,
//!   EngineSimFile, InteriorCamera, CabOcclusion, CargoBlueprintID and every `<ChildName>` ([`used_files_xml`]).
//! * Delete Selected Folders: [`delete_selected_folders`] deletes the given product folders below `Assets` with safety
//!   checks (never the Assets root, never outside it).
//! * Print List: [`print_list_command`] = `cmd /c start "" "<file>"`.
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

// ---------------------------------------------------------------------------------------------------------------------
// small XML helpers (own copies, `asset_edit` keeps its helpers private)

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

/// (start of text, end of text) of the first `<tag ...>text</tag>` at or after `from`.
fn text_span(xml: &str, from: usize, tag: &str) -> Option<(usize, usize)> {
    let p = find_tag(xml, from, tag)?;
    let gt = xml[p..].find('>')? + p + 1;
    if xml.as_bytes()[gt - 2] == b'/' {
        return None;
    }
    let end = xml[gt..].find('<')? + gt;
    Some((gt, end))
}

fn get_text_from(xml: &str, from: usize, tag: &str) -> Option<String> {
    text_span(xml, from, tag).map(|(a, b)| xml[a..b].to_string())
}

/// Provider, Product and the folder (relative to the product, backslashes, no file name) of a blueprint below `assets`.
pub fn split_asset_path(bin: &Path, assets: &Path) -> Option<(String, String, String)> {
    let rel = bin.strip_prefix(assets).ok()?;
    let parts: Vec<String> = rel.components().filter_map(|c| if let Component::Normal(s) = c { Some(s.to_string_lossy().into_owned()) } else { None }).collect();
    if parts.len() < 3 {
        return None;
    }
    Some((parts[0].clone(), parts[1].clone(), parts[2..parts.len() - 1].join("\\")))
}

// ---------------------------------------------------------------------------------------------------------------------
// Files used / where used

/// One referenced file as `(kind, path relative to Assets with backslashes)`.
pub type Used = (&'static str, String);

fn blueprint_ref(xml: &str, from: usize) -> Option<String> {
    let p = get_text_from(xml, from, "Provider")?;
    let q = get_text_from(xml, from, "Product")?;
    let b = get_text_from(xml, from, "BlueprintID")?;
    Some(format!("{p}\\{q}\\{b}"))
}

/// Lists the files a blueprint refers to (see module docs for the tag list).
pub fn used_files_xml(xml: &str, provider: &str, product: &str) -> Vec<Used> {
    let mut v: Vec<Used> = Vec::new();
    for (tag, kind) in [("GeometryID", ".GeoPcDx"), ("CollisionGeometryID", ".GeoPcDx"), ("InteriorGeometryID", ".GeoPcDx")] {
        let mut at = 0;
        while let Some((a, b)) = text_span(xml, at, tag) {
            let t = xml[a..b].trim();
            if !t.is_empty() {
                v.push(("geometry", format!("{provider}\\{product}\\{t}{}", if t.to_lowercase().ends_with(".geopcdx") { "".to_string() } else { kind.to_string() })));
            }
            at = b;
        }
    }
    for tag in ["FrontCoupling", "RearCoupling", "BogeyBlueprint", "HeadOutCameraBlueprint", "PrimaryNamedTextureSet", "SecondaryNamedTextureSet", "EngineSimFile", "InteriorCamera", "CabOcclusion", "CargoBlueprintID"] {
        let mut at = 0;
        while let Some(p) = find_tag(xml, at, tag) {
            if let Some(r) = blueprint_ref(xml, p) {
                v.push(("blueprint", r));
            }
            at = p + tag.len() + 1;
        }
    }
    let mut at = 0;
    while let Some(p) = find_tag(xml, at, "ChildName") {
        if let Some(r) = blueprint_ref(xml, p) {
            v.push(("child", r));
        }
        at = p + 10;
    }
    for (tag, ext, kind) in [("BogieAudioControlName", ".proxyxml", "audio"), ("CouplingAudioControlName", ".proxyxml", "audio")] {
        if let Some(t) = get_text_from(xml, 0, tag) {
            if !t.trim().is_empty() {
                v.push((kind, format!("{}{ext}", t.trim())));
            }
        }
    }
    if let Some(a) = xml.find("<AnimSet>") {
        let mut at = a;
        while let Some((x, y)) = text_span(xml, at, "AnimationName") {
            let t = xml[x..y].trim();
            if !t.is_empty() {
                v.push(("animation", format!("{t}.ban")));
            }
            at = y;
        }
    }
    v
}

/// Text of the "Show files used" report; `exists(rel)` decides whether a file is present (it prints `MISSING:  <file>`).
pub fn used_files_report(xml: &str, provider: &str, product: &str, exists: impl Fn(&str) -> bool) -> String {
    let mut s = String::from("Files used:-\r\n");
    for (_, rel) in used_files_xml(xml, provider, product) {
        // blueprints may exist as .bin or .xml
        let ok = exists(&rel) || exists(&rel.replace(".xml", ".bin")) || exists(&rel.replace(".XML", ".bin"));
        if ok {
            s.push_str(&rel);
        } else {
            s.push_str("MISSING:  ");
            s.push_str(&rel);
        }
        s.push_str("\r\n");
    }
    s
}

/// Does this blueprint XML reference `provider\product\blueprint` (case-insensitive, `.bin`/`.xml` equivalent)?
pub fn references_blueprint(xml: &str, provider: &str, product: &str, blueprint: &str) -> bool {
    let norm = |s: &str| s.to_lowercase().replace('/', "\\").trim_end_matches(".bin").trim_end_matches(".xml").to_string();
    let want = norm(blueprint);
    let mut at = 0;
    while let Some(p) = xml[at..].find("<Provider") {
        let p = at + p;
        if let (Some(a), Some(b), Some(c)) = (get_text_from(xml, p, "Provider"), get_text_from(xml, p, "Product"), get_text_from(xml, p, "BlueprintID")) {
            if a.eq_ignore_ascii_case(provider) && b.eq_ignore_ascii_case(product) && norm(&c) == want {
                return true;
            }
        }
        at = p + 9;
    }
    false
}

// ---------------------------------------------------------------------------------------------------------------------
// Delete folders, print

/// Deletes folders (absolute) that are strictly below `assets` and at least `Provider\Product` deep. Returns the deleted ones.
pub fn delete_selected_folders(assets: &Path, folders: &[PathBuf]) -> Vec<(PathBuf, io::Result<()>)> {
    folders
        .iter()
        .map(|f| {
            let ok_depth = f.strip_prefix(assets).map(|r| r.components().count() >= 2 && !r.components().any(|c| matches!(c, Component::ParentDir))).unwrap_or(false);
            let res = if !ok_depth {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "Ordner liegt nicht (tief genug) unter Assets"))
            } else if f.is_dir() {
                fs::remove_dir_all(f)
            } else {
                Err(io::Error::new(io::ErrorKind::NotFound, "kein Ordner"))
            };
            (f.clone(), res)
        })
        .collect()
}

/// Command line (program, args) that opens `file` in the default viewer.
pub fn print_list_command(file: &Path) -> (String, Vec<String>) {
    ("cmd".into(), vec!["/c".into(), "start".into(), "".into(), file.display().to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_split() {
        let a = Path::new("C:/RW/Assets");
        let (p, q, f) = split_asset_path(Path::new("C:/RW/Assets/Kuju/RailSimulator/RailVehicles/Diesel/C37/x.bin"), a).unwrap();
        assert_eq!((p.as_str(), q.as_str(), f.as_str()), ("Kuju", "RailSimulator", "RailVehicles\\Diesel\\C37"));
    }

    #[test]
    fn used_files_and_refs() {
        let x = "<a><GeometryID d:type=\"cDeltaString\">RailVehicles\\g</GeometryID><FrontCoupling><Provider>K</Provider><Product>P</Product><BlueprintID>C\\c.xml</BlueprintID></FrontCoupling><BogieAudioControlName>K\\P\\Audio\\B</BogieAudioControlName></a>";
        let r = used_files_report(x, "K", "P", |p| p.ends_with("g.GeoPcDx"));
        assert!(r.starts_with("Files used:-\r\n"));
        assert!(r.contains("K\\P\\RailVehicles\\g.GeoPcDx\r\n"));
        assert!(r.contains("MISSING:  K\\P\\C\\c.xml"));
        assert!(r.contains("MISSING:  K\\P\\Audio\\B.proxyxml"));
        assert!(references_blueprint(x, "k", "p", "c\\c.bin"));
        assert!(!references_blueprint(x, "k", "p", "c\\d.xml"));
    }

    #[test]
    fn delete_guard() {
        let r = delete_selected_folders(Path::new("C:/nope/Assets"), &[PathBuf::from("C:/nope/Assets"), PathBuf::from("C:/nope/Assets/Kuju"), PathBuf::from("C:/other/x/y")]);
        assert!(r.iter().all(|(_, e)| e.is_err()));
    }

    #[test]
    fn print_cmd() {
        let (p, a) = print_list_command(Path::new("C:/t/list.csv"));
        assert_eq!(p, "cmd");
        assert_eq!(&a[..3], ["/c", "start", ""]);
    }
}
