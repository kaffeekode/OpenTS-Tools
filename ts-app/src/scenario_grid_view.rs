//! The scenario grid: the "Raster" view of the scenario list of a route (sortable columns start time, driven locomotive,
//! `.ap` marker, name, type, folder; saved to and loaded from a CSV file), and "Leere Szenarien entfernen …" from the
//! right-click menu of a scenario row.
//!
//! The start time and the driven locomotive come from files of every scenario (the locomotive from `Scenario.bin`, which
//! needs a conversion), so they are read on one background thread, once, when the grid is first shown.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{dialog, to_msg, ScenUi};
use crate::theme::{self, *};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use ts_core::scenario_grid::{self as grid, EmptyScenario, GridCol, GridInfo, GridRow};

/// State of the grid; part of the scenario tab's state.
#[derive(Default)]
pub(crate) struct GridState {
    /// "Raster" instead of "Liste".
    pub on: bool,
    col: GridCol,
    desc: bool,
    /// Loaded data per folder id.
    data: Arc<Mutex<HashMap<String, GridInfo>>>,
    running: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
    total: usize,
    /// The empty scenarios found by "Leere Szenarien entfernen …", waiting for the confirmation.
    pub empty: Option<Vec<EmptyScenario>>,
}

/// "Liste | Raster" switch in the toolbar of the scenario list.
pub(crate) fn view_toggle(ui: &mut egui::Ui, st: &mut ScenUi) {
    ui.add_space(8.0);
    if ui.selectable_label(!st.grid.on, tr("Liste")).on_hover_text(tr("Ankreuzliste der Szenarien")).clicked() {
        st.grid.on = false;
    }
    if ui.selectable_label(st.grid.on, tr("Raster")).on_hover_text(tr("Sortierbare Tabelle mit Startzeit, gefahrener Lok, .ap-Kennzeichen, Name, Typ und Ordner. Startzeit und Lok werden einmal im Hintergrund gelesen.")).clicked() {
        st.grid.on = true;
    }
}

/// Right-click menu of a scenario row (list and grid).
pub(crate) fn row_menu(ui: &mut egui::Ui, st: &mut ScenUi, route_dir: &std::path::Path, folder: &str) {
    if ui.button(tr("Klonen …")).clicked() {
        st.clone_request = Some(folder.to_string());
        ui.close();
    }
    if ui.button(tr("Löschen …")).clicked() {
        st.confirm_delete = Some(vec![folder.to_string()]);
        ui.close();
    }
    if ui.button(tr("Leere Szenarien entfernen …")).on_hover_text(tr("Sucht in dieser Strecke lose Szenario-Ordner ohne Scenario.bin (sie entstehen, wenn im Weltneditor alle losen Consists gelöscht werden) und zeigt sie vor dem Löschen an.")).clicked() {
        let found = grid::find_empty_scenarios(route_dir);
        if found.is_empty() {
            st.msg = to_msg(Ok(tr("Diese Strecke hat keine leeren Szenarien.")));
        } else {
            st.grid.empty = Some(found);
        }
        ui.close();
    }
}

/// The rows of the grid in the user's sort order.
fn grid_rows(list: &[ts_core::tools::ScenarioEntry], data: &HashMap<String, GridInfo>, col: GridCol, desc: bool) -> Vec<GridRow> {
    let mut rows: Vec<GridRow> = list.iter().map(|s| GridRow { folder: s.folder.clone(), name: s.name.clone(), class: tr(ts_core::scenario_props::class_label(&s.class)), info: data.get(&s.folder).cloned() }).collect();
    grid::sort_rows(&mut rows, col, !desc);
    rows
}

