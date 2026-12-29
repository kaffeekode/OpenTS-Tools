//! Named vehicle chains ("Verbände"): a fixed order of vehicles under one name, optionally tied to routes.
//!
//! A vehicle is the consist editor's `Vehicle` (blueprint plus flipped flag) with its loading state.
//! Empty `routes` means "all routes".
//!
//! Storage: one JSON file (`train_sets.json`) next to the program. A missing file is an empty list. A broken or
//! unknown file is an error and is never overwritten. A list that could not be read back is not written.
//! Writes go to a temporary file that is then renamed. Unknown fields are kept on the top level, on each set and
//! on each vehicle and route entry.

use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Map, Value};

use crate::consist_build::Rng;
use crate::consists::{parse_consist, Vehicle};
use crate::route::BlueprintRef;
use crate::AssetIndex;

/// One route a set is tied to. `id` is the route's folder GUID, `name` is only shown in the UI.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteRef {
    pub id: String,
    pub name: String,
    /// Fields this version does not know, kept as they were read.
    pub extra: Map<String, Value>,
}

/// One vehicle of a set.
#[derive(Debug, Clone, PartialEq)]
pub struct SetVehicle {
    pub vehicle: Vehicle,
    /// Loaded, empty, or `None` when the source did not say.
    pub loaded: Option<bool>,
    /// Fields this version does not know, kept as they were read.
    pub extra: Map<String, Value>,
}

impl From<Vehicle> for SetVehicle {
    /// Loading state not given.
    fn from(vehicle: Vehicle) -> Self {
        SetVehicle { vehicle, loaded: None, extra: Map::new() }
    }
}

impl std::ops::Deref for SetVehicle {
    type Target = Vehicle;
    fn deref(&self) -> &Vehicle {
        &self.vehicle
    }
}

impl std::ops::DerefMut for SetVehicle {
    fn deref_mut(&mut self) -> &mut Vehicle {
        &mut self.vehicle
    }
}

/// A named vehicle chain.
#[derive(Debug, Clone, PartialEq)]
pub struct TrainSet {
    /// Stable key, unchanged by renaming.
    pub id: String,
    pub name: String,
    /// Empty means "all routes".
    pub routes: Vec<RouteRef>,
    /// In order, front to back.
    pub vehicles: Vec<SetVehicle>,
    /// Fields this version does not know, kept as they were read.
    pub extra: Map<String, Value>,
}

impl TrainSet {
    /// True when the set is tied to no route, i.e. it is for all routes.
    pub fn applies_to_all(&self) -> bool {
        self.routes.is_empty()
    }

    /// True when the set is explicitly listed for `route_id` (GUID, case ignored).
    pub fn is_listed_for(&self, route_id: &str) -> bool {
        self.routes.iter().any(|r| r.id.eq_ignore_ascii_case(route_id))
    }
}

/// All sets, in the order they were added.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrainSetList {
    pub sets: Vec<TrainSet>,
    /// Top-level fields this version does not know, kept as they were read.
    pub extra: Map<String, Value>,
}

/// File name next to the program.
pub const FILE_NAME: &str = "train_sets.json";

/// Format number written to the file. A file with another number is neither read nor overwritten.
pub const FORMAT_VERSION: u64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The file is there but is not a list this version can read. It is left untouched.
    #[error("{0}")]
    Invalid(String),
}

/// `train_sets.json` inside `dir`.
pub fn file_in(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

fn invalid(msg: impl Into<String>) -> StoreError {
    StoreError::Invalid(msg.into())
}

/// Reads the list. A missing file gives an empty list. A broken file is an error, never a silent empty list.
pub fn load(path: &Path) -> Result<TrainSetList, StoreError> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(TrainSetList::default()),
        Err(e) if e.kind() == ErrorKind::InvalidData => Err(invalid(format!("not readable as text: {e}"))),
        Err(e) => Err(e.into()),
    }
}

/// Writes the list atomically. Nothing is written if the existing file cannot be read as a list, or if the new
/// list could not be read back (for example a vehicle without a provider).
pub fn save(path: &Path, list: &TrainSetList) -> Result<(), StoreError> {
    let text = format(list)?;
    parse(&text)?;
    load(path)?;
    write_atomic(path, text.as_bytes())
}

/// Parses the file text. Errors name the first problem found.
pub fn parse(text: &str) -> Result<TrainSetList, StoreError> {
    // Some editors put a byte order mark in front.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root: Value = serde_json::from_str(text).map_err(|e| invalid(format!("not valid JSON: {e}")))?;
    let mut root = match root {
        Value::Object(o) => o,
        _ => return Err(invalid("the top level is not an object")),
    };
    match root.remove("version").and_then(|v| v.as_u64()) {
        Some(FORMAT_VERSION) => {}
        Some(v) => return Err(invalid(format!("unsupported format version {v}"))),
        None => return Err(invalid("the format version is missing")),
    }
    let sets = match root.remove("sets") {
        Some(Value::Array(items)) => items.iter().map(parse_set).collect::<Result<Vec<_>, _>>()?,
        _ => return Err(invalid("\"sets\" is missing or not a list")),
    };
    check_unique(&sets)?;
    Ok(TrainSetList { sets, extra: root })
}

/// The text written to the file (pretty JSON, trailing newline).
pub fn format(list: &TrainSetList) -> Result<String, StoreError> {
    let mut root = list.extra.clone();
    root.insert("version".into(), json!(FORMAT_VERSION));
    root.insert("sets".into(), Value::Array(list.sets.iter().map(set_to_value).collect()));
    let text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| invalid(e.to_string()))?;
    Ok(text + "\n")
}

const SET_KEYS: [&str; 4] = ["id", "name", "routes", "vehicles"];
const ROUTE_KEYS: [&str; 2] = ["id", "name"];
const VEHICLE_KEYS: [&str; 5] = ["provider", "product", "blueprint", "flipped", "loaded"];

/// The fields of `o` that are not in `known`.
fn unknown_fields(o: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    o.iter().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn parse_set(v: &Value) -> Result<TrainSet, StoreError> {
    let o = v.as_object().ok_or_else(|| invalid("a set is not an object"))?;
    let id = required_text(o, "id")?;
    if id.is_empty() {
        return Err(invalid("a set has an empty id"));
    }
    let name = required_text(o, "name")?;
    let routes = match o.get("routes") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.iter().map(parse_route).collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(invalid(format!("set \"{name}\": \"routes\" is not a list"))),
    };
    let vehicles = match o.get("vehicles") {
        Some(Value::Array(items)) => items.iter().map(parse_vehicle).collect::<Result<Vec<_>, _>>()?,
        _ => return Err(invalid(format!("set \"{name}\": \"vehicles\" is missing or not a list"))),
    };
    let extra = unknown_fields(o, &SET_KEYS);
    Ok(TrainSet { id, name, routes, vehicles, extra })
}

