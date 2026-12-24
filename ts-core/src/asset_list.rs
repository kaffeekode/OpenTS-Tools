//! The asset list of the "Build List of Assets" window (Asset Editor): "Add to List" (scan a folder tree for `.bin`
//! assets), columns Provider / Product / Path / Name / In Scene / Category / Blueprint, filter and Find, selection set,
//! Save/Load List (CSV), Clear List, Find Zero Length Files and Display Child Entries.
//!
//! Behaviour not verified against a real RailWorks run. Decisions:
//! * Row layout follows `stock_index` (`Path` relative to the product folder, backslashes). Rows come in two steps: [`scan_folder`]
//!   lists the `.bin` files cheaply (Name = file stem, no serz) and [`classify_row`] fills Name/In Scene/Category/Blueprint from the
//!   converted XML (engines/wagons exactly like `stock_index::classify`, other blueprints: first `<Category>` text and the
//!   `c...Blueprint` root).
//! * "Rolling Stock Only" = after classification keep only engine/wagon blueprints, "Exclude PreLoad" = skip any path
//!   component named `PreLoad` (case-insensitive). The "Default folders" checkbox is not reproduced.
//! * "Add to List" takes a file pattern (`*.bin;*.xml`, see [`FileFilter`]; default `*.bin`); the Category column is first filled from
//!   the path (`RailVehicles\Engine`, `Scenery` ...) and replaced by the blueprint's own category once the file is classified
//!   (only `.bin` files are classified).
//! * List CSV: header `Provider,Product,Path,Name,In Scene,Category,Blueprint`, RFC-4180-like quoting, CRLF.
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::editor::open_document;
use crate::asset_files::{category_of_path, FileFilter};
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssetRow {
    pub provider: String,
    pub product: String,
    /// Relative to the product folder, backslashes, with `.bin`.
    pub path: String,
    pub name: String,
    pub in_scene: String,
    pub category: String,
    pub blueprint: String,
}

impl AssetRow {
    /// Absolute path of the `.bin` below the `Assets` folder.
    pub fn abs(&self, assets: &Path) -> PathBuf {
        let mut p = assets.join(&self.provider).join(&self.product);
        for part in self.path.split('\\').filter(|s| !s.is_empty()) {
            p.push(part);
        }
        p
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScanOptions {
    pub exclude_preload: bool,
}

fn files_below(dir: &Path, filter: &FileFilter, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            files_below(&p, filter, out);
        } else {
            let len = if filter.needs_len() { e.metadata().ok().map(|m| m.len()) } else { None };
            if filter.matches(&e.file_name().to_string_lossy(), len) {
                out.push(p);
            }
        }
    }
}

/// "Add to List" step 1: every `.bin` below `folder`, which must lie inside `assets` (`Assets\<Provider>\<Product>\...`).
/// Files directly in a provider or product folder (no product) are skipped.
pub fn scan_folder(assets: &Path, folder: &Path, opts: ScanOptions) -> Vec<AssetRow> {
    scan_folder_filtered(assets, folder, opts, &FileFilter::default())
}

/// Like [`scan_folder`] for the files that match `filter` (`*.bin;*.xml`, see [`FileFilter`]). The category of a row is
/// first derived from its path (`RailVehicles\Engine`, `Scenery`, ...); [`classify_row`] replaces it by the blueprint's own.
pub fn scan_folder_filtered(assets: &Path, folder: &Path, opts: ScanOptions, filter: &FileFilter) -> Vec<AssetRow> {
    let mut bins = Vec::new();
    files_below(folder, filter, &mut bins);
    let mut rows = Vec::new();
    for bin in bins {
        let Ok(rel) = bin.strip_prefix(assets) else { continue };
        let comps: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        if comps.len() < 3 {
            continue;
        }
        if opts.exclude_preload && comps[..comps.len() - 1].iter().any(|c| c.eq_ignore_ascii_case("PreLoad")) {
            continue;
        }
        let stem = bin.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        rows.push(AssetRow {
            provider: comps[0].clone(),
            product: comps[1].clone(),
            path: comps[2..].join("\\"),
            name: stem,
            category: category_of_path(&comps[2..].join("\\")),
            ..Default::default()
        });
    }
    rows
}

/// Details read from a converted blueprint XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub name: Option<String>,
    pub in_scene: String,
    pub category: String,
    pub blueprint: String,
    pub is_stock: bool,
}