impl App {
    /// Starts the background read of every listed scenario that has no data yet.
    fn grid_load(&mut self, ui: &egui::Ui, st: &mut ScenUi) {
        if st.grid.running.load(Ordering::Relaxed) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
            return;
        }
        let todo: Vec<String> = match st.grid.data.lock() {
            Ok(m) => self.scenarios.iter().filter(|s| !m.contains_key(&s.folder)).map(|s| s.folder.clone()).collect(),
            Err(_) => return,
        };
        if todo.is_empty() {
            return;
        }
        st.grid.total = todo.len();
        st.grid.done.store(0, Ordering::Relaxed);
        st.grid.running.store(true, Ordering::Relaxed);
        let (data, done, running) = (st.grid.data.clone(), st.grid.done.clone(), st.grid.running.clone());
        let (route_dir, serz) = (self.route_dir(), PathBuf::from(self.railworks.trim()).join("serz64.exe"));
        thread::spawn(move || {
            let work = std::env::temp_dir().join("ts-tools-scengrid");
            for f in todo {
                let info = grid::grid_info(&route_dir, &f, &serz, &work);
                if let Ok(mut m) = data.lock() {
                    m.insert(f, info);
                }
                done.fetch_add(1, Ordering::Relaxed);
            }
            running.store(false, Ordering::Relaxed);
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
    }

    fn grid_csv_path(&self) -> PathBuf {
        PathBuf::from(self.out_dir.trim()).join(format!("{}_scenario_grid.csv", self.selected.clone().unwrap_or_default()))
    }

    /// The grid in place of the list's table. `list` holds the scenarios that pass the filter. Returns the folder to
    /// open when a row was double-clicked.
    pub(crate) fn grid_card(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, list: &[ts_core::tools::ScenarioEntry]) -> Option<String> {
        self.grid_load(ui, st);
        let route_dir = self.route_dir();
        let data = st.grid.data.lock().map(|m| m.clone()).unwrap_or_default();
        let rows = grid_rows(list, &data, st.grid.col, st.grid.desc);
        let running = st.grid.running.load(Ordering::Relaxed);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!rows.is_empty(), egui::Button::new(tr("Als CSV speichern"))).on_hover_text(tr("Schreibt die Tabelle in der angezeigten Reihenfolge in den Ausgabeordner (<Strecke>_scenario_grid.csv).")).clicked() {
                st.msg = to_msg(self.write_out_csv("scenario_grid", grid::CSV_HEADER, &grid::csv_rows(&rows)));
            }
            if ui.button(tr("CSV laden")).on_hover_text(tr("Übernimmt Startzeit und Lok aus der zuletzt gespeicherten Datei dieser Strecke, ohne die Szenarien neu zu lesen.")).clicked() {
                let path = self.grid_csv_path();
                st.msg = to_msg(match std::fs::read(&path) {
                    Ok(bytes) => {
                        let loaded = grid::parse_csv(&String::from_utf8_lossy(&bytes));
                        let mut n = 0;
                        if let Ok(mut m) = st.grid.data.lock() {
                            for (f, info) in loaded {
                                if self.scenarios.iter().any(|s| s.folder == f) {
                                    m.insert(f, info);
                                    n += 1;
                                }
                            }
                        }
                        Ok(tf("{} Szenarien aus {} geladen.", &[&n, &path.display()]))
                    }
                    Err(e) => Err(tf("CSV laden fehlgeschlagen: {}", &[&e])),
                });
            }
            if running {
                ui.spinner();
                ui.label(RichText::new(tf("Startzeit und Lok werden gelesen: {} von {} Szenarien …", &[&st.grid.done.load(Ordering::Relaxed), &st.grid.total])).color(MUTED).size(12.0));
            }
        });
        let mut open = None;
        theme::card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let gap = 14.0;
            let (w_box, w_start, w_loco, w_ap, w_class) = (26.0, 64.0, 150.0, 30.0, 80.0);
            // the folder id is the least important column: the name gets its room first
            let w_folder = (ui.available_width() - 12.0 - w_box - w_start - w_loco - w_ap - w_class - 6.0 * gap - 260.0).clamp(90.0, 260.0);
            let w_name = (ui.available_width() - 12.0 - w_box - w_start - w_loco - w_ap - w_class - w_folder - 6.0 * gap).max(140.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.add_space(6.0);
                row_cell(ui, w_box, |ui| {
                    let all = !list.is_empty() && list.iter().all(|s| st.ticked.contains(&s.folder));
                    let mut all_box = all;
                    if ui.checkbox(&mut all_box, "").on_hover_text(tr("Alle / keine ankreuzen")).changed() {
                        for s in list {
                            if all_box {
                                st.ticked.insert(s.folder.clone());
                            } else {
                                st.ticked.remove(&s.folder);
                            }
                        }
                    }
                });
                for (col, w, title) in [(GridCol::Start, w_start, "Startzeit"), (GridCol::Driven, w_loco, "Gefahrene Lok"), (GridCol::Packed, w_ap, ".ap"), (GridCol::Name, w_name, "Name"), (GridCol::Class, w_class, "Typ"), (GridCol::Folder, w_folder, "Ordner")] {
                    row_cell(ui, w, |ui| {
                        let arrow = if st.grid.col == col { if st.grid.desc { " ▼" } else { " ▲" } } else { "" };
                        let b = ui.add(egui::Button::new(RichText::new(format!("{}{arrow}", tr(title))).color(MUTED).size(12.5)).frame(false));
                        if b.on_hover_text(tr("Nach dieser Spalte sortieren (noch einmal klicken: umgekehrt). Zeilen ohne Wert stehen unten.")).clicked() {
                            if st.grid.col == col {
                                st.grid.desc = !st.grid.desc;
                            } else {
                                st.grid.col = col;
                                st.grid.desc = false;
                            }
                        }
                    });
                }
            });
            let line = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover()).0;
            ui.painter().rect_filled(line, 0.0, HAIRLINE);
            for r in &rows {
                let selected = st.selected.as_deref() == Some(r.folder.as_str());
                let resp = theme::table_row(ui, ui.scope_id().with(("grid_row", &r.folder)), 28.0, selected, |ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    row_cell(ui, w_box, |ui| {
                        let mut on = st.ticked.contains(&r.folder);
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                st.ticked.insert(r.folder.clone());
                            } else {
                                st.ticked.remove(&r.folder);
                            }
                        }
                    });
                    let unknown = |ui: &mut egui::Ui, loaded: bool| {
                        ui.label(RichText::new(if loaded { "—" } else { "…" }).color(MUTED));
                    };
                    let info = r.info.as_ref();
                    row_cell(ui, w_start, |ui| match info.and_then(|i| i.start) {
                        Some(s) => {
                            ui.label(ts_core::scenario_details::clock_hm(s));
                        }
                        None => unknown(ui, info.is_some()),
                    });
                    row_cell(ui, w_loco, |ui| match info.and_then(|i| i.driven.as_deref()) {
                        Some(d) => {
                            ui.add(egui::Label::new(d).truncate()).on_hover_text(d);
                        }
                        None => unknown(ui, info.is_some()),
                    });
                    row_cell(ui, w_ap, |ui| match info {
                        Some(i) if i.packed => {
                            ui.label(RichText::new(".ap").color(ACCENT)).on_hover_text(tr("Nur in einer .ap-Datei: Änderungen brauchen ein entpacktes Szenario."));
                        }
                        Some(_) => {
                            ui.label(RichText::new("—").color(MUTED)).on_hover_text(tr("Lose im Ordner Scenarios"));
                        }
                        None => unknown(ui, false),
                    });
                    row_cell(ui, w_name, |ui| {
                        ui.add(egui::Label::new(RichText::new(&r.name).strong()).truncate());
                    });
                    row_cell(ui, w_class, |ui| {
                        ui.label(&r.class);
                    });
                    row_cell(ui, w_folder, |ui| {
                        ui.add(egui::Label::new(RichText::new(&r.folder).monospace().size(11.5).color(MUTED)).truncate());
                    });
                });
                if resp.clicked() || resp.secondary_clicked() {
                    st.selected = Some(r.folder.clone());
                }
                if resp.double_clicked() {
                    open = Some(r.folder.clone());
                }
                resp.context_menu(|ui| row_menu(ui, st, &route_dir, &r.folder));
            }
            if rows.is_empty() {
                ui.label(RichText::new(tr("Kein Szenario passt zur Suche.")).color(MUTED));
            }
        });
        if let Some(f) = &open {
            // the scenario may change on the edit page: read it again afterwards
            if let Ok(mut m) = st.grid.data.lock() {
                m.remove(f);
            }
        }
        open
    }

    /// The confirmation of "Leere Szenarien entfernen …".
    pub(crate) fn empty_scenarios_dialog(&mut self, ui: &mut egui::Ui, st: &mut ScenUi) {
        let Some(list) = st.grid.empty.clone() else { return };
        let route_dir = self.route_dir();
        let names: Vec<String> = list
            .iter()
            .map(|e| {
                let name = self.scenarios.iter().find(|s| s.folder == e.folder).map(|s| s.name.clone()).unwrap_or_default();
                if name.is_empty() {
                    format!("{} · {}", e.folder, tf("{} Dateien", &[&e.files]))
                } else {
                    format!("{} ({}) · {}", name, e.folder, tf("{} Dateien", &[&e.files]))
                }
            })
            .collect();
        let files: usize = list.iter().map(|e| e.files).sum();
        let answer = dialog(ui.ctx(), &tf("{} leere Szenarien entfernen?", &[&list.len()]), &tf("Diese Ordner enthalten keine Scenario.bin (zusammen {} Dateien) und werden mit allem Inhalt endgültig gelöscht. Es wird nichts überschrieben, daher gibt es keine Sicherung. Nur lose Ordner.", &[&files]), &tr("Löschen"), true, |ui| {
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for n in &names {
                    ui.label(format!("• {n}"));
                }
            });
        });
        match answer {
            Some(true) => {
                st.grid.empty = None;
                let folders: Vec<String> = list.iter().map(|e| e.folder.clone()).collect();
                let (done, failed) = grid::remove_empty_scenarios(&route_dir, &folders);
                let errs: Vec<String> = failed.iter().map(|(f, e)| format!("{f}: {e}")).collect();
                st.msg = Some((tf("{} von {} leeren Szenarien entfernt. {}", &[&done.len(), &folders.len(), &errs.join(" · ")]), errs.is_empty()));
                for f in &done {
                    st.ticked.remove(f);
                    if st.selected.as_deref() == Some(f.as_str()) {
                        st.selected = None;
                    }
                }
                self.scenarios = list_scenarios(&route_dir, &self.language);
            }
            Some(false) => st.grid.empty = None,
            None => {}
        }
    }
}
