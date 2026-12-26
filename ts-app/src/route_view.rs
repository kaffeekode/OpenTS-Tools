//! The selected route: header, tabs and the content of each tab.

use super::*;
use crate::route_edit::RowFix;
use crate::theme::{self, *};
use eframe::egui::Margin;
use ts_core::providers::ProviderUse;
use ts_core::content::is_vehicle_reference;
use crate::i18n::{tf, tr};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteTab {
    Overview,
    Missing,
    Scenarios,
    MissingVehicles,
    Stock,
    Providers,
    Tools,
}

/// Numbers and lists computed once per finished check (not on every frame).
pub(crate) struct Derived {
    pub stock: Vec<String>,
    pub providers: Vec<ProviderUse>,
    /// Missing assets of the route itself (Networks, Scenery, route file). Rail vehicles are not counted here:
    /// they have their own tab.
    pub route_missing: Vec<String>,
    pub scenario_missing: usize,
}

impl Derived {
    pub fn new(route_report: &RouteReport, content: &ContentReport) -> Self {
        Self {
            stock: stock_used(&content.blueprints),
            providers: provider_summary(&content.blueprints, &content.missing),
            route_missing: route_report.missing.iter().chain(content.route_missing.iter()).filter(|m| !is_vehicle_reference(m)).cloned().collect(),
            scenario_missing: content.scenario_missing_assets().iter().flat_map(|(_, m)| m.iter()).map(|m| ts_core::assets::normalize(m)).collect::<std::collections::BTreeSet<_>>().len(),
        }
    }

    fn total_missing(&self) -> usize {
        self.route_missing.len() + self.scenario_missing
    }
}

fn empty_state(ui: &mut egui::Ui, icon: &str, title: &str, text: &str) {
    ui.add_space(70.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon).size(46.0).color(MUTED));
        ui.add_space(6.0);
        ui.label(RichText::new(tr(title)).size(20.0).strong());
        ui.label(RichText::new(tr(text)).color(MUTED));
    });
}

