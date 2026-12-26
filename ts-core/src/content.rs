//! Route content check: converts a route's compiled networks, scenery and
//! scenarios to XML with RailWorks' own `serz64.exe`, collects every asset
//! reference from those files and checks them against the asset index.
//!
//! Everything that can run per file runs in parallel on rayon's thread pool.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use rayon::prelude::*;
use walkdir::WalkDir;

use crate::error::{Error, Result};
use crate::missing_blueprints;
use crate::route::{extract_blueprints, resolve_ref, sorted_paths, split_invalid, BlueprintRef};
use quick_xml::events::Event;
use quick_xml::Reader;
use crate::placements::{extract_placements, Position};
use crate::AssetIndex;

/// Folders inside a route that hold compiled content (relative to the route).
const CONTENT_DIRS: [&str; 3] = ["Networks", "Scenery", "Scenarios"];

#[derive(Debug, Default)]
pub struct ContentReport {
    pub compiled_files: usize,
    pub xml_files: usize,
    /// Distinct references found in all converted XML files.
    pub references: Vec<String>,
    /// Missing blueprints used by the route itself (Networks, Scenery): what is listed.
    pub route_missing: Vec<String>,
    /// Missing blueprints per scenario (task), without those the route already needs.
    pub scenarios: Vec<ScenarioMissing>,
    /// Blueprints (normalised) of the vehicles in the trains of all scenarios.
    pub scenario_vehicles: BTreeSet<String>,
    pub missing: Vec<String>,
    pub ambiguous: Vec<(String, Vec<String>)>,
    /// References with an empty Provider or Product (a description error, not a missing asset).
    pub invalid: Vec<String>,
    /// The valid blueprint references behind `references`, for the additional check.
    pub blueprints: Vec<BlueprintRef>,
    /// Every occurrence of a blueprint the route itself is missing (one entry per use, like the report).
    pub missing_places: Vec<MissingPlace>,
    /// Files that could not be read, with the reason: their assets are not in the lists.
    pub unreadable: Vec<(PathBuf, String)>,
}

/// One placed occurrence of a missing blueprint.
#[derive(Debug, Clone)]
pub struct MissingPlace {
    pub path: String,
    /// Position inside the tile; roads and lofts have none.
    pub position: Option<Position>,
    /// Name of the compiled file it was found in (a tile such as `-000047+000008.bin`).
    pub file: String,
    pub kind: ItemKind,
    /// The file lies only inside an `.ap` archive of the route (it cannot be changed).
    pub packed: bool,
}

/// What kind of tile the occurrence is in (the report says e.g. "(Road Item) on tile …").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Scenery,
    Road,
    Loft,
    Track,
    Other,
}

impl ItemKind {
    /// The wording of the report.
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Scenery => "Scenery Item",
            ItemKind::Road => "Road Item",
            ItemKind::Loft => "Loft Item",
            ItemKind::Track => "Track Item",
            ItemKind::Other => "Item",
        }
    }
}

/// The kind of item by the folder of the compiled file behind a cache key.
fn kind_of(key: &str) -> ItemKind {
    let lower = key.to_ascii_lowercase().replace('/', "\\");
    if lower.contains("\\road tiles\\") || lower.ends_with("\\roads.bin") || lower.contains("|roads.bin") {
        ItemKind::Road
    } else if lower.contains("\\loft tiles\\") || lower.ends_with("\\lofts.bin") {
        ItemKind::Loft
    } else if lower.contains("\\track tiles\\") || lower.ends_with("\\tracks.bin") {
        ItemKind::Track
    } else if lower.contains("\\scenery\\") || lower.contains("|scenery\\") {
        ItemKind::Scenery
    } else {
        ItemKind::Other
    }
}

/// The path as the report prints it: compiled spelling (`.xml` -> `.bin`,
/// `.proxyxml` -> `.proxybin`), relative to `Assets`.
pub fn line_report_path(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".proxyxml") {
        format!("{}.proxybin", &path[..path.len() - ".proxyxml".len()])
    } else if lower.ends_with(".xml") {
        format!("{}.bin", &path[..path.len() - ".xml".len()])
    } else {
        path.to_string()
    }
}

