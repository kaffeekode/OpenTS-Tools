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
    saved: Vec<SavedConsist>,
    loaded: bool,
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

/// Returns whether the asset index is wanted but not built yet.
fn saved_part(ui: &mut egui::Ui, s: &mut State, rw: &std::path::Path, index: Option<&ts_core::AssetIndex>, serz: &std::path::Path, work: &std::path::Path) -> bool {
    ui.label(RichText::new(texts::SAVED_CONSISTS).strong());
    ui.horizontal(|ui| {
        if ui.button(tr("Laden")).clicked() {
            match cb::load_saved(rw, serz, work) {
                Ok(l) => {
                    s.msg = if l.is_empty() { texts::NO_SAVED.replace('\n', " ") } else { tf("{} gespeicherte Consists.", &[&l.len()]) };
                    s.saved = l;
                    s.loaded = true;
                    s.sel = None;
                    s.grid_sel.clear();
                }
                Err(e) => s.msg = e.to_string(),
            }
        }
        if ui.button(tr("Speichern")).clicked() {
            s.msg = match cb::write_saved(rw, &s.saved, serz, work) {
                Ok(()) => texts::WRITTEN.to_string(),
                Err(e) => format!("{} ({e})", texts::NOT_WRITTEN.replace('\n', " ")),
            };
        }
        ui.text_edit_singleline(&mut s.new_name);
        if ui.button(texts::ADD_NEW).clicked() && !s.new_name.trim().is_empty() {
            let mut rng = Rng::from_time();
            let c = SavedConsist { id: rng.next_id(), name: s.new_name.trim().to_string(), key: rng.guid(), entries: Vec::new() };
            s.saved.push(c);
            s.sel = Some(s.saved.len() - 1);
            s.grid_sel.clear();
            s.new_name.clear();
        }
    });
    if !s.loaded {
        return false;
    }
    egui::ScrollArea::vertical().id_salt("cb_saved").max_height(120.0).show(ui, |ui| {
        for i in 0..s.saved.len() {
            let label = tf("{} ({} Fahrzeuge)", &[&s.saved[i].name, &s.saved[i].entries.len()]);
            if ui.selectable_label(s.sel == Some(i), label).clicked() {
                s.sel = Some(i);
                s.grid_sel = vec![false; s.saved[i].entries.len()];
            }
        }
    });
    let Some(i) = s.sel.filter(|&i| i < s.saved.len()) else { return false };
    let mut need_index = false;
    s.grid_sel.resize(s.saved[i].entries.len(), false);
    ui.horizontal(|ui| {
        if ui.button(texts::DELETE).clicked() {
            let rows: Vec<usize> = (0..s.grid_sel.len()).filter(|&k| s.grid_sel[k]).collect();
            s.msg = match cb::delete_rows(&mut s.saved[i].entries, &rows) {
                Ok(()) => String::new(),
                Err(m) => m.to_string(),
            };
            s.grid_sel.clear();
        }
        if ui.button(texts::FLIP).clicked() {
            let rows: Vec<usize> = (0..s.grid_sel.len()).filter(|&k| s.grid_sel[k]).collect();
            cb::flip_rows(&mut s.saved[i].entries, &rows);
        }
        if ui.button(texts::RENAME).clicked() && !s.new_name.trim().is_empty() {
            s.saved[i].name = s.new_name.trim().to_string();
        }
        if ui.button(texts::CLEAR_GRID).clicked() {
            s.saved[i].entries.clear();
            s.grid_sel.clear();
        }
        if ui.button(tr("Consist löschen")).clicked() {
            s.saved.remove(i);
            s.sel = None;
            s.grid_sel.clear();
        }
        if ui.button(tr("Fehlende prüfen")).clicked() {
            match index {
                Some(index) => {
                    let m = cb::missing_entries(index, &s.saved[i].entries);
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
        let after = (0..s.grid_sel.len()).rev().find(|&k| s.grid_sel[k]).or(if s.saved[i].entries.is_empty() { None } else { Some(s.saved[i].entries.len() - 1) });
        if ui.button(texts::INSERT_AFTER).clicked() {
            s.msg = cb::insert_after(&mut s.saved[i].entries, after, &pick).err().map(str::to_string).unwrap_or_default();
            s.grid_sel.clear();
        }
        ui.add(egui::DragValue::new(&mut s.times).range(1..=200));
        if ui.button(texts::INSERT_MULTI).clicked() {
            let t = s.times;
            s.msg = cb::insert_multiple(&mut s.saved[i].entries, after, &pick, t).err().map(str::to_string).unwrap_or_default();
            s.grid_sel.clear();
        }
    });
    egui::ScrollArea::vertical().id_salt("cb_grid").max_height(220.0).show(ui, |ui| {
        for k in 0..s.saved[i].entries.len() {
            let label = bp_label(&s.saved[i].entries[k]);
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
        if ui.button(tf("{} (neues Consist)", &[&texts::GENERATE])).clicked() {
            // pool rows selected = wagons to draw from; the first selected engine (if any) is the loco
            let loco = s.pool_sel.iter().copied().find(|&k| s.pool[k].blueprint == "EngineBlueprint");
            s.gen_loco = loco;
            let wagons: Vec<StockRow> = s.pool_sel.iter().filter(|&&k| s.pool[k].blueprint != "EngineBlueprint").map(|&k| s.pool[k].clone()).collect();
            let wagons = if wagons.is_empty() { s.pool.iter().filter(|r| r.blueprint != "EngineBlueprint").cloned().collect() } else { wagons };
            let entries = cb::generate_consist(&wagons, loco.map(|k| &s.pool[k]), s.gen_count, s.gen_flip, s.gen_random, &mut Rng::from_time());
            let mut rng = Rng::from_time();
            let name = if s.new_name.trim().is_empty() { "Generated consist".to_string() } else { s.new_name.trim().to_string() };
            s.saved.push(SavedConsist { id: rng.next_id(), name, key: rng.guid(), entries });
            s.loaded = true;
            s.sel = Some(s.saved.len() - 1);
            s.grid_sel.clear();
            s.msg = tr("Consist erzeugt; unter Gespeicherte Consists prüfen und speichern.");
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
                    Ok(()) => texts::WRITTEN.to_string(),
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