fn text_of(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut at = 0;
    loop {
        let p = at + xml.get(at..)?.find(&open)?;
        let after = p + open.len();
        if matches!(xml.as_bytes().get(after), Some(b' ' | b'>')) {
            let gt = xml[after..].find('>')? + after + 1;
            if xml.as_bytes()[gt - 2] == b'/' {
                return Some(String::new());
            }
            let end = xml[gt..].find('<')? + gt;
            return Some(xml[gt..end].trim().to_string());
        }
        at = after;
    }
}

/// Pure classification of a converted XML (see module docs).
pub fn details_from_xml(xml: &str) -> Details {
    let in_scene = if crate::asset_edit::valid_in_scenarios(xml) == Some(false) { "No" } else { "Yes" }.to_string();
    let name = xml
        .find("<DisplayName>")
        .and_then(|d| text_of(&xml[d..], "English"))
        .filter(|n| !n.is_empty());
    if let Some((category, root)) = crate::stock_index::classify(xml) {
        return Details { name, in_scene, category, blueprint: root.to_string(), is_stock: true };
    }
    let blueprint = xml
        .match_indices("<c")
        .filter_map(|(i, _)| {
            let end = xml[i + 1..].find(|c: char| !(c.is_alphanumeric() || c == '_'))? + i + 1;
            let tag = &xml[i + 1..end];
            tag.ends_with("Blueprint").then(|| tag[1..].to_string())
        })
        .next()
        .unwrap_or_default();
    Details { name, in_scene, category: text_of(xml, "Category").unwrap_or_default(), blueprint, is_stock: false }
}

/// "Add to List" step 2: fills the row from the converted file. Returns whether it is rolling stock.
/// Rows whose conversion fails keep their scan values and report `false`.
pub fn classify_row(row: &mut AssetRow, assets: &Path, serz: &Path, work: &Path) -> bool {
    if !row.path.to_lowercase().ends_with(".bin") {
        return false;
    }
    let Ok(xml) = open_document(&row.abs(assets), serz, work) else { return false };
    let d = details_from_xml(&xml);
    if let Some(n) = d.name {
        row.name = n;
    }
    row.in_scene = d.in_scene;
    if !d.category.is_empty() {
        row.category = d.category;
    }
    row.blueprint = d.blueprint;
    d.is_stock
}

/// Case-insensitive substring filter over all columns; returns the matching row indices (all rows for an empty filter).
pub fn filter_indices(rows: &[AssetRow], text: &str) -> Vec<usize> {
    let t = text.trim().to_lowercase();
    rows.iter()
        .enumerate()
        .filter(|(_, r)| {
            t.is_empty()
                || [&r.provider, &r.product, &r.path, &r.name, &r.in_scene, &r.category, &r.blueprint]
                    .iter()
                    .any(|f| f.to_lowercase().contains(&t))
        })
        .map(|(i, _)| i)
        .collect()
}

/// "Find": the next row after `after` (wrapping around) in `visible` whose Name/Path contains `text`.
pub fn find_next(rows: &[AssetRow], visible: &[usize], text: &str, after: Option<usize>) -> Option<usize> {
    let t = text.trim().to_lowercase();
    if t.is_empty() || visible.is_empty() {
        return None;
    }
    let start = after.and_then(|a| visible.iter().position(|&v| v == a)).map(|p| p + 1).unwrap_or(0);
    (0..visible.len())
        .map(|k| visible[(start + k) % visible.len()])
        .find(|&i| rows[i].name.to_lowercase().contains(&t) || rows[i].path.to_lowercase().contains(&t))
}

/// Selection set over row indices (Select All / Unselect All / Show All keep it in step with the list).
#[derive(Debug, Default, Clone)]
pub struct Selection(pub BTreeSet<usize>);

