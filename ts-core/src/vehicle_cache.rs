//! The installed rail vehicles of the providers the user chose, read once and kept in a file, and the replacement
//! suggestions built from them.
//!
//! Nothing is read for a provider the user did not tick. [`provider_list`] only counts the files below the
//! `RailVehicles` folders of each `Assets\<Provider>\<Product>` (loose and inside `.ap` archives) from the asset index;
//! (plus vehicle blueprints elsewhere whose header names them as such, see `AssetIndex`);
//! [`refresh`] then reads the blueprints of the chosen providers (or single products), each file once, in parallel,
//! with progress and cancel. A file already in the cache with the same size and change stamp (modification time of a
//! loose file, CRC-32 of an archive entry) is not read again; new and changed files are read, files that are gone or
//! no longer chosen are dropped. Files that turn out to be no vehicle (bogies, sounds, …) stay in the cache as such,
//! so they are not read again either. A file that could not be read is not kept, so the next refresh tries again. A
//! file is known by its path and whether it is inside an archive; the same blueprint loose and archived, or as `.xml`
//! and `.bin`, is listed once (the loose file first, then the `.bin`).
//!
//! # Vehicle class
//!
//! Worked out from the blueprint itself (checked on real blueprints of the install: electric locos BR101, diesel
//! locos BR294/BR218/Class 43, steam loco Black 5 with its tender, EMU Talent 2 (BR442/443), DMU Class 166, coaches
//! Bimz/Avmz/Mk3, freight wagon 16t mineral):
//!
//! * root element `cTenderBlueprint` → tender;
//! * root element `cEngineBlueprint`: `EngineType` (inside `cEngineComponentBlueprint`) is `Electric`, `Diesel` or
//!   `Steam`. An engine that also carries passengers – its `CargoDef` lists `cPassengerDoorwayDef` entries – is a
//!   multiple unit: EMU with `Electric`, DMU with `Diesel` (both driving and intermediate cars of the sets above are
//!   engine blueprints with doorways). Without doorways it is a loco of its `EngineType`, unless its folder also
//!   holds multiple-unit cars: then it is a car of that unit (e.g. the ICE 3 restaurant car, an engine blueprint
//!   without doorways next to the EMU cars). A driving trailer whose path names it as such (Steuerwagen, DVT, cab
//!   car) counts as a passenger coach, but only when none of its bogies is powered (`Powered` of the bogie
//!   blueprints; the ICE-TD cab car has a powered bogie and is a DMU car). Any other engine type → other; no
//!   `EngineType` → unknown;
//! * root element `cWagonBlueprint`: with `cPassengerDoorwayDef` a passenger coach; without, a passenger coach when
//!   its path says so (Passenger, restaurant, …: luggage vans and restaurant cars), otherwise a freight wagon (bulk,
//!   container or no cargo at all, e.g. brake vans);
//! * root element `cReskinBlueprint`: the class of the vehicle it reskins (`ReskinAssetBpId`).
//!
//! For a vehicle that is not installed only its blueprint path is known: [`guess_class`] looks for words such as
//! E-Lok/Electric, Diesel, Dampf/Steam, EMU/ET/Elektrotriebzug, DMU/DEMU/Triebwagen, Coach/Personenwagen,
//! Freight/Hopper/Kesselwagen and for German (`BR 1xx` …) and British (`Class 66` …) numbering.
//!
//! # File
//!
//! UTF-8 text, tab separated, next to the program (the caller picks the path):
//!
//! ```text
//! TS-VEHICLE-CACHE	2
//! S	<Provider> or <Provider>\<Product>          (one line per chosen entry)
//! F	<file>	<archive 0/1>	<size>	<stamp>	<kind>	<class>	<reskin of>	<name>
//! ```
//!
//! `<file>` is relative to `Assets`; kind `-` marks a file that is no vehicle. Of a version-1 file only the chosen
//! entries are taken over (its vehicles are read again: the classes are worked out better now); a file of another
//! version is ignored.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::assets::{normalize, AssetIndex, Location};
use crate::route::BlueprintRef;
use crate::scenario_consists::VehicleKind;

const MAGIC: &str = "TS-VEHICLE-CACHE";
const VERSION: u32 = 2;

/// What kind of rail vehicle, finer than engine/wagon/tender.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum VehicleClass {
    ElectricLoco,
    DieselLoco,
    SteamLoco,
    /// Electric multiple unit (driving or intermediate car).
    Emu,
    /// Diesel multiple unit (driving or intermediate car).
    Dmu,
    PassengerCoach,
    FreightWagon,
    Tender,
    /// A rail vehicle of none of the classes above.
    Other,
    /// Could not be worked out.
    #[default]
    Unknown,
}

impl VehicleClass {
    pub const ALL: [VehicleClass; 10] = [
        VehicleClass::ElectricLoco,
        VehicleClass::DieselLoco,
        VehicleClass::SteamLoco,
        VehicleClass::Emu,
        VehicleClass::Dmu,
        VehicleClass::PassengerCoach,
        VehicleClass::FreightWagon,
        VehicleClass::Tender,
        VehicleClass::Other,
        VehicleClass::Unknown,
    ];

    fn code(self) -> &'static str {
        match self {
            VehicleClass::ElectricLoco => "E",
            VehicleClass::DieselLoco => "D",
            VehicleClass::SteamLoco => "S",
            VehicleClass::Emu => "EMU",
            VehicleClass::Dmu => "DMU",
            VehicleClass::PassengerCoach => "P",
            VehicleClass::FreightWagon => "G",
            VehicleClass::Tender => "T",
            VehicleClass::Other => "O",
            VehicleClass::Unknown => "?",
        }
    }

    fn from_code(c: &str) -> Self {
        Self::ALL.into_iter().find(|k| k.code() == c).unwrap_or_default()
    }

    /// The kind of component a vehicle of this class has in a scenario, `Unknown` for other/unknown.
    pub fn kind(self) -> VehicleKind {
        match self {
            VehicleClass::ElectricLoco | VehicleClass::DieselLoco | VehicleClass::SteamLoco | VehicleClass::Emu | VehicleClass::Dmu => VehicleKind::Engine,
            VehicleClass::PassengerCoach | VehicleClass::FreightWagon => VehicleKind::Wagon,
            VehicleClass::Tender => VehicleKind::Tender,
            VehicleClass::Other | VehicleClass::Unknown => VehicleKind::Unknown,
        }
    }
}

fn kind_code(k: VehicleKind) -> &'static str {
    match k {
        VehicleKind::Engine => "E",
        VehicleKind::Wagon => "W",
        VehicleKind::Tender => "T",
        VehicleKind::Unknown => "?",
    }
}

fn kind_from_code(c: &str) -> VehicleKind {
    match c {
        "E" => VehicleKind::Engine,
        "W" => VehicleKind::Wagon,
        "T" => VehicleKind::Tender,
        _ => VehicleKind::Unknown,
    }
}

/// One installed rail vehicle of the cache.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedVehicle {
    /// With the `.xml` id the scenarios use, in the spelling found on disk.
    pub blueprint: BlueprintRef,
    /// Display name (English, else the first one given; may be empty).
    pub name: String,
    pub kind: VehicleKind,
    pub class: VehicleClass,
    /// Set for a reskin: the vehicle it reskins.
    pub reskin_of: Option<BlueprintRef>,
    /// Only inside an `.ap` archive.
    pub in_archive: bool,
}

/// One cached file: its key data and what it is (`None` = no vehicle).
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    file: String,
    in_archive: bool,
    size: u64,
    stamp: u64,
    vehicle: Option<CachedVehicle>,
}

/// The cache: the chosen providers/products and the files read for them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VehicleCache {
    /// Chosen entries: `Provider` (all its products) or `Provider\Product`, in the spelling of the folders.
    pub selection: Vec<String>,
    entries: Vec<Entry>,
    /// The vehicles (index into `entries`), sorted by path.
    vehicles: Vec<usize>,
    /// Normalised blueprint path (`.xml` id) → index into `vehicles`.
    by_path: HashMap<String, usize>,
    /// Normalised `Provider\Product\folder` of the id → indices into `vehicles`.
    by_dir: HashMap<String, Vec<usize>>,
}

/// `Provider\Product\folder of the id`, normalised (the folder the blueprint file lies in).
fn dir_key(bp: &BlueprintRef) -> String {
    let p = normalize(&bp.path());
    p.rsplit_once('\\').map(|(d, _)| d.to_string()).unwrap_or_default()
}

/// Turns a `RailVehicles` file path into the blueprint the scenarios name (`.bin` → `.xml`).
fn blueprint_of(file: &str) -> Option<BlueprintRef> {
    let mut it = file.splitn(3, '\\');
    let (p, q, id) = (it.next()?, it.next()?, it.next()?);
    let id = if id.to_ascii_lowercase().ends_with(".bin") { format!("{}.xml", &id[..id.len() - 4]) } else { id.to_string() };
    Some(BlueprintRef { provider: p.into(), product: q.into(), id })
}

fn esc(t: &str) -> String {
    t.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "")
}

fn unesc(t: &str) -> String {
    let mut o = String::with_capacity(t.len());
    let mut it = t.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => o.push('\t'),
                Some('n') => o.push('\n'),
                Some(x) => o.push(x),
                None => {}
            }
        } else {
            o.push(c);
        }
    }
    o
}

/// Whether `selection` covers the file `rel` (`Provider\Product\…`), any case.
fn selected(selection: &[String], rel: &str) -> bool {
    let r = normalize(rel);
    selection.iter().any(|s| {
        let s = normalize(s);
        let s = s.trim_end_matches('\\');
        !s.is_empty() && r.starts_with(s) && r.as_bytes().get(s.len()) == Some(&b'\\')
    })
}

impl VehicleCache {
    fn rebuild(&mut self) {
        self.entries.sort_by_cached_key(|e| (e.file.to_lowercase(), e.in_archive));
        // one row per blueprint: the loose file before an archived one, the compiled `.bin` before an `.xml`
        let mut best: HashMap<String, usize> = HashMap::new();
        for (i, e) in self.entries.iter().enumerate() {
            let Some(v) = &e.vehicle else { continue };
            let rank = |e: &Entry| (e.in_archive, !e.file.to_ascii_lowercase().ends_with(".bin"));
            let slot = best.entry(normalize(&v.blueprint.path())).or_insert(i);
            if rank(e) < rank(&self.entries[*slot]) {
                *slot = i;
            }
        }
        let mut chosen: Vec<usize> = best.into_values().collect();
        chosen.sort_by_cached_key(|&i| (normalize(&self.entries[i].vehicle.as_ref().map(|v| v.blueprint.path()).unwrap_or_default()), i));
        self.vehicles = chosen;
        self.by_path = self.vehicles.iter().enumerate().filter_map(|(n, &i)| Some((normalize(&self.entries[i].vehicle.as_ref()?.blueprint.path()), n))).collect();
        self.by_dir = HashMap::new();
        for (n, &i) in self.vehicles.iter().enumerate() {
            if let Some(v) = &self.entries[i].vehicle {
                self.by_dir.entry(dir_key(&v.blueprint)).or_default().push(n);
            }
        }
    }

