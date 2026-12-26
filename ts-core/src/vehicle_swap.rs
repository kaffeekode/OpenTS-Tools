//! Finding and replacing the rail vehicles of a scenario: which vehicles are missing, which installed vehicles could
//! replace them (ranked by similarity), and swapping a chosen set of vehicles in one write.
//!
//! "Missing" means: the vehicle's blueprint `Assets\<Provider>\<Product>\<BlueprintID>` is in the [`AssetIndex`] neither
//! as a loose file nor as an entry of an `.ap` archive, under the id as written (`.xml`) nor under its compiled name
//! (`.bin`). Case and `/` versus `\` do not matter (see [`crate::missing_blueprints`]).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use crate::assets::{normalize, AssetIndex};
use crate::route::BlueprintRef;
use crate::scenario_consists::{self as scc, ScenarioConsist, VehicleKind};
use crate::swap_fixup::{BlueprintInfo, PlayerChange, PropsChange};

/// Whether the blueprint is installed (loose or in an `.ap`, as `.xml` or `.bin`, any case).
pub fn is_installed(bp: &BlueprintRef, index: &AssetIndex) -> bool {
    crate::compiled_alternatives(&bp.path()).iter().any(|p| index.contains_exact(p))
}

/// Why a blueprint is missing, from the outside in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingReason {
    /// No file at all below `Assets\<Provider>`.
    Provider,
    /// The provider exists, but nothing below `Assets\<Provider>\<Product>`.
    Product,
    /// The product exists, only this file is not there.
    File,
}

pub fn missing_reason(bp: &BlueprintRef, index: &AssetIndex) -> MissingReason {
    if !index.has_folder(&bp.provider) {
        MissingReason::Provider
    } else if !index.has_folder(&format!("{}\\{}", bp.provider, bp.product)) {
        MissingReason::Product
    } else {
        MissingReason::File
    }
}

/// One distinct missing blueprint of a scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct MissingGroup {
    /// Spelling of the first occurrence.
    pub blueprint: BlueprintRef,
    pub kind: VehicleKind,
    /// Number of vehicles using it.
    pub vehicles: usize,
    /// Consists (`ScenarioConsist::index`) that use it, ascending.
    pub consists: Vec<usize>,
}

/// The distinct missing vehicle blueprints of the consists (compared like the game: case and slashes ignored), most
/// used first. `missing` decides per blueprint, e.g. `|b| !is_installed(b, index)`.
pub fn missing_groups(consists: &[ScenarioConsist], missing: impl Fn(&BlueprintRef) -> bool) -> Vec<MissingGroup> {
    let mut known: HashMap<String, bool> = HashMap::new();
    let mut groups: Vec<MissingGroup> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for c in consists {
        for v in &c.vehicles {
            let key = normalize(&v.blueprint.path());
            if !*known.entry(key.clone()).or_insert_with(|| missing(&v.blueprint)) {
                continue;
            }
            let i = *at.entry(key).or_insert_with(|| {
                groups.push(MissingGroup { blueprint: v.blueprint.clone(), kind: v.kind, vehicles: 0, consists: Vec::new() });
                groups.len() - 1
            });
            let g = &mut groups[i];
            g.vehicles += 1;
            if g.kind == VehicleKind::Unknown {
                g.kind = v.kind;
            }
            if g.consists.last() != Some(&c.index) {
                g.consists.push(c.index);
            }
        }
    }
    groups.sort_by(|a, b| b.vehicles.cmp(&a.vehicles).then_with(|| a.blueprint.path().to_lowercase().cmp(&b.blueprint.path().to_lowercase())));
    groups
}

/// Totals over [`missing_groups`]: (missing vehicles, consists with at least one, distinct blueprints).
pub fn missing_totals(groups: &[MissingGroup]) -> (usize, usize, usize) {
    let consists: BTreeSet<usize> = groups.iter().flat_map(|g| g.consists.iter().copied()).collect();
    (groups.iter().map(|g| g.vehicles).sum(), consists.len(), groups.len())
}

/// Lower-case words and numbers of a blueprint id (folders and file name), without the usual noise words.
fn tokens(id: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut cur = String::new();
    let mut digit = false;
    let flush = |cur: &mut String, out: &mut BTreeSet<String>| {
        if !cur.is_empty() && !matches!(cur.as_str(), "railvehicles" | "xml" | "bin") {
            out.insert(std::mem::take(cur));
        }
        cur.clear();
    };
    for ch in id.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if !cur.is_empty() && ch.is_ascii_digit() != digit {
                flush(&mut cur, &mut out);
            }
            digit = ch.is_ascii_digit();
            cur.push(ch);
        } else {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    out
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn split_id(id: &str) -> (String, String) {
    let id = id.replace('/', "\\").to_lowercase();
    let (folder, file) = id.rsplit_once('\\').unwrap_or(("", &id));
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    (folder.to_string(), stem.to_string())
}

/// How alike two blueprints are, from 0 up: same provider (+3), same product (+3, +1 for the same product name under
/// another provider), same folder (+2), shared words of the id (up to +4) and a similar file name (up to +3).
pub fn similarity(a: &BlueprintRef, b: &BlueprintRef) -> f32 {
    let mut s = 0.0;
    let same_provider = a.provider.eq_ignore_ascii_case(&b.provider);
    if same_provider {
        s += 3.0;
    }
    if a.product.eq_ignore_ascii_case(&b.product) {
        s += if same_provider { 3.0 } else { 1.0 };
    }
    let ((fa, sa), (fb, sb)) = (split_id(&a.id), split_id(&b.id));
    if fa == fb {
        s += 2.0;
    }
    let (ta, tb) = (tokens(&a.id), tokens(&b.id));
    let union = ta.union(&tb).count();
    if union > 0 {
        s += 4.0 * ta.intersection(&tb).count() as f32 / union as f32;
    }
    s + name_score(&sa, &sb)
}

/// Up to 3 for alike file names (without folder and extension), as part of [`similarity`].
fn name_score(sa: &str, sb: &str) -> f32 {
    let longest = sa.chars().count().max(sb.chars().count());
    if longest == 0 {
        return 0.0;
    }
    3.0 * (1.0 - levenshtein(sa, sb) as f32 / longest as f32)
}

/// The part of [`similarity`] that comes from the file names alone (0 to 3).
pub fn file_name_similarity(a: &BlueprintRef, b: &BlueprintRef) -> f32 {
    name_score(&split_id(&a.id).1, &split_id(&b.id).1)
}

/// Which vehicles a swap touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Only the selected vehicles.
    Selected,
    /// Every vehicle of the selected consist that uses one of the selected vehicles' blueprints.
    SameInConsist,

    /// Every vehicle of the scenario that uses one of the selected vehicles' blueprints.
    SameInScenario,
}

/// One vehicle to swap: consist number and vehicle position (both 1-based, as the editing functions expect), whether
/// it is flipped now and the blueprint it has now. A swap only touches the vehicle at that position if it still has
/// `old` (case and slashes ignored): positions taken from a list read earlier may no longer fit the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub consist: usize,
    pub pos: usize,
    pub flipped: bool,
    pub old: BlueprintRef,
}

impl Target {
    pub fn of(c: &ScenarioConsist, v: &scc::ScenarioVehicle) -> Self {
        Target { consist: c.index, pos: v.pos, flipped: v.flipped, old: v.blueprint.clone() }
    }
}

/// The vehicles a swap of the vehicles `selected` (positions) of consist `consist` touches with `scope`.
pub fn swap_targets(consists: &[ScenarioConsist], consist: usize, selected: &[usize], scope: Scope) -> Vec<Target> {
    let Some(sel) = consists.iter().find(|c| c.index == consist) else { return Vec::new() };
    let picked: Vec<_> = sel.vehicles.iter().filter(|v| selected.contains(&v.pos)).collect();
    let olds: BTreeSet<String> = picked.iter().map(|v| normalize(&v.blueprint.path())).collect();
    let t = Target::of;
    match scope {
        Scope::Selected => picked.iter().map(|v| t(sel, v)).collect(),
        Scope::SameInConsist => sel.vehicles.iter().filter(|v| olds.contains(&normalize(&v.blueprint.path()))).map(|v| t(sel, v)).collect(),

        Scope::SameInScenario => consists
            .iter()
            .flat_map(|c| c.vehicles.iter().filter(|v| olds.contains(&normalize(&v.blueprint.path()))).map(move |v| t(c, v)))
            .collect(),
    }
}

