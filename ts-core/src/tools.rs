//! Smaller utilities: rolling stock list, CSV export,
//! packaging a route's assets, cache clean-up.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::assets::Location;
use crate::error::Result;
use crate::route::BlueprintRef;
use crate::AssetIndex;

/// Blueprints of rolling stock (anything under `RailVehicles`), as sorted distinct paths.
pub fn stock_used(blueprints: &[BlueprintRef]) -> Vec<String> {
    let mut out: Vec<String> = blueprints
        .iter()
        .map(BlueprintRef::path)
        .filter(|p| {
            p.to_ascii_lowercase()
                .split(['\\', '/'])
                .any(|part| part == "railvehicles")
        })
        .collect();
    out.sort_by_key(|p| p.to_lowercase());
    out.dedup_by_key(|p| p.to_lowercase());
    out
}

/// Writes one column of values as CSV (header `header`, quoted, UTF-8 with BOM for Excel).
pub fn write_csv(path: &Path, header: &str, rows: &[String]) -> Result<()> {
    let mut text = String::from('\u{feff}');
    text.push_str(header);
    text.push_str("\r\n");
    for r in rows {
        text.push('"');
        text.push_str(&r.replace('"', "\"\""));
        text.push_str("\"\r\n");
    }
    fs::write(path, text)?;
    Ok(())
}

/// Outcome of [`package_assets`].
#[derive(Debug, Default)]
pub struct PackageResult {
    pub copied: usize,
    /// Blueprints that exist nowhere (not copied).
    pub missing: Vec<String>,
}

/// Copies every blueprint's file into `dest\<Provider>\<Product>\…`, the layout of `Assets`.
/// Loose files are copied, files inside an `.ap` are extracted. The compiled spelling
/// (`.xml` -> `.bin`) is taken when the source spelling is not installed.
pub fn package_assets(blueprints: &[BlueprintRef], index: &AssetIndex, dest: &Path) -> Result<PackageResult> {
    let mut result = PackageResult::default();
    for b in blueprints {
        let path = b.path();
        let candidates = crate::compiled_alternatives(&path);
        let found = candidates
            .iter()
            .find_map(|c| index.locate(c).map(|loc| (c.clone(), loc)));
        let Some((name, location)) = found else {
            result.missing.push(path);
            continue;
        };
        let target = dest.join(name.replace('\\', "/"));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        match location {
            Location::Loose(src) => {
                fs::copy(src, &target)?;
            }
            Location::Archive { ap, entry } => extract_entry(&ap, &entry, &target)?,
        }
        result.copied += 1;
    }
    result.missing.sort();
    result.missing.dedup();
    Ok(result)
}

/// Extracts the archive entry whose name equals `entry` (case-insensitive, `/` or `\`).
fn extract_entry(ap: &Path, entry: &str, target: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(File::open(ap)?)?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let Ok(name) = file.name() else { continue };
        if name.replace('/', "\\").eq_ignore_ascii_case(entry) {
            let mut buf = Vec::with_capacity(file.size() as usize);
            file.read_to_end(&mut buf)?;
            fs::write(target, buf)?;
            return Ok(());
        }
    }
    Err(io::Error::other(format!("{entry} not found in {}", ap.display())).into())
}

/// Deletes the contents of `RailWorks\Temp`. Returns how many entries were removed.
pub fn clear_temp(railworks: &Path) -> Result<usize> {
    let dir = railworks.join("Temp");
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut n = 0;
    for e in fs::read_dir(&dir)?.flatten() {
        let p = e.path();
        let ok = if p.is_dir() { fs::remove_dir_all(&p).is_ok() } else { fs::remove_file(&p).is_ok() };
        n += ok as usize;
    }
    Ok(n)
}

/// What to do with `SDBCache.bin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheAction {
    Delete,
    /// Rename to `SDBCache.bak` (replacing an old backup).
    Backup,
    /// Rename `SDBCache.bak` back to `SDBCache.bin`.
    Restore,
}

/// The scenario cache of an installation: `RailWorks\Content\SDBCache.bin`.
pub fn sdb_cache_path(railworks: &Path) -> PathBuf {
    railworks.join("Content").join("SDBCache.bin")
}