    /// The class most cached vehicles of the folder of `bp` (`Provider\Product\folder`) have, `bp` itself left out;
    /// `None` when there are none of a known class or no class is ahead of the others.
    pub fn folder_class(&self, bp: &BlueprintRef) -> Option<VehicleClass> {
        let own = normalize(&bp.path());
        let mut count: HashMap<VehicleClass, usize> = HashMap::new();
        for &n in self.by_dir.get(&dir_key(bp))? {
            let v = self.vehicle(n);
            if v.class != VehicleClass::Unknown && normalize(&v.blueprint.path()) != own {
                *count.entry(v.class).or_default() += 1;
            }
        }
        let mut list: Vec<(VehicleClass, usize)> = count.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        match list.as_slice() {
            [] => None,
            [(c, _)] => Some(*c),
            [(c, a), (_, b), ..] => (a > b).then_some(*c),
        }
    }

    /// The cached vehicles, sorted by path.
    pub fn vehicles(&self) -> impl ExactSizeIterator<Item = &CachedVehicle> + Clone {
        self.vehicles.iter().map(|&i| self.entries[i].vehicle.as_ref().expect("only vehicle entries are listed"))
    }

    /// The vehicle at position `n` of [`VehicleCache::vehicles`].
    pub fn vehicle(&self, n: usize) -> &CachedVehicle {
        self.entries[self.vehicles[n]].vehicle.as_ref().expect("only vehicle entries are listed")
    }

    pub fn len(&self) -> usize {
        self.vehicles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vehicles.is_empty()
    }

    /// The cached vehicle with this blueprint (case and slashes ignored).
    pub fn find(&self, bp: &BlueprintRef) -> Option<&CachedVehicle> {
        self.by_path.get(&normalize(&bp.path())).map(|&n| self.vehicle(n))
    }

    /// The providers that have at least one cached vehicle, sorted (any case), with their vehicle count.
    pub fn providers(&self) -> Vec<(String, usize)> {
        let mut m: HashMap<String, (String, usize)> = HashMap::new();
        for v in self.vehicles() {
            m.entry(v.blueprint.provider.to_lowercase()).or_insert_with(|| (v.blueprint.provider.clone(), 0)).1 += 1;
        }
        let mut out: Vec<(String, usize)> = m.into_values().collect();
        out.sort_by_cached_key(|(p, _)| p.to_lowercase());
        out
    }

    /// Whether the chosen entries cover `entry` (`Provider` or `Provider\Product`, any case), so its vehicles are read.
    pub fn covers(&self, entry: &str) -> bool {
        selected(&self.selection, &format!("{}\\x", entry.trim_end_matches(['\\', '/'])))
    }

    /// The same cache with only the vehicles of `selection` (`Provider` or `Provider\Product`, any case), which becomes
    /// its `selection`: the part of the cache that is offered. Not meant to be saved.
    pub fn restricted(&self, selection: &[String]) -> VehicleCache {
        let entries = self.entries.iter().filter(|e| selected(selection, &e.file)).cloned().collect();
        let mut c = VehicleCache { selection: selection.to_vec(), entries, ..Default::default() };
        c.rebuild();
        c
    }

    /// The cache file text.
    pub fn to_text(&self) -> String {
        let mut s = format!("{MAGIC}\t{VERSION}\n");
        for sel in &self.selection {
            s.push_str(&format!("S\t{}\n", esc(sel)));
        }
        for e in &self.entries {
            let (kind, class, reskin, name) = match &e.vehicle {
                Some(v) => (kind_code(v.kind), v.class.code(), v.reskin_of.as_ref().map(|b| b.path()).unwrap_or_default(), v.name.clone()),
                None => ("-", "-", String::new(), String::new()),
            };
            s.push_str(&format!("F\t{}\t{}\t{}\t{}\t{kind}\t{class}\t{}\t{}\n", esc(&e.file), u8::from(e.in_archive), e.size, e.stamp, esc(&reskin), esc(&name)));
        }
        s
    }

    /// Reads a cache file text; another version or a broken header gives an empty cache, broken lines are skipped.
    pub fn from_text(text: &str) -> Self {
        let mut c = VehicleCache::default();
        let mut lines = text.lines();
        let head = lines.next().map(|h| h.trim_start_matches('\u{feff}')).unwrap_or("");
        let selection_only = head == format!("{MAGIC}\t1");
        if head != format!("{MAGIC}\t{VERSION}") && !selection_only {
            return c;
        }
        for line in lines {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["S", sel] => c.selection.push(unesc(sel)),
                _ if selection_only => {}
                ["F", file, ar, size, stamp, kind, class, reskin, name] => {
                    let file = unesc(file);
                    let (Ok(size), Ok(stamp)) = (size.parse(), stamp.parse()) else { continue };
                    let vehicle = if *kind == "-" {
                        None
                    } else {
                        let Some(blueprint) = blueprint_of(&file) else { continue };
                        let reskin = unesc(reskin);
                        Some(CachedVehicle { blueprint, name: unesc(name), kind: kind_from_code(kind), class: VehicleClass::from_code(class), reskin_of: crate::swap_rules::parse_path(&reskin), in_archive: *ar == "1" })
                    };
                    c.entries.push(Entry { file, in_archive: *ar == "1", size, stamp, vehicle });
                }
                _ => {}
            }
        }
        c.rebuild();
        c
    }

    /// Reads the cache file; a missing or unreadable file is an empty cache.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).map(|b| Self::from_text(&String::from_utf8_lossy(&b))).unwrap_or_default()
    }

    /// Writes the cache file (through a temporary file next to it).
    pub fn save(&self, path: &Path) -> crate::Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// One provider of the install that has vehicle files, with its products.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderEntry {
    pub provider: String,
    /// Products with their number of files.
    pub products: Vec<(String, usize)>,
}

impl ProviderEntry {
    pub fn files(&self) -> usize {
        self.products.iter().map(|(_, n)| n).sum()
    }
}

/// The providers with files below a `RailVehicles` folder, from the asset index only (no file is read).
pub fn provider_list(index: &AssetIndex) -> Vec<ProviderEntry> {
    let mut out: Vec<ProviderEntry> = Vec::new();
    for (p, q, n) in index.vehicle_products() {
        match out.last_mut() {
            Some(last) if last.provider.eq_ignore_ascii_case(&p) => last.products.push((q, n)),
            _ => out.push(ProviderEntry { provider: p, products: vec![(q, n)] }),
        }
    }
    out
}

/// Progress of [`refresh`], shared with the caller.
#[derive(Debug, Default)]
pub struct Progress {
    /// Files to read.
    pub total: AtomicUsize,
    /// Files read so far.
    pub done: AtomicUsize,
    /// Set by the caller to stop early.
    pub cancel: AtomicBool,
}

/// What [`refresh`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefreshReport {
    /// Files read now.
    pub read: usize,
    /// Files taken over unchanged.
    pub kept: usize,
    /// Cached files dropped (gone or no longer chosen).
    pub dropped: usize,
    /// Stopped by the caller; the files not read yet are read next time (their old entries, if any, stay until then).
    pub cancelled: bool,
    /// Files that could not be read (not kept, tried again next time).
    pub failed: usize,
}

/// The paths a refresh needs: the `Assets` folder, `serz64.exe` (fallback for files the built-in reader cannot
/// read) and a work folder for that fallback.
pub struct Paths<'a> {
    pub assets: &'a Path,
    pub serz: &'a Path,
    pub work: &'a Path,
}

