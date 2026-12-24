//! "List Items used by selected Scenario(s)": every blueprint (Provider / Product /
//! BlueprintID) a scenario refers to, not only the missing ones.
//!
//! Sources per scenario folder: all `.bin` and `.xml` files of `Scenarios\<folder>\` (loose files and entries of the
//! route's `.ap` archives), i.e. `ScenarioProperties.xml` (weather, service/loco blueprints), `Scenario.bin` (consists,
//! vehicles, markers' entities), `InitialSave.bin`, `ScenarioNetworkProperties.bin`. Binary files are read directly
//! (`serz_read::blueprint_refs`, `serz64` only as fallback), the reference extraction is the one the missing-items check
//! uses (`route::extract_blueprints`), so both lists agree. If an asset index is given, each row says whether the
//! file exists (`ts_core::missing_blueprints`, same rule as the check).
//!
//! Behaviour not verified against a real RailWorks run: the column layout/sort order is our own,
//! `Scenario, Folder, Provider, Product, BlueprintID, Status`, sorted per scenario by path.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::assets::AssetIndex;
use crate::error::{Error, Result};
use crate::route::{extract_blueprints, BlueprintRef};

/// One used item of a scenario.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRow {
    pub folder: String,
    pub scenario: String,
    pub item: BlueprintRef,
    /// `Some(true)` installed, `Some(false)` missing, `None` not checked (no index given).
    pub installed: Option<bool>,
}

fn is_ext(p: &str, ext: &str) -> bool {
    p.to_ascii_lowercase().ends_with(ext)
}

/// Blueprint references of one file's bytes (`name` decides bin/xml).
fn refs_of(name: &str, bytes: &[u8], serz: &Path, work: &Path, n: usize) -> Vec<BlueprintRef> {
    if is_ext(name, ".xml") {
        return extract_blueprints(&String::from_utf8_lossy(bytes)).unwrap_or_default();
    }
    if let Ok(r) = crate::serz_read::blueprint_refs(bytes) {
        return r;
    }
    // Fallback: convert with serz64.
    let _ = fs::create_dir_all(work);
    let src = work.join(format!("f{n}.bin"));
    let dst = work.join(format!("f{n}.xml"));
    if fs::write(&src, bytes).is_err() {
        return Vec::new();
    }
    let ok = crate::editor::open_document(&src, serz, work).ok();
    let _ = fs::remove_file(&src);
    let _ = fs::remove_file(&dst);
    ok.and_then(|t| extract_blueprints(&t).ok()).unwrap_or_default()
}

/// Items used by the given scenario folders of `route_dir`. `Err` only if the scenarios folder cannot be read at all;
/// unreadable single files are skipped.
pub fn items_used(route_dir: &Path, folders: &[String], serz: &Path, work: &Path, index: Option<&AssetIndex>) -> Result<Vec<ItemRow>> {
    let want: BTreeSet<String> = folders.iter().map(|f| f.to_ascii_lowercase()).collect();
    let mut by_folder: BTreeMap<String, BTreeSet<BlueprintRef>> = BTreeMap::new();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let canon = |f: &str| folders.iter().find(|x| x.eq_ignore_ascii_case(f)).cloned().unwrap_or_else(|| f.to_string());
    let mut n = 0usize;

    // Loose files.
    for f in folders {
        if f.is_empty() || f.contains(['\\', '/', ':']) || f == ".." {
            return Err(Error::Io(std::io::Error::other("ungültiger Ordnername")));
        }
        let dir = route_dir.join("Scenarios").join(f);
        if !dir.is_dir() {
            continue;
        }
        for item in walkdir::WalkDir::new(&dir).follow_links(false).into_iter().flatten() {
            let p = item.path();
            let name = p.to_string_lossy().to_string();
            if !item.file_type().is_file() || !(is_ext(&name, ".bin") || is_ext(&name, ".xml")) {
                continue;
            }
            let Ok(bytes) = fs::read(p) else { continue };
            n += 1;
            if p.file_name().is_some_and(|x| x.eq_ignore_ascii_case("ScenarioProperties.xml")) {
                if let Some(nm) = crate::content::scenario_name(&String::from_utf8_lossy(&bytes), "English") {
                    names.insert(f.clone(), nm);
                }
            }
            by_folder.entry(f.clone()).or_default().extend(refs_of(&name, &bytes, serz, work, n));
        }
    }

    // Archived files (route .ap files next to the loose folders).
    let aps: Vec<PathBuf> = fs::read_dir(route_dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ap")))
                .collect()
        })
        .unwrap_or_default();
    for ap in aps {
        let Ok(file) = fs::File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            if !entry.is_file() {
                continue;
            }
            let Ok(raw_name) = entry.name() else { continue };
            let ename = raw_name.replace('\\', "/");
            if !(is_ext(&ename, ".bin") || is_ext(&ename, ".xml")) {
                continue;
            }
            let parts: Vec<&str> = ename.split('/').filter(|p| !p.is_empty()).collect();
            let Some(idx) = parts.iter().position(|p| p.eq_ignore_ascii_case("scenarios")) else { continue };
            if parts.len() < idx + 3 || !want.contains(&parts[idx + 1].to_ascii_lowercase()) {
                continue;
            }
            let folder = canon(parts[idx + 1]);
            let mut bytes = Vec::new();
            if entry.read_to_end(&mut bytes).is_err() {
                continue;
            }
            n += 1;
            if parts[parts.len() - 1].eq_ignore_ascii_case("ScenarioProperties.xml") {
                if let Some(nm) = crate::content::scenario_name(&String::from_utf8_lossy(&bytes), "English") {
                    names.entry(folder.clone()).or_insert(nm);
                }
            }
            by_folder.entry(folder).or_default().extend(refs_of(&ename, &bytes, serz, work, n));
        }
    }

    let mut rows = Vec::new();
    for (folder, refs) in by_folder {
        let (valid, _) = crate::route::split_invalid(refs.into_iter().collect());
        let missing: BTreeSet<String> = index.map(|ix| crate::missing_blueprints(&valid, ix).into_iter().collect()).unwrap_or_default();
        let scenario = names.get(&folder).cloned().unwrap_or_else(|| folder.clone());
        let mut valid = valid;
        valid.sort_by_key(|b| b.path().to_ascii_lowercase());
        for item in valid {
            let installed = index.map(|_| !missing.contains(&item.path()));
            rows.push(ItemRow { folder: folder.clone(), scenario: scenario.clone(), item, installed });
        }
    }
    rows.sort_by(|a, b| a.scenario.cmp(&b.scenario).then(a.folder.cmp(&b.folder)));
    Ok(rows)
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Header of [`csv_rows`].
pub const CSV_HEADER: &str = "Scenario,Folder,Provider,Product,BlueprintID,Status";