/// Every vehicle of the scenario that uses `old` (case and slashes ignored).
pub fn targets_using(consists: &[ScenarioConsist], old: &BlueprintRef) -> Vec<Target> {
    let key = normalize(&old.path());
    consists
        .iter()
        .flat_map(|c| c.vehicles.iter().filter(|v| normalize(&v.blueprint.path()) == key).map(move |v| Target::of(c, v)))
        .collect()
}

/// Number of distinct consists among the targets.
pub fn consist_count(targets: &[Target]) -> usize {
    targets.iter().map(|t| t.consist).collect::<BTreeSet<_>>().len()
}

/// The replacement vehicle: its blueprint, the name and mass to write if wanted (see `scenario_consists::swap_single`),
/// and what was read from its blueprint file (`None` when it could not be read: then only the blueprint, name and mass
/// change and the reskin id is emptied).
#[derive(Debug, Clone, PartialEq)]
pub struct NewVehicle {
    pub blueprint: BlueprintRef,
    pub name: Option<String>,
    pub mass: Option<f32>,
    pub info: Option<BlueprintInfo>,
}

impl NewVehicle {
    /// The new vehicle with its blueprint read (loose or, with `index`, from an `.ap`). With `name_mass` the display
    /// name and mass of the blueprint are written too.
    pub fn read(blueprint: &BlueprintRef, name_mass: bool, index: Option<&AssetIndex>, assets: &Path, serz: &Path, work: &Path) -> Self {
        let info = crate::swap_fixup::read_blueprint_info(index, assets, blueprint, serz, work);
        let (name, mass) = match (&info, name_mass) {
            (Some(i), true) => (i.name(), i.mass),
            _ => (None, None),
        };
        NewVehicle { blueprint: blueprint.clone(), name, mass, info }
    }

    /// Provider and product the preload list needs for this vehicle.
    pub(crate) fn preload_sets(&self) -> Vec<(String, String)> {
        [Some(self.base()), self.reskin()].into_iter().flatten().map(|b| (b.provider.clone(), b.product.clone())).collect()
    }

    /// The blueprint written as the vehicle's own: the reskinned vehicle for a reskin, else the blueprint itself.
    pub(crate) fn base(&self) -> &BlueprintRef {
        self.info.as_ref().and_then(|i| i.reskin_of.as_ref()).unwrap_or(&self.blueprint)
    }

    /// The reskin id to write, if the new blueprint is a reskin.
    pub(crate) fn reskin(&self) -> Option<&BlueprintRef> {
        self.info.as_ref().and_then(|i| i.reskin_of.as_ref()).map(|_| &self.blueprint)
    }
}

/// Result of [`swap_vehicles`].
#[derive(Debug, Clone, PartialEq)]
pub struct Swapped {
    pub xml: String,
    /// Vehicles swapped.
    pub count: usize,
    /// The targets that were actually swapped (a target not found in the XML is left out).
    pub done: Vec<Target>,
    /// Changes of the player's train for `ScenarioProperties.xml` (see `swap_fixup::update_props`).
    pub player: Vec<PlayerChange>,
    /// Targets left alone because the vehicle at their position is not (or no longer) the expected one: one text each.
    pub mismatched: Vec<String>,
    /// Swapped vehicles that got a new number (only when numbers are renewed).
    pub renumbered: usize,
    /// Swapped vehicles whose number was kept although numbers are renewed: one text each, with the reason.
    pub kept_numbers: Vec<String>,
}

/// Text of the `<UniqueNumber>` of an entity (unescaped) and its byte range in `ent`.
fn unique_number(ent: &str) -> Option<(String, usize, usize)> {
    let open = ent.find("<UniqueNumber")?;
    let gt = ent[open..].find('>')? + open;
    if ent.as_bytes()[gt - 1] == b'/' {
        return None;
    }
    let end = ent[gt..].find("</UniqueNumber>")? + gt;
    Some((crate::scenario_fields::unescape(&ent[gt + 1..end]), gt + 1, end))
}

/// Every `<UniqueNumber>` text of the scenario with how often it occurs.
pub(crate) fn number_counts(xml: &str) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    let mut at = 0;
    while let Some(i) = xml[at..].find("<UniqueNumber") {
        let s = at + i;
        let Some((n, _, e)) = unique_number(&xml[s..]) else {
            at = s + 13;
            continue;
        };
        *m.entry(n).or_insert(0) += 1;
        at = s + e;
    }
    m
}

/// Ranges of the texts of the `<e>` entries inside every `<list>...</list>` of `xml[from..to]` (absolute positions).
pub(crate) fn list_entries(xml: &str, from: usize, to: usize, list: &str) -> Vec<(usize, usize)> {
    let (open, close) = (format!("<{list}>"), format!("</{list}>"));
    let mut out = Vec::new();
    let mut at = from;
    while let Some(i) = xml[at..to].find(&open) {
        let a = at + i + open.len();
        let Some(b) = xml[a..to].find(&close).map(|x| a + x) else { break };
        let mut p = a;
        while let Some(j) = xml[p..b].find("<e") {
            let es = p + j;
            let Some(gt) = xml[es..b].find('>').map(|x| es + x) else { break };
            if xml.as_bytes()[gt - 1] == b'/' {
                out.push((gt + 1, gt + 1));
                p = gt + 1;
                continue;
            }
            let Some(ee) = xml[gt..b].find("</e>").map(|x| gt + x) else { break };
            out.push((gt + 1, ee));
            p = ee + 4;
        }
        at = b + close.len();
    }
    out
}

/// A random version-4 style GUID made from `rnd`.
fn guid_from(rnd: &mut dyn FnMut() -> u32) -> String {
    let h: String = (0..4).map(|_| format!("{:08x}", rnd())).collect();
    let v = |c: char, mask: u8, set: u8| format!("{:x}", (c.to_digit(16).unwrap_or(0) as u8 & mask) | set);
    format!("{}-{}-4{}-{}{}-{}", &h[0..8], &h[8..12], &h[13..16], v(h.chars().nth(16).unwrap_or('0'), 0x3, 0x8), &h[17..20], &h[20..32])
}

/// A new number for a vehicle that had `old`, not in `used`: a free entry of the new blueprint's numbering list
/// (chosen with `rnd`), else `old` with its last three characters replaced by a random three-digit number (the rule of
/// "change number"), else a fresh GUID (what the game itself writes for vehicles without a numbering list).
fn new_number(old: &str, list: &[String], used: &BTreeSet<String>, rnd: &mut dyn FnMut() -> u32) -> String {
    let free: Vec<&String> = list.iter().filter(|n| !used.contains(*n)).collect();
    if !free.is_empty() {
        return free[rnd() as usize % free.len()].clone();
    }
    if old.chars().count() >= 3 {
        let keep: String = old.chars().take(old.chars().count() - 3).collect();
        for _ in 0..2000 {
            let n = format!("{keep}{:03}", rnd() % 1000);
            if !used.contains(&n) && n != old {
                return n;
            }
        }
    }
    loop {
        let g = guid_from(rnd);
        if !used.contains(&g) {
            return g;
        }
    }
}

/// Gives vehicle `pos` of consist `consist` a new number (see [`new_number`]) and moves the entry at the same position
/// of the consist driver's `InitialRV` along (only if it holds the old number). A vehicle whose number driver
/// instructions name (`RailVehicleNumber`) keeps it: `Ok(None)`.
/// `used` are all numbers of the scenario before the swap and those given so far.
fn renumber(xml: &mut String, consist: usize, pos: usize, list: &[String], used: &mut BTreeSet<String>, rnd: &mut dyn FnMut() -> u32) -> std::result::Result<Option<String>, String> {
    use crate::scenario_fields::{escape, unescape};
    let (a, b) = scc::entity_span(xml, consist, pos).ok_or("Fahrzeug nicht gefunden")?;
    let (old, ns, ne) = unique_number(&xml[a..b]).ok_or("keine UniqueNumber")?;
    if !old.is_empty() && list_entries(xml, 0, xml.len(), "RailVehicleNumber").into_iter().any(|(s, e)| unescape(&xml[s..e]) == old) {
        return Ok(None);
    }
    let new = new_number(&old, list, used, rnd);
    used.insert(new.clone());
    let esc = escape(&new);
    // collect every place to change, then replace from the back so earlier positions stay valid
    let mut places: Vec<(usize, usize)> = vec![(a + ns, a + ne)];
    if !old.is_empty() {
        if let Some((ca, cb)) = scc::consist_span(xml, consist) {
            if let Some(&(s, e)) = list_entries(xml, ca, cb, "InitialRV").get(pos - 1) {
                if unescape(&xml[s..e]) == old && !places.contains(&(s, e)) {
                    places.push((s, e));
                }
            }
        }
    }
    places.sort();
    for (s, e) in places.into_iter().rev() {
        xml.replace_range(s..e, &esc);
    }
    Ok(Some(new))
}