/// The report lines of the "Check Selected Route" for this route:
/// `<RailWorks\\Assets\\path.bin>,(<Kind>) on tile <tile file>,,,,` per occurrence.
pub fn line_report(assets_root: &Path, places: &[MissingPlace]) -> Vec<String> {
    places
        .iter()
        .map(|p| {
            format!(
                "{},({}) on tile {},,,,",
                assets_root.join(line_report_path(&p.path)).display(),
                p.kind.label(),
                p.file
            )
        })
        .collect()
}

/// The assets one scenario (task) needs that are not installed.
#[derive(Debug, Clone)]
pub struct ScenarioMissing {
    /// Folder name under `Scenarios` (a GUID).
    pub folder: String,
    /// English display name from `ScenarioProperties.xml`, or the folder name.
    pub name: String,
    pub missing: Vec<String>,
}

/// Whether a `Provider\Product\...` reference points below a `RailVehicles` folder.
pub fn is_vehicle_reference(path: &str) -> bool {
    path.split(['\\', '/']).skip(2).any(|part| part.eq_ignore_ascii_case("RailVehicles"))
}

impl ContentReport {
    /// A test for rail vehicles: kept in a `RailVehicles` folder, or in a folder that holds a vehicle of some train (many
    /// packs name their folders otherwise, and list variants of a vehicle that no train uses).
    fn vehicle_test(&self) -> impl Fn(&str) -> bool + '_ {
        let folder = |p: &str| crate::assets::normalize(p).rsplit_once(['\\', '/']).map(|(f, _)| f.to_string()).unwrap_or_default();
        let folders: BTreeSet<String> = self.scenario_vehicles.iter().map(|p| folder(p)).collect();
        move |p: &str| is_vehicle_reference(p) || folders.contains(&folder(p))
    }

    /// Missing assets per scenario without rail vehicles; scenarios that only miss vehicles are left out.
    pub fn scenario_missing_assets(&self) -> Vec<(&ScenarioMissing, Vec<&String>)> {
        let is_vehicle = self.vehicle_test();
        self.scenarios
            .iter()
            .map(|s| (s, s.missing.iter().filter(|m| !is_vehicle(m)).collect::<Vec<_>>()))
            .filter(|(_, m)| !m.is_empty())
            .collect()
    }

    /// Distinct missing assets over all scenarios.
    pub fn scenario_missing_count(&self) -> usize {
        self.scenarios
            .iter()
            .flat_map(|s| s.missing.iter())
            .collect::<BTreeSet<_>>()
            .len()
    }
}

/// Runs the full content check for one route folder.
///
/// `route_dir` is `Content\Routes\<id>`, `serz` is `serz64.exe` from the game,
/// `work` is a scratch folder for the conversion output.
pub fn check_content(
    route_dir: &Path,
    serz: &Path,
    index: &AssetIndex,
    work: &Path,
    cache: &Path,
) -> Result<ContentReport> {
    check_content_in(route_dir, serz, index, work, cache, &CONTENT_DIRS)
}

