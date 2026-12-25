//! The application shell: navigation, status bar and the pages that are not specific to one route.

use super::*;
use crate::theme::{self, *};
use eframe::egui::{Align, Layout, Margin, Sense, Stroke, Vec2};

impl App {
    /// Sidebar, status bar and the page that is selected.
    pub(crate) fn shell(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(84.0)
            .frame(egui::Frame::new().fill(SIDEBAR).stroke(Stroke::new(1.0, BORDER)))
            .show(ui, |ui| {
                ui.add_space(14.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("TS").size(26.0).strong().color(ACCENT));
                    ui.label(RichText::new("TOOLS").size(10.0).color(MUTED));
                });
                ui.add_space(14.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (tab, icon, label) in [
                    (Tab::Routes, "🚆", "Strecken"),
                    (Tab::Consists, "🚂", "Rollmaterial"),
                    (Tab::Editor, "📝", "Editor"),
                    (Tab::Assets, "📋", "Assets"),
                    (Tab::Tools, "🛠", "Werkzeuge"),
                ] {
                    if theme::nav_item(ui, icon, &i18n::tr(label), self.tab == tab) && self.tab != tab {
                        self.ask_leave(scenario_pending::Leave::Nav(tab));
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if theme::nav_item(ui, "⚙", &i18n::tr("Einstellungen"), self.tab == Tab::Settings) && self.tab != Tab::Settings {
                        self.ask_leave(scenario_pending::Leave::Nav(Tab::Settings));
                    }
                });
            });

        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(SIDEBAR).stroke(Stroke::new(1.0, BORDER)).inner_margin(Margin::symmetric(16, 7)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if self.busy() {
                        ui.spinner();
                    }
                    ui.label(RichText::new(&self.status).color(MUTED).size(13.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.index_building {
                            theme::chip(ui, i18n::tr("Asset-Index wird aufgebaut"), WARN);
                        } else if let Some(i) = &self.index {
                            theme::chip(ui, i18n::tf("Index bereit · {} Dateien", &[&i.len()]), OK);
                        } else {
                            theme::chip(ui, i18n::tr("Index noch nicht aufgebaut"), MUTED);
                        }
                        self.update_chip(ui);
                    });
                });
            });

        match self.tab {
            Tab::Routes => self.routes_page(ui),
            Tab::Consists => {
                // its own strip above the status bar; drawn first so that the list panels end above it
                egui::Panel::bottom("consist_build").show(ui, |ui| {
                    let height = (ui.ctx().content_rect().height() * 0.5).min(420.0);
                    egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| self.consist_build_section(ui));
                });
                self.consists_ui(ui);
            }
            Tab::Editor => {
                self.editor_ui(ui);
            }
            Tab::Assets => self.asset_list_ui(ui),
            Tab::Tools => self.tools_page(ui),
            Tab::Settings => self.settings_page(ui),
        }
    }

    fn page_frame() -> egui::Frame {
        egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(24, 18))
    }

    /// Route list on the left, the selected route on the right.
    fn routes_page(&mut self, ui: &mut egui::Ui) {
        let workspace = self.workspace_folder();
        if workspace.is_some() && !self.routes_strip_open {
            // an open scenario gets the room: the route list shrinks to a strip
            egui::Panel::left("routes_strip")
                .resizable(false)
                .exact_size(40.0)
                .frame(egui::Frame::new().fill(BG).stroke(Stroke::new(1.0, HAIRLINE)).inner_margin(Margin::symmetric(8, 12)))
                .show(ui, |ui| {
                    if theme::icon_button(ui, Icon::ChevronRight, MUTED, true).on_hover_text(i18n::tr("Streckenliste einblenden")).clicked() {
                        self.routes_strip_open = true;
                    }
                });
        } else {
            self.routes_list(ui, workspace.is_some());
        }
        match workspace {
            Some(f) => {
                egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(16))).show(ui, |ui| {
                    self.scenario_workspace(ui, &f);
                });
            }
            None => {
                egui::CentralPanel::default().frame(Self::page_frame()).show(ui, |ui| {
                    self.route_detail(ui);
                });
            }
        }
    }

    /// The route list; `collapsible` adds the button that folds it to the strip (while a scenario is open).
    fn routes_list(&mut self, ui: &mut egui::Ui, collapsible: bool) {
        egui::Panel::left("routes")
            .resizable(true)
            .default_size(330.0)
            .size_range(260.0..=520.0)
            .frame(egui::Frame::new().fill(BG).stroke(Stroke::new(1.0, BORDER)).inner_margin(Margin::same(14)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(i18n::tr("Strecken")).size(20.0).strong());
                    theme::chip(ui, format!("{}", self.routes.len()), MUTED);
                    if collapsible {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::icon_button(ui, Icon::ChevronLeft, MUTED, true).on_hover_text(i18n::tr("Streckenliste ausblenden")).clicked() {
                                self.routes_strip_open = false;
                            }
                        });
                    }
                });
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text(i18n::tr("🔍  Strecke suchen …"))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 8)),
                );
                ui.add_space(6.0);

                let mut order: Vec<usize> = (0..self.routes.len()).collect();
                order.sort_by_key(|&i| self.routes[i].display_name(&self.language).to_lowercase());
                let filter = self.filter.to_lowercase();
                let mut clicked: Option<usize> = None;
                let mut delete: Option<String> = None;
                let routes_dir = PathBuf::from(self.railworks.trim()).join("Content").join("Routes");
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let mut shown = 0;
                    for i in order {
                        let route = &self.routes[i];
                        let name = route.display_name(&self.language);
                        if !filter.is_empty() && !name.to_lowercase().contains(&filter) && !route.folder.to_lowercase().contains(&filter) {
                            continue;
                        }
                        shown += 1;
                        let selected = self.selected.as_deref() == Some(route.folder.as_str());
                        let dir = routes_dir.join(&route.folder);
                        let warn = self.route_problem_text(&route.folder);
                        let resp = list_row_resp(ui, name, &route.folder, selected, Some(&dir), warn.as_deref());
                        if resp.clicked() {
                            clicked = Some(i);
                        }
                        resp.context_menu(|ui| {
                            if ui.button(i18n::tr("Löschen …")).clicked() {
                                delete = Some(route.folder.clone());
                                ui.close();
                            }
                        });
                    }
                    if shown == 0 {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new(i18n::tr("Keine Strecke gefunden")).color(MUTED)));
                    }
                });
                if let Some(i) = clicked {
                    let route = self.routes[i].clone();
                    self.ask_leave(scenario_pending::Leave::Route(route));
                }
                if let Some(folder) = delete {
                    self.ask_delete_route(&folder);
                }
            });
    }

    /// Settings: paths, caches, offered providers, language, version and updates.
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().frame(Self::page_frame()).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(760.0));
                ui.label(RichText::new(i18n::tr("Einstellungen")).size(26.0).strong());
                ui.add_space(10.0);
                let rw = PathBuf::from(self.railworks.trim());
                theme::titled_card(ui, &i18n::tr("RailWorks-Ordner"), &i18n::tr("Der Ordner mit RailWorks.exe, Assets und Content."), |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.railworks).desired_width(ui.available_width() - 90.0).margin(Margin::symmetric(10, 8)));
                        crate::pick::folder(ui, &mut self.railworks);
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (label, ok) in [
                            ("serz64.exe", rw.join("serz64.exe").is_file()),
                            ("Assets", rw.join("Assets").is_dir()),
                            ("Content\\Routes", rw.join("Content").join("Routes").is_dir()),
                            ("RailWorks.exe", rw.join("RailWorks.exe").is_file()),
                        ] {
                            theme::chip(ui, format!("{} {label}", if ok { "✓" } else { "×" }), if ok { OK } else { BAD });
                        }
                    });
                    ui.add_space(6.0);
                    if ui.button(i18n::tr("Strecken neu laden")).clicked() {
                        self.index = None;
                        self.load_routes();
                    }
                });
                ui.add_space(12.0);
                theme::titled_card(ui, &i18n::tr("Ausgabeordner"), &i18n::tr("Hier landen CSV-Berichte, Pakete und entpackte Dateien."), |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.out_dir).desired_width(ui.available_width() - 160.0).margin(Margin::symmetric(10, 8)));
                        crate::pick::folder(ui, &mut self.out_dir);
                        let out = PathBuf::from(self.out_dir.trim());
                        theme::folder_button(ui, (!self.out_dir.trim().is_empty()).then_some(out.as_path()), &i18n::tr("Ausgabeordner öffnen"));
                    });
                });
                ui.add_space(12.0);
                let cache_dir = std::env::temp_dir().join("ts-tools-cache");
                let (cache_files, cache_bytes) = ts_core::tools::cache_stats(&cache_dir);
                theme::titled_card(ui, &i18n::tr("Zwischenspeicher"), &i18n::tr("Umgewandelte Dateien, damit die Streckenprüfung beim zweiten Mal schnell ist. Jede Datei gilt nur für genau den Stand (Pfad, Größe, Änderungszeit), den sie umwandelt: nach einer Neuinstallation oder Änderung wird neu umgewandelt. Er darf jederzeit gelöscht werden."), |ui| {
                    ui.label(RichText::new(i18n::tf("{} Dateien, {} GB", &[&cache_files, &format!("{:.1}", cache_bytes as f64 / 1_073_741_824.0)])).color(MUTED));
                    ui.horizontal(|ui| {
                        if ui.button(i18n::tr("Älter als 30 Tage entfernen")).clicked() {
                            let (n, b) = ts_core::tools::prune_cache(&cache_dir, 30);
                            self.status = i18n::tf("{} alte Cache-Dateien entfernt ({} MB).", &[&n, &format!("{:.1}", b as f64 / 1_048_576.0)]);
                        }
                        if ui.button(i18n::tr("Alles leeren")).clicked() {
                            let (n, b) = ts_core::tools::prune_cache(&cache_dir, 0);
                            self.status = i18n::tf("Cache geleert: {} Dateien ({} MB).", &[&n, &format!("{:.1}", b as f64 / 1_048_576.0)]);
                        }
                    });
                });
                ui.add_space(12.0);
                self.provider_mode_card(ui);
                ui.add_space(12.0);
                theme::titled_card(ui, &i18n::tr("Sprache"), &i18n::tr("Sprache der Oberfläche und der Streckennamen."), |ui| {
                    egui::ComboBox::from_id_salt("language")
                        .selected_text(self.language.clone())
                        .show_ui(ui, |ui| {
                            for lang in LANGUAGES {
                                ui.selectable_value(&mut self.language, lang.to_string(), lang);
                            }
                        });
                });
                ui.add_space(12.0);
                theme::titled_card(ui, &i18n::tr("Anzeigegröße"), &i18n::tr("Vergrößert Schrift und Bedienelemente. Geht auch mit Strg + und Strg -, Strg 0 setzt zurück."), |ui| {
                    ui.horizontal(|ui| {
                        for percent in [100, 115, 130, 150] {
                            let scale = percent as f32 / 100.0;
                            if ui.selectable_label((ui.ctx().zoom_factor() - scale).abs() < 0.01, format!("{percent} %")).clicked() {
                                ui.ctx().set_zoom_factor(scale);
                            }
                        }
                    });
                });
                ui.add_space(12.0);
                theme::titled_card(ui, &i18n::tr("Fahrzeugkacheln"), &i18n::tr("Ohne Bilder sind die Kacheln kleiner und es passen mehr Fahrzeuge nebeneinander."), |ui| {
                    if ui.checkbox(&mut self.tile_pictures, i18n::tr("Vorschaubilder anzeigen")).changed() {
                        if let Err(e) = crate::vehicle_pictures::save_tile_pictures_setting(self.tile_pictures) {
                            self.status = e.to_string();
                        }
                    }
                });
                ui.add_space(12.0);
                self.image_apps_card(ui);
                ui.add_space(12.0);
                self.update_card(ui);
            });
        });
    }

    /// Tools that work on the whole RailWorks installation.
    fn tools_page(&mut self, ui: &mut egui::Ui) {
        let rw = PathBuf::from(self.railworks.trim());
        let out = PathBuf::from(self.out_dir.trim());
        let mut task: Option<(String, Box<dyn FnOnce() -> Result<String, String> + Send>)> = None;
        let mut start_find = false;
        let mut open_sdb = false;
        let mut fix_template: Option<PathBuf> = None;
        egui::CentralPanel::default().frame(Self::page_frame()).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(900.0);
                ui.label(RichText::new(i18n::tr("Werkzeuge")).size(26.0).strong());
                ui.label(RichText::new(i18n::tr("Wirken auf die ganze RailWorks-Installation. Werkzeuge für eine Strecke stehen in der Streckenansicht.")).color(MUTED));
                ui.add_space(10.0);

                self.small_tools_section(ui);
                ui.add_space(12.0);
                self.multi_replace_section(ui);
                ui.add_space(12.0);
                self.packaging_section(ui);
                ui.add_space(12.0);
                theme::titled_card(ui, &i18n::tr("Wartung"), &i18n::tr("Aufräumen."), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(i18n::tr("Temp leeren")).clicked() {
                            let rw = rw.clone();
                            task = Some((i18n::tr("Temp leeren"), Box::new(move || {
                                clear_temp(&rw).map(|n| i18n::tf("Temp geleert: {} Einträge", &[&n])).map_err(|e| e.to_string())
                            })));
                        }
                        if ui.button(i18n::tr("Alle Dateien beschreibbar machen")).clicked() {
                            let rw = rw.clone();
                            task = Some((i18n::tr("Schreibschutz"), Box::new(move || {
                                Ok(i18n::tf("{} Dateien beschreibbar gemacht", &[&make_writable(&rw)]))
                            })));
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new("SDBCache.bin").color(MUTED).size(12.5));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(i18n::tr("Im Editor öffnen")).clicked() {
                            open_sdb = true;
                        }
                        for (text, action) in [
                            ("Löschen", CacheAction::Delete),
                            ("Sichern (.bak)", CacheAction::Backup),
                            ("Wiederherstellen", CacheAction::Restore),
                        ] {
                            let text = i18n::tr(text);
                            if ui.button(&text).clicked() {
                                let rw = rw.clone();
                                task = Some((text.clone(), Box::new(move || {
                                    sdb_cache(&rw, action)
                                        .map(|done| if done { i18n::tf("{}: erledigt", &[&text]) } else { i18n::tf("{}: nichts zu tun", &[&text]) })
                                        .map_err(|e| e.to_string())
                                })));
                            }
                        }
                    });
                });
                ui.add_space(12.0);

                theme::titled_card(ui, &i18n::tr("Berichte über alle Strecken"), &i18n::tr("Schreiben CSV-Dateien in den Ausgabeordner."), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(i18n::tr("Szenarien")).clicked() {
                            let (rw, out, language) = (rw.clone(), out.clone(), self.language.clone());
                            task = Some((i18n::tr("Szenarien"), Box::new(move || {
                                let routes = std::fs::read_dir(rw.join("Content").join("Routes")).map_err(|e| e.to_string())?;
                                let mut rows = Vec::new();
                                for r in routes.flatten().filter(|r| r.path().is_dir()) {
                                    for s in list_scenarios(&r.path(), &language) {
                                        rows.push(format!("{},{},{},{}", s.route, s.folder, s.name.replace(',', " "), ts_core::scenario_props::class_label(&s.class)));
                                    }
                                }
                                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                let file = out.join("scenarios.csv");
                                write_csv(&file, "Route,Scenario,Name,Type", &rows).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} Szenarien → {}", &[&rows.len(), &file.display()]))
                            })));
                        }
                        if ui.button(i18n::tr("Strecken-Index")).clicked() {
                            let (rw, out) = (rw.clone(), out.clone());
                            task = Some((i18n::tr("Route Index"), Box::new(move || {
                                let rows = route_index_rows(&rw);
                                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                let file = out.join("RouteIndex.csv");
                                write_csv(&file, "Route,Names,ApFiles,Scenarios", &rows).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} Strecken → {}", &[&rows.len(), &file.display()]))
                            })));
                        }
                        if ui.button("Index Route Properties").on_hover_text(i18n::tr("Schreibt RouteProperties.csv mit Ordner, Name und Position (ANSI).")).clicked() {
                            let (rw, out) = (rw.clone(), out.clone());
                            task = Some((i18n::tr("Index Route Properties"), Box::new(move || {
                                let rows = ts_core::tools::route_index_lines(&rw, "English");
                                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                let file = out.join("RouteProperties.csv");
                                let mut bytes = Vec::new();
                                for r in &rows {
                                    bytes.extend(r.chars().map(|c| if (c as u32) < 256 { c as u32 as u8 } else { b'?' }));
                                    bytes.extend(b"\r\n");
                                }
                                std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} Strecken → {}", &[&rows.len(), &file.display()]))
                            })));
                        }
                        if ui.button(i18n::tr("Stock Index (index.csv)")).on_hover_text(i18n::tr("Eine Zeile je Lok/Wagen unter Assets (nur RailVehicles). Dauert bei großen Installationen sehr lange.")).clicked() {
                            let (rw, out) = (rw.clone(), out.clone());
                            task = Some((i18n::tr("Stock Index"), Box::new(move || {
                                let work = std::env::temp_dir().join("ts-tools-stockindex");
                                let rows = ts_core::stock_index::read_all(&rw.join("Assets"), &rw.join("serz64.exe"), &work).map_err(|e| e.to_string())?;
                                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                let file = out.join("index.csv");
                                std::fs::write(&file, ts_core::stock_index::to_csv(&rows)).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} Fahrzeuge → {}", &[&rows.len(), &file.display()]))
                            })));
                        }
                        let has_index = self.index.is_some();
                        if ui
                            .add_enabled(has_index, egui::Button::new(i18n::tr("Rollmaterial (dauert)")))
                            .on_disabled_hover_text(i18n::tr("Erst eine Strecke wählen, damit der Asset-Index aufgebaut wird."))
                            .clicked()
                        {
                            if let Some(index) = self.index.clone() {
                                let (rw, out) = (rw.clone(), out.clone());
                                task = Some((i18n::tr("Rollmaterial aller Strecken"), Box::new(move || {
                                    let temp = std::env::temp_dir();
                                    let rows = stock_of_all_routes(&rw, &index, &temp.join("ts-tools-allstock-work"), &temp.join("ts-tools-cache"));
                                    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                    let file = out.join("stock_all_routes.csv");
                                    write_csv(&file, "Route,Stock,State", &rows).map_err(|e| e.to_string())?;
                                    Ok(i18n::tf("{} Zeilen → {}", &[&rows.len(), &file.display()]))
                                })));
                            }
                        }
                        if ui
                            .add_enabled(has_index, egui::Button::new(i18n::tr("Rollmaterial je Szenario (dauert)")))
                            .on_disabled_hover_text(i18n::tr("Erst eine Strecke wählen, damit der Asset-Index aufgebaut wird."))
                            .clicked()
                        {
                            if let Some(index) = self.index.clone() {
                                let (rw, out) = (rw.clone(), out.clone());
                                task = Some((i18n::tr("Rollmaterial je Szenario"), Box::new(move || {
                                    let rows = ts_core::tools::stock_of_all_scenarios(&rw, &index, &std::env::temp_dir().join("ts-tools-scenstock-work"));
                                    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                    let file = out.join("stock_all_scenarios.csv");
                                    write_csv(&file, "Route,Scenario,Stock,State", &rows).map_err(|e| e.to_string())?;
                                    Ok(i18n::tf("{} Zeilen → {}", &[&rows.len(), &file.display()]))
                                })));
                            }
                        }
                    });
                });
                ui.add_space(12.0);

                theme::titled_card(
                    ui,
                    &i18n::tr("Dateien finden"),
                    &i18n::tr("Sucht nach dem Dateinamen, auch in .ap-Archiven. * steht für beliebig viele, ? für ein Zeichen."),
                    |ui| {
                        let scope_names = ["Assets".to_string(), "Content".to_string(), i18n::tr("Alles")];
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.find_query)
                                    .hint_text(i18n::tr("z. B. *.TgPcDx oder GSi_COOP*"))
                                    .desired_width(300.0)
                                    .margin(Margin::symmetric(8, 6)),
                            );
                            egui::ComboBox::from_id_salt("find_scope")
                                .selected_text(scope_names[self.find_scope].clone())
                                .show_ui(ui, |ui| {
                                    for (i, n) in scope_names.iter().enumerate() {
                                        ui.selectable_value(&mut self.find_scope, i, n.as_str());
                                    }
                                });
                            if ui.add_enabled(!self.find_running, egui::Button::new(i18n::tr("Suchen"))).clicked() && !self.find_query.trim().is_empty() {
                                start_find = true;
                            }
                            if self.find_running {
                                ui.spinner();
                            }
                        });
                        if !self.find_hits.is_empty() {
                            theme::chip(ui, i18n::tf("{} Treffer", &[&self.find_hits.len()]), ACCENT);
                            egui::ScrollArea::vertical().id_salt("find_hits").max_height(260.0).show(ui, |ui| {
                                egui::Grid::new("find_hits_grid").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                                    ui.label(RichText::new(i18n::tr("Kategorie")).color(MUTED).size(12.0));
                                    ui.label(RichText::new(i18n::tr("Datei")).color(MUTED).size(12.0));
                                    ui.end_row();
                                    for h in &self.find_hits {
                                        // the category comes from the path (inside an archive: archive path plus entry)
                                        let full = h.archive.as_ref().map(|ap| format!("{}\\{}", ap.display(), h.path)).unwrap_or_else(|| h.path.clone());
                                        ui.label(RichText::new(ts_core::asset_files::category_of_path(&full)).color(MUTED).size(12.5));
                                        match &h.archive {
                                            None => ui.monospace(&h.path),
                                            Some(ap) => ui.monospace(i18n::tf("{}  [in {}]", &[&h.path, &ap.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()])),
                                        };
                                        ui.end_row();
                                    }
                                });
                            });
                        }
                    },
                );
                ui.add_space(12.0);

                theme::titled_card(
                    ui,
                    &i18n::tr("Provider anlegen"),
                    &i18n::tr("Legt Provider\\Product mit den üblichen Unterordnern an (Scenery, RailVehicles, Audio …). Ohne Leerzeichen und Umlaute ist es am sichersten. Vorhandene Ordner bleiben."),
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.prov_name).hint_text("Provider").desired_width(200.0).margin(Margin::symmetric(8, 6)));
                            ui.label("\\");
                            ui.add(egui::TextEdit::singleline(&mut self.prod_name).hint_text("Product").desired_width(200.0).margin(Margin::symmetric(8, 6)));
                        });
                        let has_source = rw.join("Source").is_dir();
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut self.prov_assets, i18n::tr("in Assets"));
                            ui.add_enabled(has_source, egui::Checkbox::new(&mut self.prov_source, i18n::tr("in Source")))
                                .on_disabled_hover_text(i18n::tr("Es gibt keinen Source-Ordner im RailWorks-Ordner."));
                        });
                        if theme::primary_button(ui, &i18n::tr("Ordner anlegen")).clicked() {
                            let mut bases = Vec::new();
                            if self.prov_assets {
                                bases.push(rw.join("Assets"));
                            }
                            if self.prov_source && has_source {
                                bases.push(rw.join("Source"));
                            }
                            let (prov, prod) = (self.prov_name.clone(), self.prod_name.clone());
                            if bases.is_empty() {
                                self.status = i18n::tr("Bitte Assets und/oder Source wählen.");
                            } else {
                                task = Some((i18n::tr("Provider anlegen"), Box::new(move || {
                                    let mut n = 0;
                                    for b in &bases {
                                        n += ts_core::tools::create_provider_folders(b, &prov, &prod).map_err(|e| e.to_string())?;
                                    }
                                    Ok(i18n::tf("{}: {} Ordner neu angelegt", &[&format!("{prov}\\{prod}"), &n]))
                                })));
                            }
                        }
                    },
                );
                ui.add_space(12.0);

                theme::titled_card(
                    ui,
                    &i18n::tr("Strecken-Blueprint aus Vorlage"),
                    &i18n::tr("Füllt eine Vorlage (Route, Named, Series) und schreibt sie in den Ausgabeordner. Route: Länge/Breite des Ursprungs; Named/Series: Name der Markerdatei."),
                    |ui| {
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("bp_kind")
                                .selected_text(["Route", "Named", "Series"][self.bp_kind])
                                .show_ui(ui, |ui| {
                                    for (i, n) in ["Route", "Named", "Series"].iter().enumerate() {
                                        ui.selectable_value(&mut self.bp_kind, i, *n);
                                    }
                                });
                            ui.add(egui::TextEdit::singleline(&mut self.bp_name).hint_text(i18n::tr("Anzeigename")).desired_width(220.0).margin(Margin::symmetric(8, 6)));
                        });
                        ui.horizontal(|ui| {
                            let (hx, hy) = if self.bp_kind == 0 { (i18n::tr("Länge"), i18n::tr("Breite")) } else { (i18n::tr("Markerdatei (.csv)"), String::new()) };
                            ui.add(egui::TextEdit::singleline(&mut self.bp_x).hint_text(hx).desired_width(200.0).margin(Margin::symmetric(8, 6)));
                            if self.bp_kind == 0 {
                                ui.add(egui::TextEdit::singleline(&mut self.bp_y).hint_text(hy).desired_width(200.0).margin(Margin::symmetric(8, 6)));
                            }
                        });
                        if theme::primary_button(ui, &i18n::tr("Blueprint schreiben")).clicked() {
                            use ts_core::tools::{fill_route_blueprint, BlueKind};
                            let kind = [BlueKind::Route, BlueKind::Named, BlueKind::Series][self.bp_kind];
                            let text = fill_route_blueprint(kind, &self.bp_name, &self.bp_x, &self.bp_y);
                            let dir = PathBuf::from(self.out_dir.trim());
                            let file = dir.join(format!("{}.xml", ["Blue_Route", "Blue_Named", "Blue_Series"][self.bp_kind]));
                            self.status = match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, text)) {
                                Ok(()) => i18n::tf("Blueprint geschrieben: {}", &[&file.display()]),
                                Err(e) => i18n::tf("Fehler: {}", &[&e]),
                            };
                        }
                    },
                );
                ui.add_space(12.0);

                theme::titled_card(
                    ui,
                    &i18n::tr("Sicherung"),
                    &i18n::tr("Kopiert Assets und Content in den gewählten Ordner (Unterordner RW_Backup). Kann sehr groß sein und lange dauern. Inkrementell kopiert nur neuere oder geänderte Dateien (Größe und Änderungszeit)."),
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.backup_dir).hint_text(i18n::tr("Ordner für die Sicherung")).desired_width(420.0).margin(Margin::symmetric(8, 6)));
                            crate::pick::folder(ui, &mut self.backup_dir);
                        });
                        let ready = !self.backup_dir.trim().is_empty();
                        ui.horizontal(|ui| {
                            for (text, inc) in [("Vollsicherung", false), ("Inkrementell", true)] {
                                let text = i18n::tr(text);
                                if ui.add_enabled(ready, egui::Button::new(text.as_str())).clicked() {
                                    let (rw, dest) = (rw.clone(), PathBuf::from(self.backup_dir.trim()).join("RW_Backup"));
                                    task = Some((text.clone(), Box::new(move || {
                                        let r = ts_core::tools::backup_railworks(&rw, &dest, inc).map_err(|e| e.to_string())?;
                                        Ok(i18n::tf("Sicherung: {} kopiert, {} übersprungen, {} fehlgeschlagen → {}", &[&r.copied, &r.skipped, &r.failed, &dest.display()]))
                                    })));
                                }
                            }
                        });
                    },
                );
                ui.add_space(12.0);

                theme::titled_card(
                    ui,
                    &i18n::tr("Route Templates prüfen"),
                    &i18n::tr("Sucht TemplateRoutes/*.xml in Assets (nur lose Dateien) und meldet fehlenden oder leeren BrowseFiltering-Abschnitt. \"Abschnitt ergänzen\" legt eine .bak an und setzt alle Werte auf eFalse; die zugehörige .bin wird nicht neu erzeugt."),
                    |ui| {
                        if ui.button(i18n::tr("Templates suchen und prüfen")).clicked() {
                            let list = ts_core::tools::list_route_templates(&rw.join("Assets"));
                            self.templates = Some(
                                list.into_iter()
                                    .map(|f| {
                                        let xml = std::fs::read(&f).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
                                        let findings = ts_core::tools::check_route_template_xml(&xml);
                                        (f, findings)
                                    })
                                    .collect(),
                            );
                        }
                        if let Some(list) = &self.templates {
                            let bad = list.iter().filter(|(_, f)| !f.is_empty()).count();
                            theme::chip(ui, i18n::tf("{} Templates, {} mit Hinweisen", &[&list.len(), &bad]), if bad > 0 { WARN } else { OK });
                            egui::ScrollArea::vertical().id_salt("templates").min_scrolled_height(260.0).max_height(260.0).show(ui, |ui| {
                                for (f, findings) in list {
                                    let name = f.strip_prefix(rw.join("Assets")).unwrap_or(f).display().to_string();
                                    ui.add_space(4.0);
                                    ui.add(egui::Label::new(RichText::new(name).monospace().size(12.5)).wrap());
                                    for t in findings {
                                        ui.add(egui::Label::new(RichText::new(t).color(WARN).size(12.0)).wrap());
                                    }
                                    if findings.iter().any(|t| t.starts_with("Kein BrowseFiltering")) && ui.small_button(i18n::tr("Abschnitt ergänzen")).clicked() {
                                        fix_template = Some(f.clone());
                                    }
                                }
                            });
                        }
                    },
                );
                ui.add_space(12.0);

                theme::titled_card(ui, &i18n::tr("Zeit umrechnen"), &i18n::tr("RailWorks speichert Zeiten als Sekunden nach Mitternacht. Sekunden eingeben (85800) oder Uhrzeit (23:50)."), |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.time_conv).hint_text(i18n::tr("85800 oder 23:50")).desired_width(180.0).margin(Margin::symmetric(8, 6)));
                        match ts_core::scenario_props::convert_time(&self.time_conv) {
                            Some(r) => ui.label(RichText::new(format!("= {r}")).strong().color(ACCENT)),
                            None if self.time_conv.trim().is_empty() => ui.label(""),
                            None => ui.label(RichText::new(i18n::tr("keine gültige Zeit")).color(MUTED)),
                        };
                    });
                });
                ui.add_space(12.0);

                theme::titled_card(ui, &i18n::tr("Archive und Dateien"), "", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(i18n::tr("PreLoad aus .ap entpacken")).on_hover_text(i18n::tr("Legt die Dateien aller PreLoad-Ordner in .ap-Archiven neben dem Archiv ab. Vorhandene Dateien bleiben.")).clicked() {
                            let assets = rw.join("Assets");
                            task = Some((i18n::tr("PreLoad entpacken"), Box::new(move || {
                                let (w, sk) = ts_core::tools::extract_preload(&assets).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} Dateien entpackt, {} waren schon vorhanden", &[&w, &sk]))
                            })));
                        }
                        if ui.button(i18n::tr("Rollmaterial-.bin aus .ap entpacken")).on_hover_text(i18n::tr("Legt die .bin-Dateien unter RailVehicles aus .ap-Archiven neben dem Archiv ab. Vorhandene Dateien bleiben.")).clicked() {
                            let assets = rw.join("Assets");
                            task = Some((i18n::tr("Rollmaterial entpacken"), Box::new(move || {
                                let (w, sk) = ts_core::tools::extract_rolling_stock(&assets).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} Dateien entpackt, {} waren schon vorhanden", &[&w, &sk]))
                            })));
                        }
                        if ui.button(i18n::tr("Alle .ap-Dateien auflisten")).clicked() {
                            let (rw, out) = (rw.clone(), out.clone());
                            task = Some((i18n::tr("AP-Liste"), Box::new(move || {
                                let rows: Vec<String> = list_ap_files(&rw).iter().map(|p| p.display().to_string()).collect();
                                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                let file = out.join("ap_files.csv");
                                write_csv(&file, "Path", &rows).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} .ap-Dateien → {}", &[&rows.len(), &file.display()]))
                            })));
                        }
                        if ui.button(i18n::tr("Dateien mit Länge 0 suchen")).clicked() {
                            let (rw, out) = (rw.clone(), out.clone());
                            task = Some((i18n::tr("Länge 0"), Box::new(move || {
                                let rows: Vec<String> = find_zero_length(&rw).iter().map(|p| p.display().to_string()).collect();
                                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                                let file = out.join("zero_length.csv");
                                write_csv(&file, "Path", &rows).map_err(|e| e.to_string())?;
                                Ok(i18n::tf("{} leere Dateien → {}", &[&rows.len(), &file.display()]))
                            })));
                        }
                    });
                });
            });
        });
        if let Some(f) = fix_template {
            let r = std::fs::read(&f).map_err(|e| e.to_string()).and_then(|bytes| {
                let xml = String::from_utf8_lossy(&bytes).into_owned();
                let new = ts_core::tools::add_browse_filtering(&xml).ok_or_else(|| i18n::tr("Abschnitt nicht ergänzbar"))?;
                let bak = PathBuf::from(format!("{}.bak", f.display()));
                if !bak.exists() {
                    std::fs::copy(&f, &bak).map_err(|e| e.to_string())?;
                }
                std::fs::write(&f, new).map_err(|e| e.to_string())
            });
            self.status = match r {
                Ok(()) => i18n::tf("BrowseFiltering ergänzt: {} (Sicherung .bak)", &[&f.display()]),
                Err(e) => i18n::tf("Ergänzen fehlgeschlagen: {}", &[&e]),
            };
            self.templates = None;
        }
        if let Some((label, f)) = task {
            self.spawn_task(&label, f);
        }
        if open_sdb {
            let p = ts_core::tools::sdb_cache_path(&rw);
            self.ed.path = p.display().to_string();
            self.tab = Tab::Editor;
            self.ed_open(p, false);
        }
        if start_find {
            self.find_running = true;
            self.find_hits.clear();
            let root = match self.find_scope {
                0 => rw.join("Assets"),
                1 => rw.join("Content"),
                _ => rw.clone(),
            };
            let (q, tx) = (self.find_query.clone(), self.tx.clone());
            self.status = i18n::tr("Suche Dateien …");
            thread::spawn(move || {
                let _ = tx.send(Job::Found(ts_core::tools::find_files(&root, &q, 3000)));
            });
        }
    }
}

