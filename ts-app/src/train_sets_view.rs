//! "Verbände" on the rolling stock page: own vehicle sequences with a name, kept in `train_sets.json` next to the
//! program, and under them every installed consist (`ts_core::installed_sets`), read in the background and never
//! copied into that file; editing or renaming one makes an own copy. One set is edited with the consist editor's tiles
//! and replacement list. Nothing is written into the game. Every change of the file starts from it, so one that cannot
//! be read is never overwritten.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{dialog, poll_slot, spawn_slot, Slot};
use crate::scenario_workspace::{class_word, elided, full_path};
use crate::theme::{self, *};
use crate::vehicle_tiles::{group_runs, should_group, tiles_per_row, Tile, TileSub};
use eframe::egui::{pos2, vec2, Key, KeyboardShortcut, Margin, Modifiers, Rect, Sense};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use ts_core::assets::normalize;
use ts_core::installed_sets::{self as installed, ConsistCache, InstalledSet, Progress};
use ts_core::scenario_consists::VehicleKind;
use ts_core::train_sets::{self as sets, EditError, ModifyError, RouteRef, TrainSet, TrainSetList};
use ts_core::vehicle_cache::{self as vc, VehicleCache, VehicleClass};
use ts_core::vehicle_swap as vs;

/// Height of the row of an installed consist.
const ROW: f32 = 34.0;

/// State of the page.
#[derive(Default)]
pub(crate) struct SetsPage {
    /// The file as last read; `None` = not read yet, `Err` = it cannot be read and nothing may be changed.
    list: Option<Result<TrainSetList, String>>,
    query: String,
    /// Only the sets for this route (folder id).
    route: Option<String>,
    dialog: Option<SetsDialog>,
    /// The asset index was asked for once from this page.
    index_asked: bool,
    installed: Installed,
}

/// The installed consists and the jobs that read them.
#[derive(Default)]
struct Installed {
    sets: Arc<Vec<InstalledSet>>,
    /// Counts up whenever `sets` changes.
    generation: u64,
    /// What the files said when last read; `None` until the cache file is loaded.
    cache: Option<Arc<ConsistCache>>,
    loading: Option<Slot<(ConsistCache, Vec<InstalledSet>)>>,
    reading: Option<(Slot<(ConsistCache, Vec<InstalledSet>, Option<String>)>, Arc<Progress>)>,
    /// The asset index the list was checked against (pointer), and whether files changed since.
    read_for: usize,
    stale: bool,
    error: Option<String>,
    /// Lower-case search text per set, for (list, vehicle cache) generation.
    texts: Option<((u64, u64), Vec<String>)>,
    /// The sets matching the query, for (query, list, vehicle cache) generation.
    hits: Option<((String, u64, u64), Arc<Vec<usize>>)>,
    /// The set whose vehicles are shown (its source).
    open: Option<String>,
}

/// What the editor holds for a train set besides name and vehicles.
#[derive(Default)]
pub(crate) struct SetEdit {
    /// `None` = not saved yet.
    id: Option<String>,
    routes: Vec<RouteRef>,
    saved_routes: Vec<RouteRef>,
    /// New vehicles are being picked from the list.
    pub insert: bool,
    /// Opened from an installed consist: nothing is to be saved until something is changed.
    copy: bool,
}

impl SetEdit {
    pub(crate) fn changed(&self) -> bool {
        (self.id.is_none() && !self.copy) || self.routes != self.saved_routes
    }
}

enum SetsDialog {
    /// `copy_of`: an installed consist, whose own copy gets the name (`id` is its source then).
    Rename { id: String, name: String, copy_of: Option<Vec<Vehicle>>, error: Option<String> },
    Delete { id: String, name: String },
    Routes(RoutesDialog),
}

struct RoutesDialog {
    target: RoutesTarget,
    name: String,
    all: bool,
    picked: Vec<RouteRef>,
    query: String,
}

/// Whose routes the dialog sets.
enum RoutesTarget {
    Set(String),
    Editor,
    /// An installed consist: OK makes the own copy.
    Copy(Vec<Vehicle>),
}

/// What a click on a card asks for.
#[derive(Clone, Copy)]
enum CardAct {
    Edit,
    Rename,
    Routes,
    Duplicate,
    Delete,
}

/// The file next to the program, like the other settings.
fn sets_path() -> PathBuf {
    sets::file_in(&std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default())
}

fn edit_error(e: &EditError) -> String {
    match e {
        EditError::NotFound(_) => tr("Diesen Verband gibt es nicht mehr."),
        EditError::EmptyName => tr("Bitte einen Namen eintragen."),
        EditError::RouteWithoutId => tr("Eine Strecke hat keine Kennung."),
        EditError::DuplicateName => tr("Diesen Namen gibt es schon."),
        EditError::TooFewVehicles => tr("Ein Verband braucht mindestens 2 Fahrzeuge."),
    }
}

/// Changes the file and keeps the new list; on failure nothing changes and the reason is returned.
fn change_file<T>(page: &mut SetsPage, edit: impl FnOnce(&mut TrainSetList) -> Result<T, EditError>) -> Result<T, String> {
    match sets::modify(&sets_path(), edit) {
        Ok((list, out)) => {
            page.list = Some(Ok(list));
            Ok(out)
        }
        Err(ModifyError::Edit(e)) => Err(edit_error(&e)),
        Err(ModifyError::Store(e)) => Err(tf("Verbände nicht gespeichert: {}", &[&e])),
    }
}

/// Where the list of installed consists is kept.
fn consist_cache_path() -> PathBuf {
    sets_path().with_file_name(installed::CACHE_FILE)
}

/// The vehicles of an installed consist for an own set; an unresolved fragment cannot be stored.
fn own_vehicles(vehicles: &[Vehicle]) -> Result<Vec<sets::SetVehicle>, String> {
    if vehicles.iter().any(|v| sets::is_fragment(&v.blueprint)) {
        return Err(tr("Fragmente lassen sich nicht als Fahrzeug eintragen."));
    }
    Ok(vehicles.iter().cloned().map(Into::into).collect())
}

