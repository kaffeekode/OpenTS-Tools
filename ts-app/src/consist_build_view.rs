//! UI of `ts_core::consist_build` and `ts_core::providers_edit`: saved consists (build/edit), the rolling-stock index
//! pool with "Generate consist", save as named consist, loose consists, and provider ticks.
//!
//! Not verified in a real RailWorks run: covered by the core's unit tests only, never clicked in the running app.
//! State lives in a thread-local so the only hook is one call in `view.rs`.

use std::cell::RefCell;
use std::path::PathBuf;

use eframe::egui::{self, RichText};
use ts_core::consist_build::{self as cb, texts, Rng, SavedConsist, SavedEntry};
use ts_core::providers_edit as pe;
use ts_core::stock_index::StockRow;

use super::*;
use crate::theme::*;
use crate::i18n::{tf, tr};

#[derive(Default)]
struct State {
    ts_dir: String,
    /// The loaded `ConsistTemplates.bin`; without it nothing can be added or saved.
    lib: Option<cb::Library>,
    /// Install the list was loaded from on its own, so that a failed load is not repeated every frame.
    tried: Option<PathBuf>,
    sel: Option<usize>,
    grid_sel: Vec<bool>,
    new_name: String,
    // index / pool
    other_index: String,
    pool: Vec<StockRow>,
    pool_filter: String,
    pool_sel: Vec<usize>,
    times: usize,
    gen_count: usize,
    gen_random: u32,
    gen_loco: Option<usize>,
    gen_flip: u32,
    // scenario
    scenario: String,
    consist_no: usize,
    loose_name: String,
    loose_pick: Option<usize>,
    // providers
    route_dir: String,
    ticked: Vec<(String, String)>,
    msg: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State { times: 2, gen_count: 8, gen_flip: 0, gen_random: 10, consist_no: 1, ..Default::default() });
}

fn bp_label(e: &SavedEntry) -> String {
    let id = e.blueprint.id.rsplit('\\').next().unwrap_or(&e.blueprint.id);
    format!("{} / {} / {}{}", e.blueprint.provider, e.blueprint.product, id, if e.flipped { "  (flipped)" } else { "" })
}

impl App {
    pub(crate) fn consist_build_section(&mut self, ui: &mut egui::Ui) {
        let rw = PathBuf::from(self.railworks.trim());
        let serz = rw.join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-consist-build");
        let index = self.index.clone();
        let mut need_index = false;
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.ts_dir.is_empty() {
                s.ts_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_string_lossy().into_owned())).unwrap_or_default();
            }
            egui::CollapsingHeader::new(RichText::new(tr("Consists bauen und speichern (Content\\ConsistTemplates.bin)")).strong()).id_salt("Consists bauen und speichern (Content\\ConsistTemplates.bin)").default_open(false).show(ui, |ui| {
                ui.label(RichText::new(tr("Nicht gegen einen echten RailWorks-Lauf geprüft. Speichern legt eine .bak an.")).color(MUTED).size(12.0));
                ui.horizontal(|ui| {
                    ui.label(tr("Ordner für SavedFiles:"));
                    ui.text_edit_singleline(&mut s.ts_dir);
                });
                need_index = saved_part(ui, &mut s, &rw, index.as_deref(), &serz, &work);
                ui.separator();
                pool_part(ui, &mut s);
                ui.separator();
                scenario_part(ui, &mut s, &rw, &serz, &work);
                ui.separator();
                providers_part(ui, &mut s, &serz, &work);
                if !s.msg.is_empty() {
                    ui.label(RichText::new(s.msg.clone()).color(MUTED));
                }
            });
        });
        if need_index {
            self.start_index_build();
        }
    }
}

/// Why "Save", "Add new" and "Generate" are off.
fn load_first() -> String {
    tr("Die gespeicherten Consists sind nicht geladen. „Laden“ versucht es erneut.")
}

