//! The cache of installed rail vehicles in the app: which providers the user chose, reading them in the background
//! (progress, cancel) and the provider checklist. The data and the reading are in `ts_core::vehicle_cache`; the file
//! is `vehicle_cache.txt` next to the program.
//!
//! Nothing is read unless the user ticks providers and starts it. Once providers are chosen, every new asset index
//! (start of the program, "Neu prüfen") rechecks them: only new or changed files are read.
//!
//! Which providers the scenario workspace offers is a setting ([`ProviderMode`], file `vehicle_template.txt` next to
//! the program): all loaded ones (the default), a template plus the providers added for the open scenario, or only the
//! providers added for the open scenario. The cache itself always keeps everything loaded; only what is offered
//! changes ([`App::offered_cache`]).
//!
//! The state sits in a `RefCell` of the app, because the swap windows that show the picker are drawn through `&App`.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{spawn_slot, Slot};
use crate::theme::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::Ordering;
use ts_core::vehicle_cache::{self as vc, Paths, Progress, ProviderEntry, RefreshReport, VehicleCache, VehicleClass, Want};

/// A running read of the chosen providers.
struct ScanJob {
    progress: Arc<Progress>,
    slot: Slot<(VehicleCache, RefreshReport, Option<String>)>,
}

/// Which providers the scenario workspace offers replacements from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ProviderMode {
    /// Every provider ever loaded into the cache.
    #[default]
    All,
    /// The providers of the template plus those added for the open scenario.
    Template,
    /// Only the providers added for the open scenario.
    Empty,
}

impl ProviderMode {
    const ALL: [ProviderMode; 3] = [ProviderMode::All, ProviderMode::Template, ProviderMode::Empty];

    fn code(self) -> &'static str {
        match self {
            ProviderMode::All => "all",
            ProviderMode::Template => "template",
            ProviderMode::Empty => "empty",
        }
    }

    fn from_code(c: &str) -> Self {
        Self::ALL.into_iter().find(|m| m.code() == c.trim()).unwrap_or_default()
    }
}

/// The setting of the offered providers as kept in `vehicle_template.txt`: the mode and the template (`Provider` or
/// `Provider\Product`, nothing else).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ProviderPrefs {
    pub mode: ProviderMode,
    pub template: Vec<String>,
}

const PREFS_MAGIC: &str = "TS-VEHICLE-TEMPLATE\t1";

impl ProviderPrefs {
    pub(crate) fn to_text(&self) -> String {
        let mut s = format!("{PREFS_MAGIC}\nM\t{}\n", self.mode.code());
        for t in &self.template {
            s.push_str(&format!("S\t{}\n", t.replace(['\t', '\r', '\n'], " ")));
        }
        s
    }

    /// Reads the file text; another or no header gives the default.
    pub(crate) fn from_text(text: &str) -> Self {
        let mut lines = text.lines();
        if lines.next().map(str::trim_end) != Some(PREFS_MAGIC) {
            return Self::default();
        }
        let mut p = Self::default();
        for l in lines {
            match l.split_once('\t') {
                Some(("M", m)) => p.mode = ProviderMode::from_code(m),
                Some(("S", t)) if !t.trim().is_empty() => p.template.push(t.trim().to_string()),
                _ => {}
            }
        }
        p.template = merge_selection(&p.template, &[]);
        p
    }
}

/// `Provider` and `Provider\Product` entries of `a` and `b` together, each once (any case, the first spelling), a
/// product left out when its whole provider is there; sorted by lower case.
pub(crate) fn merge_selection(a: &[String], b: &[String]) -> Vec<String> {
    let mut ticks = BTreeMap::new();
    for x in a.iter().chain(b) {
        let x = x.trim().trim_end_matches(['\\', '/']).replace('/', "\\");
        if !x.is_empty() {
            ticks.entry(x.to_lowercase()).or_insert(x);
        }
    }
    ticks_selection(&ticks)
}

/// The entries of checklist ticks (lower case → spelling): a ticked provider covers its products.
fn ticks_selection(ticks: &BTreeMap<String, String>) -> Vec<String> {
    ticks.iter().filter(|(k, _)| k.split_once('\\').is_none_or(|(prov, _)| !ticks.contains_key(prov))).map(|(_, v)| v.clone()).collect()
}