/// Stores a new own set made from an installed consist, under `name` (with a number if taken).
fn add_copy(page: &mut SetsPage, name: &str, routes: Vec<RouteRef>, vehicles: &[Vehicle]) -> Result<String, String> {
    let vehicles = own_vehicles(vehicles)?;
    change_file(page, |l| {
        let name = l.unique_name(name);
        l.put(None, &name, routes, vehicles).map(|_| name)
    })
}

/// Lower case, `/` as `\`, like the search of the own sets.
fn search_form(text: &str) -> String {
    text.to_lowercase().replace('/', "\\")
}

fn matches_words(text: &str, query: &str) -> bool {
    search_form(query).split_whitespace().all(|w| text.contains(w))
}

/// "Provider\Product" of a consist file.
fn pack_of(source: &str) -> String {
    source.split('\\').take(2).collect::<Vec<_>>().join("\\")
}

/// "Alle Strecken", the one route or the number of routes.
fn routes_text(routes: &[RouteRef]) -> String {
    match routes {
        [] => tr("Alle Strecken"),
        [one] if !one.name.is_empty() => one.name.clone(),
        [one] => one.id.clone(),
        many => tf("{} Strecken", &[&many.len()]),
    }
}

fn routes_tooltip(routes: &[RouteRef]) -> String {
    if routes.is_empty() {
        tr("Strecken zuordnen")
    } else {
        routes.iter().map(|r| if r.name.is_empty() { r.id.as_str() } else { r.name.as_str() }).collect::<Vec<_>>().join("\n")
    }
}

/// Ticks or unticks the route `id`.
fn toggle_route(picked: &mut Vec<RouteRef>, id: &str, name: &str) {
    match picked.iter().position(|r| r.id.eq_ignore_ascii_case(id)) {
        Some(i) => {
            picked.remove(i);
        }
        None => picked.push(RouteRef { id: id.to_string(), name: name.to_string(), extra: Default::default() }),
    }
}

impl App {
    /// Installed routes (hidden ones too) as (folder id, name), by name.
    fn route_names(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self.routes.iter().chain(&self.park.hidden).map(|r| (r.folder.clone(), r.display_name(&self.language).to_string())).collect();
        out.sort_by_cached_key(|(_, n)| n.to_lowercase());
        out.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
        out
    }

    /// The installed consists changed on disk (saved, deleted, searched anew): read them again.
    pub(crate) fn installed_sets_changed(&mut self) {
        self.cons.sets.installed.stale = true;
    }

    /// Loads the cached list of installed consists and brings it up to date in the background: once per asset index
    /// and after changes. Only new and changed files are read.
    fn poll_installed(&mut self, ui: &egui::Ui) {
        let index = self.index.clone();
        let st = &mut self.cons.sets.installed;
        if st.cache.is_none() {
            if st.loading.is_none() {
                // shown right away, before the index is there
                st.loading = Some(spawn_slot(|| {
                    let cache = ConsistCache::load(&consist_cache_path());
                    let list = installed::build(&cache, None);
                    Ok((cache, list))
                }));
            }
            if let Some(done) = poll_slot(ui, &mut st.loading) {
                let (cache, list) = done.unwrap_or_default();
                st.cache = Some(Arc::new(cache));
                st.sets = Arc::new(list);
                st.generation += 1;
            }
        }
        if let Some((slot, progress)) = st.reading.take() {
            let mut slot = Some(slot);
            match poll_slot(ui, &mut slot) {
                Some(Ok((cache, list, error))) => {
                    st.cache = Some(Arc::new(cache));
                    st.sets = Arc::new(list);
                    st.generation += 1;
                    st.error = error.map(|e| tf("Zwischenspeicher nicht gespeichert: {}", &[&e]));
                }
                Some(Err(e)) => st.error = Some(tf("Consists: {}", &[&e])),
                None => st.reading = slot.map(|s| (s, progress)),
            }
        }
        let (Some(index), Some(old), None) = (index, st.cache.clone(), &st.reading) else { return };
        let key = Arc::as_ptr(&index) as usize;
        if st.read_for == key && !st.stale {
            return;
        }
        st.read_for = key;
        st.stale = false;
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let folders = self.cons.folders.clone();
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        let slot = spawn_slot(move || {
            let work = std::env::temp_dir().join("ts-tools-cache");
            let (cache, _) = installed::refresh(&assets, &index, &folders, &serz, &work, &old, &p);
            let error = if cache != *old { cache.save(&consist_cache_path()).err().map(|e| e.to_string()) } else { None };
            let list = installed::build(&cache, Some(&index));
            Ok((cache, list, error))
        });
        st.reading = Some((slot, progress));
        ui.ctx().request_repaint();
    }

    /// For the scenario view: the installed consists, kept up to date as on the page, and their generation.
    pub(crate) fn installed_train_sets(&mut self, ui: &egui::Ui) -> (Arc<Vec<InstalledSet>>, u64) {
        self.poll_installed(ui);
        (self.cons.sets.installed.sets.clone(), self.cons.sets.installed.generation)
    }