/// Returns whether the asset index is wanted but not built yet.
fn saved_part(ui: &mut egui::Ui, s: &mut State, rw: &std::path::Path, index: Option<&ts_core::AssetIndex>, serz: &std::path::Path, work: &std::path::Path) -> bool {
    ui.label(RichText::new(texts::SAVED_CONSISTS).strong());
    // another RailWorks folder was chosen: the list belongs to the old one
    if s.lib.as_ref().is_some_and(|l| !l.belongs_to(rw)) {
        s.lib = None;
        s.sel = None;
        s.grid_sel.clear();
    }
    // load on opening, so that nothing has to be clicked before adding or saving
    let auto = s.lib.is_none() && s.tried.as_deref() != Some(rw) && serz.is_file();
    ui.horizontal(|ui| {
        if ui.button(tr("Laden")).clicked() || auto {
            s.tried = Some(rw.to_path_buf());
            s.sel = None;
            s.grid_sel.clear();
            match cb::Library::load(rw, serz, work) {
                Ok(l) => {
                    let n = l.consists.len();
                    s.msg = if n == 0 { texts::NO_SAVED.replace('\n', " ") } else { tf("{} gespeicherte Consists.", &[&n]) };
                    s.lib = Some(l);
                }
                Err(e) => {
                    s.msg = e.to_string();
                    s.lib = None;
                }
            }
        }
        if ui.add_enabled(s.lib.is_some(), egui::Button::new(tr("Speichern"))).on_disabled_hover_text(load_first()).clicked() {
            if let Some(lib) = s.lib.as_mut() {
                s.msg = match lib.save(serz, work) {
                    Ok(true) => {
                        s.grid_sel.clear();
                        texts::WRITTEN.to_string()
                    }
                    Ok(false) => tr("Nicht gespeichert: Die Datei wurde seit dem Laden geändert. Bitte neu laden; die ungespeicherten Änderungen gehen dabei verloren."),
                    Err(e) => format!("{} ({e})", texts::NOT_WRITTEN.replace('\n', " ")),
                };
            }
        }
        ui.text_edit_singleline(&mut s.new_name);
        if ui.add_enabled(s.lib.is_some(), egui::Button::new(texts::ADD_NEW)).on_disabled_hover_text(load_first()).clicked() && !s.new_name.trim().is_empty() {
            if let Some(lib) = s.lib.as_mut() {
                let mut rng = Rng::from_time();
                let c = SavedConsist { id: rng.next_id(), name: s.new_name.trim().to_string(), key: rng.guid(), entries: Vec::new() };
                lib.consists.push(c);
                s.sel = Some(lib.consists.len() - 1);
                s.grid_sel.clear();
                s.new_name.clear();
            }
        }
    });
    let Some(lib) = s.lib.as_mut() else { return false };
    let saved = &mut lib.consists;
    egui::ScrollArea::vertical().id_salt("cb_saved").max_height(120.0).show(ui, |ui| {
        for i in 0..saved.len() {
            let label = tf("{} ({} Fahrzeuge)", &[&saved[i].name, &saved[i].entries.len()]);
            if ui.selectable_label(s.sel == Some(i), label).clicked() {
                s.sel = Some(i);
                s.grid_sel = vec![false; saved[i].entries.len()];
            }
        }
    });
    let Some(i) = s.sel.filter(|&i| i < saved.len()) else { return false };
    let mut need_index = false;
    s.grid_sel.resize(saved[i].entries.len(), false);
    ui.horizontal(|ui| {
        if ui.button(texts::DELETE).clicked() {
            let rows: Vec<usize> = (0..s.grid_sel.len()).filter(|&k| s.grid_sel[k]).collect();
            s.msg = match cb::delete_rows(&mut saved[i].entries, &rows) {
                Ok(()) => String::new(),
                Err(m) => m.to_string(),
            };
            s.grid_sel.clear();
        }
        if ui.button(texts::FLIP).clicked() {
            let rows: Vec<usize> = (0..s.grid_sel.len()).filter(|&k| s.grid_sel[k]).collect();
            cb::flip_rows(&mut saved[i].entries, &rows);
        }
        if ui.button(texts::RENAME).clicked() && !s.new_name.trim().is_empty() {
            saved[i].name = s.new_name.trim().to_string();
        }
        if ui.button(texts::CLEAR_GRID).clicked() {
            saved[i].entries.clear();
            s.grid_sel.clear();
        }
        if ui.button(tr("Consist löschen")).clicked() {
            saved.remove(i);
            s.sel = None;
            s.grid_sel.clear();
        }
        if ui.button(tr("Fehlende prüfen")).clicked() {
            match index {
                Some(index) => {
                    let m = cb::missing_entries(index, &saved[i].entries);
                    s.msg = if m.is_empty() { tr("Alle Fahrzeuge vorhanden.") } else { format!("{}: {}", texts::MISSING_STOCK, m.join(", ")) };
                }
                None => {
                    need_index = true;
                    s.msg = tr("Asset-Index wird einmalig aufgebaut …");
                }
            }
        }
    });
    let pick = s.pool_sel.iter().filter_map(|&k| s.pool.get(k)).map(cb::row_entry).collect::<Vec<_>>();
    ui.horizontal(|ui| {
        let after = (0..s.grid_sel.len()).rev().find(|&k| s.grid_sel[k]).or(if saved[i].entries.is_empty() { None } else { Some(saved[i].entries.len() - 1) });
        if ui.button(texts::INSERT_AFTER).clicked() {
            s.msg = cb::insert_after(&mut saved[i].entries, after, &pick).err().map(str::to_string).unwrap_or_default();
            s.grid_sel.clear();
        }
        ui.add(egui::DragValue::new(&mut s.times).range(1..=200));
        if ui.button(texts::INSERT_MULTI).clicked() {
            let t = s.times;
            s.msg = cb::insert_multiple(&mut saved[i].entries, after, &pick, t).err().map(str::to_string).unwrap_or_default();
            s.grid_sel.clear();
        }
    });
    egui::ScrollArea::vertical().id_salt("cb_grid").max_height(220.0).show(ui, |ui| {
        for k in 0..saved[i].entries.len() {
            let label = bp_label(&saved[i].entries[k]);
            ui.checkbox(&mut s.grid_sel[k], label);
        }
    });
    need_index
}

