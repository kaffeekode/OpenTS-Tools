//! "Verbände" on the rolling stock page: own vehicle sequences with a name, kept in `train_sets.json` next to the
//! program. The page lists them; one of them is edited with the consist editor's tiles and replacement list. Nothing
//! is written into the game. Every change starts from the file, so one that cannot be read is never overwritten.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{dialog, poll_slot, spawn_slot, Slot};
use crate::scenario_workspace::{class_word, full_path};
use crate::theme::{self, *};
use crate::vehicle_tiles::{group_runs, should_group, tiles_per_row, Tile, TileSub};
use eframe::egui::{Key, KeyboardShortcut, Margin, Modifiers, Sense};
use ts_core::assets::normalize;
use ts_core::scenario_consists::VehicleKind;
use ts_core::train_sets::{self as sets, EditError, ModifyError, RouteRef, TrainSet, TrainSetList};
use ts_core::vehicle_cache::{self as vc, VehicleCache, VehicleClass};
use ts_core::vehicle_swap as vs;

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
}

impl SetEdit {
    pub(crate) fn changed(&self) -> bool {
        self.id.is_none() || self.routes != self.saved_routes
    }
}

enum SetsDialog {
    Rename { id: String, name: String, error: Option<String> },
    Delete { id: String, name: String },
    Routes(RoutesDialog),
    From(FromDialog),
}

struct RoutesDialog {
    /// The set in the list, or `None` for the one open in the editor.
    id: Option<String>,
    name: String,
    all: bool,
    picked: Vec<RouteRef>,
    query: String,
}

#[derive(Default)]
struct FromDialog {
    filter: String,
    folder: Option<PathBuf>,
    reading: Option<Slot<Vec<ConsistFile>>>,
    files: Option<Result<Vec<ConsistFile>, String>>,
    pick: Option<usize>,
    /// The asset index was asked for; a failed scan is not started again and again.
    index_asked: bool,
}

