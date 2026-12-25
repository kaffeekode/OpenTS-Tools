//! The installed consists as ready-made train sets. Nothing is copied into `train_sets.json`: the list is made from
//! the files of the `PreLoad` folders (loose or inside an `.ap`) whenever it is needed.
//!
//! What a file says is kept in a cache file, keyed by path, size and change time (of the file, or of the archive
//! holding it), so only new and changed files are read again. Fragments and missing vehicles depend on other files
//! and are worked out anew from the cached entries ([`build`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::assets::{normalize, AssetIndex, Location};
use crate::consists::{consist_from_bytes, ConsistKind, Vehicle};
use crate::route::BlueprintRef;
use crate::train_sets::{expand_lenient, is_fragment, MIN_VEHICLES};

/// File name of the cache, next to the program.
pub const CACHE_FILE: &str = "consist_cache.json";
const CACHE_VERSION: u64 = 1;

/// What one file said.
#[derive(Debug, Clone, PartialEq)]
struct Parsed {
    fragment: bool,
    name: String,
    vehicles: Vec<Vehicle>,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    size: u64,
    stamp: u64,
    archived: bool,
    /// The path as spelled on disk or (lower case) in the index, relative to `Assets`.
    rel: String,
    /// `None`: read, but neither consist nor fragment.
    parsed: Option<Parsed>,
}

/// The read files, by normalised path below `Assets`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConsistCache {
    files: BTreeMap<String, Entry>,
}

/// One installed consist, ready to be used as a train set.
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledSet {
    /// The consist file relative to `Assets`; stable, so it serves as the id.
    pub source: String,
    pub name: String,
    /// Fragments resolved; a fragment that cannot be resolved stays as its own entry.
    pub vehicles: Vec<Vehicle>,
    /// Entries that are not installed, unresolved fragments included. 0 when built without an index.
    pub missing: usize,
}

/// Counts of one [`refresh`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Refreshed {
    pub read: usize,
    pub kept: usize,
    pub dropped: usize,
    /// Could not be read; tried again next time.
    pub failed: usize,
}

/// Progress of a running [`refresh`].
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
}

/// Where a file to check is.
#[derive(Debug, Clone)]
enum Source {
    Loose(PathBuf),
    Archive { ap: PathBuf, entry: String },
}

struct Found {
    key: String,
    rel: String,
    size: u64,
    stamp: u64,
    source: Source,
}

impl ConsistCache {
    /// A missing, broken or foreign file is an empty cache: everything is read again.
    pub fn load(path: &Path) -> Self {
        fs::read(path).ok().and_then(|b| Self::from_json(&b)).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let files: serde_json::Map<String, Value> = self
            .files
            .iter()
            .map(|(key, e)| {
                let parsed = e.parsed.as_ref().map(|p| {
                    let v: Vec<Value> = p.vehicles.iter().map(|v| json!([v.blueprint.provider, v.blueprint.product, v.blueprint.id, v.flipped])).collect();
                    json!([p.fragment, p.name, v])
                });
                (key.clone(), json!([e.size, e.stamp, e.archived, e.rel, parsed]))
            })
            .collect();
        let text = serde_json::to_vec(&json!({"version": CACHE_VERSION, "files": files}))?;
        crate::editor::write_atomic(path, &text).map_err(|e| std::io::Error::other(e.to_string()))
    }

    fn from_json(bytes: &[u8]) -> Option<Self> {
        let root: Value = serde_json::from_slice(bytes).ok()?;
        if root.get("version")?.as_u64()? != CACHE_VERSION {
            return None;
        }
        let vehicle = |v: &Value| {
            let blueprint = BlueprintRef { provider: v.get(0)?.as_str()?.into(), product: v.get(1)?.as_str()?.into(), id: v.get(2)?.as_str()?.into() };
            Some(Vehicle { blueprint, flipped: v.get(3)?.as_bool()? })
        };
        let entry = |e: &Value| {
            let parsed = match e.get(4)? {
                Value::Null => None,
                p => Some(Parsed { fragment: p.get(0)?.as_bool()?, name: p.get(1)?.as_str()?.into(), vehicles: p.get(2)?.as_array()?.iter().map(vehicle).collect::<Option<_>>()? }),
            };
            Some(Entry { size: e.get(0)?.as_u64()?, stamp: e.get(1)?.as_u64()?, archived: e.get(2)?.as_bool()?, rel: e.get(3)?.as_str()?.into(), parsed })
        };
        let files = root.get("files")?.as_object()?.iter().map(|(k, v)| Some((k.clone(), entry(v)?))).collect::<Option<_>>()?;
        Some(ConsistCache { files })
    }
}