impl Selection {
    pub fn select_all(&mut self, visible: &[usize]) {
        self.0.extend(visible.iter().copied());
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn toggle(&mut self, i: usize) {
        if !self.0.remove(&i) {
            self.0.insert(i);
        }
    }
    pub fn contains(&self, i: usize) -> bool {
        self.0.contains(&i)
    }
    /// "Delete Selected" (list only, no file is touched): removes the selected rows; the selection becomes empty.
    pub fn remove_from(&mut self, rows: &mut Vec<AssetRow>) {
        let sel = std::mem::take(&mut self.0);
        let mut i = 0;
        rows.retain(|_| {
            let keep = !sel.contains(&i);
            i += 1;
            keep
        });
    }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\r', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

const HEADER: &str = "Provider,Product,Path,Name,In Scene,Category,Blueprint";

/// "Save List".
pub fn to_csv(rows: &[AssetRow]) -> String {
    let mut lines = vec![HEADER.to_string()];
    for r in rows {
        let f = [&r.provider, &r.product, &r.path, &r.name, &r.in_scene, &r.category, &r.blueprint];
        lines.push(f.iter().map(|s| csv_field(s)).collect::<Vec<_>>().join(","));
    }
    lines.join("\r\n")
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut q = false;
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match (c, q) {
            ('"', true) if it.peek() == Some(&'"') => {
                cur.push('"');
                it.next();
            }
            ('"', _) => q = !q,
            (',', false) => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// "Load List": accepts our own CSV (with or without header) and `stock_index`'s `index.csv` lines
/// (`Provider,Product,Path,Name,Yes,Category,Blueprint, N` -> In Scene "Yes"). Quoted fields may not contain line breaks.
pub fn from_csv(text: &str) -> Vec<AssetRow> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(parse_csv_line)
        .filter(|f| f.len() >= 7 && !(f[0] == "Provider" && f[1] == "Product"))
        .map(|f| AssetRow {
            provider: f[0].clone(),
            product: f[1].clone(),
            path: f[2].clone(),
            name: f[3].clone(),
            in_scene: f[4].clone(),
            category: f[5].clone(),
            blueprint: f[6].trim().to_string(),
        })
        .collect()
}

pub fn save_list(path: &Path, rows: &[AssetRow]) -> Result<()> {
    fs::write(path, to_csv(rows))?;
    Ok(())
}

pub fn load_list(path: &Path) -> Result<Vec<AssetRow>> {
    let bytes = fs::read(path)?;
    Ok(from_csv(&String::from_utf8_lossy(&bytes)))
}

/// "Find Zero Length Files": every empty file below `folder`.
pub fn find_zero_length(folder: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
        for e in entries {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if e.metadata().is_ok_and(|m| m.len() == 0) {
                out.push(p);
            }
        }
    }
    let mut v = Vec::new();
    walk(folder, &mut v);
    v
}

/// One `<cEntityContainerBlueprint-sChild>` of an asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildEntry {
    pub child_name: String,
    /// `Provider\Product\BlueprintID`.
    pub blueprint: String,
}

/// "Display Child Entries": the children of the blueprint's `<Children>` block (nothing if empty or absent).
pub fn child_entries(xml: &str) -> Vec<ChildEntry> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(p) = xml[at..].find("<cEntityContainerBlueprint-sChild") {
        let start = at + p;
        let end = xml[start..].find("</cEntityContainerBlueprint-sChild>").map(|e| e + start).unwrap_or(xml.len());
        let block = &xml[start..end];
        out.push(ChildEntry {
            child_name: text_of(block, "ChildName").unwrap_or_default(),
            blueprint: [text_of(block, "Provider"), text_of(block, "Product"), text_of(block, "BlueprintID")]
                .into_iter()
                .map(|s| s.unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\\"),
        });
        at = end.max(start + 1);
    }
    out
}

/// File wrapper for [`child_entries`].
pub fn child_entries_file(bin: &Path, serz: &Path, work: &Path) -> Result<Vec<ChildEntry>> {
    Ok(child_entries(&open_document(bin, serz, work)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(n: &str) -> AssetRow {
        AssetRow { provider: "P".into(), product: "Q".into(), path: format!("RailVehicles\\{n}.bin"), name: format!("N, \"{n}\""), in_scene: "Yes".into(), category: "Diesel".into(), blueprint: "EngineBlueprint".into() }
    }

    #[test]
    fn csv_round_trip_with_quotes() {
        let rows = vec![row("a"), row("b")];
        assert_eq!(from_csv(&to_csv(&rows)), rows);
    }

    #[test]
    fn loads_stock_index_lines() {
        let r = from_csv("P,Q,a\\b.bin,P - b,Yes,Diesel,EngineBlueprint, 1");
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].blueprint.as_str(), r[0].in_scene.as_str()), ("EngineBlueprint", "Yes"));
    }