    /// Positions in the installed list that match the search, worked out again only when something changed.
    fn installed_hits(&mut self, cache: &VehicleCache) -> Arc<Vec<usize>> {
        let generations = (self.cons.sets.installed.generation, self.vehicle_generation());
        let key = (self.cons.sets.query.clone(), generations.0, generations.1);
        if let Some((k, hits)) = &self.cons.sets.installed.hits {
            if *k == key {
                return hits.clone();
            }
        }
        let list = self.cons.sets.installed.sets.clone();
        let hits: Vec<usize> = if key.0.trim().is_empty() {
            (0..list.len()).collect()
        } else {
            if self.cons.sets.installed.texts.as_ref().is_none_or(|(g, _)| *g != generations) {
                let mut names: HashMap<String, String> = HashMap::new();
                let texts = list
                    .iter()
                    .map(|s| {
                        let mut parts = vec![s.name.clone(), s.source.clone()];
                        for v in &s.vehicles {
                            let path = v.blueprint.path();
                            let name = names.entry(path.clone()).or_insert_with(|| self.vehicle_name(cache, &v.blueprint));
                            parts.push(path);
                            parts.push(name.clone());
                        }
                        parts.dedup();
                        search_form(&parts.join("\n"))
                    })
                    .collect();
                self.cons.sets.installed.texts = Some((generations, texts));
            }
            let texts = self.cons.sets.installed.texts.as_ref().map(|(_, t)| t.as_slice()).unwrap_or_default();
            texts.iter().enumerate().filter(|(_, t)| matches_words(t, &key.0)).map(|(i, _)| i).collect()
        };
        let hits = Arc::new(hits);
        self.cons.sets.installed.hits = Some((key, hits.clone()));
        hits
    }

    fn open_set_editor(&mut self, id: Option<String>, name: String, routes: Vec<RouteRef>, vehicles: Vec<sets::SetVehicle>) {
        let insert = vehicles.is_empty();
        self.cons.edit = Some(ConsistEdit {
            name: name.clone(),
            saved: (name, vehicles.clone()),
            vehicles,
            set: Some(SetEdit { id, saved_routes: routes.clone(), routes, insert, copy: false }),
            ..Default::default()
        });
    }

    /// Opens an installed consist as a new own set, stored only once something is changed and saved.
    fn edit_installed(&mut self, set: &InstalledSet) {
        let name = match sets::load(&sets_path()) {
            Ok(l) => l.unique_name(&set.name),
            Err(e) => {
                self.status = tf("Verbände nicht lesbar: {}", &[&e]);
                return;
            }
        };
        self.open_set_editor(None, name, Vec::new(), set.vehicles.iter().cloned().map(Into::into).collect());
        if let Some(edit) = self.cons.edit.as_mut().and_then(|e| e.set.as_mut()) {
            edit.copy = true;
        }
    }

    /// Stores a new own set from the vehicles of a train; `route` = the folder id it is listed for. A name that
    /// is taken is refused, nothing is overwritten.
    pub(crate) fn create_train_set(&mut self, name: &str, route: Option<String>, vehicles: Vec<sets::SetVehicle>) -> Result<(), String> {
        let routes = route
            .map(|id| {
                let name = self.route_names().into_iter().find(|r| r.0.eq_ignore_ascii_case(&id)).map_or_else(|| id.clone(), |r| r.1);
                RouteRef { id, name, extra: Default::default() }
            })
            .into_iter()
            .collect();
        change_file(&mut self.cons.sets, |l| l.put(None, name, routes, vehicles).map(drop))
    }

