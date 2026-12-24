//! Packaging: Package Route, Package Scenarios, Package Assets, Package Reskins and Package Missing Assets.
//!
//! What each package contains (assumptions, not verified against a real RailWorks run):
//! * Route: the route folder (`Content\Routes\<id>`, `Scenery`, `Networks\Road/Loft Tiles`), every asset line of the route's
//!   `Reports\<route>_Assets/_GeoShapes/_Textures/_Sounds.csv` (`.GeoPcDx`, `.XSec`, `.TgPcDx`, `.Dav` copied per line), and
//!   `Environment\*.*` of the TerrainBlueprint (not for `Kuju`) are copied below `<dest>\RailWorks\...`; optionally the result
//!   is zipped.
//! * Assets: writes the list files `Scenario.zzz`/`Scenario.yyy`/`AssetSetup.ggg` (relative `Assets\...` paths).
//! * Reskins: the reskinned and the original object folder below `RailWorks\Assets`, plus `InstallMe.bat` and `ReadMe.txt`
//!   (installation instructions).
//! * Package Missing Assets: reads `Reports\MissingFiles.txt`, copies each listed `Assets\...` file that exists to
//!   `<app>\NewPackage\Assets\...`.
//!
//! This port: a testable plan ([`PackagePlan`], the list of files with their package path) plus writers to a
//! folder ([`write_folder`]) or a `.zip` ([`write_zip`], deflate). The exact file selection of the batch files (which
//! per-extension variants, backup files, whether the route's `Scenarios` are included in "Package Route") and the contents of
//! the list files and of `InstallMe.bat`/`ReadMe.txt` are assumptions. Layout used: `RailWorks/Assets/...`,
//! `RailWorks/Content/Routes/<id>/...` (missing assets: `Assets/...`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::assets::{AssetIndex, Location};
use crate::error::Result;
use crate::route::BlueprintRef;

/// Which command produced a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageKind {
    Route,
    Scenarios,
    Assets,
    Reskin,
    MissingAssets,
}

/// Where the bytes of a package entry come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    File(PathBuf),
    /// `entry` is the name inside the archive as stored in the index (lower-case, backslashes).
    ApEntry { ap: PathBuf, entry: String },
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEntry {
    /// Path inside the package, forward slashes, no leading slash.
    pub dest: String,
    pub source: Source,
}

#[derive(Debug, Clone)]
pub struct PackagePlan {
    pub kind: PackageKind,
    pub entries: Vec<PlanEntry>,
    /// Referenced assets that are installed nowhere (not packaged).
    pub missing: Vec<String>,
    /// Hints for the user (e.g. installer exe not found).
    pub notes: Vec<String>,
}

impl PackagePlan {
    fn new(kind: PackageKind) -> Self {
        Self { kind, entries: Vec::new(), missing: Vec::new(), notes: Vec::new() }
    }

    fn add(&mut self, dest: &str, source: Source) {
        self.entries.push(PlanEntry { dest: dest.replace('\\', "/").trim_start_matches('/').to_string(), source });
    }

    /// Sorts, removes entries whose package path already exists (case-insensitive; the first wins) and sorts `missing`.
    fn finish(mut self) -> Self {
        let mut seen = HashSet::new();
        self.entries.retain(|e| seen.insert(e.dest.to_ascii_lowercase()));
        self.entries.sort_by(|a, b| a.dest.to_ascii_lowercase().cmp(&b.dest.to_ascii_lowercase()));
        self.missing.sort();
        self.missing.dedup();
        self
    }

    /// The package paths, in order.
    pub fn dests(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.dest.as_str()).collect()
    }

    /// Total size of the loose source files (archive and text entries are not counted).
    pub fn loose_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter_map(|e| match &e.source {
                Source::File(p) => fs::metadata(p).ok().map(|m| m.len()),
                _ => None,
            })
            .sum()
    }
}

/// Options shared by the route and scenario plans.
#[derive(Debug, Clone, Default)]
pub struct RouteOptions {
    /// Include `*.bak`, `*.bakN` and `*.bin.bak` files (default: left out, an assumption).
    pub with_backups: bool,
    /// Extra `Assets`-relative paths (`.GeoPcDx`, `.TgPcDx`, `.XSec`, `.Dav` ... from the report CSVs).
    pub extra_assets: Vec<String>,
}

fn is_backup(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    ext == "bak" || (ext.starts_with("bak") && ext[3..].bytes().all(|b| b.is_ascii_digit()))
}