/// Like [`check_content`], but only reads the given content folders (e.g. without `"Scenarios"`).
pub fn check_content_in(
    route_dir: &Path,
    serz: &Path,
    index: &AssetIndex,
    work: &Path,
    cache: &Path,
    dirs: &[&str],
) -> Result<ContentReport> {
    // serz64 crashes on forward slashes, so every path handed to it is backslashed.
    let route_dir = backslashed(route_dir);
    let serz = backslashed(serz);
    let work = backslashed(work);
    let route_dir = route_dir.as_path();
    let serz = serz.as_path();
    let work = work.as_path();
    let _ = fs::remove_dir_all(work);
    let in_dir = work.join("in");
    fs::create_dir_all(&in_dir)?;

    // 1) Compiled files: loose ones are used in place, archived ones are extracted.
    let mut compiled: Vec<(PathBuf, String)> = loose_compiled(route_dir, dirs);
    let archive_files = extract_archive_compiled(route_dir, &in_dir, dirs)?;
    compiled.extend(archive_files);
    compiled.sort();
    compiled.dedup();
    fs::create_dir_all(cache)?;

    // 2) Read the blueprint references of every file, in parallel, and sort them into the route itself and
    //    the scenario (task) they belong to. Binary files are read directly (no serz64, no XML on disk);
    //    if that fails for a file, it is converted with serz64 as before.
    let per_file = compiled
        .par_iter()
        .map(|(src, key)| -> std::result::Result<FileRefs, (PathBuf, String)> { (|| -> Result<FileRefs> {
            let location = scenario_location(key, route_dir);
            let is_props = matches!(&location, Some((_, file)) if file.eq_ignore_ascii_case("ScenarioProperties.xml"));
            if !is_xml(src) && !is_props {
                if let Some((bytes, refs)) = fs::read(src).ok().and_then(|bytes| crate::serz_read::blueprint_refs(&bytes).ok().map(|refs| (bytes, refs))) {
                    let vehicles = match &location {
                        Some((_, file)) if file.eq_ignore_ascii_case("Scenario.bin") => {
                            crate::serz_read::consist_vehicle_refs(&bytes).unwrap_or_default().iter().map(|(_, b)| crate::assets::normalize(&b.path())).collect()
                        }
                        _ => Vec::new(),
                    };
                    return Ok(FileRefs { scenario: location.map(|(folder, _)| folder), scenario_name: None, refs, vehicles });
                }
            }
            let xml = convert(serz, src, key, cache)?;
            let text = fs::read_to_string(xml)?;
            let scenario_name = if is_props { scenario_name(&text, "English") } else { None };
            let vehicles = match &location {
                Some((_, file)) if file.to_ascii_lowercase().starts_with("scenario.") => crate::scenario_consists::parse_scenario_consists(&text).iter().flat_map(|c| c.vehicles.iter().map(|v| crate::assets::normalize(&v.blueprint.path()))).collect(),
                _ if is_props => menu_locos(&text),
                _ => Vec::new(),
            };
            Ok(FileRefs {
                vehicles,
                scenario: location.map(|(folder, _)| folder),
                scenario_name,
                refs: extract_blueprints(&text)?,
            })
        })().map_err(|e| (src.clone(), e.to_string())) })
        .collect::<Vec<_>>();
    // one broken file must not hide the whole list; when nothing can be read (no serz64), say so
    if !per_file.is_empty() && per_file.iter().all(|f| f.is_err()) {
        if let Some((_, why)) = per_file.iter().find_map(|f| f.as_ref().err()) {
            return Err(Error::Io(io::Error::other(why.clone())));
        }
    }
    let mut unreadable = Vec::new();
    let per_file: Vec<FileRefs> = per_file
        .into_iter()
        .map(|f| f.unwrap_or_else(|e| {
            unreadable.push(e);
            FileRefs { scenario: None, scenario_name: None, refs: Vec::new(), vehicles: Vec::new() }
        }))
        .collect();

    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut all: BTreeSet<BlueprintRef> = BTreeSet::new();
    let mut route_refs: BTreeSet<BlueprintRef> = BTreeSet::new();
    let mut by_scenario: BTreeMap<String, BTreeSet<BlueprintRef>> = BTreeMap::new();
    // Kept per file (same order as `compiled`), so step 5 only has to convert the files that use a missing blueprint.
    let file_refs: Vec<Vec<BlueprintRef>> = per_file.iter().map(|f| f.refs.clone()).collect();
    let mut scenario_vehicles: BTreeSet<String> = BTreeSet::new();
    for f in per_file {
        scenario_vehicles.extend(f.vehicles);
        if let (Some(folder), Some(name)) = (&f.scenario, f.scenario_name) {
            names.insert(folder.clone(), name);
        }
        match f.scenario {
            None => route_refs.extend(f.refs.iter().cloned()),
            Some(folder) => by_scenario.entry(folder).or_default().extend(f.refs.iter().cloned()),
        }
        all.extend(f.refs);
    }
    let (blueprints, invalid) = split_invalid(all.into_iter().collect());
    let (route_blueprints, _) = split_invalid(route_refs.into_iter().collect());

    // 4) Exact check of Assets\<Provider>\<Product>\<BlueprintID>, in parallel.
    let missing = missing_blueprints(&blueprints, index);
    let route_missing = missing_blueprints(&route_blueprints, index);

    // 5) Every use of a missing route blueprint, with the tile it is in (second read of the route's files).
    let route_missing_set: BTreeSet<&str> = route_missing.iter().map(String::as_str).collect();
    let missing_places: Vec<MissingPlace> = if route_missing_set.is_empty() {
        Vec::new()
    } else {
        compiled
            .par_iter()
            .zip(file_refs.par_iter())
            .filter(|((_, key), refs)| {
                scenario_location(key, route_dir).is_none() && refs.iter().any(|b| route_missing_set.contains(b.path().as_str()))
            })
            .flat_map_iter(|((src, key), _)| {
                let text = convert(serz, src, key, cache).ok().and_then(|xml| fs::read_to_string(xml).ok()).unwrap_or_default();
                let (file, kind) = (key_file_name(key), kind_of(key));
                extract_placements(&text)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(b, _)| route_missing_set.contains(b.path().as_str()))
                    .map(|(b, position)| MissingPlace { path: b.path(), position, file: file.clone(), kind, packed: key.starts_with("ap|") })
                    .collect::<Vec<_>>()
            })
            .collect()
    };

    // Per scenario: what it needs that the route does not already need (each asset is listed once).
    let mut scenarios = Vec::new();
    for (folder, refs) in by_scenario {
        let (valid, _) = split_invalid(refs.into_iter().collect());
        // one entry per file, however a reference spells it
        let mut seen = BTreeSet::new();
        let own: Vec<String> = missing_blueprints(&valid, index)
            .into_iter()
            .filter(|m| !route_missing.contains(m) && seen.insert(crate::assets::normalize(m)))
            .collect();
        if !own.is_empty() {
            let name = names.get(&folder).cloned().unwrap_or_else(|| folder.clone());
            scenarios.push(ScenarioMissing { folder, name, missing: own });
        }
    }
    scenarios.sort_by(|a, b| a.name.cmp(&b.name).then(a.folder.cmp(&b.folder)));

    Ok(ContentReport {
        compiled_files: compiled.len(),
        xml_files: compiled.len(),
        references: sorted_paths(&blueprints),
        route_missing,
        scenarios,
        scenario_vehicles,
        missing,
        ambiguous: Vec::new(),
        invalid,
        blueprints,
        missing_places,
        unreadable,
    })
}