/// A number like `old` (see [`new_number`]) that no vehicle of the scenario has.
pub(crate) fn fresh_number(xml: &str, old: &str, rnd: &mut dyn FnMut() -> u32) -> String {
    new_number(old, &[], &number_counts(xml).into_keys().collect(), rnd)
}

/// Inserts vehicle `new` directly behind vehicle `after` (1-based) of consist `consist`: a copy of that vehicle that
/// gets the new blueprint, its component kind and lists, and a free number. `<DriverEngineIndex>` moves on when a
/// locomotive is inserted in front of the driven one. The driver's `InitialRV`, positions and d:ids stay as they are
/// (as with "Duplizieren"). `None`: no such vehicle or one that cannot be rewritten.
pub fn insert_vehicle(xml: &str, consist: usize, after: usize, new: &NewVehicle, rnd: &mut dyn FnMut() -> u32) -> Option<String> {
    let (es, ee) = scc::entity_span(xml, consist, after)?;
    let end = ee + "</cOwnedEntity>".len();
    let sep_start = xml[..es].rfind('>').map(|p| p + 1).unwrap_or(es);
    let mut out = format!("{}{}{}{}", &xml[..end], &xml[sep_start..es], &xml[es..end], &xml[end..]);
    let pos = after + 1;
    let engines_before = engine_positions(xml, consist).len();
    out = scc::swap_single(&out, consist, pos, new.base(), new.name.as_deref(), new.mass).or_else(|| scc::swap_single(&out, consist, pos, new.base(), None, None))?;
    let (a, b) = scc::entity_span(&out, consist, pos)?;
    let mut ids = crate::swap_fixup::used_ids(&out);
    let mut ent = crate::swap_fixup::fix_entity(&out[a..b], new.info.as_ref(), new.reskin(), &mut ids);
    if let Some((old, s, e)) = unique_number(&ent) {
        let used: BTreeSet<String> = number_counts(xml).into_keys().collect();
        let list = new.info.as_ref().map(|i| i.numbers.as_slice()).unwrap_or(&[]);
        ent.replace_range(s..e, &crate::scenario_fields::escape(&new_number(&old, list, &used, rnd)));
    }
    let engine = VehicleKind::of_entity(&ent) == VehicleKind::Engine;
    out.replace_range(a..b, &ent);
    if engine {
        let (ca, cb) = scc::consist_span(&out, consist)?;
        if let Some((s, e)) = scc::tag_text(&out[ca..cb], "DriverEngineIndex") {
            if let Ok(driven) = out[ca + s..ca + e].trim().parse::<usize>() {
                // locomotives in front of the inserted one
                let ahead = (1..pos).filter_map(|p| scc::entity_span(&out, consist, p)).filter(|(a, b)| VehicleKind::of_entity(&out[*a..*b]) == VehicleKind::Engine).count();
                // only an index that names a locomotive moves along with it
                if driven < engines_before && ahead <= driven {
                    out.replace_range(ca + s..ca + e, &(driven + 1).to_string());
                }
            }
        }
    }
    Some(out)
}

/// A small random source (xorshift, seeded from the clock and the hasher's random keys) for new numbers.
pub fn random_source() -> impl FnMut() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let mut x = h.finish() | 1;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 32) as u32
    }
}

/// The positions (from 1) of the locomotives of consist `consist`.
pub(crate) fn engine_positions(xml: &str, consist: usize) -> Vec<usize> {
    (1..).map_while(|p| Some((p, scc::entity_span(xml, consist, p)?))).filter(|(_, (a, b))| VehicleKind::of_entity(&xml[*a..*b]) == VehicleKind::Engine).map(|(p, _)| p).collect()
}

/// Text range and value of the `<DriverEngineIndex>` of consist `consist`.
fn driven_index(xml: &str, consist: usize) -> Option<(usize, usize, usize)> {
    let (a, b) = scc::consist_span(xml, consist)?;
    let (s, e) = scc::tag_text(&xml[a..b], "DriverEngineIndex")?;
    Some((a + s, a + e, xml[a + s..a + e].trim().parse().ok()?))
}

/// Swaps every target to `new` in the converted XML of a `Scenario.bin`. Besides the blueprint the parts that follow
/// it are adjusted (see `swap_fixup::fix_entity`). Wagon numbers stay. If an entity has no `<Name>` or
/// `<TotalMass>`, those are left as they are. With `keep_flip` false a flipped vehicle is turned back.
pub fn swap_vehicles(xml: &str, targets: &[Target], new: &NewVehicle, keep_flip: bool) -> Swapped {
    swap_vehicles_numbered(xml, targets, new, keep_flip, None)
}

/// [`swap_vehicles`], and with `renew` (a random source) every swapped vehicle gets a new number, except one driver
/// instructions name (see [`renumber`]); without it the numbers stay.
pub fn swap_vehicles_numbered(xml: &str, targets: &[Target], new: &NewVehicle, keep_flip: bool, mut renew: Option<&mut dyn FnMut() -> u32>) -> Swapped {
    let mut used: BTreeSet<String> = if renew.is_some() { number_counts(xml).into_keys().collect() } else { BTreeSet::new() };
    let list: &[String] = new.info.as_ref().map(|i| i.numbers.as_slice()).unwrap_or(&[]);
    let (mut renumbered, mut kept_numbers) = (0, Vec::new());
    let mut out = xml.to_string();
    let mut ids = crate::swap_fixup::used_ids(xml);
    let mut player = Vec::new();
    let mut done = Vec::new();
    let mut mismatched = Vec::new();
    // `<DriverEngineIndex>` counts locomotives only: remember which vehicle is driven before any changes its kind
    let driven: Vec<(usize, usize)> = targets.iter().map(|t| t.consist).collect::<BTreeSet<_>>().into_iter().filter_map(|c| Some((c, *engine_positions(xml, c).get(driven_index(xml, c)?.2)?))).collect();
    for t in targets {
        let Some(old) = scc::entity_span(&out, t.consist, t.pos).and_then(|(a, b)| scc::entity_blueprint(&out[a..b])) else {
            mismatched.push(format!("Zug {}, Fahrzeug {}: nicht mehr vorhanden (erwartet {})", t.consist, t.pos, t.old.path()));
            continue;
        };
        if normalize(&old.path()) != normalize(&t.old.path()) {
            mismatched.push(format!("Zug {}, Fahrzeug {}: erwartet {}, gefunden {}", t.consist, t.pos, t.old.path(), old.path()));
            continue;
        }
        let swapped = scc::swap_single(&out, t.consist, t.pos, new.base(), new.name.as_deref(), new.mass)
            .or_else(|| scc::swap_single(&out, t.consist, t.pos, new.base(), None, None));
        let Some(x) = swapped else { continue };
        out = x;
        if let Some((a, b)) = scc::entity_span(&out, t.consist, t.pos) {
            let fixed = crate::swap_fixup::fix_entity(&out[a..b], new.info.as_ref(), new.reskin(), &mut ids);
            out.replace_range(a..b, &fixed);
        }
        done.push(t.clone());
        if let Some(rnd) = renew.as_mut() {
            match renumber(&mut out, t.consist, t.pos, list, &mut used, &mut **rnd) {
                Ok(new) => renumbered += usize::from(new.is_some()),
                Err(why) => kept_numbers.push(format!("Zug {}, Fahrzeug {}: {why}", t.consist, t.pos)),
            }
        }
        if t.flipped && !keep_flip {
            if let Some(x) = scc::flip_vehicle(&out, t.consist, t.pos) {
                out = x;
            }
        }
        if let Some(key) = scc::player_service_key(&out, t.consist) {
            let display = new.info.as_ref().map(|i| i.display.clone()).unwrap_or_default();
            player.push(PlayerChange { key, old, new: new.base().clone(), display });
        }
    }
    for (consist, pos) in driven {
        let engines = engine_positions(&out, consist);
        // the driven vehicle is no locomotive any more: the one that moves up takes over
        let want = engines.iter().filter(|p| **p < pos).count().min(engines.len().saturating_sub(1));
        if let Some((s, e, old)) = driven_index(&out, consist) {
            // without any locomotive left (one may still be inserted) the index starts over
            if old != want {
                out.replace_range(s..e, &want.to_string());
            }
        }
    }
    Swapped { xml: out, count: done.len(), done, player, mismatched, renumbered, kept_numbers }
}