/// Adds every file below `dir` as `<prefix>/<relative path>`.
fn add_tree(plan: &mut PackagePlan, dir: &Path, prefix: &str, with_backups: bool) {
    for e in walkdir::WalkDir::new(dir).sort_by_file_name().into_iter().flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy();
        if !with_backups && is_backup(&name) {
            continue;
        }
        let Ok(rel) = e.path().strip_prefix(dir) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        plan.add(&format!("{prefix}/{rel}"), Source::File(e.path().to_path_buf()));
    }
}

/// Adds the asset `path` (relative to `Assets`, either spelling) below `RailWorks/Assets`. Returns false if nowhere installed.
fn add_asset(plan: &mut PackagePlan, index: &AssetIndex, path: &str, prefix: &str) -> bool {
    for candidate in crate::compiled_alternatives(path) {
        if let Some(loc) = index.locate(&candidate) {
            let dest = format!("{prefix}/{}", candidate.replace('\\', "/"));
            plan.add(
                &dest,
                match loc {
                    Location::Loose(p) => Source::File(p),
                    Location::Archive { ap, entry } => Source::ApEntry { ap, entry },
                },
            );
            return true;
        }
    }
    false
}

fn add_blueprints(plan: &mut PackagePlan, index: &AssetIndex, blueprints: &[BlueprintRef], extra: &[String]) {
    let mut paths: BTreeSet<String> = blueprints.iter().map(BlueprintRef::path).collect();
    paths.extend(extra.iter().map(|p| p.replace('/', "\\")));
    for p in paths {
        if !add_asset(plan, index, &p, "RailWorks/Assets") {
            plan.missing.push(p);
        }
    }
}

/// `(Provider, Product)` of the `<TerrainBlueprint>` of a RouteProperties.xml (text scan; the first non-empty pair).
pub fn terrain_blueprint(xml: &str) -> Option<(String, String)> {
    let start = xml.find("<TerrainBlueprint")?;
    let rest = &xml[start..];
    let end = rest.find("</TerrainBlueprint>").unwrap_or(rest.len());
    let block = &rest[..end];
    let tag = |name: &str| -> Option<String> {
        let open = block.find(&format!("<{name}>"))? + name.len() + 2;
        let close = block[open..].find(&format!("</{name}>"))? + open;
        let v = block[open..close].trim().to_string();
        (!v.is_empty()).then_some(v)
    };
    Some((tag("Provider")?, tag("Product")?))
}

fn add_terrain_environment(plan: &mut PackagePlan, index: &AssetIndex, route_dir: &Path) {
    let Ok(xml) = fs::read_to_string(route_dir.join("RouteProperties.xml")) else { return };
    let Some((provider, product)) = terrain_blueprint(&xml) else { return };
    if provider.eq_ignore_ascii_case("Kuju") {
        return;
    }
    let prefix = format!("{provider}\\{product}\\Environment\\");
    let keys: Vec<String> = index.keys_under(&prefix).into_iter().map(String::from).collect();
    for key in keys {
        add_asset(plan, index, &key, "RailWorks/Assets");
    }
}

/// Package Route: the whole route folder (with its scenarios), the assets it uses and the terrain `Environment` files.
/// `blueprints` is `ContentReport::blueprints` of the route check.
pub fn plan_route(
    railworks: &Path,
    route_id: &str,
    blueprints: &[BlueprintRef],
    index: &AssetIndex,
    opts: &RouteOptions,
) -> PackagePlan {
    let mut plan = PackagePlan::new(PackageKind::Route);
    let route_dir = railworks.join("Content").join("Routes").join(route_id);
    if route_dir.is_dir() {
        add_tree(&mut plan, &route_dir, &format!("RailWorks/Content/Routes/{route_id}"), opts.with_backups);
        add_terrain_environment(&mut plan, index, &route_dir);
    } else {
        plan.notes.push(format!("Streckenordner {} nicht gefunden", route_dir.display()));
    }
    add_blueprints(&mut plan, index, blueprints, &opts.extra_assets);
    plan.finish()
}