/// CSV lines (without header; quoted where needed).
pub fn csv_rows(rows: &[ItemRow]) -> Vec<String> {
    rows.iter()
        .map(|r| {
            let status = match r.installed {
                Some(true) => "installed",
                Some(false) => "missing",
                None => "",
            };
            [r.scenario.as_str(), &r.folder, &r.item.provider, &r.item.product, &r.item.id, status]
                .iter()
                .map(|s| csv_field(s))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect()
}

/// Header plus rows as a CSV text.
pub fn to_csv(rows: &[ItemRow]) -> String {
    let mut out = String::from(CSV_HEADER);
    for l in csv_rows(rows) {
        out.push_str("\r\n");
        out.push_str(&l);
    }
    out.push_str("\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(name: &str, weather: &str) -> String {
        format!(
            "<cScenarioProperties><DisplayName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">{name}</English></Localisation-cUserLocalisedString></DisplayName><WeatherBlueprint><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">Kuju</Provider><Product d:type=\"cDeltaString\">RailSimulatorCore</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">{weather}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></WeatherBlueprint></cScenarioProperties>"
        )
    }

    #[test]
    fn lists_items_of_selected_scenarios_and_writes_csv() {
        let base = std::env::temp_dir().join("ts-tools-items-test");
        let _ = fs::remove_dir_all(&base);
        for (f, name, w) in [("a", "Alpha, the first", "Weather\\Clear.xml"), ("b", "Beta", "Weather\\Rain.xml"), ("c", "Gamma", "Weather\\Fog.xml")] {
            let dir = base.join("Scenarios").join(f);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("ScenarioProperties.xml"), props(name, w)).unwrap();
        }
        let sel = vec!["a".to_string(), "b".to_string()];
        let rows = items_used(&base, &sel, Path::new("serz64.exe"), &base.join("work"), None).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].scenario, "Alpha, the first");
        assert_eq!(rows[0].item.id, "Weather\\Clear.xml");
        assert_eq!(rows[1].item.provider, "Kuju");
        let csv = to_csv(&rows);
        assert!(csv.starts_with(CSV_HEADER));
        assert!(csv.contains("\"Alpha, the first\",a,Kuju,RailSimulatorCore,Weather\\Clear.xml,"));
        assert!(!csv.contains("Fog"));
        assert!(items_used(&base, &["..".to_string()], Path::new("x"), &base, None).is_err());
    }

    /// Real sandbox scenario (skipped if absent): Scenario.bin is read directly and yields vehicles plus the weather.
    #[test]
    fn real_sandbox_scenario() {
        let Some(data) = crate::testenv::data_dir() else { return };
        let route = &data.join("t1/RailWorks/Content/Routes/011a865e-0942-45c8-9771-940f3491a4b7");
        if !route.join("Scenarios").is_dir() {
            return;
        }
        let rows = items_used(route, &["21e0870f-ae74-4b93-abbd-8f4e5bba8ee4".to_string()], Path::new("none.exe"), &std::env::temp_dir().join("ts-items-real"), None).unwrap();
        assert!(rows.iter().any(|r| r.item.id.eq_ignore_ascii_case("Weather\\RW_Cloudy.xml")), "weather from ScenarioProperties.xml");
        assert!(rows.len() > 3, "vehicles from Scenario.bin: {}", rows.len());
        assert_eq!(rows[0].scenario, "Stoptrein Roermond - Maastricht Randwyck");
    }
}