    /// Saves the set open in the editor; on failure the changes stay. Returns whether it was written.
    pub(crate) fn save_train_set(&mut self, ed: &mut ConsistEdit) -> bool {
        let Some(set) = ed.set.as_mut() else { return false };
        let name = ed.name.trim().to_string();
        // a set holds vehicles only; a consist may have brought a fragment that could not be resolved
        if ed.vehicles.iter().any(|v| sets::is_fragment(&v.blueprint)) {
            self.status = tr("Fragmente lassen sich nicht als Fahrzeug eintragen.");
            return false;
        }
        let (id, routes, vehicles) = (set.id.clone(), set.routes.clone(), ed.vehicles.clone());
        match change_file(&mut self.cons.sets, |l| l.put(id.as_deref(), &name, routes, vehicles)) {
            Ok(id) => {
                // as written: the route list may have dropped a double entry
                if let Some(Ok(list)) = &self.cons.sets.list {
                    if let Some(s) = list.get(&id) {
                        set.routes = s.routes.clone();
                    }
                }
                set.id = Some(id);
                set.saved_routes = set.routes.clone();
                self.status = tf("Verband „{}“ gespeichert.", &[&name]);
                ed.name = name.clone();
                ed.saved = (name, ed.vehicles.clone());
                ed.undo.clear();
                ed.leaving = false;
                true
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    /// Draws the open set in place of the rolling stock page, like the consist editor.
    pub(crate) fn train_set_editor(&mut self, ui: &mut egui::Ui) {
        let Some(mut ed) = self.cons.edit.take() else { return };
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        let typing = ui.ctx().egui_wants_keyboard_input();
        let busy = self.cons.sets.dialog.is_some();
        if !busy && ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S))) {
            save = ed.changed();
        }
        if !busy && !typing && ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Z))) {
            ed.undo();
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(24, 18))).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("←").on_hover_text(tr("Zurück zur Liste")).clicked() {
                    if ed.changed() {
                        ed.leaving = true;
                    } else {
                        close = true;
                    }
                }
                ui.add(egui::TextEdit::singleline(&mut ed.name).desired_width(320.0).margin(Margin::symmetric(8, 6))).on_hover_text(tr("Name"));
                if let Some(set) = &ed.set {
                    let text = tf("Strecken: {}", &[&routes_text(&set.routes)]);
                    if ui.button(format!("{text} ▾")).on_hover_text(routes_tooltip(&set.routes)).clicked() {
                        self.cons.sets.dialog = Some(SetsDialog::Routes(RoutesDialog { target: RoutesTarget::Editor, name: ed.name.clone(), all: set.routes.is_empty(), picked: set.routes.clone(), query: String::new() }));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dirty = ed.changed();
                    ui.add_enabled_ui(dirty, |ui| {
                        if theme::primary_button(ui, &tr("Speichern")).clicked() {
                            save = true;
                        }
                        if ui.button(tr("Verwerfen")).clicked() {
                            ed.name = ed.saved.0.clone();
                            ed.vehicles = ed.saved.1.clone();
                            if let Some(set) = ed.set.as_mut() {
                                set.routes = set.saved_routes.clone();
                            }
                            ed.undo.clear();
                            ed.sel.clear();
                        }
                    });
                });
            });
            if ed.leaving {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Nicht gespeicherte Änderungen verwerfen?")).color(BAD));
                    if theme::danger_button(ui, &tr("Verwerfen")).clicked() {
                        close = true;
                    }
                    if ui.button(tr("Abbrechen")).clicked() {
                        ed.leaving = false;
                    }
                });
            }
            if ed.set.as_ref().is_some_and(|s| s.copy && s.id.is_none()) {
                ui.label(RichText::new(tr("Kopie eines installierten Consists: Speichern legt einen eigenen Verband an, der Consist bleibt unverändert.")).color(MUTED).size(12.5));
            }
            ui.add_space(10.0);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.consist_body(ui, &mut ed);
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut ed.add).hint_text(tr(r"Fahrzeug anhängen: Provider\Product\Pfad\Fahrzeug.xml")).desired_width(520.0).margin(Margin::symmetric(8, 6)));
                    crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Vehicle, true, &mut ed.add);
                    if ui.button(tr("Anhängen")).clicked() {
                        match parse_blueprint_path(&ed.add) {
                            Some(b) if sets::is_fragment(&b) => self.status = tr("Fragmente lassen sich nicht als Fahrzeug eintragen."),
                            Some(b) => {
                                ed.change(|v| v.push(Vehicle { blueprint: b, flipped: false }.into()));
                                ed.add.clear();
                            }
                            None => {}
                        }
                    }
                });
                ui.add_space(10.0);
                if ed.set.as_ref().is_some_and(|s| s.id.is_some()) {
                    ui.horizontal(|ui| {
                        if ed.confirm_delete {
                            if theme::danger_button(ui, &tr("Verband wirklich löschen")).clicked() {
                                delete = true;
                            }
                            if ui.button(tr("Abbrechen")).clicked() {
                                ed.confirm_delete = false;
                            }
                        } else if ui.button(tr("Verband löschen …")).clicked() {
                            ed.confirm_delete = true;
                        }
                    });
                }
            });
        });
        if delete {
            if let Some(id) = ed.set.as_ref().and_then(|s| s.id.clone()) {
                match change_file(&mut self.cons.sets, |l| l.delete(&id)) {
                    Ok(()) => self.status = tf("Verband „{}“ gelöscht.", &[&ed.saved.0]),
                    Err(e) => {
                        self.status = e;
                        self.cons.edit = Some(ed);
                    }
                }
            }
            return;
        }
        if save {
            self.save_train_set(&mut ed);
            self.cons.edit = Some(ed);
        } else if !close {
            self.cons.edit = Some(ed);
        }
    }

    /// The list of the sets, shown in place of a folder's consists.
    pub(crate) fn train_sets_page(&mut self, ui: &mut egui::Ui) {
        if self.cons.sets.list.is_none() {
            self.cons.sets.list = Some(sets::load(&sets_path()).map_err(|e| e.to_string()));
        }
        // the installed consists and the check for missing vehicles need the index
        if self.index.is_none() && !self.cons.sets.index_asked && PathBuf::from(self.railworks.trim()).join("Assets").is_dir() {
            self.cons.sets.index_asked = true;
            self.start_index_build();
        }
        self.poll_installed(ui);
        // taken out while drawing: the cards need the whole app
        let Some(state) = self.cons.sets.list.take() else { return };
        let mut new = false;
        let mut reload = false;
        let mut act: Option<(CardAct, String)> = None;
        let mut installed_act: Option<(CardAct, usize)> = None;
        let readable = state.is_ok();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Verbände")).size(22.0).strong());
            let own = state.as_ref().map_or(0, |l| l.sets.len());
            theme::chip(ui, format!("{}", own + self.cons.sets.installed.sets.len()), MUTED);
            // one spinner for whatever is still being read
            let st = &self.cons.sets.installed;
            let stage = if self.cons.scanning {
                Some(tr("Ordner werden gesucht …"))
            } else if self.index.is_none() && self.index_building {
                Some(tr("Asset-Index wird aufgebaut …"))
            } else if let Some((_, p)) = &st.reading {
                let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
                Some(if total > 0 { tf("{} von {} Dateien gelesen", &[&done, &total]) } else { tr("Consists werden gelesen …") })
            } else {
                st.loading.as_ref().map(|_| tr("Consists werden gelesen …"))
            };
            if let Some(stage) = stage {
                ui.spinner();
                ui.label(RichText::new(stage).color(MUTED).size(12.5));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(readable, |ui| {
                    if theme::primary_button(ui, &tr("+ Neuer Verband")).clicked() {
                        new = true;
                    }
                });
            });
        });
        ui.label(RichText::new(tr("Eigene Fahrzeugfolgen und alle installierten Consists zum Einsetzen in Szenarien. Am Spiel wird nichts verändert; erst beim Bearbeiten oder Umbenennen eines Consists entsteht eine eigene Kopie.")).color(MUTED).size(12.5));
        if let Some(e) = &self.cons.sets.installed.error {
            ui.label(RichText::new(e).color(WARN).size(12.5));
        }
        ui.add_space(8.0);
        if let Err(e) = &state {
            ui.label(RichText::new(tf("Die Datei mit den Verbänden ist nicht lesbar. Sie bleibt unverändert, bis sie repariert oder entfernt ist: {}", &[&sets_path().display()])).color(BAD));
            ui.label(RichText::new(e).color(BAD).monospace().size(12.0));
            ui.add_space(6.0);
            reload = ui.button(tr("Erneut lesen")).clicked();
        }
        self.set_cards(ui, state.as_ref().ok(), &mut act, &mut installed_act);
        self.cons.sets.list = if reload { None } else { Some(state) };

        if new {
            let name = match &self.cons.sets.list {
                Some(Ok(l)) => l.unique_name(&tr("Neuer Verband")),
                _ => tr("Neuer Verband"),
            };
            self.open_set_editor(None, name, Vec::new(), Vec::new());
        }
        if let Some((what, i)) = installed_act {
            let list = self.cons.sets.installed.sets.clone();
            if let Some(set) = list.get(i).filter(|_| readable) {
                match what {
                    CardAct::Edit => self.edit_installed(set),
                    CardAct::Rename => self.cons.sets.dialog = Some(SetsDialog::Rename { id: set.source.clone(), name: set.name.clone(), copy_of: Some(set.vehicles.clone()), error: None }),
                    CardAct::Routes => {
                        self.cons.sets.dialog = Some(SetsDialog::Routes(RoutesDialog { target: RoutesTarget::Copy(set.vehicles.clone()), name: set.name.clone(), all: true, picked: Vec::new(), query: String::new() }));
                    }
                    CardAct::Duplicate => {
                        let name = format!("{} ({})", set.name, tr("Kopie"));
                        self.status = match add_copy(&mut self.cons.sets, &name, Vec::new(), &set.vehicles) {
                            Ok(_) => tf("Verband „{}“ dupliziert.", &[&set.name]),
                            Err(e) => e,
                        };
                    }
                    CardAct::Delete => {}
                }
            }
        }
        if let Some((what, id)) = act {
            let Some(set) = self.cons.sets.list.as_ref().and_then(|l| l.as_ref().ok()).and_then(|l| l.get(&id)).cloned() else { return };
            match what {
                CardAct::Edit => self.open_set_editor(Some(set.id), set.name, set.routes, set.vehicles),
                CardAct::Rename => self.cons.sets.dialog = Some(SetsDialog::Rename { id, name: set.name, copy_of: None, error: None }),
                CardAct::Delete => self.cons.sets.dialog = Some(SetsDialog::Delete { id, name: set.name }),
                CardAct::Routes => {
                    self.cons.sets.dialog = Some(SetsDialog::Routes(RoutesDialog { target: RoutesTarget::Set(id), name: set.name, all: set.routes.is_empty(), picked: set.routes, query: String::new() }));
                }
                CardAct::Duplicate => {
                    let base = format!("{} ({})", set.name, tr("Kopie"));
                    let done = change_file(&mut self.cons.sets, |l| {
                        let name = l.unique_name(&base);
                        l.duplicate(&id, &name)
                    });
                    self.status = match done {
                        Ok(_) => tf("Verband „{}“ dupliziert.", &[&set.name]),
                        Err(e) => e,
                    };
                }
            }
        }
    }

    /// Search, route filter, one card per own set (`None`: their file cannot be read) and below them one row per
    /// installed consist.
    fn set_cards(&mut self, ui: &mut egui::Ui, list: Option<&TrainSetList>, act: &mut Option<(CardAct, String)>, installed_act: &mut Option<(CardAct, usize)>) {
        let routes = self.route_names();
        let cache = self.vehicle_cache();
        let index = self.index.clone();
        ui.horizontal(|ui| {
            let page = &mut self.cons.sets;
            let field = ui.add(egui::TextEdit::singleline(&mut page.query).hint_text(tr("Verband oder Fahrzeug suchen …")).desired_width(340.0).margin(Margin::symmetric(10, 8)));
            if page.dialog.is_none() && ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F))) {
                field.request_focus();
            }
            let chosen = page.route.as_ref().and_then(|id| routes.iter().find(|(f, _)| f == id)).map(|(_, n)| n.clone()).unwrap_or_else(|| tr("Für jede Strecke"));
            egui::ComboBox::from_id_salt("sets_route")
                .width(240.0)
                .selected_text(chosen)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut page.route, None, tr("Für jede Strecke"));
                    for (id, name) in &routes {
                        ui.selectable_value(&mut page.route, Some(id.clone()), name);
                    }
                })
                .response
                .on_hover_text(tr("Zeigt nur die Verbände für diese Strecke"));
        });
        ui.add_space(8.0);
        let route = self.cons.sets.route.clone();
        let hits: Vec<&TrainSet> = match list {
            Some(list) => {
                let names = |b: &BlueprintRef| self.vehicle_name(&cache, b);
                list.search_named(&self.cons.sets.query, &names).into_iter().filter(|s| route.as_deref().is_none_or(|r| s.applies_to_all() || s.is_listed_for(r))).collect()
            }
            None => Vec::new(),
        };
        // installed consists belong to no route, so every route filter keeps them
        let found = self.installed_hits(&cache);
        egui::ScrollArea::vertical().id_salt("sets_cards").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if let Some(list) = list {
                ui.label(RichText::new(tr("Eigene Verbände")).size(16.0).strong());
                if list.sets.is_empty() {
                    ui.label(RichText::new(tr("Noch keine Verbände. „Neuer Verband“ legt einen an.")).color(MUTED));
                } else if hits.is_empty() {
                    ui.label(RichText::new(tr("Kein passender Verband.")).color(MUTED));
                }
            }
            for s in hits {
                let menu = |ui: &mut egui::Ui, act: &mut Option<(CardAct, String)>| {
                    let mut pick = None;
                    for (what, text) in [(CardAct::Edit, "Bearbeiten"), (CardAct::Rename, "Umbenennen …"), (CardAct::Routes, "Strecken …"), (CardAct::Duplicate, "Duplizieren")] {
                        if ui.button(tr(text)).clicked() {
                            pick = Some(what);
                        }
                    }
                    ui.separator();
                    if ui.button(RichText::new(tr("Löschen …")).color(BAD)).clicked() {
                        pick = Some(CardAct::Delete);
                    }
                    if let Some(what) = pick {
                        *act = Some((what, s.id.clone()));
                        ui.close();
                    }
                };
                let card = ui.scope_builder(egui::UiBuilder::new().id_salt(&s.id).sense(Sense::click()), |ui| {
                    theme::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&s.name).size(15.5).strong());
                            theme::chip(ui, tf("{} Fahrzeuge", &[&s.vehicles.len()]), MUTED);
                            if ui.small_button(routes_text(&s.routes)).on_hover_text(routes_tooltip(&s.routes)).clicked() {
                                *act = Some((CardAct::Routes, s.id.clone()));
                            }
                            let missing = index.as_deref().map_or(0, |i| s.vehicles.iter().filter(|v| !vs::is_installed(&v.blueprint, i)).count());
                            if missing > 0 {
                                theme::chip(ui, tf("× {} fehlend", &[&missing]), BAD);
                            }
                        });
                        let (per_row, tile_w) = tiles_per_row(ui.available_width(), self.tile_pictures);
                        let vehicles: Vec<Vehicle> = s.vehicles.iter().map(|v| v.vehicle.clone()).collect();
                        let mut tiles = self.set_tiles(&vehicles, &cache, per_row);
                        for r in self.strip(ui, &format!("set_{}", s.id), &mut tiles, per_row, tile_w) {
                            if r.double_clicked() {
                                *act = Some((CardAct::Edit, s.id.clone()));
                            }
                            r.context_menu(|ui| menu(ui, act));
                        }
                        ui.horizontal(|ui| {
                            for (what, text) in [(CardAct::Edit, "Bearbeiten"), (CardAct::Routes, "Strecken …"), (CardAct::Duplicate, "Duplizieren")] {
                                if ui.small_button(tr(text)).clicked() {
                                    *act = Some((what, s.id.clone()));
                                }
                            }
                            ui.menu_button(format!("{} ▾", tr("Mehr")), |ui| menu(ui, act));
                        });
                    });
                });
                card.response.context_menu(|ui| menu(ui, act));
            }
            if !self.cons.sets.installed.sets.is_empty() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Installierte Consists")).size(16.0).strong());
                    theme::chip(ui, format!("{}", found.len()), MUTED);
                });
                if found.is_empty() {
                    ui.label(RichText::new(tr("Kein passender Verband.")).color(MUTED));
                }
                self.installed_rows(ui, &found, &cache, installed_act);
            }
        });
    }

    /// One row per installed consist, only the visible ones drawn; a click shows the vehicles of one.
    fn installed_rows(&mut self, ui: &mut egui::Ui, found: &[usize], cache: &VehicleCache, act: &mut Option<(CardAct, usize)>) {
        let list = self.cons.sets.installed.sets.clone();
        let open = self.cons.sets.installed.open.as_ref().and_then(|o| found.iter().position(|&i| list[i].source == *o));
        let end = open.map_or(found.len(), |k| k + 1);
        let mut toggle = None;
        rows(ui, &list, &found[..end], act, &mut toggle);
        if let Some(i) = open.map(|k| found[k]) {
            let s = &list[i];
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&s.source).monospace().size(11.5).color(MUTED));
                let (per_row, tile_w) = tiles_per_row(ui.available_width(), self.tile_pictures);
                let mut tiles = self.set_tiles(&s.vehicles, cache, per_row);
                for r in self.strip(ui, "installed_set", &mut tiles, per_row, tile_w) {
                    if r.double_clicked() {
                        *act = Some((CardAct::Edit, i));
                    }
                    r.context_menu(|ui| installed_menu(ui, i, act));
                }
                ui.horizontal(|ui| {
                    for (what, text) in INSTALLED_ACTS {
                        if ui.small_button(tr(text)).clicked() {
                            *act = Some((what, i));
                        }
                    }
                });
            });
        }
        rows(ui, &list, &found[end..], act, &mut toggle);
        if let Some(i) = toggle {
            let st = &mut self.cons.sets.installed;
            st.open = if st.open.as_ref() == Some(&list[i].source) { None } else { Some(list[i].source.clone()) };
        }
    }

    /// The vehicles of a set as the tiles of the consist editor, without marks or selection.
    fn set_tiles(&self, vehicles: &[Vehicle], cache: &VehicleCache, per_row: usize) -> Vec<Tile> {
        let keys: Vec<(String, bool)> = vehicles.iter().map(|v| (normalize(&v.blueprint.path()), v.flipped)).collect();
        group_runs(&keys, should_group(keys.len(), per_row), |_| false)
            .into_iter()
            .map(|r| {
                let v = &vehicles[r.start];
                let fragment = sets::is_fragment(&v.blueprint);
                let bad = self.index.as_deref().is_some_and(|i| fragment || !vs::is_installed(&v.blueprint, i));
                let class = cache.find(&v.blueprint).map(|x| x.class).unwrap_or_else(|| vc::guess_class(&v.blueprint));
                let kind = if matches!(class, VehicleClass::FreightWagon | VehicleClass::PassengerCoach) { VehicleKind::Wagon } else { VehicleKind::Engine };
                let top = if r.len() > 1 { format!("{}–{}", r.start + 1, r.end) } else { format!("{} · {}", r.start + 1, if fragment { tr("Fragment") } else { class_word(class, kind) }) };
                Tile {
                    span: r.clone().map(|i| i + 1).collect(),
                    top,
                    count: (r.len() > 1).then_some(r.len()),
                    name: self.vehicle_name(cache, &v.blueprint),
                    sub: if bad { TileSub::Missing } else { TileSub::Provider(v.blueprint.provider.clone()) },
                    pending: None,
                    note: None,
                    missing: bad,
                    selected: false,
                    also: false,
                    turned: v.flipped.then_some(false),
                    player: None,
                    bp: v.blueprint.clone(),
                    pic: None,
                    tooltip: vec![full_path(&v.blueprint)],
                }
            })
            .collect()
    }

    /// The open dialog of the sets, on the page and in the editor.
    pub(crate) fn train_set_dialogs(&mut self, ctx: &egui::Context) {
        let Some(open) = self.cons.sets.dialog.take() else { return };
        self.cons.sets.dialog = match open {
            SetsDialog::Rename { id, mut name, copy_of, mut error } => {
                let answer = dialog(ctx, &tr("Verband umbenennen"), "", &tr("OK"), false, |ui| {
                    ui.label(tr("Neuer Name"));
                    ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                    if let Some(e) = &error {
                        ui.label(RichText::new(e).color(BAD));
                    }
                });
                match answer {
                    Some(true) => {
                        let done = match &copy_of {
                            Some(vehicles) => own_vehicles(vehicles).and_then(|v| change_file(&mut self.cons.sets, |l| l.put(None, &name, Vec::new(), v).map(drop))),
                            None => change_file(&mut self.cons.sets, |l| {
                                if l.name_taken(&name, Some(&id)) {
                                    return Err(EditError::DuplicateName);
                                }
                                l.rename(&id, &name)
                            }),
                        };
                        match done {
                            Ok(()) => None,
                            Err(e) => {
                                error = Some(e);
                                Some(SetsDialog::Rename { id, name, copy_of, error })
                            }
                        }
                    }
                    Some(false) => None,
                    None => Some(SetsDialog::Rename { id, name, copy_of, error }),
                }
            }
            SetsDialog::Delete { id, name } => {
                let title = tf("Verband „{}“ löschen?", &[&name]);
                match dialog(ctx, &title, &tr("Züge, die ihn schon benutzen, bleiben unverändert."), &tr("Löschen"), true, |_| {}) {
                    Some(true) => {
                        self.status = match change_file(&mut self.cons.sets, |l| l.delete(&id)) {
                            Ok(()) => tf("Verband „{}“ gelöscht.", &[&name]),
                            Err(e) => e,
                        };
                        None
                    }
                    Some(false) => None,
                    None => Some(SetsDialog::Delete { id, name }),
                }
            }
            SetsDialog::Routes(d) => self.routes_dialog(ctx, d).map(SetsDialog::Routes),
        };
    }

    /// "Alle Strecken" or ticked ones. Returns the dialog while it stays open.
    fn routes_dialog(&mut self, ctx: &egui::Context, mut d: RoutesDialog) -> Option<RoutesDialog> {
        let installed = self.route_names();
        let mut rows: Vec<(String, String, bool)> = installed.iter().map(|(id, n)| (id.clone(), n.clone(), true)).collect();
        // assigned routes that are not installed stay in the list, so that OK does not drop them
        for r in &d.picked {
            if !rows.iter().any(|(id, ..)| id.eq_ignore_ascii_case(&r.id)) {
                rows.push((r.id.clone(), if r.name.is_empty() { r.id.clone() } else { r.name.clone() }, false));
            }
        }
        let mut answer = None;
        let r = egui::Modal::new(egui::Id::unique("sets_routes_dialog")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new(tf("Strecken für „{}“", &[&d.name])).size(16.0).strong());
            ui.label(RichText::new(tr("Auf diesen Strecken steht der Verband in der Auswahl ganz oben. Benutzen lässt er sich überall.")).color(MUTED).size(12.5));
            ui.add_space(6.0);
            ui.radio_value(&mut d.all, true, tr("Alle Strecken"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut d.all, false, tr("Nur bestimmte Strecken"));
                ui.label(RichText::new(tf("{} gewählt", &[&d.picked.len()])).color(MUTED).size(12.5));
            });
            ui.add(egui::TextEdit::singleline(&mut d.query).hint_text(tr("Strecke suchen …")).desired_width(f32::INFINITY));
            let q = d.query.trim().to_lowercase();
            ui.add_enabled_ui(!d.all, |ui| {
                egui::ScrollArea::vertical().id_salt("sets_route_rows").max_height(280.0).auto_shrink([false, false]).show(ui, |ui| {
                    let mut any = false;
                    for (id, name, here) in rows.iter().filter(|(_, n, _)| q.is_empty() || n.to_lowercase().contains(&q)) {
                        any = true;
                        let mut on = d.picked.iter().any(|r| r.id.eq_ignore_ascii_case(id));
                        let text = if *here { name.clone() } else { format!("{name} {}", tr("(nicht installiert)")) };
                        if ui.checkbox(&mut on, text).changed() {
                            toggle_route(&mut d.picked, id, name);
                        }
                    }
                    if !any {
                        ui.label(RichText::new(tr("Keine Strecke gefunden.")).color(MUTED));
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                // nothing ticked would mean "all routes"
                let ok = d.all || !d.picked.is_empty();
                ui.add_enabled_ui(ok, |ui| {
                    if theme::primary_button(ui, &tr("OK")).clicked() {
                        answer = Some(true);
                    }
                });
                if ui.button(tr("Abbrechen")).clicked() {
                    answer = Some(false);
                }
                if !ok {
                    ui.label(RichText::new(tr("Mindestens eine Strecke ankreuzen.")).color(WARN).size(12.5));
                }
            });
        });
        if answer.is_none() && r.should_close() {
            answer = Some(false);
        }
        match answer {
            None => Some(d),
            Some(false) => None,
            Some(true) => {
                let routes = if d.all { Vec::new() } else { d.picked };
                match &d.target {
                    RoutesTarget::Set(id) => {
                        if let Err(e) = change_file(&mut self.cons.sets, |l| l.set_routes(id, routes)) {
                            self.status = e;
                        }
                    }
                    RoutesTarget::Editor => {
                        if let Some(set) = self.cons.edit.as_mut().and_then(|e| e.set.as_mut()) {
                            set.routes = routes;
                        }
                    }
                    // "all routes" changes nothing about the consist, so no copy
                    RoutesTarget::Copy(vehicles) => {
                        if !routes.is_empty() {
                            self.status = match add_copy(&mut self.cons.sets, &d.name, routes, vehicles) {
                                Ok(name) => tf("Verband „{}“ gespeichert.", &[&name]),
                                Err(e) => e,
                            };
                        }
                    }
                }
                None
            }
        }
    }

}

