//! Editor page: text editing of RailWorks files plus the file converters (textures, dcsv, markers).

use super::*;
use crate::theme::{self, *};
use eframe::egui::Margin;
use crate::i18n::{tf, tr};

fn field(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(width).margin(Margin::symmetric(8, 6)))
}

/// The id of the big text field (known from outside to move its selection).
fn editor_text_id() -> egui::Id {
    egui::Id::unique("editor_text_field")
}

/// What the editor does once the question "Ungespeicherte Änderungen" is answered.
pub(crate) enum EdNext {
    /// Open this file in the editor (`from_list`: it was chosen in the asset list).
    Open { path: PathBuf, from_list: bool },
    /// Close the program window.
    Close,
}

/// Answer of the dialog "Ungespeicherte Änderungen".
pub(crate) enum EdAnswer {
    Save,
    Discard,
    Cancel,
}

/// Whether leaving the current text needs the question: only while it has unsaved changes.
pub(crate) fn needs_question(dirty: bool, text: &str) -> bool {
    dirty && !text.is_empty()
}

impl App {
    /// Opens `path` in the editor; with unsaved changes in the editor it asks first.
    pub(crate) fn ed_open(&mut self, path: PathBuf, from_list: bool) {
        if needs_question(self.ed.dirty, &self.ed.text) {
            self.ed.ask = Some(EdNext::Open { path, from_list });
        } else {
            self.ed_open_now(path, from_list);
        }
    }

    fn ed_open_now(&mut self, path: PathBuf, from_list: bool) {
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-editor");
        match open_document(&path, &serz, &work) {
            Ok(text) => {
                self.ed.message = if from_list {
                    tf("{} Zeichen geladen (aus der Asset-Liste)", &[&text.chars().count()])
                } else {
                    tf("{} Zeichen geladen", &[&text.chars().count()])
                };
                self.ed.text = text;
                self.ed.phys_edit.clear();
                self.ed.num_edit.clear();
                self.ed.dirty = false;
                if from_list {
                    self.ed.path = path.display().to_string();
                    self.tab = Tab::Editor;
                }
                self.ed.loaded_path = path.display().to_string();
            }
            Err(e) if from_list => self.status = tf("Fehler: {}", &[&e]),
            Err(e) => self.ed.message = tf("Fehler: {}", &[&e]),
        }
    }

    /// Once per frame: holds back a window close while the editor has unsaved changes and shows the question.
    pub(crate) fn editor_guard(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if needs_question(self.ed.dirty, &self.ed.text) && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ed.ask = Some(EdNext::Close);
        }
        if self.ed.ask.is_none() {
            return;
        }
        let file = if self.ed.loaded_path.is_empty() { self.ed.path.clone() } else { self.ed.loaded_path.clone() };
        let name = std::path::Path::new(&file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(file.clone());
        let answer = ed_ask_dialog(&ctx, &name);
        let Some(answer) = answer else { return };
        let next = self.ed.ask.take();
        match answer {
            EdAnswer::Cancel => return,
            EdAnswer::Save => {
                let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
                let work = std::env::temp_dir().join("ts-tools-editor");
                match save_document_numbered(std::path::Path::new(&file), &self.ed.text, &serz, &work) {
                    Ok(()) => {
                        self.ed.dirty = false;
                        self.ed.message = tr("Gespeichert (nummerierte Sicherung angelegt)");
                    }
                    Err(e) => {
                        self.ed.message = tf("Fehler: {}", &[&e]);
                        return;
                    }
                }
            }
            EdAnswer::Discard => self.ed.dirty = false,
        }
        match next {
            Some(EdNext::Open { path, from_list }) => self.ed_open_now(path, from_list),
            Some(EdNext::Close) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            None => {}
        }
    }