    #[test]
    fn filter_find_selection() {
        let mut rows = vec![row("alpha"), row("beta"), row("gamma")];
        assert_eq!(filter_indices(&rows, "ta"), vec![1]);
        assert_eq!(filter_indices(&rows, ""), vec![0, 1, 2]);
        assert_eq!(find_next(&rows, &[0, 1, 2], "a", Some(2)), Some(0));
        assert_eq!(find_next(&rows, &[0, 1, 2], "zzz", None), None);
        let mut s = Selection::default();
        s.select_all(&[0, 2]);
        s.toggle(1);
        s.toggle(0);
        s.remove_from(&mut rows);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].path.contains("alpha"));
    }

    #[test]
    fn scans_and_classifies() {
        let base = std::env::temp_dir().join(format!("ts_alist_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let assets = base.join("Assets");
        fs::create_dir_all(assets.join("Prov").join("Prod").join("RailVehicles").join("Engine")).unwrap();
        fs::create_dir_all(assets.join("Prov").join("Prod").join("PreLoad")).unwrap();
        fs::write(assets.join("Prov").join("Prod").join("RailVehicles").join("Engine").join("E.bin"), b"x").unwrap();
        fs::write(assets.join("Prov").join("Prod").join("PreLoad").join("c.bin"), b"").unwrap();
        fs::write(assets.join("Prov").join("top.bin"), b"x").unwrap();
        let rows = scan_folder(&assets, &assets, ScanOptions::default());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].path, "RailVehicles\\Engine\\E.bin");
        assert_eq!(rows[1].abs(&assets), assets.join("Prov").join("Prod").join("RailVehicles").join("Engine").join("E.bin"));
        assert_eq!(scan_folder(&assets, &assets, ScanOptions { exclude_preload: true }).len(), 1);
        assert_eq!(find_zero_length(&assets).len(), 1);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scans_by_pattern_and_derives_the_category() {
        let base = std::env::temp_dir().join(format!("ts_alist_pat_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let assets = base.join("Assets");
        let prod = assets.join("P").join("Q");
        fs::create_dir_all(prod.join("RailVehicles").join("Wagon")).unwrap();
        fs::create_dir_all(prod.join("Scenery")).unwrap();
        fs::write(prod.join("RailVehicles").join("Wagon").join("W.bin"), b"x").unwrap();
        fs::write(prod.join("RailVehicles").join("Wagon").join("W.bin.bak"), b"x").unwrap();
        fs::write(prod.join("Scenery").join("S.xml"), b"x").unwrap();
        fs::write(prod.join("Scenery").join("E.cost"), b"").unwrap();
        let opts = ScanOptions::default();
        let rows = scan_folder(&assets, &assets, opts);
        assert_eq!((rows.len(), rows[0].category.as_str()), (1, "RailVehicles\\Wagon"));
        let xml = scan_folder_filtered(&assets, &assets, opts, &FileFilter::parse("*.bin;*.xml"));
        assert_eq!(xml.iter().map(|r| r.category.as_str()).collect::<Vec<_>>(), vec!["RailVehicles\\Wagon", "Scenery"]);
        assert_eq!(scan_folder_filtered(&assets, &assets, opts, &FileFilter::parse("*.bak*")).len(), 1);
        let empty = scan_folder_filtered(&assets, &assets, opts, &FileFilter::parse("=0"));
        assert_eq!((empty.len(), empty[0].path.as_str()), (1, "Scenery\\E.cost"));
        // non-.bin rows are not converted
        let mut r = xml[1].clone();
        assert!(!classify_row(&mut r, &assets, Path::new("none.exe"), &base));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn details_and_children() {
        let x = "<cEngineBlueprint><EngineType d:type=\"cDeltaString\">Diesel</EngineType><DisplayName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">Foo</English></Localisation-cUserLocalisedString></DisplayName><ValidInScenarios d:type=\"x\">eFalse</ValidInScenarios><Children><cEntityContainerBlueprint-sChild><ChildName d:type=\"cDeltaString\">HeadLamp</ChildName><Provider d:type=\"cDeltaString\">Kuju</Provider><Product d:type=\"cDeltaString\">RS</Product><BlueprintID d:type=\"cDeltaString\">a\\b.bin</BlueprintID></cEntityContainerBlueprint-sChild></Children>";
        let d = details_from_xml(x);
        assert_eq!((d.name.as_deref(), d.category.as_str(), d.in_scene.as_str(), d.is_stock), (Some("Foo"), "Diesel", "No", true));
        let c = child_entries(x);
        assert_eq!(c, vec![ChildEntry { child_name: "HeadLamp".into(), blueprint: "Kuju\\RS\\a\\b.bin".into() }]);
        let s = details_from_xml("<cSceneryBlueprint><Category d:type=\"cDeltaString\">Tree</Category>");
        assert_eq!((s.blueprint.as_str(), s.category.as_str(), s.is_stock), ("SceneryBlueprint", "Tree", false));
    }
}