/// Package Scenarios: the chosen scenario folders (all of them if `scenario_folders` is empty) and the assets used.
pub fn plan_scenarios(
    railworks: &Path,
    route_id: &str,
    scenario_folders: &[String],
    blueprints: &[BlueprintRef],
    index: &AssetIndex,
    opts: &RouteOptions,
) -> PackagePlan {
    let mut plan = PackagePlan::new(PackageKind::Scenarios);
    let scen_root = railworks.join("Content").join("Routes").join(route_id).join("Scenarios");
    let mut folders: Vec<String> = scenario_folders.to_vec();
    if folders.is_empty() {
        if let Ok(rd) = fs::read_dir(&scen_root) {
            folders = rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect();
        }
    }
    for f in &folders {
        let dir = scen_root.join(f);
        if dir.is_dir() {
            add_tree(&mut plan, &dir, &format!("RailWorks/Content/Routes/{route_id}/Scenarios/{f}"), opts.with_backups);
        } else {
            plan.notes.push(format!("Szenario {f} nicht gefunden"));
        }
    }
    add_blueprints(&mut plan, index, blueprints, &opts.extra_assets);
    plan.finish()
}

/// Walks a loose folder `folder` (absolute, below `assets_root`) and, for archived files, the index. Adds everything
/// as `RailWorks/Assets/<relative to assets_root>`.
fn add_asset_folder(plan: &mut PackagePlan, assets_root: &Path, index: &AssetIndex, folder: &str) {
    let rel = folder.trim_matches(['\\', '/']).replace('/', "\\");
    let dir = assets_root.join(rel.replace('\\', "/"));
    if dir.is_dir() {
        add_tree(plan, &dir, &format!("RailWorks/Assets/{}", rel.replace('\\', "/")), true);
    }
    for key in index.keys_under(&format!("{rel}\\")).into_iter().map(String::from).collect::<Vec<_>>() {
        // loose files are already listed with their real spelling; only archived ones are added here
        if let Some(loc @ Location::Archive { .. }) = index.locate(&key) {
            if let Location::Archive { ap, entry } = loc {
                // keep the casing of the chosen folder; the rest comes lower-case from the index
                let name = format!("{rel}{}", &key[rel.len()..]);
                plan.add(&format!("RailWorks/Assets/{}", name.replace('\\', "/")), Source::ApEntry { ap, entry });
            }
        }
    }
}

const ASSET_LIST: &str = "AssetSetup.ggg";

/// Package Assets: every file below the given `Assets`-relative folders ("Add to Package" list).
pub fn plan_assets(assets_root: &Path, folders: &[String], index: &AssetIndex) -> PackagePlan {
    let mut plan = PackagePlan::new(PackageKind::Assets);
    for f in folders {
        add_asset_folder(&mut plan, assets_root, index, f);
    }
    if plan.entries.is_empty() {
        plan.notes.push("Keine Dateien in den gewählten Ordnern".to_string());
    }
    let mut plan = plan.finish();
    let list: Vec<String> = plan
        .entries
        .iter()
        .filter_map(|e| e.dest.strip_prefix("RailWorks/Assets/"))
        .map(|p| format!("Assets\\{}", p.replace('/', "\\")))
        .collect();
    plan.add(ASSET_LIST, Source::Text(list.join("\r\n") + "\r\n"));
    plan
}

/// The text of `ReadMe.txt` of a reskin package (the lines written, in German/English).
pub fn reskin_readme() -> String {
    [
        "Installation Instructions:-",
        "Unzip this package to a temporary folder, e.g. C:\\Temp and run InstallMe.bat",
        "Enter the path of your TrainSimulator 2020 folder when asked",
        "The files are copied into the Assets folder of that installation and thats it",
    ]
    .join("\r\n")
        + "\r\n"
}

/// `InstallMe.bat` of a reskin package: copies `RailWorks\Assets` of the package into the installation
/// (command shape `Xcopy <src> <dest> /i /s`; the destination prompt is an assumption).
pub fn install_me_bat() -> String {
    "@echo off\r\nset /p RW=Path of your RailWorks folder: \r\nXcopy \"%~dp0RailWorks\\Assets\" \"%RW%\\Assets\" /i /s /y\r\npause\r\n"
        .to_string()
}

/// Package Reskins: the reskinned object folder and the original object folder (both below `assets_root`),
/// plus `InstallMe.bat` and `ReadMe.txt`.
pub fn plan_reskin(
    assets_root: &Path,
    reskin_folder: &Path,
    original_folder: &Path,
    index: &AssetIndex,
) -> Result<PackagePlan> {
    let mut plan = PackagePlan::new(PackageKind::Reskin);
    for (label, folder) in [("ReSkinned", reskin_folder), ("Original", original_folder)] {
        if !folder.is_dir() {
            return Err(io::Error::other(format!("{label} object folder not selected: {}", folder.display())).into());
        }
        let rel = folder
            .strip_prefix(assets_root)
            .map_err(|_| io::Error::other(format!("{} is not below {}", folder.display(), assets_root.display())))?;
        add_asset_folder(&mut plan, assets_root, index, &rel.to_string_lossy());
    }
    plan.add("InstallMe.bat", Source::Text(install_me_bat()));
    plan.add("ReadMe.txt", Source::Text(reskin_readme()));
    Ok(plan.finish())
}