impl App {
    pub(crate) fn route_detail(&mut self, ui: &mut egui::Ui) {
        let Some(folder) = self.selected.clone() else {
            empty_state(ui, "🚆", "Wähle links eine Strecke", "Die Assets werden danach automatisch geprüft.");
            return;
        };
        let name = self
            .routes
            .iter()
            .find(|r| r.folder == folder)
            .map(|r| r.display_name(&self.language).to_string())
            .unwrap_or_else(|| folder.clone());

        let route_dir = PathBuf::from(self.railworks.trim()).join("Content").join("Routes").join(&folder);
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).size(27.0).strong());
            theme::folder_button(ui, Some(&route_dir), &tr("Streckenordner öffnen"));
        });
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&folder).monospace().size(12.0).color(MUTED));
            ui.add_space(6.0);
            if self.checking || self.index_building {
                theme::chip(ui, tr(if self.index_building { "Index wird aufgebaut" } else { "Prüfung läuft" }), ACCENT);
                ui.spinner();
            } else if self.derived.is_some() {
                // counted right after the check, not only when the vehicle tab is opened
                let mut scen = std::mem::take(&mut self.scen);
                self.scan_missing(ui, &mut scen);
                let counting = scen.scan_running.load(std::sync::atomic::Ordering::Relaxed);
                self.scen = scen;
                let Some(d) = &self.derived else { return };
                let vehicles = self.route_missing_vehicles();
                match d.total_missing() {
                    0 if vehicles == 0 && !counting && self.report.as_ref().is_none_or(|(_, c)| c.unreadable.is_empty()) => {
                        theme::chip(ui, tr("✓ Vollständig"), OK);
                    }
                    0 => {}
                    n => {
                        theme::chip(ui, tf("× {} fehlend", &[&n]), BAD);
                    }
                }
                if vehicles > 0 {
                    theme::chip(ui, tf("× {} Fahrzeuge fehlen", &[&vehicles]), BAD);
                }
                if counting {
                    theme::chip(ui, tr("Fahrzeuge werden gezählt"), ACCENT);
                    ui.spinner();
                }
            }
            theme::chip(ui, tf("{} Szenarien", &[&self.scenarios.len()]), MUTED);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.checking || self.index_building;
                if ui
                    .add_enabled(!busy, egui::Button::new(format!("⟳ {}", tr("Neu prüfen"))))
                    .on_hover_text(tr("Liest Assets, Fahrzeuge und alle Prüfungen dieser Strecke neu ein, z. B. nach einer Installation."))
                    .clicked()
                {
                    refresh = true;
                }
            });
        });

        if self.confirm_delete {
            ui.add_space(8.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(62, 28, 32))
                .stroke(egui::Stroke::new(1.0, BAD.gamma_multiply(0.6)))
                .corner_radius(10.0)
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Strecke samt allen Dateien endgültig löschen?")).color(BAD).strong());
                        if theme::danger_button(ui, &tr("Ja, löschen")).clicked() {
                            self.pend.delete_now = true;
                        }
                        if ui.button(tr("Abbrechen")).clicked() {
                            self.confirm_delete = false;
                        }
                    });
                });
        }

        ui.add_space(10.0);
        let badge = |n: usize, c: Color32| if n > 0 { Some((n.to_string(), c)) } else { None };
        let (missing_n, stock_n, prov_n) = self
            .derived
            .as_ref()
            .map(|d| (d.total_missing(), d.stock.len(), d.providers.len()))
            .unwrap_or((0, 0, 0));
        let scen_n = self.scenarios.len();
        ui.horizontal_wrapped(|ui| {
            // seven tabs must fit one row at the default window width
            ui.spacing_mut().item_spacing.x = 2.0;
            for (tab, label, b) in [
                (RouteTab::Overview, "Übersicht", None),
                (RouteTab::Missing, "Fehlende Assets", badge(missing_n, BAD)),
                (RouteTab::Scenarios, "Szenarien", badge(scen_n, MUTED)),
                (RouteTab::MissingVehicles, "Fehlende Fahrzeuge", badge(self.route_missing_vehicles(), BAD)),
                (RouteTab::Stock, "Rollmaterial", badge(stock_n, MUTED)),
                (RouteTab::Providers, "Provider", badge(prov_n, MUTED)),
                (RouteTab::Tools, "Werkzeuge", None),
            ] {
                if theme::tab_pill(ui, &tr(label), b, self.rtab == tab) {
                    self.rtab = tab;
                }
            }
        });
        if refresh {
            self.refresh_checks();
        }
        ui.add_space(8.0);

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            let needs_report = matches!(self.rtab, RouteTab::Overview | RouteTab::Missing | RouteTab::Stock | RouteTab::Providers);
            if needs_report && self.report.is_none() {
                if self.checking || self.index_building {
                    empty_state(
                        ui,
                        "⏳",
                        if self.index_building { "Asset-Index wird aufgebaut" } else { "Strecke wird geprüft" },
                        if self.index_building { "Einmalig beim ersten Öffnen, danach geht es schneller." } else { "Das dauert je nach Größe der Strecke einen Moment." },
                    );
                } else {
                    empty_state(ui, "—", "Noch keine Prüfung", "Wähle die Strecke erneut, um zu prüfen.");
                }
                return;
            }
            match self.rtab {
                RouteTab::Overview => self.tab_overview(ui),
                RouteTab::Missing => self.tab_missing(ui),
                RouteTab::Scenarios => self.tab_scenarios(ui),
                RouteTab::MissingVehicles => self.tab_route_missing(ui),
                RouteTab::Stock => self.tab_stock(ui),
                RouteTab::Providers => self.tab_providers(ui),
                RouteTab::Tools => self.tab_route_tools(ui),
            }
        });
    }

    fn tab_overview(&mut self, ui: &mut egui::Ui) {
        self.refresh_route_summary();
        let (Some((rr, content)), Some(d)) = (&self.report, &self.derived) else { return };
        let bad_or_ok = |n: usize| if n > 0 { BAD } else { OK };
        let ambiguous_n = rr.ambiguous.len() + content.ambiguous.len();
        let sl = [
            tr("Fehlend in der Strecke"),
            tr("Fehlend in Aufgaben"),
            tr("Mehrdeutige Pfade"),
            tr("Szenarien"),
            tr("Rollmaterial"),
            "Provider / Products".to_string(),
            tr("Referenzen"),
            tr("Gelesene Dateien"),
        ];
        theme::stat_grid(
            ui,
            4,
            vec![
                (d.route_missing.len().to_string(), sl[0].as_str(), bad_or_ok(d.route_missing.len())),
                (d.scenario_missing.to_string(), sl[1].as_str(), bad_or_ok(d.scenario_missing)),
                (ambiguous_n.to_string(), sl[2].as_str(), if ambiguous_n > 0 { WARN } else { MUTED }),
                (self.scenarios.len().to_string(), sl[3].as_str(), TEXT),
                (d.stock.len().to_string(), sl[4].as_str(), TEXT),
                (d.providers.len().to_string(), sl[5].as_str(), TEXT),
                (content.references.len().to_string(), sl[6].as_str(), TEXT),
                (content.xml_files.to_string(), sl[7].as_str(), TEXT),
            ],
        );
        self.route_details_card(ui);

        theme::titled_card(ui, &tr("Berichte und Pakete"), &format!("Ausgabeordner: {}", self.out_dir), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Fehlende als CSV")).clicked() {
                    let mut rows: Vec<String> = rr.missing.iter().chain(content.missing.iter()).cloned().collect();
                    rows.sort();
                    rows.dedup();
                    self.pend.csv_job = Some(("missing", "Missing", rows));
                }
                if ui.button(tr("Fehlende mit Position")).clicked() {
                    let rows: Vec<String> = content
                        .missing_places
                        .iter()
                        .map(|p| match p.position {
                            Some(q) => format!(
                                "{},{},{},{},{:.1},{:.1},{}",
                                p.path.replace(',', " "), p.kind.label(), q.tile_x, q.tile_z, q.x, q.z, p.file
                            ),
                            None => format!("{},{},,,,,{}", p.path.replace(',', " "), p.kind.label(), p.file),
                        })
                        .collect();
                    self.pend.csv_job = Some(("missing_places", "Path,Kind,TileX,TileZ,X,Z,File", rows));
                }
                if ui
                    .button(tr("Als Textzeilen"))
                    .on_hover_text(tr("Eine Zeile je Vorkommen: Pfad.bin,(Scenery Item) on tile <Tile>.bin"))
                    .clicked()
                {
                    let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                    self.pend.report_lines = Some(line_report(&assets, &content.missing_places));
                }
                if ui.button(tr("Rollmaterial als CSV")).clicked() {
                    self.pend.csv_job = Some(("stock", "Stock", d.stock.clone()));
                }
                if theme::primary_button(ui, &tr("Assets paketieren")).clicked() {
                    self.pend.do_package = true;
                }
            });
        });

        theme::titled_card(ui, &tr("Zusatzprüfung"), &tr("Geometrie, Audio und Texturen der benutzten Blueprints."), |ui| match &self.extra {
            None => {
                let label = tr(if self.extra_running { "Zusatzprüfung läuft …" } else { "Zusatzprüfung starten" });
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.extra_running, egui::Button::new(label)).clicked() {
                        self.pend.start_extra = true;
                    }
                    if self.extra_running {
                        ui.spinner();
                    }
                });
            }
            Some(extra) => {
                for (title, missing_title, list) in [("Geometrie", "Fehlende Geometrie", &extra.geometry), ("Audio", "Fehlende Audio", &extra.audio), ("Texturen", "Fehlende Texturen", &extra.textures)] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr(title)).strong());
                        theme::chip(ui, tf("{} benutzt", &[&list.used.len()]), MUTED);
                        theme::chip(ui, tf("{} fehlend", &[&list.missing.len()]), if list.missing.is_empty() { OK } else { BAD });
                    });
                    if !list.missing.is_empty() {
                        ui.collapsing(tr(missing_title), |ui| {
                            for m in &list.missing {
                                ui.colored_label(BAD, format!("× {m}"));
                            }
                        });
                    }
                }
                if !extra.unreadable.is_empty() {
                    ui.collapsing(tf("Nicht lesbare Blueprints: {}", &[&extra.unreadable.len()]), |ui| {
                        for m in &extra.unreadable {
                            ui.monospace(m);
                        }
                    });
                }
            }
        });

        let invalid: Vec<&String> = rr.invalid.iter().chain(content.invalid.iter()).collect();
        let ambiguous: Vec<&(String, Vec<String>)> = rr.ambiguous.iter().chain(content.ambiguous.iter()).collect();
        if !invalid.is_empty() || !ambiguous.is_empty() {
            theme::titled_card(ui, &tr("Hinweise"), &tr("Kein fehlendes Asset, aber prüfenswert."), |ui| {
                if !invalid.is_empty() {
                    ui.collapsing(tf("⚠ Provider/Product fehlt ({})", &[&invalid.len()]), |ui| {
                        for m in &invalid {
                            ui.colored_label(WARN, m.as_str());
                        }
                    });
                }
                if !ambiguous.is_empty() {
                    ui.collapsing(tf("? Mehrdeutige Pfade ({})", &[&ambiguous.len()]), |ui| {
                        for (r, matches) in &ambiguous {
                            ui.collapsing(tf("{} ({} Treffer)", &[&r, &matches.len()]), |ui| {
                                for m in matches {
                                    ui.monospace(m);
                                }
                            });
                        }
                    });
                }
            });
        }
    }

    fn tab_missing(&mut self, ui: &mut egui::Ui) {
        let (Some((_, content)), Some(d)) = (&self.report, &self.derived) else { return };
        let scenarios = content.scenario_missing_assets();
        let mut track = false;

        theme::titled_card(
            ui,
            &tf("Strecke · {} fehlend", &[&d.route_missing.len()]),
            &tr("Gleise, Gebäude, Scenery und Netz der Strecke selbst. Ersetzen und Entfernen wirken auf Scenery-Items in losen Tiles."),
            |ui| {
                // The replacement field only serves the rows below: without missing assets it has no use.
                if !d.route_missing.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(tr("Ersatz-Asset:"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Object(&PathBuf::from(self.railworks.trim()).join("Assets")), true, &mut self.subst_to);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.subst_to)
                                    .hint_text(tr(r"Provider\Product\Pfad\Objekt.xml"))
                                    .desired_width(f32::INFINITY)
                                    .margin(Margin::symmetric(8, 6)),
                            );
                        });
                    });
                    ui.add_space(4.0);
                }
                if d.route_missing.is_empty() {
                    ui.colored_label(OK, tr("✓ Keine fehlenden Strecken-Assets."));
                }
                if !content.unreadable.is_empty() {
                    ui.collapsing(RichText::new(tf("{} Dateien der Strecke nicht lesbar: ihre Assets fehlen in dieser Liste", &[&content.unreadable.len()])).color(WARN), |ui| {
                        for (p, why) in &content.unreadable {
                            ui.label(format!("{}: {why}", p.display()));
                        }
                    });
                }
                let target_ok = crate::route_edit::clean_target(&self.subst_to).is_some();
                        for m in &d.route_missing {
                    let places: Vec<_> = content.missing_places.iter().filter(|p| &p.path == m).collect();
                    egui::Frame::new()
                        .fill(Color32::from_rgb(33, 28, 34))
                        .stroke(egui::Stroke::new(1.0, BAD.gamma_multiply(0.35)))
                        .corner_radius(8.0)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(format!("× {m}")).color(BAD).monospace());
                                if !places.is_empty() {
                                    theme::chip(ui, format!("{}×", places.len()), MUTED);
                                }
                            });
                            if !places.is_empty() {
                                occurrences(ui, m, &places);
                            }
                            let in_route_file = self.report.as_ref().is_some_and(|(r, _)| r.missing.contains(m));
                            let all: Vec<_> = content.missing_places.iter().filter(|p| &p.path == m).collect();
                            let note = |ui: &mut egui::Ui, text: String| {
                                ui.label(RichText::new(text).color(MUTED).size(12.0));
                            };
                            match crate::route_edit::row_fix(m, &all, in_route_file) {
                                RowFix::Scenery { other } => {
                                    ui.horizontal(|ui| {
                                        let replace = ui.add_enabled(target_ok, egui::Button::new(tr("Ersetzen …")).small());
                                        if replace.on_disabled_hover_text(tr(r"Bitte oben das Ersatz-Asset als Provider\Product\Pfad eintragen.")).clicked() {
                                            self.pend.subst_action = Some((m.clone(), false));
                                        }
                                        if ui.small_button(tr("Entfernen …")).clicked() {
                                            self.pend.subst_action = Some((m.clone(), true));
                                        }
                                    });
                                    if other > 0 {
                                        note(ui, tf("{} weitere Vorkommen liegen in .ap-Archiven oder Netzdateien und bleiben unverändert.", &[&other]));
                                    }
                                }
                                RowFix::Track => {
                                    note(ui, tr("Gleistyp: wird über „Gleistyp tauschen“ ersetzt."));
                                    if ui.small_button(tr("Gleistyp tauschen …")).clicked() {
                                        track = true;
                                    }
                                }
                                RowFix::Network => note(ui, tr("Steht nur in Netzdateien (Lofts, Straßen, Gleisregeln): Ersetzen ist dort nicht möglich.")),
                                RowFix::Packed => note(ui, tr("Liegt nur in .ap-Archiven der Strecke: Ersetzen ist nicht möglich.")),
                                RowFix::RouteFile => note(ui, tr("Wird in RouteProperties.xml genannt: hier nicht ersetzbar.")),
                                RowFix::Unknown => note(ui, tr("Keine Fundstelle: hier nicht ersetzbar.")),
                            }
                        });
                }
            },
        );

        theme::titled_card(
            ui,
            &tf("Aufgaben · {} fehlend in {} Szenarien", &[&d.scenario_missing, &scenarios.len()]),
            &tr("Nur für eine Aufgabe nötig, die Strecke braucht sie nicht."),
            |ui| {
                if scenarios.is_empty() {
                    ui.colored_label(OK, tr("✓ Keine fehlenden Aufgaben-Assets."));
                }
                for (s, missing) in &scenarios {
                    ui.collapsing(tf("{} · {} fehlend", &[&s.name, &missing.len()]), |ui| {
                        ui.label(RichText::new(&s.folder).monospace().color(MUTED).size(12.0));
                        for m in missing {
                            ui.colored_label(Color32::from_rgb(225, 150, 115), format!("× {m}"));
                        }
                    });
                }
            },
        );

        theme::titled_card(ui, &tr("Objekt suchen"), &tr("Alle Vorkommen eines Blueprints in den Tiles der Strecke, mit Tile und Position."), |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.obj_query)
                        .hint_text(tr("Teil des Blueprint-Pfads, z. B. GSi_COOP"))
                        .desired_width(380.0)
                        .margin(Margin::symmetric(8, 6)),
                );
                if ui.add_enabled(!self.obj_running, egui::Button::new(tr("Suchen"))).on_hover_text(tr("Beim ersten Mal langsam.")).clicked() {
                    self.pend.start_object_search = true;
                }
                if self.obj_running {
                    ui.spinner();
                }
            });
            if !self.obj_hits.is_empty() {
                theme::chip(ui, tf("{} Treffer", &[&self.obj_hits.len()]), ACCENT);
                egui::ScrollArea::vertical().id_salt("obj_hits").max_height(240.0).show(ui, |ui| {
                    for h in &self.obj_hits {
                        ui.monospace(match h.position {
                            Some(q) => format!("{} · ({}) {} · Tile {}, {} · X {:.1} · Z {:.1}", h.path, h.kind.label(), h.file, q.tile_x, q.tile_z, q.x, q.z),
                            None => format!("{} · ({}) {}", h.path, h.kind.label(), h.file),
                        });
                    }
                });
            }
            self.all_used_ui(ui);
        });
            if track {
            self.open_track_dialog();
        }
    }

    fn tab_stock(&mut self, ui: &mut egui::Ui) {
        let Some(d) = &self.derived else { return };
        theme::titled_card(ui, &tf("Rollmaterial · {} Blueprints", &[&d.stock.len()]), &tr("Alle Fahrzeuge, die die Strecke und ihre Szenarien benutzen."), |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.stock_filter)
                        .hint_text(tr("🔍  Filtern …"))
                        .desired_width(300.0)
                        .margin(Margin::symmetric(8, 6)),
                );
                if ui.button(tr("Als CSV")).clicked() {
                    self.pend.csv_job = Some(("stock", "Stock", d.stock.clone()));
                }
            });
            let f = self.stock_filter.to_lowercase();
            ui.add_space(4.0);
            let assets = PathBuf::from(self.railworks.trim()).join("Assets");
            let index = self.index.as_deref();
            for s in d.stock.iter().filter(|s| f.is_empty() || s.to_lowercase().contains(&f)) {
                // wrapped: a very long path must not widen the card beyond the window
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Label::new(RichText::new(s).monospace()).wrap());
                    theme::folder_button_with(ui, &tr("Ordner des Blueprints öffnen (liegt er in einer .ap-Datei, wird diese markiert; fehlt er, der tiefste vorhandene Ordner)"), || {
                        ts_core::open_path::asset_open_path_in(index, &assets, s)
                    });
                });
            }
        });
    }

    fn tab_providers(&mut self, ui: &mut egui::Ui) {
        let Some(d) = &self.derived else { return };
        let mut show_unused: Option<(String, String)> = None;
        let mut show_used: Option<(String, String)> = None;
        theme::titled_card(ui, &tf("Provider / Products · {}", &[&d.providers.len()]), &tr("Welche Content-Pakete die Strecke benutzt."), |ui| {
            egui::Grid::new("providers").num_columns(4).min_col_width(60.0).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
                ui.label(RichText::new(tr("Provider \\ Product")).color(MUTED).size(12.0));
                ui.label(RichText::new(tr("Benutzt")).color(MUTED).size(12.0));
                ui.label(RichText::new(tr("Fehlend")).color(MUTED).size(12.0));
                ui.label("");
                ui.end_row();
                let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                for p in &d.providers {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}\\{}", p.provider, p.product));
                        theme::folder_button_with(ui, &tr("Ordner des Pakets unter Assets öffnen"), || {
                            let prov = assets.join(&p.provider);
                            let prod = prov.join(&p.product);
                            Some(if prod.is_dir() { prod } else { prov })
                        });
                    });
                    ui.label(p.used.to_string());
                    if p.missing > 0 {
                        ui.colored_label(BAD, p.missing.to_string());
                    } else {
                        ui.colored_label(OK, "0");
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button(tr("Ungenutzte")).on_hover_text(tr("Blueprints dieses Pakets (Scenery, RailVehicles), die die Strecke nicht benutzt")).clicked() {
                            show_unused = Some((p.provider.clone(), p.product.clone()));
                        }
                        if ui.small_button(tr("Benutzte")).on_hover_text(tr("Blueprints dieses Pakets, die die Strecke (inkl. Szenarien) benutzt")).clicked() {
                            show_used = Some((p.provider.clone(), p.product.clone()));
                        }
                    });
                    ui.end_row();
                }
            });
        });
        if let (Some((prov, prod)), Some((_, content))) = (show_used, &self.report) {
            let mut list: Vec<String> = content
                .blueprints
                .iter()
                .filter(|b| b.provider.eq_ignore_ascii_case(&prov) && b.product.eq_ignore_ascii_case(&prod))
                .map(|b| b.path())
                .collect();
            list.sort_by_key(|k| k.to_lowercase());
            list.dedup();
            self.unused_items = Some((format!("benutzt: {prov}{}{prod}", char::from(92)), list));
        }
        if let (Some((prov, prod)), Some(index), Some((_, content))) = (show_unused, &self.index, &self.report) {
            let list = ts_core::content::unused_items(index, &content.blueprints, &prov, &prod);
            self.unused_items = Some((format!("{prov}{}{prod}", char::from(92)), list));
        }
        if let Some((name, list)) = &self.unused_items {
            let shown = match name.strip_prefix("benutzt: ") {
            Some(rest) => tf("benutzt: {}", &[&rest]),
            None => tf("Ungenutzt in {}", &[&name]),
        };
            theme::titled_card(ui, &format!("{} · {}", shown, list.len()), &tr("Ungenutzt: Kleinschreibung (Index-Form), nur .xml-Blueprints unter Scenery und RailVehicles."), |ui| {
                egui::ScrollArea::vertical().id_salt("unused").max_height(260.0).show(ui, |ui| {
                    for k in list {
                        ui.monospace(k);
                    }
                });
            });
        }
        let used_vec: Vec<(String, String, usize)> = self.derived.as_ref().map(|d| d.providers.iter().map(|p| (p.provider.clone(), p.product.clone(), p.used)).collect()).unwrap_or_default();
        theme::titled_card(
            ui,
            &tr("Preload-Liste"),
            &tr("Trägt benutzte Provider/Product, die in RouteProperties.xml (RBlueprintSetPreLoad) fehlen, nach. Legt eine .bak an und löscht die .MD5."),
            |ui| {
                if theme::primary_button(ui, &tr("Preload-Liste ergänzen")).clicked() {
                    self.pend.fix_preload = Some(used_vec.iter().map(|p| (p.0.clone(), p.1.clone())).collect());
                }
                self.preload_list_ui(ui, &used_vec);
            },
        );
    }

    /// The scenario tab: list page or the edit page of one scenario (`scenario_list_view`, `scenario_editor_view`).
    fn tab_scenarios(&mut self, ui: &mut egui::Ui) {
        self.scenarios_tab(ui);
    }

    /// Tools that act on the selected route.
    fn tab_route_tools(&mut self, ui: &mut egui::Ui) {
        let rw = PathBuf::from(self.railworks.trim());
        let folder = self.selected.clone().unwrap_or_default();
        let dir = rw.join("Content").join("Routes").join(&folder);
        let out = PathBuf::from(self.out_dir.trim());
        let mut task: Option<(String, Box<dyn FnOnce() -> Result<String, String> + Send>)> = None;

        theme::titled_card(ui, &tr("Strecke"), "", |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("RouteProperties aus .bak zurück")).on_hover_text(tr("Stellt RouteProperties.xml aus der einmaligen Sicherung wieder her (Wetter, Preload …).")).clicked() {
                    let f = dir.join("RouteProperties.xml");
                    if f.with_extension("xml.bak").is_file() {
                        self.restore_props = Some(f);
                    } else {
                        self.status = tr("Keine .bak vorhanden: nichts geändert.");
                    }
                }
                if ui.button(tr("RouteProperties prüfen")).on_hover_text(tr("Nur lesend: RouteProperties.xml auf fehlende Teile prüfen.")).clicked() {
                    let dir = dir.clone();
                    task = Some((tr("RouteProperties prüfen"), Box::new(move || {
                        let f = ts_core::tools::check_route_template(&dir);
                        Ok(if f.is_empty() { tr("RouteProperties.xml sieht in Ordnung aus.") } else { f.join(" · ") })
                    })));
                }
                if ui.button(tr("Strecke klonen (neue ID)")).clicked() {
                    let routes = rw.join("Content").join("Routes");
                    let folder = folder.clone();
                    task = Some((tr("Strecke klonen"), Box::new(move || {
                        let new_id = new_route_id();
                        ts_core::tools::copy_route_with_names(&routes, &folder, &new_id)
                            .map(|(n, r)| if r.lan_files > 0 {
                                tf("Strecke geklont: {} Dateien, Name in {} Sprachdateien übernommen → {} (Strecken neu laden)", &[&n, &r.lan_files, &new_id])
                            } else {
                                tf("Strecke geklont: {} Dateien → {} (Strecken neu laden)", &[&n, &new_id])
                            })
                            .map_err(|e| e.to_string())
                    })));
                }
                if theme::danger_button(ui, &tr("Strecke löschen …")).clicked() {
                    self.confirm_delete = true;
                }
            });
        });

        if let Some(f) = self.restore_props.clone() {
            let answer = crate::scenario_list_view::dialog(ui.ctx(), &tr("Sicherung wiederherstellen?"), &tr("RouteProperties.xml wird durch die Sicherung .bak ersetzt. Der jetzige Stand wird vorher als .bak1, .bak2 … gesichert."), &tr("Wiederherstellen"), true, |ui| {
                ui.label(RichText::new(f.display().to_string()).monospace().size(12.0));
            });
            if answer == Some(true) {
                self.status = match ts_core::tools::restore_from_bak(&f) {
                    Ok(true) => tr("RouteProperties.xml aus .bak wiederhergestellt."),
                    Ok(false) => tr("Keine .bak vorhanden: nichts geändert."),
                    Err(e) => tf("Wiederherstellen fehlgeschlagen: {}", &[&e]),
                };
            }
            if answer.is_some() {
                self.restore_props = None;
            }
        }

        self.ensure_weather(false);
        let current = std::fs::read(dir.join("RouteProperties.xml"))
            .ok()
            .and_then(|b| ts_core::weather::route_weather(&String::from_utf8_lossy(&b)));
        let mut set_weather: Option<ts_core::weather::WeatherRef> = None;
        theme::titled_card(ui, &tr("Wetter der Strecke"), &tr("Ändert das Wetter-Blueprint in RouteProperties.xml (lose Strecken; .bak, .MD5 wird gelöscht). Gelistet werden Wetterdateien aus Assets, auch aus .ap-Archiven."), |ui| {
            match &current {
                Some(c) => ui.label(RichText::new(tf("Aktuell: {} / {} / {}", &[&c.provider, &c.product, &c.id])).color(MUTED)),
                None => ui.label(RichText::new(tr("Kein Wetter-Blueprint in RouteProperties.xml")).color(MUTED)),
            };
            let list = self.weather_list.clone().unwrap_or_default();
            if self.weather_list.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr("Wetterdateien werden gesucht (auch in .ap) …")).color(MUTED));
                });
            } else if list.is_empty() {
                ui.label(tr("Keine Wetterdateien in Assets gefunden."));
            } else {
                self.weather_sel = self.weather_sel.min(list.len() - 1);
                let label = |w: &ts_core::weather::WeatherRef| format!("{} · {}", w.provider, w.id.trim_start_matches("Weather\\").trim_end_matches(".xml"));
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("weather_sel")
                        .width(360.0)
                        .selected_text(label(&list[self.weather_sel]))
                        .show_ui(ui, |ui| {
                            for (i, w) in list.iter().enumerate() {
                                ui.selectable_value(&mut self.weather_sel, i, label(w));
                            }
                        });
                    if theme::primary_button(ui, &tr("Setzen")).clicked() {
                        set_weather = Some(list[self.weather_sel].clone());
                    }
                    if ui.add_enabled(!self.weather_loading, egui::Button::new(tr("Neu einlesen"))).on_hover_text(tr("Liest die Wetterdateien aus Assets noch einmal, zum Beispiel nach dem Installieren.")).clicked() {
                        self.ensure_weather(true);
                    }
                    if self.weather_loading && self.weather_list.is_some() {
                        ui.spinner();
                    }
                });
            }
        });
        ui.add_space(10.0);
        theme::titled_card(
            ui,
            &tr("Streckenbeschreibung"),
            &tr("Schreibt RouteInformation/En/Description.html nach einer festen Vorlage. Leere Felder werden übersprungen; eine vorhandene Datei bekommt einmalig eine .bak."),
            |ui| {
                for (i, hint) in ["Titel", "Untertitel", "Absatz 1", "Absatz 2", "Absatz 3"].iter().enumerate() {
                    ui.add(egui::TextEdit::singleline(&mut self.desc[i]).hint_text(tr(*hint)).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
                }
                if theme::primary_button(ui, &tr("Beschreibung schreiben")).clicked() {
                    let d = &self.desc;
                    let html = ts_core::tools::build_description(&d[0], &d[1], [&d[2], &d[3], &d[4]]);
                    self.status = match ts_core::tools::write_route_description(&dir, &html) {
                        Ok(f) => tf("Beschreibung geschrieben: {}", &[&f.display()]),
                        Err(e) => tf("Fehler: {}", &[&e]),
                    };
                }
            },
        );
        ui.add_space(10.0);
        let mut remove_mixmap = false;
        let mut swap_track = false;
        let (mm_files, mm_bytes) = ts_core::tools::terrain_textures_size(&dir);
        theme::titled_card(
            ui,
            &tr("Geländetexturen entfernen"),
            &tr("Verschiebt die Dateien im MixMap-Ordner der Strecke in eine nummerierte Sicherung (MixMap.bak, MixMap.bak1 …); nichts wird gelöscht. Ohne diese Dateien sollte das Spiel Standard-Gras zeigen (nicht im Spiel geprüft)."),
            |ui| {
                ui.label(RichText::new(tf("MixMap: {} Dateien, {} MB", &[&mm_files, &format!("{:.1}", mm_bytes as f64 / 1_048_576.0)])).color(MUTED));
                if mm_files > 0 {
                    if self.confirm_mixmap {
                        if theme::danger_button(ui, &tf("Ja, {} Dateien in Sicherung verschieben", &[&mm_files])).clicked() {
                            remove_mixmap = true;
                        }
                    } else if ui.button(tr("Entfernen …")).clicked() {
                        self.confirm_mixmap = true;
                    }
                }
            },
        );
        ui.add_space(10.0);
        theme::titled_card(ui, &tr("Daten herausziehen"), &tr("Legt Dateien im Ausgabeordner ab."), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("RouteProperties.xml").clicked() {
                    let (dir, out) = (dir.clone(), out.join("properties"));
                    task = Some(("Properties".to_string(), Box::new(move || {
                        extract_properties(&dir, &out, false).map(|n| tf("{} Dateien → {}", &[&n, &out.display()])).map_err(|e| e.to_string())
                    })));
                }
                if ui.button(tr("Route- und ScenarioProperties.xml")).clicked() {
                    let (dir, out) = (dir.clone(), out.join("properties"));
                    task = Some(("Properties".to_string(), Box::new(move || {
                        extract_properties(&dir, &out, true).map(|n| tf("{} Dateien → {}", &[&n, &out.display()])).map_err(|e| e.to_string())
                    })));
                }
                if ui.button(tr("Szenarien aus .ap entpacken")).on_hover_text(tr("Legt Szenarien, die nur in einem Archiv der Strecke liegen, als lose Dateien in der Strecke ab (nichts wird überschrieben).")).clicked() {
                    let dir = dir.clone();
                    task = Some((tr("Szenarien entpacken"), Box::new(move || {
                        ts_core::tools::extract_route_scenarios(&dir)
                            .map(|(w, k)| tf("{} Dateien entpackt, {} existierten schon", &[&w, &k]))
                            .map_err(|e| e.to_string())
                    })));
                }
                if ui.button(tr(".ap-Archive entpacken")).clicked() {
                    let dir = dir.clone();
                    let out = out.join(format!("{folder}_unpacked"));
                    task = Some((tr("Entpacken"), Box::new(move || {
                        let mut n = 0;
                        for ap in list_ap_files(&dir) {
                            n += unpack_ap(&ap, &out).map_err(|e| e.to_string())?;
                        }
                        Ok(tf("{} Dateien entpackt → {}", &[&n, &out.display()]))
                    })));
                }
            });
        });

        theme::titled_card(
            ui,
            &tr("Gleise heben oder senken"),
            &tr("Verschiebt alle Gleispunkte in Networks\\tracks.bin um den Betrag in Metern (negativ = senken, -0.2 = 20 cm tiefer). Legt eine .bak an."),
            |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.track_delta).desired_width(90.0).hint_text("-0.2").margin(Margin::symmetric(8, 6)));
                    ui.label("m");
                    let oid = egui::Id::unique("track_objects");
                    let mut objects = ui.data(|d| d.get_temp::<bool>(oid)).unwrap_or(false);
                    if ui.checkbox(&mut objects, tr("auch Objekte am Gleis")).on_hover_text(tr("Verschiebt auch Schalthebel und andere Objekte, die in tracks.bin am Gleis stehen.")).changed() {
                        ui.data_mut(|d| d.insert_temp(oid, objects));
                    }
                    if theme::primary_button(ui, &tr("Anwenden")).clicked() {
                        match self.track_delta.trim().replace(',', ".").parse::<f32>() {
                            Ok(delta) if delta != 0.0 => {
                                let (dir, serz) = (dir.clone(), rw.join("serz64.exe"));
                                task = Some((tr("Gleis heben/senken"), Box::new(move || {
                                    let work = std::env::temp_dir().join("ts-tools-track-work");
                                    ts_core::trackheight::raise_lower_track(&dir, &serz, &work, delta, objects)
                                        .map(|(n, moved)| tf("{} Gleishöhen und {} Objekte um {} m verschoben (tracks.bin.bak angelegt)", &[&n, &moved, &delta]))
                                        .map_err(|e| e.to_string())
                                })));
                            }
                            _ => self.status = tr("Bitte einen Betrag in Metern eintragen, z. B. -0.2"),
                        }
                    }
                    ui.separator();
                    if ui.button(tr("Gleistyp tauschen …")).on_hover_text(tr("Ersetzt einen Gleistyp der Strecke durch einen anderen, mit Vorschau und Sicherung.")).clicked() {
                        swap_track = true;
                    }
                });
            },
        );
        if swap_track {
            self.open_track_dialog();
        }
        if remove_mixmap {
            self.confirm_mixmap = false;
            self.status = match ts_core::tools::remove_terrain_textures(&dir) {
                Ok((n, Some(bak))) => tf("{} Geländetexturen in {} gesichert (MixMap ist leer).", &[&n, &bak.file_name().unwrap_or_default().to_string_lossy()]),
                Ok(_) => tr("Keine Geländetexturen vorhanden."),
                Err(e) => tf("Entfernen fehlgeschlagen: {}", &[&e]),
            };
        }
        if let Some(w) = set_weather {
            self.status = match ts_core::weather::set_route_weather(&dir, &w) {
                Ok(_) => tf("Wetter gesetzt: {} (Sicherung: RouteProperties.xml.bak)", &[&w.id]),
                Err(e) => tf("Wetter setzen fehlgeschlagen: {}", &[&e]),
            };
        }
        if let Some((label, f)) = task {
            self.spawn_task(&label, f);
        }
    }
}

