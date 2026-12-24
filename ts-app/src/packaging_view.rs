//! "Paketieren" card on the tools page: Package Route / Package Scenarios / Package Assets / Package Reskins /
//! Package Missing Assets. Logic: `ts_core::packaging`.
//!
//! A text-field based UI, not verified in a real RailWorks run. Route and scenario packages use the
//! route selected on the route page and its content check (needs the asset index).

use super::*;
use std::collections::BTreeSet;
use crate::theme::*;
use crate::i18n::{tf, tr};
use ts_core::packaging as pk;

const MODES: [&str; 5] = ["Strecke", "Szenarien", "Assets", "Reskin", "Fehlende Assets"];

pub(crate) struct PackState {
    mode: usize,
    out: String,
    zip: bool,
    backups: bool,
    /// Scenario folders not ticked (all are ticked at first), and the route they belong to.
    unticked: BTreeSet<String>,
    unticked_route: Option<String>,
    folders: String,
    reskin: String,
    original: String,
    missing_report: String,
    msg: String,
}

impl Default for PackState {
    fn default() -> Self {
        Self {
            mode: 0,
            out: String::new(),
            zip: true,
            backups: false,
            unticked: BTreeSet::new(),
            unticked_route: None,
            folders: String::new(),
            reskin: String::new(),
            original: String::new(),
            missing_report: String::new(),
            msg: String::new(),
        }
    }
}

/// The tick list of the route's loose scenarios (`(folder, name)`); `archived` more only exist in .ap archives.
fn scenario_list(ui: &mut egui::Ui, loose: &[(String, String)], archived: usize, unticked: &mut BTreeSet<String>) {
    if loose.is_empty() {
        ui.label(RichText::new(tr("Keine losen Szenarien auf dieser Strecke.")).color(MUTED));
    } else {
        ui.horizontal(|ui| {
            let ticked = loose.iter().filter(|(f, _)| !unticked.contains(f)).count();
            ui.label(format!("{} {ticked}/{}", tr("Szenarien"), loose.len()));
            if ui.small_button(tr("Alle")).clicked() {
                unticked.clear();
            }
            if ui.small_button(tr("Keine")).clicked() {
                unticked.extend(loose.iter().map(|(f, _)| f.clone()));
            }
        });
        egui::ScrollArea::vertical().id_salt("pack_scenarios").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
            for (folder, name) in loose {
                let mut on = !unticked.contains(folder);
                if ui.checkbox(&mut on, name).on_hover_text(folder).changed() {
                    if on {
                        unticked.remove(folder);
                    } else {
                        unticked.insert(folder.clone());
                    }
                }
            }
        });
    }
    if archived > 0 {
        ui.label(RichText::new(tf("{} weitere Szenarien liegen nur in .ap-Archiven und sind nicht wählbar.", &[&archived])).color(MUTED).size(12.0));
    }
}

/// A path field with "Wählen …": a folder (`None`) or a file with these extensions.
fn path_field(ui: &mut egui::Ui, label: &str, text: &mut String, extensions: Option<&[&str]>, fallback: &str) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(text).hint_text(fallback).desired_width(380.0));
        match extensions {
            None => crate::pick::folder(ui, text),
            Some(e) => crate::pick::file(ui, text, e),
        }
    });
}

