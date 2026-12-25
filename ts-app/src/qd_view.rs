//! Quick-Drive tools window on the "Rollmaterial" page: "Build QD Consists or Fragments",
//! "Check or Edit existing QD" (header fields + check) and "Batch Edit QD Scenarios"
//! (add routes to several QD consists). Logic: `ts_core::qd`.
//!
//! Layout and flow are our own and not verified in a real RailWorks run.
//! Vehicles are entered as `Provider\Product\path.xml` text or taken from a listed fragment/consist of
//! the open PreLoad folder, or picked from an index file (`index.csv`).
//! State lives in egui memory, so the page needs only one call: `self.qd_ui(ctx)`.

use super::*;
use crate::theme::*;
use crate::i18n::{tf, tr};
use ts_core::consists::Vehicle;
use ts_core::qd::{self, QdEdit, QdSpec};

#[derive(Clone, Default)]
struct QdState {
    open: bool,
    spec: QdSpecUi,
    frag_name: String,
    vehicles: Vec<Vehicle>,
    add: String,
    /// Selected files (index into `cons.files`) for check / edit / batch.
    sel: Vec<usize>,
    routes: Vec<(String, String, bool)>,
    routes_loaded: bool,
    log: Vec<String>,
    /// Build with the routes ticked below.
    use_routes: bool,
    /// Armed bulk action waiting for the second click: 1 = remove routes, 2 = set driven loco.
    arm: u8,
    drv: String,
    save_as: String,
    index_path: String,
    index_filter: String,
    index: std::sync::Arc<Vec<ts_core::stock_index::StockRow>>,
    grid: crate::qd_grid_view::QdGrid,
}

#[derive(Clone)]
struct QdSpecUi {
    spec: QdSpec,
    era_start: String,
    era_end: String,
}

impl Default for QdSpecUi {
    fn default() -> Self {
        QdSpecUi { spec: QdSpec::default(), era_start: "1830".into(), era_end: "2050".into() }
    }
}