/// Ticks or unticks one package. A ticked provider stands for all its packages: unticking one of them keeps the
/// others ticked one by one, and ticking the last missing one makes it the whole provider again.
fn tick_product(ticks: &mut BTreeMap<String, String>, provider: &str, products: &[(String, usize)], product: &str, on: bool) {
    let pk = provider.to_lowercase();
    let key = |x: &str| format!("{pk}\\{}", x.to_lowercase());
    if ticks.remove(&pk).is_some() {
        for (x, _) in products {
            ticks.insert(key(x), format!("{provider}\\{x}"));
        }
    }
    if on {
        ticks.insert(key(product), format!("{provider}\\{product}"));
        if products.iter().all(|(x, _)| ticks.contains_key(&key(x))) {
            for (x, _) in products {
                ticks.remove(&key(x));
            }
            ticks.insert(pk, provider.to_string());
        }
    } else {
        ticks.remove(&key(product));
    }
}

/// The providers the workspace offers: `None` = every loaded one (mode "all"), else the template (mode "template"
/// only) together with the providers added for the open scenario.
pub(crate) fn effective_providers(mode: ProviderMode, template: &[String], extras: &[String]) -> Option<Vec<String>> {
    match mode {
        ProviderMode::All => None,
        ProviderMode::Template => Some(merge_selection(template, extras)),
        ProviderMode::Empty => Some(merge_selection(extras, &[])),
    }
}

/// Ticks, open product lists and search of one provider checklist.
#[derive(Default)]
pub(crate) struct Checklist {
    /// Lower-case `provider` or `provider\product` → spelling.
    ticks: BTreeMap<String, String>,
    expanded: BTreeSet<String>,
    search: String,
}

impl Checklist {
    fn set(&mut self, selection: &[String]) {
        self.ticks = selection.iter().map(|x| (x.to_lowercase(), x.clone())).collect();
    }

    pub(crate) fn add(&mut self, entries: &[String]) {
        for x in entries {
            self.ticks.insert(x.to_lowercase(), x.clone());
        }
    }

    /// The ticked entries (a ticked provider covers its products).
    pub(crate) fn selection(&self) -> Vec<String> {
        ticks_selection(&self.ticks)
    }
}

/// What the offered cache was made from: cache generation and the offered providers (`None` = all).
type OfferedKey = (u64, Option<Vec<String>>);

/// The vehicle cache and the provider checklist.
#[derive(Default)]
pub(crate) struct VehicleStore {
    loaded: bool,
    cache: Arc<VehicleCache>,
    /// Counts up whenever `cache` changes (pickers recompute their lists then).
    pub generation: u64,
    job: Option<ScanJob>,
    /// Provider list of the asset index it was made from (pointer of the index).
    providers: Option<(usize, Arc<Vec<ProviderEntry>>)>,
    /// The checklist is open (always shown while no provider is chosen).
    panel_open: bool,
    /// The checklist of the cached providers.
    check: Checklist,
    ticks_from: Option<u64>,
    note: Option<(String, bool)>,
    /// The setting of the offered providers (read from its file the first time) and the checklist of the template.
    prefs: Option<ProviderPrefs>,
    template: Checklist,
    /// The dialog to edit the template is open.
    template_dialog: bool,
    /// The dialog needs the asset index and none exists yet: the app starts building it.
    pub(crate) want_index: bool,
    /// Why the last change of the setting could not be written.
    prefs_error: Option<String>,
    /// The part of the cache the workspace offers, and a counter of its changes.
    offered: Option<(OfferedKey, Arc<VehicleCache>)>,
    offered_gen: u64,
}

/// The cache file next to the program.
fn cache_path() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default().join("vehicle_cache.txt")
}

/// The file of the asset scan's blueprint header results, next to the program.
pub(crate) fn head_cache_path() -> PathBuf {
    cache_path().with_file_name("blueprint_heads.txt")
}

/// The swap history file next to the program.
pub(crate) fn history_path() -> PathBuf {
    cache_path().with_file_name("vehicle_swap_history.txt")
}

/// The file of the offered providers setting next to the program.
fn prefs_path() -> PathBuf {
    cache_path().with_file_name("vehicle_template.txt")
}