    pub(crate) fn editor_ui(&mut self, ui: &mut egui::Ui) {
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-editor");
        let out_dir = PathBuf::from(self.out_dir.trim());
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Editor")).size(26.0).strong());
                    if self.ed.dirty {
                        theme::chip(ui, &tr("● Ungespeicherte Änderungen"), WARN);
                    } else if !self.ed.text.is_empty() {
                        theme::chip(ui, &tr("Gespeichert"), OK);
                    }
                });
                if !self.ed.message.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&self.ed.message).color(MUTED).size(13.0)).wrap());
                }
                ui.add_space(6.0);

                theme::card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let w = (ui.available_width() - 200.0).max(200.0);
                        field(ui, &mut self.ed.path, &tr(r"Datei: .xml, .proxyxml, .bin, .GeoPcDx oder .XSec (z. B. C:\...\Scenario.bin)"), w);
                        // a chosen file is opened right away
                        if ui.button(tr("Wählen …")).clicked() {
                            if let Some(p) = crate::pick::ask_file(&self.ed.path, &["xml", "proxyxml", "bin", "GeoPcDx", "XSec"]) {
                                self.ed.path = p;
                                self.ed_open(PathBuf::from(self.ed.path.trim()), false);
                            }
                        }
                        if ui.button(tr("Öffnen")).clicked() {
                            let path = PathBuf::from(self.ed.path.trim());
                            self.ed_open(path, false);
                        }
                        ui.end_row();
                        if ui.button(&tr("Als „_Dead“ kopieren")).on_hover_text(&tr("Schreibt <Name>_Dead.bin neben die geöffnete Fahrzeug-.bin (die Quelldatei bleibt unverändert), hängt _Dead an Name und Anzeigenamen (EN/FR/IT/DE/ES) und entfernt den Block <Children> (Lichter usw.).")).clicked() {
                            let src = PathBuf::from(self.ed.path.trim());
                            self.ed.message = match ts_core::dead::make_dead_file(&src, &serz, &work) {
                                Ok(t) => tf("Geschrieben: {} (der Provider „Kuju“ muss angehakt sein).", &[&t.display()]),
                                Err(e) => tf("Fehler: {}", &[&e]),
                            };
                        }
                        if ui.button(tr("WheelSlip (Dampflok, Powered=eFalse)")).on_hover_text(tr("Ergänzt WheelSlip in der geöffneten .bin (einmaliges .bak daneben).")).clicked() {
                            let src = PathBuf::from(self.ed.path.trim());
                            self.ed.message = match ts_core::slip::slip_file(&src, &serz, &work) {
                                Ok(()) => tf("{} in {} ergänzt (nach Vorlagen gebaut, nicht gegen einen echten RailWorks-Lauf geprüft; .bak angelegt)", &[&"WheelSlip", &src.display()]),
                                Err(e) => tf("{}: Fehler: {}", &[&"WheelSlip", &e]),
                            };
                        }
                        ui.add(egui::TextEdit::singleline(&mut self.clone_name).hint_text(tr("Neuer Name")).desired_width(120.0));
                        if ui.button(&tr("Asset klonen")).on_hover_text(&tr("Kopiert den Ordner der geöffneten .bin in einen Geschwisterordner mit dem neuen Namen und setzt den Namen in der Kopie. Das Quellasset bleibt unverändert. Nicht gegen einen echten RailWorks-Lauf geprüft.")).clicked() {
                            let src = PathBuf::from(self.ed.path.trim());
                            let nn = self.clone_name.trim().to_string();
                            self.ed.message = if nn.is_empty() { tr("Bitte einen neuen Namen eintragen.") } else {
                                match ts_core::clone::clone_rolling_stock_file(&src, &nn, &nn, &nn, &serz, &work, None) {
                                    Ok(p) => tf("Geklont nach {}", &[&p.display()]),
                                    Err(e) => tf("Klonen fehlgeschlagen: {}", &[&e]),
                                }
                            };
                        }
                        if ui.button(&tr("Bild ansehen")).on_hover_text(&tr(".TgPcDx, .dds, .tga oder .png als Bild anzeigen")).clicked() {
                            let path = PathBuf::from(self.ed.path.trim());
                            let ctx = ui.ctx().clone();
                            self.open_image(&ctx, &path, &serz, &work);
                        }
                        if ui.add_enabled(self.ed.dirty, egui::Button::new(tr("Speichern"))).on_hover_text(&tr("Legt eine nummerierte Sicherung an (.bak, .bak1 ..) und speichert dann die Datei.")).clicked() {
                            match save_document_numbered(std::path::Path::new(self.ed.path.trim()), &self.ed.text, &serz, &work) {
                                Ok(()) => {
                                    self.ed.dirty = false;
                                    self.ed.message = tr("Gespeichert (nummerierte Sicherung angelegt)");
                                }
                                Err(e) => self.ed.message = tf("Fehler: {}", &[&e]),
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 150.0).max(200.0);
                        field(ui, &mut self.save_as, &tr("Speichern unter: neuer Dateiname (.xml, .bin …)"), w);
                        let ok = !self.ed.text.is_empty() && !self.save_as.trim().is_empty();
                        if ui.add_enabled(ok, egui::Button::new(tr("Speichern unter"))).clicked() {
                            let target = PathBuf::from(self.save_as.trim());
                            match save_document_numbered(&target, &self.ed.text, &serz, &work) {
                                Ok(()) => {
                                    self.ed.path = target.display().to_string();
                                    self.ed.loaded_path = self.ed.path.clone();
                                    self.ed.dirty = false;
                                    self.ed.message = tf("Gespeichert als {}", &[&target.display()]);
                                }
                                Err(e) => self.ed.message = tf("Fehler: {}", &[&e]),
                            }
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let find_field = field(ui, &mut self.ed.find, &tr("Suchen"), 220.0);
                        let mut next = ui.button(&tr("Weiter suchen")).on_hover_text(&tr("Springt zum nächsten Treffer ab der Cursorposition (F3, oder Enter im Suchfeld).")).clicked();
                        next |= find_field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        next |= ui.input(|i| i.key_pressed(egui::Key::F3));
                        field(ui, &mut self.ed.replace, &tr("Ersetzen durch"), 220.0);
                        ui.checkbox(&mut self.ed.match_case, &tr("Groß/klein"));
                        ui.checkbox(&mut self.ed.whole_word, &tr("Ganze Wörter"));
                        ui.checkbox(&mut self.ed.tree_on, tr("Baum")).on_hover_text(tr("Zeigt die XML-Elemente als Baum (nur lesen); ein Klick springt zur Stelle im Text."));
                        if next && !self.ed.text.is_empty() {
                            let from = egui::TextEdit::load_state(ui.ctx(), editor_text_id())
                                .and_then(|s| s.cursor.char_range())
                                .map(|r| r.primary.index.0.max(r.secondary.index.0))
                                .unwrap_or(0);
                            match ts_core::editor::find_next(&self.ed.text, &self.ed.find, from, self.ed.match_case, self.ed.whole_word) {
                                Some(range) => self.ed.select = Some(range),
                                None => self.ed.message = tr("Nicht gefunden."),
                            }
                        }
                        if ui.button(&tr("Alle ersetzen")).clicked() {
                            let (text, n) = ts_core::editor::replace_all_opts(&self.ed.text, &self.ed.find, &self.ed.replace, self.ed.match_case, self.ed.whole_word);
                            if n > 0 {
                                self.ed.text = text; self.ed.phys_edit.clear(); self.ed.num_edit.clear();
                                self.ed.dirty = true;
                            }
                            self.ed.message = tf("{} Ersetzungen", &[&n]);
                        }
                        if ui.button(&tr("Im Ordner suchen")).clicked() {
                            let dir = std::path::Path::new(self.ed.path.trim()).parent().map(|p| p.to_path_buf()).unwrap_or_default();
                            self.ed.folder_hits = find_in_files(&dir, &self.ed.find, 500);
                            self.ed.message = tf("{} Treffer in {}", &[&self.ed.folder_hits.len(), &dir.display()]);
                        }
                        if ui.button(&tr("In Dateien ersetzen")).on_hover_text(&tr("Öffnet „Suchen und Ersetzen“ unter Werkzeuge mit diesem Ordner und Suchtext.")).clicked() {
                            let dir = std::path::Path::new(self.ed.path.trim()).parent().map(|p| p.display().to_string()).unwrap_or_default();
                            self.mr.folder = dir;
                            self.mr.find = self.ed.find.clone();
                            self.tab = Tab::Tools;
                        }
                    });
                });

                if self.ed.text.contains("<cEngineBlueprint") || self.ed.text.contains("<cWagonBlueprint") {
                    let rows = ts_core::editor::vehicle_physics(&self.ed.text);
                    if !rows.is_empty() {
                        ui.add_space(8.0);
                        theme::card(ui, |ui| {
                            ui.label(RichText::new(tr("Fahrzeugwerte (Rohwerte ohne Einheit; Änderung wirkt auf den Text, danach speichern)")).strong());
                            let mut apply: Option<(String, String)> = None;
                            egui::Grid::new("phys_grid").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
                                for (k, v) in &rows {
                                    ui.label(RichText::new(k).color(ACCENT));
                                    let buf = self.ed.phys_edit.entry(k.clone()).or_insert_with(|| v.clone());
                                    ui.add_sized([200.0, 26.0], egui::TextEdit::singleline(buf));
                                    if buf.trim() != v && ui.small_button(&tr("Setzen")).clicked() {
                                        apply = Some((k.clone(), buf.clone()));
                                    }
                                    ui.end_row();
                                }
                            });
                            if let Some((k, v)) = apply {
                                match ts_core::editor::set_physics_value(&self.ed.text, &k, &v) {
                                    Some(t) => {
                                        self.ed.text = t;
                                        self.ed.dirty = true;
                                        self.ed.message = tf("{} auf {} gesetzt (noch nicht gespeichert).", &[&k, &v]);
                                    }
                                    None => self.ed.message = tf("{}: Wert nicht übernommen (keine Zahl oder Eintrag fehlt).", &[&k]),
                                }
                                self.ed.phys_edit.clear(); self.ed.num_edit.clear();
                            }
                        });
                    }
                }
                if self.ed.text.contains("<cEngineBlueprint") || self.ed.text.contains("<cWagonBlueprint") || self.ed.text.contains("<cEngineSimBlueprint") {
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new(RichText::new(tr("Alle Zahlenwerte des Blueprints")).strong()).id_salt("all_numeric_values").default_open(false).show(ui, |ui| {
                        ui.label(RichText::new(tr("Alle Zahlenfelder (sFloat32/sInt32) in Dateireihenfolge, Rohwerte ohne Einheit.")).color(MUTED).size(12.5));
                        field(ui, &mut self.ed.num_filter, &tr("Filter (Name)"), 240.0);
                        let fields = ts_core::editor::numeric_fields(&self.ed.text);
                        let f = self.ed.num_filter.trim().to_lowercase();
                        let mut apply: Option<(usize, String)> = None;
                        egui::ScrollArea::vertical().max_height(320.0).id_salt("num_fields").show(ui, |ui| {
                            egui::Grid::new("num_grid").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                                for nf in fields.iter().filter(|n| f.is_empty() || n.label.to_lowercase().contains(&f)).take(400) {
                                    ui.label(RichText::new(&nf.label).color(ACCENT));
                                    let buf = self.ed.num_edit.entry(nf.at).or_insert_with(|| nf.value.clone());
                                    ui.add_sized([160.0, 24.0], egui::TextEdit::singleline(buf));
                                    if buf.trim() != nf.value && ui.small_button(&tr("Setzen")).clicked() {
                                        apply = Some((nf.at, buf.clone()));
                                    }
                                    ui.end_row();
                                }
                            });
                        });
                        if let Some((at, v)) = apply {
                            match ts_core::editor::set_numeric_at(&self.ed.text, at, &v) {
                                Some(t) => {
                                    self.ed.text = t;
                                    self.ed.dirty = true;
                                    self.ed.message = tf("Wert auf {} gesetzt (noch nicht gespeichert).", &[&v]);
                                }
                                None => self.ed.message = tr("Wert nicht übernommen (keine Zahl)."),
                            }
                            self.ed.num_edit.clear();
                        }
                    });
                }
                self.preview_card(ui);
                if self.ed.text.contains("<cEngineBlueprint") || self.ed.text.contains("<cEngineSimBlueprint") { self.physics_section(ui, &serz, &work); }
                if self.ed.text.contains("<cEngineSimBlueprint") { self.graphs_section(ui, &serz, &work); }
                ui.add_space(8.0);
                egui::CollapsingHeader::new(RichText::new(tr("Dateien umwandeln")).strong()).id_salt("convert_files").default_open(false).show(ui, |ui| {
                    ui.label(RichText::new(tf("Quelle ist die Datei oben, Ziel der Ausgabeordner ({})", &[&self.out_dir])).color(MUTED).size(12.5));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(tr("Textur")).strong());
                        field(ui, &mut self.ed.dds_path, &tr("DDS-Datei für .dds → .TgPcDx"), 300.0);
                        crate::pick::file(ui, &mut self.ed.dds_path, &["dds"]);
                        if ui.button(".TgPcDx → .dds").clicked() {
                            let src = PathBuf::from(self.ed.path.trim());
                            let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                            let dest = out_dir.join(format!("{stem}.dds"));
                            self.ed.message = match std::fs::create_dir_all(&out_dir)
                                .map_err(|e| e.to_string())
                                .and_then(|_| tgpcdx_to_dds(&src, &dest, &serz, &work).map_err(|e| e.to_string()))
                            {
                                Ok(n) => tf("{} Mips → {}", &[&n, &dest.display()]),
                                Err(e) => tf("Fehler: {}", &[&e]),
                            };
                        }
                        if ui.button(".dds → .TgPcDx").on_hover_text(&tr("Vorlage: die .TgPcDx oben (Name und Format bleiben).")).clicked() {
                            let dds = PathBuf::from(self.ed.dds_path.trim());
                            let template = PathBuf::from(self.ed.path.trim());
                            let stem = dds.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                            let dest = out_dir.join(format!("{stem}.TgPcDx"));
                            self.ed.message = match std::fs::create_dir_all(&out_dir)
                                .map_err(|e| e.to_string())
                                .and_then(|_| dds_to_tgpcdx(&dds, &template, &dest, &serz, &work).map_err(|e| e.to_string()))
                            {
                                Ok(n) => tf("{} Mips → {}", &[&n, &dest.display()]),
                                Err(e) => tf("Fehler: {}", &[&e]),
                            };
                        }
                    });
                    let target = ts_core::image_apps::external_target(&self.ed.path, &out_dir);
                    ui.horizontal_wrapped(|ui| {
                        for (which, label) in [(ts_core::image_apps::Which::Viewer, tr("Im Betrachter öffnen")), (ts_core::image_apps::Which::Editor, tr("Im Bildprogramm öffnen"))] {
                            let program = self.imgui.apps.program(which).to_string();
                            let block = ts_core::image_apps::check(&program, &target).err();
                            let mut resp = ui.add_enabled(block.is_none(), egui::Button::new(label));
                            resp = match block {
                                Some(b) => resp.on_disabled_hover_text(crate::image_viewer::block_text(b, &target)),
                                None => resp.on_hover_text(target.display().to_string()),
                            };
                            if resp.clicked() {
                                self.ed.message = match ts_core::image_apps::launch(&program, &target) {
                                    Ok(()) => tf("Geöffnet: {}", &[&target.display()]),
                                    Err(e) => tf("Fehler: {}", &[&e]),
                                };
                            }
                        }
                    });
                    let src = PathBuf::from(self.ed.path.trim());
                    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("DCSV").strong());
                        if ui.button(".dcsv → .csv").clicked() {
                            let dest = out_dir.join(format!("{stem}.csv"));
                            let result = read_dcsv_file(&src, &serz, &work.join("dcsv")).and_then(|rows| {
                                std::fs::create_dir_all(&out_dir)?;
                                std::fs::write(&dest, format!("\u{feff}{}", rows_to_csv(&rows)))?;
                                Ok(rows.len())
                            });
                            self.ed.message = match result {
                                Ok(n) => tf("{} Zeilen → {}", &[&n, &dest.display()]),
                                Err(e) => tf("Fehler: {}", &[&e]),
                            };
                        }
                        if ui.button(".csv → .dcsv").on_hover_text(&tr("Spalten X,Y,Name")).clicked() {
                            let dest = out_dir.join(format!("{stem}.dcsv"));
                            let result = std::fs::read(&src).map_err(ts_core::Error::from).and_then(|b| {
                                let rows = parse_csv(&String::from_utf8_lossy(&b))?;
                                std::fs::create_dir_all(&out_dir)?;
                                std::fs::write(&dest, rows_to_dcsv(&rows))?;
                                Ok(rows.len())
                            });
                            self.ed.message = match result {
                                Ok(n) => tf("{} Zeilen → {}", &[&n, &dest.display()]),
                                Err(e) => tf("Fehler: {}", &[&e]),
                            };
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(tr("Marker (.kml .gpx .wpt .csv)")).strong());
                        if ui.button("→ .dcsv").on_hover_text(&tr("X = Länge, Y = Breite")).clicked() {
                            let dest = out_dir.join(format!("{stem}.dcsv"));
                            let result = read_markers(&src).and_then(|rows| {
                                std::fs::create_dir_all(&out_dir)?;
                                std::fs::write(&dest, rows_to_dcsv(&rows))?;
                                Ok(rows.len())
                            });
                            self.ed.message = match result {
                                Ok(n) => tf("{} Marker → {}", &[&n, &dest.display()]),
                                Err(e) => tf("Fehler: {}", &[&e]),
                            };
                        }
                        if ui.button(tr("Marker-Set erstellen …")).on_hover_text(tr("Markerdatei samt Blueprint in den RouteMarkers-Ordner einer Strecke schreiben, mit Linienfarbe.")).clicked() {
                            self.ed.marker_set = Some(crate::marker_set_view::MarkerSetDlg::new(src.clone()));
                        }
                        if ui.button(&tr("Ganzen Ordner → .dcsv")).on_hover_text(&tr("Alle Markerdateien im Ordner der Datei oben")).clicked() {
                            let dir = src.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                            let (mut done, mut failed) = (0, 0);
                            let _ = std::fs::create_dir_all(&out_dir);
                            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                                let p = e.path();
                                let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                                if !matches!(ext.as_str(), "kml" | "gpx" | "wpt" | "csv") {
                                    continue;
                                }
                                let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                                match read_markers(&p).and_then(|rows| Ok(std::fs::write(out_dir.join(format!("{stem}.dcsv")), rows_to_dcsv(&rows))?)) {
                                    Ok(()) => done += 1,
                                    Err(_) => failed += 1,
                                }
                            }
                            self.ed.message = tf("{} Dateien umgewandelt, {} nicht lesbar → {}", &[&done, &failed, &out_dir.display()]);
                        }
                    });
                });

                self.marker_set_dialog(ui.ctx());

                if !self.ed.folder_hits.is_empty() {
                    let mut open: Option<String> = None;
                    egui::CollapsingHeader::new(tf("Treffer im Ordner ({})", &[&self.ed.folder_hits.len()])).id_salt("folder_hits").show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            for h in &self.ed.folder_hits {
                                if ui.link(format!("{}:{}  {}", h.path.display(), h.line, h.text)).clicked() {
                                    open = Some(h.path.display().to_string());
                                }
                            }
                        });
                    });
                    if let Some(p) = open {
                        self.ed.path = p;
                    }
                }

                ui.add_space(8.0);
                let rows = ((ui.available_height() - 8.0) / 17.0).max(8.0) as usize;
                let select = self.ed.select.take();
                if select.is_some() {
                    self.ed.tree_on = false;
                }
                if self.ed.tree_on {
                    egui::ScrollArea::both().id_salt("editor_tree").auto_shrink([false, false]).show(ui, |ui| {
                        if let Some(range) = crate::editor_xml::tree_ui(ui, &self.ed.text, &mut self.ed.tree) {
                            self.ed.select = Some(range);
                            ui.ctx().request_repaint();
                        }
                    });
                    return;
                }
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    let id = editor_text_id();
                    if let Some((a, b)) = select {
                        // "Weiter suchen": select the match in the text field and give it the focus
                        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
                        state.store(ui.ctx(), id);
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                    let mut colored = crate::editor_xml::layouter;
                    let out = egui::TextEdit::multiline(&mut self.ed.text)
                        .layouter(&mut colored)
                        .id(id)
                        .code_editor()
                        .hint_text(tr("Hier erscheint der Inhalt der geöffneten Datei."))
                        .desired_width(f32::INFINITY)
                        .desired_rows(rows)
                        .show(ui);
                    if select.is_some() {
                        if let Some(r) = out.cursor_range {
                            let rect = out.galley.pos_from_cursor(r.primary).translate(out.galley_pos.to_vec2());
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        }
                    }
                    if out.response.changed() {
                        self.ed.dirty = true;
                    }
                });
            });
    }
}

