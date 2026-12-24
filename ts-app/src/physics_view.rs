//! "Physik-Tabelle" section of the editor page: filterable grid Item | Data | Key
//! over the open engine blueprint or engine simulation blueprint.
//!
//! Layout, row list and behaviour are not verified in a real RailWorks run.
//! Number, bool and text rows are editable. Save uses a numbered
//! backup (`.bak`, `.bak1` ..) and then the editor's normal save path.

use super::*;
use crate::theme::*;
use std::collections::HashMap;
use ts_core::physics::{self, DocKind, PhysRow, RowKind};
use crate::i18n::{tf, tr};

const ROW_H: f32 = 24.0;

/// State of the physics table.
#[derive(Default)]
pub(crate) struct PhysicsState {
    filter: String,
    /// `None`: choose steam/diesel automatically for simulation files.
    steam: Option<bool>,
    show_missing: bool,
    rows: Vec<PhysRow>,
    /// (text hash, kind) the cached rows were built from.
    built_for: Option<(u64, DocKind)>,
    /// Edit buffers by row index.
    edits: HashMap<usize, String>,
    status: String,
}

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn kind_name(k: RowKind) -> String {
    match k {
        RowKind::Num => tr("Zahl"),
        RowKind::Bool => tr("Ja/Nein"),
        RowKind::Text => tr("Text"),
        RowKind::Ref => tr("Verweis (nur lesen)"),
        RowKind::Csv => tr("Kurvendatei"),
    }
}

impl App {
    pub(crate) fn physics_section(&mut self, ui: &mut egui::Ui, serz: &std::path::Path, work: &std::path::Path) {
        let Some(doc) = physics::detect(&self.ed.text, self.physics.steam) else { return };
        ui.add_space(8.0);
        let title = match doc {
            DocKind::Blueprint => tr("Physik-Tabelle (Fahrzeug-Blueprint)"),
            DocKind::SimDiesel => tr("Physik-Tabelle (Simulation Diesel/Elektro)"),
            DocKind::SimSteam => tr("Physik-Tabelle (Simulation Dampf)"),
        };
        egui::CollapsingHeader::new(RichText::new(title).strong()).id_salt("physics_table").default_open(false).show(ui, |ui| {
            ui.label(
                RichText::new(tr("Item = XML-Tag, Data = Rohwert ohne Einheit, Key = Abschnitt. Zahlen, Ja/Nein und Text sind editierbar. Nicht gegen einen echten RailWorks-Lauf geprüft."))
                    .color(MUTED)
                    .size(12.5),
            );
            // Rebuild the cache when the text or the table kind changed.
            let key = (hash(&self.ed.text), doc);
            if self.physics.built_for != Some(key) {
                self.physics.rows = physics::build_rows(&self.ed.text, doc);
                self.physics.built_for = Some(key);
                self.physics.edits.clear();
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.physics.filter).hint_text(tr("Filter (Tag, Wert, Abschnitt)")).desired_width(240.0));
                if !matches!(doc, DocKind::Blueprint) {
                    ui.label(tr("Art:"));
                    let st = &mut self.physics.steam;
                    ui.selectable_value(st, None, tr("Auto"));
                    ui.selectable_value(st, Some(false), tr("Diesel/Elektro"));
                    ui.selectable_value(st, Some(true), tr("Dampf"));
                }
                ui.checkbox(&mut self.physics.show_missing, &tr("Fehlende Tags zeigen"));
            });