pub(crate) fn class_label(c: VehicleClass) -> String {
    tr(match c {
        VehicleClass::ElectricLoco => "E-Lok",
        VehicleClass::DieselLoco => "Diesellok",
        VehicleClass::SteamLoco => "Dampflok",
        VehicleClass::Emu => "Elektrotriebzug (EMU)",
        VehicleClass::Dmu => "Dieseltriebzug (DMU)",
        VehicleClass::PassengerCoach => "Personenwagen",
        VehicleClass::FreightWagon => "Güterwagen",
        VehicleClass::Tender => "Tender",
        VehicleClass::Other => "Sonstiges",
        VehicleClass::Unknown => "unbekannt",
    })
}

/// What the suggestions are for, as text.
pub(crate) fn want_label(w: Want) -> String {
    match w {
        Want::Class(c) => class_label(c),
        Want::Kind(k) => crate::scenario_vehicle_swap::kind_label(k),
        Want::Any => tr("alle Arten"),
    }
}

/// The first `max` entries of the template joined by commas, and "+n" for the rest (empty for an empty template).
pub(crate) fn template_names(template: &[String], max: usize) -> String {
    let mut s = template.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if template.len() > max {
        s.push_str(&format!(" +{}", template.len() - max));
    }
    s
}

/// The height a list may take so that `reserve` points stay below it in what is visible of `ui`.
pub(crate) fn room_below(ui: &egui::Ui, reserve: f32) -> f32 {
    (ui.clip_rect().bottom() - ui.cursor().top() - reserve).max(120.0)
}

/// A ticked row that cannot be changed here (it comes from the template). Only the box is greyed out:
/// the text stays readable.
fn covered_row(ui: &mut egui::Ui, text: RichText) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ui.spacing().icon_spacing;
        ui.add_enabled(false, egui::Checkbox::without_text(&mut true));
        ui.label(text)
    })
    .inner
}

/// Search, all/none, count and the provider rows with their products (`cached`: vehicles in the cache per lower-case
/// provider). Entries covered by `locked` (lower case) show ticked and cannot be changed, providers in `own` (lower
/// case) are marked as the route's. The rows scroll within
/// `max_height`; `f32::INFINITY` lets them fill the remaining height (in a dialog).
pub(crate) fn checklist(ui: &mut egui::Ui, id: &str, list: &[ProviderEntry], c: &mut Checklist, cached: &HashMap<String, usize>, locked: &BTreeSet<String>, own: &BTreeSet<String>, max_height: f32) {
    let q = c.search.to_lowercase();
    let shown: Vec<&ProviderEntry> = list.iter().filter(|p| q.is_empty() || p.provider.to_lowercase().contains(&q) || p.products.iter().any(|(x, _)| x.to_lowercase().contains(&q))).collect();
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::TextEdit::singleline(&mut c.search).hint_text(tr("🔍 Anbieter oder Paket suchen")).desired_width(240.0));
        if ui.small_button(tr("Alle")).on_hover_text(tr("Alle angezeigten Anbieter ankreuzen")).clicked() {
            for p in shown.iter().filter(|p| !locked.contains(&p.provider.to_lowercase())) {
                c.ticks.insert(p.provider.to_lowercase(), p.provider.clone());
            }
        }
        if ui.small_button(tr("Keine")).on_hover_text(tr("Bei allen angezeigten Anbietern das Kreuz entfernen")).clicked() {
            for p in &shown {
                let pre = format!("{}\\", p.provider.to_lowercase());
                c.ticks.retain(|k, _| *k != p.provider.to_lowercase() && !k.starts_with(&pre));
            }
        }
        ui.label(RichText::new(tf("{} Anbieter mit Fahrzeug-Ordnern, {} angekreuzt", &[&list.len(), &c.ticks.keys().map(|k| k.split('\\').next().unwrap_or(k)).collect::<BTreeSet<_>>().len()])).color(MUTED).size(12.0));
    });
    ui.add_space(4.0);
    egui::ScrollArea::vertical().id_salt(id).max_height(max_height).auto_shrink([false, max_height.is_finite()]).show(ui, |ui| {
        for p in &shown {
            let pk = p.provider.to_lowercase();
            let fixed = locked.contains(&pk);
            ui.horizontal(|ui| {
                let mut on = fixed || c.ticks.contains_key(&pk);
                if fixed {
                    covered_row(ui, RichText::new(&p.provider).strong()).on_hover_text(tr("Aus der Vorlage"));
                } else {
                    // a dash while only some packages are ticked; a click then takes all of them
                    let pre = format!("{pk}\\");
                    let partly = !on && c.ticks.keys().any(|k| k.starts_with(&pre));
                    if ui.add(egui::Checkbox::new(&mut on, RichText::new(&p.provider).strong()).indeterminate(partly)).changed() {
                        c.ticks.retain(|k, _| !k.starts_with(&pre));
                        if on {
                            c.ticks.insert(pk.clone(), p.provider.clone());
                        } else {
                            c.ticks.remove(&pk);
                        }
                    }
                }
                if own.contains(&pk) {
                    ui.label(RichText::new(tr("auf dieser Strecke")).color(MUTED).size(11.5));
                }
                let mut info = tf("{} Dateien", &[&p.files()]);
                if let Some(n) = cached.get(&pk) {
                    info.push_str(&format!(" · {}", tf("{} Fahrzeuge zwischengespeichert", &[n])));
                }
                ui.label(RichText::new(info).color(MUTED).size(11.5)).on_hover_text(tr("Dateien unter RailVehicles (lose und in .ap), auch Drehgestelle, Sounds und andere Teile. Wie viele davon Fahrzeuge sind, zeigt sich nach dem Einlesen."));
                if p.products.len() > 1 || !q.is_empty() {
                    let open = c.expanded.contains(&pk);
                    if ui.small_button(if open { tr("Pakete ▾") } else { tf("Pakete ({}) ▸", &[&p.products.len()]) }).clicked() {
                        if open {
                            c.expanded.remove(&pk);
                        } else {
                            c.expanded.insert(pk.clone());
                        }
                    }
                }
            });
            if c.expanded.contains(&pk) {
                let whole = c.ticks.contains_key(&pk);
                ui.indent((id, &pk), |ui| {
                    for (prod, n) in &p.products {
                        let k = format!("{pk}\\{}", prod.to_lowercase());
                        let fixed = locked.contains(&k);
                        let mut on = whole || fixed || c.ticks.contains_key(&k);
                        let text = format!("{prod}  ·  {}", tf("{} Dateien", &[n]));
                        if fixed || locked.contains(&pk) {
                            covered_row(ui, RichText::new(text).color(MUTED)).on_hover_text(tr("Aus der Vorlage"));
                        } else if ui.checkbox(&mut on, text).changed() {
                            tick_product(&mut c.ticks, &p.provider, &p.products, prod, on);
                        }
                    }
                });
            }
        }
    });
}