/// Applies `action` to `RailWorks\Content\SDBCache.bin` (and its `.MD5`, which is moved or deleted along with it).
/// Returns `false` if there was nothing to do.
pub fn sdb_cache(railworks: &Path, action: CacheAction) -> Result<bool> {
    let bin = sdb_cache_path(railworks);
    let bak = bin.with_extension("bak");
    let md5 = |p: &Path| PathBuf::from(format!("{}.MD5", p.display()));
    match action {
        CacheAction::Delete if bin.is_file() => {
            fs::remove_file(&bin)?;
            let _ = fs::remove_file(md5(&bin));
        }
        CacheAction::Backup if bin.is_file() => {
            let _ = fs::remove_file(&bak);
            fs::rename(&bin, &bak)?;
            let _ = fs::remove_file(md5(&bak));
            if md5(&bin).is_file() {
                fs::rename(md5(&bin), md5(&bak))?;
            }
        }
        CacheAction::Restore if bak.is_file() => {
            let _ = fs::remove_file(&bin);
            let _ = fs::remove_file(md5(&bin));
            fs::rename(&bak, &bin)?;
            if md5(&bak).is_file() {
                fs::rename(md5(&bak), md5(&bin))?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Every `.ap` file below `root`, sorted.
pub fn list_ap_files(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| {
            e.file_type().is_file()
                && e.path().extension().map(|x| x.eq_ignore_ascii_case("ap")).unwrap_or(false)
        })
        .map(|e| e.into_path())
        .collect();
    out.sort();
    out
}

/// Rolling stock used by every route (including its scenarios), one row per route and vehicle:
/// `route,stock path,installed|missing`. Routes that fail to convert are listed as `route,ERROR …,`.
/// Heavy on the first run (every route is converted with `serz64`); later runs use the cache.
pub fn stock_of_all_routes(
    railworks: &Path,
    index: &AssetIndex,
    work: &Path,
    cache: &Path,
) -> Vec<String> {
    let serz = railworks.join("serz64.exe");
    let mut rows = Vec::new();
    for r in crate::list_routes(railworks).into_iter().chain(crate::route_park::list_parked(railworks)) {
        let Some(dir) = r.route_file.parent().map(Path::to_path_buf) else { continue };
        match crate::content::check_content(&dir, &serz, index, work, cache) {
            Ok(report) => {
                let missing: std::collections::BTreeSet<&str> = report.missing.iter().map(String::as_str).collect();
                for s in stock_used(&report.blueprints) {
                    let state = if missing.contains(s.as_str()) { "missing" } else { "installed" };
                    rows.push(format!("{},{},{state}", r.folder, s.replace(',', " ")));
                }
            }
            Err(e) => rows.push(format!("{},ERROR {},", r.folder, e.to_string().replace(',', " "))),
        }
    }
    rows
}

/// Rolling stock of one scenario, rows `route,scenario,stock path,installed|missing` (distinct vehicles of its
/// consists). Scenarios that cannot be read give `route,scenario,ERROR …,`.
pub fn stock_of_route_scenarios(route_dir: &Path, index: &AssetIndex, serz: &Path, work: &Path) -> Vec<String> {
    let route = route_dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut rows = Vec::new();
    for sc in list_scenarios(route_dir, "English") {
        match crate::scenario_consists::read_scenario_consists(route_dir, &sc.folder, serz, work) {
            Ok(consists) => {
                let mut stock = std::collections::BTreeSet::new();
                let mut missing = std::collections::BTreeSet::new();
                for c in &consists {
                    for v in &c.vehicles {
                        stock.insert(v.blueprint.path());
                    }
                    missing.extend(c.missing(index));
                }
                for s in stock {
                    let state = if missing.contains(&s) { "missing" } else { "installed" };
                    rows.push(format!("{route},{},{},{state}", sc.folder, s.replace(',', " ")));
                }
            }
            Err(e) => rows.push(format!("{route},{},ERROR {},", sc.folder, e.to_string().replace(',', " "))),
        }
    }
    rows
}

/// [`stock_of_route_scenarios`] for every route (very slow: every scenario is converted with `serz64`).
pub fn stock_of_all_scenarios(railworks: &Path, index: &AssetIndex, work: &Path) -> Vec<String> {
    let serz = railworks.join("serz64.exe");
    let mut rows = Vec::new();
    for r in crate::list_routes(railworks).into_iter().chain(crate::route_park::list_parked(railworks)) {
        let Some(dir) = r.route_file.parent() else { continue };
        rows.extend(stock_of_route_scenarios(dir, index, &serz, work));
    }
    rows
}

/// Suffix appended to every non-empty language of the clone's `<DisplayName>`.
pub const CLONE_NAME_SUFFIX: &str = " (Kopie)";

/// Why a name typed for a clone is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneNameProblem {
    Empty,
    /// A character that is not allowed in a file path.
    BadChar(char),
    /// Another scenario of the route already has this name (case ignored).
    Taken,
}

/// Checks a name typed for a clone against the names already used in the route; returns it trimmed.
pub fn check_clone_name(name: &str, used: &[String]) -> std::result::Result<String, CloneNameProblem> {
    let n = name.trim();
    if n.is_empty() {
        return Err(CloneNameProblem::Empty);
    }
    if let Some(c) = n.chars().find(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()) {
        return Err(CloneNameProblem::BadChar(c));
    }
    if used.iter().any(|u| u.trim().to_lowercase() == n.to_lowercase()) {
        return Err(CloneNameProblem::Taken);
    }
    Ok(n.to_string())
}

/// The two `sUInt64` values of a `cGUID`'s `<UUID>` for a GUID string: the 16 GUID bytes in Windows order
/// (Data1, Data2, Data3 little-endian, then the last 8 bytes as written), read as two little-endian u64.
/// Checked against 1309 of 1310 installed `ScenarioProperties.xml` (one file has a UUID that does not match
/// its own DevString).
pub fn guid_to_uuid(guid: &str) -> Option<(u64, u64)> {
    let g = guid.trim();
    let b = g.as_bytes();
    if b.len() != 36 || b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
        return None;
    }
    let hex = |s: &str| u64::from_str_radix(s, 16).ok();
    let (d1, d2, d3) = (hex(&g[0..8])?, hex(&g[9..13])?, hex(&g[14..18])?);
    let tail = format!("{}{}", &g[19..23], &g[24..36]);
    let mut rest = [0u8; 8];
    for (i, byte) in rest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(tail.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some((d1 | (d2 << 32) | (d3 << 48), u64::from_le_bytes(rest)))
}

/// The scenario's own id in `ScenarioProperties.xml`: the first `<ID>…</ID>` block (UUID values, DevString).
/// Returns `(uuid0, uuid1, devstring)`.
pub fn scenario_own_id(xml: &str) -> Option<(u64, u64, String)> {
    let a = xml.find("<ID>")?;
    let b = xml[a..].find("</ID>")? + a;
    let block = &xml[a..b];
    let nums: Vec<u64> = element_texts(block, "e").iter().filter_map(|(s, e)| block[*s..*e].trim().parse().ok()).collect();
    let dev = element_texts(block, "DevString").first().map(|(s, e)| block[*s..*e].trim().to_string())?;
    match nums.as_slice() {
        [u0, u1] => Some((*u0, *u1, dev)),
        _ => None,
    }
}

/// Text ranges of all `<tag …>text</tag>` in `s` (not of empty elements).
fn element_texts(s: &str, tag: &str) -> Vec<(usize, usize)> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = s[at..].find(&open) {
        let o = at + i;
        let after = o + open.len();
        at = after;
        if !matches!(s.as_bytes().get(after), Some(b' ' | b'>')) {
            continue;
        }
        let Some(gt) = s[o..].find('>').map(|g| g + o) else { break };
        if s.as_bytes()[gt - 1] == b'/' {
            continue;
        }
        let Some(end) = s[gt..].find(&close).map(|e| e + gt) else { break };
        out.push((gt + 1, end));
        at = end + close.len();
    }
    out
}

/// Replaces the text ranges (sorted, non-overlapping) of `s` with what `f` returns for the old text.
fn replace_ranges(s: &str, ranges: &[(usize, usize)], f: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(s.len() + 64);
    let mut pos = 0;
    for (a, b) in ranges {
        out.push_str(&s[pos..*a]);
        out.push_str(&f(&s[*a..*b]));
        pos = *b;
    }
    out.push_str(&s[pos..]);
    out
}

/// `ScenarioProperties.xml` of a clone: the own `<ID>` (both UUID values and DevString) becomes `new_guid`,
/// every non-empty language of `<DisplayName>` gets [`CLONE_NAME_SUFFIX`], `WorkshopId`/`WorkshopBy` become 0
/// (the clone is no Workshop item). Localisation keys, relay ids and all other GUIDs stay. `None` if the
/// `<ID>` block is missing or malformed.
///
/// `name` (plain text, escaped here) replaces the suffix: every non-empty language of `<DisplayName>` becomes that
/// name; when no language has text, an empty `<English …></English>` gets it.
pub fn clone_properties_xml(xml: &str, new_guid: &str, name: Option<&str>) -> Option<String> {
    let (u0, u1) = guid_to_uuid(new_guid)?;
    scenario_own_id(xml)?;
    let a = xml.find("<ID>")?;
    let b = xml[a..].find("</ID>")? + a;
    let block = &xml[a..b];
    let mut ranges: Vec<(usize, usize)> = element_texts(block, "e");
    let new_nums = [u0.to_string(), u1.to_string()];
    let mut new_block = String::new();
    let mut pos = 0;
    for (i, (s, e)) in ranges.drain(..).enumerate().take(2) {
        new_block.push_str(&block[pos..s]);
        new_block.push_str(&new_nums[i]);
        pos = e;
    }
    new_block.push_str(&block[pos..]);
    let dev = element_texts(&new_block, "DevString");
    let new_block = replace_ranges(&new_block, &dev[..1.min(dev.len())], |_| new_guid.to_string());
    let mut out = format!("{}{}{}", &xml[..a], new_block, &xml[b..]);
    if let Some(da) = out.find("<DisplayName>") {
        if let Some(db) = out[da..].find("</DisplayName>").map(|x| x + da) {
            let block = out[da..db].to_string();
            let mut ranges = Vec::new();
            for lang in ["English", "French", "Italian", "German", "Spanish", "Dutch", "Polish", "Russian"] {
                ranges.extend(element_texts(&block, lang).into_iter().filter(|(s, e)| !block[*s..*e].trim().is_empty()));
            }
            ranges.sort();
            let new_block = match name {
                None => replace_ranges(&block, &ranges, |t| format!("{t}{CLONE_NAME_SUFFIX}")),
                Some(n) => {
                    if ranges.is_empty() {
                        ranges.extend(element_texts(&block, "English").into_iter().take(1));
                    }
                    let text = crate::scenario_fields::escape(n.trim());
                    replace_ranges(&block, &ranges, |_| text.clone())
                }
            };
            out = format!("{}{}{}", &out[..da], new_block, &out[db..]);
        }
    }
    for tag in ["WorkshopId", "WorkshopBy"] {
        let r = element_texts(&out, tag);
        out = replace_ranges(&out, &r[..1.min(r.len())], |_| "0".to_string());
    }
    Some(out)
}

/// Replaces every occurrence of `old` in `data` by `new` (same length). Returns the number of replacements.
fn patch_bytes(data: &mut [u8], old: &[u8], new: &[u8], ignore_ascii_case: bool) -> usize {
    debug_assert_eq!(old.len(), new.len());
    if old.is_empty() || data.len() < old.len() {
        return 0;
    }
    let mut n = 0;
    let mut i = 0;
    while i + old.len() <= data.len() {
        let hit = if ignore_ascii_case { data[i..i + old.len()].eq_ignore_ascii_case(old) } else { &data[i..i + old.len()] == old };
        if hit {
            let upper = ignore_ascii_case && data[i..i + old.len()].iter().any(|c| c.is_ascii_uppercase());
            for (k, c) in new.iter().enumerate() {
                data[i + k] = if upper { c.to_ascii_uppercase() } else { *c };
            }
            n += 1;
            i += old.len();
        } else {
            i += 1;
        }
    }
    n
}

/// Files a clone must not take over: the running save (`CurrentSave.bin`, it carries the old id) and backups
/// (`*.bak`, `*.bak1`…, `ScenarioPropertiesBackup-*`; restoring one would bring the old id back).
fn skip_in_clone(rel: &Path) -> bool {
    let name = rel.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if name == "currentsave.bin" || name == "currentsave.bin.md5" || name.starts_with("scenariopropertiesbackup") {
        return true;
    }
    match name.rfind(".bak") {
        Some(i) => name[i + 4..].chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

fn remove_md5_of(file: &Path) {
    let mut md5 = file.as_os_str().to_owned();
    md5.push(".MD5");
    let _ = fs::remove_file(PathBuf::from(md5));
}

/// Copies one scenario (`Scenarios\<folder>`) of a route to a new GUID folder, from loose files
/// or out of the route's `.ap` files (the loose copy is complete: loose files win, the rest comes from the
/// archives). Returns the new folder name and the number of files.
///
/// The game keys scenarios on the id inside `ScenarioProperties.xml` (`<ID>`: two UUID values and the
/// DevString), not on the folder name: in the installed `Content\SDBCache.bin` there is one entry per id, and
/// copies that kept the inner id of their original had no entry. So the copy gets a new id everywhere the old
/// one occurs: `<ID>` in `ScenarioProperties.xml` (and [`CLONE_NAME_SUFFIX`] on the display name, Workshop ids
/// cleared) plus a same-length byte patch of the old GUID text in every other non-media file of the copy, and of
/// the raw UUID values in `.bin` files that held the GUID text. Found in the install: `"route,scenario"` GUID
/// pairs in `ScenarioNetworkProperties.bin`, leftover `ScenarioProperties.bin`, own-folder paths
/// (`Content/Routes/<route>/Scenarios/<scenario>/`) in language-folder XML, the source path and GUID strings in
/// `ScenarioScript.lua/.luac` (same length, so the compiled script stays valid). `Scenario.bin` and
/// `InitialSave.bin` were checked to contain no own id. `.MD5` files of rewritten files are deleted (the game
/// recreates them); `CurrentSave.bin` and backups are not copied. On an error the half-made copy is removed.
/// `name`: the clone's display name instead of the suffix (see [`clone_properties_xml`]); the folder id is new either way.
pub fn clone_scenario(route_dir: &Path, folder: &str, name: Option<&str>) -> Result<(String, usize)> {
    if !plain_folder(folder) {
        return Err(io::Error::other("ungültiger Ordnername").into());
    }
    let scen_root = route_dir.join("Scenarios");
    let new_id = new_route_id();
    let dst = scen_root.join(&new_id);
    let res = copy_scenario_files(route_dir, folder, &dst).and_then(|n| {
        if n == 0 {
            return Err(io::Error::other(format!("Szenario {folder} nicht gefunden")).into());
        }
        // the copy inherits the read-only flags of the original, its id could not be written
        make_writable(&dst);
        give_clone_new_id(&dst, folder, &new_id, name)?;
        Ok(n)
    });
    match res {
        Ok(n) => Ok((new_id, n)),
        Err(e) => {
            let _ = fs::remove_dir_all(&dst);
            Err(e)
        }
    }
}

/// Rewrites the own id of the copied scenario in `dst` (see [`clone_scenario`]).
fn give_clone_new_id(dst: &Path, old_folder: &str, new_id: &str, name: Option<&str>) -> Result<()> {
    let props = dst.join("ScenarioProperties.xml");
    if !props.is_file() {
        return Err(io::Error::other("ScenarioProperties.xml fehlt in der Kopie").into());
    }
    let xml = String::from_utf8_lossy(&fs::read(&props)?).into_owned();
    let (u0, u1, old_dev) = scenario_own_id(&xml).ok_or_else(|| io::Error::other("Szenario-ID (<ID>) fehlt in ScenarioProperties.xml"))?;
    let new_xml = clone_properties_xml(&xml, new_id, name).ok_or_else(|| io::Error::other("Szenario-ID (<ID>) nicht lesbar"))?;
    fs::write(&props, new_xml)?;
    remove_md5_of(&props);
    let (n0, n1) = guid_to_uuid(new_id).ok_or_else(|| io::Error::other("neue ID ungültig"))?;
    let mut olds: Vec<String> = vec![old_dev.to_ascii_lowercase()];
    if old_folder.len() == 36 && !olds.contains(&old_folder.to_ascii_lowercase()) {
        olds.push(old_folder.to_ascii_lowercase());
    }
    const MEDIA: [&str; 11] = ["md5", "wav", "ogg", "mp3", "dds", "png", "jpg", "jpeg", "tgpcdx", "geopcdx", "ace"];
    for item in walkdir::WalkDir::new(dst).into_iter().flatten() {
        let p = item.path();
        let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if !item.file_type().is_file() || MEDIA.contains(&ext.as_str()) {
            continue;
        }
        let mut data = fs::read(p)?;
        let mut n = 0;
        for old in olds.iter().filter(|o| o.len() == new_id.len()) {
            n += patch_bytes(&mut data, old.as_bytes(), new_id.as_bytes(), true);
        }
        // The raw UUID values only where the GUID text was found too (a binary ScenarioProperties) and only if
        // they are distinctive: an id like 00000001-0000-… gives 1 and 0, which occur everywhere.
        let distinctive = |v: u64| {
            let mut b: Vec<u8> = v.to_le_bytes().into_iter().filter(|x| *x != 0).collect();
            b.sort_unstable();
            b.dedup();
            b.len() >= 5
        };
        if n > 0 && ext == "bin" {
            for (old, new) in [(u0, n0), (u1, n1)] {
                if distinctive(old) {
                    n += patch_bytes(&mut data, &old.to_le_bytes(), &new.to_le_bytes(), false);
                }
            }
        }
        if n > 0 {
            fs::write(p, &data)?;
            remove_md5_of(p);
        }
    }
    Ok(())
}

/// Copies the files of scenario `folder` (loose, then missing ones from the `.ap` files) into `dst`.
fn copy_scenario_files(route_dir: &Path, folder: &str, dst: &Path) -> Result<usize> {
    let mut n = 0;
    let src = route_dir.join("Scenarios").join(folder);
    if src.is_dir() {
        for item in walkdir::WalkDir::new(&src).follow_links(false).into_iter().flatten() {
            let rel = item.path().strip_prefix(&src).map_err(io::Error::other)?;
            let target = dst.join(rel);
            if item.file_type().is_dir() {
                fs::create_dir_all(&target)?;
            } else if item.file_type().is_file() && !skip_in_clone(rel) {
                fs::copy(item.path(), &target)?;
                n += 1;
            }
        }
    }
    for ap in list_ap_files(route_dir) {
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            let Ok(name) = entry.name().map(|n| n.to_string()) else { continue };
            let parts: Vec<&str> = name.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
            if entry.is_dir()
                || parts.len() < 3
                || !parts[0].eq_ignore_ascii_case("scenarios")
                || !parts[1].eq_ignore_ascii_case(folder)
                || parts.iter().any(|p| *p == ".." || p.contains(':'))
            {
                continue;
            }
            let rel: PathBuf = parts[2..].iter().collect();
            if skip_in_clone(&rel) {
                continue;
            }
            let target = dst.join(rel);
            if target.exists() {
                continue; // the loose copy wins
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            crate::editor::write_atomic(&target, &buf)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Deletes a loose scenario folder. A scenario that only exists inside an `.ap` cannot be deleted.
pub fn delete_scenario(route_dir: &Path, folder: &str) -> Result<()> {
    if !plain_folder(folder) {
        return Err(io::Error::other("ungültiger Ordnername").into());
    }
    let dir = route_dir.join("Scenarios").join(folder);
    if !dir.is_dir() {
        return Err(io::Error::other("Szenario liegt nur in einer .ap-Datei und kann nicht gelöscht werden").into());
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

/// A route folder name must be a single plain component (no separators, no `..`).
fn plain_folder(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['\\', '/', ':'])
}

/// Copies the whole folder `Content\Routes\<folder>` to `Content\Routes\<new_folder>`.
/// Fails if the target exists. Returns the number of files copied. The copy keeps the
/// route's own id inside `RouteProperties.xml` (not verified against a real game run).
pub fn copy_route(routes_dir: &Path, folder: &str, new_folder: &str) -> Result<usize> {
    if !plain_folder(folder) || !plain_folder(new_folder) {
        return Err(io::Error::other("ungültiger Ordnername").into());
    }
    let src = routes_dir.join(folder);
    let dst = routes_dir.join(new_folder);
    if !src.is_dir() {
        return Err(io::Error::other(format!("{} nicht gefunden", src.display())).into());
    }
    if dst.exists() {
        return Err(io::Error::other(format!("{} existiert schon", dst.display())).into());
    }
    let mut n = 0;
    for item in walkdir::WalkDir::new(&src).follow_links(false).into_iter().flatten() {
        let rel = item.path().strip_prefix(&src).map_err(io::Error::other)?;
        let target = dst.join(rel);
        if item.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if item.file_type().is_file() {
            fs::copy(item.path(), &target)?;
            // the game ships many files read-only; the language keys of the copy get rewritten
            crate::editor::unlock(&target);
            n += 1;
        }
    }
    Ok(n)
}

/// [`copy_route`] plus the language files: the clone gets new localisation keys for the route name (in
/// `RouteProperties.xml` and in the route's `.lan` files, see [`crate::lan::rekey_route_names`]) so that it keeps its name
/// in every language. Returns the number of copied files and what was re-keyed.
pub fn copy_route_with_names(routes_dir: &Path, folder: &str, new_folder: &str) -> Result<(usize, crate::lan::RekeyReport)> {
    let n = copy_route(routes_dir, folder, new_folder)?;
    let report = crate::lan::rekey_route_names(&routes_dir.join(new_folder), new_route_id)?;
    Ok((n, report))
}

/// Deletes `Content\Routes\<folder>` completely.
pub fn delete_route(routes_dir: &Path, folder: &str) -> Result<()> {
    if !plain_folder(folder) {
        return Err(io::Error::other("ungültiger Ordnername").into());
    }
    let dir = routes_dir.join(folder);
    if !dir.is_dir() {
        return Err(io::Error::other(format!("{} nicht gefunden", dir.display())).into());
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

/// What deleting a loose folder removes: files, their size and how many of them are `.ap` archives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeleteSummary {
    pub files: usize,
    pub bytes: u64,
    pub archives: usize,
}

/// Counts what [`delete_route`] / [`delete_scenario`] would remove in `dir` (read only). Archives inside the folder
/// are files of the folder and go with it; content that lives in an archive elsewhere is never touched.
pub fn delete_summary(dir: &Path) -> DeleteSummary {
    let mut s = DeleteSummary::default();
    for e in walkdir::WalkDir::new(dir).follow_links(false).into_iter().flatten() {
        if e.file_type().is_file() {
            s.files += 1;
            s.bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            if e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("ap")) {
                s.archives += 1;
            }
        }
    }
    s
}

/// A new GUID-style folder name (random, version-4 layout).
pub fn new_route_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let h: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        h[0..4].concat(),
        h[4..6].concat(),
        h[6..8].concat(),
        h[8..10].concat(),
        h[10..16].concat()
    )
}

/// One line per route: folder, names, number of `.ap` files and scenarios.
pub fn route_index_rows(railworks: &Path) -> Vec<String> {
    let routes_dir = railworks.join("Content").join("Routes");
    crate::list_routes(railworks)
        .into_iter()
        .map(|r| {
            let dir = routes_dir.join(&r.folder);
            let names: Vec<String> = r.names.iter().map(|(l, n)| format!("{l}={n}")).collect();
            format!(
                "{},{},{},{}",
                r.folder,
                names.join("; ").replace(',', " "),
                list_ap_files(&dir).len(),
                list_scenarios(&dir, "English").len()
            )
        })
        .collect()
}

/// The sub-folders set up for a new Provider\Product (taken from its strings; whether
/// the children really sit directly below the product folder is inferred from their order there).
pub fn provider_skeleton() -> Vec<String> {
    let mut out: Vec<String> = ["Audio", "Environment", "Particles", "PreLoad", "RailNetwork", "Vegetation", "RouteMarkers", "Stations", "System", "TemplateRoutes", "Weather"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for sub in ["Animated", "Billboards", "Brushes", "Buildings", "Characters", "Clocks", "Clutter", "DestinationBoards", "Procedural", "Structures", "Wildlife"] {
        out.push(format!("Scenery\\{sub}"));
    }
    for sub in ["Couplings", "Diesel", "Electric", "Freight", "Passenger", "Steam"] {
        out.push(format!("RailVehicles\\{sub}"));
    }
    out
}

/// Whether `name` can be used as a Provider or Product folder name.
pub fn valid_folder_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && n == name && !n.starts_with('.') && !n.chars().any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control())
}

/// Creates `base\<provider>\<product>` with the [`provider_skeleton`] sub-folders; existing folders stay.
/// Returns the number of folders newly created.
pub fn create_provider_folders(base: &Path, provider: &str, product: &str) -> Result<usize> {
    if !valid_folder_name(provider) || !valid_folder_name(product) {
        return Err(crate::error::Error::Io(std::io::Error::other("ungültiger Provider- oder Product-Name")));
    }
    let root = base.join(provider).join(product);
    let mut created = 0;
    for rel in std::iter::once(String::new()).chain(provider_skeleton()) {
        let dir = if rel.is_empty() { root.clone() } else { root.join(rel.replace('\\', "/")) };
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir)?;
            created += 1;
        }
    }
    Ok(created)
}

#[cfg(test)]
mod provider_folder_tests {
    use super::*;

    #[test]
    fn creates_the_skeleton_once() {
        let base = std::env::temp_dir().join("ts-tools-provider-test");
        let _ = std::fs::remove_dir_all(&base);
        let n = create_provider_folders(&base, "Me", "Pack").unwrap();
        assert_eq!(n, 1 + provider_skeleton().len());
        assert!(base.join("Me").join("Pack").join("Scenery").join("Clutter").is_dir());
        assert!(base.join("Me").join("Pack").join("RailVehicles").join("Steam").is_dir());
        assert_eq!(create_provider_folders(&base, "Me", "Pack").unwrap(), 0);
        assert!(create_provider_folders(&base, "a/b", "x").is_err());
        assert!(create_provider_folders(&base, "", "x").is_err());
        assert!(!valid_folder_name(" x"));
    }
}

/// Which route blueprint to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlueKind {
    /// Route blueprint: name, origin longitude and latitude.
    Route,
    /// `Named GPS marker set: name and the marker file (`RouteMarkers\<file>`).
    Named,
    /// Series GPS marker set: name and the marker file.
    Series,
}

/// Builds a route blueprint: `name` = display name, `x` = longitude (Route) or marker file name (Named/Series),
/// `y` = latitude. Number formatting of the coordinates is not verified against a real RailWorks run.
pub fn fill_route_blueprint(kind: BlueKind, name: &str, x: &str, y: &str) -> String {
    use crate::skeletons_route::{blue_document, BlueDoc};
    let doc = match kind {
        BlueKind::Route => BlueDoc::Route,
        BlueKind::Named => BlueDoc::Named,
        BlueKind::Series => BlueDoc::Series,
    };
    blue_document(doc, name, x, y)
}

#[cfg(test)]
mod blueprint_tests {
    use super::*;

    #[test]
    fn fills_all_placeholders() {
        for (k, x) in [(BlueKind::Route, "13.4"), (BlueKind::Named, "m.dcsv"), (BlueKind::Series, "m.dcsv")] {
            let out = fill_route_blueprint(k, "A & B", x, "52.5");
            assert!(!out.contains("ZZZZZZ") && !out.contains("XXXXXX") && !out.contains("YYYYYY"));
            assert!(out.contains("A &amp; B"));
            assert!(out.contains(x));
        }
        assert!(fill_route_blueprint(BlueKind::Route, "n", "13.4", "52.5").contains("<Value>52.5</Value>"));
    }
}

/// `(Lat, Long)` of the first `<sGeoPosition>` of a `RouteProperties.xml`.
pub fn geo_position(xml: &str) -> Option<(f64, f64)> {
    let a = xml.find("<sGeoPosition>")?;
    let blk = &xml[a..a + xml[a..].find("</sGeoPosition>")?];
    let num = |tag: &str| -> Option<f64> {
        let t = blk.find(&format!("<{tag}"))?;
        let gt = blk[t..].find('>')? + t + 1;
        let end = blk[gt..].find('<')? + gt;
        blk[gt..end].trim().parse().ok()
    };
    Some((num("Lat")?, num("Long")?))
}

/// Read-only check of a route's `RouteProperties.xml`, modelled on the messages of the
/// "Check Route Template": missing file, missing `<BrowseFiltering>` section, no `<BrowseImageTextureID>`.
/// Returns human-readable findings; empty when nothing is wrong. Whether exactly this is checked
/// file is not verified (none of the 50 installed routes has a `<BrowseFiltering>` section).
pub fn check_route_template(route_dir: &Path) -> Vec<String> {
    let file = route_dir.join("RouteProperties.xml");
    let Ok(bytes) = std::fs::read(&file) else {
        return vec!["Es gibt keine RouteProperties.xml: Die Strecke ist ungültig und kann nicht benutzt werden.".to_string()];
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut out = Vec::new();
    if !text.contains("<cRouteProperties") {
        out.push("RouteProperties.xml ist keine Streckeneigenschaften-Datei (kein <cRouteProperties>).".into());
    }
    if !text.contains("<BrowseFiltering>") {
        out.push("Kein BrowseFiltering-Abschnitt: Die Strecke wird im Spiel nicht nach Region/Epoche sortiert.".into());
    }
    match geo_position(&text) {
        None => out.push("Keine Standortdaten (kein <sGeoPosition> mit Lat/Long) in RouteProperties.xml.".into()),
        Some((lat, long)) if lat == 0.0 && long == 0.0 => out.push("Standortdaten sind 0/0 (Lat/Long nicht gesetzt).".into()),
        _ => {}
    }
    if !text.contains("<BrowseImageTextureID") {
        out.push("Kein BrowseImageTextureID: kein Vorschaubild für die Streckenauswahl.".into());
    }
    out
}

#[cfg(test)]
mod template_check_tests {
    use super::*;

    #[test]
    fn reports_missing_parts() {
        let dir = std::env::temp_dir().join("ts-tools-template-check");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(check_route_template(&dir).len(), 1);
        std::fs::write(dir.join("RouteProperties.xml"), "<cRouteProperties></cRouteProperties>").unwrap();
        assert_eq!(check_route_template(&dir).len(), 3);
        std::fs::write(dir.join("RouteProperties.xml"), "<cRouteProperties><BrowseFiltering></BrowseFiltering><BrowseImageTextureID/><sGeoPosition><Lat>51.9</Lat><Long>5.9</Long></sGeoPosition></cRouteProperties>").unwrap();
        assert!(check_route_template(&dir).is_empty());
    }
}

/// Copy statistics of [`backup_railworks`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BackupResult {
    pub copied: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// Backs up `Assets` and `Content` of `railworks` to `dest` (the e.g. `xcopy /s /y` of both folders into a
/// `RW_Backup` folder). With `incremental` a file is skipped when the backup copy exists, has the same size and is
/// not older. (An incremental run could rely on the Windows archive attribute; this compares size and
/// modification time instead, so no manual set-up is needed.) Never changes `railworks`.
pub fn backup_railworks(railworks: &Path, dest: &Path, incremental: bool) -> Result<BackupResult> {
    let mut r = BackupResult::default();
    for folder in ["Assets", "Content", crate::route_park::PARKED_ROOT] {
        let src_root = railworks.join(folder);
        for e in walkdir::WalkDir::new(&src_root).follow_links(false).into_iter().flatten() {
            if !e.file_type().is_file() {
                continue;
            }
            let Ok(rel) = e.path().strip_prefix(railworks) else { continue };
            let target = dest.join(rel);
            if incremental {
                if let (Ok(a), Ok(b)) = (e.metadata(), fs::metadata(&target)) {
                    let fresh = match (a.modified(), b.modified()) {
                        (Ok(x), Ok(y)) => y >= x,
                        _ => false,
                    };
                    if a.len() == b.len() && fresh {
                        r.skipped += 1;
                        continue;
                    }
                }
            }
            if let Some(parent) = target.parent() {
                if fs::create_dir_all(parent).is_err() {
                    r.failed += 1;
                    continue;
                }
            }
            match fs::copy(e.path(), &target) {
                Ok(_) => r.copied += 1,
                Err(_) => r.failed += 1,
            }
        }
    }
    Ok(r)
}

#[cfg(test)]
mod backup_tests {
    use super::*;

    #[test]
    fn full_then_incremental() {
        let base = std::env::temp_dir().join("ts-tools-backup-test");
        let _ = fs::remove_dir_all(&base);
        let rw = base.join("rw");
        fs::create_dir_all(rw.join("Assets").join("P")).unwrap();
        fs::create_dir_all(rw.join("Content").join("R")).unwrap();
        fs::write(rw.join("Assets").join("P").join("a.bin"), b"1").unwrap();
        fs::write(rw.join("Content").join("R").join("b.xml"), b"22").unwrap();
        fs::write(rw.join("Other.txt"), b"x").unwrap();
        let dest = base.join("backup");
        let r = backup_railworks(&rw, &dest, false).unwrap();
        assert_eq!((r.copied, r.skipped, r.failed), (2, 0, 0));
        assert!(dest.join("Assets").join("P").join("a.bin").is_file());
        assert!(!dest.join("Other.txt").exists());
        let r = backup_railworks(&rw, &dest, true).unwrap();
        assert_eq!((r.copied, r.skipped), (0, 2));
        fs::write(rw.join("Assets").join("P").join("a.bin"), b"333").unwrap();
        let r = backup_railworks(&rw, &dest, true).unwrap();
        assert_eq!((r.copied, r.skipped), (1, 1));
    }
}

/// Restores `file` from its `.bak` (the one-time backup our writers make). The `.bak` stays, a `.MD5` next to
/// `file` is deleted like after every change. Returns `false` if there is no `.bak`. This is the app's own undo;
/// what the "Revert to Default" restores is not known.
pub fn restore_from_bak(file: &Path) -> Result<bool> {
    let bak = PathBuf::from(format!("{}.bak", file.display()));
    if !bak.is_file() {
        return Ok(false);
    }
    let bytes = fs::read(&bak)?;
    // what is in the file now is kept as `.bak1` .. `.bak50` (never over `.bak` itself)
    if file.is_file() {
        crate::editor::backup_rotating(file)?;
    }
    crate::editor::write_atomic(file, &bytes)?;
    let md5 = PathBuf::from(format!("{}.MD5", file.display()));
    if md5.is_file() {
        fs::remove_file(md5)?;
    }
    Ok(true)
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn restores_and_keeps_bak() {
        let dir = std::env::temp_dir().join("ts-tools-restore-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("RouteProperties.xml");
        assert!(!restore_from_bak(&f).unwrap());
        fs::write(&f, b"new").unwrap();
        fs::write(dir.join("RouteProperties.xml.bak"), b"old").unwrap();
        fs::write(dir.join("RouteProperties.xml.MD5"), [1u8; 16]).unwrap();
        assert!(restore_from_bak(&f).unwrap());
        assert_eq!(fs::read(&f).unwrap(), b"old");
        assert!(dir.join("RouteProperties.xml.bak").is_file());
        assert!(!dir.join("RouteProperties.xml.MD5").exists());
        // the replaced file is kept, and `.bak` still holds the original
        assert_eq!(fs::read(dir.join("RouteProperties.xml.bak1")).unwrap(), b"new");
        assert_eq!(fs::read(dir.join("RouteProperties.xml.bak")).unwrap(), b"old");
    }
}

/// Builds the route description page: `title` heading, `subtitle` and three text lines. Empty boxes are ignored (their
/// line is dropped), like in the description editor.
pub fn build_description(title: &str, subtitle: &str, lines: [&str; 3]) -> String {
    let esc = |t: &str| t.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    crate::skeletons::description_html(&esc(title), &esc(subtitle), [&esc(lines[0]), &esc(lines[1]), &esc(lines[2])])
}

/// Writes `RouteInformation\En\Description.html` of a route (saved there); an existing file gets a
/// one-time `.bak`. Returns the written path.
pub fn write_route_description(route_dir: &Path, html: &str) -> Result<PathBuf> {
    let dir = route_dir.join("RouteInformation").join("En");
    fs::create_dir_all(&dir)?;
    let file = dir.join("Description.html");
    let bak = dir.join("Description.html.bak");
    if file.is_file() && !bak.exists() {
        fs::copy(&file, &bak)?;
    }
    fs::write(&file, html)?;
    Ok(file)
}

#[cfg(test)]
mod description_tests {
    use super::*;

    #[test]
    fn fills_and_drops_empty_lines() {
        let html = build_description("Meine Strecke", "Untertitel", ["Zeile 1 & mehr", "", ""]);
        assert!(html.contains("<b>Meine Strecke</b>"));
        assert!(html.contains("<b>Untertitel</b>"));
        assert!(html.contains("Zeile 1 &amp; mehr"));
        for tag in ["AAAAA", "BBBBB", "CCCCC", "DDDDD", "EEEEE"] {
            assert!(!html.contains(tag), "{tag}");
        }
        assert!(!build_description("T", "", ["", "", ""]).contains("<b></b>"));
        let dir = std::env::temp_dir().join("ts-tools-description-test");
        let _ = fs::remove_dir_all(&dir);
        let f = write_route_description(&dir, &html).unwrap();
        assert!(f.ends_with("Description.html"));
        let bak = dir.join("RouteInformation").join("En").join("Description.html.bak");
        assert!(!bak.exists());
        write_route_description(&dir, "x").unwrap();
        write_route_description(&dir, "y").unwrap();
        assert_eq!(fs::read_to_string(&bak).unwrap(), html);
    }
}

/// Route templates (`TemplateRoutes\*.xml`, a `cRouteBlueprint`) found as loose files below `assets`.
pub fn list_route_templates(assets: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = walkdir::WalkDir::new(assets)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| {
            e.file_type().is_file()
                && e.path().extension().map(|x| x.eq_ignore_ascii_case("xml")).unwrap_or(false)
                && e.path().parent().and_then(|p| p.file_name()).map(|n| n.eq_ignore_ascii_case("TemplateRoutes")).unwrap_or(false)
        })
        .map(|e| e.into_path())
        .collect();
    out.sort();
    out
}

/// Findings for a route template XML, after the messages of the "Check Route Template": no
/// `cRouteBlueprint`, no `BrowseFiltering` section ("will not sort correctly"), no filter flag set
/// ("No location or filtering data is included"). Empty = looks fine.
pub fn check_route_template_xml(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !xml.contains("<cRouteBlueprint") {
        out.push("Kein cRouteBlueprint: keine Route-Template-Datei.".to_string());
        return out;
    }
    match xml.find("<BrowseFiltering>") {
        None => out.push("Kein BrowseFiltering-Abschnitt: wird im Spiel nicht richtig sortiert.".to_string()),
        Some(a) => {
            let end = xml[a..].find("</BrowseFiltering>").map(|e| a + e).unwrap_or(xml.len());
            if !xml[a..end].contains("eTrue") {
                out.push("BrowseFiltering enthält keine gesetzte Region/Epoche/Landschaft (alles eFalse).".to_string());
            }
        }
    }
    out
}

/// Inserts the `BrowseFiltering` block (all flags `eFalse`) as first child of `cRouteBlueprint`. `None` if the
/// XML has no `cRouteBlueprint` or already has a block. Structure after real templates (block first, then
/// `BrowseImageTextureID`). Every flag starts false for the user to set.
pub fn add_browse_filtering(xml: &str) -> Option<String> {
    if xml.contains("<BrowseFiltering>") {
        return None;
    }
    let a = xml.find("<cRouteBlueprint")?;
    let gt = xml[a..].find('>')? + a + 1;
    let eol = if xml.contains("\r\n") { "\r\n" } else { "\n" };
    let block = crate::skeletons::browse_filtering(eol);
    Some(format!("{}{}{}{}", &xml[..gt], eol, block, &xml[gt..]))
}

#[cfg(test)]
mod template_xml_tests {
    use super::*;

    const T: &str = "<cBlueprintLoader><Blueprint><cRouteBlueprint d:version=\"1.0\"><DisplayName/></cRouteBlueprint></Blueprint></cBlueprintLoader>";

    #[test]
    fn checks_and_adds_the_filter_block() {
        assert_eq!(check_route_template_xml("<x/>").len(), 1);
        assert_eq!(check_route_template_xml(T).len(), 1);
        let fixed = add_browse_filtering(T).unwrap();
        assert!(fixed.contains("<Europe d:type=\"cDeltaString\">eFalse</Europe>"), "{fixed}");
        assert!(!fixed.contains("aaabbb"));
        assert!(fixed.find("<BrowseFiltering>").unwrap() < fixed.find("<DisplayName/>").unwrap());
        assert!(add_browse_filtering(&fixed).is_none());
        assert_eq!(check_route_template_xml(&fixed).len(), 1);
        let set = fixed.replace("<Europe d:type=\"cDeltaString\">eFalse", "<Europe d:type=\"cDeltaString\">eTrue");
        assert!(check_route_template_xml(&set).is_empty());
    }
}

/// Size of the route's `MixMap` folder (terrain textures): `(files, bytes)`.
pub fn terrain_textures_size(route_dir: &Path) -> (usize, u64) {
    let mut files = 0;
    let mut bytes = 0;
    for e in walkdir::WalkDir::new(route_dir.join("MixMap")).into_iter().flatten().filter(|e| e.file_type().is_file()) {
        files += 1;
        bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
    }
    (files, bytes)
}

/// The first free numbered backup name next to `base`: `<base>.bak`, `<base>.bak1`, `<base>.bak2` …
pub fn next_backup_path(base: &Path) -> PathBuf {
    let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut i = 0usize;
    loop {
        let suffix = if i == 0 { ".bak".to_string() } else { format!(".bak{i}") };
        let p = base.with_file_name(format!("{name}{suffix}"));
        if !p.exists() {
            return p;
        }
        i += 1;
    }
}

/// "Remove terrain textures". The original replaces the terrain textures of the route by the standard grass texture
/// (manual); which files and which grass texture it uses is not known, so this does not guess: the files of the
/// route's `MixMap` folder are only *moved* into a numbered backup folder next to it (`MixMap.bak`, `MixMap.bak1` …),
/// nothing is deleted, and moving them back restores the route. The `MixMap` folder stays (empty). Returns the number of
/// files moved and the backup folder (`None` when there was nothing to move).
pub fn remove_terrain_textures(route_dir: &Path) -> Result<(usize, Option<PathBuf>)> {
    let dir = route_dir.join("MixMap");
    let files: Vec<PathBuf> = if dir.is_dir() { fs::read_dir(&dir)?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect() } else { Vec::new() };
    if files.is_empty() {
        return Ok((0, None));
    }
    let backup = next_backup_path(&dir);
    fs::create_dir_all(&backup)?;
    let mut n = 0;
    for p in files {
        let target = backup.join(p.file_name().unwrap_or_default());
        if fs::rename(&p, &target).is_err() {
            fs::copy(&p, &target)?;
            if fs::metadata(&p)?.len() != fs::metadata(&target)?.len() {
                return Err(io::Error::other(format!("{}: Rückprüfung der Sicherung fehlgeschlagen", target.display())).into());
            }
            fs::remove_file(&p)?;
        }
        n += 1;
    }
    Ok((n, Some(backup)))
}

#[cfg(test)]
mod terrain_tests {
    use super::*;

    #[test]
    fn moves_mixmap_files_into_numbered_backups() {
        let dir = std::env::temp_dir().join("ts-tools-mixmap-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("MixMap")).unwrap();
        fs::create_dir_all(dir.join("Scenery")).unwrap();
        fs::write(dir.join("MixMap").join("a.bin"), b"123").unwrap();
        fs::write(dir.join("MixMap").join("b.bin"), b"45").unwrap();
        fs::write(dir.join("Scenery").join("t.bin"), b"x").unwrap();
        assert_eq!(terrain_textures_size(&dir), (2, 5));
        let (n, bak) = remove_terrain_textures(&dir).unwrap();
        assert_eq!(n, 2);
        assert_eq!(bak.as_deref(), Some(dir.join("MixMap.bak").as_path()));
        assert_eq!(fs::read(dir.join("MixMap.bak").join("a.bin")).unwrap(), b"123");
        assert_eq!(terrain_textures_size(&dir), (0, 0));
        assert!(dir.join("MixMap").is_dir() && dir.join("Scenery").join("t.bin").is_file());
        // a second run with new files takes the next number and never touches the first backup
        fs::write(dir.join("MixMap").join("c.bin"), b"9").unwrap();
        let (_, bak2) = remove_terrain_textures(&dir).unwrap();
        assert_eq!(bak2.as_deref(), Some(dir.join("MixMap.bak1").as_path()));
        assert!(dir.join("MixMap.bak").join("a.bin").is_file());
        assert_eq!(remove_terrain_textures(&dir).unwrap(), (0, None));
        assert_eq!(remove_terrain_textures(&dir.join("nope")).unwrap(), (0, None));
        let _ = fs::remove_dir_all(&dir);

    }
}

/// Whether `name` matches `pattern` with `*` (any run) and `?` (one character), case-insensitive.
/// A pattern without a wildcard matches when it is contained in the name.
pub fn wildcard_match(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), name.to_lowercase().chars().collect());
    if !p.iter().any(|c| matches!(c, '*' | '?')) {
        return n.iter().collect::<String>().contains(&p.iter().collect::<String>());
    }
    // Iterative glob matching with backtracking to the last `*`.
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// One hit of [`find_files`]: a loose file, or an entry inside an `.ap`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    /// Loose path, or the path inside the archive.
    pub path: String,
    /// The `.ap` that contains it, if any.
    pub archive: Option<PathBuf>,
}

/// Finds files below `root` whose file name matches `pattern` (see [`wildcard_match`]), loose and inside
/// `.ap` archives. Stops after `limit` hits. Sorted by path.
pub fn find_files(root: &Path, pattern: &str, limit: usize) -> Vec<FoundFile> {
    let mut out = Vec::new();
    if pattern.trim().is_empty() {
        return out;
    }
    let base = |p: &str| p.rsplit(['\\', '/']).next().unwrap_or(p).to_string();
    for e in walkdir::WalkDir::new(root).follow_links(false).into_iter().flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if wildcard_match(pattern, &name) {
            out.push(FoundFile { path: path.display().to_string(), archive: None });
        }
        if path.extension().map(|x| x.eq_ignore_ascii_case("ap")).unwrap_or(false) {
            if let Ok(entries) = list_ap_entries(path) {
                for (entry, _) in entries {
                    if wildcard_match(pattern, &base(&entry)) {
                        out.push(FoundFile { path: entry, archive: Some(path.to_path_buf()) });
                    }
                }
            }
        }
        if out.len() >= limit {
            break;
        }
    }
    out.truncate(limit);
    out.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
    out
}