fn parse_route(v: &Value) -> Result<RouteRef, StoreError> {
    let o = v.as_object().ok_or_else(|| invalid("a route is not an object"))?;
    let id = required_text(o, "id")?;
    if id.is_empty() {
        return Err(invalid("a route has an empty id"));
    }
    let name = match o.get("name") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(invalid("a route name is not text")),
    };
    Ok(RouteRef { id, name, extra: unknown_fields(o, &ROUTE_KEYS) })
}

fn parse_vehicle(v: &Value) -> Result<SetVehicle, StoreError> {
    let o = v.as_object().ok_or_else(|| invalid("a vehicle is not an object"))?;
    let provider = required_text(o, "provider")?;
    let product = required_text(o, "product")?;
    let blueprint = required_text(o, "blueprint")?;
    if provider.is_empty() || product.is_empty() || blueprint.is_empty() {
        return Err(invalid("a vehicle has an empty provider, product or blueprint"));
    }
    let flipped = match o.get("flipped") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(invalid("a vehicle's \"flipped\" is not true or false")),
    };
    let loaded = match o.get("loaded") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(invalid("a vehicle's \"loaded\" is not true or false")),
    };
    let vehicle = Vehicle { blueprint: BlueprintRef { provider, product, id: blueprint }, flipped };
    Ok(SetVehicle { vehicle, loaded, extra: unknown_fields(o, &VEHICLE_KEYS) })
}

fn required_text(o: &Map<String, Value>, key: &str) -> Result<String, StoreError> {
    match o.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(invalid(format!("the field \"{key}\" is missing or not text"))),
    }
}

fn set_to_value(s: &TrainSet) -> Value {
    let mut o = s.extra.clone();
    o.insert("id".into(), json!(s.id));
    o.insert("name".into(), json!(s.name));
    o.insert("routes".into(), Value::Array(s.routes.iter().map(route_to_value).collect()));
    o.insert("vehicles".into(), Value::Array(s.vehicles.iter().map(vehicle_to_value).collect()));
    Value::Object(o)
}

fn route_to_value(r: &RouteRef) -> Value {
    let mut o = r.extra.clone();
    o.insert("id".into(), json!(r.id));
    o.insert("name".into(), json!(r.name));
    Value::Object(o)
}

fn vehicle_to_value(s: &SetVehicle) -> Value {
    let v = &s.vehicle;
    let mut o = s.extra.clone();
    o.insert("provider".into(), json!(v.blueprint.provider));
    o.insert("product".into(), json!(v.blueprint.product));
    o.insert("blueprint".into(), json!(v.blueprint.id));
    o.insert("flipped".into(), json!(v.flipped));
    if let Some(loaded) = s.loaded {
        o.insert("loaded".into(), json!(loaded));
    }
    Value::Object(o)
}

impl TrainSet {
    /// Start positions at which this set's vehicles stand in `chain`, found from the front, without overlaps.
    /// An empty set matches nowhere.
    pub fn occurrences_in(&self, chain: &[Vehicle]) -> Vec<usize> {
        let needle: Vec<Vehicle> = self.vehicles.iter().map(|v| v.vehicle.clone()).collect();
        occurrences(&needle, chain)
    }
}

/// Comparison key of a vehicle: provider, product and blueprint id without case and with `/` as `\` (the game's
/// paths are Windows paths), plus the flipped flag.
fn vehicle_key(v: &Vehicle) -> VehicleKey {
    let norm = |s: &str| s.to_lowercase().replace('/', "\\");
    (norm(&v.blueprint.provider), norm(&v.blueprint.product), norm(&v.blueprint.id), v.flipped)
}

/// Start positions of `needle` in `chain`. The search goes from the front; after a hit it continues behind it, so
/// hits never overlap. Empty `needle` gives no hits.
pub fn occurrences(needle: &[Vehicle], chain: &[Vehicle]) -> Vec<usize> {
    let needle: Vec<_> = needle.iter().map(vehicle_key).collect();
    matches(&[&needle], chain).into_iter().map(|(i, _)| i).collect()
}

/// Like [`occurrences`], but also finds `needle` standing the other way round (order reversed, every vehicle
/// turned). The flag of a hit is true for that case. A sequence that reads the same both ways counts as forward.
pub fn occurrences_either_way(needle: &[Vehicle], chain: &[Vehicle]) -> Vec<(usize, bool)> {
    let forward: Vec<_> = needle.iter().map(vehicle_key).collect();
    let backward: Vec<_> = forward.iter().rev().cloned().map(|(a, b, c, flipped)| (a, b, c, !flipped)).collect();
    matches(&[&forward, &backward], chain)
}

type VehicleKey = (String, String, String, bool);

/// Non-overlapping hits of any of the equally long `needles`, with the index of the needle as "reversed" flag.
fn matches(needles: &[&[VehicleKey]], chain: &[Vehicle]) -> Vec<(usize, bool)> {
    let n = needles[0].len();
    if n == 0 || n > chain.len() {
        return Vec::new();
    }
    let chain: Vec<_> = chain.iter().map(vehicle_key).collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i + n <= chain.len() {
        match needles.iter().position(|needle| chain[i..i + n] == **needle) {
            Some(which) => {
                found.push((i, which == 1));
                i += n;
            }
            None => i += 1,
        }
    }
    found
}

/// Lower case, `/` as `\`, for both the searched text and the words.
fn search_form(text: &str) -> String {
    text.to_lowercase().replace('/', "\\")
}

/// Lower-cased text the search looks in. Parts are separated by line breaks, which a word never contains.
fn searchable_text(s: &TrainSet) -> String {
    let mut parts = vec![s.name.clone()];
    parts.extend(s.routes.iter().map(|r| r.name.clone()));
    // The full path holds provider, product and blueprint, and lets a pasted path match.
    parts.extend(s.vehicles.iter().map(|v| v.vehicle.blueprint.path()));
    search_form(&parts.join("\n"))
}

/// Every set id may occur only once; the id is what other data refers to.
fn check_unique(sets: &[TrainSet]) -> Result<(), StoreError> {
    let mut seen = HashSet::new();
    for s in sets {
        if !seen.insert(s.id.as_str()) {
            return Err(invalid(format!("two sets share the id {}", s.id)));
        }
    }
    Ok(())
}

/// Writes through a temporary file next to `path` and a rename, so the file is never half written.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let mut tmp = path.as_os_str().to_owned();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    tmp.push(format!(".tmp{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    let result = fs::File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|_| fs::rename(&tmp, path));
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Why an edit was refused. Nothing is changed in that case.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("no train set with the id {0}")]
    NotFound(String),
    #[error("the name is empty")]
    EmptyName,
    #[error("a route has no id")]
    RouteWithoutId,
    #[error("another train set has this name")]
    DuplicateName,
    #[error("a train set needs at least two vehicles")]
    TooFewVehicles,
}