impl App {
    /// Draws the "QD-Werkzeuge" button and window. Call once per frame on the consists page.
    pub(crate) fn qd_ui(&mut self, ctx: &egui::Context) {
        let id = egui::Id::unique("qd_state");
        let mut st: QdState = ctx.data_mut(|d| d.get_temp(id)).unwrap_or_default();
        egui::Area::new(egui::Id::unique("qd_button"))
            .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -40.0])
            .show(ctx, |ui| {
                if ui.button(tr("QD-Werkzeuge")).clicked() {
                    st.open = !st.open;
                }
            });
        if st.open {
            let mut open = true;
            egui::Window::new(tr("Quick Drive: Consists und Fragmente")).id(egui::Id::unique("qd_window")).open(&mut open).default_width(560.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| self.qd_body(ui, &mut st));
            });
            st.open = open;
        }
        ctx.data_mut(|d| d.insert_temp(id, st));
    }

    fn qd_body(&mut self, ui: &mut egui::Ui, st: &mut QdState) {
        let root = PathBuf::from(self.railworks.trim());
        let serz = root.join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-qd");
        self.qd_grid_ui(ui, &mut st.grid);
        let Some(folder) = self.cons.selected.clone() else {
            ui.label(tr("Wähle links einen PreLoad-Ordner (dort werden Dateien angelegt)."));
            return;
        };
        ui.label(RichText::new(folder.display().to_string()).monospace().size(11.5).color(MUTED));

        titled_card(ui, &tr("Neues QD-Consist / Fragment"), &tr("Fahrzeuge unten sammeln, dann bauen."), |ui| {
            let s = &mut st.spec;
            ui.horizontal(|ui| {
                ui.label(tr("Dateiname (eindeutig)"));
                ui.text_edit_singleline(&mut s.spec.file_name);
            });
            ui.horizontal(|ui| {
                ui.label(tr("Lok-Name"));
                ui.text_edit_singleline(&mut s.spec.loco_name);
            });
            ui.horizontal(|ui| {
                ui.label(tr("Anzeigename"));
                ui.text_edit_singleline(&mut s.spec.display_name);
            });
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("qd_engine").selected_text(s.spec.engine_type.clone()).show_ui(ui, |ui| {
                    for t in qd::ENGINE_TYPES {
                        ui.selectable_value(&mut s.spec.engine_type, t.to_string(), t);
                    }
                });
                egui::ComboBox::from_id_salt("qd_ctype").selected_text(s.spec.consist_type.clone()).show_ui(ui, |ui| {
                    for t in qd::CONSIST_TYPES {
                        ui.selectable_value(&mut s.spec.consist_type, t.to_string(), t);
                    }
                });
                ui.label(tr("Ära"));
                ui.add(egui::TextEdit::singleline(&mut s.era_start).desired_width(44.0));
                ui.label("-");
                ui.add(egui::TextEdit::singleline(&mut s.era_end).desired_width(44.0));
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut s.spec.drivable, &tr("fahrbar"));
                ui.checkbox(&mut s.spec.pantograph, &tr("Stromabnehmer"));
                ui.checkbox(&mut s.spec.third_rail, &tr("3. Schiene"));
                ui.checkbox(&mut s.spec.fourth_rail, &tr("4. Schiene"));
            });
            ui.separator();
            let mut remove = None;
            for (i, v) in st.vehicles.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("x").clicked() {
                        remove = Some(i);
                    }
                    ui.checkbox(&mut v.flipped, &tr("gedreht"));
                    ui.monospace(v.blueprint.path());
                });
            }
            if let Some(i) = remove {
                st.vehicles.remove(i);
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut st.add).hint_text(tr(r"Provider\Product\Pfad\Fahrzeug.xml")).desired_width(330.0));
                crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Vehicle, true, &mut st.add);
                if ui.button(tr("Hinzufügen")).clicked() {
                    if let Some(b) = parse_blueprint_path(&st.add) {
                        st.vehicles.push(Vehicle { blueprint: b, flipped: false });
                        st.add.clear();
                    }
                }
                if ui.button(tr("Leeren")).clicked() {
                    st.vehicles.clear();
                }
            });
            egui::CollapsingHeader::new(tr("Aus Index-Datei wählen")).id_salt("qd_index").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("Index-Datei:"));
                    ui.add(egui::TextEdit::singleline(&mut st.index_path).desired_width(260.0));
                    crate::pick::file(ui, &mut st.index_path, &["csv"]);
                    if ui.button(tr("Laden")).clicked() {
                        let line = match ts_core::consist_build::resolve_index(std::path::Path::new(st.index_path.trim())) {
                            Ok(p) => match ts_core::consist_build::load_index(&p) {
                                Ok(rows) => {
                                    let n = rows.len();
                                    st.index = std::sync::Arc::new(rows);
                                    tf("{} Fahrzeuge aus {} gelesen.", &[&n, &p.display()])
                                }
                                Err(e) => e.to_string(),
                            },
                            Err(m) => m.replace('\n', " "),
                        };
                        st.log.push(line);
                    }
                });
                if st.index.is_empty() {
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(tr("Filter:"));
                    ui.text_edit_singleline(&mut st.index_filter);
                });
                let f = st.index_filter.to_lowercase();
                let rows = st.index.clone();
                let shown: Vec<_> = rows.iter().filter(|r| f.is_empty() || format!("{} {} {}", r.provider, r.name, r.category).to_lowercase().contains(&f)).collect();
                let height = ui.text_style_height(&egui::TextStyle::Body);
                egui::ScrollArea::vertical().id_salt("qd_index_rows").max_height(160.0).show_rows(ui, height, shown.len(), |ui, range| {
                    for r in &shown[range] {
                        if ui.selectable_label(false, format!("{} - {} [{}]", r.provider, r.name, r.category)).on_hover_text(tr("Klick: unten an den Consist anhängen")).clicked() {
                            st.vehicles.push(Vehicle { blueprint: ts_core::consist_build::row_blueprint(r), flipped: false });
                        }
                    }
                });
            });
            // Fragments / consists of this folder as building blocks.
            egui::ComboBox::from_id_salt("qd_frag").selected_text(tr("Fragment/Consist einfügen …")).show_ui(ui, |ui| {
                for c in &self.cons.files {
                    let label = format!("{} ({})", c.consist.name, c.consist.vehicles.len());
                    if ui.selectable_label(false, label).clicked() {
                        st.vehicles.extend(c.consist.vehicles.iter().cloned());
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut st.use_routes, tr("Gewählte Strecken eintragen")).on_hover_text(tr("Trägt die unten angehakten Strecken beim Bauen in ValidBuildAndDriveRoutes ein."));
                if theme::primary_button(ui, &tr("QD-Consist bauen")).clicked() {
                    s.spec.era_start = s.era_start.trim().parse().unwrap_or(0);
                    s.spec.era_end = s.era_end.trim().parse().unwrap_or(0);
                    s.spec.vehicles = st.vehicles.clone();
                    let picked: Vec<String> = st.routes.iter().filter(|r| r.2).map(|r| r.0.clone()).collect();
                    s.spec.routes = if st.use_routes && !picked.is_empty() {
                        qd::route_guids(&root.join("Content").join("Routes"), &picked, &serz, &work).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let r = qd::build_consist_file(&folder, &serz, &work, &s.spec);
                    st.log.push(match r {
                        Ok(p) => tf("Angelegt: {}", &[&p.display()]),
                        Err(e) => tf("Consist nicht gebaut: {}", &[&e]),
                    });
                    self.consists_changed();
                }
                ui.add(egui::TextEdit::singleline(&mut st.frag_name).hint_text(tr("z. B. Scotsman Fragment")).desired_width(180.0));
                if ui.button(tr("QD-Fragment bauen")).clicked() {
                    let r = qd::build_fragment_file(&folder, &serz, &work, &st.frag_name, &st.vehicles);
                    st.log.push(match r {
                        Ok(p) => tf("Angelegt: {}", &[&p.display()]),
                        Err(e) => tf("Fragment nicht gebaut: {}", &[&e]),
                    });
                    self.consists_changed();
                }
            });
        });

        titled_card(ui, &tr("Prüfen / Stapel-Bearbeitung"), &tr("Dateien des Ordners wählen."), |ui| {
            for (i, c) in self.cons.files.iter().enumerate() {
                let mut on = st.sel.contains(&i);
                let name = c.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                if ui.checkbox(&mut on, format!("{name}  ({})", c.consist.name)).changed() {
                    if on {
                        st.sel.push(i);
                    } else {
                        st.sel.retain(|x| *x != i);
                    }
                }
            }
            ui.horizontal(|ui| {
                if ui.button(tr("Alle Consists")).clicked() {
                    st.sel = (0..self.cons.files.len()).filter(|i| self.cons.files[*i].consist.kind == ConsistKind::Consist).collect();
                }
                if ui.button(tr("Auswahl prüfen")).clicked() {
                    for i in st.sel.clone() {
                        let Some(c) = self.cons.files.get(i) else { continue };
                        match qd::read_qd(&c.path, &serz, &work) {
                            Ok(x) => {
                                let p = qd::check_qd(&x);
                                if p.is_empty() {
                                    st.log.push(tf("{}: in Ordnung", &[&c.path.display()]));
                                }
                                st.log.extend(p.into_iter().map(|m| format!("{}: {m}", c.path.display())));
                            }
                            Err(e) => st.log.push(format!("{}: {e}", c.path.display())),
                        }
                    }
                }
                if ui.button(tr("Alle fahrbar setzen")).clicked() {
                    for i in st.sel.clone() {
                        let Some(c) = self.cons.files.get(i) else { continue };
                        let r = qd::save_qd_edit(&c.path, &serz, &work, &QdEdit { drivable: Some(true), ..Default::default() });
                        st.log.push(match r {
                            Ok(()) => tf("{}: fahrbar", &[&c.path.display()]),
                            Err(e) => format!("{}: {e}", c.path.display()),
                        });
                    }
                    self.consists_changed();
                }
            });
            if ui.button(tr("QD-Liste (CSV + xlsx) schreiben")).on_hover_text(tr("List QD consists: Tabelle aller QD-Dateien des Ordners (Spalten eigene Wahl, ungeprüft); Ausgabe im Temp-Ordner ts-tools-qd")).clicked() {
                match ts_core::qd_batch::list_folder(&folder, &serz, &work, None) {
                    Ok(rows) => {
                        let _ = std::fs::create_dir_all(&work);
                        let csv = work.join("QD_List.csv");
                        let r1 = ts_core::qd_batch::save_report(&csv, &rows);
                        let r2 = ts_core::qd_batch::save_report(&work.join("QD_List.xlsx"), &rows);
                        st.log.push(match r1.and(r2) {
                            Ok(()) => tf("{} Zeilen -> {} (+ .xlsx)", &[&rows.len(), &csv.display()]),
                            Err(e) => e.to_string(),
                        });
                    }
                    Err(e) => st.log.push(e.to_string()),
                }
            }
            ui.separator();
            ui.label(tr("Strecken zu den gewählten Consists hinzufügen (ValidBuildAndDriveRoutes):"));
            if !st.routes_loaded {
                st.routes = list_routes(&root)
                    .into_iter()
                    .map(|r| {
                        let n = r.display_name("English").to_string();
                        (r.folder, n, false)
                    })
                    .collect();
                st.routes_loaded = true;
            }
            egui::ScrollArea::vertical().id_salt("qd_routes").max_height(140.0).show(ui, |ui| {
                for (_, name, on) in st.routes.iter_mut() {
                    ui.checkbox(on, name.as_str());
                }
            });
            if ui.button(tr("Zu gewählten Consists hinzufügen")).clicked() {
                let folders: Vec<String> = st.routes.iter().filter(|r| r.2).map(|r| r.0.clone()).collect();
                let files: Vec<PathBuf> = st.sel.iter().filter_map(|i| self.cons.files.get(*i)).map(|c| c.path.clone()).collect();
                match qd::add_routes_to_files(&root.join("Content").join("Routes"), &folders, &files, &serz, &work) {
                    Ok(res) => {
                        for r in res {
                            st.log.push(match r.error {
                                Some(e) => format!("{}: {e}", r.file.display()),
                                None => tf("{}: {} Strecke(n) hinzugefügt", &[&r.file.display(), &r.added]),
                            });
                        }
                    }
                    Err(e) => st.log.push(e.to_string()),
                }
            }
            let files: Vec<PathBuf> = st.sel.iter().filter_map(|i| self.cons.files.get(*i)).map(|c| c.path.clone()).collect();
            let folders: Vec<String> = st.routes.iter().filter(|r| r.2).map(|r| r.0.clone()).collect();
            let routes_dir = root.join("Content").join("Routes");
            ui.horizontal(|ui| {
                let can = !files.is_empty() && !folders.is_empty();
                if st.arm == 1 {
                    if theme::danger_button(ui, &tf("Ja, {} Strecken aus {} Dateien entfernen", &[&folders.len(), &files.len()])).clicked() {
                        st.arm = 0;
                        match qd::remove_routes_from_files(&routes_dir, &folders, &files, &serz, &work) {
                            Ok(res) => {
                                for r in res {
                                    st.log.push(match r.error {
                                        Some(e) => format!("{}: {e}", r.file.display()),
                                        None => tf("{}: {} Strecke(n) entfernt (nummerierte Sicherung)", &[&r.file.display(), &r.added]),
                                    });
                                }
                            }
                            Err(e) => st.log.push(e.to_string()),
                        }
                        self.consists_changed();
                    }
                    if ui.button(tr("Abbrechen")).clicked() {
                        st.arm = 0;
                    }
                } else if ui.add_enabled(can, egui::Button::new(tr("Von gewählten Consists entfernen …"))).clicked() {
                    st.arm = 1;
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Gefahrene Lok (Eintrag Nr., ab 0)"));
                ui.add(egui::TextEdit::singleline(&mut st.drv).desired_width(36.0));
                let idx = st.drv.trim().parse::<u32>().ok();
                if st.arm == 2 {
                    if theme::danger_button(ui, &tf("Ja, in {} Dateien setzen", &[&files.len()])).clicked() {
                        st.arm = 0;
                        if let Some(i) = idx {
                            for r in qd::set_driving_engine(&files, i, &serz, &work) {
                                st.log.push(match r.error {
                                    Some(e) => format!("{}: {e}", r.file.display()),
                                    None => tf("{}: gefahrene Lok gesetzt", &[&r.file.display()]),
                                });
                            }
                            self.consists_changed();
                        }
                    }
                    if ui.button(tr("Abbrechen")).clicked() {
                        st.arm = 0;
                    }
                } else if ui.add_enabled(idx.is_some() && !files.is_empty(), egui::Button::new(tr("Setzen …"))).clicked() {
                    st.arm = 2;
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut st.save_as).hint_text(tr("Neuer Dateiname")).desired_width(200.0));
                if ui.add_enabled(files.len() == 1 && !st.save_as.trim().is_empty(), egui::Button::new(tr("Speichern unter"))).on_hover_text(tr("Kopiert die gewählte Datei unter einem neuen Namen in denselben Ordner.")).clicked() {
                    st.log.push(match qd::save_qd_as(&files[0], st.save_as.trim(), &serz, &work) {
                        Ok(p) => tf("Angelegt: {}", &[&p.display()]),
                        Err(e) => e.to_string(),
                    });
                    self.consists_changed();
                }
            });
        });

        for l in st.log.iter().rev().take(12) {
            ui.label(RichText::new(l).size(12.0).color(MUTED));
        }
    }
}
