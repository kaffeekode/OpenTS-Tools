//! Which path a "show in folder" button opens: a folder (opened as is) or a file (selected in its folder, e.g. the
//! `.ap` an asset or scenario lives in). Pure path logic; starting the file manager is up to the caller.
//!
//! Paths are built from the original spelling of the reference with backslashes, never from the lower-case index
//! keys.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::assets::{AssetIndex, Location};

/// The non-empty parts of a relative path, split on `/` and `\` (`.` and `..` are dropped, so the result stays
/// below the root).
fn parts(rel: &str) -> Vec<&str> {
    rel.split(['/', '\\']).map(str::trim).filter(|p| !p.is_empty() && *p != "." && *p != "..").collect()
}

/// The deepest existing folder on the way from `root` to `root\<rel_dir>` (every part of `rel_dir` is a folder).
/// `None` when not even `root` exists.
pub fn deepest_dir(root: &Path, rel_dir: &str) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    let mut best = root.to_path_buf();
    for p in parts(rel_dir) {
        let next = best.join(p);
        if !next.is_dir() {
            break;
        }
        best = next;
    }
    Some(best)
}

/// The path to open for the asset file `rel` (relative to `Assets`, e.g. a blueprint `Provider\Product\…\x.xml`):
/// the `.ap` that holds it (a file, to be selected), else the folder of the loose file, else the deepest existing
/// folder on its way (not above `assets_root`). `loc` is where the asset index found it, if anywhere.
pub fn asset_open_path(assets_root: &Path, rel: &str, loc: Option<&Location>) -> Option<PathBuf> {
    if let Some(Location::Archive { ap, .. }) = loc {
        return Some(ap.clone());
    }
    let ps = parts(rel);
    let dir = ps[..ps.len().saturating_sub(1)].join("\\");
    deepest_dir(assets_root, &dir)
}

/// [`asset_open_path`] with the location looked up in `index` (also as compiled `.bin` for a `.xml` reference).
pub fn asset_open_path_in(index: Option<&AssetIndex>, assets_root: &Path, rel: &str) -> Option<PathBuf> {
    let loc = index.and_then(|i| crate::compiled_alternatives(rel).into_iter().find_map(|p| i.locate(&p)));
    asset_open_path(assets_root, rel, loc.as_ref())
}

/// The path to open for each scenario folder id of the route: the loose folder `Scenarios\<id>`, else the first
/// `.ap` of the route folder (sorted by name) with entries below `Scenarios/<id>/`, else the deepest existing of
/// `Scenarios` / the route folder. Reads every `.ap` once at most; meant to be cached by the caller.
pub fn scenario_open_paths(route_dir: &Path, folders: &[String]) -> HashMap<String, PathBuf> {
    let mut out = HashMap::new();
    // lower-case id -> original ids still without a loose folder
    let mut todo: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in folders {
        let dir = route_dir.join("Scenarios").join(f);
        if !f.is_empty() && parts(f).len() == 1 && dir.is_dir() {
            out.insert(f.clone(), dir);
        } else {
            todo.entry(f.to_ascii_lowercase()).or_default().push(f.clone());
        }
    }
    if !todo.is_empty() {
        let mut aps: Vec<PathBuf> = std::fs::read_dir(route_dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ap"))).collect())
            .unwrap_or_default();
        aps.sort();
        for ap in aps {
            if todo.is_empty() {
                break;
            }
            let Ok(file) = std::fs::File::open(&ap) else { continue };
            let Ok(zip) = zip::ZipArchive::new(file) else { continue };
            for name in zip.file_names() {
                let Ok(name) = name else { continue };
                let lower = name.replace('\\', "/").to_ascii_lowercase();
                let mut it = lower.trim_start_matches('/').split('/');
                if it.next() != Some("scenarios") {
                    continue;
                }
                let (Some(id), Some(_)) = (it.next(), it.next()) else { continue };
                if let Some(orig) = todo.remove(id) {
                    for o in orig {
                        out.insert(o, ap.clone());
                    }
                }
            }
        }
    }
    let fallback = deepest_dir(route_dir, "Scenarios");
    for f in todo.into_values().flatten() {
        if let Some(p) = &fallback {
            out.insert(f, p.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ts-tools-openpath-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn asset_paths() {
        let assets = tmp("assets");
        fs::create_dir_all(assets.join("Prov").join("Prod").join("RailVehicles").join("Loco")).unwrap();
        fs::write(assets.join("Prov").join("Prod").join("RailVehicles").join("Loco").join("x.bin"), b"").unwrap();
        // loose file: its folder
        let rel = "Prov/Prod/RailVehicles/Loco/x.xml";
        let loose = Location::Loose(assets.join("prov/prod/railvehicles/loco/x.bin"));
        assert_eq!(asset_open_path(&assets, rel, Some(&loose)), Some(assets.join("Prov").join("Prod").join("RailVehicles").join("Loco")));
        // in an archive: the .ap itself
        let ap = assets.join("Prov").join("Prod").join("Pack.ap");
        let arch = Location::Archive { ap: ap.clone(), entry: "x".into() };
        assert_eq!(asset_open_path(&assets, rel, Some(&arch)), Some(ap));
        // missing: deepest existing folder, never above Assets
        assert_eq!(asset_open_path(&assets, r"Prov\Prod\RailVehicles\Gone\y.xml", None), Some(assets.join("Prov").join("Prod").join("RailVehicles")));
        assert_eq!(asset_open_path(&assets, r"Nobody\P\y.xml", None), Some(assets.clone()));
        assert_eq!(asset_open_path(&assets, r"..\..\y.xml", None), Some(assets.clone()));
        assert_eq!(deepest_dir(&assets, r"Prov\Prod\"), Some(assets.join("Prov").join("Prod")));
        assert_eq!(asset_open_path(&assets.join("nope"), rel, None), None);
        fs::remove_dir_all(&assets).ok();
    }

    #[test]
    fn scenario_paths() {
        let route = tmp("route");
        fs::create_dir_all(route.join("Scenarios").join("loose-id")).unwrap();
        let ap = route.join("Scenarios.ap");
        let mut z = zip::ZipWriter::new(fs::File::create(&ap).unwrap());
        z.start_file("Scenarios/Packed-ID/ScenarioProperties.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"<x/>").unwrap();
        z.finish().unwrap();
        let ids: Vec<String> = ["loose-id", "packed-id", "gone"].iter().map(|s| s.to_string()).collect();
        let m = scenario_open_paths(&route, &ids);
        assert_eq!(m["loose-id"], route.join("Scenarios").join("loose-id"));
        assert_eq!(m["packed-id"], ap);
        assert_eq!(m["gone"], route.join("Scenarios"));
        fs::remove_dir_all(&route).ok();
    }
}
