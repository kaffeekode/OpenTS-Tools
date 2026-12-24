//! The scenario grid of a route (sortable table: start time, driven locomotive, `.ap` marker, name, type, folder),
//! its CSV file, and removing scenario folders that have no `Scenario.bin`.
//!
//! The start time is `<StartTime>` of `ScenarioProperties.xml`; the driven locomotive needs `Scenario.bin`
//! (converted with `serz64`): the player's consist and its `<DriverEngineIndex>`, the 0-based number among the consist's
//! `cEngine` vehicles (see `scenario_consists::set_driven_engine`).

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use crate::error::{Error, Result};
use crate::route::BlueprintRef;
use crate::scenario_consists::{consist_span, element, parse_scenario_consists, VehicleKind};

fn plain_folder(folder: &str) -> bool {
    !folder.is_empty() && folder != "." && folder != ".." && !folder.contains(['\\', '/', ':'])
}

/// What the grid knows about one scenario beyond the list entry.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GridInfo {
    /// `<StartTime>` of `ScenarioProperties.xml`, seconds after midnight.
    pub start: Option<f32>,
    /// File name (without folders and `.xml`) of the locomotive the player drives; `None` when the scenario has no
    /// player train, no `Scenario.bin`, or the stored index points at no locomotive.
    pub driven: Option<String>,
    /// The scenario is only in an `.ap` file (no loose `ScenarioProperties.xml`).
    pub packed: bool,
}

/// The file name of a blueprint id without folders and a trailing `.xml` (any case).
pub fn blueprint_stem(id: &str) -> &str {
    let file = id.rsplit(['\\', '/']).next().unwrap_or("");
    let cut = file.len().saturating_sub(4);
    match file.get(cut..) {
        Some(ext) if cut > 0 && ext.eq_ignore_ascii_case(".xml") => &file[..cut],
        _ => file,
    }
}

/// The locomotive the player drives in the converted XML of a `Scenario.bin`: the engine of the player's consist that
/// `<DriverEngineIndex>` names (0-based among its engines).
pub fn driven_engine(xml: &str) -> Option<BlueprintRef> {
    let list = parse_scenario_consists(xml);
    let c = list.iter().find(|c| c.is_player)?;
    let (a, b) = consist_span(xml, c.index)?;
    let block = &xml[a..b];
    if block.matches("<DriverEngineIndex").count() != 1 {
        return None;
    }
    let index: usize = element(block, "DriverEngineIndex", 0)?.0.trim().parse().ok()?;
    c.vehicles.iter().filter(|v| v.kind == VehicleKind::Engine).nth(index).map(|v| v.blueprint.clone())
}

/// Text of `ScenarioProperties.xml` of scenario `folder`: the loose file, else the entry in one of the route's `.ap` files.
pub fn properties_text(route_dir: &Path, folder: &str) -> Option<String> {
    if !plain_folder(folder) {
        return None;
    }
    if let Ok(t) = fs::read_to_string(route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml")) {
        return Some(t);
    }
    let want = format!("scenarios/{}/scenarioproperties.xml", folder.to_ascii_lowercase());
    for ap in crate::tools::list_ap_files(route_dir) {
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            let Ok(name) = entry.name().map(|n| n.replace('\\', "/").to_ascii_lowercase()) else { continue };
            if name == want {
                let mut text = String::new();
                return entry.read_to_string(&mut text).ok().map(|_| text);
            }
        }
    }
    None
}

/// Loads the grid data of one scenario (reads `Scenario.bin`, which takes a moment: run it in the background).
/// A scenario whose `Scenario.bin` cannot be read still gets its start time.
pub fn grid_info(route_dir: &Path, folder: &str, serz: &Path, work: &Path) -> GridInfo {
    let packed = !route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml").is_file();
    let start = properties_text(route_dir, folder).and_then(|t| crate::scenario_props::start_time(&t));
    let driven = (|| -> Result<Option<String>> {
        let bytes = crate::scenario_consists::read_scenario_bin(route_dir, folder)?;
        fs::create_dir_all(work)?;
        let source = work.join("Scenario.bin");
        fs::write(&source, bytes)?;
        let xml_path = crate::editor::convert_to_xml(serz, &source, &work.join("scenario.xml"))?;
        let xml = String::from_utf8_lossy(&fs::read(xml_path)?).into_owned();
        Ok(driven_engine(&xml).map(|b| blueprint_stem(&b.id).to_string()))
    })()
    .unwrap_or(None);
    GridInfo { start, driven, packed }
}