fn pool_part(ui: &mut egui::Ui, s: &mut State) {
    ui.label(RichText::new(texts::USE_INDEX).strong());
    ui.label(RichText::new(texts::BUILD_HINT).color(MUTED).size(12.0));
    ui.horizontal(|ui| {
        ui.label(tr("Index-Datei:"));
        ui.text_edit_singleline(&mut s.other_index);
        if ui.button(texts::LOAD_POOL).clicked() {
            s.msg = match cb::resolve_index(std::path::Path::new(s.other_index.trim())) {
                Ok(p) => match cb::load_index(&p) {
                    Ok(rows) => {
                        let n = rows.len();
                        s.pool = rows;
                        s.pool_sel.clear();
                        s.gen_loco = None;
                        tf("{} Fahrzeuge aus {} gelesen.", &[&n, &p.display()])
                    }
                    Err(e) => e.to_string(),
                },
                Err(m) => m.replace('\n', " "),
            };
        }
    });
    if s.pool.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(tr("Filter:"));
        ui.text_edit_singleline(&mut s.pool_filter);
    });
    let f = s.pool_filter.to_lowercase();
    egui::ScrollArea::vertical().id_salt("cb_pool").max_height(200.0).show(ui, |ui| {
        for k in 0..s.pool.len() {
            let r = &s.pool[k];
            let label = format!("{} - {} [{}]", r.provider, r.name, r.category);
            if !f.is_empty() && !label.to_lowercase().contains(&f) {
                continue;
            }
            let on = s.pool_sel.contains(&k);
            if ui.selectable_label(on, label).clicked() {
                if on { s.pool_sel.retain(|&x| x != k) } else { s.pool_sel.push(k) }
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr("Anzahl Wagen:"));
        ui.add(egui::DragValue::new(&mut s.gen_count).range(0..=200));
        ui.label(tr("gedreht %:"));
        ui.add(egui::DragValue::new(&mut s.gen_flip).range(0..=100));
        let hint = tr("0 = nur ein Wagentyp, 10 = völlig gemischt");
        ui.label(tr("Mischung:")).on_hover_text(&hint);
        ui.add(egui::DragValue::new(&mut s.gen_random).range(0..=10)).on_hover_text(hint);
        let generate = egui::Button::new(tf("{} (neues Consist)", &[&texts::GENERATE]));
        if ui.add_enabled(s.lib.is_some(), generate).on_disabled_hover_text(load_first()).clicked() {
            // pool rows selected = wagons to draw from; the first selected engine (if any) is the loco
            let loco = s.pool_sel.iter().copied().find(|&k| s.pool[k].blueprint == "EngineBlueprint");
            s.gen_loco = loco;
            let wagons: Vec<StockRow> = s.pool_sel.iter().filter(|&&k| s.pool[k].blueprint != "EngineBlueprint").map(|&k| s.pool[k].clone()).collect();
            let wagons = if wagons.is_empty() { s.pool.iter().filter(|r| r.blueprint != "EngineBlueprint").cloned().collect() } else { wagons };
            let entries = cb::generate_consist(&wagons, loco.map(|k| &s.pool[k]), s.gen_count, s.gen_flip, s.gen_random, &mut Rng::from_time());
            let mut rng = Rng::from_time();
            let name = if s.new_name.trim().is_empty() { "Generated consist".to_string() } else { s.new_name.trim().to_string() };
            if let Some(lib) = s.lib.as_mut() {
                lib.consists.push(SavedConsist { id: rng.next_id(), name, key: rng.guid(), entries });
                s.sel = Some(lib.consists.len() - 1);
                s.grid_sel.clear();
                s.msg = tr("Consist erzeugt; unter Gespeicherte Consists prüfen und speichern.");
            }
        }
    });
}

