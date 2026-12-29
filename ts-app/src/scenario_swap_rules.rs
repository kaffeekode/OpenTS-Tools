//! Saved swap rules ("old vehicle → new vehicle", grouped into named presets) and the window that applies them to
//! the scenarios the user chose: the ticked rows of the scenario list, or the open scenario.
//!
//! The rules live in a text file next to the program (see `ts_core::swap_rules`). Applying is always two steps: a
//! read-only preview with the counts per scenario, then, after an explicit confirmation, one write per scenario
//! (each with its own `.bak`, read back afterwards). Scenarios that exist only inside an `.ap` are skipped.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{poll_slot, spawn_slot, Page, ScenUi, Slot};
use crate::scenario_vehicle_swap::{bp_text, report_text, Picker, INSTALLED};
use crate::theme::{self, *};
use ts_core::swap_rules::{self as rules, Preset, PreviewRow, Rule};
use ts_core::vehicle_swap::{self as vs, NewVehicle, SwapOutcome};

/// The rule file: `vehicle_swap_rules.txt` next to the program.
pub(crate) fn presets_path() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default().join("vehicle_swap_rules.txt")
}

/// The presets of the rule file, and the message of a load error or of skipped lines.
pub(crate) fn load_presets() -> (Vec<Preset>, Option<String>) {
    match rules::load_presets(&presets_path()) {
        Ok((p, bad)) if bad.is_empty() => (p, None),
        Ok((p, bad)) => (p, Some(tf("{} Zeilen der Regeldatei nicht verstanden (z. B. Zeile {}).", &[&bad.len(), &bad[0].0]))),
        Err(e) => (Vec::new(), Some(tf("Regeldatei nicht lesbar: {}", &[&e]))),
    }
}

/// Adds `list` to the preset `name` (created if needed) and saves the file; returns the message and success.
pub(crate) fn add_rules(name: &str, list: Vec<Rule>) -> (String, bool) {
    let name = name.trim();
    if name.is_empty() {
        return (tr("Bitte einen Namen für die Regel-Sammlung eingeben."), false);
    }
    let n = list.len();
    let res = rules::modify_presets(&presets_path(), |presets| {
        let i = match presets.iter().position(|p| p.name == name) {
            Some(i) => i,
            None => {
                presets.push(Preset { name: name.to_string(), rules: Vec::new() });
                presets.len() - 1
            }
        };
        list.into_iter().filter(|r| rules::upsert_rule(&mut presets[i], r.clone())).count()
    });
    match res {
        Ok((_, replaced)) => (tf("{} Regeln in „{}“ gespeichert ({} ersetzt).", &[&n, &name, &replaced]), true),
        Err(e) => (tf("Speichern fehlgeschlagen: {}", &[&e]), false),
    }
}

/// Result of the write step: per scenario what the write did.
type RunResult = Vec<(String, SwapOutcome)>;

/// The rules window.
pub(crate) struct RulesDlg {
    /// The scenarios the user chose (folder ids); nothing else is ever written.
    folders: Vec<String>,
    presets: Vec<Preset>,
    load_note: Option<String>,
    current: usize,
    /// Rules of the current preset to apply.
    use_rule: Vec<bool>,
    new_name: String,
    add_old: String,
    add_new: String,
    /// Picker for the new vehicle of a rule added by hand, and the choice already copied into `add_new`.
    picker: Picker,
    picked: Option<BlueprintRef>,
    keep_flip: bool,
    name_mass: bool,
    note: Option<(String, bool)>,
    preview: Option<Vec<PreviewRow>>,
    preview_job: Option<Slot<Vec<PreviewRow>>>,
    /// The rules the preview was made for; a change of the rules makes it stale.
    preview_rules: Vec<Rule>,
    confirmed: bool,
    run_job: Option<Slot<RunResult>>,
    results: Option<RunResult>,
}

impl RulesDlg {
    pub(crate) fn new(folders: Vec<String>) -> Self {
        let (presets, load_note) = load_presets();
        let n = presets.first().map(|p| p.rules.len()).unwrap_or(0);
        RulesDlg {
            folders,
            presets,
            load_note,
            current: 0,
            use_rule: vec![true; n],
            new_name: String::new(),
            add_old: String::new(),
            add_new: String::new(),
            picker: Picker::default(),
            picked: None,
            keep_flip: true,
            name_mass: true,
            note: None,
            preview: None,
            preview_job: None,
            preview_rules: Vec::new(),
            confirmed: false,
            run_job: None,
            results: None,
        }
    }