impl App {
    /// Single hook of the tools page.
    pub(crate) fn packaging_section(&mut self, ui: &mut egui::Ui) {
        let rw = PathBuf::from(self.railworks.trim());
        let default_out = PathBuf::from(self.out_dir.trim());
        let route = self.selected.clone();
        let index = self.index.clone();
        let blueprints: Vec<BlueprintRef> = self.report.as_ref().map(|(_, c)| c.blueprints.clone()).unwrap_or_default();
        // only loose scenario folders can be packaged
        let mut loose: Vec<(String, String)> = Vec::new();
        let mut archived = 0;
        if let (1, Some(r)) = (self.pack.mode, &route) {
            let dir = rw.join("Content").join("Routes").join(r).join("Scenarios");
            for sc in &self.scenarios {
                if dir.join(&sc.folder).is_dir() {
                    loose.push((sc.folder.clone(), sc.name.clone()));
                } else {
                    archived += 1;
                }
            }
        }
        let s = &mut self.pack;
        if s.unticked_route != route {
            s.unticked.clear();
            s.unticked_route = route.clone();
        }
        let none_ticked = route.is_some() && loose.iter().all(|(f, _)| s.unticked.contains(f));
        // all ticked stays an empty list: every scenario folder, as before
        let scen: Vec<String> = if loose.iter().any(|(f, _)| s.unticked.contains(f)) {
            loose.iter().filter(|(f, _)| !s.unticked.contains(f)).map(|(f, _)| f.clone()).collect()
        } else {
            Vec::new()
        };
        let mut run: Option<bool> = None; // Some(preview_only)
        theme::titled_card(
            ui,
            &tr("Paketieren"),
            &tr("Strecke, Szenarien, Assets, Reskins oder fehlende Assets in einen Ordner oder ein .zip schreiben (nicht gegen einen echten RailWorks-Lauf geprüft)."),
            |ui| {
                if !s.msg.is_empty() {
                    ui.label(RichText::new(&s.msg).color(MUTED));
                }
                ui.horizontal_wrapped(|ui| {
                    for (i, m) in MODES.iter().enumerate() {
                        ui.selectable_value(&mut s.mode, i, tr(m));
                    }
                });
                match s.mode {
                    0 | 1 => {
                        ui.label(match &route {
                            Some(r) if index.is_some() => tf("Strecke: {}", &[r]),
                            Some(r) => tf("Strecke: {} (Asset-Index noch nicht geladen)", &[r]),
                            None => tr("Keine Strecke gewählt (Streckenseite)"),
                        });
                        if s.mode == 1 && route.is_some() {
                            scenario_list(ui, &loose, archived, &mut s.unticked);
                        }
                        ui.checkbox(&mut s.backups, tr("Sicherungsdateien (.bak) mitnehmen"));
                    }
                    2 => {
                        ui.horizontal(|ui| {
                            ui.label(tr("Assets-Ordner (relativ zu Assets, ; getrennt)"));
                            ui.add(egui::TextEdit::singleline(&mut s.folders).desired_width(380.0));
                            // adds the chosen folder to the list
                            if ui.button(tr("Hinzufügen …")).clicked() {
                                let assets = rw.join("Assets");
                                if let Some(p) = crate::pick::ask_folder(&assets.display().to_string()) {
                                    match std::path::Path::new(&p).strip_prefix(&assets) {
                                        Ok(rel) if !rel.as_os_str().is_empty() => {
                                            if !s.folders.trim().is_empty() {
                                                s.folders.push(';');
                                            }
                                            s.folders.push_str(&rel.display().to_string());
                                        }
                                        _ => s.msg = tr("Bitte einen Ordner unterhalb von Assets wählen."),
                                    }
                                }
                            }
                        });
                    }
                    3 => {
                        path_field(ui, &tr("Reskin-Ordner (absolut, unter Assets)"), &mut s.reskin, None, "");
                        path_field(ui, &tr("Quellordner (absolut, unter Assets)"), &mut s.original, None, "");
                    }
                    _ => path_field(ui, "Reports\\MissingFiles.txt", &mut s.missing_report, Some(&["txt"]), ""),
                }
                path_field(ui, &tr("Ausgabe (Ordner oder Basis des .zip)"), &mut s.out, None, &default_out.join("TS-Tools-Paket").display().to_string());
                ui.checkbox(&mut s.zip, tr("Als .zip schreiben"));
                let ready = s.mode != 1 || !none_ticked;
                ui.add_enabled_ui(ready, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button(tr("Vorschau")).clicked() {
                            run = Some(true);
                        }
                        if primary_button(ui, &tr("Paket erstellen")).clicked() {
                            run = Some(false);
                        }
                    });
                });
            },
        );
        let Some(preview) = run else { return };
        let mode = s.mode;
        let out_base = if s.out.trim().is_empty() { default_out.join("TS-Tools-Paket") } else { PathBuf::from(s.out.trim()) };
        let zip = s.zip;
        let opts = pk::RouteOptions { with_backups: s.backups, extra_assets: Vec::new() };
        let folders: Vec<String> = s.folders.split(';').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
        let (reskin, original) = (PathBuf::from(s.reskin.trim()), PathBuf::from(s.original.trim()));
        let report_path = PathBuf::from(s.missing_report.trim());
        s.msg = tr("Läuft …");
        self.spawn_task(&tr("Paketiere"), move || {
            let assets = rw.join("Assets");
            let need_index = || index.clone().ok_or_else(|| tr("Asset-Index fehlt: Strecke auf der Streckenseite wählen"));
            let need_route = || route.clone().ok_or_else(|| tr("Keine Strecke gewählt"));
            let plan = match mode {
                0 => pk::plan_route(&rw, &need_route()?, &blueprints, &*need_index()?, &opts),
                1 => pk::plan_scenarios(&rw, &need_route()?, &scen, &blueprints, &*need_index()?, &opts),
                2 => pk::plan_assets(&assets, &folders, &*need_index()?),
                3 => pk::plan_reskin(&assets, &reskin, &original, &*need_index()?).map_err(|e| e.to_string())?,
                _ => {
                    let text = std::fs::read_to_string(&report_path).map_err(|_| {
                        "Your missing files file could not be found, must be saved as Reports\\MissingFiles.txt".to_string()
                    })?;
                    pk::plan_missing_assets(&text, &*need_index()?)
                }
            };
            let sum = pk::summary(&plan);
            if preview {
                return Ok(tf("Vorschau: {}", &[&sum]));
            }
            let r = if zip {
                let z = pk::zip_target(&out_base);
                pk::write_zip(&plan, &z).map_err(|e| e.to_string())?;
                tf("{} ({} Dateien)", &[&z.display(), &plan.entries.len()])
            } else {
                let r = pk::write_folder(&plan, &out_base).map_err(|e| e.to_string())?;
                tf("{} ({} Dateien)", &[&out_base.display(), &r.files])
            };
            Ok(tf("Paket geschrieben: {}; {}", &[&r, &sum]))
        });
    }
}