fn scenario_part(ui: &mut egui::Ui, s: &mut State, rw: &std::path::Path, serz: &std::path::Path, work: &std::path::Path) {
    ui.label(RichText::new(tr("Szenario: Save as Named Consist / Loose Consists")).strong());
    ui.horizontal(|ui| {
        ui.label("Scenario.bin:");
        ui.text_edit_singleline(&mut s.scenario);
        ui.label(tr("Consist-Nr.:"));
        ui.add(egui::DragValue::new(&mut s.consist_no).range(1..=999));
    });
    ui.horizontal(|ui| {
        ui.label(tr("Name:"));
        ui.text_edit_singleline(&mut s.loose_name);
        let sp = PathBuf::from(s.scenario.trim());
        if ui.button(texts::SAVE_NAMED).clicked() {
            s.msg = match ts_core::editor::open_document(&sp, serz, work) {
                Ok(xml) if !s.loose_name.trim().is_empty() => match cb::save_named_consist(rw, &xml, s.consist_no, s.loose_name.trim(), serz, work) {
                    // show it in the loaded list; if that fails, "Save" refuses until the list is loaded again
                    Ok(()) => match s.lib.as_mut().filter(|l| l.belongs_to(rw)).map(|l| l.take_appended(serz, work)) {
                        Some(Err(e)) => e.to_string(),
                        _ => texts::WRITTEN.to_string(),
                    },
                    Err(e) => e.to_string(),
                },
                Ok(_) => tr("Kein Name."),
                Err(e) => e.to_string(),
            };
        }
        if ui.button("Save Selected Loose Consist").clicked() {
            s.msg = match ts_core::editor::open_document(&sp, serz, work) {
                Ok(xml) => match cb::save_loose_consist(std::path::Path::new(s.ts_dir.trim()), &xml, s.consist_no, &s.loose_name) {
                    Ok(p) => format!("{} {}", texts::LOOSE_SAVED, p.display()),
                    Err(e) => e.to_string(),
                },
                Err(e) => e.to_string(),
            };
        }
    });
    let files = cb::list_saved_loose(std::path::Path::new(s.ts_dir.trim()));
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Gespeicherte Loose Consists:"));
        if files.is_empty() {
            ui.label(RichText::new(texts::NO_SAVED_FILES).color(MUTED));
        }
        for (k, f) in files.iter().enumerate() {
            let n = f.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if ui.selectable_label(s.loose_pick == Some(k), n).clicked() {
                s.loose_pick = Some(k);
            }
        }
    });
    if let Some(f) = s.loose_pick.and_then(|k| files.get(k)) {
        ui.label(RichText::new(texts::LOOSE_NOTE.replace('\n', " ")).color(MUTED).size(12.0));
        if ui.button("Add Previously Saved Loose Consist").clicked() {
            let sp = PathBuf::from(s.scenario.trim());
            s.msg = match (ts_core::editor::open_document(&sp, serz, work), std::fs::read_to_string(f)) {
                (Ok(xml), Ok(block)) => match cb::add_loose_consist(&xml, &block) {
                    Some(out) => match ts_core::editor::save_document(&sp, &out, serz, work) {
                        Ok(()) => texts::LOOSE_INSERTED.to_string(),
                        Err(e) => e.to_string(),
                    },
                    None => tr("Datei enthält kein Consist."),
                },
                (Err(e), _) => e.to_string(),
                (_, Err(e)) => e.to_string(),
            };
        }
    }
}

fn providers_part(ui: &mut egui::Ui, s: &mut State, serz: &std::path::Path, work: &std::path::Path) {
    ui.label(RichText::new("Edit Providers / Untick Providers from Editor").strong());
    ui.horizontal(|ui| {
        ui.label(tr("Streckenordner:"));
        ui.text_edit_singleline(&mut s.route_dir);
    });
    let dir = PathBuf::from(s.route_dir.trim());
    ui.horizontal(|ui| {
        if ui.button("Show Providers").clicked() {
            s.msg = match ts_core::editor::open_document(&dir.join("RouteProperties.xml"), serz, work) {
                Ok(x) => {
                    s.ticked = pe::ticked(&x);
                    tf("{} angehakt.", &[&s.ticked.len()])
                }
                Err(e) => e.to_string(),
            };
        }
        if ui.button(tr("Benutzte Provider anhaken")).clicked() {
            s.msg = match ts_core::editor::open_document(&dir.join("RouteProperties.xml"), serz, work) {
                Ok(x) => {
                    let used = pe::used_by_route(&x);
                    match pe::tick_in_route(&dir, &used, serz, work) {
                        Ok(n) => tf("{} Provider/Product angehakt.", &[&n]),
                        Err(e) => e.to_string(),
                    }
                }
                Err(e) => e.to_string(),
            };
        }
        if ui.button("Untick Providers from Editor").clicked() {
            s.msg = match pe::untick_in_route(&dir, None, serz, work) {
                Ok(n) => tf("{} Einträge entfernt.", &[&n]),
                Err(e) => e.to_string(),
            };
        }
    });
    for (p, q) in &s.ticked {
        ui.label(format!("{p} / {q}"));
    }
}