/// One hit of [`find_objects`].
#[derive(Debug, Clone)]
pub struct ObjectHit {
    pub path: String,
    pub position: Option<Position>,
    pub file: String,
    pub kind: ItemKind,
}

/// Finds every use of a blueprint whose path contains `pattern` (case-insensitive) in the route's own
/// files (Networks, Scenery; not the scenarios), with tile file and position. At most `limit` hits.
/// Converts the route like [`check_content`] (cached), so the first call on a route is slow.
pub fn find_objects(
    route_dir: &Path,
    serz: &Path,
    work: &Path,
    cache: &Path,
    pattern: &str,
    limit: usize,
) -> Result<Vec<ObjectHit>> {
    let needle = pattern.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    scan_objects(route_dir, serz, work, cache, |p| p.contains(&needle), limit)
}

/// Every placed object of the route itself (Networks, Scenery; not the scenarios) with tile and position, for the
/// list of all used assets. Same conversion and cache as [`find_objects`]; no limit.
pub fn all_used_objects(route_dir: &Path, serz: &Path, work: &Path, cache: &Path) -> Result<Vec<ObjectHit>> {
    scan_objects(route_dir, serz, work, cache, |_| true, usize::MAX)
}

fn scan_objects(
    route_dir: &Path,
    serz: &Path,
    work: &Path,
    cache: &Path,
    keep: impl Fn(&str) -> bool + Sync,
    limit: usize,
) -> Result<Vec<ObjectHit>> {
    let route_dir = backslashed(route_dir);
    let serz = backslashed(serz);
    let work = backslashed(work);
    let _ = fs::remove_dir_all(&work);
    let in_dir = work.join("in");
    fs::create_dir_all(&in_dir)?;
    fs::create_dir_all(cache)?;
    let dirs = ["Networks", "Scenery"];
    let mut compiled = loose_compiled(&route_dir, &dirs);
    compiled.extend(extract_archive_compiled(&route_dir, &in_dir, &dirs)?);
    compiled.sort();
    compiled.dedup();
    let mut hits: Vec<ObjectHit> = compiled
        .par_iter()
        .map(|(src, key)| convert(&serz, src, key, cache).map(|xml| (xml, key)))
        .collect::<Result<Vec<_>>>()?
        .par_iter()
        .flat_map_iter(|(xml, key)| {
            let text = fs::read_to_string(xml).unwrap_or_default();
            let (file, kind) = (key_file_name(key), kind_of(key));
            extract_placements(&text)
                .unwrap_or_default()
                .into_iter()
                .filter(|(b, _)| keep(&b.path().to_lowercase()))
                .map(|(b, position)| ObjectHit { path: b.path(), position, file: file.clone(), kind })
                .collect::<Vec<_>>()
        })
        .collect();
    hits.sort_by(|a, b| a.path.cmp(&b.path).then(a.file.cmp(&b.file)));
    hits.truncate(limit);
    Ok(hits)
}