/// What a click on a card asks for.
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

    fn open_set_editor(&mut self, id: Option<String>, name: String, routes: Vec<RouteRef>, vehicles: Vec<sets::SetVehicle>) {
        let insert = vehicles.is_empty();
        self.cons.edit = Some(ConsistEdit {
            name: name.clone(),
            saved: (name, vehicles.clone()),
            vehicles,
            set: Some(SetEdit { id, saved_routes: routes.clone(), routes, insert }),
            ..Default::default()
        });
    }

    /// Opens a new set with the vehicles of a consist or fragment; fragment entries become their vehicles.
    pub(crate) fn take_over_train_set(&mut self, name: &str, vehicles: &[Vehicle]) {
        let Some(index) = self.index.clone() else {
            self.status = tr("Asset-Index wird aufgebaut …");
            self.start_index_build();
            return;
        };
        match sets::expand_fragments(vehicles, &|b| sets::read_fragment(&index, b)) {
            Ok(list) => {
                let name = match sets::load(&sets_path()) {
                    Ok(l) => l.unique_name(name),
                    Err(e) => {
                        self.status = tf("Verbände nicht lesbar: {}", &[&e]);
                        return;
                    }
                };
                // the sets page is what "back" returns to
                self.cons.selected = None;
                self.cons.files.clear();
                self.open_set_editor(None, name, Vec::new(), list.into_iter().map(Into::into).collect());
            }
            Err(b) => self.status = tf("Fragment nicht lesbar, nichts übernommen: {}", &[&b.path()]),
        }
    }

    /// Saves the set open in the editor; on failure the changes stay. Returns whether it was written.
    pub(crate) fn save_train_set(&mut self, ed: &mut ConsistEdit) -> bool {
        let Some(set) = ed.set.as_mut() else { return false };
        let name = ed.name.trim().to_string();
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
                        self.cons.sets.dialog = Some(SetsDialog::Routes(RoutesDialog { id: None, name: ed.name.clone(), all: set.routes.is_empty(), picked: set.routes.clone(), query: String::new() }));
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
        // taken out while drawing: the cards need the whole app
        let Some(state) = self.cons.sets.list.take() else { return };
        let mut new = false;
        let mut from = false;
        let mut reload = false;
        let mut act: Option<(CardAct, String)> = None;
        let readable = state.is_ok();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Verbände")).size(22.0).strong());
            if let Ok(list) = &state {
                theme::chip(ui, format!("{}", list.sets.len()), MUTED);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(readable, |ui| {
                    if ui.button(tr("Aus Consist übernehmen …")).clicked() {
                        from = true;
                    }
                    if theme::primary_button(ui, &tr("+ Neuer Verband")).clicked() {
                        new = true;
                    }
                });
            });
        });
        ui.label(RichText::new(tr("Eigene Fahrzeugfolgen zum Einsetzen in Szenarien. Sie stehen nur im Programm, das Spiel wird dadurch nicht verändert.")).color(MUTED).size(12.5));
        ui.add_space(8.0);
        match &state {
            Err(e) => {
                ui.label(RichText::new(tf("Die Datei mit den Verbänden ist nicht lesbar. Sie bleibt unverändert, bis sie repariert oder entfernt ist: {}", &[&sets_path().display()])).color(BAD));
                ui.label(RichText::new(e).color(BAD).monospace().size(12.0));
                ui.add_space(6.0);
                reload = ui.button(tr("Erneut lesen")).clicked();
            }
            Ok(list) => self.set_cards(ui, list, &mut act),
        }
        self.cons.sets.list = if reload { None } else { Some(state) };

        if new {
            let name = match &self.cons.sets.list {
                Some(Ok(l)) => l.unique_name(&tr("Neuer Verband")),
                _ => tr("Neuer Verband"),
            };
            self.open_set_editor(None, name, Vec::new(), Vec::new());
        }
        if from {
            self.cons.sets.dialog = Some(SetsDialog::From(FromDialog::default()));
        }
        if let Some((what, id)) = act {
            let Some(set) = self.cons.sets.list.as_ref().and_then(|l| l.as_ref().ok()).and_then(|l| l.get(&id)).cloned() else { return };
            match what {
                CardAct::Edit => self.open_set_editor(Some(set.id), set.name, set.routes, set.vehicles),
                CardAct::Rename => self.cons.sets.dialog = Some(SetsDialog::Rename { id, name: set.name, error: None }),
                CardAct::Delete => self.cons.sets.dialog = Some(SetsDialog::Delete { id, name: set.name }),
                CardAct::Routes => {
                    self.cons.sets.dialog = Some(SetsDialog::Routes(RoutesDialog { id: Some(id), name: set.name, all: set.routes.is_empty(), picked: set.routes, query: String::new() }));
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

    /// Search, route filter and one card per set.
    fn set_cards(&mut self, ui: &mut egui::Ui, list: &TrainSetList, act: &mut Option<(CardAct, String)>) {
        // missing vehicles can only be told with the index
        if !list.sets.is_empty() && self.index.is_none() && !self.cons.sets.index_asked && PathBuf::from(self.railworks.trim()).join("Assets").is_dir() {
            self.cons.sets.index_asked = true;
            self.start_index_build();
        }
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
        let names = |b: &BlueprintRef| self.vehicle_name(&cache, b);
        let route = self.cons.sets.route.clone();
        let hits: Vec<&TrainSet> = list
            .search_named(&self.cons.sets.query, &names)
            .into_iter()
            .filter(|s| route.as_deref().is_none_or(|r| s.applies_to_all() || s.is_listed_for(r)))
            .collect();
        if list.sets.is_empty() {
            ui.label(RichText::new(tr("Noch keine Verbände. „Neuer Verband“ legt einen an.")).color(MUTED));
            return;
        }
        if hits.is_empty() {
            ui.label(RichText::new(tr("Kein passender Verband.")).color(MUTED));
            return;
        }
        egui::ScrollArea::vertical().id_salt("sets_cards").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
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
                        let mut tiles = self.set_tiles(s, &cache, per_row);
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
        });
    }

    /// The vehicles of a set as the tiles of the consist editor, without marks or selection.
    fn set_tiles(&self, s: &TrainSet, cache: &VehicleCache, per_row: usize) -> Vec<Tile> {
        let keys: Vec<(String, bool)> = s.vehicles.iter().map(|v| (normalize(&v.blueprint.path()), v.flipped)).collect();
        group_runs(&keys, should_group(keys.len(), per_row), |_| false)
            .into_iter()
            .map(|r| {
                let v = &s.vehicles[r.start];
                let bad = self.index.as_deref().is_some_and(|i| !vs::is_installed(&v.blueprint, i));
                let class = cache.find(&v.blueprint).map(|x| x.class).unwrap_or_else(|| vc::guess_class(&v.blueprint));
                let kind = if matches!(class, VehicleClass::FreightWagon | VehicleClass::PassengerCoach) { VehicleKind::Wagon } else { VehicleKind::Engine };
                let top = if r.len() > 1 { format!("{}–{}", r.start + 1, r.end) } else { format!("{} · {}", r.start + 1, class_word(class, kind)) };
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
            SetsDialog::Rename { id, mut name, mut error } => {
                let answer = dialog(ctx, &tr("Verband umbenennen"), "", &tr("OK"), false, |ui| {
                    ui.label(tr("Neuer Name"));
                    ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                    if let Some(e) = &error {
                        ui.label(RichText::new(e).color(BAD));
                    }
                });
                match answer {
                    Some(true) => {
                        let done = change_file(&mut self.cons.sets, |l| {
                            if l.name_taken(&name, Some(&id)) {
                                return Err(EditError::DuplicateName);
                            }
                            l.rename(&id, &name)
                        });
                        match done {
                            Ok(()) => None,
                            Err(e) => {
                                error = Some(e);
                                Some(SetsDialog::Rename { id, name, error })
                            }
                        }
                    }
                    Some(false) => None,
                    None => Some(SetsDialog::Rename { id, name, error }),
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
            SetsDialog::From(d) => self.from_dialog(ctx, d).map(SetsDialog::From),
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
                match &d.id {
                    Some(id) => {
                        if let Err(e) = change_file(&mut self.cons.sets, |l| l.set_routes(id, routes)) {
                            self.status = e;
                        }
                    }
                    None => {
                        if let Some(set) = self.cons.edit.as_mut().and_then(|e| e.set.as_mut()) {
                            set.routes = routes;
                        }
                    }
                }
                None
            }
        }
    }

    /// Folder, then consist or fragment. Returns the dialog while it stays open.
    fn from_dialog(&mut self, ctx: &egui::Context, mut d: FromDialog) -> Option<FromDialog> {
        if self.index.is_none() && !d.index_asked {
            d.index_asked = true;
            self.start_index_build();
        }
        // asked, nothing runs and still nothing there: the scan failed
        let no_index = self.index.is_none() && !self.index_building;
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let mut chosen_folder = None;
        let mut answer = None;
        let r = egui::Modal::new(egui::Id::unique("sets_from_dialog")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new(tr("Verband aus Consist übernehmen")).size(16.0).strong());
            ui.label(RichText::new(tr("Kopiert Reihenfolge und Drehung in einen neuen Verband. Der Consist bleibt unverändert.")).color(MUTED).size(12.5));
            ui.add_space(6.0);
            ui.label(tr("Ordner"));
            ui.add(egui::TextEdit::singleline(&mut d.filter).hint_text(tr("🔍  Ordner suchen …")).desired_width(f32::INFINITY));
            let filter = d.filter.to_lowercase();
            let folders: Vec<(&PathBuf, String)> = self.cons.folders.iter().map(|f| (f, f.strip_prefix(&assets).unwrap_or(f).display().to_string())).filter(|(_, n)| filter.is_empty() || n.to_lowercase().contains(&filter)).collect();
            let row = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().id_salt("sets_from_folders").max_height(180.0).auto_shrink([false, false]).show_rows(ui, row, folders.len(), |ui, range| {
                for (path, name) in &folders[range] {
                    if ui.selectable_label(d.folder.as_ref() == Some(*path), name).clicked() {
                        chosen_folder = Some((*path).clone());
                    }
                }
            });
            if self.cons.scanning {
                ui.spinner();
            }
            ui.add_space(6.0);
            ui.label(tr("Consist"));
            egui::ScrollArea::vertical().id_salt("sets_from_files").max_height(200.0).auto_shrink([false, false]).show(ui, |ui| match (&d.folder, &d.files) {
                (None, _) => {
                    ui.label(RichText::new(tr("Wähle zuerst einen Ordner.")).color(MUTED));
                }
                (Some(_), None) if no_index => {
                    ui.label(RichText::new(tr("Der Asset-Index konnte nicht aufgebaut werden.")).color(BAD));
                }
                (Some(_), None) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(if self.index.is_none() { tr("Asset-Index wird aufgebaut …") } else { tr("Consists werden gelesen …") }).color(MUTED));
                    });
                }
                (_, Some(Err(e))) => {
                    ui.label(RichText::new(tf("Consists: {}", &[e])).color(BAD));
                }
                (_, Some(Ok(files))) => {
                    for (i, c) in files.iter().enumerate() {
                        let text = format!("{} · {}", file_label(c), tf("{} Fahrzeuge", &[&c.consist.vehicles.len()]));
                        if ui.selectable_label(d.pick == Some(i), text).clicked() {
                            d.pick = Some(i);
                        }
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(d.pick.is_some() && self.index.is_some(), |ui| {
                    if theme::primary_button(ui, &tr("Übernehmen")).clicked() {
                        answer = Some(true);
                    }
                });
                if ui.button(tr("Abbrechen")).clicked() {
                    answer = Some(false);
                }
            });
            if let Some(done) = poll_slot(ui, &mut d.reading) {
                d.files = Some(done);
            }
        });
        if answer.is_none() && r.should_close() {
            answer = Some(false);
        }
        if let Some(folder) = chosen_folder {
            d.folder = Some(folder);
            d.files = None;
            d.reading = None;
            d.pick = None;
        }
        // read the chosen folder as soon as the index is there
        if let (Some(folder), None, None, Some(index)) = (d.folder.clone(), &d.reading, &d.files, self.index.clone()) {
            let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
            let cache = std::env::temp_dir().join("ts-tools-cache");
            d.reading = Some(spawn_slot(move || check_consists_in(&folder, &serz, &index, &cache).map_err(|e| e.to_string())));
            ctx.request_repaint();
        }
        match answer {
            None => Some(d),
            Some(false) => None,
            Some(true) => {
                if let (Some(i), Some(Ok(files))) = (d.pick, &d.files) {
                    if let Some(c) = files.get(i) {
                        let (name, vehicles) = (file_label(c), c.consist.vehicles.clone());
                        self.take_over_train_set(&name, &vehicles);
                    }
                }
                None
            }
        }
    }
}

/// The consist's name, else its file name.
fn file_label(c: &ConsistFile) -> String {
    if c.consist.name.is_empty() {
        c.path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        c.consist.name.clone()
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