/// Entry names and sizes inside an `.ap`.
pub fn list_ap_entries(ap: &Path) -> Result<Vec<(String, u64)>> {
    let mut zip = zip::ZipArchive::new(File::open(ap)?)?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        if !entry.is_dir() {
            if let Ok(name) = entry.name() {
                out.push((name.to_string(), entry.size()));
            }
        }
    }
    Ok(out)
}

/// Copies `RouteProperties.xml` (and with `scenarios` every `ScenarioProperties.xml`) of one
/// route folder, loose or from its `.ap` files, to `dest\<route>\...`. Returns the files written.
pub fn extract_properties(route_dir: &Path, dest: &Path, scenarios: bool) -> Result<usize> {
    let route = route_dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let out = dest.join(&route);
    let wanted = |name: &str| {
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        let file = lower.rsplit('/').next().unwrap_or("");
        file == "routeproperties.xml" || (scenarios && file == "scenarioproperties.xml")
    };
    let mut n = 0;
    let mut write = |rel: &str, data: &[u8]| -> Result<()> {
        let rel: PathBuf = rel.split(['\\', '/']).filter(|p| !p.is_empty() && *p != ".." && !p.contains(':')).collect();
        let target = out.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(target, data)?;
        n += 1;
        Ok(())
    };
    for item in walkdir::WalkDir::new(route_dir).into_iter().flatten() {
        if item.file_type().is_file() && wanted(&item.file_name().to_string_lossy()) {
            if let Ok(rel) = item.path().strip_prefix(route_dir) {
                write(&rel.to_string_lossy(), &fs::read(item.path())?)?;
            }
        }
    }
    for ap in list_ap_files(route_dir) {
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            let Ok(name) = entry.name().map(|n| n.to_string()) else { continue };
            if !entry.is_dir() && wanted(&name) {
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf)?;
                write(&name, &buf)?;
            }
        }
    }
    Ok(n)
}