/// What one converted file contributes.
struct FileRefs {
    /// Scenario folder (directly under `Scenarios`), `None` for the route's own files.
    scenario: Option<String>,
    /// English display name, only from a scenario's `ScenarioProperties.xml`.
    scenario_name: Option<String>,
    refs: Vec<BlueprintRef>,
    /// Blueprints of the vehicles in the trains, for a `Scenario.bin`.
    vehicles: Vec<String>,
}

/// The file name behind a cache key (`loose|<path>|…` or `ap|<archive>|<mtime>|<entry>`).
pub(crate) fn key_file_name(key: &str) -> String {
    let path = if let Some(rest) = key.strip_prefix("ap|") {
        rest.rsplit('|').next().unwrap_or("").to_string()
    } else {
        let rest = key.strip_prefix("loose|").unwrap_or(key);
        rest.rsplitn(3, '|').last().unwrap_or("").to_string()
    };
    path.rsplit(['\\', '/']).next().unwrap_or("").to_string()
}

/// `.bin` files under the content folders of an unpacked route.
pub(crate) fn loose_compiled(route_dir: &Path, dirs: &[&str]) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for dir in dirs.iter().copied() {
        let base = route_dir.join(dir);
        if !base.is_dir() {
            continue;
        }
        for item in WalkDir::new(&base).follow_links(false).into_iter().flatten() {
            // Compiled files are converted; plain XML in Scenarios (ScenarioProperties.xml) is read as is.
            let wanted = (is_bin(item.path()) || (dir == "Scenarios" && is_xml(item.path()))) && !is_backup(item.path());
            if item.file_type().is_file() && wanted {
                let meta = item.metadata().ok();
                let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let mtime = meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let key = format!("loose|{}|{len}|{mtime}", item.path().display());
                out.push((item.path().to_path_buf(), key));
            }
        }
    }
    out
}

fn backslashed(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().replace('/', "\\"))
}

fn is_bin(path: &Path) -> bool {
    path.extension().map(|e| e.eq_ignore_ascii_case("bin")).unwrap_or(false)
}

/// A copy kept by an editor (`ScenarioBackup-<date>.bin`, `ScenarioPropertiesBackup-<date>.xml`): the game never reads
/// it, and it still names the vehicles that were replaced since.
fn is_backup(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("backup"))
}

/// The locomotives the scenario menu names (`LocoBP` in `ScenarioProperties.xml`), normalised.
fn menu_locos(xml: &str) -> Vec<String> {
    xml.split("<LocoBP")
        .skip(1)
        .filter_map(|rest| rest.split_once("</LocoBP>"))
        .filter_map(|(block, _)| extract_blueprints(&format!("<LocoBP{block}</LocoBP>")).ok())
        .flatten()
        .map(|b| crate::assets::normalize(&b.path()))
        .collect()
}

fn is_xml(path: &Path) -> bool {
    path.extension().map(|e| e.eq_ignore_ascii_case("xml")).unwrap_or(false)
}

/// Extracts the compiled content entries of every `.ap` in the route folder
/// (`MainContent.ap` and the scenario packs next to it) into `out`.
pub(crate) fn extract_archive_compiled(route_dir: &Path, out: &Path, dirs: &[&str]) -> Result<Vec<(PathBuf, String)>> {
    let mut archives: Vec<PathBuf> = fs::read_dir(route_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().map(|e| e.eq_ignore_ascii_case("ap")).unwrap_or(false))
        .collect();
    archives.sort();
    let mut all = Vec::new();
    for (n, ap) in archives.iter().enumerate() {
        all.extend(extract_one_archive(ap, out, n, dirs, route_dir)?);
    }
    Ok(all)
}