impl App {
    fn vehicle_paths(&self) -> (PathBuf, PathBuf, PathBuf) {
        let rw = PathBuf::from(self.railworks.trim());
        (rw.join("Assets"), rw.join("serz64.exe"), std::env::temp_dir().join("ts-tools-vehicle-cache"))
    }

    /// The cache (read from its file the first time).
    pub(crate) fn vehicle_cache(&self) -> Arc<VehicleCache> {
        let mut s = self.vstore.borrow_mut();
        if !s.loaded {
            s.loaded = true;
            s.cache = Arc::new(VehicleCache::load(&cache_path()));
            s.generation += 1;
        }
        s.cache.clone()
    }

    pub(crate) fn vehicle_generation(&self) -> u64 {
        self.vstore.borrow().generation
    }

    /// The setting of the offered providers (read from its file the first time).
    pub(crate) fn provider_prefs(&self) -> ProviderPrefs {
        let mut s = self.vstore.borrow_mut();
        let p = s.prefs.get_or_insert_with(|| ProviderPrefs::from_text(&std::fs::read_to_string(prefs_path()).unwrap_or_default())).clone();
        if s.template.ticks.is_empty() {
            s.template.set(&p.template);
        }
        p
    }

    /// The part of the cache the workspace offers for the providers `extras` added for the open scenario (see
    /// [`effective_providers`]), and a counter that changes whenever it does.
    pub(crate) fn offered_cache(&self, extras: &[String]) -> (Arc<VehicleCache>, u64) {
        let cache = self.vehicle_cache();
        let prefs = self.provider_prefs();
        let set = effective_providers(prefs.mode, &prefs.template, extras);
        let mut s = self.vstore.borrow_mut();
        let key: OfferedKey = (s.generation, set);
        if s.offered.as_ref().map(|(k, _)| k) != Some(&key) {
            let c = match &key.1 {
                None => cache,
                Some(sel) => Arc::new(cache.restricted(sel)),
            };
            s.offered_gen += 1;
            s.offered = Some((key, c));
        }
        (s.offered.as_ref().map(|(_, c)| c.clone()).unwrap_or_default(), s.offered_gen)
    }