/// Files of length zero below `root`.
pub fn find_zero_length(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file() && e.metadata().map(|m| m.len() == 0).unwrap_or(false))
        .map(|e| e.into_path())
        .collect();
    out.sort();
    out
}

/// Clears the read-only flag on every file below `root`. Returns how many were changed.
pub fn make_writable(root: &Path) -> usize {
    let mut n = 0;
    for e in walkdir::WalkDir::new(root).follow_links(false).into_iter().flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        if let Ok(meta) = e.metadata() {
            let mut perm = meta.permissions();
            if perm.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                if fs::set_permissions(e.path(), perm).is_ok() {
                    n += 1;
                }
            }
        }
    }
    n
}

/// One scenario of a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioEntry {
    pub route: String,
    pub folder: String,
    pub name: String,
    /// `ScenarioClass` value, empty if missing.
    pub class: String,
    /// Format problems of its `ScenarioProperties.xml` (empty = fine).
    pub problems: Vec<String>,
}

/// Scenarios of one route folder (loose or inside its `.ap` files), named from `ScenarioProperties.xml` in `language`
/// (fallback order English, German, Dutch, Spanish, Italian, French, Polish, Russian, finally the folder id).
pub fn list_scenarios(route_dir: &Path, language: &str) -> Vec<ScenarioEntry> {
    let route = route_dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut found: Vec<(String, String, String, Vec<String>)> = Vec::new();
    let mut add = |rel: &str, text: &str| {
        let parts: Vec<&str> = rel.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
        let Some(i) = parts.iter().position(|p| p.eq_ignore_ascii_case("scenarios")) else { return };
        if parts.len() == i + 3 && parts[i + 2].eq_ignore_ascii_case("ScenarioProperties.xml") {
            let name = crate::content::scenario_name(text, language).unwrap_or_else(|| parts[i + 1].to_string());
            found.push((
                parts[i + 1].to_string(),
                name,
                crate::scenario_props::scenario_class(text),
                crate::scenario_props::check_properties(text),
            ));
        }
    };
    for item in walkdir::WalkDir::new(route_dir.join("Scenarios")).into_iter().flatten() {
        if item.file_type().is_file() {
            if let (Ok(rel), Ok(text)) = (item.path().strip_prefix(route_dir), fs::read_to_string(item.path())) {
                add(&rel.to_string_lossy(), &text);
            }
        }
    }
    for ap in fs::read_dir(route_dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if !ap.extension().map(|e| e.eq_ignore_ascii_case("ap")).unwrap_or(false) {
            continue;
        }
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            let Ok(name) = entry.name().map(|n| n.to_string()) else { continue };
            if name.to_ascii_lowercase().ends_with("scenarioproperties.xml") {
                let mut text = String::new();
                if entry.read_to_string(&mut text).is_ok() {
                    add(&name, &text);
                }
            }
        }
    }
    found.sort();
    found.dedup();
    found
        .into_iter()
        .map(|(folder, name, class, problems)| ScenarioEntry { route: route.clone(), folder, name, class, problems })
        .collect()
}