/// Number of compiled files of `dir` that lie only inside an `.ap` of the route (archives that cannot be opened count
/// nothing).
pub(crate) fn packed_only(route_dir: &Path, dir: &str) -> usize {
    let prefix = format!("{}/", dir.to_ascii_lowercase());
    let mut names = BTreeSet::new();
    for e in fs::read_dir(route_dir).into_iter().flatten().flatten() {
        let p = e.path();
        if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ap")) {
            continue;
        }
        let Some(zip) = File::open(&p).ok().and_then(|f| zip::ZipArchive::new(f).ok()) else { continue };
        for i in 0..zip.len() {
            let Some(Ok(n)) = zip.name_for_index(i) else { continue };
            let lower = n.replace('\\', "/").to_ascii_lowercase();
            if lower.starts_with(&prefix) && is_bin(Path::new(&lower)) && !is_backup(Path::new(&lower)) && !route_dir.join(&*n).is_file() {
                names.insert(lower);
            }
        }
    }
    names.len()
}

/// Extracts the compiled content entries of one archive. The archive is split
/// across threads; each thread opens its own handle. `n` keeps file names of
/// different archives apart.
fn extract_one_archive(ap: &Path, out: &Path, n: usize, dirs: &[&str], route_dir: &Path) -> Result<Vec<(PathBuf, String)>> {
    let ap = ap.to_path_buf();
    let ap_mtime = fs::metadata(&ap)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let names: Vec<(usize, String)> = {
        let file = File::open(&ap)?;
        let mut zip = zip::ZipArchive::new(file)?;
        (0..zip.len())
            .filter_map(|i| {
                let entry = zip.by_index(i).ok()?;
                let name = entry.name().ok()?.to_string();
                let lower = name.to_ascii_lowercase();
                let in_content = dirs
                    .iter()
                    .any(|d| lower.starts_with(&format!("{}/", d.to_ascii_lowercase())));
                let plain_scenario_xml = is_xml(Path::new(&name)) && lower.starts_with("scenarios/");
                let wanted = !entry.is_dir() && in_content && (is_bin(Path::new(&name)) || plain_scenario_xml) && !is_backup(Path::new(&name));
                // a loose file of the same name is what the game reads (e.g. a tile changed here or in the editor)
                (wanted && !route_dir.join(&name).is_file()).then_some((i, name))
            })
            .collect()
    };
    if names.is_empty() {
        return Ok(Vec::new());
    }

    let threads = rayon::current_num_threads().max(1);
    let chunk = names.len().div_ceil(threads);
    let results: Vec<Result<Vec<(PathBuf, String)>>> = names
        .chunks(chunk)
        .collect::<Vec<_>>()
        .par_iter()
        .map(|part| -> Result<Vec<(PathBuf, String)>> {
            let mut zip = zip::ZipArchive::new(File::open(&ap)?)?;
            let mut written = Vec::with_capacity(part.len());
            for (idx, name) in part.iter() {
                let mut entry = zip.by_index(*idx)?;
                let dest = out.join(format!("ap{n:02}_{idx:06}_{}", name.replace(['/', '\\'], "__")));
                let mut buf = Vec::with_capacity(entry.size() as usize);
                entry.read_to_end(&mut buf)?;
                fs::write(&dest, &buf)?;
                let key = format!("ap|{}|{ap_mtime}|{name}", ap.display());
                written.push((dest, key));
            }
            Ok(written)
        })
        .collect();

    let mut all = Vec::new();
    for r in results {
        all.extend(r?);
    }
    Ok(all)
}