    /// The entries of `set` the cache does not read yet.
    pub(crate) fn unloaded_providers(&self, set: &[String]) -> Vec<String> {
        let cache = self.vehicle_cache();
        set.iter().filter(|e| !cache.covers(e)).cloned().collect()
    }

    /// Reads `more` into the cache in addition to the providers it has.
    pub(crate) fn load_providers_too(&self, more: &[String]) {
        let sel = merge_selection(&self.vehicle_cache().selection, more);
        self.start_vehicle_scan(sel, false);
    }

    /// What to suggest for the vehicle `bp` (component kind `kind` in the scenario) and where its class comes from, see
    /// `vehicle_cache::want_for`.
    pub(crate) fn vehicle_want(&self, bp: &BlueprintRef, kind: ts_core::scenario_consists::VehicleKind) -> (Want, vc::ClassSource) {
        let cache = self.vehicle_cache();
        let (assets, serz, work) = self.vehicle_paths();
        vc::want_for(bp, kind, Some(&cache), self.index.as_deref(), &Paths { assets: &assets, serz: &serz, work: &work.join("one") })
    }

    /// Starts reading `selection` (only new and changed files unless `force`). Does nothing while a read runs or
    /// before the asset index is there.
    pub(crate) fn start_vehicle_scan(&self, selection: Vec<String>, force: bool) {
        let Some(index) = self.index.clone() else { return };
        let old = self.vehicle_cache();
        let mut s = self.vstore.borrow_mut();
        if s.job.is_some() {
            return;
        }
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        let (assets, serz, work) = self.vehicle_paths();
        let slot = spawn_slot(move || {
            let (cache, report) = vc::refresh(&index, &Paths { assets: &assets, serz: &serz, work: &work }, &old, selection, force, &p);
            // the refresh used (and removed) a work folder of its own below `work`
            let err = cache.save(&cache_path()).err().map(|e| e.to_string());
            Ok((cache, report, err))
        });
        s.job = Some(ScanJob { progress, slot });
        s.note = None;
    }

    /// After a new asset index: rechecks the chosen providers (reads only new or changed files).
    pub(crate) fn recheck_vehicle_cache(&self) {
        let sel = self.vehicle_cache().selection.clone();
        if !sel.is_empty() {
            self.start_vehicle_scan(sel, false);
        }
    }

    /// Takes the result of a finished read.
    pub(crate) fn poll_vehicle_scan(&self, ctx: &egui::Context) {
        let mut s = self.vstore.borrow_mut();
        let Some(job) = &s.job else { return };
        let done = job.slot.lock().ok().and_then(|mut g| g.take());
        let Some(r) = done else {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
            return;
        };
        s.job = None;
        match r {
            Ok((cache, rep, err)) => {
                let n = cache.len();
                s.cache = Arc::new(cache);
                s.loaded = true;
                s.generation += 1;
                s.note = Some(match err {
                    Some(e) => (tf("Zwischenspeicher nicht gespeichert: {}", &[&e]), false),
                    None if rep.cancelled => (tf("Abgebrochen: {} Fahrzeuge im Zwischenspeicher, der Rest wird beim nächsten Laden gelesen.", &[&n]), false),
                    None => (tf("{} Fahrzeuge im Zwischenspeicher ({} Dateien gelesen, {} unverändert, {} entfernt).", &[&n, &rep.read, &rep.kept, &rep.dropped]), true),
                });
                if !s.cache.selection.is_empty() && !rep.cancelled {
                    s.panel_open = false;
                }
            }
            Err(e) => s.note = Some((tf("Einlesen fehlgeschlagen: {}", &[&e]), false)),
        }
    }

    /// Progress bar with cancel while a read runs; the message of the last read. Returns true while running.
    pub(crate) fn vehicle_scan_status(&self, ui: &mut egui::Ui) -> bool {
        let s = self.vstore.borrow();
        if let Some(job) = &s.job {
            let (done, total) = (job.progress.done.load(Ordering::Relaxed), job.progress.total.load(Ordering::Relaxed));
            let cancelling = job.progress.cancel.load(Ordering::Relaxed);
            let progress = job.progress.clone();
            drop(s);
            ui.horizontal(|ui| {
                let frac = if total == 0 { 0.0 } else { done as f32 / total as f32 };
                ui.add(egui::ProgressBar::new(frac).desired_width(320.0).text(tf("Fahrzeuge werden eingelesen: {} von {}", &[&done, &total])));
                if ui.add_enabled(!cancelling, egui::Button::new(tr("Abbrechen"))).clicked() {
                    progress.cancel.store(true, Ordering::Relaxed);
                }
            });
            return true;
        }
        if let Some((t, ok)) = &s.note {
            ui.colored_label(if *ok { OK } else { WARN }, t);
        }
        false
    }