/// Extracts every entry of `ap` into `dest`. Existing files are kept: a new file
/// gets a number appended instead (the "append number" option).
/// Returns the number of files written.
pub fn unpack_ap(ap: &Path, dest: &Path) -> Result<usize> {
    let mut zip = zip::ZipArchive::new(File::open(ap)?)?;
    let mut n = 0;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        // Reject names that would leave `dest`.
        let Ok(name) = entry.name().map(|n| n.to_string()) else { continue };
        let rel: PathBuf = name
            .split(['\\', '/'])
            .filter(|p| !p.is_empty() && *p != "." && *p != ".." && !p.contains(':'))
            .collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let mut target = dest.join(&rel);
        let mut k = 1;
        while target.exists() {
            let stem = rel.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let ext = rel.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            target = dest.join(rel.with_file_name(format!("{stem}_{k}{ext}")));
            k += 1;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut buf)?;
        crate::editor::write_atomic(&target, &buf)?;
        n += 1;
    }
    Ok(n)
}

/// Extracts the files of every `PreLoad` folder inside the `.ap` archives below `assets` next to their archive
/// (entry paths are relative to the archive's folder), so consists and fragments become loose files.
/// Existing files are not overwritten. Returns `(written, skipped because already there)`.
pub fn extract_preload(assets: &Path) -> Result<(usize, usize)> {
    let (mut written, mut skipped) = (0, 0);
    for ap in list_ap_files(assets) {
        let Some(dir) = ap.parent() else { continue };
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            if entry.is_dir() {
                continue;
            }
            let Ok(name) = entry.name().map(|n| n.to_string()) else { continue };
            let parts: Vec<&str> = name.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
            if parts.iter().any(|p| *p == "." || *p == ".." || p.contains(':')) {
                continue;
            }
            if parts.len() < 2 || !parts[..parts.len() - 1].iter().any(|p| p.eq_ignore_ascii_case("preload")) {
                continue;
            }
            let target = dir.join(parts.iter().collect::<PathBuf>());
            if target.exists() {
                skipped += 1;
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            crate::editor::write_atomic(&target, &buf)?;
            written += 1;
        }
    }
    Ok((written, skipped))
}