/// The `Assets\...` paths of a `Reports\MissingFiles.txt` (one file per line, anything after the first `,` ignored;
/// the part from `Assets\` on, case-insensitive). Lines without `Assets\` are skipped.
pub fn missing_report_paths(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}').split(',').next().unwrap_or("").trim().trim_matches('"');
        let norm = line.replace('/', "\\");
        let lower = norm.to_ascii_lowercase();
        let Some(pos) = lower.rfind("\\assets\\").map(|p| p + 1).or(if lower.starts_with("assets\\") { Some(0) } else { None })
        else {
            continue;
        };
        let rel = &norm[pos + "assets\\".len()..];
        if !rel.is_empty() {
            out.push(rel.to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Package Missing Assets: the files of the report that exist in `index` (a different installation than the one
/// that reported them, e.g. a backup), as `Assets/<path>`.
pub fn plan_missing_assets(report_text: &str, index: &AssetIndex) -> PackagePlan {
    let mut plan = PackagePlan::new(PackageKind::MissingAssets);
    for p in missing_report_paths(report_text) {
        if !add_asset(&mut plan, index, &p, "Assets") {
            plan.missing.push(p);
        }
    }
    plan.finish()
}

/// Outcome of a writer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WriteResult {
    pub files: usize,
    pub bytes: u64,
}

/// Archives opened once and addressed case-insensitively (index entry names are lower-case).
struct ApCache {
    open: HashMap<PathBuf, (zip::ZipArchive<File>, HashMap<String, usize>)>,
}

impl ApCache {
    fn read(&mut self, ap: &Path, entry: &str) -> Result<Vec<u8>> {
        if !self.open.contains_key(ap) {
            let mut z = zip::ZipArchive::new(File::open(ap)?)?;
            let mut names = HashMap::new();
            for i in 0..z.len() {
                if let Ok(f) = z.by_index(i) {
                    if let Ok(n) = f.name() {
                        names.insert(n.replace('/', "\\").to_ascii_lowercase(), i);
                    }
                }
            }
            self.open.insert(ap.to_path_buf(), (z, names));
        }
        let (z, names) = self.open.get_mut(ap).expect("inserted above");
        let i = *names
            .get(&entry.replace('/', "\\").to_ascii_lowercase())
            .ok_or_else(|| io::Error::other(format!("{entry} not found in {}", ap.display())))?;
        let mut f = z.by_index(i)?;
        let mut buf = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut buf)?;
        Ok(buf)
    }
}

/// Writes the plan below `dest` (created; existing files are overwritten like Xcopy `/Y`).
pub fn write_folder(plan: &PackagePlan, dest: &Path) -> Result<WriteResult> {
    let mut cache = ApCache { open: HashMap::new() };
    let mut r = WriteResult::default();
    for e in &plan.entries {
        let target = dest.join(&e.dest);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        match &e.source {
            Source::File(p) => r.bytes += fs::copy(p, &target)?,
            Source::ApEntry { ap, entry } => {
                let data = cache.read(ap, entry)?;
                r.bytes += data.len() as u64;
                fs::write(&target, data)?;
            }
            Source::Text(t) => {
                r.bytes += t.len() as u64;
                fs::write(&target, t)?;
            }
        }
        r.files += 1;
    }
    Ok(r)
}

/// The `.zip` to write for the output name `base`: `.zip` is appended (dots in the name stay), and an existing archive
/// is never replaced (`_2`, `_3` ..).
pub fn zip_target(base: &Path) -> PathBuf {
    let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = match name.len().checked_sub(4) {
        Some(i) if name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".zip") => &name[..i],
        _ => name.as_str(),
    };
    crate::editor::free_path(base.parent().unwrap_or(Path::new("")), stem, ".zip", None)
}

