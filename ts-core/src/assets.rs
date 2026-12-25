//! Index over RailWorks asset content: unpacked folders and `.ap` archives.
//!
//! Keys are lower-case relative paths measured from the `Assets` root, with
//! backslashes. An entry in `Assets\Castlerock\CastlerockAssets.ap` named
//! `Scenery/foo.bin` is indexed as `castlerock\scenery\foo.bin`, the same path
//! the file has when the archive is unpacked.
//!
//! Besides the key, every entry remembers where it lives (loose file or which
//! archive), so a file can be located later. The scan runs in parallel across
//! the top-level pack folders.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use walkdir::WalkDir;

use crate::error::Result;

/// Marks an entry that is a plain file on disk, not inside an archive.
const LOOSE: u32 = u32::MAX;

/// Lower-cases and normalises a path to the index key form.
pub fn normalize(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_start_matches('\\')
        .to_ascii_lowercase()
}

#[derive(Debug)]
struct Entry {
    key: String,
    /// Index into `AssetIndex::archives`, or `LOOSE`.
    src: u32,
}

/// An `.ap` archive and the key prefix its entries are indexed under.
#[derive(Debug, Clone)]
struct ArchiveSrc {
    path: PathBuf,
    /// Lower-case folder of the archive relative to `Assets`, with trailing
    /// backslash (empty if the archive sits directly in `Assets`).
    prefix: String,
}

/// Where a file can be read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Loose(PathBuf),
    /// `entry` is the lower-case, backslash form of the name inside the archive.
    Archive { ap: PathBuf, entry: String },
}

/// A blueprint file (`.bin`/`.xml`) below a `RailVehicles` folder, with the spelling it has on disk or in the archive.
#[derive(Debug, Clone)]
struct VehicleFile {
    /// Relative to `Assets`, original case, backslashes.
    rel: String,
    /// Index into `AssetIndex::archives`, or `LOOSE`.
    src: u32,
    /// Position of the entry inside its archive (unused for loose files).
    zip_idx: usize,
}

/// Size and change stamp of a vehicle file (see [`AssetIndex::vehicle_file_stamps`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VehicleFileStamp {
    /// Relative to `Assets`, original case, backslashes.
    pub rel: String,
    pub in_archive: bool,
    pub size: u64,
    /// Modification time of a loose file (seconds since 1970) or CRC-32 of an archive entry.
    pub stamp: u64,
}

/// Whether the relative path is a `.bin`/`.xml` file below a `RailVehicles` folder (provider\product\…\RailVehicles\…).
fn is_vehicle_file(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase().replace('/', "\\");
    let parts: Vec<&str> = lower.split('\\').collect();
    (lower.ends_with(".bin") || lower.ends_with(".xml")) && parts.len() > 3 && parts[..parts.len() - 1].iter().skip(1).any(|p| *p == "railvehicles")
}

/// Product sub-folders that never hold rail vehicles (compared by prefix, lower case): their files are not sniffed.
const NO_VEHICLE_FOLDERS: [&str; 18] = [
    "scenery", "railnetwork", "roadnetwork", "network", "preload", "audio", "signals", "lights", "vegetation", "weather", "procedural",
    "catenary", "textures", "environment", "particles", "inputmappers", "interface", "routeinformation",
];

/// Whether a file outside a `RailVehicles` folder could be a rail vehicle blueprint: a `.bin` at least one level below
/// a product folder (`provider\product\…\file.bin`, e.g. `BerlinTrains\BR 481\Engine\BR 481 Engine.bin`) and not in
/// one of the [`NO_VEHICLE_FOLDERS`]. Its header decides (see [`is_vehicle_head`]).
fn is_sniff_candidate(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase().replace('/', "\\");
    let parts: Vec<&str> = lower.split('\\').collect();
    lower.ends_with(".bin") && parts.len() >= 4 && !NO_VEHICLE_FOLDERS.iter().any(|f| parts[2].starts_with(f)) && !is_vehicle_file(&lower)
}

/// How many bytes of a file the header sniff reads.
const HEAD_BYTES: usize = 1024;

/// Whether the first bytes of a blueprint name a rail vehicle or a reskin as its root (`cEngineBlueprint`,
/// `cWagonBlueprint`, `cTenderBlueprint`, `cReskinBlueprint`).
pub(crate) fn is_vehicle_head(head: &[u8]) -> bool {
    let head = &head[..head.len().min(HEAD_BYTES)];
    crate::scenario_consists::VehicleKind::of_blueprint_head(head).is_some() || head.windows(16).any(|w| w == b"cReskinBlueprint")
}