/// Extracts the `.bin` files below `RailVehicles` folders of the `.ap` archives under `assets` next to their archive
/// (rolling stock blueprints/models become loose files). Existing files are kept. `(written, skipped)`.
pub fn extract_rolling_stock(assets: &Path) -> Result<(usize, usize)> {
    let (mut written, mut skipped) = (0, 0);
    for ap in list_ap_files(assets) {
        let Some(dir) = ap.parent() else { continue };
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            if entry.is_dir() {
                continue;
            }
            let Ok(name) = entry.name().map(|n| n.to_string()) else { continue };
            let parts: Vec<&str> = name.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
            if parts.iter().any(|p| *p == "." || *p == ".." || p.contains(':')) {
                continue;
            }
            let is_bin = parts.last().map(|f| f.to_lowercase().ends_with(".bin")).unwrap_or(false);
            if !is_bin || parts.len() < 2 || !parts[..parts.len() - 1].iter().any(|p| p.eq_ignore_ascii_case("railvehicles")) {
                continue;
            }
            let target = dir.join(parts.iter().collect::<PathBuf>());
            if target.exists() {
                skipped += 1;
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            crate::editor::write_atomic(&target, &buf)?;
            written += 1;
        }
    }
    Ok((written, skipped))
}

/// Extracts the `Scenarios\...` entries of the `.ap` archives directly inside a route folder next to the archive, so
/// scenarios that only exist in an archive become loose (editable, clonable). Existing files are kept.
/// Returns `(written, skipped because already there)`.
pub fn extract_route_scenarios(route_dir: &Path) -> Result<(usize, usize)> {
    let (mut written, mut skipped) = (0, 0);
    for ap in list_ap_files(route_dir) {
        let Some(dir) = ap.parent() else { continue };
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            if entry.is_dir() {
                continue;
            }
            let Ok(name) = entry.name().map(|n| n.to_string()) else { continue };
            let parts: Vec<&str> = name.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
            if parts.iter().any(|p| *p == "." || *p == ".." || p.contains(':')) {
                continue;
            }
            if parts.len() < 3 || !parts[0].eq_ignore_ascii_case("scenarios") {
                continue;
            }
            let target = dir.join(parts.iter().collect::<PathBuf>());
            if target.exists() {
                skipped += 1;
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            crate::editor::write_atomic(&target, &buf)?;
            written += 1;
        }
    }
    Ok((written, skipped))
}