/// The places of one missing asset, folded. The id carries the path: with one shared id no header of several rows opens.
fn occurrences(ui: &mut egui::Ui, path: &str, places: &[&ts_core::content::MissingPlace]) -> egui::Response {
    egui::CollapsingHeader::new(tr("Vorkommen")).id_salt(("Vorkommen", path)).show(ui, |ui| {
        for p in places {
            ui.monospace(match p.position {
                Some(q) => format!(
                    "({}) Tile {}, {} · X {:.1} · Z {:.1} · {}",
                    p.kind.label(), q.tile_x, q.tile_z, q.x, q.z, p.file
                ),
                None => format!("({}) {}", p.kind.label(), p.file),
            });
        }
    })
    .header_response
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    #[test]
    fn a_click_opens_the_occurrences_of_one_of_several_missing_assets() {
        let ctx = egui::Context::default();
        let place = ts_core::content::MissingPlace { path: "a".into(), kind: ts_core::content::ItemKind::Scenery, file: "f".into(), position: None, packed: false };
        let mut rects = [egui::Rect::NOTHING; 2];
        let mut heights = [0.0_f32; 2];
        let mut run = |events: Vec<egui::Event>, rects: &mut [egui::Rect; 2], heights: &mut [f32; 2]| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 600.0))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                for (i, path) in ["a", "b"].into_iter().enumerate() {
                    let row = egui::Frame::new().show(ui, |ui| super::occurrences(ui, path, &[&place]));
                    rects[i] = row.inner.rect;
                    heights[i] = row.response.rect.height();
                }
            });
            out.textures_delta.clear();
        };
        run(Vec::new(), &mut rects, &mut heights);
        let closed = heights[0];
        let pos = rects[0].center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        run(vec![egui::Event::PointerMoved(pos)], &mut rects, &mut heights);
        run(vec![button(true)], &mut rects, &mut heights);
        run(vec![button(false)], &mut rects, &mut heights);
        for _ in 0..30 {
            run(Vec::new(), &mut rects, &mut heights);
        }
        assert!(heights[0] > closed, "the clicked row opens");
        assert_eq!(heights[1], closed, "the other row stays closed");
    }
}