/// Writes the plan as a deflate `.zip` at `zip_path` (the "automatically zipped up" step).
pub fn write_zip(plan: &PackagePlan, zip_path: &Path) -> Result<WriteResult> {
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut z = zip::ZipWriter::new(File::create(zip_path)?);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut cache = ApCache { open: HashMap::new() };
    let mut r = WriteResult::default();
    for e in &plan.entries {
        z.start_file(e.dest.as_str(), opts)?;
        match &e.source {
            Source::File(p) => {
                let n = io::copy(&mut File::open(p)?, &mut z)?;
                r.bytes += n;
            }
            Source::ApEntry { ap, entry } => {
                let data = cache.read(ap, entry)?;
                r.bytes += data.len() as u64;
                z.write_all(&data)?;
            }
            Source::Text(t) => {
                r.bytes += t.len() as u64;
                z.write_all(t.as_bytes())?;
            }
        }
        r.files += 1;
    }
    z.finish()?;
    Ok(r)
}

/// Text report of a plan for the UI / a log.
pub fn summary(plan: &PackagePlan) -> String {
    format!(
        "{:?}: {} Dateien, {} fehlende Assets{}",
        plan.kind,
        plan.entries.len(),
        plan.missing.len(),
        if plan.notes.is_empty() { String::new() } else { format!(" ({})", plan.notes.join("; ")) }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_name_is_appended_and_never_reused() {
        let dir = std::env::temp_dir().join(format!("ts_zip_target_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(zip_target(&dir.join("Paket v1.2")), dir.join("Paket v1.2.zip"));
        assert_eq!(zip_target(&dir.join("a.ZIP")), dir.join("a.zip"));
        fs::write(dir.join("a.zip"), b"old").unwrap();
        assert_eq!(zip_target(&dir.join("a.zip")), dir.join("a_2.zip"));
        assert_eq!(zip_target(&dir.join("a")), dir.join("a_2.zip"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn bp(provider: &str, product: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: provider.into(), product: product.into(), id: id.into() }
    }

    fn make_ap(path: &Path, files: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (n, t) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(t.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ts-tools-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn fixture(name: &str) -> (PathBuf, AssetIndex) {
        let rw = tmp(name);
        let assets = rw.join("Assets");
        fs::create_dir_all(assets.join("RSC/P/Scenery")).unwrap();
        fs::write(assets.join("RSC/P/Scenery/a.bin"), b"A").unwrap();
        fs::create_dir_all(assets.join("RSC/P/Environment")).unwrap();
        fs::write(assets.join("RSC/P/Environment/Sky.bin"), b"S").unwrap();
        make_ap(&assets.join("RSC/P/pack.ap"), &[("Scenery/b.bin", "B"), ("Scenery/geo/b.GeoPcDx", "G")]);
        let route = rw.join("Content/Routes/R1");
        fs::create_dir_all(route.join("Scenarios/S1")).unwrap();
        fs::write(
            route.join("RouteProperties.xml"),
            "<cRouteProperties><TerrainBlueprint><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>RSC</Provider><Product>P</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>x.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></TerrainBlueprint></cRouteProperties>",
        )
        .unwrap();
        fs::write(route.join("Scenarios/S1/Scenario.bin"), b"1").unwrap();
        fs::write(route.join("Scenarios/S1/Scenario.bak3"), b"1").unwrap();
        let index = AssetIndex::scan(&assets).unwrap();
        (rw, index)
    }

    #[test]
    fn route_plan_collects_route_assets_and_environment() {
        let (rw, index) = fixture("pack-route");
        let list = vec![bp("RSC", "P", "Scenery\\a.xml"), bp("RSC", "P", "Scenery\\b.xml"), bp("RSC", "P", "Scenery\\gone.xml")];
        let plan = plan_route(&rw, "R1", &list, &index, &RouteOptions::default());
        let d = plan.dests();
        assert!(d.contains(&"RailWorks/Content/Routes/R1/RouteProperties.xml"));
        assert!(d.contains(&"RailWorks/Content/Routes/R1/Scenarios/S1/Scenario.bin"));
        assert!(!d.iter().any(|p| p.ends_with(".bak3")), "backups left out");
        assert!(d.contains(&"RailWorks/Assets/RSC/P/Scenery/a.bin"));
        assert!(d.contains(&"RailWorks/Assets/RSC/P/Scenery/b.bin"), "archived asset");
        assert!(d.contains(&"RailWorks/Assets/RSC/P/Environment/Sky.bin") || d.iter().any(|p| p.to_lowercase().ends_with("environment/sky.bin")));
        assert_eq!(plan.missing, vec!["RSC\\P\\Scenery\\gone.xml".to_string()]);
        let with = plan_route(&rw, "R1", &[], &index, &RouteOptions { with_backups: true, ..Default::default() });
        assert!(with.dests().iter().any(|p| p.ends_with(".bak3")));
    }

    #[test]
    fn scenarios_plan_and_writers_roundtrip() {
        let (rw, index) = fixture("pack-sce");
        let plan = plan_scenarios(&rw, "R1", &[], &[bp("RSC", "P", "Scenery\\b.xml")], &index, &RouteOptions::default());
        assert_eq!(
            plan.dests(),
            vec![
                "RailWorks/Assets/RSC/P/Scenery/b.bin",
                "RailWorks/Content/Routes/R1/Scenarios/S1/Scenario.bin"
            ]
        );
        let out = tmp("pack-sce-out");
        let r = write_folder(&plan, &out).unwrap();
        assert_eq!(r.files, 2);
        assert_eq!(fs::read(out.join("RailWorks/Assets/RSC/P/Scenery/b.bin")).unwrap(), b"B");
        let zip = out.join("x.zip");
        write_zip(&plan, &zip).unwrap();
        let mut z = zip::ZipArchive::new(File::open(&zip).unwrap()).unwrap();
        assert_eq!(z.len(), 2);
        let mut s = String::new();
        z.by_name("RailWorks/Assets/RSC/P/Scenery/b.bin").unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "B");
    }

    #[test]
    fn assets_and_reskin_plans() {
        let (rw, index) = fixture("pack-ass");
        let assets = rw.join("Assets");
        let plan = plan_assets(&assets, &["RSC\\P\\Scenery".to_string()], &index);
        let d = plan.dests();
        assert!(d.contains(&"RailWorks/Assets/RSC/P/Scenery/a.bin"));
        assert!(d.contains(&"RailWorks/Assets/RSC/P/Scenery/b.bin"));
        assert!(d.contains(&"AssetSetup.ggg"));
        let reskin = plan_reskin(&assets, &assets.join("RSC/P/Scenery"), &assets.join("RSC/P/Environment"), &index).unwrap();
        assert!(reskin.dests().contains(&"InstallMe.bat"));
        assert!(reskin.dests().contains(&"ReadMe.txt"));
        assert!(reskin.dests().contains(&"RailWorks/Assets/RSC/P/Environment/Sky.bin"));
        assert!(plan_reskin(&assets, &assets.join("nope"), &assets.join("RSC"), &index).is_err());
    }

    #[test]
    fn missing_assets_report_parsing_and_plan() {
        let text = "C:\\Games\\RailWorks\\Assets\\RSC\\P\\Scenery\\a.bin,(Scenery Item) on tile x,,,,\r\nAssets\\RSC\\P\\Scenery\\zz.bin\r\nnonsense\r\n";
        assert_eq!(missing_report_paths(text), vec!["RSC\\P\\Scenery\\a.bin", "RSC\\P\\Scenery\\zz.bin"]);
        let (_rw, index) = fixture("pack-miss");
        let plan = plan_missing_assets(text, &index);
        assert_eq!(plan.dests(), vec!["Assets/RSC/P/Scenery/a.bin"]);
        assert_eq!(plan.missing, vec!["RSC\\P\\Scenery\\zz.bin"]);
    }

    #[test]
    fn terrain_blueprint_scan() {
        let xml = "<TerrainBlueprint><Provider>Kuju</Provider><Product>X</Product></TerrainBlueprint>";
        assert_eq!(terrain_blueprint(xml), Some(("Kuju".into(), "X".into())));
        assert_eq!(terrain_blueprint("<a/>"), None);
    }

    /// Sandbox route (a copy, read only), output to a temp dir only.
    #[test]
    fn sandbox_route_package() {
        let Some(data) = crate::testenv::data_dir() else { return };
        let rw = data.join("app_rw");
        let rw = rw.as_path();
        let id = "011a865e-0942-45c8-9771-940f3491a4b7";
        if !rw.join("Content/Routes").join(id).is_dir() {
            return;
        }
        let index = AssetIndex::scan(&rw.join("Assets")).unwrap_or_default();
        let plan = plan_route(rw, id, &[], &index, &RouteOptions::default());
        assert!(plan.dests().iter().any(|p| p.ends_with("RouteProperties.xml")));
        assert!(!plan.dests().iter().any(|p| is_backup(p)));
        let out = tmp("pack-sandbox");
        let zip = out.join("route.zip");
        let r = write_zip(&plan, &zip).unwrap();
        assert_eq!(r.files, plan.entries.len());
        assert!(zip.is_file());
    }
}