    fn chosen_rules(&self) -> Vec<Rule> {
        self.presets.get(self.current).map(|p| p.rules.iter().zip(&self.use_rule).filter(|(_, on)| **on).map(|(r, _)| r.clone()).collect()).unwrap_or_default()
    }

    fn select(&mut self, i: usize) {
        self.current = i;
        self.use_rule = vec![true; self.presets.get(i).map(|p| p.rules.len()).unwrap_or(0)];
    }

    /// One change of the rule file: the file is read again first (changes made meanwhile stay), `change` is applied
    /// to it and the file is written back whole. The window then shows the file as written; the current preset and
    /// the ticks of its rules are kept where they still exist.
    fn change<R>(&mut self, change: impl FnOnce(&mut Vec<Preset>) -> R) -> Option<R> {
        let current = self.presets.get(self.current).map(|p| p.name.clone());
        let ticks: Vec<(String, bool)> = self.presets.get(self.current).map(|p| p.rules.iter().zip(&self.use_rule).map(|(r, on)| (ts_core::assets::normalize(&r.old.path()), *on)).collect()).unwrap_or_default();
        match rules::modify_presets(&presets_path(), change) {
            Ok((presets, r)) => {
                self.presets = presets;
                self.load_note = None;
                self.note = Some((tr("Regeldatei gespeichert."), true));
                let i = current.and_then(|n| self.presets.iter().position(|p| p.name == n)).unwrap_or(0);
                self.current = i.min(self.presets.len().saturating_sub(1));
                self.use_rule = self.presets.get(self.current).map(|p| p.rules.iter().map(|r| ticks.iter().find(|(k, _)| *k == ts_core::assets::normalize(&r.old.path())).map(|(_, on)| *on).unwrap_or(true)).collect()).unwrap_or_default();
                Some(r)
            }
            Err(e) => {
                self.note = Some((tf("Speichern fehlgeschlagen: {}", &[&e]), false));
                None
            }
        }
    }
}

impl App {
    /// Draws the rules window (if open) and runs its background jobs.
    pub(crate) fn rules_window(&mut self, ui: &mut egui::Ui, st: &mut ScenUi) {
        let Some(mut d) = st.rules.take() else { return };
        if let Some(r) = poll_slot(ui, &mut d.preview_job) {
            match r {
                Ok(rows) => d.preview = Some(rows),
                Err(e) => d.note = Some((tf("Vorschau fehlgeschlagen: {}", &[&e]), false)),
            }
        }
        if let Some(r) = poll_slot(ui, &mut d.run_job) {
            match r {
                Ok(res) => {
                    self.after_rules_run(st, &res);
                    d.results = Some(res);
                }
                Err(e) => d.note = Some((tf("Tauschen fehlgeschlagen: {}", &[&e]), false)),
            }
            d.preview = None;
            d.confirmed = false;
        }
        let names: Vec<String> = self.scenarios.iter().map(|s| (s.folder.clone(), s.name.clone())).filter(|(f, _)| d.folders.contains(f)).map(|(_, n)| n).collect();
        let mut keep = true;
        egui::Window::new(tf("Tauschregeln · {} Szenarien", &[&d.folders.len()])).id(egui::Id::unique("swap_rules_window")).open(&mut keep).default_size([820.0, 600.0]).show(ui.ctx(), |ui| {
            // the write is immediate: not while the open scenario has marks that refer to its file as it is
        let marks = matches!(&st.page, Page::Edit(open) if d.folders.contains(open)) && (!st.ed.ws.pend.swaps().is_empty() || st.ed.ws.pend.is_saving());
            egui::ScrollArea::vertical().id_salt("swap_rules_scroll").show(ui, |ui| self.rules_body(ui, &mut d, &names, marks));
        });
        if keep {
            st.rules = Some(d);
        }
    }