const INSTALLED_ACTS: [(CardAct, &str); 4] = [(CardAct::Edit, "Bearbeiten"), (CardAct::Rename, "Umbenennen …"), (CardAct::Routes, "Strecken …"), (CardAct::Duplicate, "Duplizieren")];

fn installed_menu(ui: &mut egui::Ui, i: usize, act: &mut Option<(CardAct, usize)>) {
    for (what, text) in INSTALLED_ACTS {
        if ui.button(tr(text)).clicked() {
            *act = Some((what, i));
            ui.close();
        }
    }
}

/// Rows of equal height for the installed sets `found`: the space of all is taken, the visible ones are drawn.
fn rows(ui: &mut egui::Ui, list: &[InstalledSet], found: &[usize], act: &mut Option<(CardAct, usize)>, toggle: &mut Option<usize>) {
    if found.is_empty() {
        return;
    }
    let width = ui.available_width();
    let (all, _) = ui.allocate_exact_size(vec2(width, found.len() as f32 * ROW), Sense::hover());
    let clip = ui.clip_rect();
    let first = ((clip.top() - all.top()) / ROW).floor().max(0.0) as usize;
    let last = (((clip.bottom() - all.top()) / ROW).ceil().max(0.0) as usize).min(found.len());
    for k in first..last {
        let (i, s) = (found[k], &list[found[k]]);
        let rect = Rect::from_min_size(pos2(all.left(), all.top() + k as f32 * ROW), vec2(width, ROW));
        let r = ui.interact(rect, ui.scope_id().with(("installed", i)), Sense::click());
        if r.hovered() {
            ui.painter().rect_filled(rect, 6.0, CARD_HOVER);
        }
        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(width, 1.0)), 0.0, HAIRLINE);
        // right to left: missing, count, pack; the name gets the rest
        let mut right = rect.right() - 8.0;
        let mut put = |ui: &egui::Ui, text: String, color: egui::Color32| {
            let g = elided(ui, &text, egui::FontId::proportional(12.0), color, width * 0.3);
            right -= g.size().x;
            ui.painter().galley(pos2(right, rect.center().y - g.size().y / 2.0), g, color);
            right -= 14.0;
        };
        if s.missing > 0 {
            put(ui, tf("× {} fehlend", &[&s.missing]), BAD);
        }
        put(ui, tf("{} Fahrzeuge", &[&s.vehicles.len()]), MUTED);
        put(ui, pack_of(&s.source), MUTED);
        let g = elided(ui, &s.name, egui::FontId::proportional(13.5), TEXT, (right - rect.left() - 8.0).max(40.0));
        ui.painter().galley(pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, TEXT);
        if r.double_clicked() {
            *act = Some((CardAct::Edit, i));
        } else if r.clicked() {
            *toggle = Some(i);
        }
        r.on_hover_text(RichText::new(&s.source).monospace()).context_menu(|ui| installed_menu(ui, i, act));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(id: &str, name: &str) -> RouteRef {
        RouteRef { id: id.into(), name: name.into(), extra: Default::default() }
    }

    fn vehicle(id: &str) -> sets::SetVehicle {
        Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }, flipped: false }.into()
    }

    #[test]
    fn routes_are_named_counted_and_ticked() {
        assert_eq!(routes_text(&[]), "Alle Strecken");
        assert_eq!(routes_text(&[route("a", "Eins")]), "Eins");
        assert_eq!(routes_text(&[route("a", "")]), "a");
        assert_eq!(routes_text(&[route("a", "Eins"), route("b", "Zwei")]), "2 Strecken");
        let mut picked = vec![route("AAAA", "Eins")];
        toggle_route(&mut picked, "bbbb", "Zwei");
        toggle_route(&mut picked, "aaaa", "Eins");
        assert_eq!(picked, vec![route("bbbb", "Zwei")]);
    }

    #[test]
    fn a_new_set_counts_as_changed_and_so_do_its_routes() {
        let mut ed = ConsistEdit { name: "N".into(), saved: ("N".into(), Vec::new()), set: Some(SetEdit::default()), ..Default::default() };
        assert!(ed.changed());
        ed.set.as_mut().unwrap().id = Some("x".into());
        assert!(!ed.changed());
        ed.set.as_mut().unwrap().routes = vec![route("a", "")];
        assert!(ed.changed());
    }

    #[test]
    fn an_opened_consist_is_only_dirty_after_a_change() {
        let mut ed = ConsistEdit { name: "N".into(), saved: ("N".into(), vec![vehicle("a")]), vehicles: vec![vehicle("a")], set: Some(SetEdit { copy: true, ..Default::default() }), ..Default::default() };
        assert!(!ed.changed());
        ed.change(|v| v[0].flipped = true);
        assert!(ed.changed());
    }

    #[test]
    fn an_unresolved_fragment_is_not_copied_and_the_search_ignores_case_and_slashes() {
        assert!(own_vehicles(&[Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: r"PreLoad\f.xml".into() }, flipped: false }]).is_err());
        assert!(matches_words(&search_form("Eins\nP\\Q\\PreLoad\\x.bin"), "eins p/q"));
        assert!(!matches_words(&search_form("Eins"), "zwei"));
        assert_eq!(pack_of(r"P\Q\PreLoad\x.bin"), r"P\Q");
    }

    #[test]
    fn loading_state_travels_with_its_vehicle_through_edits_and_undo() {
        let mut full = vehicle("a");
        full.loaded = Some(true);
        let mut ed = ConsistEdit { vehicles: vec![full.clone(), vehicle("b")], set: Some(SetEdit::default()), ..Default::default() };
        ed.change(|v| v.swap(0, 1));
        assert_eq!(ed.vehicles[1].loaded, Some(true));
        ed.change(|v| v[1].flipped = true);
        assert_eq!(ed.vehicles[1].loaded, Some(true));
        ed.undo();
        ed.undo();
        assert_eq!(ed.vehicles[0], full);
    }
}