/// Runs `serz64 <in> /xml:<out>` and returns the XML path.
pub(crate) fn convert(serz: &Path, src: &Path, key: &str, cache: &Path) -> Result<PathBuf> {
    // Plain XML needs no conversion.
    if is_xml(src) {
        return Ok(src.to_path_buf());
    }
    // Reuse an earlier conversion of the same file (same path, size, mtime).
    let dest = cache.join(format!("{:016x}.xml", fnv1a(key)));
    if dest.metadata().map(|m| m.len() > 0).unwrap_or(false) {
        // Mark it as used, so that pruning old cache files keeps what current checks still need.
        if let Ok(f) = fs::OpenOptions::new().write(true).open(&dest) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Ok(dest);
    }
    let tmp = cache.join(format!("{:016x}.part.xml", fnv1a(key)));

    let mut cmd = Command::new(serz);
    cmd.arg(src).arg(format!("/xml:{}", tmp.display()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output()?;
    if !output.status.success() || !tmp.is_file() {
        return Err(Error::Io(io::Error::other(format!(
            "serz failed for {} (exit {:?}): {}{}",
            src.display(),
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))));
    }
    fs::rename(&tmp, &dest)?;
    Ok(dest)
}

/// FNV-1a, stable across runs and Rust versions (unlike `DefaultHasher`).
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The scenario folder (directly under `Scenarios`) and the file name of a file, judged by its cache key.
/// `None` for files outside a scenario folder.
fn scenario_location(key: &str, route_dir: &Path) -> Option<(String, String)> {
    let rel: String = if let Some(rest) = key.strip_prefix("ap|") {
        // ap|<archive path>|<mtime>|<entry name>
        rest.rsplit('|').next()?.to_string()
    } else {
        // loose|<path>|<len>|<mtime>
        let rest = key.strip_prefix("loose|").unwrap_or(key);
        let path = rest.rsplitn(3, '|').last()?;
        let route = route_dir.to_string_lossy().to_ascii_lowercase();
        if !path.to_ascii_lowercase().starts_with(&route) {
            return None;
        }
        path.get(route.len()..)?.to_string()
    };
    let parts: Vec<&str> = rel.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    let idx = parts.iter().position(|p| p.eq_ignore_ascii_case("scenarios"))?;
    if parts.len() < idx + 3 {
        return None;
    }
    Some((parts[idx + 1].to_string(), parts[parts.len() - 1].to_string()))
}

/// Order in which the other languages are tried when the wanted one is empty.
const NAME_FALLBACK: [&str; 8] = ["English", "German", "Dutch", "Spanish", "Italian", "French", "Polish", "Russian"];

/// The display name in a scenario's `ScenarioProperties.xml` in `language`; if that is empty the first filled one of
/// English, German, Dutch, Spanish, Italian, French, Polish, Russian (many scenarios carry only one language).
pub(crate) fn scenario_name(xml: &str, language: &str) -> Option<String> {
    const ORDER: [&str; 8] = ["English", "German", "French", "Italian", "Spanish", "Dutch", "Polish", "Russian"];
    let mut reader = Reader::from_str(xml);
    let mut in_display = false;
    let mut current: Option<&'static str> = None;
    let mut text = String::new();
    let mut names: std::collections::HashMap<&'static str, String> = std::collections::HashMap::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf).ok()? {
            Event::Start(e) => {
                let local = e.local_name();
                let local = local.as_ref();
                if local == "DisplayName" {
                    in_display = true;
                } else if in_display {
                    current = ORDER.iter().copied().find(|l| *l == local);
                    text.clear();
                }
            }
            Event::Text(t) if current.is_some() => text.push_str(&t.into_inner()),
            Event::GeneralRef(r) if current.is_some() => {
                if let Some(s) = resolve_ref(&r) {
                    text.push_str(&s);
                }
            }
            Event::End(e) => {
                if e.local_name().as_ref() == "DisplayName" {
                    break;
                }
                if let Some(lang) = current.take() {
                    let s = text.trim();
                    if !s.is_empty() {
                        names.insert(lang, s.to_string());
                    }
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    std::iter::once(language).chain(NAME_FALLBACK).find_map(|l| names.remove(l))
}

/// Blueprint files (`.xml`) of `provider\product` below `scenery` or `railvehicles` that no reference of the route
/// uses, as lower-case index keys relative to `Assets`. Whether the "Display items NOT used" looks at
/// exactly these folders is not verified.
pub fn unused_items(index: &AssetIndex, used: &[BlueprintRef], provider: &str, product: &str) -> Vec<String> {
    let used: std::collections::HashSet<String> = used.iter().map(|b| crate::assets::normalize(&b.path())).collect();
    let mut out = Vec::new();
    for sub in ["scenery", "railvehicles"] {
        let prefix = format!("{provider}\\{product}\\{sub}\\");
        for key in index.keys_under(&prefix) {
            if key.ends_with(".xml") && !used.contains(key) {
                out.push(key.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod vehicle_source_tests {
    use super::{is_backup, menu_locos};
    use std::path::Path;

    #[test]
    fn backups_are_not_read_and_the_menu_loco_is_a_vehicle() {
        assert!(is_backup(Path::new("s/ScenarioBackup-20240413-214608.bin")));
        assert!(is_backup(Path::new("Scenarios/a/ScenarioPropertiesBackup-20240413-214608.xml")));
        assert!(!is_backup(Path::new("Scenarios/a/Scenario.bin")));
        let xml = "<a><LocoBP><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID>\
            <Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID>\
            <BlueprintID>Alba\\L.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></LocoBP></a>";
        assert_eq!(menu_locos(xml), [crate::assets::normalize("P\\Q\\Alba\\L.xml")]);
    }
}

#[cfg(test)]
mod unused_tests {
    use super::*;

    #[test]
    fn lists_unused_blueprints_of_a_product() {
        let root = std::env::temp_dir().join("ts-tools-unused-test").join("Assets");
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("P").join("X").join("Scenery");
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["a.xml", "b.xml", "b.bin"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let index = AssetIndex::scan(&root).unwrap();
        let used = vec![BlueprintRef { provider: "P".into(), product: "X".into(), id: "Scenery\\A.xml".into() }];
        assert_eq!(unused_items(&index, &used, "P", "X"), vec!["p\\x\\scenery\\b.xml".to_string()]);
    }
}

#[cfg(test)]
mod scenario_name_tests {
    use super::scenario_name;

    fn xml(en: &str, de: &str) -> String {
        format!("<c><DisplayName><L><English>{en}</English><French></French><German>{de}</German></L></DisplayName></c>")
    }

    #[test]
    fn english_wins_then_first_filled_language() {
        assert_eq!(scenario_name(&xml("A &amp; B", "Z"), "English").as_deref(), Some("A & B"));
        assert_eq!(scenario_name(&xml("", "Nur Deutsch"), "English").as_deref(), Some("Nur Deutsch"));
        assert_eq!(scenario_name(&xml("  ", ""), "English"), None);
        // The chosen language wins, then the fallback order English, German, Dutch, Spanish, Italian, French, Polish, Russian.
        assert_eq!(scenario_name(&xml("En", "De"), "German").as_deref(), Some("De"));
        assert_eq!(scenario_name(&xml("En", "De"), "French").as_deref(), Some("En"));
        let multi = "<c><DisplayName><L><English></English><German></German><Dutch>Nl</Dutch><Spanish>Es</Spanish><French>Fr</French></L></DisplayName></c>";
        assert_eq!(scenario_name(multi, "Polish").as_deref(), Some("Nl"));
    }
}

#[cfg(test)]
mod vehicle_reference_tests {
    use super::is_vehicle_reference;

    #[test]
    fn vehicle_references_are_recognised() {
        assert!(is_vehicle_reference("P\\Q\\RailVehicles\\Electric\\a.xml") && is_vehicle_reference("P/Q/railvehicles/a.bin"));
        assert!(!is_vehicle_reference("P\\Q\\Scenery\\a.xml") && !is_vehicle_reference("RailVehicles\\Q\\Scenery\\a.xml"));
    }
}

#[cfg(test)]
mod vehicle_filter_tests {
    use super::*;

    #[test]
    fn vehicles_in_oddly_named_folders_are_not_task_assets() {
        let report = ContentReport {
            scenarios: vec![ScenarioMissing {
                folder: "s".into(),
                name: "s".into(),
                missing: vec![r"P\Q\Frachtw\Sgns_Solo.xml".into(), r"P\Q\Elloks\used.xml".into(), r"P\Q\Weather\Rain.xml".into(), r"A\B\RailVehicles\x.xml".into()],
            }],
            scenario_vehicles: [r"P\Q\Frachtw\Sgns.xml", r"P\Q\Elloks\used.xml"].iter().map(|p| crate::assets::normalize(p)).collect(),
            ..ContentReport::default()
        };
        let got: Vec<&String> = report.scenario_missing_assets().into_iter().flat_map(|(_, m)| m).collect();
        assert_eq!(got, vec![r"P\Q\Weather\Rain.xml"]);
    }
}