type HeadKey = (String, u64, u64);

/// Results of the header sniff, kept across scans: (normalised path, size, stamp) → vehicle or not. With a file set
/// (see [`set_head_cache_file`]) they are kept on disk too, so a scan reads only the headers of new or changed files.
#[derive(Default)]
struct HeadCache {
    map: HashMap<HeadKey, bool>,
    loaded_from: Option<PathBuf>,
    dirty: bool,
}

static HEADS: std::sync::Mutex<Option<HeadCache>> = std::sync::Mutex::new(None);
static HEAD_FILE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
const HEAD_MAGIC: &str = "TS-BLUEPRINT-HEADS\t1";

/// Sets the file the header sniff results are kept in (e.g. next to the program); `None` keeps them in memory only.
pub fn set_head_cache_file(path: Option<PathBuf>) {
    if let Ok(mut f) = HEAD_FILE.lock() {
        *f = path;
    }
}

fn head_lookup(key: &HeadKey) -> Option<bool> {
    HEADS.lock().ok()?.as_ref()?.map.get(key).copied()
}

/// Loads the head cache file if one is set and not loaded yet.
fn head_cache_prepare() {
    let file = HEAD_FILE.lock().ok().and_then(|f| f.clone());
    let Ok(mut g) = HEADS.lock() else { return };
    let c = g.get_or_insert_with(HeadCache::default);
    if file.is_none() || c.loaded_from == file {
        return;
    }
    c.loaded_from = file.clone();
    let Some(text) = file.and_then(|f| std::fs::read(f).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()) else { return };
    let mut lines = text.lines();
    if lines.next() != Some(HEAD_MAGIC) {
        return;
    }
    for l in lines {
        let f: Vec<&str> = l.split('\t').collect();
        if let [rel, size, stamp, v] = f.as_slice() {
            if let (Ok(size), Ok(stamp)) = (size.parse(), stamp.parse()) {
                c.map.entry((rel.to_string(), size, stamp)).or_insert(*v == "1");
            }
        }
    }
}

/// Adds new results and writes the head cache file (if set and changed), keeping only the files of this scan.
fn head_cache_update(fresh: Vec<(HeadKey, bool)>, seen: &std::collections::HashSet<HeadKey>) {
    let file = HEAD_FILE.lock().ok().and_then(|f| f.clone());
    let Ok(mut g) = HEADS.lock() else { return };
    let c = g.get_or_insert_with(HeadCache::default);
    if !fresh.is_empty() {
        c.map.extend(fresh);
        c.dirty = true;
    }
    let Some(file) = file else { return };
    if !c.dirty {
        return;
    }
    c.dirty = false;
    let mut rows: Vec<String> = c.map.iter().filter(|(k, _)| seen.contains(*k)).map(|((r, s, t), v)| format!("{r}\t{s}\t{t}\t{}", u8::from(*v))).collect();
    rows.sort();
    let text = format!("{HEAD_MAGIC}\n{}\n", rows.join("\n"));
    let _ = crate::editor::write_atomic(&file, text.as_bytes());
}

/// A file outside `RailVehicles` whose header decides whether it is a vehicle.
struct Candidate {
    rel: String,
    /// Index into the archive list, or `LOOSE`.
    src: u32,
    zip_idx: usize,
    size: u64,
    /// Modification time (loose) or CRC-32 (archive entry).
    stamp: u64,
    /// The verdict, when known already (archive entries are judged while the archive is open).
    judged: Option<(bool, bool)>,
}

impl Candidate {
    fn key(&self) -> HeadKey {
        (normalize(&self.rel), self.size, self.stamp)
    }
}

#[derive(Debug, Default)]
pub struct AssetIndex {
    root: PathBuf,
    /// File name (lower-case) -> every entry that ends in that file name.
    by_file_name: HashMap<String, Vec<Entry>>,
    archives: Vec<ArchiveSrc>,
    total: usize,
    /// Lower-case `provider` and `provider\product` folders that hold at least one file (loose or archived).
    folders: std::collections::HashSet<String>,
    vehicle_files: Vec<VehicleFile>,
    /// Archives (relative to `Assets`) that could not be read completely; their content may show up as missing.
    unreadable: Vec<String>,
}