/// What a swap wrote.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SwapReport {
    /// Vehicles swapped.
    pub swapped: usize,
    /// Distinct consists touched.
    pub consists: usize,
    /// Changes in `ScenarioProperties.xml` (all zero when it was not changed).
    pub props: PropsChange,
    /// Warnings about the written result (empty = all fine), e.g. a new blueprint that could not be read, so only its
    /// blueprint and reskin id were set.
    pub problems: Vec<String>,
    /// Swapped vehicles that got a new number (0 when the numbers were kept).
    pub renumbered: usize,
}

/// The outcome of a swap write ([`swap_in`]).
#[derive(Debug, Clone, PartialEq)]
pub enum SwapOutcome {
    /// Nothing was written: the files are exactly as before (nothing to swap, a check failed, or a write failed and
    /// everything was restored). The text says why.
    Failed(String),
    /// Written and checked; [`SwapReport::problems`] lists the warnings.
    WrittenWithWarnings(SwapReport),
    /// Written and checked, nothing to report.
    WrittenOk(SwapReport),
    /// A write failed and restoring the original files failed too: the scenario may be damaged (restore it from the
    /// `.bak` files or the undo copy).
    RestoreFailed(String),
}

impl SwapOutcome {
    /// Whether the scenario files may differ from before (anything but [`SwapOutcome::Failed`]).
    pub fn file_changed(&self) -> bool {
        !matches!(self, SwapOutcome::Failed(_))
    }

    /// The report of a written swap.
    pub fn report(&self) -> Option<&SwapReport> {
        match self {
            SwapOutcome::WrittenOk(r) | SwapOutcome::WrittenWithWarnings(r) => Some(r),
            _ => None,
        }
    }

    fn written(r: SwapReport) -> Self {
        if r.problems.is_empty() {
            SwapOutcome::WrittenOk(r)
        } else {
            SwapOutcome::WrittenWithWarnings(r)
        }
    }
}

/// At most `n` lines of `list`, with a count of the rest.
fn first_lines(list: &[String], n: usize) -> String {
    let mut t = list.iter().take(n).cloned().collect::<Vec<_>>().join("; ");
    if list.len() > n {
        t.push_str(&format!(" (+{} weitere)", list.len() - n));
    }
    t
}

/// The blueprints of every consist, in order (normalised).
fn blueprint_table(consists: &[ScenarioConsist]) -> Vec<Vec<String>> {
    consists.iter().map(|c| c.vehicles.iter().map(|v| normalize(&v.blueprint.path())).collect()).collect()
}

/// Checks a converted scenario against the one before the swap: the vehicle count of every consist is unchanged,
/// every swapped vehicle (`expect`: target and its new blueprint) has its new blueprint and every other vehicle still
/// has its old one. Returns the problems found.
fn check_swapped(before: &[ScenarioConsist], after_xml: &str, expect: &[(Target, BlueprintRef)]) -> Vec<String> {
    let after = scc::parse_scenario_consists(after_xml);
    let (old, mut new) = (blueprint_table(before), blueprint_table(&after));
    let counts = |t: &Vec<Vec<String>>| t.iter().map(Vec::len).collect::<Vec<_>>();
    if counts(&old) != counts(&new) {
        return vec![format!("Fahrzeuge je Zug vorher {:?}, jetzt {:?}", counts(&old), counts(&new))];
    }
    let mut problems = Vec::new();
    let slot = |c: usize| before.iter().position(|x| x.index == c);
    for (t, bp) in expect {
        let (Some(ci), Some(vi)) = (slot(t.consist), before.iter().find(|x| x.index == t.consist).and_then(|c| c.vehicles.iter().position(|v| v.pos == t.pos))) else {
            problems.push(format!("Zug {}, Fahrzeug {}: nicht gefunden", t.consist, t.pos));
            continue;
        };
        if new[ci][vi] != normalize(&bp.path()) {
            problems.push(format!("Zug {}, Fahrzeug {}: nicht {}", t.consist, t.pos, bp.path()));
        }
        if old[ci][vi] != normalize(&t.old.path()) {
            problems.push(format!("Zug {}, Fahrzeug {}: war nicht {}", t.consist, t.pos, t.old.path()));
        }
        // the swapped slot is checked: compare the rest unchanged
        new[ci][vi] = old[ci][vi].clone();
    }
    for (ci, (o, n)) in old.iter().zip(&new).enumerate() {
        for (vi, (a, b)) in o.iter().zip(n).enumerate() {
            if a != b {
                problems.push(format!("Zug {}, Fahrzeug {}: ungewollt geändert ({a} → {b})", before[ci].index, vi + 1));
            }
        }
    }
    problems
}

/// Swaps in the loose `Scenario.bin` of `folder`; `jobs_for` gets the freshly converted XML and returns the swaps (each
/// a target list and its new vehicle), so targets can be built from the file as it is now. See
/// [`swap_vehicles_in`] for what is written and checked.
pub fn swap_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path, keep_flip: bool, jobs_for: impl FnOnce(&str) -> Vec<(Vec<Target>, NewVehicle)>) -> SwapOutcome {
    swap_in_numbered(route_dir, folder, serz, work, keep_flip, false, jobs_for)
}

/// [`swap_in`]; with `renew_numbers` every swapped vehicle gets a new number (see [`swap_vehicles_numbered`]), else
/// the numbers stay.
pub fn swap_in_numbered(route_dir: &Path, folder: &str, serz: &Path, work: &Path, keep_flip: bool, renew_numbers: bool, jobs_for: impl FnOnce(&str) -> Vec<(Vec<Target>, NewVehicle)>) -> SwapOutcome {
    match plan_swap(route_dir, folder, serz, work, keep_flip, renew_numbers, jobs_for) {
        Err(why) => SwapOutcome::Failed(why),
        Ok((writes, report)) => match write_swapped(&writes) {
            Ok(()) => SwapOutcome::written(report),
            Err(outcome) => outcome,
        },
    }
}

/// Writes the files of a swap as one change, after giving each of them a numbered backup (as the scenario save does).
fn write_swapped(writes: &[(std::path::PathBuf, Vec<u8>)]) -> std::result::Result<(), SwapOutcome> {
    for (p, _) in writes.iter().filter(|(p, _)| p.is_file()) {
        crate::editor::backup_rotating(p).map_err(|e| SwapOutcome::Failed(format!("Sicherung fehlgeschlagen: {e}")))?;
    }
    crate::editor::commit_files(writes).map_err(|e| match e {
        crate::editor::CommitError::NothingWritten(e) => SwapOutcome::Failed(format!("Schreiben fehlgeschlagen, alles zurückgesetzt: {e}")),
        crate::editor::CommitError::RestoreFailed(e) => SwapOutcome::RestoreFailed(e),
    })
}

/// The swaps applied to the XML of a `Scenario.bin`, checked, but not compiled or written.
pub(crate) struct Swaps {
    pub xml: String,
    /// Provider/product of the new blueprints (for the preload list) and the changes of the player's loco.
    pub sets: Vec<(String, String)>,
    pub player: Vec<crate::swap_fixup::PlayerChange>,
    expect: Vec<(Target, BlueprintRef)>,
    before: Vec<ScenarioConsist>,
    pub report: SwapReport,
}

pub(crate) fn swap_text(xml: &str, jobs: &[(Vec<Target>, NewVehicle)], keep_flip: bool, renew_numbers: bool) -> std::result::Result<Swaps, String> {
    let mut report = SwapReport::default();
    let mut expect: Vec<(Target, BlueprintRef)> = Vec::new();
    let mut out = xml.to_string();
    let mut player = Vec::new();
    let mut sets: Vec<(String, String)> = Vec::new();
    let mut mismatched = Vec::new();
    let mut rnd = random_source();
    for (targets, new) in jobs {
        let s = swap_vehicles_numbered(&out, targets, new, keep_flip, if renew_numbers { Some(&mut rnd) } else { None });
        mismatched.extend(s.mismatched);
        if s.count == 0 {
            continue;
        }
        report.swapped += s.count;
        report.renumbered += s.renumbered;
        report.problems.extend(s.kept_numbers);
        expect.extend(s.done.iter().map(|t| (t.clone(), new.base().clone())));
        out = s.xml;
        player.extend(s.player);
        for b in [Some(new.base()), new.reskin()].into_iter().flatten() {
            sets.push((b.provider.clone(), b.product.clone()));
        }
        if new.info.is_none() {
            report.problems.push(format!("{}: Blueprint nicht lesbar – nur Blueprint und Reskin-Verweis geändert", new.blueprint.path()));
        }
    }
    if !mismatched.is_empty() {
        return Err(format!("das Szenario passt nicht mehr zur Auswahl (inzwischen geändert?) – nichts geschrieben: {}", first_lines(&mismatched, 5)));
    }
    if report.swapped == 0 {
        return Err("nichts zu tauschen (Fahrzeuge nicht gefunden) – nichts geschrieben".into());
    }
    let before = scc::parse_scenario_consists(xml);
    report.consists = consist_count(&expect.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>());
    // check the text, then the compiled file read back, before anything is written
    let problems = check_swapped(&before, &out, &expect);
    if !problems.is_empty() {
        return Err(format!("Prüfung vor dem Schreiben: {} – nichts geschrieben", first_lines(&problems, 5)));
    }
    Ok(Swaps { xml: out, sets, player, expect, before, report })
}