/// Size and modification time (nanoseconds) of a file.
fn stamp(path: &Path) -> Option<(u64, u64)> {
    let m = fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64;
    Some((m.len(), t))
}

fn in_preload(key: &str) -> bool {
    key.ends_with(".bin") && key.rsplit_once('\\').is_some_and(|(dir, _)| dir.split('\\').any(|p| p == "preload"))
}

/// The folder `key` (lower case, below `assets`) as spelled on disk; parts that are only inside an archive stay.
fn spelled(assets: &Path, key: &str, listed: &mut HashMap<PathBuf, HashMap<String, String>>) -> String {
    let mut dir = assets.to_path_buf();
    let parts: Vec<String> = key
        .split('\\')
        .map(|part| {
            let names = listed.entry(dir.clone()).or_insert_with(|| {
                let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
                entries.map(|e| e.file_name().to_string_lossy().into_owned()).map(|n| (n.to_ascii_lowercase(), n)).collect()
            });
            let name = names.get(part).cloned().unwrap_or_else(|| part.to_string());
            dir.push(&name);
            name
        })
        .collect();
    parts.join("\\")
}

/// The consist and fragment files there are now. Folders known to the index and `extra_folders` are listed anew, so
/// files written or deleted since the index was made are seen; archived files come from the index.
fn find_files(assets: &Path, index: &AssetIndex, extra_folders: &[PathBuf]) -> Vec<Found> {
    let keys: Vec<&str> = index.keys_under("").into_iter().filter(|k| in_preload(k)).collect();
    let mut folders: BTreeSet<String> = keys.iter().filter_map(|k| k.rsplit_once('\\').map(|(d, _)| d.to_string())).collect();
    folders.extend(extra_folders.iter().filter_map(|f| f.strip_prefix(assets).ok()).map(|f| normalize(&f.to_string_lossy())));
    let mut listed = HashMap::new();
    let folders: Vec<String> = folders.iter().map(|f| spelled(assets, f, &mut listed)).collect();
    let loose: Vec<Found> = folders
        .par_iter()
        .flat_map_iter(|folder| {
            let dir = assets.join(folder.replace('\\', "/"));
            fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
                let path = e.path();
                let rel = path.strip_prefix(assets).ok()?.to_string_lossy().replace('/', "\\");
                let key = normalize(&rel);
                if !in_preload(&key) {
                    return None;
                }
                let (size, stamp) = stamp(&path)?;
                Some(Found { key, rel, size, stamp, source: Source::Loose(path) })
            })
        })
        .collect();
    let mut seen: HashSet<String> = loose.iter().map(|f| f.key.clone()).collect();
    let mut out = loose;
    let mut stamps: HashMap<PathBuf, Option<(u64, u64)>> = HashMap::new();
    for key in keys {
        if seen.contains(key) {
            continue;
        }
        // a loose file of the index that is not on disk any more is gone
        let Some(Location::Archive { ap, entry }) = index.locate(key) else { continue };
        let Some((size, time)) = *stamps.entry(ap.clone()).or_insert_with(|| stamp(&ap)) else { continue };
        seen.insert(key.to_string());
        let rel = match key.rsplit_once('\\') {
            Some((dir, file)) => format!("{}\\{file}", spelled(assets, dir, &mut listed)),
            None => key.to_string(),
        };
        out.push(Found { key: key.to_string(), rel, size, stamp: time, source: Source::Archive { ap, entry } });
    }
    out
}

/// The files of `found` in archives, each archive opened once.
fn read_archived(ap: &Path, wanted: &[&Found]) -> Vec<Option<Vec<u8>>> {
    let zip = fs::File::open(ap).ok().and_then(|f| zip::ZipArchive::new(f).ok());
    let Some(mut zip) = zip else { return vec![None; wanted.len()] };
    let names: HashMap<String, usize> = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().and_then(|e| e.name().ok().map(|n| (normalize(&n), i)))).collect();
    wanted
        .iter()
        .map(|f| {
            let Source::Archive { entry, .. } = &f.source else { return None };
            let mut file = zip.by_index(*names.get(entry)?).ok()?;
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut bytes).ok()?;
            Some(bytes)
        })
        .collect()
}

fn parse(bytes: &[u8], serz: &Path, work: &Path) -> Option<Option<Parsed>> {
    let consist = consist_from_bytes(bytes, serz, work)?;
    Some(consist.map(|c| Parsed { fragment: c.kind == ConsistKind::Fragment, name: c.name, vehicles: c.vehicles }))
}