#[cfg(test)]
mod preload_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn extracts_only_preload_files_once() {
        let base = std::env::temp_dir().join("ts-tools-preload-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("P").join("X")).unwrap();
        let mut z = zip::ZipWriter::new(File::create(base.join("P").join("X").join("a.ap")).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        z.start_file::<_, ()>("PreLoad/c.bin", o).unwrap();
        z.write_all(b"1").unwrap();
        z.start_file::<_, ()>("RailVehicles/v.bin", o).unwrap();
        z.write_all(b"2").unwrap();
        z.finish().unwrap();
        assert_eq!(extract_preload(&base).unwrap(), (1, 0));
        // written through a temporary file, of which nothing is left
        assert_eq!(fs::read_dir(base.join("P").join("X").join("PreLoad")).unwrap().count(), 1);
        assert!(base.join("P").join("X").join("PreLoad").join("c.bin").is_file());
        assert!(!base.join("P").join("X").join("RailVehicles").exists());
        assert_eq!(extract_preload(&base).unwrap(), (0, 1));
    }

    #[test]
    fn extracts_rolling_stock_bins() {
        let base = std::env::temp_dir().join("ts-tools-stock-extract-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let mut z = zip::ZipWriter::new(File::create(base.join("a.ap")).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        z.start_file::<_, ()>("RailVehicles/Loco/x.bin", o).unwrap();
        z.write_all(b"1").unwrap();
        z.start_file::<_, ()>("RailVehicles/Loco/x.xml", o).unwrap();
        z.write_all(b"2").unwrap();
        z.finish().unwrap();
        assert_eq!(extract_rolling_stock(&base).unwrap(), (1, 0));
        assert!(base.join("RailVehicles").join("Loco").join("x.bin").is_file());
        assert!(!base.join("RailVehicles").join("Loco").join("x.xml").exists());
        assert_eq!(extract_rolling_stock(&base).unwrap(), (0, 1));
    }

    #[test]
    fn extracts_route_scenarios_once() {
        let base = std::env::temp_dir().join("ts-tools-scen-extract-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let mut z = zip::ZipWriter::new(File::create(base.join("r.ap")).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        z.start_file::<_, ()>("Scenarios/g1/Scenario.bin", o).unwrap();
        z.write_all(b"1").unwrap();
        z.start_file::<_, ()>("Networks/t.bin", o).unwrap();
        z.write_all(b"2").unwrap();
        z.finish().unwrap();
        assert_eq!(extract_route_scenarios(&base).unwrap(), (1, 0));
        assert!(base.join("Scenarios").join("g1").join("Scenario.bin").is_file());
        assert!(!base.join("Networks").exists());
        assert_eq!(extract_route_scenarios(&base).unwrap(), (0, 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(provider: &str, product: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: provider.into(), product: product.into(), id: id.into() }
    }

    #[test]
    fn stock_is_filtered_and_deduplicated() {
        let list = vec![
            bp("RSC", "P", "RailVehicles\\Loco\\a.xml"),
            bp("RSC", "P", "railvehicles\\Loco\\A.xml"),
            bp("RSC", "P", "Scenery\\tree.xml"),
        ];
        assert_eq!(stock_used(&list).len(), 1);
    }

    #[test]
    fn csv_quotes_and_has_bom() {
        let dir = std::env::temp_dir().join("ts-tools-csv-test");
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.csv");
        write_csv(&f, "Path", &["a\"b".to_string()]).unwrap();
        let text = fs::read_to_string(&f).unwrap();
        assert!(text.starts_with('\u{feff}'));
        assert!(text.contains("\"a\"\"b\""));
    }

    #[test]
    fn packages_loose_files_and_reports_missing() {
        let base = std::env::temp_dir().join("ts-tools-pkg-test");
        let _ = fs::remove_dir_all(&base);
        let assets = base.join("Assets");
        fs::create_dir_all(assets.join("RSC").join("P").join("Scenery")).unwrap();
        fs::write(assets.join("RSC").join("P").join("Scenery").join("a.bin"), b"x").unwrap();
        let index = AssetIndex::scan(&assets).unwrap();
        let list = vec![bp("RSC", "P", "Scenery\\a.xml"), bp("RSC", "P", "Scenery\\b.xml")];
        let out = base.join("out");
        let r = package_assets(&list, &index, &out).unwrap();
        assert_eq!(r.copied, 1);
        assert_eq!(r.missing.len(), 1);
        assert!(out.join("RSC").join("P").join("Scenery").join("a.bin").is_file());
    }

    fn make_ap(path: &Path, files: &[(&str, &str)]) {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, text) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn ap_tools_list_unpack_extract_and_name_scenarios() {
        let base = std::env::temp_dir().join("ts-tools-ap-test");
        let _ = fs::remove_dir_all(&base);
        let route = base.join("Routes").join("r1");
        fs::create_dir_all(&route).unwrap();
        let props = "<cProperties><DisplayName><Localisation-cUserLocalisedString><English>My Task</English></Localisation-cUserLocalisedString></DisplayName></cProperties>";
        make_ap(
            &route.join("MainContent.ap"),
            &[("RouteProperties.xml", "<r/>"), ("Scenarios/abc/ScenarioProperties.xml", props), ("Networks/n.bin", "x")],
        );
        let ap = route.join("MainContent.ap");
        assert_eq!(list_ap_entries(&ap).unwrap().len(), 3);

        let out = base.join("unpacked");
        assert_eq!(unpack_ap(&ap, &out).unwrap(), 3);
        // Second run keeps the old files and appends a number.
        assert_eq!(unpack_ap(&ap, &out).unwrap(), 3);
        assert!(out.join("RouteProperties_1.xml").is_file());

        let sc = list_scenarios(&route, "English");
        assert_eq!(sc.len(), 1);
        assert_eq!((sc[0].folder.as_str(), sc[0].name.as_str()), ("abc", "My Task"));

        let dest = base.join("props");
        assert_eq!(extract_properties(&route, &dest, false).unwrap(), 1);
        assert_eq!(extract_properties(&route, &dest, true).unwrap(), 2);
        assert!(dest.join("r1").join("RouteProperties.xml").is_file());
    }

    #[test]
    fn zero_length_and_writable() {
        let base = std::env::temp_dir().join("ts-tools-zero-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("empty.txt"), b"").unwrap();
        fs::write(base.join("full.txt"), b"x").unwrap();
        assert_eq!(find_zero_length(&base).len(), 1);
        let mut perm = fs::metadata(base.join("full.txt")).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(base.join("full.txt"), perm).unwrap();
        assert_eq!(make_writable(&base), 1);
    }

    #[test]
    fn copies_and_deletes_routes_and_rejects_bad_names() {
        let base = std::env::temp_dir().join("ts-tools-route-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a").join("Scenery")).unwrap();
        fs::write(base.join("a").join("RouteProperties.xml"), "<r/>").unwrap();
        fs::write(base.join("a").join("Scenery").join("t.bin"), "x").unwrap();
        assert_eq!(copy_route(&base, "a", "b").unwrap(), 2);
        assert!(base.join("b").join("Scenery").join("t.bin").is_file());
        assert!(copy_route(&base, "a", "b").is_err());
        assert!(copy_route(&base, "a", "..\\evil").is_err());
        assert!(delete_route(&base, "..").is_err());
        delete_route(&base, "b").unwrap();
        assert!(!base.join("b").exists());
        assert!(base.join("a").exists());
        let id = new_route_id();
        assert_eq!(id.len(), 36);
        assert_ne!(id, new_route_id());
    }

    /// A `ScenarioProperties.xml` shaped like the real ones (own id, display name, a localisation key, a relay id).
    fn props_xml(guid: &str) -> String {
        let (u0, u1) = guid_to_uuid(guid).unwrap();
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cScenarioProperties xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\" d:id=\"1\">\n\t<ID>\n\t\t<cGUID>\n\t\t\t<UUID>\n\t\t\t\t<e d:type=\"sUInt64\">{u0}</e>\n\t\t\t\t<e d:type=\"sUInt64\">{u1}</e>\n\t\t\t</UUID>\n\t\t\t<DevString d:type=\"cDeltaString\">{guid}</DevString>\n\t\t</cGUID>\n\t</ID>\n\t<DisplayName>\n\t\t<Localisation-cUserLocalisedString>\n\t\t\t<English d:type=\"cDeltaString\">Night &amp; Fog</English>\n\t\t\t<French d:type=\"cDeltaString\"></French>\n\t\t\t<German d:type=\"cDeltaString\">Nacht</German>\n\t\t\t<Russian/>\n\t\t\t<Other/>\n\t\t\t<Key d:type=\"cDeltaString\">a0da6438-b956-4b63-9d48-493c37b96144</Key>\n\t\t</Localisation-cUserLocalisedString>\n\t</DisplayName>\n\t<ScenarioClass d:type=\"cDeltaString\">eCareerScenarioClass</ScenarioClass>\n\t<OriginalRelayScenarioID>\n\t\t<cGUID>\n\t\t\t<UUID>\n\t\t\t\t<e d:type=\"sUInt64\">0</e>\n\t\t\t\t<e d:type=\"sUInt64\">0</e>\n\t\t\t</UUID>\n\t\t\t<DevString d:type=\"cDeltaString\">00000000-0000-0000-0000-000000000000</DevString>\n\t\t</cGUID>\n\t</OriginalRelayScenarioID>\n\t<WorkshopId d:type=\"sUInt64\">910653181</WorkshopId>\n\t<WorkshopBy d:type=\"sUInt64\">76561198320638989</WorkshopBy>\n</cScenarioProperties>\n"
        )
    }

    #[test]
    fn uuid_matches_the_games_encoding() {
        // Real pair from an installed ScenarioProperties.xml.
        assert_eq!(guid_to_uuid("4baf907d-67b0-41c2-823a-981f208eece7"), Some((4738463764828885117, 16711888585885235842)));
        assert_eq!(guid_to_uuid("00000037-0000-0000-0000-000000002018"), Some((55, 1738389456165011456)));
        assert_eq!(guid_to_uuid("nope"), None);
    }

    #[test]
    fn clone_properties_rewrites_only_the_own_id() {
        let old = "4baf907d-67b0-41c2-823a-981f208eece7";
        let new = "0123abcd-4567-4890-a123-456789abcdef";
        let x = clone_properties_xml(&props_xml(old), new, None).unwrap();
        let (u0, u1) = guid_to_uuid(new).unwrap();
        assert_eq!(scenario_own_id(&x), Some((u0, u1, new.to_string())));
        assert!(!x.contains(old) && !x.contains("4738463764828885117") && !x.contains("16711888585885235842"));
        assert!(x.contains(">Night &amp; Fog (Kopie)</English>") && x.contains(">Nacht (Kopie)</German>"));
        assert!(x.contains("<French d:type=\"cDeltaString\"></French>"), "empty languages stay empty");
        assert!(x.contains("a0da6438-b956-4b63-9d48-493c37b96144"), "localisation key stays");
        assert!(x.contains("<DevString d:type=\"cDeltaString\">00000000-0000-0000-0000-000000000000</DevString>"), "relay id stays");
        assert!(x.contains(">0</WorkshopId>") && x.contains(">0</WorkshopBy>"));
        assert!(x.contains("eCareerScenarioClass"));
        assert!(crate::scenario_props::check_properties(&x).is_empty());
        assert_eq!(clone_properties_xml("<cScenarioProperties/>", new, None), None);
    }

    #[test]
    fn clone_properties_with_a_chosen_name() {
        let old = "4baf907d-67b0-41c2-823a-981f208eece7";
        let new = "0123abcd-4567-4890-a123-456789abcdef";
        let x = clone_properties_xml(&props_xml(old), new, Some(" Tag & Nacht ")).unwrap();
        assert!(x.contains(">Tag &amp; Nacht</English>") && x.contains(">Tag &amp; Nacht</German>"));
        assert!(x.contains("<French d:type=\"cDeltaString\"></French>"), "empty languages stay empty");
        assert!(!x.contains("(Kopie)"));
        let (u0, u1) = guid_to_uuid(new).unwrap();
        assert_eq!(scenario_own_id(&x), Some((u0, u1, new.to_string())), "the id is made the same way");
        assert_eq!(crate::content::scenario_name(&x, "German").as_deref(), Some("Tag & Nacht"));
        // no language with text: the empty English one gets the name
        let keyed = props_xml(old).replace(">Night &amp; Fog<", "><").replace(">Nacht<", "><");
        let y = clone_properties_xml(&keyed, new, Some("Neu")).unwrap();
        assert!(y.contains("<English d:type=\"cDeltaString\">Neu</English>") && y.contains("<German d:type=\"cDeltaString\"></German>"));
    }

    #[test]
    fn clone_name_check() {
        let used = ["Night & Fog".to_string(), "Nacht (Kopie)".to_string()];
        assert_eq!(check_clone_name("Nacht 2", &used), Ok("Nacht 2".to_string()));
        assert_eq!(check_clone_name("  Nacht 2 ", &used), Ok("Nacht 2".to_string()));
        assert_eq!(check_clone_name("   ", &used), Err(CloneNameProblem::Empty));
        assert_eq!(check_clone_name("a/b", &used), Err(CloneNameProblem::BadChar('/')));
        assert_eq!(check_clone_name("a:b", &used), Err(CloneNameProblem::BadChar(':')));
        assert_eq!(check_clone_name("nacht (kopie)", &used), Err(CloneNameProblem::Taken));
    }

    #[test]
    fn clones_loose_and_archived_scenarios_and_deletes_only_loose() {
        let base = std::env::temp_dir().join(format!("ts-tools-scen-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let route = base.join("r");
        let old = "9d5a4d0b-c243-4af7-afb8-eb4c9b542b23";
        let packed = "62bbd71c-0cde-4828-be8c-4027e558e9df";
        let src = route.join("Scenarios").join(old);
        fs::create_dir_all(src.join("en")).unwrap();
        fs::write(src.join("ScenarioProperties.xml"), props_xml(old)).unwrap();
        fs::write(src.join("ScenarioProperties.xml.MD5"), [7u8; 16]).unwrap();
        fs::write(src.join("Scenario.bin"), b"serz\0no id in here").unwrap();
        fs::write(src.join("Scenario.bin.MD5"), [8u8; 16]).unwrap();
        let mut net = b"\x01\x02route-guid-0000-0000-000000000000,".to_vec();
        net.extend_from_slice(old.to_ascii_uppercase().as_bytes());
        fs::write(src.join("ScenarioNetworkProperties.bin"), &net).unwrap();
        fs::write(src.join("ScenarioNetworkProperties.bin.MD5"), [9u8; 16]).unwrap();
        let (u0, _) = guid_to_uuid(old).unwrap();
        let mut pbin = b"DevString\0$".to_vec();
        pbin.extend_from_slice(old.as_bytes());
        pbin.extend_from_slice(b"\x05");
        pbin.extend_from_slice(&u0.to_le_bytes());
        fs::write(src.join("ScenarioProperties.bin"), &pbin).unwrap();
        fs::write(src.join("CurrentSave.bin"), old).unwrap();
        fs::write(src.join("CurrentSave.bin.MD5"), [1u8; 16]).unwrap();
        fs::write(src.join("ScenarioProperties.xml.bak"), props_xml(old)).unwrap();
        fs::write(src.join("en").join("intro.html"), "<p>hi</p>").unwrap();
        fs::write(src.join("en").join("Sounds.xml"), format!("<Sounds audio_root_dir=\"Content/Routes/r/Scenarios/{old}/\"/>")).unwrap();
        fs::write(src.join("ScenarioScript.lua"), format!("SCENARIO = \"{old}\"")).unwrap();
        fs::write(src.join("intro.png"), old).unwrap(); // media files are copied as they are
        let before: Vec<(PathBuf, Vec<u8>)> = walkdir::WalkDir::new(&src).into_iter().flatten().filter(|e| e.file_type().is_file()).map(|e| (e.path().to_path_buf(), fs::read(e.path()).unwrap())).collect();
        let (e1, e2, e3, e4, px) = (
            format!("Scenarios/{packed}/ScenarioProperties.xml"),
            format!("Scenarios/{packed}/ScenarioProperties.xml.MD5"),
            format!("Scenarios/{packed}/Sub/x.bin"),
            format!("Scenarios/{packed}/CurrentSave.bin"),
            props_xml(packed),
        );
        make_ap(&route.join("Scenario.ap"), &[(e1.as_str(), px.as_str()), (e2.as_str(), "0123456789abcdef"), (e3.as_str(), "x"), (e4.as_str(), "save")]);

        let (id, n) = clone_scenario(&route, old, None).unwrap();
        assert_ne!(id, old);
        let dst = route.join("Scenarios").join(&id);
        // 14 files in the original, minus CurrentSave.bin(.MD5) and the .bak.
        assert_eq!(n, 11);
        assert_eq!(fs::read_to_string(dst.join("ScenarioScript.lua")).unwrap(), format!("SCENARIO = \"{id}\""));
        assert!(fs::read_to_string(dst.join("en").join("Sounds.xml")).unwrap().contains(&format!("/Scenarios/{id}/")));
        assert_eq!(fs::read_to_string(dst.join("intro.png")).unwrap(), old);
        let props = fs::read_to_string(dst.join("ScenarioProperties.xml")).unwrap();
        let (n0, n1) = guid_to_uuid(&id).unwrap();
        assert_eq!(scenario_own_id(&props), Some((n0, n1, id.clone())));
        assert_ne!(scenario_own_id(&props), scenario_own_id(&props_xml(old)));
        assert!(!dst.join("ScenarioProperties.xml.MD5").exists());
        assert!(dst.join("Scenario.bin.MD5").exists(), "untouched files keep their MD5");
        assert_eq!(fs::read(dst.join("Scenario.bin")).unwrap(), b"serz\0no id in here");
        let net2 = fs::read(dst.join("ScenarioNetworkProperties.bin")).unwrap();
        assert_eq!(net2.len(), net.len());
        assert!(String::from_utf8_lossy(&net2).ends_with(&id.to_ascii_uppercase()));
        assert!(!dst.join("ScenarioNetworkProperties.bin.MD5").exists());
        let pbin2 = fs::read(dst.join("ScenarioProperties.bin")).unwrap();
        assert!(String::from_utf8_lossy(&pbin2).contains(&id));
        assert!(pbin2.ends_with(&n0.to_le_bytes()));
        assert!(!dst.join("CurrentSave.bin").exists() && !dst.join("ScenarioProperties.xml.bak").exists());
        assert!(dst.join("en").join("intro.html").is_file());
        for f in walkdir::WalkDir::new(&dst).into_iter().flatten().filter(|e| e.file_type().is_file() && !e.path().ends_with("intro.png")) {
            let data = fs::read(f.path()).unwrap().to_ascii_lowercase();
            assert!(!data.windows(36).any(|w| w == old.as_bytes()), "old id left in {}", f.path().display());
        }
        // The original is byte-identical.
        for (p, data) in &before {
            assert_eq!(&fs::read(p).unwrap(), data, "{} changed", p.display());
        }

        let (id2, n2) = clone_scenario(&route, packed, None).unwrap();
        assert_eq!(n2, 3, "xml, its MD5 and Sub/x.bin; no CurrentSave");
        let dst2 = route.join("Scenarios").join(&id2);
        assert!(dst2.join("Sub").join("x.bin").is_file());
        assert!(!dst2.join("ScenarioProperties.xml.MD5").exists() && !dst2.join("CurrentSave.bin").exists());
        assert_eq!(scenario_own_id(&fs::read_to_string(dst2.join("ScenarioProperties.xml")).unwrap()).unwrap().2, id2);

        // with a chosen name: the name lands in ScenarioProperties.xml, the folder is a new id as before
        let (id3, _) = clone_scenario(&route, packed, Some("Eigener Name")).unwrap();
        assert!(id3 != id2 && guid_to_uuid(&id3).is_some());
        let x3 = fs::read_to_string(route.join("Scenarios").join(&id3).join("ScenarioProperties.xml")).unwrap();
        assert_eq!(crate::content::scenario_name(&x3, "English").as_deref(), Some("Eigener Name"));
        assert_eq!(scenario_own_id(&x3).unwrap().2, id3);

        assert!(clone_scenario(&route, "nope", None).is_err());
        // Without a usable ScenarioProperties.xml the half-made copy is removed again.
        fs::create_dir_all(route.join("Scenarios").join("broken")).unwrap();
        fs::write(route.join("Scenarios").join("broken").join("ScenarioProperties.xml"), "<a/>").unwrap();
        let count = || fs::read_dir(route.join("Scenarios")).unwrap().count();
        let dirs = count();
        assert!(clone_scenario(&route, "broken", None).is_err());
        assert_eq!(count(), dirs);
        assert!(delete_scenario(&route, packed).is_err());
        delete_scenario(&route, old).unwrap();
        assert!(!src.exists());
        let _ = fs::remove_dir_all(&base);
    }

    /// Opt-in (TS_RAILWORKS): clones a real loose scenario inside a temp copy of `Scenarios\<one>` (and the
    /// route's scenario `.ap` files if they are small); the install is only read.
    #[test]
    fn clones_a_real_scenario_with_a_new_id_everywhere() {
        let Some(rw) = crate::testenv::railworks() else { return };
        let routes = rw.join("Content").join("Routes");
        // A loose scenario whose ScenarioNetworkProperties.bin holds its own id, else any loose one.
        let mut pick: Option<(PathBuf, String)> = None;
        'outer: for r in fs::read_dir(&routes).into_iter().flatten().flatten() {
            for s in fs::read_dir(r.path().join("Scenarios")).into_iter().flatten().flatten() {
                let name = s.file_name().to_string_lossy().to_string();
                if !s.path().join("ScenarioProperties.xml").is_file() || !s.path().join("Scenario.bin").is_file() {
                    continue;
                }
                let net = fs::read(s.path().join("ScenarioNetworkProperties.bin")).unwrap_or_default().to_ascii_lowercase();
                let has = net.windows(36).any(|w| w == name.to_ascii_lowercase().as_bytes());
                if has || pick.is_none() {
                    pick = Some((r.path(), name));
                }
                if has {
                    break 'outer;
                }
            }
        }
        let Some((route, folder)) = pick else { return };
        let tmp = std::env::temp_dir().join(format!("ts-tools-real-clone-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let troute = tmp.join(route.file_name().unwrap());
        let src = route.join("Scenarios").join(&folder);
        for item in walkdir::WalkDir::new(&src).into_iter().flatten() {
            let target = troute.join("Scenarios").join(&folder).join(item.path().strip_prefix(&src).unwrap());
            if item.file_type().is_dir() {
                fs::create_dir_all(&target).unwrap();
            } else {
                fs::copy(item.path(), &target).unwrap();
            }
        }
        let old_xml = fs::read_to_string(troute.join("Scenarios").join(&folder).join("ScenarioProperties.xml")).unwrap();
        let (o0, o1, old_dev) = scenario_own_id(&old_xml).expect("real props have an <ID>");
        let (id, n) = clone_scenario(&troute, &folder, None).unwrap();
        assert!(n > 0);
        let dst = troute.join("Scenarios").join(&id);
        let new_xml = fs::read_to_string(dst.join("ScenarioProperties.xml")).unwrap();
        let (n0, n1) = guid_to_uuid(&id).unwrap();
        assert_eq!(scenario_own_id(&new_xml), Some((n0, n1, id.clone())));
        assert_ne!((o0, o1), (n0, n1));
        assert!(crate::scenario_props::check_properties(&new_xml).is_empty());
        // Wherever the old id (folder GUID or inner DevString) occurred as text (outside media files), it is gone.
        let olds = [folder.to_ascii_lowercase(), old_dev.to_ascii_lowercase()];
        for f in walkdir::WalkDir::new(&dst).into_iter().flatten().filter(|e| e.file_type().is_file()) {
            let name = f.file_name().to_string_lossy().to_ascii_lowercase();
            if [".md5", ".wav", ".ogg", ".mp3", ".dds", ".png", ".jpg", ".jpeg", ".tgpcdx", ".geopcdx", ".ace"].iter().any(|x| name.ends_with(x)) {
                continue;
            }
            let data = fs::read(f.path()).unwrap().to_ascii_lowercase();
            for o in &olds {
                assert!(!data.windows(36).any(|w| w == o.as_bytes()), "old id {o} left in {}", f.path().display());
            }
        }
        // Scenario.bin / InitialSave.bin carry no own id and stay byte-identical.
        for f in ["Scenario.bin", "InitialSave.bin"] {
            if src.join(f).is_file() {
                assert_eq!(fs::read(src.join(f)).unwrap(), fs::read(dst.join(f)).unwrap(), "{f}");
            }
        }
        // The copy of the original in the temp route is untouched.
        assert_eq!(fs::read_to_string(troute.join("Scenarios").join(&folder).join("ScenarioProperties.xml")).unwrap(), old_xml);
        let _ = fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod find_tests {
    use super::*;

    #[test]
    fn wildcards_match_like_a_file_search() {
        assert!(wildcard_match("*.bin", "Scenario.BIN"));
        assert!(wildcard_match("sce?ario.bin", "Scenario.bin"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
        assert!(wildcard_match("coop", "GSi_COOP.bin"));
        assert!(!wildcard_match("*.xml", "a.bin"));
        assert!(wildcard_match("*", "x"));
    }

    #[test]
    fn finds_loose_files_and_archive_entries() {
        use std::io::Write;
        let base = std::env::temp_dir().join("ts-tools-find-files-test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("sub").join("Alpha.xml"), "x").unwrap();
        let ap = base.join("pack.ap");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&ap).unwrap());
        z.start_file::<_, ()>("Assets/P/Alpha_two.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"y").unwrap();
        z.start_file::<_, ()>("Assets/P/other.bin", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"z").unwrap();
        z.finish().unwrap();
        let hits = find_files(&base, "alpha*.xml", 10);
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().any(|h| h.archive.is_none() && h.path.ends_with("Alpha.xml")));
        assert!(hits.iter().any(|h| h.archive.is_some() && h.path == "Assets/P/Alpha_two.xml"));
        assert_eq!(find_files(&base, "*", 1).len(), 1);
    }
}

/// Number of files and total bytes in the conversion cache folder (flat folder of converted `.xml`).
pub fn cache_stats(dir: &Path) -> (usize, u64) {
    let Ok(rd) = fs::read_dir(dir) else { return (0, 0) };
    rd.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |(n, b), m| (n + 1, b + m.len()))
}

/// Deletes cache files not used for `older_than_days` days (use 0 for all). A cache hit refreshes a file's
/// modification time, so "unused" means "no route check needed it". Returns `(files, bytes)` removed.
pub fn prune_cache(dir: &Path, older_than_days: u64) -> (usize, u64) {
    let limit = std::time::SystemTime::now() - std::time::Duration::from_secs(older_than_days * 86_400);
    let Ok(rd) = fs::read_dir(dir) else { return (0, 0) };
    let (mut n, mut bytes) = (0, 0);
    for e in rd.flatten() {
        let Ok(m) = e.metadata() else { continue };
        if !m.is_file() || (older_than_days > 0 && m.modified().map(|t| t > limit).unwrap_or(true)) {
            continue;
        }
        if fs::remove_file(e.path()).is_ok() {
            n += 1;
            bytes += m.len();
        }
    }
    (n, bytes)
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn prunes_by_age() {
        let dir = std::env::temp_dir().join("ts-tools-cache-prune-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("new.xml"), b"123").unwrap();
        let old = fs::File::create(dir.join("old.xml")).unwrap();
        old.set_len(5).unwrap();
        old.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400)).unwrap();
        assert_eq!(cache_stats(&dir), (2, 8));
        assert_eq!(prune_cache(&dir, 30), (1, 5));
        assert!(dir.join("new.xml").is_file() && !dir.join("old.xml").exists());
        assert_eq!(prune_cache(&dir, 0), (1, 3));
        assert_eq!(cache_stats(&dir), (0, 0));
    }
}

/// `Index Route Properties` : `<folder>,<name>, <n>` per route, sorted by folder; `n` is the
/// position of the folder among all folders in `Content\Routes` (checked against the own file).
pub fn route_index_lines(railworks: &Path, language: &str) -> Vec<String> {
    let routes_dir = railworks.join("Content").join("Routes");
    let mut dirs: Vec<String> = std::fs::read_dir(&routes_dir)
        .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    dirs.sort();
    crate::list_routes(railworks)
        .into_iter()
        .map(|r| {
            let n = dirs.iter().position(|d| *d == r.folder).unwrap_or(0);
            // `"` becomes `'` and `:` is dropped in the name.
            let name = r.display_name(language).replace('"', "'").replace(':', "");
            format!("{},{}, {}", r.folder, name, n)
        })
        .collect()
}

#[cfg(test)]
mod index_tests {
    use super::*;

    #[test]
    fn matches_the_reference_route_index() {
        // Opt-in: needs TS_RAILWORKS and the reference RouteIndex.csv as $TS_TEST_DATA/RouteIndex.csv.
        let Some(rw) = crate::testenv::railworks() else { return };
        let rw = rw.as_path();
        let Some(orig) = crate::testenv::data_file("RouteIndex.csv").and_then(|p| std::fs::read(p).ok()) else { return };
        let orig: Vec<String> = String::from_utf8_lossy(&orig).lines().map(str::to_string).collect();
        // The reference file is ANSI and was made when the folder set was a little different, so compare
        // the plain-ASCII lines up to the first number that drifts and require a long matching prefix.
        let key = |l: &str| {
            let (id, rest) = l.split_once(',').unwrap();
            let (name, n) = rest.rsplit_once(',').unwrap();
            (id.to_string(), name.trim().to_string(), n.trim().parse::<usize>().unwrap())
        };
        let orig: Vec<_> = orig.iter().filter(|l| l.is_ascii() && l.contains(',')).map(|l| key(l)).collect();
        let mine: Vec<_> = route_index_lines(rw, "English").iter().filter(|l| l.is_ascii()).map(|l| key(l)).collect();
        let mut ok = 0;
        for o in &orig {
            match mine.iter().find(|m| m.0 == o.0) {
                Some(m) if m.1 == o.1 && m.2 == o.2 => ok += 1,
                Some(m) => {
                    eprintln!("first difference: mine {m:?} original {o:?}");
                    break;
                }
                None => {}
            }
        }
        eprintln!("matching prefix: {ok} of {}", orig.len());
        assert!(ok >= 30);
    }
}

#[cfg(test)]
mod sdb_cache_tests {
    use super::*;

    #[test]
    fn cache_in_content_is_backed_up_and_restored_with_md5() {
        let root = std::env::temp_dir().join(format!("ts-sdb-{}", std::process::id()));
        let content = root.join("Content");
        fs::create_dir_all(&content).unwrap();
        fs::write(content.join("SDBCache.bin"), b"x").unwrap();
        fs::write(content.join("SDBCache.bin.MD5"), b"m").unwrap();
        assert!(sdb_cache(&root, CacheAction::Backup).unwrap());
        assert!(!content.join("SDBCache.bin").exists() && content.join("SDBCache.bak").is_file());
        assert!(sdb_cache(&root, CacheAction::Restore).unwrap());
        assert!(content.join("SDBCache.bin").is_file() && content.join("SDBCache.bin.MD5").is_file());
        assert!(sdb_cache(&root, CacheAction::Delete).unwrap());
        assert!(!content.join("SDBCache.bin").exists() && !content.join("SDBCache.bin.MD5").exists());
        assert!(!sdb_cache(&root, CacheAction::Delete).unwrap());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod delete_summary_tests {
    use super::*;

    #[test]
    fn counts_files_bytes_and_archives() {
        let d = std::env::temp_dir().join(format!("ts-delsum-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("Scenery")).unwrap();
        fs::write(d.join("RouteProperties.xml"), b"abc").unwrap();
        fs::write(d.join("Scenery").join("a.bin"), b"12345").unwrap();
        fs::write(d.join("Pack.AP"), b"zz").unwrap();
        assert_eq!(delete_summary(&d), DeleteSummary { files: 3, bytes: 10, archives: 1 });
        assert_eq!(delete_summary(&d.join("missing")), DeleteSummary::default());
        let _ = fs::remove_dir_all(&d);
    }
}