/// One entry of a master list (title and a small second line).
pub(crate) fn list_row(ui: &mut egui::Ui, name: &str, folder: &str, selected: bool, dir: Option<&std::path::Path>) -> bool {
    list_row_with(ui, name, folder, selected, dir, None)
}

/// [`list_row`] with an optional warning marker (the text is its tooltip) left of the folder button.
pub(crate) fn list_row_with(ui: &mut egui::Ui, name: &str, folder: &str, selected: bool, dir: Option<&std::path::Path>, warn: Option<&str>) -> bool {
    list_row_resp(ui, name, folder, selected, dir, warn).clicked()
}

/// [`list_row_with`] that returns the response of the row (for a right-click menu).
pub(crate) fn list_row_resp(ui: &mut egui::Ui, name: &str, folder: &str, selected: bool, dir: Option<&std::path::Path>, warn: Option<&str>) -> egui::Response {
    let size = Vec2::new(ui.available_width(), 50.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.contains_pointer();
    let pad = if dir.is_some() { 26.0 } else { 0.0 } + if warn.is_some() { 22.0 } else { 0.0 };
    let rect_text = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - pad, rect.bottom()));
    if selected {
        ui.painter().rect_filled(rect, 10.0, ACCENT_SOFT);
        ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0, ACCENT.gamma_multiply(0.55)), egui::StrokeKind::Inside);
    } else if hovered {
        ui.painter().rect_filled(rect, 10.0, CARD);
    }
    if dir.is_some() && ui.is_rect_visible(rect) {
        // the 📂 button sits on top of the row at its right end (it keeps its own click)
        let b = egui::Rect::from_min_size(egui::pos2(rect.right() - 30.0, rect.top() + 4.0), Vec2::splat(24.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(b));
        theme::folder_button(&mut child, dir, &i18n::tr("Streckenordner öffnen"));
    }
    if let Some(text) = warn {
        let x = rect.right() - if dir.is_some() { 56.0 } else { 26.0 };
        let b = egui::Rect::from_min_size(egui::pos2(x, rect.top() + 4.0), Vec2::splat(22.0));
        ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, "\u{26A0}", egui::FontId::proportional(15.0), WARN);
        ui.interact(b, resp.id.with("warn"), Sense::hover()).on_hover_text(text);
    }
    let clip = ui.painter().with_clip_rect(rect_text.shrink2(Vec2::new(10.0, 0.0)).intersect(ui.clip_rect()));
    clip.text(
        rect.left_top() + Vec2::new(14.0, 9.0),
        egui::Align2::LEFT_TOP,
        name,
        egui::FontId::proportional(14.5),
        if selected { Color32::WHITE } else { TEXT },
    );
    clip.text(
        rect.left_top() + Vec2::new(14.0, 29.0),
        egui::Align2::LEFT_TOP,
        folder,
        egui::FontId::monospace(11.0),
        MUTED,
    );
    resp
}