/// A work folder of its own for one refresh (removed again at its end), so parallel reads never share files.
fn private_work(base: &Path) -> std::path::PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    base.join(format!("refresh-{}-{}-{t}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

/// Brings `old` up to date for `selection` (see the module text). With `force` every file is read again.
pub fn refresh(index: &AssetIndex, paths: &Paths, old: &VehicleCache, selection: Vec<String>, force: bool, progress: &Progress) -> (VehicleCache, RefreshReport) {
    let stamps = index.vehicle_file_stamps(|rel| selected(&selection, rel));
    let key = |file: &str, archived: bool| (normalize(file), archived);
    let previous: HashMap<(String, bool), &Entry> = old.entries.iter().map(|e| (key(&e.file, e.in_archive), e)).collect();
    let mut entries: Vec<Entry> = Vec::new();
    let mut todo: HashMap<(String, bool), (u64, u64)> = HashMap::new();
    for s in &stamps {
        let k = key(&s.rel, s.in_archive);
        match previous.get(&k) {
            Some(e) if !force && e.size == s.size && e.stamp == s.stamp => entries.push((*e).clone()),
            _ => {
                todo.insert(k, (s.size, s.stamp));
            }
        }
    }
    let mut report = RefreshReport { kept: entries.len(), ..Default::default() };
    progress.total.store(todo.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let want: HashSet<(String, bool)> = todo.keys().cloned().collect();
    let work = private_work(paths.work);
    let own = Paths { assets: paths.assets, serz: paths.serz, work: &work };
    let counter = AtomicUsize::new(0);
    let read = index.read_vehicle_files(&want, &progress.cancel, |rel, in_archive, bytes| {
        let n = counter.fetch_add(1, Ordering::Relaxed);
        let vehicle = read_vehicle(rel, in_archive, &bytes, &own, Some(index), n);
        progress.done.fetch_add(1, Ordering::Relaxed);
        (rel.to_string(), in_archive, vehicle)
    });
    for (rel, in_archive, result) in read {
        let k = key(&rel, in_archive);
        let Some((size, stamp)) = todo.remove(&k) else { continue };
        let vehicle = match result {
            ReadResult::Vehicle(v) => Some(v),
            ReadResult::NotAVehicle => None,
            ReadResult::Failed => {
                // not cached: the old entry (if any) stays with its old stamp, so the file is read again next time
                report.failed += 1;
                todo.insert(k, (size, stamp));
                continue;
            }
        };
        report.read += 1;
        entries.push(Entry { file: rel, in_archive, size, stamp, vehicle });
    }
    report.cancelled = progress.cancel.load(Ordering::Relaxed);
    // files not read now (cancelled or failed): keep what the cache knew about them
    for k in todo.keys() {
        if let Some(e) = previous.get(k) {
            entries.push((*e).clone());
        }
    }
    let now: HashSet<(String, bool)> = entries.iter().map(|e| key(&e.file, e.in_archive)).collect();
    report.dropped = old.entries.iter().filter(|e| !now.contains(&key(&e.file, e.in_archive))).count();
    let mut cache = VehicleCache { selection, entries, ..Default::default() };
    resolve_reskins(&mut cache, index, &own, &progress.cancel);
    join_units(&mut cache);
    cache.rebuild();
    let _ = std::fs::remove_dir_all(&work);
    (cache, report)
}

/// An engine without doorways (a loco by its blueprint) in a folder that also holds multiple-unit cars is a car of
/// that unit: EMU for an electric, DMU for a diesel one (e.g. a restaurant car with its own engine part).
fn join_units(cache: &mut VehicleCache) {
    let mut units: HashSet<(String, VehicleClass)> = HashSet::new();
    for v in cache.entries.iter().filter_map(|e| e.vehicle.as_ref()) {
        if matches!(v.class, VehicleClass::Emu | VehicleClass::Dmu) {
            units.insert((dir_key(&v.blueprint), v.class));
        }
    }
    for v in cache.entries.iter_mut().filter_map(|e| e.vehicle.as_mut()) {
        let unit = match v.class {
            VehicleClass::ElectricLoco => VehicleClass::Emu,
            VehicleClass::DieselLoco => VehicleClass::Dmu,
            _ => continue,
        };
        if units.contains(&(dir_key(&v.blueprint), unit)) {
            v.class = unit;
        }
    }
}

/// Gives every reskin of unknown class the kind and class of the vehicle it reskins: from the cache, else read from
/// the install (not any more once `cancel` is set).
fn resolve_reskins(cache: &mut VehicleCache, index: &AssetIndex, paths: &Paths, cancel: &AtomicBool) {
    let known: HashMap<String, (VehicleKind, VehicleClass, String)> = cache
        .entries
        .iter()
        .filter_map(|e| e.vehicle.as_ref())
        .filter(|v| v.reskin_of.is_none())
        .map(|v| (normalize(&v.blueprint.path()), (v.kind, v.class, v.name.clone())))
        .collect();
    let mut read: HashMap<String, Option<(VehicleKind, VehicleClass, String)>> = HashMap::new();
    for e in &mut cache.entries {
        let Some(v) = e.vehicle.as_mut() else { continue };
        let Some(base) = v.reskin_of.clone() else { continue };
        if v.class != VehicleClass::Unknown {
            continue;
        }
        let key = normalize(&base.path());
        let found = known.get(&key).cloned().or_else(|| {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            read.entry(key)
                .or_insert_with(|| {
                    let (rel, ar, bytes) = read_one(index, &base)?;
                    let ReadResult::Vehicle(b) = read_vehicle(&rel, ar, &bytes, paths, Some(index), 0) else { return None };
                    (b.reskin_of.is_none()).then_some((b.kind, b.class, b.name))
                })
                .clone()
        });
        if let Some((kind, class, name)) = found {
            v.kind = kind;
            v.class = class;
            if v.name.is_empty() {
                v.name = name;
            }
        }
    }
}

/// The bytes of an installed blueprint (loose or from its archive), with its relative path.
pub(crate) fn read_one(index: &AssetIndex, bp: &BlueprintRef) -> Option<(String, bool, Vec<u8>)> {
    for p in crate::compiled_alternatives(&bp.path()).into_iter().rev() {
        match index.locate(&p) {
            Some(Location::Loose(f)) => return Some((p.clone(), false, std::fs::read(f).ok()?)),
            Some(Location::Archive { ap, entry }) => {
                let mut zip = zip::ZipArchive::new(std::fs::File::open(ap).ok()?).ok()?;
                for i in 0..zip.len() {
                    let Ok(mut e) = zip.by_index(i) else { continue };
                    if e.name().is_ok_and(|n| normalize(&n) == entry) {
                        let mut buf = Vec::new();
                        std::io::Read::read_to_end(&mut e, &mut buf).ok()?;
                        return Some((p.clone(), true, buf));
                    }
                }
            }
            None => {}
        }
    }
    None
}

/// The converted XML of a blueprint file: an `.xml` as it is, a `.bin` through the built-in reader, else through
/// `serz64` (copied into the work folder first; `n` keeps parallel copies apart).
fn blueprint_text(bytes: &[u8], paths: &Paths, n: usize) -> Option<String> {
    if !bytes.starts_with(b"SERZ") {
        return Some(String::from_utf8_lossy(bytes).into_owned());
    }
    if let Ok(x) = crate::serz_read::to_xml(bytes) {
        return Some(x);
    }
    let dir = paths.work.join(format!("bp{n}"));
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join("blueprint.bin");
    std::fs::write(&file, bytes).ok()?;
    let x = crate::editor::open_document(&file, paths.serz, &dir).ok();
    let _ = std::fs::remove_dir_all(&dir);
    x
}

/// What reading a blueprint file gave.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadResult {
    Vehicle(CachedVehicle),
    /// A readable file that is no rail vehicle (bogie, sound, …).
    NotAVehicle,
    /// The file looks like a vehicle but could not be read or converted.
    Failed,
}

/// Whether any bogie the blueprint uses is powered (`Powered` of the bogie blueprints, read from the install): `None`
/// when no bogie could be read.
fn powered_bogies(xml: &str, own: &BlueprintRef, index: &AssetIndex, paths: &Paths, n: usize) -> Option<bool> {
    let refs = crate::route::extract_blueprints(xml).ok()?;
    let mut any = None;
    for r in refs.into_iter().take(64) {
        let r = BlueprintRef {
            provider: if r.provider.is_empty() { own.provider.clone() } else { r.provider },
            product: if r.product.is_empty() { own.product.clone() } else { r.product },
            id: r.id,
        };
        let Some((_, _, bytes)) = read_one(index, &r) else { continue };
        if !bytes[..bytes.len().min(1024)].windows(15).any(|w| w == b"cBogeyBlueprint") {
            continue;
        }
        // its own work sub-folder name: `n` is unique among the parallel reads
        let Some(x) = blueprint_text(&bytes, paths, n | (1 << 40)) else { continue };
        let on = first_text(&x, "Powered").is_some_and(|t| t.eq_ignore_ascii_case("etrue") || t == "1");
        any = Some(any.unwrap_or(false) || on);
        if on {
            break;
        }
    }
    any
}

/// What a blueprint file is. With `index`, the bogies of a possible driving trailer are looked at (see the module
/// text).
fn read_vehicle(rel: &str, in_archive: bool, bytes: &[u8], paths: &Paths, index: Option<&AssetIndex>, n: usize) -> ReadResult {
    // the root element sits at the very start: a cheap test before converting
    if !crate::assets::is_vehicle_head(bytes) {
        return if bytes.is_empty() { ReadResult::Failed } else { ReadResult::NotAVehicle };
    }
    let Some(blueprint) = blueprint_of(rel) else { return ReadResult::NotAVehicle };
    let Some(xml) = blueprint_text(bytes, paths, n) else { return ReadResult::Failed };
    let info = crate::swap_fixup::parse_blueprint_info(&xml);
    let class = if info.reskin_of.is_some() {
        VehicleClass::Unknown
    } else {
        let powered = |x: &str| index.and_then(|i| powered_bogies(x, &blueprint, i, paths, n));
        classify_with(&xml, &blueprint, &powered)
    };
    ReadResult::Vehicle(CachedVehicle {
        kind: info.kind.unwrap_or(if class == VehicleClass::Unknown { VehicleKind::Unknown } else { class.kind() }),
        name: info.name().unwrap_or_default(),
        class,
        reskin_of: info.reskin_of,
        in_archive,
        blueprint,
    })
}

/// At most the first `n` bytes of `s`, cut at a character boundary.
fn prefix(s: &str, n: usize) -> &str {
    let mut n = n.min(s.len());
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

/// Text of the first `<tag ...>text</tag>`.
fn first_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let mut at = 0;
    while let Some(i) = xml[at..].find(&open) {
        let s = at + i + open.len();
        at = s;
        if !matches!(xml.as_bytes().get(s), Some(b' ' | b'>')) {
            continue;
        }
        let gt = xml[s..].find('>')? + s + 1;
        let end = xml[gt..].find('<')? + gt;
        return Some(xml[gt..end].trim());
    }
    None
}

/// Whether the path names a driving trailer: words like Steuerwagen, DVT, cab car, or a German coach code with the
/// cab-car letters (`…zf`, `…zfa`, `…zkfa` after a class letter, e.g. `Bnrdzf`, `DABpbzkfa`).
fn is_cab_car(bp: &BlueprintRef) -> bool {
    let s = bp.path().to_lowercase();
    let code = |w: &str| {
        w.starts_with(['a', 'b', 'd']) && w.len() >= 5 && w.chars().all(|c| c.is_ascii_lowercase()) && ["zf", "zfa", "zkf", "zkfa"].iter().any(|e| w.ends_with(e))
    };
    ["steuerwagen", "cab car", "cabcar", "driving trailer", "drivingtrailer"].iter().any(|w| s.contains(w)) || words(&s).iter().any(|w| w == "dvt" || code(w))
}

/// Whether the path says passenger stock (for a wagon without doorways: luggage vans, restaurant cars).
fn passenger_hint(bp: &BlueprintRef) -> bool {
    let id = bp.id.to_lowercase();
    ["passenger", "personenwagen", "reisezugwagen", "restaurant", "speisewagen", "buffet", "dining", "coach", "carriage", "sleeper", "schlafwagen", "liegewagen"]
        .iter()
        .any(|w| id.contains(w))
}

/// The class of a vehicle blueprint from its converted XML (see the module text). A reskin gives `Unknown` (its
/// class is that of the vehicle it reskins). The bogies are not looked at (see [`classify_with`]).
pub fn classify(xml: &str, bp: &BlueprintRef) -> VehicleClass {
    classify_with(xml, bp, &|_| None)
}

/// [`classify`], with `powered` telling whether any bogie of the blueprint is powered (`None`: not known). A driving
/// trailer by its path counts as a coach only when it is not known to have a powered bogie.
pub fn classify_with(xml: &str, bp: &BlueprintRef, powered: &dyn Fn(&str) -> Option<bool>) -> VehicleClass {
    let head = prefix(xml, 4096);
    let passengers = || {
        let cargo = xml.find("<CargoDef").map(|i| &xml[i..]).unwrap_or("");
        let end = cargo.find("</CargoDef>").unwrap_or(cargo.len());
        cargo[..end].contains("<cPassengerDoorwayDef")
    };
    if head.contains("<cReskinBlueprint") {
        VehicleClass::Unknown
    } else if head.contains("<cTenderBlueprint") {
        VehicleClass::Tender
    } else if head.contains("<cEngineBlueprint") {
        let ty = first_text(xml, "EngineType").map(str::to_ascii_lowercase);
        let mu = passengers();
        if mu && is_cab_car(bp) && powered(xml) != Some(true) {
            return VehicleClass::PassengerCoach;
        }
        match (ty.as_deref(), mu) {
            (Some("electric"), true) => VehicleClass::Emu,
            (Some("diesel"), true) => VehicleClass::Dmu,
            (Some("electric"), false) => VehicleClass::ElectricLoco,
            (Some("diesel"), false) => VehicleClass::DieselLoco,
            (Some("steam"), false) => VehicleClass::SteamLoco,
            (Some(_), _) => VehicleClass::Other,
            (None, _) => VehicleClass::Unknown,
        }
    } else if head.contains("<cWagonBlueprint") {
        if passengers() || passenger_hint(bp) {
            VehicleClass::PassengerCoach
        } else {
            VehicleClass::FreightWagon
        }
    } else {
        VehicleClass::Unknown
    }
}

/// Lower-case words of a path, letters and digits apart (`BR185` → `br`, `185`).
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut digit = false;
    for ch in s.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if !cur.is_empty() && ch.is_ascii_digit() != digit {
                out.push(std::mem::take(&mut cur));
            }
            digit = ch.is_ascii_digit();
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A guess of the class from the blueprint path alone (for vehicles that are not installed); `Unknown` when the
/// path says nothing clear.
pub fn guess_class(bp: &BlueprintRef) -> VehicleClass {
    let path = format!("{}\\{}\\{}", bp.provider, bp.product, bp.id).to_lowercase();
    let id = bp.id.to_lowercase();
    let w = words(&path);
    let idw = words(&id);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(&x.as_str()));
    let id_has = |list: &[&str]| idw.iter().any(|x| list.contains(&x.as_str()));
    let sub = |list: &[&str]| list.iter().any(|x| path.contains(x));
    let id_sub = |list: &[&str]| list.iter().any(|x| id.contains(x));
    // a 2–3 digit number right after one of `names` (`BR 185`, `Class66`); one digit is a livery or wagon number
    // (`OLD BR 2`, `7plank_BR2`)
    let number_after = |names: &[&str]| -> Option<u32> {
        w.windows(2)
            .find(|p| names.contains(&p[0].as_str()) && (2..=3).contains(&p[1].len()) && p[1].chars().all(|c| c.is_ascii_digit()))
            .and_then(|p| p[1].parse().ok())
    };
    let diesel = sub(&["diesel"]) || has(&["dlok"]);
    let electric = has(&["elok", "electric", "elektro", "elektrisch"]) || (has(&["e"]) && has(&["lok"]));
    // explicit words first
    if has(&["tender"]) {
        return VehicleClass::Tender;
    }
    if is_cab_car(bp) {
        return VehicleClass::PassengerCoach;
    }
    if has(&["emu", "et"]) || sub(&["elektrotriebzug", "elektrotriebwagen"]) {
        return VehicleClass::Emu;
    }
    if has(&["dmu", "demu", "dmmu", "dmos", "dmsl", "dmbs", "dmocl", "vt", "railbus"]) || sub(&["dieseltriebzug", "dieseltriebwagen", "triebwagen", "schienenbus"]) {
        return VehicleClass::Dmu;
    }
    // the traction folder decides what kind of unit a commuter train is (a diesel set in an `S-Bahn` livery)
    if sub(&["triebzug", "s-bahn", "sbahn"]) {
        return if diesel { VehicleClass::Dmu } else { VehicleClass::Emu };
    }
    // coaches and wagons by their own words (in the id, not the product name: `BR86Pack01\Freight\…`); British
    // coach codes (`Mk3`, `TSO`, `TRFB` …) and passenger cars of fixed sets (`CafeCar`)
    let mk = idw.windows(2).any(|p| p[0] == "mk" && matches!(p[1].as_str(), "1" | "2" | "3" | "4" | "5"));
    if mk || (id_has(&["tso", "tfo", "tgs", "trfb", "trsb", "tsd", "bso", "bfo", "bfk", "bck", "rfb", "rmb", "fo", "so"]) && !id_has(&["dmso", "dmos"])) {
        return VehicleClass::PassengerCoach;
    }
    if id_sub(&["coach", "passenger", "personenwagen", "reisezugwagen", "carriage", "silberling", "restaurant", "speisewagen", "buffet", "cafecar", "businesscar", "firstcar", "diningcar", "sleeper", "schlafwagen", "liegewagen"]) {
        return VehicleClass::PassengerCoach;
    }
    if id_sub(&["freight", "hopper", "boxcar", "tanker", "gondola", "kesselwagen", "gueterwagen", "güterwagen", "container", "flatcar", "mineral", "plank", "brakevan"]) {
        return VehicleClass::FreightWagon;
    }
    // cars of a fixed electric or diesel set
    if id_has(&["trailer", "driving", "motorcar", "mittelwagen", "endwagen"]) && (electric || diesel) {
        return if diesel { VehicleClass::Dmu } else { VehicleClass::Emu };
    }
    // steam has no multiple units: before the numbering (British steam classes like "Class 4MT")
    if sub(&["dampf", "steam"]) {
        return VehicleClass::SteamLoco;
    }
    // German numbering: BR 1xx electric, 2xx/3xx diesel, 4xx EMU, 6xx/7xx DMU, two digits steam
    if let Some(n) = number_after(&["br", "baureihe"]) {
        match n {
            10..=99 => return VehicleClass::SteamLoco,
            100..=199 => return VehicleClass::ElectricLoco,
            200..=399 => return VehicleClass::DieselLoco,
            400..=499 => return VehicleClass::Emu,
            600..=799 => return VehicleClass::Dmu,
            _ => {}
        }
    }
    // British numbering: Class 1–79 diesel, 80–99 electric, 100–299 DMU, 300–599 and 800–899 EMU
    if let Some(n) = number_after(&["class"]) {
        match n {
            10..=79 => return VehicleClass::DieselLoco,
            80..=99 => return VehicleClass::ElectricLoco,
            100..=299 => return VehicleClass::Dmu,
            300..=599 | 800..=899 => return VehicleClass::Emu,
            _ => {}
        }
    }
    if electric {
        return VehicleClass::ElectricLoco;
    }
    if diesel {
        return VehicleClass::DieselLoco;
    }
    // `ICR` (InterCity-Rijtuigen) and `rijtuig` are Dutch for passenger coaches
    if sub(&["coach", "passenger", "personenwagen", "reisezugwagen", "carriage", "silberling"]) || has(&["icr", "rijtuig", "rijtuigen"]) {
        return VehicleClass::PassengerCoach;
    }
    if sub(&["freight", "hopper", "boxcar", "tanker", "gondola", "kesselwagen", "gueterwagen", "güterwagen", "container", "flatcar", "mineral"]) || has(&["tank", "flat"]) {
        return VehicleClass::FreightWagon;
    }
    // a bare `wagons` / `Wagen` folder holds coaches as often as freight wagons: no class, only the kind is known
    if has(&["wagon", "wagons", "wagen"]) {
        return VehicleClass::Unknown;
    }
    if has(&["loco", "lok", "locomotive", "engine"]) {
        return VehicleClass::Other;
    }
    VehicleClass::Unknown
}

/// What the suggestions should match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Same class.
    Class(VehicleClass),
    /// Only the kind is known (engine, wagon, tender).
    Kind(VehicleKind),
    /// Nothing known: every vehicle is offered alike.
    Any,
}

