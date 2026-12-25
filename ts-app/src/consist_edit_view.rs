//! The editor of one consist or fragment file, drawn like the scenario workspace: the vehicles as tiles in their
//! order and under them the same replacement list. Changes stay in memory until "Speichern" (Ctrl+S) writes the file
//! (with a `.bak`); Ctrl+Z takes the last one back, leaving with changes asks.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_workspace::{class_word, full_path, missing_reason_text, open_blueprint_folder, select_span, Act, ReplTarget, WsScope};
use crate::theme::{self, *};
use crate::vehicle_tiles::{group_runs, should_group, tiles_per_row, Tile, TileSub};
use eframe::egui::{Key, KeyboardShortcut, Margin, Modifiers};
use std::collections::{BTreeSet, HashSet};
use ts_core::assets::normalize;
use ts_core::scenario_consists::VehicleKind;
use ts_core::vehicle_cache::{self as vc, VehicleClass};
use ts_core::vehicle_swap::{self as vs, Target};

impl ConsistEdit {
    pub(crate) fn new(path: PathBuf, name: String, vehicles: Vec<Vehicle>) -> Self {
        ConsistEdit { path, saved: (name.clone(), vehicles.clone()), name, vehicles, ..Default::default() }
    }

    pub(crate) fn changed(&self) -> bool {
        self.name != self.saved.0 || self.vehicles != self.saved.1
    }

    /// Changes the vehicle list as one step that Ctrl+Z takes back.
    fn change(&mut self, f: impl FnOnce(&mut Vec<Vehicle>)) {
        let before = self.vehicles.clone();
        f(&mut self.vehicles);
        if self.vehicles != before {
            self.undo.push(before);
        }
    }

    fn undo(&mut self) {
        if let Some(v) = self.undo.pop() {
            self.vehicles = v;
            self.sel.retain(|p| *p <= self.vehicles.len());
        }
    }
}

/// A consist entry that names a fragment (a whole group of vehicles) instead of one vehicle.
fn is_fragment(bp: &BlueprintRef) -> bool {
    normalize(&bp.path()).contains("preload")
}

/// Moves the selected vehicles (positions from 1) one place to the left or right; returns their new positions.
fn move_selected(v: &mut [Vehicle], sel: &BTreeSet<usize>, right: bool) -> BTreeSet<usize> {
    let mut at: Vec<usize> = sel.iter().map(|p| p - 1).filter(|i| *i < v.len()).collect();
    if right {
        at.reverse();
    }
    let mut out = BTreeSet::new();
    for i in at {
        let j = if right { (i + 1).min(v.len() - 1) } else { i.saturating_sub(1) };
        // a block at the end of the train stays where it is
        if j != i && !out.contains(&(j + 1)) {
            v.swap(i, j);
            out.insert(j + 1);
        } else {
            out.insert(i + 1);
        }
    }
    out
}