            let needle = self.physics.filter.trim().to_lowercase();
            let shown: Vec<usize> = self
                .physics
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| (r.found || self.physics.show_missing) && (needle.is_empty() || {
                    format!("{} {} {}", r.label, r.value, r.key).to_lowercase().contains(&needle)
                }))
                .map(|(i, _)| i)
                .collect();
            let listed_found = self.physics.rows.iter().filter(|r| r.listed && r.found).count();
            let missing = self.physics.rows.iter().filter(|r| !r.found).count();
            let extra = self.physics.rows.iter().filter(|r| !r.listed).count();
            ui.label(
                RichText::new(tf(
                    "{} von {} Zeilen sichtbar; {} Listen-Tags gefunden, {} fehlen, {} weitere Zahlenfelder angehängt.",
                    &[&shown.len(), &self.physics.rows.len(), &listed_found, &missing, &extra],
                ))
                .color(MUTED)
                .size(12.5),
            );

            let (wi, wd, wk) = (230.0, 280.0, (ui.available_width() - 230.0 - 280.0 - 60.0).max(160.0));
            ui.horizontal(|ui| {
                ui.add_sized([wi, 18.0], egui::Label::new(RichText::new("Item").strong()));
                ui.add_sized([wd, 18.0], egui::Label::new(RichText::new("Data").strong()));
                ui.add_sized([wk, 18.0], egui::Label::new(RichText::new("Key").strong()));
            });
            let mut apply: Option<(usize, String)> = None;
            egui::ScrollArea::vertical().id_salt("phys_rows").max_height(360.0).auto_shrink([false, true]).show_rows(ui, ROW_H, shown.len(), |ui, range| {
                for &idx in &shown[range] {
                    let row = &self.physics.rows[idx];
                    ui.horizontal(|ui| {
                        let color = if !row.found { MUTED } else if row.listed { ACCENT } else { ui.visuals().text_color() };
                        ui.add_sized([wi, ROW_H - 4.0], egui::Label::new(RichText::new(&row.label).color(color)).truncate())
                            .on_hover_text(format!("{} | {}", kind_name(row.kind), row.key));
                        if !row.found {
                            ui.add_sized([wd, ROW_H - 4.0], egui::Label::new(RichText::new(format!("{} was not found", row.label)).color(MUTED)));
                        } else if row.kind == RowKind::Bool {
                            let mut on = physics::parse_bool(&row.value).unwrap_or(false);
                            let text = if on { tr("wahr") } else { tr("falsch") };
                            if ui.add_sized([wd, ROW_H - 4.0], egui::Checkbox::new(&mut on, text)).changed() {
                                apply = Some((idx, if on { "1" } else { "0" }.into()));
                            }
                        } else if row.editable() {
                            let buf = self.physics.edits.entry(idx).or_insert_with(|| row.value.clone());
                            let resp = ui.add_sized([wd, ROW_H - 4.0], egui::TextEdit::singleline(buf));
                            if resp.lost_focus() && *buf != row.value {
                                apply = Some((idx, buf.clone()));
                            }
                        } else {
                            ui.add_sized([wd, ROW_H - 4.0], egui::Label::new(RichText::new(&row.value).color(MUTED)).truncate()).on_hover_text(&row.value);
                        }
                        ui.add_sized([wk, ROW_H - 4.0], egui::Label::new(RichText::new(&row.key).color(MUTED).size(11.5)).truncate()).on_hover_text(&row.key);
                    });
                }
            });

            if let Some((idx, v)) = apply {
                let row = self.physics.rows[idx].clone();
                match physics::set_value(&self.ed.text, &row, &v) {
                    Ok(t) => {
                        self.ed.text = t;
                        self.ed.dirty = true;
                        self.ed.phys_edit.clear();
                        self.ed.num_edit.clear();
                        self.physics.status = tf("{} = {} (noch nicht gespeichert)", &[&row.label, &v.trim()]);
                        // Offsets of all following rows moved: rebuild right away.
                        self.physics.rows = physics::build_rows(&self.ed.text, doc);
                        self.physics.built_for = Some((hash(&self.ed.text), doc));
                    }
                    Err(e) => self.physics.status = e,
                }
                self.physics.edits.clear();
            }

            ui.horizontal(|ui| {
                let can = self.ed.dirty && !self.ed.path.trim().is_empty();
                if ui.add_enabled(can, egui::Button::new("Save Changes")).on_hover_text(&tr("Legt eine nummerierte Sicherung an (.bak, .bak1 ..) und speichert dann die Datei.")).clicked() {
                    let path = std::path::PathBuf::from(self.ed.path.trim());
                    let res = (if path.is_file() { ts_core::editor::backup_numbered(&path) } else { Ok(()) })
                        .and_then(|_| ts_core::editor::save_document(&path, &self.ed.text, serz, work));
                    match res {
                        Ok(()) => {
                            self.ed.dirty = false;
                            self.ed.message = tr("Gespeichert (nummerierte Sicherung angelegt)");
                            self.physics.status = self.ed.message.clone();
                        }
                        Err(e) => self.physics.status = tf("Fehler: {}", &[&e]),
                    }
                }
                ui.label(RichText::new(&self.physics.status).color(MUTED).size(12.5));
            });
        });
    }
}