impl Want {
    /// Whether `v` is a logical replacement.
    pub fn fits(self, v: &CachedVehicle) -> bool {
        match self {
            Want::Class(c) => v.class == c || (v.class == VehicleClass::Unknown && v.kind == c.kind() && c.kind() != VehicleKind::Unknown),
            Want::Kind(k) => v.kind == k,
            Want::Any => true,
        }
    }

    /// The kind of vehicle wanted, if known.
    pub fn kind(self) -> VehicleKind {
        match self {
            Want::Class(c) => c.kind(),
            Want::Kind(k) => k,
            Want::Any => VehicleKind::Unknown,
        }
    }
}

/// Where the class that [`want_for`] wants comes from: how sure a suggestion of that class is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClassSource {
    /// Read from the blueprint (of the cache or the install).
    Blueprint,
    /// Guessed from the folder neighbours in the cache or from the path.
    Guessed,
    /// No class: only the kind (engine, wagon, tender) or nothing is known.
    KindOnly,
}

/// How sure a suggestion is, shown as one to three dots: ●●● the class was read from the blueprint (or the vehicle was
/// chosen for this one before), ●●○ the class was guessed from the path, ●○○ only the kind fits or nothing is known.
/// Only ●●● and ●●○ are ever entered automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Certainty {
    Low = 1,
    Medium = 2,
    High = 3,
}

/// What to suggest for the vehicle `bp` that has component kind `kind` in the scenario: its class from the cache,
/// else (installed, provider not cached) read from its blueprint, else guessed from its path. A class that does not
/// fit the kind is not used; then the kind alone counts, or nothing. Also says where the class came from.
pub fn want_for(bp: &BlueprintRef, kind: VehicleKind, cache: Option<&VehicleCache>, index: Option<&AssetIndex>, paths: &Paths) -> (Want, ClassSource) {
    let read = |b: &BlueprintRef| -> Option<CachedVehicle> {
        let (rel, ar, bytes) = read_one(index?, b)?;
        match read_vehicle(&rel, ar, &bytes, paths, index, 0) {
            ReadResult::Vehicle(v) => Some(v),
            _ => None,
        }
    };
    let known = cache.and_then(|c| c.find(bp)).map(|v| v.class).filter(|c| *c != VehicleClass::Unknown).or_else(|| {
        let mut v = read(bp)?;
        if let Some(base) = v.reskin_of.clone() {
            v = read(&base)?;
        }
        Some(v.class).filter(|c| *c != VehicleClass::Unknown)
    });
    // a class read from the blueprint wins (a driving trailer is a coach with an engine part); for a vehicle that is
    // not installed the cached vehicles of the same folder say more than the path. Both guesses only count when they
    // fit the kind the scenario gives the vehicle
    let (class, guessed) = match known {
        Some(c) => (c, false),
        None => (cache.and_then(|c| c.folder_class(bp)).unwrap_or_else(|| guess_class(bp)), true),
    };
    let fits_kind = !guessed || kind == VehicleKind::Unknown || class.kind() == kind;
    let only_kind = if kind == VehicleKind::Unknown { Want::Any } else { Want::Kind(kind) };
    match class {
        VehicleClass::Unknown | VehicleClass::Other => (only_kind, ClassSource::KindOnly),
        c if fits_kind => (Want::Class(c), if guessed { ClassSource::Guessed } else { ClassSource::Blueprint }),
        _ => (only_kind, ClassSource::KindOnly),
    }
}

/// Which swaps were done how often: per old vehicle the new vehicles it was swapped to, with counts. Kept in a text
/// file (`count<TAB>old<TAB>new` per line, paths `Provider\Product\id`), so the replacements chosen most often for a
/// vehicle come first next time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SwapHistory {
    /// (normalised old, normalised new) → (count, new blueprint in its spelling).
    pairs: HashMap<(String, String), (u32, BlueprintRef)>,
    /// Normalised new → how often it was chosen at all.
    used: HashMap<String, u32>,
}