/// "Ungespeicherte Änderungen" with Speichern / Verwerfen / Abbrechen (Enter = Speichern, Escape = Abbrechen).
pub(crate) fn ed_ask_dialog(ctx: &egui::Context, file: &str) -> Option<EdAnswer> {
    let mut out = None;
    let r = egui::Modal::new(egui::Id::unique("editor_unsaved_dialog")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.label(RichText::new(tr("Ungespeicherte Änderungen")).size(16.0).strong());
        ui.label(RichText::new(tf("{} wurde geändert und noch nicht gespeichert.", &[&file])).color(MUTED).size(12.5));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, &tr("Speichern")).clicked() {
                out = Some(EdAnswer::Save);
            }
            if ui.button(tr("Verwerfen")).clicked() {
                out = Some(EdAnswer::Discard);
            }
            if ui.button(tr("Abbrechen")).clicked() {
                out = Some(EdAnswer::Cancel);
            }
        });
    });
    if out.is_none() && r.should_close() {
        out = Some(EdAnswer::Cancel);
    }
    if out.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
        out = Some(EdAnswer::Save);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::needs_question;

    #[test]
    fn asks_only_for_unsaved_text() {
        assert!(needs_question(true, "<a/>"));
        assert!(!needs_question(false, "<a/>"));
        assert!(!needs_question(true, ""));
    }
}