/// Everything of [`swap_in`] up to the write: the files to write with their new bytes, and the report.
fn plan_swap(route_dir: &Path, folder: &str, serz: &Path, work: &Path, keep_flip: bool, renew_numbers: bool, jobs_for: impl FnOnce(&str) -> Vec<(Vec<Target>, NewVehicle)>) -> std::result::Result<(Vec<(std::path::PathBuf, Vec<u8>)>, SwapReport), String> {
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err("ungültiger Ordnername".into());
    }
    let dir = route_dir.join("Scenarios").join(folder);
    let bin_file = dir.join("Scenario.bin");
    if !bin_file.is_file() {
        return Err("Scenario.bin liegt nicht lose im Ordner (nur in .ap)".into());
    }
    let props_file = dir.join("ScenarioProperties.xml");
    let props = std::fs::read(&props_file).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
    let xml = crate::editor::open_document(&bin_file, serz, work).map_err(|e| format!("Scenario.bin nicht lesbar: {e}"))?;
    let jobs = jobs_for(&xml);
    let Swaps { xml: out, sets, player, expect, before, mut report } = swap_text(&xml, &jobs, keep_flip, renew_numbers)?;
    let (bytes, back) = crate::editor::compile_checked(&out, serz, work).map_err(|e| format!("Umwandeln fehlgeschlagen: {e}"))?;
    let problems = check_swapped(&before, &back, &expect);
    if !problems.is_empty() {
        return Err(format!("Prüfung der umgewandelten Datei: {} – nichts geschrieben", first_lines(&problems, 5)));
    }
    if report.renumbered > 0 && number_counts(&back) != number_counts(&out) {
        return Err("Prüfung der umgewandelten Datei: Wagennummern weichen ab – nichts geschrieben".into());
    }
    let mut writes = vec![(bin_file, bytes)];
    if let Some(p) = &props {
        let (x, mut c) = crate::swap_fixup::update_props(p, &sets, &player);
        let vehicles: Vec<&NewVehicle> = jobs.iter().map(|j| &j.1).collect();
        let (x, players) = crate::swap_fixup::follow_player(p, &x, &xml, &out, &vehicles);
        c.player = players;
        if c != PropsChange::default() {
            writes.push((props_file, x.into_bytes()));
            report.props = c;
        }
    }
    Ok((writes, report))
}

/// Applies several swaps (each a target list and its new vehicle) to the loose `Scenario.bin` of `folder` in one write.
/// A target is only swapped if its vehicle still has the expected old blueprint; any other vehicle there stops the
/// whole swap. Before anything is written the result is compiled in `work`, converted back and checked (vehicle count
/// of every consist, the new blueprints at the swapped places, all other vehicles unchanged). If the player's loco is
/// swapped or a new product is used, the loose `ScenarioProperties.xml` changes too. Both files are written as one
/// change (one-time `.bak` each, temporary file and rename, read back, `.MD5` deleted): if one write fails, both get
/// their old bytes back.
pub fn swap_vehicles_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path, jobs: &[(Vec<Target>, NewVehicle)], keep_flip: bool) -> SwapOutcome {
    swap_vehicles_in_numbered(route_dir, folder, serz, work, jobs, keep_flip, false)
}