    /// The running read: files done, files in all, its progress (to cancel it).
    pub(crate) fn vehicle_scan_progress(&self) -> Option<(usize, usize, Arc<Progress>)> {
        let s = self.vstore.borrow();
        let job = s.job.as_ref()?;
        Some((job.progress.done.load(Ordering::Relaxed), job.progress.total.load(Ordering::Relaxed), job.progress.clone()))
    }

    /// The providers with vehicle folders of the current asset index (worked out once per index).
    pub(crate) fn provider_entries(&self) -> Option<Arc<Vec<ProviderEntry>>> {
        let index = self.index.clone()?;
        let key = Arc::as_ptr(&index) as usize;
        let mut s = self.vstore.borrow_mut();
        if s.providers.as_ref().is_none_or(|(k, _)| *k != key) {
            s.providers = Some((key, Arc::new(vc::provider_list(&index))));
        }
        s.providers.as_ref().map(|(_, l)| l.clone())
    }

    /// Vehicles in the cache per lower-case provider.
    pub(crate) fn cached_counts(&self) -> HashMap<String, usize> {
        self.vehicle_cache().providers().into_iter().map(|(p, n)| (p.to_lowercase(), n)).collect()
    }

    /// Opens or closes the provider checklist.
    pub(crate) fn toggle_provider_panel(&self) {
        let mut s = self.vstore.borrow_mut();
        s.panel_open = !s.panel_open;
        s.ticks_from = None;
    }

    pub(crate) fn provider_panel_open(&self) -> bool {
        self.vstore.borrow().panel_open
    }