    fn rules_body(&self, ui: &mut egui::Ui, d: &mut RulesDlg, names: &[String], marks: bool) {
        let busy = d.preview_job.is_some() || d.run_job.is_some();
        ui.label(RichText::new(tf("Regeldatei: {}", &[&presets_path().display()])).color(MUTED).size(11.5));
        if let Some(n) = &d.load_note {
            ui.colored_label(WARN, n);
        }
        // presets
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Regel-Sammlung")).strong());
            let cur = d.presets.get(d.current).map(|p| if p.name.is_empty() { tr("(ohne Namen)") } else { p.name.clone() }).unwrap_or_else(|| tr("(keine)"));
            let mut pick = None;
            egui::ComboBox::from_id_salt("swap_rules_preset").selected_text(cur).show_ui(ui, |ui| {
                for (i, p) in d.presets.iter().enumerate() {
                    if ui.selectable_label(i == d.current, format!("{} ({})", if p.name.is_empty() { tr("(ohne Namen)") } else { p.name.clone() }, p.rules.len())).clicked() {
                        pick = Some(i);
                    }
                }
            });
            if let Some(i) = pick {
                d.select(i);
            }
            ui.add(egui::TextEdit::singleline(&mut d.new_name).hint_text(tr("Name einer neuen Sammlung")).desired_width(180.0));
            if ui.add_enabled(!d.new_name.trim().is_empty() && !busy, egui::Button::new(tr("Anlegen"))).clicked() {
                let name = d.new_name.trim().to_string();
                let n = name.clone();
                d.change(move |presets| {
                    if !presets.iter().any(|p| p.name == n) {
                        presets.push(Preset { name: n, rules: Vec::new() });
                    }
                });
                if let Some(i) = d.presets.iter().position(|p| p.name == name) {
                    d.select(i);
                }
                d.new_name.clear();
            }
            if ui.add_enabled(d.presets.get(d.current).is_some() && !busy, egui::Button::new(RichText::new(tr("Sammlung löschen")).color(BAD))).clicked() {
                let name = d.presets[d.current].name.clone();
                d.change(move |presets| presets.retain(|p| p.name != name));
                d.select(0);
            }
        });
        // rules of the current preset
        let mut remove = None;
        theme::card(ui, |ui| {
            let Some(p) = d.presets.get(d.current) else {
                ui.label(RichText::new(tr("Noch keine Regeln. Regeln entstehen im Tauschfenster („Als Tauschregel speichern“) oder hier von Hand.")).color(MUTED));
                return;
            };
            if p.rules.is_empty() {
                ui.label(RichText::new(tr("Diese Sammlung hat noch keine Regeln.")).color(MUTED));
            }
            for (i, r) in p.rules.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    if let Some(on) = d.use_rule.get_mut(i) {
                        ui.checkbox(on, "").on_hover_text(tr("Diese Regel anwenden"));
                    }
                    ui.label(bp_text(&r.old, [MUTED, MUTED, MUTED]));
                    ui.label("→");
                    ui.label(bp_text(&r.new, INSTALLED));
                    if self.index.as_deref().is_some_and(|ix| !vs::is_installed(&r.new, ix)) {
                        theme::chip(ui, tr("⚠ nicht installiert"), BAD);
                    }
                    if ui.add_enabled(!busy, egui::Button::new("✕").small()).on_hover_text(tr("Regel löschen")).clicked() {
                        remove = Some(i);
                    }
                });
            }
        });
        if let Some(i) = remove {
            if let Some((name, old)) = d.presets.get(d.current).and_then(|p| p.rules.get(i).map(|r| (p.name.clone(), ts_core::assets::normalize(&r.old.path())))) {
                d.change(move |presets| {
                    if let Some(p) = presets.iter_mut().find(|p| p.name == name) {
                        p.rules.retain(|r| ts_core::assets::normalize(&r.old.path()) != old);
                    }
                });
            }
        }
        egui::CollapsingHeader::new(tr("Regel von Hand hinzufügen")).id_salt("swap_rules_add").show(ui, |ui| {
            let hint = tr("Provider/Product/RailVehicles/…/name.xml");
            ui.horizontal(|ui| {
                ui.label(tr("Alt:"));
                ui.add(egui::TextEdit::singleline(&mut d.add_old).hint_text(hint.as_str()).desired_width(330.0));
                crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Vehicle, true, &mut d.add_old);
                ui.label(tr("Neu:"));
                ui.add(egui::TextEdit::singleline(&mut d.add_new).hint_text(hint.as_str()).desired_width(330.0));
                crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Vehicle, true, &mut d.add_new);
            });
            egui::CollapsingHeader::new(tr("Neues Fahrzeug aus dem Zwischenspeicher wählen")).id_salt("swap_rules_pick").show(ui, |ui| {
                let target = rules::parse_path(&d.add_old).unwrap_or(BlueprintRef { provider: String::new(), product: String::new(), id: String::new() });
                self.picker_ui(ui, "swap_rules_picker", &mut d.picker, &target, ts_core::scenario_consists::VehicleKind::Unknown);
                if d.picker.chosen.is_some() && d.picker.chosen != d.picked {
                    d.picked = d.picker.chosen.clone();
                    d.add_new = d.picked.as_ref().map(|b| b.path()).unwrap_or_default();
                }
            });
            if ui.add_enabled(!busy, egui::Button::new(tr("Hinzufügen"))).clicked() {
                match (rules::parse_path(&d.add_old), rules::parse_path(&d.add_new)) {
                    (Some(old), Some(new)) => {
                        let name = d.presets.get(d.current).map(|p| p.name.clone()).unwrap_or_else(|| tr("Meine Tauschregeln"));
                        let n = name.clone();
                        let done = d.change(move |presets| {
                            let i = match presets.iter().position(|p| p.name == n) {
                                Some(i) => i,
                                None => {
                                    presets.push(Preset { name: n, rules: Vec::new() });
                                    presets.len() - 1
                                }
                            };
                            rules::upsert_rule(&mut presets[i], Rule { old, new });
                        });
                        if done.is_some() {
                            if let Some(i) = d.presets.iter().position(|p| p.name == name) {
                                if i != d.current {
                                    d.select(i);
                                }
                            }
                            d.add_old.clear();
                            d.add_new.clear();
                            d.picker.clear();
                            d.picked = None;
                        }
                    }
                    _ => d.note = Some((tr("Bitte beide Fahrzeuge als Provider/Product/RailVehicles/…/name.xml eintragen."), false)),
                }
            }
        });
        ui.separator();

        // apply
        let chosen = d.chosen_rules();
        if d.preview.is_some() && d.preview_rules != chosen {
            d.preview = None;
            d.confirmed = false;
        }
        ui.label(RichText::new(tf("Anwenden auf {} gewählte Szenarien", &[&d.folders.len()])).strong()).on_hover_text(names.join("\n"));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut d.keep_flip, tr("Flip-Zustand beibehalten"));
            ui.checkbox(&mut d.name_mass, tr("Name und Masse aus dem neuen Blueprint übernehmen"));
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(!chosen.is_empty() && !busy, egui::Button::new(tf("Vorschau berechnen ({} Regeln)", &[&chosen.len()]))).on_hover_text(tr("Liest die Szenarien nur und zählt, was getauscht würde. Es wird nichts geschrieben.")).clicked() {
                let (r, fl, serz, ru) = (self.route_dir(), d.folders.clone(), PathBuf::from(self.railworks.trim()).join("serz64.exe"), chosen.clone());
                d.preview = None;
                d.results = None;
                d.confirmed = false;
                d.preview_rules = chosen.clone();
                let (index, assets) = (self.index.clone(), PathBuf::from(self.railworks.trim()).join("Assets"));
                d.preview_job = Some(spawn_slot(move || {
                    let work = std::env::temp_dir().join("ts-tools-rules-preview");
                    let kinds: Vec<_> = ru.iter().map(|x| NewVehicle::read(&x.new, false, index.as_deref(), &assets, &serz, &work.join("bp")).info.and_then(|i| i.kind).unwrap_or_default()).collect();
                    Ok(rules::preview(&r, &fl, &serz, &work, &ru, &kinds))
                }));
            }
            if busy {
                ui.spinner();
            }
        });
        if let Some(rows) = &d.preview {
            let writable: Vec<&PreviewRow> = rows.iter().filter(|r| r.loose && r.error.is_none() && r.vehicles() > 0).collect();
            let total: usize = writable.iter().map(|r| r.vehicles()).sum();
            theme::card(ui, |ui| {
                ui.label(RichText::new(tr("Vorschau – noch nichts geschrieben:")).strong());
                egui::Grid::new("swap_rules_preview").striped(true).num_columns(4).show(ui, |ui| {
                    for h in ["Szenario", "Fahrzeuge", "Züge", "Status"] {
                        ui.label(RichText::new(tr(h)).color(MUTED).size(12.0));
                    }
                    ui.end_row();
                    for r in rows {
                        let name = self.scenarios.iter().find(|s| s.folder == r.folder).map(|s| s.name.clone()).unwrap_or_else(|| r.folder.clone());
                        ui.label(name).on_hover_text(&r.folder);
                        ui.label(r.vehicles().to_string()).on_hover_text(chosen.iter().zip(&r.per_rule).map(|(ru, n)| format!("{n} × {}", ru.old.path())).collect::<Vec<_>>().join("\n"));
                        ui.label(r.consists.to_string());
                        match (&r.error, r.loose, r.vehicles()) {
                            (Some(e), _, _) => ui.colored_label(BAD, tf("nicht lesbar: {}", &[e])),
                            (None, false, _) => ui.colored_label(WARN, tr("nur in .ap – wird übersprungen")),
                            (None, true, 0) => ui.label(RichText::new(tr("nichts zu tauschen")).color(MUTED)),
                            (None, true, _) => ui.colored_label(OK, tr("wird geschrieben")),
                        };
                        ui.end_row();
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(tf("Insgesamt {} Fahrzeuge in {} Szenarien. Jedes Szenario bekommt beim ersten Schreiben eine .bak.", &[&total, &writable.len()])).strong());
                for r in &writable {
                    if let Some((lost, trains)) = &r.orders {
                        let name = self.scenarios.iter().find(|s| s.folder == r.folder).map(|s| s.name.clone()).unwrap_or_else(|| r.folder.clone());
                        ui.colored_label(WARN, format!("{name}: {}", crate::scenario_pending::orders_warning(lost, trains)));
                    }
                }
                ui.checkbox(&mut d.confirmed, tr("Vorschau geprüft – jetzt schreiben lassen"));
                if marks {
                    ui.colored_label(WARN, tr("Die Tauschregeln schreiben sofort: erst speichern oder verwerfen."));
                }
                if ui.add_enabled(d.confirmed && total > 0 && !busy && !marks, egui::Button::new(RichText::new(tf("In {} Szenarien schreiben", &[&writable.len()])).color(Color32::WHITE).strong()).fill(PRIMARY)).clicked() {
                    let todo: Vec<String> = writable.iter().map(|r| r.folder.clone()).collect();
                    let rw = PathBuf::from(self.railworks.trim());
                    let (r, index, ru, keep_flip, name_mass) = (self.route_dir(), self.index.clone(), chosen.clone(), d.keep_flip, d.name_mass);
                    let job = crate::close_guard::WriteJob::start();
                    d.run_job = Some(spawn_slot(move || {
                        let _job = job;
                        let (serz, assets, work) = (rw.join("serz64.exe"), rw.join("Assets"), std::env::temp_dir().join("ts-tools-rules-run"));
                        let with_new: Vec<(Rule, NewVehicle)> = ru.into_iter().map(|x| {
                            let nv = NewVehicle::read(&x.new, name_mass, index.as_deref(), &assets, &serz, &work.join("bp"));
                            (x, nv)
                        }).collect();
                        Ok(todo.into_iter().map(|f| {
                            let res = rules::apply_in(&r, &f, &serz, &work.join(&f), &with_new, keep_flip);
                            (f, res)
                        }).collect())
                    }));
                }
            });
        }
        if let Some(res) = &d.results {
            theme::card(ui, |ui| {
                ui.label(RichText::new(tr("Ergebnis")).strong());
                let news: Vec<BlueprintRef> = d.preview_rules.iter().map(|r| r.new.clone()).collect();
                for (f, r) in res {
                    let name = self.scenarios.iter().find(|s| &s.folder == f).map(|s| s.name.clone()).unwrap_or_else(|| f.clone());
                    let (text, ok) = match r {
                        SwapOutcome::WrittenOk(rep) | SwapOutcome::WrittenWithWarnings(rep) => report_text(&name, rep, self.index.as_deref(), &news),
                        SwapOutcome::Failed(e) | SwapOutcome::RestoreFailed(e) => (tf("Szenario {}: {}", &[&name, e]), false),
                    };
                    ui.colored_label(if ok { OK } else { BAD }, text);
                }
            });
        }
        if let Some((t, ok)) = &d.note {
            ui.colored_label(if *ok { OK } else { BAD }, t);
        }
    }

    /// After writing: the written scenarios are counted again for missing vehicles, and an open one is reloaded (its
    /// undo copy is dropped: it no longer matches the file).
    fn after_rules_run(&self, st: &mut ScenUi, res: &RunResult) {
        let written: Vec<&String> = res.iter().filter(|(_, r)| r.file_changed()).map(|(f, _)| f).collect();
        if let Ok(mut m) = st.missing_found.lock() {
            for f in &written {
                m.remove(*f);
            }
        }
        if let Page::Edit(open) = &st.page {
            if written.iter().any(|f| *f == open) {
                st.ed.undo = None;
                st.ed.missing = None;
                st.ed.loaded = false;
                st.ed.reload_consists = true;
            }
        }
    }
}