/// A row of the grid.
#[derive(Debug, Clone, PartialEq)]
pub struct GridRow {
    pub folder: String,
    pub name: String,
    /// The class text as the list shows it (German label).
    pub class: String,
    /// `None` while not loaded yet.
    pub info: Option<GridInfo>,
}

/// The columns of the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridCol {
    Start,
    Driven,
    Packed,
    #[default]
    Name,
    Class,
    Folder,
}

/// Sorts `rows` by `col`; rows without data in that column (not loaded, no start time, no driven locomotive) stay at the
/// bottom in both directions. Equal rows follow by name, then folder.
pub fn sort_rows(rows: &mut [GridRow], col: GridCol, ascending: bool) {
    fn key_cmp(a: &GridRow, b: &GridRow, col: GridCol) -> Option<Ordering> {
        let (ia, ib) = (a.info.as_ref(), b.info.as_ref());
        match col {
            GridCol::Start => {
                let (sa, sb) = (ia.and_then(|i| i.start), ib.and_then(|i| i.start));
                match (sa, sb) {
                    (Some(x), Some(y)) => Some(x.total_cmp(&y)),
                    _ => None,
                }
            }
            GridCol::Driven => match (ia.and_then(|i| i.driven.as_ref()), ib.and_then(|i| i.driven.as_ref())) {
                (Some(x), Some(y)) => Some(x.to_lowercase().cmp(&y.to_lowercase())),
                _ => None,
            },
            GridCol::Packed => match (ia, ib) {
                (Some(x), Some(y)) => Some(x.packed.cmp(&y.packed)),
                _ => None,
            },
            GridCol::Name => Some(a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            GridCol::Class => Some(a.class.to_lowercase().cmp(&b.class.to_lowercase())),
            GridCol::Folder => Some(a.folder.to_lowercase().cmp(&b.folder.to_lowercase())),
        }
    }
    let known = |r: &GridRow| match col {
        GridCol::Start => r.info.as_ref().is_some_and(|i| i.start.is_some()),
        GridCol::Driven => r.info.as_ref().is_some_and(|i| i.driven.is_some()),
        GridCol::Packed => r.info.is_some(),
        _ => true,
    };
    rows.sort_by(|a, b| {
        match (known(a), known(b)) {
            (false, true) => return Ordering::Greater,
            (true, false) => return Ordering::Less,
            (false, false) => {}
            (true, true) => {
                let o = key_cmp(a, b, col).unwrap_or(Ordering::Equal);
                let o = if ascending { o } else { o.reverse() };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
        (a.name.to_lowercase(), &a.folder).cmp(&(b.name.to_lowercase(), &b.folder))
    });
}

/// Header line of the grid CSV.
pub const CSV_HEADER: &str = "Start,DrivenLoco,Packed,Name,Type,Folder";

/// One CSV line per row (`HH:MM:SS`, driven locomotive, `1`/`0` for packed, name, type, folder; commas inside a text
/// become spaces; unknown cells stay empty).
pub fn csv_rows(rows: &[GridRow]) -> Vec<String> {
    let clean = |t: &str| t.replace(',', " ");
    rows.iter()
        .map(|r| {
            let i = r.info.as_ref();
            format!(
                "{},{},{},{},{},{}",
                i.and_then(|i| i.start).map(crate::scenario_props::format_clock).unwrap_or_default(),
                clean(i.and_then(|i| i.driven.as_deref()).unwrap_or("")),
                i.map(|i| if i.packed { "1" } else { "0" }).unwrap_or(""),
                clean(&r.name),
                clean(&r.class),
                clean(&r.folder)
            )
        })
        .collect()
}

/// Reads a file written by `write_csv` with [`CSV_HEADER`] (a line may be wrapped in quotes as a whole): the data per
/// folder. Lines of other shape are skipped.
pub fn parse_csv(text: &str) -> Vec<(String, GridInfo)> {
    let mut out = Vec::new();
    for (n, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        let line = line.strip_prefix('"').and_then(|l| l.strip_suffix('"')).map(|l| l.replace("\"\"", "\"")).unwrap_or_else(|| line.to_string());
        if n == 0 {
            if line != CSV_HEADER {
                return out;
            }
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() != 6 || cols[5].is_empty() {
            continue;
        }
        let start = if cols[0].is_empty() { None } else { crate::scenario_props::parse_clock(cols[0]) };
        let driven = (!cols[1].is_empty()).then(|| cols[1].to_string());
        let packed = match cols[2] {
            "1" => true,
            "0" => false,
            _ => continue,
        };
        out.push((cols[5].to_string(), GridInfo { start, driven, packed }));
    }
    out
}

// ------------------------------------------------------------------------------ empty scenarios

/// Does an `.ap` file of the route hold `Scenarios/<folder>/Scenario.bin`?
fn ap_has_scenario_bin(route_dir: &Path, folder: &str) -> bool {
    let want = format!("scenarios/{}/scenario.bin", folder.to_ascii_lowercase());
    for ap in crate::tools::list_ap_files(route_dir) {
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(zip) = zip::ZipArchive::new(file) else { continue };
        if zip.file_names().any(|n| n.is_ok_and(|n| n.replace('\\', "/").to_ascii_lowercase() == want)) {
            return true;
        }
    }
    false
}

/// A scenario folder without `Scenario.bin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyScenario {
    pub folder: String,
    /// Files inside it.
    pub files: usize,
}

/// The loose scenario folders of the route that have no `Scenario.bin` (loose and in no `.ap` file of the route), sorted
/// by folder. The game leaves them when the consists of a scenario are removed in the world editor.
pub fn find_empty_scenarios(route_dir: &Path) -> Vec<EmptyScenario> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(route_dir.join("Scenarios")) else { return out };
    let mut aps: Option<bool> = None;
    for e in rd.flatten() {
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        let folder = e.file_name().to_string_lossy().into_owned();
        if !plain_folder(&folder) || path.join("Scenario.bin").exists() {
            continue;
        }
        // only look into the archives when there is a candidate at all
        let has_ap = *aps.get_or_insert_with(|| !crate::tools::list_ap_files(route_dir).is_empty());
        if has_ap && ap_has_scenario_bin(route_dir, &folder) {
            continue;
        }
        let files = walkdir::WalkDir::new(&path).into_iter().flatten().filter(|x| x.file_type().is_file()).count();
        out.push(EmptyScenario { folder, files });
    }
    out.sort_by(|a, b| a.folder.cmp(&b.folder));
    out
}

/// Deletes the listed folders (each must still have no `Scenario.bin`, loose or packed) and returns the folders removed
/// and the failures. Nothing is overwritten, so there is no backup.
pub fn remove_empty_scenarios(route_dir: &Path, folders: &[String]) -> (Vec<String>, Vec<(String, String)>) {
    let still: Vec<String> = find_empty_scenarios(route_dir).into_iter().map(|e| e.folder).collect();
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for f in folders {
        if !still.contains(f) {
            failed.push((f.clone(), "hat inzwischen eine Scenario.bin oder gibt es nicht mehr".to_string()));
            continue;
        }
        match crate::tools::delete_scenario(route_dir, f) {
            Ok(()) => done.push(f.clone()),
            Err(Error::Io(e)) => failed.push((f.clone(), e.to_string())),
            Err(e) => failed.push((f.clone(), e.to_string())),
        }
    }
    (done, failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn consist(player: bool, index: &str, engines: &[&str]) -> String {
        let ent = |id: &str, kind: &str| format!("<cOwnedEntity><Component><{kind}/></Component><BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>RailVehicles\\{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID></cOwnedEntity>");
        let mut v = String::new();
        for (i, e) in engines.iter().enumerate() {
            v.push_str(&ent(e, "cEngine"));
            if i == 0 {
                v.push_str(&ent("wagon.xml", "cWagon"));
            }
        }
        format!("<cConsist><RailVehicles>{v}</RailVehicles><Driver><cDriver><PlayerDriver>{}</PlayerDriver></cDriver></Driver><DriverEngineIndex>{index}</DriverEngineIndex></cConsist>", if player { 1 } else { 0 })
    }

    #[test]
    fn the_driven_engine_is_counted_among_engines_only() {
        let xml = format!("<r>{}{}</r>", consist(false, "0", &["ai.xml"]), consist(true, "1", &["Front.XML", "Rear.xml"]));
        assert_eq!(driven_engine(&xml).map(|b| blueprint_stem(&b.id).to_string()), Some("Rear".to_string()));
        let first = format!("<r>{}</r>", consist(true, "0", &["Front.XML", "Rear.xml"]));
        assert_eq!(driven_engine(&first).map(|b| b.id), Some("RailVehicles\\Front.XML".to_string()));
    }

    #[test]
    fn no_driven_engine_without_player_or_with_bad_index() {
        assert!(driven_engine(&format!("<r>{}</r>", consist(false, "0", &["a.xml"]))).is_none());
        assert!(driven_engine(&format!("<r>{}</r>", consist(true, "5", &["a.xml"]))).is_none());
        assert!(driven_engine(&format!("<r>{}</r>", consist(true, "x", &["a.xml"]))).is_none());
        assert!(driven_engine("<r/>").is_none());
    }

    #[test]
    fn stems() {
        assert_eq!(blueprint_stem("RailVehicles\\Diesel\\Class66.XML"), "Class66");
        assert_eq!(blueprint_stem("a/b/Loc_1600.xml"), "Loc_1600");
        assert_eq!(blueprint_stem("noext"), "noext");
    }

    fn row(folder: &str, name: &str, start: Option<f32>, driven: Option<&str>, packed: bool, loaded: bool) -> GridRow {
        GridRow { folder: folder.into(), name: name.into(), class: "Standard".into(), info: loaded.then(|| GridInfo { start, driven: driven.map(String::from), packed }) }
    }

    fn folders(rows: &[GridRow]) -> Vec<&str> {
        rows.iter().map(|r| r.folder.as_str()).collect()
    }

    #[test]
    fn sorts_every_column_and_keeps_unknown_at_the_bottom() {
        let mut rows = vec![
            row("a", "Bravo", Some(3600.0), Some("Zeta"), true, true),
            row("b", "alpha", Some(100.0), None, false, true),
            row("c", "Charlie", None, Some("beta"), false, true),
            row("d", "Delta", Some(7200.0), Some("Alpha"), false, false),
        ];
        sort_rows(&mut rows, GridCol::Start, true);
        assert_eq!(folders(&rows), vec!["b", "a", "c", "d"]);
        sort_rows(&mut rows, GridCol::Start, false);
        assert_eq!(folders(&rows), vec!["a", "b", "c", "d"], "no start time: still at the bottom");
        sort_rows(&mut rows, GridCol::Driven, true);
        assert_eq!(folders(&rows), vec!["c", "a", "b", "d"]);
        sort_rows(&mut rows, GridCol::Packed, false);
        assert_eq!(folders(&rows), vec!["a", "b", "c", "d"]);
        sort_rows(&mut rows, GridCol::Name, true);
        assert_eq!(folders(&rows), vec!["b", "a", "c", "d"]);
        sort_rows(&mut rows, GridCol::Name, false);
        assert_eq!(folders(&rows), vec!["d", "c", "a", "b"]);
        sort_rows(&mut rows, GridCol::Folder, false);
        assert_eq!(folders(&rows), vec!["d", "c", "b", "a"]);
        sort_rows(&mut rows, GridCol::Class, true);
        assert_eq!(folders(&rows), vec!["b", "a", "c", "d"], "equal classes follow by name");
    }

    #[test]
    fn csv_round_trip() {
        let rows = vec![row("f1", "A, B", Some(28800.0), Some("Loc,1"), true, true), row("f2", "C", None, None, false, true), row("f3", "D", None, None, false, false)];
        let lines = csv_rows(&rows);
        assert_eq!(lines[0], "08:00:00,Loc 1,1,A  B,Standard,f1");
        assert_eq!(lines[2], ",,,D,Standard,f3");
        // as write_csv writes it: BOM, header, every line in quotes
        let text = format!("\u{feff}{CSV_HEADER}\r\n{}\r\n", lines.iter().map(|l| format!("\"{l}\"")).collect::<Vec<_>>().join("\r\n"));
        let back = parse_csv(&text);
        assert_eq!(back.len(), 2, "a row that was not loaded has no data to bring back");
        assert_eq!(back[0], ("f1".to_string(), GridInfo { start: Some(28800.0), driven: Some("Loc 1".into()), packed: true }));
        assert_eq!(back[1], ("f2".to_string(), GridInfo { start: None, driven: None, packed: false }));
        assert!(parse_csv("wrong\r\nx,y").is_empty());
    }

    #[test]
    fn finds_and_removes_only_folders_without_scenario_bin() {
        let root = std::env::temp_dir().join("ts-tools-grid-empty-test");
        let _ = fs::remove_dir_all(&root);
        let s = root.join("Scenarios");
        for (f, files) in [("full", vec!["Scenario.bin", "ScenarioProperties.xml"]), ("empty1", vec!["ScenarioProperties.xml"]), ("empty2", vec!["ScenarioProperties.xml", "CurrentSave.bin"])] {
            fs::create_dir_all(s.join(f)).unwrap();
            for n in files {
                fs::write(s.join(f).join(n), b"x").unwrap();
            }
        }
        // a packed Scenario.bin keeps a loose folder with only the properties from being "empty"
        fs::create_dir_all(s.join("packed")).unwrap();
        fs::write(s.join("packed").join("ScenarioProperties.xml"), b"x").unwrap();
        {
            use std::io::Write;
            let mut z = zip::ZipWriter::new(File::create(root.join("x.ap")).unwrap());
            z.start_file("Scenarios/packed/Scenario.bin", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"b").unwrap();
            z.finish().unwrap();
        }
        let found = find_empty_scenarios(&root);
        assert_eq!(found, vec![EmptyScenario { folder: "empty1".into(), files: 1 }, EmptyScenario { folder: "empty2".into(), files: 2 }]);
        let (done, failed) = remove_empty_scenarios(&root, &["empty1".into(), "full".into(), "..".into()]);
        assert_eq!(done, vec!["empty1".to_string()]);
        assert_eq!(failed.len(), 2);
        assert!(s.join("full").join("Scenario.bin").is_file() && s.join("empty2").is_dir() && !s.join("empty1").exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// Opt-in: the grid data of a real scenario with a player train (`TS_RAILWORKS`).
    #[test]
    fn real_scenario_grid_info() {
        let Some(rw) = crate::testenv::railworks() else { return };
        let dir = rw.join("Content").join("Routes").join("00000001-0000-0000-0000-000000000000");
        let folder = "89dd2230-1c44-4a68-b4b6-2a841cba81be";
        if !dir.join("Scenarios").join(folder).join("Scenario.bin").is_file() {
            return;
        }
        let info = grid_info(&dir, folder, &rw.join("serz64.exe"), &std::env::temp_dir().join("ts-tools-grid-test"));
        assert!(info.start.is_some_and(|s| (0.0..86400.0).contains(&s)), "{info:?}");
        assert!(!info.packed);
        assert!(info.driven.as_deref().is_some_and(|d| !d.is_empty()), "{info:?}");
        // the packed marker follows the loose properties file
        assert!(grid_info(&dir, "no-such-folder", &rw.join("serz64.exe"), &std::env::temp_dir().join("ts-tools-grid-test")).packed);
    }
}