impl SwapHistory {
    /// Notes one swap of `old` to `new` (several vehicles of one swap count once).
    pub fn record(&mut self, old: &BlueprintRef, new: &BlueprintRef) {
        let (o, n) = (normalize(&old.path()), normalize(&new.path()));
        if o == n {
            return;
        }
        self.pairs.entry((o, n.clone())).or_insert_with(|| (0, new.clone())).0 += 1;
        *self.used.entry(n).or_default() += 1;
    }

    /// How often `old` was swapped to `new`.
    pub fn count(&self, old: &BlueprintRef, new: &BlueprintRef) -> u32 {
        self.pairs.get(&(normalize(&old.path()), normalize(&new.path()))).map(|p| p.0).unwrap_or(0)
    }

    /// How often `new` was chosen as a replacement for any vehicle.
    pub fn used(&self, new: &BlueprintRef) -> u32 {
        self.used.get(&normalize(&new.path())).copied().unwrap_or(0)
    }

    pub fn to_text(&self) -> String {
        let mut rows: Vec<(String, String, u32)> = Vec::new();
        for ((o, _), (c, n)) in &self.pairs {
            rows.push((o.clone(), n.path(), *c));
        }
        rows.sort();
        let mut s = String::from("# Fahrzeugtausch: wie oft welches Fahrzeug wodurch ersetzt wurde (Anzahl, alt, neu)\n");
        for (o, n, c) in rows {
            s.push_str(&format!("{c}\t{o}\t{n}\n"));
        }
        s
    }

    pub fn from_text(text: &str) -> Self {
        let mut h = SwapHistory::default();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split('\t').collect();
            let [c, o, n] = f.as_slice() else { continue };
            let (Ok(c), Some(old), Some(new)) = (c.trim().parse::<u32>(), crate::swap_rules::parse_path(o), crate::swap_rules::parse_path(n)) else { continue };
            for _ in 0..c.min(1000) {
                h.record(&old, &new);
            }
        }
        h
    }

    /// Reads the history file; a missing or unreadable file is an empty history.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).map(|b| Self::from_text(&String::from_utf8_lossy(&b))).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> crate::Result<()> {
        std::fs::write(path, self.to_text())?;
        Ok(())
    }
}

/// What the user did before, for ranking: recently used vehicles (most recent first) and the swap history.
#[derive(Debug, Clone, Copy, Default)]
pub struct Usage<'a> {
    pub recent: &'a [BlueprintRef],
    pub history: Option<&'a SwapHistory>,
}

/// Suggestions for replacing `target`: indices into [`VehicleCache::vehicles`] with their score, best first. `main`
/// holds the vehicles `want` accepts, `others` the rest. Every word of `query` must occur in the path or the name
/// (any case); with `provider` only that provider's vehicles count. The target itself is left out. The score is
/// [`crate::vehicle_swap::similarity`] plus a bonus for shared words of the names, for recently used vehicles and,
/// strongest, for the vehicles `target` was swapped to before (the more often, the higher; vehicles often chosen for
/// others get a small bonus too).
pub fn suggest(cache: &VehicleCache, target: &BlueprintRef, want: Want, query: &str, provider: Option<&str>, usage: &Usage) -> (Vec<(usize, f32)>, Vec<(usize, f32)>) {
    let q: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let own = normalize(&target.path());
    let scorer = Scorer::new(target, usage);
    let (mut main, mut others) = (Vec::new(), Vec::new());
    for (i, v) in cache.vehicles().enumerate() {
        let path = normalize(&v.blueprint.path());
        if path == own || provider.is_some_and(|p| !v.blueprint.provider.eq_ignore_ascii_case(p)) {
            continue;
        }
        let name = v.name.to_lowercase();
        if !q.iter().all(|w| path.contains(w.as_str()) || name.contains(w.as_str())) {
            continue;
        }
        let s = scorer.parts(v, want).score();
        if want.fits(v) {
            main.push((i, s));
        } else {
            others.push((i, s));
        }
    }
    let by_score = |a: &(usize, f32), b: &(usize, f32)| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0));
    main.sort_by(by_score);
    others.sort_by(by_score);
    (main, others)
}

/// What the score of one candidate is made of (see [`suggest`]); [`explain`] reads the same parts, so the reasons
/// shown always match the ranking.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ScoreParts {
    /// [`crate::vehicle_swap::similarity`] of the paths.
    similarity: f32,
    /// The part of `similarity` that comes from the file names alone (0–3).
    file_name: f32,
    /// Shared words of the display name and the replaced id.
    name_words: f32,
    /// Place in the recently used list (0 = last used).
    recent: Option<usize>,
    /// How often the replaced vehicle was swapped to this one.
    pair: u32,
    /// How often this vehicle was chosen as a replacement at all.
    used: u32,
    /// A vehicle of unknown class offered for a known class.
    unknown_class: bool,
}

impl ScoreParts {
    fn score(&self) -> f32 {
        let mut s = self.similarity + self.name_words;
        if let Some(r) = self.recent {
            s += 6.0 - 0.3 * r as f32;
        }
        if self.pair > 0 {
            s += 20.0 + 2.0 * (self.pair.min(20) as f32);
        }
        s += 0.5 * self.used.min(6) as f32;
        if self.unknown_class {
            s -= 2.0;
        }
        s
    }
}

/// Scores candidates for one replaced vehicle.
struct Scorer<'a> {
    target: &'a BlueprintRef,
    target_words: BTreeSet<String>,
    recent: Vec<String>,
    usage: &'a Usage<'a>,
}

impl<'a> Scorer<'a> {
    fn new(target: &'a BlueprintRef, usage: &'a Usage<'a>) -> Self {
        Scorer {
            target,
            target_words: words(&target.id).into_iter().filter(|w| w.len() > 1).collect(),
            recent: usage.recent.iter().map(|r| normalize(&r.path())).collect(),
            usage,
        }
    }

    fn parts(&self, v: &CachedVehicle, want: Want) -> ScoreParts {
        let path = normalize(&v.blueprint.path());
        let nw: BTreeSet<String> = words(&v.name.to_lowercase()).into_iter().filter(|w| w.len() > 1).collect();
        let name_words = if !self.target_words.is_empty() && !nw.is_empty() { 2.0 * self.target_words.intersection(&nw).count() as f32 / self.target_words.len() as f32 } else { 0.0 };
        ScoreParts {
            similarity: crate::vehicle_swap::similarity(self.target, &v.blueprint),
            file_name: crate::vehicle_swap::file_name_similarity(self.target, &v.blueprint),
            name_words,
            recent: self.recent.iter().position(|r| *r == path),
            pair: self.usage.history.map(|h| h.count(self.target, &v.blueprint)).unwrap_or(0),
            used: self.usage.history.map(|h| h.used(&v.blueprint)).unwrap_or(0),
            unknown_class: v.class == VehicleClass::Unknown && matches!(want, Want::Class(_)) && want.fits(v),
        }
    }
}

/// How sure the candidate `v` is as a replacement for `target`, when `want` (from `source`) is wanted: see
/// [`Certainty`]. A vehicle chosen for `target` before is ●●● only when it also fits `want`.
pub fn certainty(target: &BlueprintRef, v: &CachedVehicle, want: Want, source: ClassSource, usage: &Usage) -> Certainty {
    let before = usage.history.is_some_and(|h| h.count(target, &v.blueprint) > 0);
    match want {
        _ if before && want.fits(v) => Certainty::High,
        Want::Class(c) if v.class == c => match source {
            ClassSource::Blueprint => Certainty::High,
            ClassSource::Guessed => Certainty::Medium,
            ClassSource::KindOnly => Certainty::Low,
        },
        _ => Certainty::Low,
    }
}

/// One reason behind the rank of a suggestion (the app turns it into a text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// Same class as wanted.
    SameClass(VehicleClass),
    /// Same provider, other product.
    SameProvider,
    /// Same provider and product.
    SameProduct,
    /// Chosen for the replaced vehicle this often before.
    ChosenBefore(u32),
    /// Similar file names: the replaced one and the candidate's (without `.xml`).
    SimilarName(String, String),
    /// Among the recently used vehicles.
    RecentlyUsed,
}

/// Why `v` is suggested for `target`: its [`certainty`] and the reasons behind its score, strongest first.
pub fn explain(target: &BlueprintRef, v: &CachedVehicle, want: Want, source: ClassSource, usage: &Usage) -> (Certainty, Vec<Reason>) {
    let p = Scorer::new(target, usage).parts(v, want);
    let mut out = Vec::new();
    if let Want::Class(c) = want {
        if v.class == c {
            out.push(Reason::SameClass(c));
        }
    }
    if p.pair > 0 {
        out.push(Reason::ChosenBefore(p.pair));
    }
    if target.provider.eq_ignore_ascii_case(&v.blueprint.provider) {
        out.push(if target.product.eq_ignore_ascii_case(&v.blueprint.product) { Reason::SameProduct } else { Reason::SameProvider });
    }
    if p.file_name >= 1.5 || p.name_words >= 1.0 {
        let stem = |b: &BlueprintRef| {
            let file = b.id.rsplit(['\\', '/']).next().unwrap_or(&b.id);
            file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file).to_string()
        };
        out.push(Reason::SimilarName(stem(target), stem(&v.blueprint)));
    }
    if p.recent.is_some() {
        out.push(Reason::RecentlyUsed);
    }
    (certainty(target, v, want, source, usage), out)
}