/// [`swap_vehicles_in`]; with `renew_numbers` every swapped vehicle gets a new number (from the new blueprint's
/// numbering list where it has one) and the references to the old number move along, else the numbers stay.
pub fn swap_vehicles_in_numbered(route_dir: &Path, folder: &str, serz: &Path, work: &Path, jobs: &[(Vec<Target>, NewVehicle)], keep_flip: bool, renew_numbers: bool) -> SwapOutcome {
    swap_in_numbered(route_dir, folder, serz, work, keep_flip, renew_numbers, |_| jobs.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario_consists::{parse_scenario_consists, ScenarioVehicle};

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    fn consist(index: usize, ids: &[&str]) -> ScenarioConsist {
        ScenarioConsist {
            index,
            has_driver: false,
            is_player: false, driven: None,
            service: None,
            vehicles: ids
                .iter()
                .enumerate()
                .map(|(i, id)| ScenarioVehicle { blueprint: bp("P", "Q", id), number: format!("{i}"), pos: i + 1, flipped: i == 0, kind: VehicleKind::Wagon })
                .collect(),
        }
    }

    #[test]
    fn groups_distinct_missing_blueprints() {
        let list = vec![consist(1, &["RailVehicles\\a.xml", "RailVehicles\\ok.xml", "railvehicles/A.xml"]), consist(2, &["RailVehicles\\b.xml"]), consist(3, &["RailVehicles\\A.xml"])];
        let g = missing_groups(&list, |b| !b.id.to_lowercase().contains("ok"));
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].blueprint.id.as_str(), g[0].vehicles, g[0].consists.clone()), ("RailVehicles\\a.xml", 3, vec![1, 3]));
        assert_eq!((g[1].vehicles, g[1].consists.clone()), (1, vec![2]));
        assert_eq!(missing_totals(&g), (4, 3, 2));
        assert!(missing_groups(&list, |_| false).is_empty());
    }

    const ENT: &str = "<cOwnedEntity><Component><cWagon><Flipped>{f}</Flipped><UniqueNumber>{n}</UniqueNumber></cWagon></Component><BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID><ReskinBlueprintID></ReskinBlueprintID><Name>{id}</Name></cOwnedEntity>";

    fn scenario(trains: &[&[(&str, &str)]]) -> String {
        let mut x = String::from("<cRecordSet>");
        for t in trains {
            x.push_str("<Record><cConsist d:id=\"1\"><RailVehicles>");
            for (i, (id, f)) in t.iter().enumerate() {
                x.push_str(&ENT.replace("{f}", f).replace("{n}", &format!("{i}00")).replace("{id}", id));
            }
            x.push_str("</RailVehicles></cConsist></Record>");
        }
        x + "</cRecordSet>"
    }

    #[test]
    fn swaps_by_scope() {
        let xml = scenario(&[&[("RailVehicles\\a.xml", "1"), ("RailVehicles\\b.xml", "0"), ("RailVehicles\\A.xml", "0")], &[("railvehicles\\a.xml", "0")]]);
        let list = parse_scenario_consists(&xml);
        let pos = |t: Vec<Target>| t.into_iter().map(|t| (t.consist, t.pos)).collect::<Vec<_>>();
        assert_eq!(pos(swap_targets(&list, 1, &[1], Scope::Selected)), vec![(1, 1)]);
        assert_eq!(pos(swap_targets(&list, 1, &[1], Scope::SameInConsist)), vec![(1, 1), (1, 3)]);
        assert_eq!(pos(swap_targets(&list, 1, &[1], Scope::SameInScenario)), vec![(1, 1), (1, 3), (2, 1)]);
        assert_eq!(pos(swap_targets(&list, 1, &[1, 2], Scope::SameInConsist)), vec![(1, 1), (1, 2), (1, 3)]);
        assert_eq!(consist_count(&swap_targets(&list, 1, &[1], Scope::SameInScenario)), 2);


        let new = NewVehicle { blueprint: bp("N", "M", "RailVehicles\\z.xml"), name: Some("Z".into()), mass: None, info: None };
        let targets = swap_targets(&list, 1, &[1], Scope::SameInConsist);
        let Swapped { xml: out, count: n, player, .. } = swap_vehicles(&xml, &targets, &new, true);
        assert!(player.is_empty(), "no player train");
        assert_eq!(n, 2);
        let after = parse_scenario_consists(&out);
        let ids: Vec<(String, bool)> = after[0].vehicles.iter().map(|v| (v.blueprint.path(), v.flipped)).collect();
        assert_eq!(ids, vec![("N\\M\\RailVehicles\\z.xml".into(), true), ("P\\Q\\RailVehicles\\b.xml".into(), false), ("N\\M\\RailVehicles\\z.xml".into(), false)]);
        assert_eq!(after[1].vehicles[0].blueprint.path(), "P\\Q\\railvehicles\\a.xml", "the other consist stays");
        assert_eq!(after[0].vehicles.iter().map(|v| v.number.as_str()).collect::<Vec<_>>(), vec!["000", "100", "200"], "numbers stay");
        assert_eq!(out.matches("<Name>Z</Name>").count(), 2);
        // without keeping the flip state the flipped vehicle is turned back
        let out2 = swap_vehicles(&xml, &targets, &new, false).xml;
        assert!(!parse_scenario_consists(&out2)[0].vehicles[0].flipped);
    }

    #[test]
    fn full_swap_follows_the_new_blueprint_and_reports_the_players_loco() {
        // consist 1 is the player's: driver with service key; vehicle 1 an engine with a reskin, vehicle 2 a wagon
        let eng = "<cOwnedEntity><Component><cEngine d:id=\"5\"><Flipped>0</Flipped><UniqueNumber>1</UniqueNumber><DisabledEngine d:type=\"bool\">0</DisabledEngine></cEngine><cPosOri d:id=\"6\"></cPosOri><cEngineSimContainer d:id=\"7\"/><cCargoComponent d:id=\"8\"><InitialLevel/></cCargoComponent></Component><BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>RV\\loco.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID><ReskinBlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>R</Provider><Product>S</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>RV\\skin.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></ReskinBlueprintID><Name>loco</Name></cOwnedEntity>";
        let wagon = ENT.replace("{f}", "0").replace("{n}", "2").replace("{id}", "RV\\w.xml");
        let driver = "<Driver><cDriver d:id=\"9\"><PlayerDriver d:type=\"bool\">1</PlayerDriver><ServiceName><Localisation-cUserLocalisedString><English>Go</English><Key>key-1</Key></Localisation-cUserLocalisedString></ServiceName></cDriver></Driver>";
        let xml = format!("<cRecordSet><Record><cConsist d:id=\"1\"><RailVehicles>{eng}{wagon}</RailVehicles>{driver}</cConsist></Record></cRecordSet>");
        let list = parse_scenario_consists(&xml);
        assert_eq!(list[0].vehicles[0].blueprint, bp("P", "Q", "RV\\loco.xml"));
        let info = BlueprintInfo { kind: Some(VehicleKind::Wagon), cargo: vec![("5".into(), "0000000000001440".into())], children: 0, ..Default::default() };
        let new = NewVehicle { blueprint: bp("N", "M", "RV\\box.xml"), name: None, mass: None, info: Some(info) };
        let s = swap_vehicles(&xml, &swap_targets(&list, 1, &[1], Scope::Selected), &new, true);
        assert_eq!(s.count, 1);
        let after = parse_scenario_consists(&s.xml);
        assert_eq!((after[0].vehicles[0].kind, after[0].vehicles[0].blueprint.clone()), (VehicleKind::Wagon, bp("N", "M", "RV\\box.xml")));
        assert!(!s.xml.contains("cEngineSimContainer") && !s.xml.contains("DisabledEngine"));
        assert!(!s.xml.contains("RV\\skin.xml"), "old reskin emptied");
        assert!(s.xml.contains("<InitialLevel><e d:type=\"sFloat32\" d:alt_encoding=\"0000000000001440\" d:precision=\"string\">5</e></InitialLevel>"));
        assert_eq!(after[0].vehicles[1].blueprint.id, "RV\\w.xml", "the wagon stays");
        assert_eq!(s.player, vec![PlayerChange { key: "key-1".into(), old: bp("P", "Q", "RV\\loco.xml"), new: bp("N", "M", "RV\\box.xml"), display: Default::default() }]);
        // a reskin as the new vehicle: the reskinned vehicle becomes the own blueprint, the reskin goes to its place
        let skin = NewVehicle { blueprint: bp("R2", "S2", "RV\\skin2.xml"), name: None, mass: None, info: Some(BlueprintInfo { kind: Some(VehicleKind::Engine), reskin_of: Some(bp("B", "C", "RV\\base.xml")), ..Default::default() }) };
        let s2 = swap_vehicles(&xml, &swap_targets(&list, 1, &[1], Scope::Selected), &skin, true);
        assert_eq!(parse_scenario_consists(&s2.xml)[0].vehicles[0].blueprint, bp("B", "C", "RV\\base.xml"));
        assert!(s2.xml.contains("<Provider>R2</Provider><Product>S2</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>RV\\skin2.xml</BlueprintID>"));
        assert_eq!(s2.player[0].new, bp("B", "C", "RV\\base.xml"));
    }

    /// Two consists: 1 = vehicles a (AB100) and b (AB200) with a driver whose `InitialRV` lists both and whose
    /// instruction refers to AB100 (plus an empty reference); 2 = vehicle c with number `n2`.
    fn numbered(n2: &str) -> String {
        let ent = |id: &str, n: &str| ENT.replace("{f}", "0").replace("{n}", n).replace("{id}", id);
        let driver = "<Driver><cDriver d:id=\"9\"><InitialRV><e d:type=\"cDeltaString\">AB100</e><e d:type=\"cDeltaString\">AB200</e></InitialRV><DriverInstructionContainer><DeltaTarget><cDriverInstructionTarget d:id=\"10\"><RailVehicleNumber><e d:type=\"cDeltaString\">AB100</e></RailVehicleNumber></cDriverInstructionTarget><cDriverInstructionTarget d:id=\"11\"><RailVehicleNumber><e d:type=\"cDeltaString\"></e></RailVehicleNumber></cDriverInstructionTarget></DeltaTarget></DriverInstructionContainer></cDriver></Driver>";
        format!(
            "<cRecordSet><Record><cConsist d:id=\"1\"><RailVehicles>{}{}</RailVehicles>{driver}</cConsist></Record><Record><cConsist d:id=\"2\"><RailVehicles>{}</RailVehicles></cConsist></Record></cRecordSet>",
            ent("RV\\a.xml", "AB100"),
            ent("RV\\b.xml", "AB200"),
            ent("RV\\c.xml", n2)
        )
    }

    fn numbers_of(xml: &str) -> Vec<String> {
        parse_scenario_consists(xml).iter().flat_map(|c| c.vehicles.iter().map(|v| v.number.clone())).collect()
    }

    #[test]
    fn numbers_are_kept_by_default_and_renewed_with_their_references_on_request() {
        let xml = numbered("C1");
        let list = parse_scenario_consists(&xml);
        let with_list = |numbers: &[&str]| NewVehicle { blueprint: bp("N", "M", "RV\\z.xml"), name: None, mass: None, info: Some(BlueprintInfo { kind: Some(VehicleKind::Wagon), numbers: numbers.iter().map(|n| n.to_string()).collect(), ..Default::default() }) };
        let first = swap_targets(&list, 1, &[1], Scope::Selected);
        // default: the number stays, also with a numbering list
        let kept = swap_vehicles(&xml, &first, &with_list(&["L1"]), true);
        assert_eq!(numbers_of(&kept.xml), vec!["AB100", "AB200", "C1"]);
        assert_eq!(kept.renumbered, 0);
        assert_eq!(swap_vehicles_numbered(&xml, &first, &with_list(&["L1"]), true, None).xml, kept.xml);
        // a number an instruction names stays, with the instruction and the InitialRV, and that is no problem
        let mut seven = || 7u32;
        let s = swap_vehicles_numbered(&xml, &first, &with_list(&["AB200", "L1"]), true, Some(&mut seven));
        assert_eq!((s.count, s.renumbered, s.kept_numbers.len()), (1, 0, 0));
        assert_eq!(numbers_of(&s.xml), vec!["AB100", "AB200", "C1"]);
        assert!(s.xml.contains("<InitialRV><e d:type=\"cDeltaString\">AB100</e><e d:type=\"cDeltaString\">AB200</e></InitialRV>"));
        assert!(s.xml.contains("<RailVehicleNumber><e d:type=\"cDeltaString\">AB100</e></RailVehicleNumber>"));
        // one nobody names is renewed from the numbering list: the free entry, InitialRV at the same place moves along
        let s = swap_vehicles_numbered(&xml, &swap_targets(&list, 1, &[2], Scope::Selected), &with_list(&["AB100", "L1"]), true, Some(&mut seven));
        assert_eq!((s.renumbered, numbers_of(&s.xml)), (1, vec!["AB100".to_string(), "L1".into(), "C1".into()]), "AB100 is taken: the free list entry");
        assert!(s.xml.contains("<e d:type=\"cDeltaString\">L1</e></InitialRV>"));
        assert!(s.xml.contains("<RailVehicleNumber><e d:type=\"cDeltaString\"></e></RailVehicleNumber>"), "empty reference untouched");
        // no list: the "change number" rule (prefix kept, three random digits); the other vehicles stay
        let second = swap_targets(&list, 1, &[2], Scope::Selected);
        let s = swap_vehicles_numbered(&xml, &second, &with_list(&[]), true, Some(&mut seven));
        assert_eq!(numbers_of(&s.xml), vec!["AB100", "AB007", "C1"]);
        assert!(s.xml.contains("<e d:type=\"cDeltaString\">AB100</e><e d:type=\"cDeltaString\">AB007</e></InitialRV>"));
        assert!(s.xml.contains("<RailVehicleNumber><e d:type=\"cDeltaString\">AB100</e></RailVehicleNumber>"), "reference to the other vehicle stays");
        // a number shorter than three characters and no list: a fresh GUID
        let third = swap_targets(&list, 2, &[1], Scope::Selected);
        let s = swap_vehicles_numbered(&xml, &third, &with_list(&[]), true, Some(&mut seven));
        let g = numbers_of(&s.xml)[2].clone();
        assert_eq!((g.len(), g.matches('-').count(), &g[14..15]), (36, 4, "4"), "{g}");
        // a number two vehicles share that an instruction refers to: kept
        let dup = numbered("AB100");
        let dl = parse_scenario_consists(&dup);
        let s = swap_vehicles_numbered(&dup, &swap_targets(&dl, 1, &[1], Scope::Selected), &with_list(&["L1"]), true, Some(&mut seven));
        assert_eq!((s.count, s.renumbered), (1, 0));
        assert!(s.kept_numbers.is_empty());
        assert_eq!(numbers_of(&s.xml), vec!["AB100", "AB200", "AB100"]);
        // ... but a shared number no instruction refers to is renewed (the other consist's InitialRV stays)
        let dup2 = numbered("AB200");
        let s = swap_vehicles_numbered(&dup2, &swap_targets(&parse_scenario_consists(&dup2), 2, &[1], Scope::Selected), &with_list(&["L1"]), true, Some(&mut seven));
        assert_eq!(numbers_of(&s.xml), vec!["AB100", "AB200", "L1"]);
        assert!(s.xml.contains("<e d:type=\"cDeltaString\">AB100</e><e d:type=\"cDeltaString\">AB200</e></InitialRV>"));
        // several vehicles in one swap never get the same number: vehicles 1 and 2 of a train nobody gives orders for
        let free = xml.replace(">AB100</e></RailVehicleNumber>", "></e></RailVehicleNumber>");
        let all = swap_targets(&list, 1, &[1, 2], Scope::Selected);
        let s = swap_vehicles_numbered(&free, &all, &with_list(&["L1"]), true, Some(&mut seven));
        let n = numbers_of(&s.xml);
        assert_eq!(n[0], "L1");
        assert!(n[1] != "L1" && n[1] != "AB200" && n[1].starts_with("AB"), "{n:?}");
    }

    #[test]
    fn stale_targets_are_not_swapped_and_the_check_sees_every_change() {
        let xml = scenario(&[&[("RailVehicles\\a.xml", "0"), ("RailVehicles\\b.xml", "0")]]);
        let list = parse_scenario_consists(&xml);
        let new = NewVehicle { blueprint: bp("N", "M", "RailVehicles\\z.xml"), name: None, mass: None, info: None };
        // the list says vehicle 1 is b (it was read before the file changed): nothing is swapped
        let mut stale = swap_targets(&list, 1, &[1], Scope::Selected);
        stale[0].old = bp("P", "Q", "RailVehicles\\b.xml");
        let s = swap_vehicles(&xml, &stale, &new, true);
        assert_eq!((s.count, s.xml == xml, s.mismatched.len()), (0, true, 1));
        assert!(s.mismatched[0].contains("erwartet P\\Q\\RailVehicles\\b.xml"));
        // a target past the end of the consist
        let gone = Target { consist: 1, pos: 9, flipped: false, old: bp("P", "Q", "x.xml") };
        assert_eq!(swap_vehicles(&xml, &[gone], &new, true).mismatched.len(), 1);
        // the check: the intended vehicle swapped and nothing else
        let good = swap_targets(&list, 1, &[1], Scope::Selected);
        let s = swap_vehicles(&xml, &good, &new, true);
        let expect: Vec<(Target, BlueprintRef)> = s.done.iter().map(|t| (t.clone(), new.blueprint.clone())).collect();
        assert!(check_swapped(&list, &s.xml, &expect).is_empty());
        // another vehicle changed as well, or the expected one not
        let both = swap_vehicles(&s.xml, &swap_targets(&parse_scenario_consists(&s.xml), 1, &[2], Scope::Selected), &new, true).xml;
        assert!(check_swapped(&list, &both, &expect).iter().any(|p| p.contains("ungewollt")));
        assert!(check_swapped(&list, &xml, &expect).iter().any(|p| p.contains("nicht N\\M")));
    }

    #[test]
    fn blueprint_paths_with_ampersand_are_escaped() {
        let xml = scenario(&[&[("RailVehicles\\a.xml", "0")]]);
        let list = parse_scenario_consists(&xml);
        let amp = bp("DTG", "TGVReseauPack01", "RailVehicles\\Electric\\TGV_Reseau_Blue&Silver\\PassengerCars\\R1-R8\\TGV_R1_B&S.xml");
        let new = NewVehicle { blueprint: amp.clone(), name: Some("R1 B&S".into()), mass: None, info: None };
        let s = swap_vehicles(&xml, &swap_targets(&list, 1, &[1], Scope::Selected), &new, true);
        assert_eq!(s.count, 1);
        assert!(s.xml.contains("TGV_Reseau_Blue&amp;Silver\\PassengerCars\\R1-R8\\TGV_R1_B&amp;S.xml</BlueprintID>"));
        assert!(s.xml.contains("<Name>R1 B&amp;S</Name>"));
        assert!(!s.xml.contains("B&S"), "no bare '&' left");
        // read back unescaped, so the check compares the real path
        assert_eq!(parse_scenario_consists(&s.xml)[0].vehicles[0].blueprint, amp);
        let expect = vec![(s.done[0].clone(), amp)];
        assert!(check_swapped(&list, &s.xml, &expect).is_empty());
    }

    #[test]
    fn swaps_blueprint_only_when_name_or_mass_is_absent() {
        // no <Name> and no <TotalMass>: the blueprint is swapped anyway
        let xml = scenario(&[&[("RailVehicles\\a.xml", "0")]]).replace("<Name>RailVehicles\\a.xml</Name>", "");
        let list = parse_scenario_consists(&xml);
        let new = NewVehicle { blueprint: bp("N", "M", "RailVehicles\\z.xml"), name: Some("Z".into()), mass: Some(40.0), info: None };
        let Swapped { xml: out, count: n, .. } = swap_vehicles(&xml, &targets_using(&list, &bp("p", "q", "railvehicles/A.xml")), &new, true);
        assert_eq!(n, 1);
        assert_eq!(parse_scenario_consists(&out)[0].vehicles[0].blueprint.path(), "N\\M\\RailVehicles\\z.xml");
    }

    #[test]
    fn missing_check_finds_loose_and_archived_blueprints_in_any_spelling() {
        use std::io::Write;
        let assets = std::env::temp_dir().join(format!("ts-vswap-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&assets);
        let loco = assets.join("Prov").join("Pack").join("RailVehicles").join("Loco");
        std::fs::create_dir_all(&loco).unwrap();
        std::fs::write(loco.join("Engine.bin"), b"SERZ\0\0\x01\0..cEngineBlueprint..").unwrap();
        std::fs::write(loco.join("Bogie.bin"), b"SERZ\0\0\x01\0..cBogieBlueprint..").unwrap();
        // an archive in the product folder, entry with its own case and forward slashes
        let ap_dir = assets.join("Prov").join("ApPack");
        std::fs::create_dir_all(&ap_dir).unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(ap_dir.join("ApPack.ap")).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        z.start_file::<_, ()>("RailVehicles/Wagons/BoxCar.bin", o).unwrap();
        z.write_all(b"SERZ\0\0\x01\0..cWagonBlueprint..").unwrap();
        z.finish().unwrap();

        let index = AssetIndex::scan(&assets).unwrap();
        for (p, q, id) in [("Prov", "Pack", "RailVehicles\\Loco\\Engine.xml"), ("prov", "PACK", "railvehicles/loco/engine.xml"), ("Prov", "ApPack", "RailVehicles\\Wagons\\BoxCar.xml"), ("PROV", "appack", "railvehicles/wagons/boxcar.XML")] {
            assert!(is_installed(&bp(p, q, id), &index), "{p}\\{q}\\{id} counts as installed");
        }
        assert!(!is_installed(&bp("Prov", "Pack", "RailVehicles\\Loco\\Gone.xml"), &index));
        assert_eq!(missing_reason(&bp("Prov", "Pack", "RailVehicles\\Gone.xml"), &index), MissingReason::File);
        assert_eq!(missing_reason(&bp("prov", "appack", "RailVehicles\\Gone.xml"), &index), MissingReason::File);
        assert_eq!(missing_reason(&bp("Prov", "Other", "RailVehicles\\Gone.xml"), &index), MissingReason::Product);
        assert_eq!(missing_reason(&bp("Nobody", "Pack", "RailVehicles\\Gone.xml"), &index), MissingReason::Provider);

        let _ = std::fs::remove_dir_all(&assets);
    }

    /// Opt-in (`TS_RAILWORKS`): a copy of a real scenario in a temp route folder; its first vehicle is swapped to the
    /// blueprint of a vehicle of another kind from the same scenario and back. The files must convert, the read-back
    /// must find no problem and the install stays untouched.
    #[test]
    fn real_scenario_copy_swaps_across_kinds_and_back() {
        let Some(rw) = crate::testenv::railworks() else { return };
        let serz = rw.join("serz64.exe");
        let index = AssetIndex::scan(&rw.join("Assets")).unwrap();
        let tmp = std::env::temp_dir().join(format!("ts-vswap-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let Ok(routes) = std::fs::read_dir(rw.join("Content").join("Routes")) else { return };
        for scen in routes.flatten().filter_map(|r| std::fs::read_dir(r.path().join("Scenarios")).ok()).flatten().flatten() {
            let (bin, props) = (scen.path().join("Scenario.bin"), scen.path().join("ScenarioProperties.xml"));
            if !bin.is_file() || !props.is_file() {
                continue;
            }
            let route = tmp.join("route");
            let dir = route.join("Scenarios").join("s");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::copy(&bin, dir.join("Scenario.bin")).unwrap();
            std::fs::copy(&props, dir.join("ScenarioProperties.xml")).unwrap();
            let work = tmp.join("work");
            let Ok(list) = scc::read_scenario_consists(&route, "s", &serz, &work) else { continue };
            let all: Vec<_> = list.iter().flat_map(|c| c.vehicles.iter().map(move |v| (c.index, v.clone()))).filter(|(_, v)| is_installed(&v.blueprint, &index)).collect();
            let Some((c, first)) = all.iter().find(|(_, v)| v.kind == VehicleKind::Engine).cloned() else { continue };
            let Some((_, other)) = all.iter().find(|(_, v)| v.kind == VehicleKind::Wagon).cloned() else { continue };
            let target = vec![Target { consist: c, pos: first.pos, flipped: first.flipped, old: first.blueprint.clone() }];
            let to_wagon = NewVehicle::read(&other.blueprint, true, Some(&index), &rw.join("Assets"), &serz, &work);
            if to_wagon.info.as_ref().and_then(|i| i.kind) != Some(VehicleKind::Wagon) {
                continue;
            }
            let bin_before = std::fs::read(dir.join("Scenario.bin")).unwrap();
            // a stale target (another old blueprint than the file has) writes nothing
            let mut stale = target.clone();
            stale[0].old = other.blueprint.clone();
            let o = swap_vehicles_in(&route, "s", &serz, &work, &[(stale, to_wagon.clone())], true);
            assert!(matches!(&o, SwapOutcome::Failed(e) if e.contains("erwartet")), "{o:?}");
            assert_eq!(std::fs::read(dir.join("Scenario.bin")).unwrap(), bin_before);
            let o = swap_vehicles_in(&route, "s", &serz, &work, &[(target.clone(), to_wagon)], true);
            let SwapOutcome::WrittenOk(r) = o else { panic!("{o:?}") };
            assert_eq!(r.swapped, 1);
            let after = scc::read_scenario_consists(&route, "s", &serz, &work).unwrap();
            let v = after.iter().find(|x| x.index == c).unwrap().vehicles.iter().find(|v| v.pos == first.pos).unwrap().clone();
            assert_eq!(v.kind, VehicleKind::Wagon);
            let back = NewVehicle::read(&first.blueprint, true, Some(&index), &rw.join("Assets"), &serz, &work);
            // the target now has the wagon: the list must be read again first
            let fresh = scc::read_scenario_consists(&route, "s", &serz, &work).unwrap();
            let t2 = targets_using(&fresh, &other.blueprint).into_iter().filter(|t| t.consist == c && t.pos == first.pos).collect::<Vec<_>>();
            let r2 = swap_vehicles_in(&route, "s", &serz, &work, &[(t2, back)], true);
            assert!(matches!(r2, SwapOutcome::WrittenOk(_)), "{r2:?}");
            assert!(dir.join("Scenario.bin.bak").is_file());
            // a blueprint path with '&' (written escaped; unescaped serz64 would write a stub)
            let amp = BlueprintRef { provider: "DTG".into(), product: "TGVReseauPack01".into(), id: "RailVehicles\\Electric\\TGV_Reseau_Blue&Silver\\PassengerCars\\R1-R8\\TGV_R1_B&S.xml".into() };
            if is_installed(&amp, &index) {
                let nv = NewVehicle::read(&amp, true, Some(&index), &rw.join("Assets"), &serz, &work);
                let fresh = scc::read_scenario_consists(&route, "s", &serz, &work).unwrap();
                let t3 = fresh.iter().find(|x| x.index == c).and_then(|x| x.vehicles.iter().find(|v| v.pos == first.pos).map(|v| Target::of(x, v))).unwrap();
                let r3 = swap_vehicles_in(&route, "s", &serz, &work, &[(vec![t3], nv)], true);
                assert!(r3.file_changed() && r3.report().is_some(), "{r3:?}");
                let after = scc::read_scenario_consists(&route, "s", &serz, &work).unwrap();
                let v = after.iter().find(|x| x.index == c).unwrap().vehicles.iter().find(|v| v.pos == first.pos).unwrap().clone();
                assert_eq!(normalize(&v.blueprint.path()), normalize(&amp.path()));
            }
            let _ = std::fs::remove_dir_all(&tmp);
            return;
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn similar_blueprints_score_higher() {
        let target = bp("DTG", "Class66Pack", "RailVehicles\\Diesel\\Class66\\EWS\\Class66.xml");
        let same_pack = bp("DTG", "Class66Pack", "RailVehicles\\Diesel\\Class66\\GBRf\\Class66.xml");
        let elsewhere = bp("RSC", "Class66", "RailVehicles\\Diesel\\Class66\\EWS\\Class66_v2.xml");
        let other = bp("Other", "Misc", "RailVehicles\\Wagons\\Box\\box.xml");
        assert!(similarity(&target, &same_pack) > similarity(&target, &elsewhere));
        assert!(similarity(&target, &elsewhere) > similarity(&target, &other));
    }

    #[test]
    fn tokens_split_words_and_numbers() {
        assert_eq!(tokens("RailVehicles\\Diesel\\Class66\\c66_EWS.xml").into_iter().collect::<Vec<_>>(), vec!["66", "c", "class", "diesel", "ews"]);
        assert_eq!(levenshtein("kitten", "sitting"), 3);
    }

    #[test]
    fn swap_write_keeps_numbered_backups() {
        let dir = std::env::temp_dir().join(format!("ts_swap_backup_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (bin, props) = (dir.join("Scenario.bin"), dir.join("ScenarioProperties.xml"));
        std::fs::write(&bin, b"b1").unwrap();
        std::fs::write(&props, b"p1").unwrap();
        for (b, p) in [(b"b2", b"p2"), (b"b3", b"p3")] {
            assert!(write_swapped(&[(bin.clone(), b.to_vec()), (props.clone(), p.to_vec())]).is_ok());
        }
        assert_eq!(std::fs::read(dir.join("Scenario.bin.bak")).unwrap(), b"b1");
        assert_eq!(std::fs::read(dir.join("Scenario.bin.bak1")).unwrap(), b"b2");
        assert_eq!(std::fs::read(dir.join("ScenarioProperties.xml.bak1")).unwrap(), b"p2");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