impl App {
    /// Draws the open consist in place of the rolling stock page.
    pub(crate) fn consist_editor(&mut self, ui: &mut egui::Ui) {
        let Some(mut ed) = self.cons.edit.take() else { return };
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        let typing = ui.ctx().egui_wants_keyboard_input();
        if ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S))) {
            save = ed.changed();
        }
        if !typing && ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Z))) {
            ed.undo();
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(24, 18))).show(ui, |ui| {
            let file = ed.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            ui.horizontal(|ui| {
                if ui.button("←").on_hover_text(tr("Zurück zur Liste")).clicked() {
                    if ed.changed() {
                        ed.leaving = true;
                    } else {
                        close = true;
                    }
                }
                ui.add(egui::TextEdit::singleline(&mut ed.name).desired_width(320.0).margin(Margin::symmetric(8, 6))).on_hover_text(tr("Name"));
                ui.label(RichText::new(&file).monospace().size(12.0).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dirty = ed.changed();
                    ui.add_enabled_ui(dirty, |ui| {
                        if theme::primary_button(ui, &tr("Speichern")).on_hover_text(tr("Änderungen werden mit .bak gesichert.")).clicked() {
                            save = true;
                        }
                        if ui.button(tr("Verwerfen")).clicked() {
                            ed.name = ed.saved.0.clone();
                            ed.vehicles = ed.saved.1.clone();
                            ed.undo.clear();
                            ed.sel.clear();
                        }
                    });
                });
            });
            if ed.leaving {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Nicht gespeicherte Änderungen verwerfen?")).color(BAD));
                    if theme::danger_button(ui, &tr("Verwerfen")).clicked() {
                        close = true;
                    }
                    if ui.button(tr("Abbrechen")).clicked() {
                        ed.leaving = false;
                    }
                });
            }
            ui.add_space(10.0);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.consist_body(ui, &mut ed);
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut ed.add).hint_text(tr(r"Fahrzeug anhängen: Provider\Product\Pfad\Fahrzeug.xml")).desired_width(520.0).margin(Margin::symmetric(8, 6)));
                    crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Vehicle, true, &mut ed.add);
                    if ui.button(tr("Anhängen")).clicked() {
                        if let Some(b) = parse_blueprint_path(&ed.add) {
                            ed.change(|v| v.push(Vehicle { blueprint: b, flipped: false }));
                            ed.add.clear();
                        }
                    }
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ed.confirm_delete {
                        if theme::danger_button(ui, &tr("Datei wirklich löschen")).clicked() {
                            delete = true;
                        }
                        if ui.button(tr("Abbrechen")).clicked() {
                            ed.confirm_delete = false;
                        }
                    } else if ui.button(tr("Datei löschen …")).clicked() {
                        ed.confirm_delete = true;
                    }
                });
            });
        });
        if delete {
            self.status = match std::fs::remove_file(&ed.path) {
                Ok(()) => tf("{} gelöscht.", &[&ed.path.display()]),
                Err(e) => tf("Löschen fehlgeschlagen: {}", &[&e]),
            };
            self.load_consists();
        } else if save {
            self.save_consist_edit(&mut ed);
            self.cons.edit = Some(ed);
        } else if !close {
            self.cons.edit = Some(ed);
        }
    }

    /// Writes the open consist (with a `.bak`); on failure the changes stay. Returns whether it was written.
    pub(crate) fn save_consist_edit(&mut self, ed: &mut ConsistEdit) -> bool {
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-consist");
        match save_consist(&ed.path, &serz, &work, &ed.name, &ed.vehicles) {
            Ok(()) => {
                self.status = tf("{} gespeichert (Sicherung .bak).", &[&ed.path.display()]);
                ed.saved = (ed.name.clone(), ed.vehicles.clone());
                ed.undo.clear();
                ed.leaving = false;
                self.load_consists();
                true
            }
            Err(e) => {
                self.status = tf("Speichern fehlgeschlagen: {}", &[&e]);
                false
            }
        }
    }

    /// The tiles of the consist, their menu and the replacement list for the selection.
    fn consist_body(&mut self, ui: &mut egui::Ui, ed: &mut ConsistEdit) {
        if ed.vehicles.is_empty() {
            ui.label(RichText::new(tr("Leer")).color(MUTED));
            return;
        }
        let index = self.index.clone();
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let cache = self.vehicle_cache();
        let missing = |b: &BlueprintRef| index.as_deref().is_some_and(|i| !vs::is_installed(b, i));
        let class_of = |b: &BlueprintRef| cache.find(b).map(|x| x.class).unwrap_or_else(|| vc::guess_class(b));
        ed.sel.retain(|p| *p <= ed.vehicles.len());
        let (per_row, tile_w) = tiles_per_row(ui.available_width(), self.tile_pictures);
        let keys: Vec<(String, bool)> = ed.vehicles.iter().map(|v| (normalize(&v.blueprint.path()), v.flipped)).collect();
        let grouped = should_group(keys.len(), per_row);
        let unfolded = &ed.unfolded;
        let runs = group_runs(&keys, grouped, |mut r| r.any(|i| unfolded.contains(&(i + 1))));
        // Selection and "all equal ones": what a click on a replacement changes
        let selected: Vec<usize> = ed.sel.iter().copied().collect();
        let target = selected.first().and_then(|p| ed.vehicles.get(p - 1)).filter(|v| !is_fragment(&v.blueprint)).map(|v0| {
            let key = normalize(&v0.blueprint.path());
            let of = |p: usize| Target { consist: 1, pos: p, flipped: ed.vehicles[p - 1].flipped, old: ed.vehicles[p - 1].blueprint.clone() };
            let equal: Vec<Target> = (1..=ed.vehicles.len()).filter(|p| selected.iter().any(|s| normalize(&ed.vehicles[s - 1].blueprint.path()) == normalize(&ed.vehicles[p - 1].blueprint.path()))).map(of).collect();
            let kind = match class_of(&v0.blueprint) {
                VehicleClass::ElectricLoco | VehicleClass::DieselLoco | VehicleClass::SteamLoco | VehicleClass::Emu | VehicleClass::Dmu => VehicleKind::Engine,
                VehicleClass::Tender => VehicleKind::Tender,
                _ => VehicleKind::Wagon,
            };
            ReplTarget {
                same: selected.iter().all(|p| normalize(&ed.vehicles[p - 1].blueprint.path()) == key),
                key: key.clone(),
                old: v0.blueprint.clone(),
                kind,
                name: self.vehicle_name(&cache, &v0.blueprint),
                missing: missing(&v0.blueprint),
                selected: selected.len(),
                new_at: None,
                insert: None,
                scopes: vec![(WsScope::Train, equal), (WsScope::Selection, selected.iter().map(|p| of(*p)).collect())],
            }
        });
        let affected: HashSet<usize> = target.as_ref().map(|t| t.targets(t.scope(&ed.ui.ed.ws.scope, &ed.ui.ed.vehicles_sel)).iter().map(|x| x.pos).collect()).unwrap_or_default();
        let mut tiles: Vec<Tile> = runs
            .iter()
            .map(|r| {
                let v = &ed.vehicles[r.start];
                let bad = missing(&v.blueprint);
                let fragment = is_fragment(&v.blueprint);
                let mut tooltip = vec![full_path(&v.blueprint)];
                if let (true, Some(i)) = (bad, index.as_deref()) {
                    tooltip.push(missing_reason_text(&v.blueprint, i));
                }
                if v.flipped {
                    tooltip.push(tr("Gedreht"));
                }
                if r.len() > 1 {
                    tooltip.push(tr("Doppelklick klappt auf"));
                }
                let class = class_of(&v.blueprint);
                let kind = if matches!(class, VehicleClass::FreightWagon | VehicleClass::PassengerCoach) { VehicleKind::Wagon } else { VehicleKind::Engine };
                let top = if r.len() > 1 {
                    format!("{}–{}", r.start + 1, r.end)
                } else {
                    format!("{} · {}", r.start + 1, if fragment { tr("Fragment") } else { class_word(class, kind) })
                };
                Tile {
                    span: r.clone().map(|i| i + 1).collect(),
                    top,
                    count: (r.len() > 1).then_some(r.len()),
                    name: self.vehicle_name(&cache, &v.blueprint),
                    sub: if bad { TileSub::Missing } else { TileSub::Provider(v.blueprint.provider.clone()) },
                    pending: None,
                    note: None,
                    missing: bad,
                    selected: r.clone().any(|i| ed.sel.contains(&(i + 1))),
                    also: r.clone().any(|i| affected.contains(&(i + 1))),
                    turned: v.flipped.then_some(false),
                    player: None,
                    bp: v.blueprint.clone(),
                    pic: None,
                    tooltip,
                }
            })
            .collect();
        let resps = self.strip(ui, "consist_strip", &mut tiles, per_row, tile_w);
        if let Some((from, to)) = crate::vehicle_tiles::dropped(ui, &resps) {
            let (run, at) = (runs[from].clone(), runs.get(to).map_or(ed.vehicles.len(), |r| r.start));
            let n = run.len();
            let start = if at > run.start { at - n } else { at };
            ed.change(|v| {
                let moved: Vec<Vehicle> = v.drain(run).collect();
                v.splice(start..start, moved);
            });
            ed.sel = (start + 1..=start + n).collect();
            return;
        }
        let mods = ui.input(|i| i.modifiers);
        let order: Vec<usize> = (1..=ed.vehicles.len()).collect();
        let mut click = None;
        let mut toggle = None;
        let mut action = None;
        for (k, (r, t)) in resps.iter().zip(&tiles).enumerate() {
            if r.clicked() {
                click = Some((k, mods));
            }
            if r.double_clicked() {
                toggle = Some(k);
            }
            if r.secondary_clicked() && !t.span.iter().all(|p| ed.sel.contains(p)) {
                click = Some((k, Modifiers::NONE));
            }
            let bp = t.bp.clone();
            r.context_menu(|ui| {
                for (key, text) in [('l', "Nach links"), ('r', "Nach rechts"), ('f', "Drehen"), ('c', "Duplizieren"), ('a', "Alle gleichen auswählen")] {
                    if ui.button(tr(text)).clicked() {
                        action = Some((key, bp.clone()));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button(tr("Blueprint-Pfad kopieren")).clicked() {
                    ui.ctx().copy_text(bp.path());
                    ui.close();
                }
                if ui.button(tr("Ordner öffnen")).clicked() {
                    open_blueprint_folder(index.as_deref(), &assets, &bp);
                    ui.close();
                }
                ui.separator();
                if ui.button(RichText::new(tr("Entfernen")).color(BAD)).clicked() {
                    action = Some(('x', bp.clone()));
                    ui.close();
                }
            });
        }
        if let Some((k, m)) = click {
            select_span(&mut ed.sel, &mut ed.anchor, &order, &tiles[k].span, m);
        }
        if let Some(k) = toggle {
            if runs[k].len() > 1 {
                ed.unfolded.extend(runs[k].clone().map(|i| i + 1));
            } else {
                let at = runs[k].start;
                if let Some(f) = group_runs(&keys, grouped, |_| false).into_iter().find(|f| f.contains(&at)) {
                    for i in f {
                        ed.unfolded.remove(&(i + 1));
                    }
                }
            }
        }
        if let Some((key, bp)) = action {
            let sel = ed.sel.clone();
            match key {
                'a' => {
                    let k = normalize(&bp.path());
                    ed.sel = (1..=ed.vehicles.len()).filter(|p| normalize(&ed.vehicles[p - 1].blueprint.path()) == k).collect();
                }
                'l' | 'r' => {
                    let mut new = sel.clone();
                    ed.change(|v| new = move_selected(v, &sel, key == 'r'));
                    ed.sel = new;
                }
                'f' => ed.change(|v| sel.iter().for_each(|p| v[p - 1].flipped = !v[p - 1].flipped)),
                'c' => ed.change(|v| {
                    for p in sel.iter().rev() {
                        let copy = v[p - 1].clone();
                        v.insert(*p, copy);
                    }
                }),
                _ => {
                    ed.change(|v| {
                        for p in sel.iter().rev() {
                            v.remove(p - 1);
                        }
                    });
                    ed.sel.clear();
                }
            }
        }
        ui.add_space(24.0);
        match &target {
            Some(t) => {
                if let Some(Act::Assign(targets, new)) = self.replacement_panel(ui, &mut ed.ui, t, true) {
                    ed.change(|v| targets.iter().for_each(|x| v[x.pos - 1].blueprint = new.clone()));
                }
            }
            None => {
                ui.label(RichText::new(tr("Wähle oben ein Fahrzeug, um es zu ersetzen.")).color(MUTED));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn train(ids: &str) -> Vec<Vehicle> {
        ids.chars().map(|c| Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: c.to_string() }, flipped: false }).collect()
    }

    fn ids(v: &[Vehicle]) -> String {
        v.iter().map(|x| x.blueprint.id.clone()).collect()
    }

    #[test]
    fn selected_vehicles_move_together_and_stop_at_the_ends() {
        let mut v = train("abcd");
        assert_eq!(move_selected(&mut v, &[2, 3].into(), false), [1, 2].into());
        assert_eq!(ids(&v), "bcad");
        assert_eq!(move_selected(&mut v, &[1, 2].into(), false), [1, 2].into());
        assert_eq!(ids(&v), "bcad");
        assert_eq!(move_selected(&mut v, &[3, 4].into(), true), [3, 4].into());
        assert_eq!(move_selected(&mut v, &[1].into(), true), [2].into());
        assert_eq!(ids(&v), "cbad");
    }

    #[test]
    fn changes_can_be_taken_back_and_are_seen() {
        let mut ed = ConsistEdit::new(PathBuf::from("x.bin"), "N".into(), train("ab"));
        assert!(!ed.changed());
        ed.change(|v| v[0].flipped = true);
        ed.change(|_| {});
        assert!(ed.changed() && ed.undo.len() == 1);
        ed.undo();
        assert!(!ed.changed());
    }
}