/// The best replacement for `target` that may be entered without asking: the best ranked suggestion of exactly the
/// wanted class (or chosen for `target` before), if it is at least ●●○. Index into [`VehicleCache::vehicles`].
pub fn best_replacement(cache: &VehicleCache, target: &BlueprintRef, want: Want, source: ClassSource, usage: &Usage) -> Option<(usize, Certainty)> {
    let (main, _) = suggest(cache, target, want, "", None, usage);
    main.into_iter()
        .map(|(i, _)| (i, certainty(target, cache.vehicle(i), want, source, usage)))
        .find(|(_, c)| *c >= Certainty::Medium)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    /// A blueprint text in the layout of a converted file, with the parts the classifier looks at.
    fn blueprint(root: &str, engine_type: Option<&str>, defs: &[&str], name: &str) -> String {
        let et = engine_type.map(|t| format!("<cEngineComponentBlueprint><EngineType d:type=\"cDeltaString\">{t}</EngineType></cEngineComponentBlueprint>")).unwrap_or_default();
        let defs: String = defs.iter().map(|d| format!("<{d} d:id=\"3\"><Capacity d:type=\"sFloat32\" d:alt_encoding=\"0000000000001440\" d:precision=\"string\">5</Capacity></{d}>")).collect();
        format!("<?xml version=\"1.0\"?><cBlueprintLoader><Blueprint><{root} d:id=\"1\"><Name d:type=\"cDeltaString\">n</Name><DisplayName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">{name}</English></Localisation-cUserLocalisedString></DisplayName>{et}<CargoComponent><cCargoComponentBlueprint><CargoDef>{defs}</CargoDef></cCargoComponentBlueprint></CargoComponent></{root}></Blueprint></cBlueprintLoader>")
    }

    #[test]
    fn classes_follow_the_blueprint() {
        let b = bp("P", "Q", "RailVehicles\\x\\a.xml");
        let c = |root: &str, et: Option<&str>, defs: &[&str]| classify(&blueprint(root, et, defs, "x"), &b);
        assert_eq!(c("cEngineBlueprint", Some("Electric"), &[]), VehicleClass::ElectricLoco);
        assert_eq!(c("cEngineBlueprint", Some("Diesel"), &["cBulkCargoDef"]), VehicleClass::DieselLoco);
        assert_eq!(c("cEngineBlueprint", Some("Steam"), &[]), VehicleClass::SteamLoco);
        assert_eq!(c("cEngineBlueprint", Some("Electric"), &["cPassengerDoorwayDef", "cPassengerDoorwayDef"]), VehicleClass::Emu);
        assert_eq!(c("cEngineBlueprint", Some("Diesel"), &["cBulkCargoDef", "cPassengerDoorwayDef"]), VehicleClass::Dmu);
        assert_eq!(c("cEngineBlueprint", Some("Maglev"), &[]), VehicleClass::Other);
        assert_eq!(c("cEngineBlueprint", None, &[]), VehicleClass::Unknown);
        assert_eq!(c("cWagonBlueprint", None, &["cPassengerDoorwayDef"]), VehicleClass::PassengerCoach);
        assert_eq!(c("cWagonBlueprint", None, &["cBulkCargoDef"]), VehicleClass::FreightWagon);
        assert_eq!(c("cWagonBlueprint", None, &[]), VehicleClass::FreightWagon);
        assert_eq!(c("cTenderBlueprint", None, &["cBulkCargoDef"]), VehicleClass::Tender);
        assert_eq!(c("cReskinBlueprint", None, &[]), VehicleClass::Unknown);
        let cab = bp("P", "Q", "RailVehicles\\Steuerwagen\\Bpmbdzf.xml");
        assert!(is_cab_car(&bp("P", "Q", "RailVehicles\\Electric\\DABTrailer\\Engine\\DABpbzkfa_nd.xml")));
        assert!(!is_cab_car(&bp("P", "Q", "RailVehicles\\Electric\\Talent2\\442-2.xml")));
        assert_eq!(classify(&blueprint("cEngineBlueprint", Some("Electric"), &["cPassengerDoorwayDef"], "x"), &cab), VehicleClass::PassengerCoach);
        for k in VehicleClass::ALL {
            assert_eq!(VehicleClass::from_code(k.code()), k);
        }
    }

    #[test]
    fn a_bare_wagons_folder_does_not_make_a_freight_wagon() {
        let in_wagons = |product: &str, id: &str| guess_class(&bp("Prov", product, id));
        // Dutch InterCity coach in a `wagons` folder
        assert_eq!(in_wagons("wagons\\NS ICR", "nsicr2de"), VehicleClass::PassengerCoach);
        // nothing but the folder name: no class, so only the kind decides and nothing is entered automatically
        assert_eq!(in_wagons("wagons\\Misc", "thing"), VehicleClass::Unknown);
        assert_eq!(in_wagons("pack", "RailVehicles\\Freight\\wagons\\x.xml"), VehicleClass::FreightWagon);
    }

    #[test]
    fn classes_are_guessed_from_the_path() {
        let g = |id: &str| guess_class(&bp("Prov", "Pack", id));
        assert_eq!(g("RailVehicles\\Electric\\BR101\\Default\\Engine\\br101.xml"), VehicleClass::ElectricLoco);
        assert_eq!(g("RailVehicles\\Diesel\\BR294\\br294.xml"), VehicleClass::DieselLoco);
        assert_eq!(g("RailVehicles\\Steam\\Black5\\Engine.xml"), VehicleClass::SteamLoco);
        assert_eq!(g("RailVehicles\\Steam\\Black5\\Tender\\t.xml"), VehicleClass::Tender);
        assert_eq!(g("RailVehicles\\DMU\\Class166\\dmos.xml"), VehicleClass::Dmu);
        assert_eq!(g("RailVehicles\\Dieseltriebwagen\\VT 628\\a.xml"), VehicleClass::Dmu);
        assert_eq!(g("RailVehicles\\EMU\\Talent2\\442.xml"), VehicleClass::Emu);
        assert_eq!(g("RailVehicles\\ET 425\\a.xml"), VehicleClass::Emu);
        assert_eq!(g("RailVehicles\\Elektrotriebwagen\\a.xml"), VehicleClass::Emu);
        assert_eq!(g("RailVehicles\\DEMU\\Class 220\\a.xml"), VehicleClass::Dmu);
        assert_eq!(g("RailVehicles\\Diesel\\Class166\\dmos.xml"), VehicleClass::Dmu);
        assert_eq!(g("RailVehicles\\E-Lok\\xyz.xml"), VehicleClass::ElectricLoco);
        assert_eq!(g("RailVehicles\\Steam\\Class 4MT\\a.xml"), VehicleClass::SteamLoco);
        assert_eq!(g("RailVehicles\\BR185\\a.xml"), VehicleClass::ElectricLoco);
        assert_eq!(g("RailVehicles\\BR 218\\a.xml"), VehicleClass::DieselLoco);
        assert_eq!(g("RailVehicles\\BR442\\a.xml"), VehicleClass::Emu);
        assert_eq!(g("RailVehicles\\BR 612\\a.xml"), VehicleClass::Dmu);
        assert_eq!(g("RailVehicles\\BR86\\a.xml"), VehicleClass::SteamLoco);
        assert_eq!(g("RailVehicles\\Class66\\a.xml"), VehicleClass::DieselLoco);
        assert_eq!(g("RailVehicles\\Class 90\\a.xml"), VehicleClass::ElectricLoco);
        assert_eq!(g("RailVehicles\\Class 166\\a.xml"), VehicleClass::Dmu);
        assert_eq!(g("RailVehicles\\Class 377\\a.xml"), VehicleClass::Emu);
        assert_eq!(g("RailVehicles\\Passenger\\Bimz\\Coach\\bimz.xml"), VehicleClass::PassengerCoach);
        assert_eq!(g("RailVehicles\\Freight\\16t\\16tmineral.xml"), VehicleClass::FreightWagon);
        assert_eq!(g("RailVehicles\\Hopper\\Fals.xml"), VehicleClass::FreightWagon);
        assert_eq!(g("RailVehicles\\xyz\\abc.xml"), VehicleClass::Unknown);
        // the traction folder before the livery, numbers only with 2–3 digits, coaches by their codes
        assert_eq!(g("RailVehicles\\Diesel\\Class166\\S-Bahn\\MOS\\class166_mos.xml"), VehicleClass::Dmu);
        assert_eq!(g("RailVehicles\\Freight\\16TMineralWagon\\OLD BR 2\\16t.xml"), VehicleClass::FreightWagon);
        assert_eq!(g("RailVehicles\\Freight\\7PlankWagon\\7plank_BR2\\w.xml"), VehicleClass::FreightWagon);
        assert_eq!(guess_class(&bp("DTG", "BR86Pack01", "RailVehicles\\Freight\\Ucs\\Default\\ucs.xml")), VehicleClass::FreightWagon);
        assert_eq!(g("RailVehicles\\Diesel\\HST\\FGW\\Mk3TSO\\mk3tso_fgw.xml"), VehicleClass::PassengerCoach);
        assert_eq!(g("RailVehicles\\Diesel\\HST\\BR_IC125\\Class43\\class43_ic.xml"), VehicleClass::DieselLoco);
        assert_eq!(g("RailVehicles\\Electric\\Acela\\Default\\CafeCar\\CafeCar.xml"), VehicleClass::PassengerCoach);
        assert_eq!(g("RailVehicles\\Electric\\ICE3\\Default\\Engine\\ICE3_trailer_B.xml"), VehicleClass::Emu);
        assert_eq!(g("RailVehicles\\Passenger\\Restaurant\\ICE2-WSmz_807.xml"), VehicleClass::PassengerCoach);
    }

    fn vehicle(id: &str, class: VehicleClass, name: &str) -> Entry {
        let file = format!("P\\Q\\{id}");
        let blueprint = blueprint_of(&file).unwrap();
        Entry { file, in_archive: false, size: 1, stamp: 2, vehicle: Some(CachedVehicle { blueprint, name: name.into(), kind: class.kind(), class, reskin_of: None, in_archive: false }) }
    }

    fn cache(entries: Vec<Entry>) -> VehicleCache {
        let mut c = VehicleCache { selection: vec!["P".into()], entries, ..Default::default() };
        c.rebuild();
        c
    }

    #[test]
    fn suggestions_offer_the_same_class_first() {
        let c = cache(vec![
            vehicle("RailVehicles\\Diesel\\BR218\\b.bin", VehicleClass::DieselLoco, "BR 218"),
            vehicle("RailVehicles\\Electric\\BR185\\a.bin", VehicleClass::ElectricLoco, "BR 185"),
            vehicle("RailVehicles\\Electric\\BR101\\a.bin", VehicleClass::ElectricLoco, "BR 101"),
            vehicle("RailVehicles\\Freight\\Fals\\f.bin", VehicleClass::FreightWagon, "Fals"),
            vehicle("RailVehicles\\Talent2\\442.bin", VehicleClass::Emu, "Talent 2"),
            {
                let mut u = vehicle("RailVehicles\\X\\unknown_engine.bin", VehicleClass::Unknown, "?");
                u.vehicle.as_mut().unwrap().kind = VehicleKind::Engine;
                u
            },
        ]);
        let ids = |v: &[(usize, f32)]| v.iter().map(|(i, _)| c.vehicle(*i).blueprint.id.clone()).collect::<Vec<_>>();
        let target = bp("P", "Q", "RailVehicles\\Electric\\BR185\\b.xml");
        let (main, others) = suggest(&c, &target, Want::Class(VehicleClass::ElectricLoco), "", None, &Usage::default());
        assert_eq!(ids(&main), vec!["RailVehicles\\Electric\\BR185\\a.xml", "RailVehicles\\Electric\\BR101\\a.xml", "RailVehicles\\X\\unknown_engine.xml"], "electric for electric, unknown engines last");
        assert_eq!(others.len(), 3, "diesel, EMU and wagon only in the other list");
        // recently used comes first among the fitting ones
        let (main, _) = suggest(&c, &target, Want::Class(VehicleClass::ElectricLoco), "", None, &Usage { recent: &[bp("p", "q", "railvehicles/electric/br101/A.xml")], history: None });
        assert_eq!(ids(&main)[0], "RailVehicles\\Electric\\BR101\\a.xml");
        // EMU is not a DMU
        let (main, _) = suggest(&c, &target, Want::Class(VehicleClass::Dmu), "", None, &Usage::default());
        assert_eq!(ids(&main), vec!["RailVehicles\\X\\unknown_engine.xml"]);
        // search in name and path, provider filter, the target itself is left out
        let (main, others) = suggest(&c, &target, Want::Any, "talent", None, &Usage::default());
        assert_eq!((main.len(), others.len()), (1, 0));
        assert!(suggest(&c, &target, Want::Any, "", Some("Other"), &Usage::default()).0.is_empty());
        assert!(!ids(&suggest(&c, &bp("P", "Q", "RailVehicles\\Electric\\BR185\\a.xml"), Want::Any, "", None, &Usage::default()).0).contains(&"RailVehicles\\Electric\\BR185\\a.xml".to_string()));
        assert_eq!(suggest(&c, &target, Want::Kind(VehicleKind::Wagon), "", None, &Usage::default()).0.len(), 1);
        // what the target was swapped to most often comes first, even before recently used ones
        let mut h = SwapHistory::default();
        let br101 = bp("P", "Q", "RailVehicles\\Electric\\BR101\\a.xml");
        h.record(&target, &br101);
        h.record(&target, &br101);
        h.record(&bp("x", "y", "z.xml"), &bp("P", "Q", "RailVehicles\\Electric\\BR185\\a.xml"));
        let recent = [bp("P", "Q", "RailVehicles\\Electric\\BR185\\a.xml")];
        let (main, _) = suggest(&c, &target, Want::Class(VehicleClass::ElectricLoco), "", None, &Usage { recent: &recent, history: Some(&h) });
        assert_eq!(ids(&main)[0], "RailVehicles\\Electric\\BR101\\a.xml");
        assert_eq!(h.count(&bp("p", "q", "railvehicles/electric/br185/B.xml"), &br101), 2, "any spelling");
        let again = SwapHistory::from_text(&h.to_text());
        assert_eq!((again.count(&target, &br101), again.used(&br101)), (2, 2));
    }

    #[test]
    fn a_restricted_cache_offers_only_the_given_providers() {
        let mut other = vehicle("RailVehicles\\Electric\\BR101\\a.bin", VehicleClass::ElectricLoco, "BR 101");
        other.file = "Other\\Pack\\RailVehicles\\Electric\\BR101\\a.bin".into();
        other.vehicle.as_mut().unwrap().blueprint = blueprint_of(&other.file).unwrap();
        let mut c = cache(vec![vehicle("RailVehicles\\Electric\\BR185\\a.bin", VehicleClass::ElectricLoco, "BR 185"), other]);
        c.selection = vec!["P".into(), "Other\\Pack".into()];
        assert!(c.covers("p") && c.covers("P\\Q") && c.covers("other\\pack") && !c.covers("Other") && !c.covers("X"));
        let r = c.restricted(&["other".into()]);
        assert_eq!((r.len(), r.vehicle(0).blueprint.provider.as_str(), r.selection.clone()), (1, "Other", vec!["other".to_string()]));
        let target = bp("P", "Q", "RailVehicles\\Electric\\BR185\\b.xml");
        assert_eq!(suggest(&r, &target, Want::Class(VehicleClass::ElectricLoco), "", None, &Usage::default()).0.len(), 1);
        assert!(c.restricted(&[]).is_empty());
        assert_eq!(c.restricted(&["P\\Q".into()]).len(), 1);
    }

    #[test]
    fn cache_file_round_trip_and_selection() {
        let mut c = cache(vec![vehicle("RailVehicles\\a\tb.bin", VehicleClass::Dmu, "Name\twith tab"), Entry { file: "P\\Q\\RailVehicles\\bogie.bin".into(), in_archive: true, size: 5, stamp: 6, vehicle: None }]);
        c.entries[0].vehicle.as_mut().unwrap().reskin_of = Some(bp("B", "C", "RV\\base.xml"));
        c.rebuild();
        let again = VehicleCache::from_text(&c.to_text());
        assert_eq!(again, c);
        assert_eq!(again.len(), 1);
        assert_eq!(again.find(&bp("p", "q", "railvehicles/A\tB.XML")).map(|v| v.class), Some(VehicleClass::Dmu));
        assert!(VehicleCache::from_text("TS-VEHICLE-CACHE\t0\nS\tP\n").selection.is_empty(), "another version is ignored");
        // a version-1 file: the chosen providers stay, its vehicles are read again
        let v1 = VehicleCache::from_text("TS-VEHICLE-CACHE\t1\nS\tDTG\\\\BR442Pack01\nS\tKuju\nF\tP\\\\Q\\\\RailVehicles\\\\a.bin\t0\t1\t2\tE\tE\t\tx\n");
        assert_eq!((v1.selection.clone(), v1.len()), (vec!["DTG\\BR442Pack01".to_string(), "Kuju".to_string()], 0));
        assert!(v1.to_text().starts_with("TS-VEHICLE-CACHE\t2\nS\tDTG\\\\BR442Pack01\nS\tKuju\n"));
        let sel = vec!["Prov".to_string(), "Other\\Pack".to_string()];
        assert!(selected(&sel, "prov\\x\\RailVehicles\\a.bin"));
        assert!(!selected(&sel, "Prov2\\x\\RailVehicles\\a.bin"));
        assert!(selected(&sel, "Other\\pack\\RailVehicles\\a.bin"));
        assert!(!selected(&sel, "Other\\Pack2\\RailVehicles\\a.bin"));
    }

    #[test]
    fn want_falls_back_to_the_kind() {
        let paths = Paths { assets: Path::new("."), serz: Path::new("serz64.exe"), work: Path::new(".") };
        let w = |id: &str, k: VehicleKind| want_for(&bp("Gone", "Pack", id), k, None, None, &paths);
        assert_eq!(w("RailVehicles\\BR185\\a.xml", VehicleKind::Engine), (Want::Class(VehicleClass::ElectricLoco), ClassSource::Guessed));
        assert_eq!(w("RailVehicles\\BR185\\a.xml", VehicleKind::Wagon), (Want::Kind(VehicleKind::Wagon), ClassSource::KindOnly), "the scenario's kind wins");
        assert_eq!(w("RailVehicles\\xyz.xml", VehicleKind::Wagon), (Want::Kind(VehicleKind::Wagon), ClassSource::KindOnly));
        assert_eq!(w("RailVehicles\\xyz.xml", VehicleKind::Unknown), (Want::Any, ClassSource::KindOnly));
        // a cached driving trailer: engine part in the scenario, but coaches are suggested
        let mut cab = vehicle("RailVehicles\\Electric\\DABTrailer\\DABpbzkfa.bin", VehicleClass::PassengerCoach, "Steuerwagen");
        cab.vehicle.as_mut().unwrap().kind = VehicleKind::Engine;
        let c = cache(vec![cab]);
        let target = bp("P", "Q", "RailVehicles\\Electric\\DABTrailer\\DABpbzkfa.xml");
        assert_eq!(want_for(&target, VehicleKind::Engine, Some(&c), None, &paths), (Want::Class(VehicleClass::PassengerCoach), ClassSource::Blueprint));
    }

    /// A small install with a loose provider and an archived one: listing, reading, a second run that reads
    /// nothing, a changed file read again, a provider dropped from the selection.
    #[test]
    fn refresh_reads_only_new_and_changed_files() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("ts-vcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let assets = root.join("Assets");
        let dir = assets.join("Prov").join("Pack").join("RailVehicles").join("Electric");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("loco.xml"), blueprint("cEngineBlueprint", Some("Electric"), &[], "E-Lok")).unwrap();
        std::fs::write(dir.join("bogie.xml"), "<cBogieBlueprint/>").unwrap();
        let ap_dir = assets.join("Arch").join("Wagons");
        std::fs::create_dir_all(&ap_dir).unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(ap_dir.join("Wagons.ap")).unwrap());
        z.start_file::<_, ()>("RailVehicles/Coach/bimz.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(blueprint("cWagonBlueprint", None, &["cPassengerDoorwayDef"], "Bimz").as_bytes()).unwrap();
        z.finish().unwrap();
        let index = AssetIndex::scan(&assets).unwrap();
        let list = provider_list(&index);
        assert_eq!(list.iter().map(|p| (p.provider.as_str(), p.files())).collect::<Vec<_>>(), vec![("Arch", 1), ("Prov", 2)]);

        let work = root.join("work");
        let paths = Paths { assets: &assets, serz: Path::new("serz64.exe"), work: &work };
        let p = Progress::default();
        let (c, r) = refresh(&index, &paths, &VehicleCache::default(), vec!["Prov".into(), "Arch\\Wagons".into()], false, &p);
        assert_eq!((r.read, r.kept, r.cancelled), (3, 0, false));
        assert_eq!(c.vehicles().map(|v| (v.blueprint.path(), v.class, v.in_archive)).collect::<Vec<_>>(), vec![
            ("Arch\\Wagons\\RailVehicles\\Coach\\bimz.xml".to_string(), VehicleClass::PassengerCoach, true),
            ("Prov\\Pack\\RailVehicles\\Electric\\loco.xml".to_string(), VehicleClass::ElectricLoco, false),
        ]);
        assert_eq!(c.find(&bp("prov", "pack", "railvehicles/electric/LOCO.xml")).map(|v| v.name.as_str()), Some("E-Lok"));
        let (c2, r2) = refresh(&index, &paths, &c, c.selection.clone(), false, &p);
        assert_eq!((r2.read, r2.kept), (0, 3), "nothing read twice, the bogie is remembered as no vehicle");
        // a changed file (other size) is read again
        std::fs::write(dir.join("loco.xml"), blueprint("cEngineBlueprint", Some("Diesel"), &[], "Now a diesel")).unwrap();
        let index = AssetIndex::scan(&assets).unwrap();
        let (c3, r3) = refresh(&index, &paths, &c2, vec!["Prov".into()], false, &p);
        assert_eq!((r3.read, r3.kept, r3.dropped), (1, 1, 1));
        assert_eq!(c3.vehicles().map(|v| v.class).collect::<Vec<_>>(), vec![VehicleClass::DieselLoco]);
        // cancelled before anything is read: nothing new, the next run reads it
        p.cancel.store(true, Ordering::Relaxed);
        let (c4, r4) = refresh(&index, &paths, &VehicleCache::default(), vec!["Prov".into()], false, &p);
        assert!(r4.cancelled && c4.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn units_coaches_and_cab_cars_follow_the_real_layouts() {
        let b = |id: &str| bp("RSC", "ICE2Pack01", id);
        // a wagon without doorways: coach when the path says passenger stock (restaurant car, luggage van)
        let wagon = blueprint("cWagonBlueprint", None, &[], "x");
        assert_eq!(classify(&wagon, &b("RailVehicles\\Passenger\\Restaurant\\ICE2-WSmz_807.xml")), VehicleClass::PassengerCoach);
        assert_eq!(classify(&wagon, &bp("Kuju", "RailSimulator", "RailVehicles\\Passenger\\Mk1BG\\MaroonBR\\bg.xml")), VehicleClass::PassengerCoach);
        assert_eq!(classify(&wagon, &bp("Kuju", "RailSimulator", "RailVehicles\\Freight\\LMSBrakeVan\\BR 1\\van.xml")), VehicleClass::FreightWagon);
        // a cab car by its path: coach unless a bogie is powered (ICE-TD: diesel, doorways, powered bogie = DMU)
        let cab = blueprint("cEngineBlueprint", Some("Diesel"), &["cPassengerDoorwayDef"], "x");
        let td = bp("DTG", "ICETDPack01", "RailVehicles\\Electric\\ICETD\\Default\\ICETD_CabCar_605-0.xml");
        assert_eq!(classify_with(&cab, &td, &|_| Some(true)), VehicleClass::Dmu);
        assert_eq!(classify_with(&cab, &td, &|_| Some(false)), VehicleClass::PassengerCoach);
        assert_eq!(classify_with(&cab, &td, &|_| None), VehicleClass::PassengerCoach, "unknown bogies: the path counts");
        // an engine without doorways next to EMU cars is a car of that unit; a loco elsewhere in the product stays one
        let entry = |id: &str, class: VehicleClass| {
            let file = format!("RSC\\ICE3Pack01\\{id}");
            let blueprint = blueprint_of(&file).unwrap();
            Entry { file, in_archive: false, size: 1, stamp: 1, vehicle: Some(CachedVehicle { blueprint, name: String::new(), kind: VehicleKind::Engine, class, reskin_of: None, in_archive: false }) }
        };
        let mut c = VehicleCache {
            entries: vec![
                entry("RailVehicles\\Electric\\ICE3\\Default\\Engine\\ICE3_trailer_C.bin", VehicleClass::Emu),
                entry("RailVehicles\\Electric\\ICE3\\Default\\Engine\\ICE3_trailer_D.bin", VehicleClass::ElectricLoco),
                entry("RailVehicles\\Electric\\BR101\\br101.bin", VehicleClass::ElectricLoco),
                entry("RailVehicles\\Diesel\\X\\dmu.bin", VehicleClass::Dmu),
                entry("RailVehicles\\Diesel\\X\\electric_in_diesel_folder.bin", VehicleClass::ElectricLoco),
            ],
            ..Default::default()
        };
        join_units(&mut c);
        c.rebuild();
        let class = |id: &str| c.find(&bp("RSC", "ICE3Pack01", id)).map(|v| v.class);
        assert_eq!(class("RailVehicles\\Electric\\ICE3\\Default\\Engine\\ICE3_trailer_D.xml"), Some(VehicleClass::Emu));
        assert_eq!(class("RailVehicles\\Electric\\BR101\\br101.xml"), Some(VehicleClass::ElectricLoco));
        assert_eq!(class("RailVehicles\\Diesel\\X\\electric_in_diesel_folder.xml"), Some(VehicleClass::ElectricLoco), "traction must match the unit");
        // the class of a missing vehicle from its folder neighbours
        assert_eq!(c.folder_class(&bp("rsc", "ice3pack01", "RailVehicles/Electric/ICE3/Default/Engine/ICE3_trailer_Z.xml")), Some(VehicleClass::Emu));
        assert_eq!(c.folder_class(&bp("RSC", "ICE3Pack01", "RailVehicles\\Nowhere\\a.xml")), None);
    }

    /// Loose `.xml` and `.bin` of one blueprint, the same file in the product's `.ap`, a vehicle outside any
    /// `RailVehicles` folder, an unreadable vehicle file and a cancelled run.
    #[test]
    fn one_row_per_blueprint_failures_retried_and_cancel_keeps_entries() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("ts-vcache-dup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let assets = root.join("Assets");
        let dir = assets.join("Prov").join("Pack").join("RailVehicles").join("E");
        std::fs::create_dir_all(&dir).unwrap();
        let loco = blueprint("cEngineBlueprint", Some("Electric"), &[], "E-Lok");
        std::fs::write(dir.join("loco.xml"), &loco).unwrap();
        // a .bin the built-in reader cannot convert and serz is missing: the copy fails, the .xml stands in
        std::fs::write(dir.join("loco.bin"), b"SERZ\0\0\x01\0cEngineBlueprint garbage").unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(assets.join("Prov").join("Pack").join("Pack.ap")).unwrap());
        z.start_file::<_, ()>("RailVehicles/E/loco.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(loco.as_bytes()).unwrap();
        z.finish().unwrap();
        // outside RailVehicles: found by its header (a scenery file with the same header is not looked at)
        let other = assets.join("BerlinTrains").join("BR 481").join("Engine");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("BR 481 Engine.bin"), b"SERZ\0\0\x01\0cEngineBlueprint garbage").unwrap();
        std::fs::write(other.join("Bogie.bin"), b"SERZ\0\0\x01\0cBogeyBlueprint garbage").unwrap();
        let scenery = assets.join("BerlinTrains").join("BR 481").join("Scenery");
        std::fs::create_dir_all(&scenery).unwrap();
        std::fs::write(scenery.join("x.bin"), b"SERZ\0\0\x01\0cEngineBlueprint garbage").unwrap();

        let index = AssetIndex::scan(&assets).unwrap();
        let list = provider_list(&index);
        assert_eq!(list.iter().map(|p| (p.provider.as_str(), p.files())).collect::<Vec<_>>(), vec![("BerlinTrains", 1), ("Prov", 3)]);
        let work = root.join("work");
        let paths = Paths { assets: &assets, serz: Path::new("C:/nope/serz64.exe"), work: &work };
        let p = Progress::default();
        let sel = vec!["Prov".to_string(), "BerlinTrains".to_string()];
        let (c1, r1) = refresh(&index, &paths, &VehicleCache::default(), sel.clone(), false, &p);
        assert_eq!((r1.read, r1.failed), (2, 2), "loose and archived .xml read; both garbage .bin files failed");
        assert_eq!(c1.vehicles().map(|v| (v.blueprint.path(), v.in_archive)).collect::<Vec<_>>(), vec![("Prov\\Pack\\RailVehicles\\E\\loco.xml".to_string(), false)], "one row, the loose one");
        assert!(!c1.to_text().contains("loco.bin"), "a failure is not cached");
        let (c2, r2) = refresh(&index, &paths, &c1, sel.clone(), false, &p);
        assert_eq!((r2.kept, r2.read, r2.failed, r2.dropped), (2, 0, 2, 0), "failures are tried again, nothing dropped");
        assert_eq!(c2.len(), 1);
        assert!(!std::fs::read_dir(&work).map(|d| d.count() > 0).unwrap_or(false), "the private work folders are gone");
        // a forced run that is cancelled at once keeps every entry and drops nothing
        p.cancel.store(true, Ordering::Relaxed);
        let (c3, r3) = refresh(&index, &paths, &c2, sel, true, &p);
        assert!(r3.cancelled);
        assert_eq!((r3.read, r3.dropped, c3.len()), (0, 0, 1));
        assert_eq!(c3.entries.len(), c2.entries.len());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Opt-in (`TS_RAILWORKS`): known vehicles of the base content get their class, and the built-in reader agrees
    /// with `serz64` on them.
    #[test]
    fn real_blueprints_get_their_class() {
        let Some(rw) = crate::testenv::railworks() else { return };
        let base = rw.join("Assets").join("Kuju").join("RailSimulator").join("RailVehicles");
        let work = std::env::temp_dir().join(format!("ts-vcache-real-{}", std::process::id()));
        let assets = rw.join("Assets");
        let paths = Paths { assets: &assets, serz: &rw.join("serz64.exe"), work: &work };
        for (rel, want) in [
            ("Electric/BR101/Default/Engine/br101.bin", VehicleClass::ElectricLoco),
            ("Diesel/BR294/Default/Engine/br294.bin", VehicleClass::DieselLoco),
            ("Diesel/HST/BR_IC125/Class43/class43_ic.bin", VehicleClass::DieselLoco),
            ("Steam/5MT_Black5/Default/Engine/Black5 Engine.bin", VehicleClass::SteamLoco),
            ("Steam/5MT_Black5/Default/Tender/Black5 Tender.bin", VehicleClass::Tender),
            ("Diesel/Class166/Default/DMOS/class166_dmos.bin", VehicleClass::Dmu),
            ("Passenger/Bimz/Default/Coach/bimz.bin", VehicleClass::PassengerCoach),
            ("Freight/16TMineralWagon/Default/16tmineral.bin", VehicleClass::FreightWagon),
        ] {
            let file = base.join(rel);
            let Ok(bytes) = std::fs::read(&file) else { continue };
            let id = format!("Kuju\\RailSimulator\\RailVehicles\\{}", rel.replace('/', "\\"));
            let ReadResult::Vehicle(v) = read_vehicle(&id, false, &bytes, &paths, None, 0) else { panic!("a vehicle: {rel}") };
            assert_eq!(v.class, want, "{rel}");
            let x = crate::editor::open_document(&file, paths.serz, &work).unwrap();
            assert_eq!(classify(&x, &v.blueprint), want, "serz64 text of {rel}");
            assert_eq!(crate::swap_fixup::parse_blueprint_info(&x).name().unwrap_or_default(), v.name, "{rel}");
        }
        // an EMU of the install, if there
        let emu = rw.join("Assets/DTG/BR442Pack01/RailVehicles/Electric/Talent2/Abellio/442-2.bin");
        if let Ok(bytes) = std::fs::read(&emu) {
            let r = read_vehicle("DTG\\BR442Pack01\\RailVehicles\\Electric\\Talent2\\Abellio\\442-2.bin", false, &bytes, &paths, None, 0);
            assert!(matches!(r, ReadResult::Vehicle(ref v) if v.class == VehicleClass::Emu), "{r:?}");
        }
        // a whole small provider through the cache
        let index = AssetIndex::scan(&assets).unwrap();
        let p = Progress::default();
        let (c, r) = refresh(&index, &paths, &VehicleCache::default(), vec!["Kuju\\RailSimulator".into()], false, &p);
        assert!(r.read > 0 && !c.is_empty());
        assert!(c.vehicles().any(|v| v.class == VehicleClass::ElectricLoco) && c.vehicles().any(|v| v.class == VehicleClass::FreightWagon));
        let _ = std::fs::remove_dir_all(&work);
    }
}