    /// The provider checklist: search, counts, all/none, read and cache. `first_run` shows the welcome text.
    pub(crate) fn provider_panel(&self, ui: &mut egui::Ui, first_run: bool) {
        let cache = self.vehicle_cache();
        let running = self.vstore.borrow().job.is_some();
        let mut request: Option<(Vec<String>, bool)> = None;
        egui::Frame::new().fill(ACCENT.gamma_multiply(0.10)).stroke(egui::Stroke::new(1.0, ACCENT.gamma_multiply(0.4))).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if first_run {
                ui.label(RichText::new(tr("Wähle die Anbieter, deren Fahrzeuge du nutzen willst")).size(15.0).strong());
                ui.label(RichText::new(tr("Nur die angekreuzten Anbieter werden eingelesen und zwischengespeichert; danach schlägt das Programm passende Fahrzeuge vor (E-Lok für E-Lok, Wagen für Wagen …). Die Auswahl lässt sich jederzeit über „Anbieter verwalten …“ ändern.")).color(MUTED).size(12.0));
            } else {
                ui.label(RichText::new(tr("Anbieter verwalten")).strong());
            }
            let Some(list) = self.provider_entries() else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr("Asset-Index wird aufgebaut …")).color(MUTED));
                });
                return;
            };
            let cached = self.cached_counts();
            let mut s = self.vstore.borrow_mut();
            let s = &mut *s;
            if s.ticks_from != Some(s.generation) {
                s.check.set(&cache.selection);
                s.ticks_from = Some(s.generation);
            }
            // the buttons below and the links of the panel around it stay visible
            let height = room_below(ui, 120.0);
            checklist(ui, "vehicle_providers", &list, &mut s.check, &cached, &BTreeSet::new(), &BTreeSet::new(), height);
            let selection = s.check.selection();
            let mut start = None;
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(!selection.is_empty() && !running, egui::Button::new(RichText::new(tr("Laden & zwischenspeichern")).color(Color32::WHITE).strong()).fill(PRIMARY))
                    .on_hover_text(tr("Liest die Fahrzeuge der angekreuzten Anbieter im Hintergrund ein (bereits gelesene, unveränderte Dateien nicht noch einmal) und merkt sie sich in vehicle_cache.txt neben dem Programm. Nicht mehr angekreuzte Anbieter werden aus dem Zwischenspeicher entfernt."))
                    .clicked()
                {
                    start = Some(false);
                }
                if ui.add_enabled(!selection.is_empty() && !running && !cache.selection.is_empty(), egui::Button::new(tr("Neu einlesen"))).on_hover_text(tr("Liest alle Dateien der angekreuzten Anbieter noch einmal, auch unveränderte.")).clicked() {
                    start = Some(true);
                }
                if !first_run && ui.button(tr("Schließen")).clicked() {
                    s.panel_open = false;
                }
            });
            if let Some(force) = start {
                s.note = None;
                request = Some((selection, force));
            }
        });
        if let Some((sel, force)) = request {
            self.start_vehicle_scan(sel, force);
        }
    }

    /// Settings card "Anbieter für den Fahrzeugtausch": the mode as three choices and, for the template, a summary and
    /// the button of its dialog ([`Self::template_dialog`]). Every change is written to `vehicle_template.txt` at once.
    pub(crate) fn provider_mode_card(&self, ui: &mut egui::Ui) {
        let mut prefs = self.provider_prefs();
        let before = prefs.clone();
        theme::titled_card(ui, &tr("Anbieter für den Fahrzeugtausch"), &tr("Aus welchen Anbietern ein geöffnetes Szenario Ersatz vorschlägt. Eingelesen und zwischengespeichert bleibt alles, was einmal geladen wurde."), |ui| {
            for (m, label, help) in [
                (ProviderMode::All, tr("Alle geladenen merken"), tr("Jeder einmal geladene Anbieter wird in jedem Szenario angeboten.")),
                (ProviderMode::Template, tr("Vorlage verwenden"), tr("Jedes Szenario beginnt mit den Anbietern der Vorlage; im Szenario hinzugefügte gelten nur bis zum nächsten Szenario.")),
                (ProviderMode::Empty, tr("Nichts vorauswählen"), tr("Jedes Szenario beginnt ohne Anbieter; du wählst sie im Szenario, sie gelten nur bis zum nächsten Szenario.")),
            ] {
                ui.radio_value(&mut prefs.mode, m, label);
                ui.indent(("provider_mode", m.code()), |ui| ui.label(RichText::new(help).color(MUTED).size(12.0)));
            }
            if let Some(e) = &self.vstore.borrow().prefs_error {
                ui.colored_label(WARN, tf("Einstellung nicht gespeichert: {}", &[e]));
            }
            if prefs.mode == ProviderMode::Template {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tf("{} Anbieter in der Vorlage", &[&prefs.template.len()])).strong());
                    let names = template_names(&prefs.template, 3);
                    if !names.is_empty() {
                        ui.label(RichText::new(names).color(MUTED).size(12.0));
                    }
                });
                if ui.button(tr("Vorlage bearbeiten …")).on_hover_text(tr("Öffnet die Anbieterliste der Vorlage in einem eigenen Fenster.")).clicked() {
                    self.vstore.borrow_mut().template_dialog = true;
                }
            }
        });
        if prefs.mode != ProviderMode::Template {
            self.vstore.borrow_mut().template_dialog = false;
        } else if self.vstore.borrow().template_dialog {
            self.template_dialog(ui.ctx(), &mut prefs);
        }
        if prefs != before {
            let mut s = self.vstore.borrow_mut();
            s.prefs_error = std::fs::write(prefs_path(), prefs.to_text()).err().map(|e| e.to_string());
            s.prefs = Some(prefs);
        }
    }

    /// The dialog to edit the template: explanation, search, all/none, counts and the provider checklist over the
    /// whole height. Closed by "Fertig", the window's cross or Esc; every tick goes into `prefs.template` at once.
    fn template_dialog(&self, ctx: &egui::Context, prefs: &mut ProviderPrefs) {
        let mut open = true;
        let mut done = false;
        let centre = ctx.content_rect().center();
        egui::Window::new(tr("Vorlage bearbeiten"))
            .id(egui::Id::unique("template_providers_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([760.0, 560.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(centre)
            .show(ctx, |ui| {
                ui.with_layout(egui::Layout::bottom_up(egui::Align::RIGHT), |ui| {
                    if primary_button(ui, &tr("Fertig")).clicked() {
                        done = true;
                    }
                    ui.separator();
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.label(RichText::new(tr("Anbieter der Vorlage")).size(16.0).strong());
                        ui.label(RichText::new(tr("Jedes geöffnete Szenario beginnt mit den hier angekreuzten Anbietern. Jede Änderung wird sofort gespeichert.")).color(MUTED).size(12.5));
                        ui.add_space(6.0);
                        match self.provider_entries() {
                            Some(list) => {
                                let cached = self.cached_counts();
                                let mut s = self.vstore.borrow_mut();
                                checklist(ui, "template_providers", &list, &mut s.template, &cached, &BTreeSet::new(), &BTreeSet::new(), f32::INFINITY);
                                prefs.template = s.template.selection();
                            }
                            None => {
                                self.vstore.borrow_mut().want_index = true;
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(RichText::new(tr("Asset-Index wird aufgebaut …")).color(MUTED));
                                });
                                ui.label(RichText::new(tr("Das dauert beim ersten Mal etwa eine halbe Minute; die Liste erscheint danach von selbst.")).color(MUTED).size(12.0));
                            }
                        }
                    });
                });
            });
        if !open || done || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.vstore.borrow_mut().template_dialog = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: &[&str]) -> Vec<String> {
        x.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn one_package_of_a_ticked_provider_can_be_unticked() {
        let products = vec![("A".to_string(), 1), ("B".to_string(), 2), ("C".to_string(), 3)];
        let mut c = Checklist::default();
        c.add(&["Prov".to_string()]);
        tick_product(&mut c.ticks, "Prov", &products, "B", false);
        assert_eq!(c.selection(), ["Prov\\A", "Prov\\C"]);
        tick_product(&mut c.ticks, "Prov", &products, "B", true);
        assert_eq!(c.selection(), ["Prov"]);
    }

    #[test]
    fn the_offered_providers_follow_the_mode() {
        let tpl = v(&["DTG", "AP\\Pack1"]);
        let extras = v(&["dtg\\BR101", "Kuju", "ap\\pack1"]);
        assert_eq!(effective_providers(ProviderMode::All, &tpl, &extras), None, "all loaded ones, nothing filtered");
        assert_eq!(effective_providers(ProviderMode::Template, &tpl, &extras), Some(v(&["AP\\Pack1", "DTG", "Kuju"])), "template plus extras, each once");
        assert_eq!(effective_providers(ProviderMode::Template, &tpl, &[]), Some(v(&["AP\\Pack1", "DTG"])), "a new scenario starts with the template");
        assert_eq!(effective_providers(ProviderMode::Empty, &tpl, &[]), Some(Vec::new()), "a new scenario starts with none");
        assert_eq!(effective_providers(ProviderMode::Empty, &tpl, &extras), Some(v(&["ap\\pack1", "dtg\\BR101", "Kuju"])), "only the extras, the template is ignored");
        assert_eq!(merge_selection(&v(&[" P/Q/ ", "", "p"]), &[]), v(&["p"]), "slashes, blanks, a product inside its provider");
    }

    #[test]
    fn the_template_summary_names_the_first_few() {
        assert_eq!(template_names(&[], 3), "");
        assert_eq!(template_names(&v(&["DTG", "AP\\Pack1"]), 3), "DTG, AP\\Pack1");
        assert_eq!(template_names(&v(&["A", "B", "C"]), 3), "A, B, C", "exactly max: no rest");
        assert_eq!(template_names(&v(&["A", "B", "C", "D", "E"]), 3), "A, B, C +2");
    }

    #[test]
    fn the_template_file_round_trips() {
        let p = ProviderPrefs { mode: ProviderMode::Template, template: v(&["AP\\Pack 1", "DTG"]) };
        assert_eq!(ProviderPrefs::from_text(&p.to_text()), p);
        for m in ProviderMode::ALL {
            let p = ProviderPrefs { mode: m, template: Vec::new() };
            assert_eq!(ProviderPrefs::from_text(&p.to_text()), p);
        }
        assert_eq!(ProviderPrefs::from_text(""), ProviderPrefs::default(), "no file: all loaded ones");
        assert_eq!(ProviderPrefs::from_text("OTHER\nM\ttemplate\n"), ProviderPrefs::default(), "another header is ignored");
        assert_eq!(ProviderPrefs::from_text("TS-VEHICLE-TEMPLATE\t1\r\nM\tnonsense\r\nS\tdtg\r\nS\tDTG\\x\r\n").template, v(&["dtg"]));
        assert_eq!(ProviderPrefs::from_text("TS-VEHICLE-TEMPLATE\t1\nM\tnonsense\n").mode, ProviderMode::All);
    }
}
