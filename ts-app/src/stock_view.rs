//! Rolling stock page: PreLoad folders on the left, consists and fragments of the chosen folder on the right.

use super::*;
use crate::i18n;
use crate::theme::{self, *};
use eframe::egui::{Margin, Stroke};

impl App {
    pub(crate) fn consists_ui(&mut self, ui: &mut egui::Ui) {
        self.qd_ui(ui.ctx());
        // an open consist has the page to itself
        if let Some(ed) = &self.cons.edit {
            if ed.set.is_some() {
                self.train_set_editor(ui);
            } else {
                self.consist_editor(ui);
            }
            self.train_set_dialogs(ui.ctx());
            return;
        }
        let mut load_folder: Option<PathBuf> = None;
        let mut start_edit: Option<usize> = None;
        let mut take_over: Option<usize> = None;
        let mut show_sets = false;
        let mut rescan = !self.cons.scanned;
        self.cons.scanned = true;

        egui::Panel::left("preloads")
            .resizable(true)
            .default_size(340.0)
            .size_range(260.0..=560.0)
            .frame(egui::Frame::new().fill(BG).stroke(Stroke::new(1.0, BORDER)).inner_margin(Margin::same(14)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(i18n::tr("Rollmaterial")).size(20.0).strong());
                    theme::chip(ui, format!("{}", self.cons.folders.len()), MUTED);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!self.cons.scanning, egui::Button::new(i18n::tr("↻ Neu suchen")).small()).clicked() {
                            rescan = true;
                        }
                        // while the list is still empty, its own spinner is shown there
                        if self.cons.scanning && !self.cons.folders.is_empty() {
                            ui.spinner();
                        }
                    });
                });
                ui.label(RichText::new(i18n::tr("Ordner mit Consists und Fragmenten (PreLoad)")).color(MUTED).size(12.0));
                ui.add_space(4.0);
                if crate::view::list_row(ui, &i18n::tr("Verbände"), &i18n::tr("Eigene Fahrzeugfolgen"), self.cons.selected.is_none(), None) {
                    show_sets = true;
                }
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.cons.filter)
                        .hint_text(i18n::tr("🔍  Ordner suchen …"))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 8)),
                );
                ui.add_space(6.0);
                let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                let filter = self.cons.filter.to_lowercase();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    if self.cons.folders.is_empty() {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| {
                            if self.cons.scanning || rescan {
                                ui.spinner();
                                ui.label(RichText::new(i18n::tr("Ordner werden gesucht …")).color(MUTED));
                            } else {
                                ui.label(RichText::new(i18n::tr("Keine Ordner gefunden")).color(MUTED));
                            }
                        });
                    }
                    for f in &self.cons.folders {
                        let rel = f.strip_prefix(&assets).unwrap_or(f).display().to_string();
                        if !filter.is_empty() && !rel.to_lowercase().contains(&filter) {
                            continue;
                        }
                        let mut parts = rel.split('\\');
                        let provider = parts.next().unwrap_or("").to_string();
                        let rest: Vec<&str> = parts.collect();
                        let (title, sub) = match rest.split_last() {
                            Some((_, head)) if !head.is_empty() => (rest.join("\\"), provider.clone()),
                            _ => (rel.clone(), String::new()),
                        };
                        let selected = self.cons.selected.as_ref() == Some(f);
                        if crate::view::list_row(ui, &title, &sub, selected, None) {
                            load_folder = Some(f.clone());
                        }
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                let Some(folder) = self.cons.selected.clone() else {
                    self.train_sets_page(ui);
                    return;
                };
                let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                ui.label(RichText::new(folder.strip_prefix(&assets).unwrap_or(&folder).display().to_string()).size(22.0).strong());
                if self.index.is_none() || self.cons.loading {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(if self.index.is_none() { i18n::tr("Asset-Index wird aufgebaut …") } else { i18n::tr("Consists werden gelesen …") }).color(MUTED));
                    });
                    if self.index.is_none() && !self.index_building {
                        ui.add_space(4.0);
                        if ui.button(i18n::tr("Asset-Index aufbauen")).clicked() {
                            self.start_index_build();
                        }
                    }
                    return;
                }
                let with_missing = self.cons.files.iter().filter(|c| !c.missing.is_empty()).count();
                ui.horizontal(|ui| {
                    theme::chip(ui, i18n::tf("{} Dateien", &[&self.cons.files.len()]), MUTED);
                    if with_missing > 0 {
                        theme::chip(ui, i18n::tf("× {} mit fehlenden Fahrzeugen", &[&with_missing]), BAD);
                    } else {
                        theme::chip(ui, i18n::tr("✓ Alle Fahrzeuge vorhanden"), OK);
                    }
                });
                ui.add_space(8.0);

                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    for (idx, c) in self.cons.files.iter().enumerate() {
                        let kind = match c.consist.kind {
                            ConsistKind::Consist => i18n::tr("Consist"),
                            ConsistKind::Fragment => i18n::tr("Fragment"),
                        };
                        let file = c.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        theme::card(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(if c.consist.name.is_empty() { i18n::tr("(ohne Namen)") } else { c.consist.name.clone() }).size(15.5).strong());
                                theme::chip(ui, kind.clone(), ACCENT);
                                theme::chip(ui, i18n::tf("{} Fahrzeuge", &[&c.consist.vehicles.len()]), MUTED);
                                if !c.missing.is_empty() {
                                    theme::chip(ui, i18n::tf("× {} fehlend", &[&c.missing.len()]), BAD);
                                }
                            });
                            ui.label(RichText::new(&file).monospace().size(11.5).color(MUTED));
                            if !c.consist.loco_name.is_empty() {
                                ui.label(
                                    RichText::new(i18n::tf(
                                        "Lok: {} · {} · {}{}",
                                        &[
                                            &c.consist.loco_name,
                                            &c.consist.engine_type,
                                            &c.consist.consist_type,
                                            &if c.consist.drivable { i18n::tr(" · fahrbar") } else { String::new() },
                                        ],
                                    ))
                                    .color(MUTED)
                                    .size(12.5),
                                );
                            }
                            ui.horizontal(|ui| {
                                if ui.small_button(i18n::tr("Bearbeiten")).clicked() {
                                    start_edit = Some(idx);
                                }
                                if ui.small_button(i18n::tr("Als Verband übernehmen")).clicked() {
                                    take_over = Some(idx);
                                }
                            });
                            ui.collapsing(i18n::tr("Fahrzeuge anzeigen"), |ui| {
                                for v in &c.consist.vehicles {
                                    let path = v.blueprint.path();
                                    let text = format!("{}{path}", if v.flipped { i18n::tr("(gedreht) ") } else { String::new() });
                                    if c.missing.contains(&path) {
                                        ui.colored_label(BAD, format!("× {text}"));
                                    } else {
                                        ui.monospace(text);
                                    }
                                }
                            });
                        });
                    }
                });
            });

        if rescan {
            let assets = PathBuf::from(self.railworks.trim()).join("Assets");
            self.status = i18n::tr("Suche PreLoad-Ordner …");
            self.cons.scanning = true;
            let tx = self.tx.clone();
            thread::spawn(move || {
                let _ = tx.send(Job::Preloads(find_preload_folders(&assets)));
            });
        }
        if let Some(i) = start_edit {
            let c = &self.cons.files[i];
            self.cons.edit = Some(ConsistEdit::new(c.path.clone(), c.consist.name.clone(), c.consist.vehicles.clone()));
        }
        if let Some(i) = take_over {
            let c = &self.cons.files[i];
            let name = if c.consist.name.is_empty() { c.path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { c.consist.name.clone() };
            let vehicles = c.consist.vehicles.clone();
            self.take_over_train_set(&name, &vehicles);
        }
        if show_sets {
            self.cons.selected = None;
            self.cons.files.clear();
            self.cons.loading = false;
        }
        self.train_set_dialogs(ui.ctx());
        if let Some(folder) = load_folder {
            self.cons.selected = Some(folder);
            self.cons.files.clear();
            self.cons.edit = None;
            self.load_consists();
        }
    }
}