/// Why [`modify`] changed nothing.
#[derive(Debug, thiserror::Error)]
pub enum ModifyError {
    #[error("{0}")]
    Store(#[from] StoreError),
    #[error("{0}")]
    Edit(#[from] EditError),
}

/// Reads the list, applies `edit` and writes it back. Always starts from the file, so a broken file is never
/// overwritten. Returns the list as written and what `edit` returned.
pub fn modify<T>(path: &Path, edit: impl FnOnce(&mut TrainSetList) -> Result<T, EditError>) -> Result<(TrainSetList, T), ModifyError> {
    let mut list = load(path)?;
    let out = edit(&mut list)?;
    save(path, &list)?;
    Ok((list, out))
}

/// Fewest vehicles the editor saves as a set.
pub const MIN_VEHICLES: usize = 2;

/// True for a consist entry that names a fragment (a file in a `PreLoad` folder) instead of one vehicle.
pub fn is_fragment(bp: &BlueprintRef) -> bool {
    bp.path().replace('/', "\\").to_lowercase().contains("\\preload\\")
}

/// The vehicles of an installed fragment; `None` when it cannot be read.
pub fn read_fragment(index: &AssetIndex, bp: &BlueprintRef) -> Option<Vec<Vehicle>> {
    let (_, _, bytes) = crate::vehicle_cache::read_one(index, bp)?;
    let xml = if bytes.starts_with(b"SERZ") { crate::serz_read::to_xml(&bytes).ok()? } else { String::from_utf8_lossy(&bytes).into_owned() };
    Some(parse_consist(&xml)?.vehicles)
}

/// Replaces every fragment entry by its vehicles (fragments inside fragments too). A turned fragment stands the
/// other way round: its order reversed and every vehicle turned. The error is the fragment that could not be read,
/// is empty or contains itself.
pub fn expand_fragments(
    vehicles: &[Vehicle],
    read: &dyn Fn(&BlueprintRef) -> Option<Vec<Vehicle>>,
) -> Result<Vec<Vehicle>, BlueprintRef> {
    let mut failed = None;
    let out = expand(vehicles, read, &mut failed);
    failed.map_or(Ok(out), Err)
}

/// Like [`expand_fragments`], but a fragment that cannot be resolved stays in the list as it is.
pub fn expand_lenient(vehicles: &[Vehicle], read: &dyn Fn(&BlueprintRef) -> Option<Vec<Vehicle>>) -> Vec<Vehicle> {
    expand(vehicles, read, &mut None)
}

/// The vehicles with fragments resolved; `failed` gets the first one that could not be.
fn expand(vehicles: &[Vehicle], read: &dyn Fn(&BlueprintRef) -> Option<Vec<Vehicle>>, failed: &mut Option<BlueprintRef>) -> Vec<Vehicle> {
    fn walk(
        v: &Vehicle,
        read: &dyn Fn(&BlueprintRef) -> Option<Vec<Vehicle>>,
        open: &mut Vec<String>,
        out: &mut Vec<Vehicle>,
        failed: &mut Option<BlueprintRef>,
    ) {
        if !is_fragment(&v.blueprint) {
            out.push(v.clone());
            return;
        }
        let key = search_form(&v.blueprint.path());
        let Some(inner) = read(&v.blueprint).filter(|i| !i.is_empty() && !open.contains(&key)) else {
            failed.get_or_insert_with(|| v.blueprint.clone());
            out.push(v.clone());
            return;
        };
        let start = out.len();
        open.push(key);
        for i in &inner {
            walk(i, read, open, out, failed);
        }
        open.pop();
        if v.flipped {
            out[start..].reverse();
            out[start..].iter_mut().for_each(|x| x.flipped = !x.flipped);
        }
    }
    let (mut out, mut open) = (Vec::new(), Vec::new());
    for v in vehicles {
        walk(v, read, &mut open, &mut out, failed);
    }
    out
}

fn clean_name(name: &str) -> Result<String, EditError> {
    let t = name.trim();
    if t.is_empty() {
        Err(EditError::EmptyName)
    } else {
        Ok(t.to_string())
    }
}

impl TrainSetList {
    pub fn get(&self, id: &str) -> Option<&TrainSet> {
        self.sets.iter().find(|s| s.id == id)
    }

    fn position(&self, id: &str) -> Result<usize, EditError> {
        self.sets.iter().position(|s| s.id == id).ok_or_else(|| EditError::NotFound(id.to_string()))
    }

    /// A new id that no set in the list has.
    pub fn fresh_id(&self) -> String {
        let mut rng = Rng::from_time();
        loop {
            let id = rng.guid();
            if self.get(&id).is_none() {
                return id;
            }
        }
    }

    /// Adds a set at the end, for all routes, and returns its id. The name is trimmed and must not be empty.
    pub fn add(&mut self, name: &str, vehicles: Vec<SetVehicle>) -> Result<String, EditError> {
        let name = clean_name(name)?;
        let id = self.fresh_id();
        self.sets.push(TrainSet { id: id.clone(), name, routes: Vec::new(), vehicles, extra: Map::new() });
        Ok(id)
    }

    /// True when a set other than `except` has this name.
    pub fn name_taken(&self, name: &str, except: Option<&str>) -> bool {
        self.sets.iter().any(|s| Some(s.id.as_str()) != except && s.name == name.trim())
    }

    /// `base`, or with the first free number behind it.
    pub fn unique_name(&self, base: &str) -> String {
        let base = base.trim();
        let mut name = base.to_string();
        let mut n = 2;
        while self.name_taken(&name, None) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }

    /// What the editor saves: a new set (`id` = `None`) or name, routes and vehicles of an existing one, whose
    /// unknown fields stay. The name must be new and there must be [`MIN_VEHICLES`]. Returns the id.
    pub fn put(&mut self, id: Option<&str>, name: &str, routes: Vec<RouteRef>, vehicles: Vec<SetVehicle>) -> Result<String, EditError> {
        let name = clean_name(name)?;
        if self.name_taken(&name, id) {
            return Err(EditError::DuplicateName);
        }
        if vehicles.len() < MIN_VEHICLES {
            return Err(EditError::TooFewVehicles);
        }
        if routes.iter().any(|r| r.id.trim().is_empty()) {
            return Err(EditError::RouteWithoutId);
        }
        let id = match id {
            Some(id) => {
                let i = self.position(id)?;
                self.sets[i].name = name;
                self.sets[i].vehicles = vehicles;
                id.to_string()
            }
            None => self.add(&name, vehicles)?,
        };
        self.set_routes(&id, routes)?;
        Ok(id)
    }

    /// Changes the name only. The id stays, so references to the set stay valid.
    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), EditError> {
        let name = clean_name(name)?;
        let i = self.position(id)?;
        self.sets[i].name = name;
        Ok(())
    }

    /// Copies a set right after the original: new id, same vehicles and routes, under `name` (the caller words it,
    /// so it can be translated). Returns the new id.
    pub fn duplicate(&mut self, id: &str, name: &str) -> Result<String, EditError> {
        let name = clean_name(name)?;
        let i = self.position(id)?;
        let new_id = self.fresh_id();
        let mut copy = self.sets[i].clone();
        copy.id = new_id.clone();
        copy.name = name;
        self.sets.insert(i + 1, copy);
        Ok(new_id)
    }

    pub fn delete(&mut self, id: &str) -> Result<(), EditError> {
        let i = self.position(id)?;
        self.sets.remove(i);
        Ok(())
    }

    /// The sets in the order for one route: first those listed for it, then those for all routes, then the rest.
    /// Inside each group the order is by name (case ignored), and sets with the same name keep their list order.
    pub fn sorted_for_route(&self, route_id: &str) -> Vec<&TrainSet> {
        let rank = |s: &TrainSet| -> u8 {
            if s.is_listed_for(route_id) {
                0
            } else if s.applies_to_all() {
                1
            } else {
                2
            }
        };
        let mut sets: Vec<&TrainSet> = self.sets.iter().collect();
        sets.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        sets
    }

    /// Sets that contain every word of `query`, ignoring case, in list order. A word counts where it occurs in the
    /// name, a route name, or a vehicle's provider, product or blueprint id. Words may come from different fields.
    /// An empty query matches every set.
    pub fn search(&self, query: &str) -> Vec<&TrainSet> {
        filter_by(self.sets.iter().collect(), query)
    }

    /// Like [`Self::search`], but a word may also stand in the readable name the caller gives a vehicle.
    pub fn search_named(&self, query: &str, name_of: &dyn Fn(&BlueprintRef) -> String) -> Vec<&TrainSet> {
        let words: Vec<String> = query.split_whitespace().map(search_form).collect();
        let text = |s: &TrainSet| {
            let names: Vec<String> = s.vehicles.iter().map(|v| name_of(&v.vehicle.blueprint)).collect();
            format!("{}\n{}", searchable_text(s), search_form(&names.join("\n")))
        };
        self.sets.iter().filter(|s| { let t = text(s); words.iter().all(|w| t.contains(w.as_str())) }).collect()
    }

    /// The picker of one route: the hits of [`Self::search`] in the order of [`Self::sorted_for_route`].
    pub fn search_for_route(&self, route_id: &str, query: &str) -> Vec<&TrainSet> {
        filter_by(self.sorted_for_route(route_id), query)
    }

    /// Ties the set to these routes; an empty list means all routes. An entry without an id is refused, as dropping
    /// it could widen the set to all routes. A route listed twice (GUID, case ignored) is kept once, the first time.
    /// A route the set already had keeps its unknown fields.
    pub fn set_routes(&mut self, id: &str, routes: Vec<RouteRef>) -> Result<(), EditError> {
        let i = self.position(id)?;
        if routes.iter().any(|r| r.id.trim().is_empty()) {
            return Err(EditError::RouteWithoutId);
        }
        let mut kept: Vec<RouteRef> = Vec::new();
        for mut r in routes {
            if kept.iter().any(|k| k.id.eq_ignore_ascii_case(&r.id)) {
                continue;
            }
            if let Some(old) = self.sets[i].routes.iter().find(|o| o.id.eq_ignore_ascii_case(&r.id)) {
                for (key, value) in &old.extra {
                    r.extra.entry(key.clone()).or_insert_with(|| value.clone());
                }
            }
            kept.push(r);
        }
        self.sets[i].routes = kept;
        Ok(())
    }
}

/// Keeps the sets that contain every word of `query`, without changing their order.
fn filter_by<'a>(mut sets: Vec<&'a TrainSet>, query: &str) -> Vec<&'a TrainSet> {
    let words: Vec<String> = query.split_whitespace().map(search_form).collect();
    sets.retain(|s| {
        let text = searchable_text(s);
        words.iter().all(|w| text.contains(w.as_str()))
    });
    sets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vehicle(provider: &str, product: &str, id: &str, flipped: bool) -> Vehicle {
        Vehicle {
            blueprint: BlueprintRef { provider: provider.into(), product: product.into(), id: id.into() },
            flipped,
        }
    }

    fn set(name: &str, routes: &[&str]) -> TrainSet {
        TrainSet {
            id: format!("id-{name}"),
            name: name.into(),
            routes: routes.iter().map(|r| route(r, "")).collect(),
            vehicles: vec![vehicle("P", "Loco", "loco.xml", false).into()],
            extra: Map::new(),
        }
    }

    /// A fresh, empty folder for one test.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ts_train_sets_{}_{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample() -> TrainSetList {
        let mut mixed = set("mixed", &[]);
        mixed.name = "Triebzug mit Wagen".into();
        mixed.vehicles = vec![vehicle("A", "Train", "front.xml", false).into(), vehicle("B", "Wagon", "rear.xml", true).into()];
        let mut tied = set("tied", &["AAAA-1111"]);
        tied.routes[0].name = "Strecke Eins".into();
        TrainSetList { sets: vec![mixed, tied], extra: Map::new() }
    }

    #[test]
    fn set_without_routes_applies_to_all() {
        let s = set("all", &[]);
        assert!(s.applies_to_all());
        assert!(!s.is_listed_for("{ABC}"));
    }

    #[test]
    fn listed_route_matches_ignoring_case_only() {
        let s = set("some", &["AAAA-1111", "bbbb-2222"]);
        assert!(!s.applies_to_all());
        assert!(s.is_listed_for("aaaa-1111"));
        assert!(s.is_listed_for("BBBB-2222"));
        assert!(!s.is_listed_for("cccc-3333"));
        assert!(!s.is_listed_for(""));
    }

    #[test]
    fn vehicles_keep_their_order_and_flip_flag() {
        let l = sample();
        let mixed = &l.sets[0];
        assert_eq!(mixed.vehicles[0].vehicle.blueprint.product, "Train");
        assert_eq!(mixed.vehicles[1].vehicle.blueprint.provider, "B");
        assert!(mixed.vehicles[1].vehicle.flipped);
        assert_eq!(mixed.vehicles[1].vehicle.blueprint.path(), "B\\Wagon\\rear.xml");
    }

    #[test]
    fn new_list_is_empty() {
        let l = TrainSetList::default();
        assert!(l.sets.is_empty());
        assert!(l.extra.is_empty());
    }

    #[test]
    fn save_then_load_gives_the_same_list() {
        let dir = scratch("round_trip");
        let path = file_in(&dir);
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path).unwrap(), sample());
    }

    #[test]
    fn missing_file_is_an_empty_list() {
        let dir = scratch("missing");
        assert_eq!(load(&file_in(&dir)).unwrap(), TrainSetList::default());
    }

    #[test]
    fn broken_file_is_an_error_and_is_not_overwritten() {
        let dir = scratch("broken");
        let path = file_in(&dir);
        for bad in ["", "{ nicht json", "[1,2]", "{\"version\":1}", "{\"version\":1,\"sets\":5}"] {
            fs::write(&path, bad).unwrap();
            assert!(matches!(load(&path), Err(StoreError::Invalid(_))), "{bad}");
            assert!(save(&path, &sample()).is_err(), "{bad}");
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }

    #[test]
    fn unknown_format_version_is_not_read_or_overwritten() {
        let dir = scratch("version");
        let path = file_in(&dir);
        fs::write(&path, "{\"version\":2,\"sets\":[]}").unwrap();
        assert!(matches!(load(&path), Err(StoreError::Invalid(_))));
        assert!(save(&path, &TrainSetList::default()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"version\":2,\"sets\":[]}");
    }

    #[test]
    fn unknown_fields_survive_a_save() {
        let dir = scratch("unknown");
        let path = file_in(&dir);
        fs::write(
            &path,
            r#"{"version":1,"note":"von morgen","sets":[{"id":"x","name":"X","color":"rot","vehicles":[]}]}"#,
        )
        .unwrap();
        let mut l = load(&path).unwrap();
        assert_eq!(l.extra.get("note").and_then(|v| v.as_str()), Some("von morgen"));
        assert_eq!(l.sets[0].extra.get("color").and_then(|v| v.as_str()), Some("rot"));
        l.sets[0].name = "Neu".into();
        save(&path, &l).unwrap();
        let again = load(&path).unwrap();
        assert_eq!(again.extra.get("note").and_then(|v| v.as_str()), Some("von morgen"));
        assert_eq!(again.sets[0].extra.get("color").and_then(|v| v.as_str()), Some("rot"));
        assert_eq!(again.sets[0].name, "Neu");
    }

    #[test]
    fn save_replaces_the_old_file_and_leaves_no_temp_file() {
        let dir = scratch("atomic");
        let path = file_in(&dir);
        save(&path, &sample()).unwrap();
        save(&path, &TrainSetList::default()).unwrap();
        assert_eq!(load(&path).unwrap(), TrainSetList::default());
        let names: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec![FILE_NAME.to_string()]);
    }

    #[test]
    fn missing_optional_fields_take_their_defaults() {
        let text = r#"{"version":1,"sets":[{"id":"x","name":"X","vehicles":[{"provider":"P","product":"Q","blueprint":"b.xml"}]}]}"#;
        let l = parse(text).unwrap();
        assert!(l.sets[0].applies_to_all());
        assert!(!l.sets[0].vehicles[0].vehicle.flipped);
    }

    #[test]
    fn duplicate_ids_are_refused_on_read_and_write() {
        let text = r#"{"version":1,"sets":[{"id":"x","name":"A","vehicles":[]},{"id":"x","name":"B","vehicles":[]}]}"#;
        assert!(matches!(parse(text), Err(StoreError::Invalid(_))));
        let dir = scratch("dup");
        let l = TrainSetList { sets: vec![set("a", &[]), set("a", &[])], extra: Map::new() };
        assert!(save(&file_in(&dir), &l).is_err());
        assert!(!file_in(&dir).exists());
    }

    #[test]
    fn bad_vehicle_fields_are_refused() {
        let text = r#"{"version":1,"sets":[{"id":"x","name":"A","vehicles":[{"provider":"P","product":"","blueprint":"b"}]}]}"#;
        assert!(matches!(parse(text), Err(StoreError::Invalid(_))));
        let text = r#"{"version":1,"sets":[{"id":"x","name":"A","vehicles":[{"provider":"P","product":"Q","blueprint":"b","flipped":"ja"}]}]}"#;
        assert!(matches!(parse(text), Err(StoreError::Invalid(_))));
    }

    fn route(id: &str, name: &str) -> RouteRef {
        RouteRef { id: id.into(), name: name.into(), extra: Map::new() }
    }

    #[test]
    fn add_gives_a_new_id_and_trims_the_name() {
        let mut l = TrainSetList::default();
        let first = l.add("  Triebzug  ", vec![vehicle("A", "Train", "t.xml", false).into()]).unwrap();
        let second = l.add("Zweiter", Vec::new()).unwrap();
        assert_ne!(first, second);
        assert_eq!(l.get(&first).unwrap().name, "Triebzug");
        assert!(l.get(&first).unwrap().applies_to_all());
        assert_eq!(l.get(&first).unwrap().vehicles.len(), 1);
        assert!(l.get(&second).unwrap().vehicles.is_empty());
        assert_eq!(l.add("   ", Vec::new()), Err(EditError::EmptyName));
        assert_eq!(l.sets.len(), 2);
    }

    #[test]
    fn many_fresh_ids_are_unique() {
        let mut l = TrainSetList::default();
        for i in 0..200 {
            l.add(&format!("Set {i}"), Vec::new()).unwrap();
        }
        let mut ids: Vec<&str> = l.sets.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 200);
    }

    #[test]
    fn rename_keeps_the_id() {
        let mut l = sample();
        let id = l.sets[0].id.clone();
        l.rename(&id, " Neuer Name ").unwrap();
        assert_eq!(l.get(&id).unwrap().name, "Neuer Name");
        assert_eq!(l.rename(&id, "  "), Err(EditError::EmptyName));
        assert_eq!(l.get(&id).unwrap().name, "Neuer Name");
        assert_eq!(l.rename("gibt-es-nicht", "x"), Err(EditError::NotFound("gibt-es-nicht".into())));
    }

    #[test]
    fn duplicate_copies_everything_but_the_id_and_sits_next_to_the_original() {
        let mut l = sample();
        l.sets[1].extra.insert("color".into(), json!("rot"));
        let original = l.sets[1].clone();
        let new_id = l.duplicate(&original.id, " Zweitexemplar ").unwrap();
        assert_eq!(l.sets.len(), 3);
        assert_eq!(l.sets[2].id, new_id);
        assert_ne!(new_id, original.id);
        assert_eq!(l.sets[2].name, "Zweitexemplar");
        assert_eq!(l.sets[2].routes, original.routes);
        assert_eq!(l.sets[2].vehicles, original.vehicles);
        assert_eq!(l.sets[2].extra, original.extra);
        assert_eq!(l.sets[1], original);
        assert_eq!(l.duplicate("gibt-es-nicht", "x"), Err(EditError::NotFound("gibt-es-nicht".into())));
    }

    #[test]
    fn delete_removes_only_that_set() {
        let mut l = sample();
        let keep = l.sets[1].clone();
        let id = l.sets[0].id.clone();
        l.delete(&id).unwrap();
        assert_eq!(l.sets, vec![keep]);
        assert_eq!(l.delete(&id), Err(EditError::NotFound(id.clone())));
    }

    #[test]
    fn set_routes_replaces_the_list_and_drops_duplicates() {
        let mut l = sample();
        let id = l.sets[0].id.clone();
        l.set_routes(&id, vec![route("AAAA-1", "Eins"), route("aaaa-1", "Eins doppelt"), route("BBBB-2", "Zwei")]).unwrap();
        let s = l.get(&id).unwrap();
        assert_eq!(s.routes, vec![route("AAAA-1", "Eins"), route("BBBB-2", "Zwei")]);
        assert!(!s.applies_to_all());
        l.set_routes(&id, Vec::new()).unwrap();
        assert!(l.get(&id).unwrap().applies_to_all());
        assert_eq!(l.set_routes("gibt-es-nicht", Vec::new()), Err(EditError::NotFound("gibt-es-nicht".into())));
    }

    fn named(id: &str, name: &str, routes: &[&str]) -> TrainSet {
        TrainSet {
            id: id.into(),
            name: name.into(),
            routes: routes.iter().map(|r| route(r, "")).collect(),
            vehicles: Vec::new(),
            extra: Map::new(),
        }
    }

    fn ids(v: &[&TrainSet]) -> Vec<String> {
        v.iter().map(|s| s.id.clone()).collect()
    }

    #[test]
    fn sorted_for_route_puts_listed_then_all_then_other_routes() {
        let l = TrainSetList {
            sets: vec![
                named("other", "Anderes", &["ZZZZ"]),
                named("all2", "Zeta", &[]),
                named("mine", "Mine", &["AAAA"]),
                named("both", "Beide", &["ZZZZ", "aaaa"]),
                named("all1", "alpha", &[]),
            ],
            extra: Map::new(),
        };
        // Route GUID given in other case than stored.
        let got = ids(&l.sorted_for_route("aaaa"));
        assert_eq!(got, vec!["both", "mine", "all1", "all2", "other"]);
    }

    #[test]
    fn sorted_for_route_orders_by_name_ignoring_case_and_keeps_ties_in_list_order() {
        let l = TrainSetList {
            sets: vec![named("b", "beta", &[]), named("a", "Alpha", &[]), named("c", "BETA", &[]), named("d", "alpha", &[])],
            extra: Map::new(),
        };
        assert_eq!(ids(&l.sorted_for_route("X")), vec!["a", "d", "b", "c"]);
    }

    #[test]
    fn sorted_for_route_of_empty_list_is_empty() {
        assert!(TrainSetList::default().sorted_for_route("X").is_empty());
    }

    fn names(v: &[&TrainSet]) -> Vec<String> {
        v.iter().map(|s| s.name.clone()).collect()
    }

    fn search_list() -> TrainSetList {
        let mut l = sample();
        let mut muell = named("m", "Müller Zug", &[]);
        muell.vehicles = vec![vehicle("Bahn-Anbieter", "Ellok Blau", "ellok.xml", false).into()];
        l.sets.push(muell);
        l
    }

    #[test]
    fn search_with_no_words_matches_all() {
        let l = search_list();
        assert_eq!(names(&l.search("")), names(&l.search("   ")));
        assert_eq!(l.search("").len(), 3);
    }

    #[test]
    fn search_ignores_case() {
        let l = search_list();
        assert_eq!(names(&l.search("TRIEBZUG")), vec!["Triebzug mit Wagen"]);
        assert_eq!(names(&l.search("müller")), vec!["Müller Zug"]);
        assert_eq!(names(&l.search("MÜLLER")), vec!["Müller Zug"]);
    }

    #[test]
    fn every_word_must_match_but_they_may_come_from_different_fields() {
        let l = search_list();
        // "Triebzug" is in the name, "Wagen" is a vehicle product.
        assert_eq!(names(&l.search("triebzug wagen")), vec!["Triebzug mit Wagen"]);
        assert!(l.search("triebzug ellok").is_empty());
        assert!(l.search("wagen bahn-anbieter").is_empty());
    }

    #[test]
    fn search_finds_provider_product_blueprint_and_route_names() {
        let l = search_list();
        assert_eq!(names(&l.search("bahn-anbieter")), vec!["Müller Zug"]);
        assert_eq!(names(&l.search("ellok.xml")), vec!["Müller Zug"]);
        assert_eq!(names(&l.search("eins")), vec!["tied"]);
        assert_eq!(names(&l.search("front.xml")), vec!["Triebzug mit Wagen"]);
    }

    #[test]
    fn search_without_a_hit_is_empty_and_keeps_list_order() {
        let l = search_list();
        assert!(l.search("gibt-es-nicht").is_empty());
        assert_eq!(names(&l.search("zug")), vec!["Triebzug mit Wagen", "Müller Zug"]);
    }

    fn chain_of(items: &[(&str, bool)]) -> Vec<Vehicle> {
        items.iter().map(|(p, f)| vehicle(p, "Wagen", "w.xml", *f)).collect()
    }

    #[test]
    fn occurrence_at_start_middle_and_end() {
        let needle = chain_of(&[("A", false), ("B", false)]);
        assert_eq!(occurrences(&needle, &chain_of(&[("A", false), ("B", false), ("C", false)])), vec![0]);
        assert_eq!(occurrences(&needle, &chain_of(&[("C", false), ("A", false), ("B", false), ("C", false)])), vec![1]);
        assert_eq!(occurrences(&needle, &chain_of(&[("C", false), ("A", false), ("B", false)])), vec![1]);
        assert_eq!(occurrences(&needle, &chain_of(&[("A", false), ("C", false)])), Vec::<usize>::new());
    }

    #[test]
    fn hits_do_not_overlap() {
        let aa = chain_of(&[("A", false), ("A", false)]);
        let four = chain_of(&[("A", false), ("A", false), ("A", false), ("A", false)]);
        assert_eq!(occurrences(&aa, &four), vec![0, 2]);
        // ABA in ABABA: the second hit would start at 2, which overlaps the first hit at 0.
        let aba = chain_of(&[("A", false), ("B", false), ("A", false)]);
        let ababa = chain_of(&[("A", false), ("B", false), ("A", false), ("B", false), ("A", false)]);
        assert_eq!(occurrences(&aba, &ababa), vec![0]);
    }

    #[test]
    fn flipped_flag_must_match() {
        let needle = chain_of(&[("A", true)]);
        assert!(occurrences(&needle, &chain_of(&[("A", false)])).is_empty());
        assert_eq!(occurrences(&needle, &chain_of(&[("A", true)])), vec![0]);
    }

    #[test]
    fn provider_must_match_and_case_and_slashes_do_not_matter() {
        let needle = vec![vehicle("Prov", "Wagen", "dir/w.xml", false)];
        assert!(occurrences(&needle, &chain_of(&[("Other", false)])).is_empty());
        let same = vec![vehicle("PROV", "wagen", "DIR\\W.XML", false)];
        assert_eq!(occurrences(&needle, &same), vec![0]);
    }

    #[test]
    fn empty_or_too_long_needle_gives_no_hits() {
        let chain = chain_of(&[("A", false), ("B", false)]);
        assert!(occurrences(&[], &chain).is_empty());
        assert!(occurrences(&chain_of(&[("A", false), ("B", false), ("C", false)]), &chain).is_empty());
        assert!(occurrences(&chain, &[]).is_empty());
    }

    #[test]
    fn set_finds_its_own_vehicles_in_a_chain() {
        let mut s = set("m", &[]);
        s.vehicles = chain_of(&[("Loco", false), ("Wagen", true)]).into_iter().map(SetVehicle::from).collect();
        let chain = chain_of(&[("Loco", false), ("Wagen", true), ("Loco", false), ("Wagen", true)]);
        assert_eq!(s.occurrences_in(&chain), vec![0, 2]);
        assert!(s.occurrences_in(&chain_of(&[("Loco", false)])).is_empty());
    }

    #[test]
    fn edits_survive_a_save_and_load() {
        let dir = scratch("edits");
        let path = file_in(&dir);
        let mut l = TrainSetList::default();
        let id = l.add("Alt", Vec::new()).unwrap();
        l.rename(&id, "Neu").unwrap();
        l.set_routes(&id, vec![route("CCCC-3", "Drei")]).unwrap();
        save(&path, &l).unwrap();
        assert_eq!(load(&path).unwrap(), l);
    }

    fn one_vehicle_list(provider: &str) -> TrainSetList {
        let mut s = set("v", &[]);
        s.vehicles = vec![vehicle(provider, "Q", "w.xml", false).into()];
        TrainSetList { sets: vec![s], extra: Map::new() }
    }

    #[test]
    fn loading_state_survives_save_and_duplicate() {
        let dir = scratch("loaded");
        let path = file_in(&dir);
        let mut l = one_vehicle_list("P");
        let base = l.sets[0].vehicles[0].clone();
        l.sets[0].vehicles = [Some(true), Some(false), None]
            .into_iter()
            .map(|loaded| SetVehicle { loaded, ..base.clone() })
            .collect();
        save(&path, &l).unwrap();
        let mut back = load(&path).unwrap();
        assert_eq!(back, l);
        // "Not given" is not written at all.
        assert_eq!(fs::read_to_string(&path).unwrap().matches("\"loaded\"").count(), 2);
        let id = back.sets[0].id.clone();
        back.duplicate(&id, "Kopie").unwrap();
        assert_eq!(back.sets[1].vehicles, l.sets[0].vehicles);
    }

    #[test]
    fn loading_state_null_is_not_given_and_text_is_refused() {
        let text = |v: &str| {
            format!(r#"{{"version":1,"sets":[{{"id":"x","name":"X","vehicles":[{{"provider":"P","product":"Q","blueprint":"b","loaded":{v}}}]}}]}}"#)
        };
        assert_eq!(parse(&text("null")).unwrap().sets[0].vehicles[0].loaded, None);
        assert!(matches!(parse(&text("\"ja\"")), Err(StoreError::Invalid(_))));
    }

    #[test]
    fn unknown_vehicle_and_route_fields_survive_save_and_route_edits() {
        let dir = scratch("unknown_nested");
        let path = file_in(&dir);
        fs::write(
            &path,
            r#"{"version":1,"sets":[{"id":"x","name":"X","routes":[{"id":"AAAA","name":"Alt","note":1}],
            "vehicles":[{"provider":"P","product":"Q","blueprint":"b.xml","number":"4711"}]}]}"#,
        )
        .unwrap();
        let mut l = load(&path).unwrap();
        l.set_routes("x", vec![route("aaaa", "Neu"), route("BBBB", "Zwei")]).unwrap();
        save(&path, &l).unwrap();
        let again = load(&path).unwrap();
        assert_eq!(again.sets[0].routes[0].name, "Neu");
        assert_eq!(again.sets[0].routes[0].extra.get("note"), Some(&json!(1)));
        assert_eq!(again.sets[0].vehicles[0].extra.get("number"), Some(&json!("4711")));
    }

    #[test]
    fn a_list_that_could_not_be_read_back_is_not_written() {
        let dir = scratch("self_check");
        let path = file_in(&dir);
        save(&path, &sample()).unwrap();
        let before = fs::read_to_string(&path).unwrap();
        let mut empty_set_id = sample();
        empty_set_id.sets[0].id.clear();
        let mut empty_route_id = sample();
        empty_route_id.sets[1].routes[0].id.clear();
        for bad in [one_vehicle_list(""), empty_set_id, empty_route_id] {
            assert!(matches!(save(&path, &bad), Err(StoreError::Invalid(_))));
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
        }
    }

    #[test]
    fn a_byte_order_mark_is_accepted() {
        let dir = scratch("bom");
        let path = file_in(&dir);
        fs::write(&path, "\u{feff}{\"version\":1,\"sets\":[]}").unwrap();
        assert_eq!(load(&path).unwrap(), TrainSetList::default());
        save(&path, &sample()).unwrap();
    }

    #[test]
    fn a_route_without_an_id_is_refused_and_changes_nothing() {
        let mut l = sample();
        let before = l.clone();
        let id = l.sets[1].id.clone();
        assert_eq!(l.set_routes(&id, vec![route(" ", "leer")]), Err(EditError::RouteWithoutId));
        assert_eq!(l, before);
    }

    #[test]
    fn search_for_route_keeps_the_route_order() {
        let l = TrainSetList {
            sets: vec![named("other", "Zug C", &["ZZZZ"]), named("all", "Zug B", &[]), named("mine", "Zug D", &["AAAA"]), named("no", "Lok", &[])],
            extra: Map::new(),
        };
        assert_eq!(ids(&l.search_for_route("aaaa", "zug")), vec!["mine", "all", "other"]);
        assert_eq!(l.search_for_route("aaaa", "").len(), 4);
    }

    #[test]
    fn search_accepts_a_pasted_path_with_either_slash() {
        let l = search_list();
        assert_eq!(names(&l.search("A\\Train\\front.xml")), vec!["Triebzug mit Wagen"]);
        assert_eq!(names(&l.search("A/Train/front.xml")), vec!["Triebzug mit Wagen"]);
    }

    #[test]
    fn matching_ignores_umlaut_case() {
        let a = vec![vehicle("Ä", "Wagen", "w.xml", false)];
        let b = vec![vehicle("ä", "Wagen", "w.xml", false)];
        assert_eq!(occurrences(&a, &b), vec![0]);
    }

    #[test]
    fn loading_state_and_unknown_fields_do_not_matter_for_matching() {
        let mut s = set("m", &[]);
        s.vehicles[0].loaded = Some(true);
        s.vehicles[0].extra.insert("number".into(), json!("1"));
        assert_eq!(s.occurrences_in(&[vehicle("P", "Loco", "loco.xml", false)]), vec![0]);
    }

    #[test]
    fn reversed_sequences_are_found_with_vehicles_turned() {
        let needle = chain_of(&[("A", false), ("B", true)]);
        let chain = chain_of(&[("A", false), ("B", true), ("B", false), ("A", true)]);
        assert_eq!(occurrences_either_way(&needle, &chain), vec![(0, false), (2, true)]);
        // Reversed order without turning the vehicles is a different train.
        assert!(occurrences_either_way(&needle, &chain_of(&[("B", true), ("A", false)])).is_empty());
        // Symmetric pair: reads the same both ways and counts as forward.
        let pair = chain_of(&[("A", false), ("A", true)]);
        assert_eq!(occurrences_either_way(&pair, &pair), vec![(0, false)]);
        assert!(occurrences_either_way(&[], &chain).is_empty());
    }

    fn two() -> Vec<SetVehicle> {
        vec![vehicle("P", "Loco", "a.xml", false).into(), vehicle("P", "Wagon", "b.xml", false).into()]
    }

    #[test]
    fn put_adds_and_updates_and_keeps_unknown_fields() {
        let mut l = TrainSetList::default();
        let id = l.put(None, " Zug ", vec![route("AAAA", "Eins")], two()).unwrap();
        l.sets[0].extra.insert("color".into(), json!("rot"));
        l.sets[0].routes[0].extra.insert("note".into(), json!(1));
        let mut vehicles = l.sets[0].vehicles.clone();
        vehicles.reverse();
        assert_eq!(l.put(Some(&id), "Zug", vec![route("aaaa", "Neu")], vehicles.clone()), Ok(id.clone()));
        assert_eq!(l.sets.len(), 1);
        assert_eq!(l.sets[0].vehicles, vehicles);
        assert_eq!(l.sets[0].extra.get("color"), Some(&json!("rot")));
        assert_eq!(l.sets[0].routes[0].extra.get("note"), Some(&json!(1)));
    }

    #[test]
    fn put_refuses_bad_sets_and_changes_nothing() {
        let mut l = TrainSetList::default();
        l.put(None, "Zug", Vec::new(), two()).unwrap();
        let before = l.clone();
        assert_eq!(l.put(None, " Zug", Vec::new(), two()), Err(EditError::DuplicateName));
        assert_eq!(l.put(None, "  ", Vec::new(), two()), Err(EditError::EmptyName));
        assert_eq!(l.put(None, "B", Vec::new(), two()[..1].to_vec()), Err(EditError::TooFewVehicles));
        assert_eq!(l.put(None, "B", vec![route("", "x")], two()), Err(EditError::RouteWithoutId));
        assert_eq!(l.put(Some("weg"), "B", Vec::new(), two()), Err(EditError::NotFound("weg".into())));
        assert_eq!(l, before);
        assert_eq!(l.unique_name("Zug"), "Zug 2");
        assert_eq!(l.unique_name("Frei"), "Frei");
    }

    #[test]
    fn modify_writes_the_change_and_leaves_a_broken_file_alone() {
        let dir = scratch("modify");
        let path = file_in(&dir);
        let (list, _) = modify(&path, |l| l.put(None, "Zug", Vec::new(), two())).unwrap();
        assert_eq!(load(&path).unwrap(), list);
        assert!(matches!(modify(&path, |l| l.delete("weg")), Err(ModifyError::Edit(_))));
        assert_eq!(load(&path).unwrap(), list);
        fs::write(&path, "kaputt").unwrap();
        assert!(matches!(modify(&path, |l| l.add("x", Vec::new())), Err(ModifyError::Store(_))));
        assert_eq!(fs::read_to_string(&path).unwrap(), "kaputt");
    }

    #[test]
    fn fragments_are_replaced_by_their_vehicles() {
        let frag = |id: &str, flipped| vehicle("P", "Q", &format!("PreLoad\\{id}.xml"), flipped);
        let read = |b: &BlueprintRef| match b.id.as_str() {
            "PreLoad\\ab.xml" => Some(vec![vehicle("P", "Q", "a", false), vehicle("P", "Q", "b", true)]),
            "PreLoad\\nest.xml" => Some(vec![frag("ab", true)]),
            "PreLoad\\self.xml" => Some(vec![frag("self", false)]),
            _ => None,
        };
        let plain = vehicle("P", "Q", "x", false);
        let got = expand_fragments(&[plain.clone(), frag("ab", false), frag("ab", true)], &read).unwrap();
        let brief = |v: &[Vehicle]| v.iter().map(|x| (x.blueprint.id.clone(), x.flipped)).collect::<Vec<_>>();
        let want = [("x", false), ("a", false), ("b", true), ("b", false), ("a", true)];
        assert_eq!(brief(&got), want.map(|(a, f)| (a.to_string(), f)).to_vec());
        let nested = expand_fragments(&[frag("nest", false)], &read).unwrap();
        assert_eq!(brief(&nested), vec![("b".to_string(), false), ("a".to_string(), true)]);
        assert_eq!(expand_fragments(&[frag("self", false)], &read), Err(frag("self", false).blueprint));
        assert_eq!(expand_fragments(&[frag("weg", false)], &read), Err(frag("weg", false).blueprint));
    }

    /// The first list of an empty set must not be narrowed to some class.
    #[test]
    fn an_empty_blueprint_has_no_class() {
        let empty = BlueprintRef { provider: String::new(), product: String::new(), id: String::new() };
        assert_eq!(crate::vehicle_cache::guess_class(&empty), crate::vehicle_cache::VehicleClass::Unknown);
    }

    #[test]
    fn search_named_also_finds_readable_names() {
        let l = search_list();
        let name = |b: &BlueprintRef| if b.id == "ellok.xml" { "Baureihe Hundert".to_string() } else { String::new() };
        assert_eq!(names(&l.search_named("hundert müller", &name)), vec!["Müller Zug"]);
        assert_eq!(l.search_named("", &name).len(), 3);
        assert!(l.search_named("zweihundert", &name).is_empty());
    }
}