/// Brings `old` up to date: only new and changed files are read, files that are gone are dropped.
pub fn refresh(assets: &Path, index: &AssetIndex, extra_folders: &[PathBuf], serz: &Path, work: &Path, old: &ConsistCache, progress: &Progress) -> (ConsistCache, Refreshed) {
    let mut report = Refreshed::default();
    let mut files = BTreeMap::new();
    let mut todo = Vec::new();
    for f in find_files(assets, index, extra_folders) {
        let archived = matches!(f.source, Source::Archive { .. });
        match old.files.get(&f.key) {
            Some(e) if e.size == f.size && e.stamp == f.stamp && e.archived == archived => {
                files.insert(f.key, e.clone());
                report.kept += 1;
            }
            _ => todo.push(f),
        }
    }
    progress.total.store(todo.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let mut loose = Vec::new();
    let mut archives: BTreeMap<&Path, Vec<&Found>> = BTreeMap::new();
    for f in &todo {
        match &f.source {
            Source::Loose(p) => loose.push((f, p)),
            Source::Archive { ap, .. } => archives.entry(ap).or_default().push(f),
        }
    }
    let done = |f, bytes: Option<Vec<u8>>| {
        let parsed = bytes.and_then(|b| parse(&b, serz, work));
        progress.done.fetch_add(1, Ordering::Relaxed);
        (f, parsed)
    };
    let mut read: Vec<(&Found, Option<Option<Parsed>>)> = loose.par_iter().map(|(f, p)| done(*f, fs::read(p).ok())).collect();
    read.par_extend(archives.par_iter().flat_map_iter(|(ap, list)| list.iter().copied().zip(read_archived(ap, list)).map(|(f, b)| done(f, b))));
    for (f, parsed) in read {
        let Some(parsed) = parsed else {
            report.failed += 1;
            continue;
        };
        report.read += 1;
        let archived = matches!(f.source, Source::Archive { .. });
        files.insert(f.key.clone(), Entry { size: f.size, stamp: f.stamp, archived, rel: f.rel.clone(), parsed });
    }
    report.dropped = old.files.keys().filter(|k| !files.contains_key(*k)).count();
    (ConsistCache { files }, report)
}

/// The consists of the cache (subfolders of `PreLoad` included) with their fragments resolved, those with at least [`MIN_VEHICLES`] vehicles, by name.
/// Fragment files are not listed themselves. Without an index nothing counts as missing.
pub fn build(cache: &ConsistCache, index: Option<&AssetIndex>) -> Vec<InstalledSet> {
    let read = |bp: &BlueprintRef| {
        // some references name a whole consist in place of a fragment
        crate::compiled_alternatives(&bp.path()).iter().find_map(|p| cache.files.get(&normalize(p))?.parsed.as_ref()).map(|p| p.vehicles.clone())
    };
    let mut installed: HashMap<String, bool> = HashMap::new();
    let mut out = Vec::new();
    for e in cache.files.values() {
        let Some(p) = e.parsed.as_ref().filter(|p| !p.fragment) else { continue };
        let vehicles = expand_lenient(&p.vehicles, &read);
        if vehicles.len() < MIN_VEHICLES && !vehicles.iter().any(|v| is_fragment(&v.blueprint)) {
            continue;
        }
        let missing = index.map_or(0, |i| {
            vehicles
                .iter()
                .filter(|v| is_fragment(&v.blueprint) || !*installed.entry(v.blueprint.path()).or_insert_with(|| crate::vehicle_swap::is_installed(&v.blueprint, i)))
                .count()
        });
        let name = if p.name.trim().is_empty() {
            let file = e.rel.rsplit('\\').next().unwrap_or(&e.rel);
            file.rsplit_once('.').map_or(file, |(stem, _)| stem).to_string()
        } else {
            p.name.trim().to_string()
        };
        out.push(InstalledSet { source: e.rel.clone(), name, vehicles, missing });
    }
    out.sort_by_cached_key(|s| (s.name.to_lowercase(), s.source.to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A consist or fragment file as XML text (read like a converted `.bin`).
    fn file(fragment: bool, name: &str, ids: &[&str]) -> String {
        let entries: String = ids
            .iter()
            .map(|id| {
                format!("<cConsistEntry><BlueprintName><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintName><Flipped>eFalse</Flipped></cConsistEntry>")
            })
            .collect();
        let (tag, title) = if fragment { ("cConsistFragmentBlueprint", format!("<Name>{name}</Name>")) } else { ("cConsistBlueprint", format!("<DisplayName><L><English>{name}</English></L></DisplayName>")) };
        format!("<cBlueprintLoader><Blueprint><{tag}><ConsistEntry>{entries}</ConsistEntry>{title}</{tag}></Blueprint></cBlueprintLoader>")
    }

    struct Install {
        assets: PathBuf,
        preload: PathBuf,
    }

    impl Install {
        fn new(tag: &str) -> Self {
            let assets = std::env::temp_dir().join(format!("ts_installed_sets_{}_{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&assets);
            let preload = assets.join("P").join("Q").join("PreLoad");
            fs::create_dir_all(&preload).unwrap();
            fs::write(assets.join("P").join("Q").join("a.bin"), "x").unwrap();
            fs::write(assets.join("P").join("Q").join("b.bin"), "x").unwrap();
            Install { assets, preload }
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.preload.join(name), text).unwrap();
        }

        fn refresh(&self, old: &ConsistCache) -> (ConsistCache, Refreshed, Vec<InstalledSet>) {
            let index = AssetIndex::scan(&self.assets).unwrap();
            let none = Path::new("no-serz");
            let (cache, report) = refresh(&self.assets, &index, std::slice::from_ref(&self.preload), none, &self.assets, old, &Progress::default());
            let sets = build(&cache, Some(&index));
            (cache, report, sets)
        }
    }

    fn ids(s: &InstalledSet) -> Vec<&str> {
        s.vehicles.iter().map(|v| v.blueprint.id.as_str()).collect()
    }

    #[test]
    fn only_changed_files_are_read_and_deleted_ones_disappear() {
        let i = Install::new("changes");
        i.write("one.bin", &file(false, "Eins", &["a.xml", "b.xml"]));
        i.write("two.bin", &file(false, "Zwei", &["a.xml", "a.xml"]));
        i.write("single.bin", &file(false, "Allein", &["a.xml"]));
        let (cache, report, sets) = i.refresh(&ConsistCache::default());
        assert_eq!((report.read, report.kept), (3, 0));
        assert_eq!(sets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Eins", "Zwei"], "a single vehicle is no train set");
        assert_eq!(sets[0].source, r"P\Q\PreLoad\one.bin", "folders spelled as on disk");

        let path = i.assets.join(CACHE_FILE);
        cache.save(&path).unwrap();
        assert_eq!(ConsistCache::load(&path), cache);

        let (_, report, _) = i.refresh(&cache);
        assert_eq!((report.read, report.kept, report.dropped), (0, 3, 0));

        i.write("one.bin", &file(false, "Eins neu", &["a.xml", "b.xml", "b.xml"]));
        fs::remove_file(i.preload.join("two.bin")).unwrap();
        let (_, report, sets) = i.refresh(&cache);
        assert_eq!((report.read, report.kept, report.dropped), (1, 1, 1));
        assert_eq!(sets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Eins neu"]);
    }

    #[test]
    fn fragments_are_resolved_anew_and_unresolved_ones_count_as_missing() {
        let i = Install::new("fragments");
        i.write("frag.bin", &file(true, "F", &["a.xml", "a.xml"]));
        i.write("one.bin", &file(false, "Eins", &["b.xml", r"PreLoad\frag.xml", "gone.xml"]));
        let (cache, _, sets) = i.refresh(&ConsistCache::default());
        assert_eq!(sets.len(), 1, "the fragment itself is not listed");
        assert_eq!(ids(&sets[0]), ["b.xml", "a.xml", "a.xml", "gone.xml"]);
        assert_eq!(sets[0].missing, 1);

        // the consist file stays as it is, its fragment changes
        i.write("frag.bin", &file(true, "F", &["b.xml", "b.xml", "b.xml"]));
        let (cache, report, sets) = i.refresh(&cache);
        assert_eq!(report.read, 1);
        assert_eq!(ids(&sets[0]), ["b.xml", "b.xml", "b.xml", "b.xml", "gone.xml"]);

        // a subfolder counts too, and a consist may be referred to like a fragment
        fs::create_dir_all(i.preload.join("Sub")).unwrap();
        i.write(r"Sub/two.bin", &file(false, "Unten", &[r"PreLoad\one.xml", "a.xml"]));
        let (cache, _, sets) = i.refresh(&cache);
        let below = sets.iter().find(|s| s.name == "Unten").unwrap();
        assert_eq!(ids(below), ["b.xml", "b.xml", "b.xml", "b.xml", "gone.xml", "a.xml"]);
        fs::remove_dir_all(i.preload.join("Sub")).unwrap();

        fs::remove_file(i.preload.join("frag.bin")).unwrap();
        let (_, _, sets) = i.refresh(&cache);
        assert_eq!(ids(&sets[0]), ["b.xml", r"PreLoad\frag.xml", "gone.xml"]);
        assert_eq!(sets[0].missing, 2, "the fragment and the vehicle");
    }
}