impl AssetIndex {
    /// Scans `assets_root` (the RailWorks `Assets` folder) in parallel.
    pub fn scan(assets_root: &Path) -> Result<Self> {
        let children: Vec<PathBuf> = match std::fs::read_dir(assets_root) {
            Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
            Err(e) => return Err(e.into()),
        };

        head_cache_prepare();
        // Step 1: walk the pack folders in parallel (loose files, plus the list of archives found).
        let walked: Vec<(Vec<Entry>, Vec<(PathBuf, String)>, Vec<VehicleFile>, Vec<Candidate>)> = children
            .par_iter()
            .map(|child| collect_keys(assets_root, child))
            .collect();

        let mut index = AssetIndex {
            root: assets_root.to_path_buf(),
            ..Default::default()
        };
        let mut aps: Vec<(PathBuf, String)> = Vec::new();
        let mut candidates: Vec<Candidate> = Vec::new();
        for (loose, found, vehicles, cands) in walked {
            index.total += loose.len();
            index.vehicle_files.extend(vehicles);
            candidates.extend(cands);
            for entry in loose {
                let file_name = entry.key.rsplit('\\').next().unwrap_or("").to_string();
                index.by_file_name.entry(file_name).or_default().push(entry);
            }
            aps.extend(found);
        }

        // Step 2: read the archives in parallel, one task per archive, so a few huge archives
        // do not leave the other cores idle (the old split was per pack folder).
        let read: Vec<(Vec<Entry>, Vec<ArchiveSrc>, Vec<VehicleFile>, Vec<Candidate>, Option<String>)> = aps
            .par_iter()
            .map(|(path, rel)| {
                let (mut e, mut a, mut v, mut c) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                let complete = read_archive(path, rel, &mut e, &mut a, &mut v, &mut c);
                (e, a, v, c, (!complete).then(|| rel.replace('/', "\\")))
            })
            .collect();
        for (entries, archives, vehicles, cands, unreadable) in read {
            index.unreadable.extend(unreadable);
            let offset = index.archives.len() as u32;
            index.archives.extend(archives);
            index.total += entries.len();
            index.vehicle_files.extend(vehicles.into_iter().map(|mut v| {
                v.src += offset;
                v
            }));
            candidates.extend(cands.into_iter().map(|mut c| {
                c.src += offset;
                c
            }));
            for mut entry in entries {
                entry.src += offset;
                let file_name = entry.key.rsplit('\\').next().unwrap_or("").to_string();
                index.by_file_name.entry(file_name).or_default().push(entry);
            }
        }
        index.folders = index
            .by_file_name
            .values()
            .flatten()
            .flat_map(|e| {
                let mut it = e.key.splitn(3, '\\');
                let (p, q, rest) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next());
                let mut out = vec![p.to_string()];
                if rest.is_some() {
                    out.push(format!("{p}\\{q}"));
                }
                out
            })
            .collect();
        index.unreadable.sort();
        // Step 3: files outside `RailVehicles` that may be vehicles: their header decides (cached by path, size, stamp)
        let judged: Vec<(Candidate, bool, bool)> = candidates
            .into_par_iter()
            .map(|c| {
                if let Some((v, new)) = c.judged {
                    return (c, v, new);
                }
                match head_lookup(&c.key()) {
                    Some(v) => (c, v, false),
                    None => {
                        let mut head = Vec::with_capacity(HEAD_BYTES);
                        let read = File::open(index.root.join(&c.rel)).and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, HEAD_BYTES as u64), &mut head));
                        let v = read.is_ok() && is_vehicle_head(&head);
                        (c, v, true)
                    }
                }
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut fresh = Vec::new();
        for (c, v, new) in judged {
            let key = c.key();
            if new {
                fresh.push((key.clone(), v));
            }
            seen.insert(key);
            if v {
                index.vehicle_files.push(VehicleFile { rel: c.rel, src: c.src, zip_idx: c.zip_idx });
            }
        }
        head_cache_update(fresh, &seen);
        Ok(index)
    }

    /// Whether a folder `provider` or `provider\product` (any case, either slash) holds at least one indexed file.
    pub fn has_folder(&self, folder: &str) -> bool {
        self.folders.contains(normalize(folder).trim_end_matches('\\'))
    }

    /// Per `(provider, product)` the number of `.bin`/`.xml` files below a `RailVehicles` folder (loose or archived),
    /// sorted by provider and product (any case). Only the file list is used, no file is opened: the count therefore
    /// includes bogies, sounds and other parts besides the vehicles themselves.
    pub fn vehicle_products(&self) -> Vec<(String, String, usize)> {
        let mut by: HashMap<(String, String), (String, String, usize)> = HashMap::new();
        for v in &self.vehicle_files {
            let mut it = v.rel.splitn(3, '\\');
            let (Some(p), Some(q), Some(_)) = (it.next(), it.next(), it.next()) else { continue };
            by.entry((p.to_ascii_lowercase(), q.to_ascii_lowercase())).or_insert_with(|| (p.to_string(), q.to_string(), 0)).2 += 1;
        }
        let mut out: Vec<(String, String, usize)> = by.into_values().collect();
        out.sort_by_cached_key(|(p, q, _)| (p.to_lowercase(), q.to_lowercase()));
        out
    }

    /// Every vehicle file (see [`AssetIndex::vehicle_products`]), relative to `Assets` in its own spelling.
    pub fn vehicle_paths(&self) -> impl Iterator<Item = &str> {
        self.vehicle_files.iter().map(|v| v.rel.as_str())
    }

    /// Size and change stamp of every vehicle file (see [`AssetIndex::vehicle_products`]) whose relative path
    /// `keep` accepts. The stamp of a loose file is its modification time (seconds since 1970), that of an archive
    /// entry its CRC-32, so a changed file gets a new stamp. Archives are opened once each, in parallel; nothing is
    /// decompressed.
    pub fn vehicle_file_stamps(&self, keep: impl Fn(&str) -> bool + Sync) -> Vec<VehicleFileStamp> {
        self.vehicle_groups(&keep)
            .par_iter()
            .flat_map_iter(|(src, files)| {
                let mut out = Vec::with_capacity(files.len());
                if *src == LOOSE {
                    for v in files {
                        let Ok(m) = std::fs::metadata(self.root.join(&v.rel)) else { continue };
                        let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                        out.push(VehicleFileStamp { rel: v.rel.clone(), in_archive: false, size: m.len(), stamp: t });
                    }
                } else if let Some(mut zip) = File::open(&self.archives[*src as usize].path).ok().and_then(|f| zip::ZipArchive::new(f).ok()) {
                    for v in files {
                        if let Ok(e) = zip.by_index_raw(v.zip_idx) {
                            out.push(VehicleFileStamp { rel: v.rel.clone(), in_archive: true, size: e.size(), stamp: e.crc32() as u64 });
                        }
                    }
                }
                out
            })
            .collect()
    }

    /// Reads the vehicle files whose (normalised relative path, inside an archive) is in `want` (loose or from their
    /// archive, each archive opened once) and hands each to `f` (relative path in its own spelling, whether archived,
    /// bytes) on the worker threads. Stops early once `cancel` is set; results of the files read so far are returned.
    pub fn read_vehicle_files<T: Send>(&self, want: &std::collections::HashSet<(String, bool)>, cancel: &std::sync::atomic::AtomicBool, f: impl Fn(&str, bool, Vec<u8>) -> T + Sync) -> Vec<T> {
        use std::io::Read;
        use std::sync::atomic::Ordering;
        let paths: std::collections::HashSet<&str> = want.iter().map(|(p, _)| p.as_str()).collect();
        let keep = |rel: &str| paths.contains(normalize(rel).as_str());
        let mut groups = self.vehicle_groups(&keep);
        for (src, files) in &mut groups {
            let archived = *src != LOOSE;
            files.retain(|v| want.contains(&(normalize(&v.rel), archived)));
        }
        // big archives in small chunks, so all cores stay busy and a cancel is noticed quickly
        let mut chunks: Vec<(u32, Vec<&VehicleFile>)> = Vec::new();
        for (src, files) in groups.drain(..) {
            for c in files.chunks(64) {
                chunks.push((src, c.to_vec()));
            }
        }
        chunks
            .par_iter()
            .flat_map_iter(|(src, files)| {
                let mut out = Vec::with_capacity(files.len());
                if cancel.load(Ordering::Relaxed) {
                    return out;
                }
                if *src == LOOSE {
                    for v in files {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let bytes = std::fs::read(self.root.join(&v.rel)).unwrap_or_default();
                        out.push(f(&v.rel, false, bytes));
                    }
                } else {
                    let mut zip = File::open(&self.archives[*src as usize].path).ok().and_then(|f| zip::ZipArchive::new(f).ok());
                    for v in files {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let mut buf = Vec::new();
                        if let Some(Ok(mut e)) = zip.as_mut().map(|z| z.by_index(v.zip_idx)) {
                            let _ = e.read_to_end(&mut buf);
                        }
                        out.push(f(&v.rel, true, buf));
                    }
                }
                out
            })
            .collect()
    }

    /// The vehicle files `keep` accepts, grouped by where they live (loose, or per archive).
    fn vehicle_groups(&self, keep: &(impl Fn(&str) -> bool + Sync)) -> Vec<(u32, Vec<&VehicleFile>)> {
        let mut by_src: HashMap<u32, Vec<&VehicleFile>> = HashMap::new();
        for v in self.vehicle_files.iter().filter(|v| keep(&v.rel)) {
            by_src.entry(v.src).or_default().push(v);
        }
        by_src.into_iter().collect()
    }

    /// Number of indexed entries.
    pub fn len(&self) -> usize {
        self.total
    }

    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// Archives that could not be read completely, sorted.
    pub fn unreadable_archives(&self) -> &[String] {
        &self.unreadable
    }

    /// Number of `.ap` archives that were read.
    pub fn archive_count(&self) -> usize {
        self.archives.len()
    }

    fn find(&self, key: &str) -> Option<&Entry> {
        let file_name = key.rsplit('\\').next().unwrap_or("");
        // A loose file is preferred over the same file inside an `.ap`.
        let entries = self.by_file_name.get(file_name)?;
        let mut archived = None;
        for e in entries.iter().filter(|e| e.key == key) {
            if e.src == LOOSE {
                return Some(e);
            }
            archived.get_or_insert(e);
        }
        archived
    }

    /// Keys (lower-case, backslash form) that start with `prefix` (normalised first), loose and archived.
    pub fn keys_under(&self, prefix: &str) -> Vec<&str> {
        let prefix = normalize(prefix);
        let mut out: Vec<&str> = self
            .by_file_name
            .values()
            .flatten()
            .map(|e| e.key.as_str())
            .filter(|k| k.starts_with(&prefix))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether this exact (normalised) key exists.
    pub fn contains_exact(&self, path: &str) -> bool {
        self.find(&normalize(path)).is_some()
    }

    /// Where the file at `path` (relative to `Assets`) can be read from.
    pub fn locate(&self, path: &str) -> Option<Location> {
        let key = normalize(path);
        let entry = self.find(&key)?;
        if entry.src == LOOSE {
            return Some(Location::Loose(self.root.join(key.replace('\\', "/"))));
        }
        let archive = &self.archives[entry.src as usize];
        Some(Location::Archive {
            ap: archive.path.clone(),
            entry: key[archive.prefix.len()..].to_string(),
        })
    }

    /// All keys equal to `reference` or ending with `\reference`. Used for
    /// references that carry an unknown leading folder.
    pub fn find_by_suffix(&self, reference: &str) -> Vec<&str> {
        let want = normalize(reference);
        let file_name = want.rsplit('\\').next().unwrap_or("");
        let suffix = format!("\\{want}");
        let Some(entries) = self.by_file_name.get(file_name) else {
            return Vec::new();
        };
        let mut out: Vec<&str> = entries
            .iter()
            .filter(|e| e.key == want || e.key.ends_with(&suffix))
            .map(|e| e.key.as_str())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Collects entries for one child of `Assets` (a pack folder or a loose file).
/// Archive ids in the returned entries are local to the returned archive list.
fn collect_keys(assets_root: &Path, child: &Path) -> (Vec<Entry>, Vec<(PathBuf, String)>, Vec<VehicleFile>, Vec<Candidate>) {
    let mut entries = Vec::new();
    let mut archives = Vec::new();
    let mut vehicles = Vec::new();
    let mut candidates = Vec::new();

    let mut visit_file = |path: &Path, meta: Option<std::fs::Metadata>| {
        let Ok(rel) = path.strip_prefix(assets_root) else {
            return;
        };
        let rel = rel.to_string_lossy();
        let is_ap = path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("ap"))
            .unwrap_or(false);
        if is_ap {
            archives.push((path.to_path_buf(), rel.to_string()));
        } else {
            if is_vehicle_file(&rel) {
                vehicles.push(VehicleFile { rel: rel.replace('/', "\\"), src: LOOSE, zip_idx: 0 });
            } else if is_sniff_candidate(&rel) {
                if let Some(m) = meta {
                    let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                    candidates.push(Candidate { rel: rel.replace('/', "\\"), src: LOOSE, zip_idx: 0, size: m.len(), stamp: t, judged: None });
                }
            }
            entries.push(Entry {
                key: normalize(&rel),
                src: LOOSE,
            });
        }
    };

    if child.is_file() {
        visit_file(child, std::fs::metadata(child).ok());
    } else {
        // players move packs to another drive and link them back: follow, the walk reports link loops as errors
        for item in WalkDir::new(child).follow_links(true) {
            let Ok(item) = item else { continue };
            if item.file_type().is_file() {
                visit_file(item.path(), item.metadata().ok());
            }
        }
    }
    (entries, archives, vehicles, candidates)
}

/// Appends the entries of every file inside an `.ap` archive. A broken archive
/// never aborts a scan.
/// Returns `false` when the archive or one of its entries could not be read.
fn read_archive(ap: &Path, ap_rel: &str, entries: &mut Vec<Entry>, archives: &mut Vec<ArchiveSrc>, vehicles: &mut Vec<VehicleFile>, candidates: &mut Vec<Candidate>) -> bool {
    let parent = match ap_rel.rfind(['\\', '/']) {
        Some(pos) => &ap_rel[..pos],
        None => "",
    };
    let Ok(file) = File::open(ap) else { return false };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return false;
    };
    let id = archives.len() as u32;
    let prefix = if parent.is_empty() {
        String::new()
    } else {
        format!("{}\\", normalize(parent))
    };
    archives.push(ArchiveSrc {
        path: ap.to_path_buf(),
        prefix,
    });
    let mut complete = true;
    for i in 0..zip.len() {
        // the file list alone: an entry packed in a way we cannot unpack still exists
        let (name, size, crc) = {
            let Ok(entry) = zip.by_index_raw(i) else {
                complete = false;
                continue;
            };
            if entry.is_dir() {
                continue;
            }
            let Ok(name) = entry.name() else {
                complete = false;
                continue;
            };
            (name.to_string(), entry.size(), entry.crc32())
        };
        let rel = if parent.is_empty() {
            name
        } else {
            format!("{parent}\\{name}")
        };
        if is_vehicle_file(&rel) {
            vehicles.push(VehicleFile { rel: rel.replace('/', "\\"), src: id, zip_idx: i });
        } else if is_sniff_candidate(&rel) {
            let mut c = Candidate { rel: rel.replace('/', "\\"), src: id, zip_idx: i, size, stamp: crc as u64, judged: None };
            c.judged = Some(match head_lookup(&c.key()) {
                Some(v) => (v, false),
                None => {
                    let mut head = Vec::with_capacity(HEAD_BYTES);
                    let read = zip.by_index(i).is_ok_and(|mut e| std::io::Read::read_to_end(&mut std::io::Read::take(&mut e, HEAD_BYTES as u64), &mut head).is_ok());
                    // only a header that was read is worth remembering
                    (read && is_vehicle_head(&head), read)
                }
            });
            candidates.push(c);
        }
        entries.push(Entry {
            key: normalize(&rel),
            src: id,
        });
    }
    complete
}

#[cfg(test)]
mod missing_tests {
    use super::*;

    #[test]
    fn unreadable_archives_are_named_and_linked_packs_are_read() {
        let root = std::env::temp_dir().join(format!("ts_assets_link_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let assets = root.join("Assets");
        let pack = root.join("elsewhere").join("Pack");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::create_dir_all(assets.join("Prov")).unwrap();
        std::fs::write(pack.join("a.bin"), "x").unwrap();
        std::fs::write(assets.join("Prov").join("broken.ap"), "not a zip").unwrap();
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(assets.join("Prov").join("Pack")).arg(&pack).output().is_ok_and(|o| o.status.success());
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&pack, assets.join("Prov").join("Pack")).is_ok();
        let index = AssetIndex::scan(&assets).unwrap();
        assert_eq!(index.unreadable_archives(), ["Prov\\broken.ap".to_string()]);
        assert!(linked, "the link could not be made");
        assert!(index.contains_exact("Prov\\Pack\\a.bin"));
        // the link first, so removing the tree cannot reach through it
        let _ = std::fs::remove_dir(assets.join("Prov").join("Pack"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
