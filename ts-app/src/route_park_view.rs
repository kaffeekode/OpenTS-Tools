//! Hiding routes from the game: the two tabs of the route list, the selection of several routes, the buttons below the
//! list and the card shown for hidden routes. The moving itself is `ts_core::route_park`.

use std::collections::BTreeSet;

use ts_core::route_park::{self, ParkError};

use super::*;
use eframe::egui::{Align, Color32, Layout, Margin, Stroke};
use crate::i18n::{tf, tr};
use crate::theme::{self, *};
use crate::view::list_row_resp;

/// Setting key: `0` once the hint is closed.
const HINT: &str = "route_hiding_hint";

#[derive(Default)]
pub(crate) struct RoutePark {
    /// The routes outside the game.
    pub(crate) hidden: Vec<RouteInfo>,
    /// The "Ausgeblendet" tab is open.
    pub(crate) tab_hidden: bool,
    /// Folders marked with Ctrl or Shift click, and where a Shift click starts.
    marked: BTreeSet<String>,
    anchor: Option<String>,
    /// What the last action moved and in which direction, for "Rückgängig".
    undo: Option<(Vec<String>, bool)>,
    /// What did not work.
    problem: Option<String>,
    /// The box that says what hiding is good for: shown until closed or until a route was hidden or shown (`None` = setting not read yet).
    hint: Option<bool>,
}

enum Click {
    Row(usize, egui::Modifiers),
    Menu(String),
    Move(Vec<String>),
    Delete(String),
}

impl App {
    /// Moves the routes and brings the lists up to date. Refuses as a whole while something could still write into them.
    pub(crate) fn park_routes(&mut self, folders: Vec<String>, hide: bool) {
        self.park.problem = None;
        if folders.is_empty() {
            return;
        }
        let touches_selected = self.selected.as_ref().is_some_and(|s| folders.contains(s));
        let pend = &self.scen.ed.ws.pend;
        let refusal = if close_guard::writing() || pend.is_saving() {
            Some(tr("Es wird gerade noch geschrieben. Bitte warten und noch einmal versuchen."))
        } else if touches_selected && self.checking {
            Some(tr("Die Strecke wird gerade geprüft. Bitte gleich noch einmal."))
        } else if touches_selected && !pend.swaps().is_empty() {
            Some(tr("In dieser Strecke sind Änderungen vorgemerkt. Erst speichern oder verwerfen."))
        } else if self.ed.dirty && folders.iter().any(|f| self.ed.path.contains(f.as_str())) {
            Some(tr("Im Editor ist eine Datei dieser Strecke nicht gespeichert."))
        } else {
            match route_park::game_running() {
                Ok(false) => None,
                Ok(true) => Some(tr("Train Simulator läuft. Bitte zuerst beenden.")),
                Err(e) => Some(tf("Nicht geprüft, ob Train Simulator läuft, deshalb nichts verschoben: {}", &[&e])),
            }
        };
        if let Some(text) = refusal {
            self.park.problem = Some(text);
            return;
        }
        self.park.undo = None;
        let root = PathBuf::from(self.railworks.trim());
        let (mut moved, mut failed) = (Vec::new(), Vec::new());
        for folder in folders {
            match route_park::move_route(&root, &folder, hide) {
                Ok(()) => moved.push(folder),
                Err(e) => failed.push((folder, e)),
            }
        }
        if let Some((folder, e)) = failed.first() {
            let why = match e {
                ParkError::TargetExists => tr("Am Ziel gibt es schon einen Ordner mit diesem Namen."),
                ParkError::Missing => tr("Der Ordner ist nicht mehr da."),
                ParkError::BadName => tr("Ungültiger Ordnername."),
                ParkError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => tr("Die Strecke wird gerade benutzt, etwa von einem anderen Programm oder einem Explorer-Fenster."),
                ParkError::Io(e) => e.to_string(),
            };
            self.park.problem = Some(tf("{} nicht verschoben, erste: {}. {}", &[&failed.len(), folder, &why]));
        }
        self.park.marked.clear();
        if self.selected.as_ref().is_some_and(|s| moved.contains(s)) {
            self.selected = None;
            self.report = None;
            self.derived = None;
            self.extra = None;
            self.scenarios.clear();
            self.scen = Default::default();
            self.obj_hits.clear();
            self.pending_check = None;
            self.confirm_delete = false;
            self.rmiss = Default::default();
        }
        // the entries change lists with their new place; reading every route again takes seconds on a large installation
        let (from, to, dir) = if hide { (&mut self.routes, &mut self.park.hidden, route_park::parked_dir(&root)) } else { (&mut self.park.hidden, &mut self.routes, route_park::active_dir(&root)) };
        for folder in &moved {
            if let Some(i) = from.iter().position(|r| &r.folder == folder) {
                let mut route = from.remove(i);
                route.route_file = dir.join(folder).join("RouteProperties.xml");
                to.push(route);
            }
        }
        to.sort_by(|a, b| a.folder.cmp(&b.folder));
        if !moved.is_empty() {
            self.park.undo = Some((moved, hide));
            // whoever has used it does not need the hint any more
            self.close_hiding_hint();
        }
    }

    /// The route list; `collapsible` adds the button that folds it to the strip (while a scenario is open).
    pub(crate) fn routes_list(&mut self, ui: &mut egui::Ui, collapsible: bool) {
        egui::Panel::left("routes")
            .resizable(true)
            .default_size(330.0)
            .size_range(260.0..=520.0)
            .frame(egui::Frame::new().fill(BG).stroke(Stroke::new(1.0, BORDER)).inner_margin(Margin::same(14)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Strecken")).size(20.0).strong());
                    theme::chip(ui, format!("{}", self.routes.len() + self.park.hidden.len()), MUTED);
                    if collapsible {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::icon_button(ui, Icon::ChevronLeft, MUTED, true).on_hover_text(tr("Streckenliste ausblenden")).clicked() {
                                self.routes_strip_open = false;
                            }
                        });
                    }
                });
                ui.add_space(4.0);
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("🔍  Strecke suchen …")).desired_width(f32::INFINITY).margin(Margin::symmetric(10, 8)));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for (hidden, label) in [(false, tf("Im Spiel · {}", &[&self.routes.len()])), (true, tf("Ausgeblendet · {}", &[&self.park.hidden.len()]))] {
                        if theme::tab_text(ui, &label, None, self.park.tab_hidden == hidden).clicked() && self.park.tab_hidden != hidden {
                            self.park.tab_hidden = hidden;
                            self.park.marked.clear();
                            self.park.anchor = None;
                        }
                    }
                });
                ui.add_space(4.0);
                if !self.park.tab_hidden {
                    self.hiding_hint(ui);
                }

                let hidden = self.park.tab_hidden;
                let list = if hidden { &self.park.hidden } else { &self.routes };
                let filter = self.filter.to_lowercase();
                let mut order: Vec<usize> = (0..list.len())
                    .filter(|&i| filter.is_empty() || list[i].display_name(&self.language).to_lowercase().contains(&filter) || list[i].folder.to_lowercase().contains(&filter))
                    .collect();
                order.sort_by_key(|&i| list[i].display_name(&self.language).to_lowercase());
                let shown: Vec<String> = order.iter().map(|&i| list[i].folder.clone()).collect();
                // what the actions apply to: only routes that are visible right now
                let mut targets: Vec<String> = shown.iter().filter(|f| self.park.marked.contains(*f)).cloned().collect();
                if targets.is_empty() && !hidden {
                    targets.extend(shown.iter().find(|f| self.selected.as_ref() == Some(*f)).cloned());
                }
                let mut click: Option<Click> = None;

                egui::Panel::bottom("park_actions").frame(egui::Frame::new()).show_separator_line(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    // the check is over: its message is out of date
                    if !self.checking && self.park.problem.as_ref() == Some(&tr("Die Strecke wird gerade geprüft. Bitte gleich noch einmal.")) {
                        self.park.problem = None;
                    }
                    if let Some(problem) = &self.park.problem {
                        ui.label(RichText::new(problem).color(BAD).size(12.5));
                    }
                    if let Some((moved, was_hide)) = &self.park.undo {
                        ui.horizontal_wrapped(|ui| {
                            let text = if *was_hide { tf("Ausgeblendet: {}", &[&moved.len()]) } else { tf("Eingeblendet: {}", &[&moved.len()]) };
                            ui.label(RichText::new(text).size(12.5));
                            if ui.link(tr("Rückgängig")).clicked() {
                                click = Some(Click::Move(moved.clone()));
                            }
                        });
                    }
                    if hidden {
                        ui.label(RichText::new(tr("Ausgeblendete Strecken erscheinen nicht im Spielmenü. Gelöscht wird nichts.")).color(MUTED).size(12.0));
                    }
                    ui.label(RichText::new(tr("Mehrere auswählen: Strg- oder Umschalt-Klick")).color(MUTED).size(12.0));
                    let full = egui::vec2(ui.available_width(), 32.0);
                    let one = match (hidden, targets.len()) {
                        (false, 0 | 1) => tr("Strecke ausblenden"),
                        (false, n) => tf("{} Strecken ausblenden", &[&n]),
                        (true, 0 | 1) => tr("Strecke einblenden"),
                        (true, n) => tf("{} Strecken einblenden", &[&n]),
                    };
                    if ui.add_enabled(!targets.is_empty(), egui::Button::new(RichText::new(one).color(Color32::WHITE)).fill(theme::PRIMARY).min_size(full)).clicked() {
                        click = Some(Click::Move(targets.clone()));
                    }
                    let all = if hidden { tf("Alle {} einblenden", &[&shown.len()]) } else { tf("Alle {} ausblenden", &[&shown.len()]) };
                    if ui.add_enabled(!shown.is_empty(), egui::Button::new(all).min_size(full)).clicked() {
                        click = Some(Click::Move(shown.clone()));
                    }
                });

                let routes_dir = if hidden { route_park::parked_dir } else { route_park::active_dir }(&PathBuf::from(self.railworks.trim()));
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (row, &i) in order.iter().enumerate() {
                        let route = &list[i];
                        let folder = &route.folder;
                        let selected = self.park.marked.contains(folder) || (!hidden && self.park.marked.is_empty() && self.selected.as_ref() == Some(folder));
                        let dir = routes_dir.join(folder);
                        let warn = if hidden { None } else { self.route_problem_text(folder) };
                        let resp = list_row_resp(ui, route.display_name(&self.language), folder, selected, Some(&dir), warn.as_deref(), 28.0);
                        let x = resp.rect.right() - if warn.is_some() { 82.0 } else { 58.0 };
                        let eye = egui::Rect::from_min_size(egui::pos2(x, resp.rect.top() + 4.0), egui::Vec2::splat(24.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(eye));
                        let (icon, hint) = if hidden { (Icon::EyeOff, tr("Wieder einblenden")) } else { (Icon::Eye, tr("Im Spiel ausblenden: so bleibt das Aufgabenmenü übersichtlich")) };
                        if theme::icon_button(&mut child, icon, MUTED, true).on_hover_text(hint).clicked() {
                            click = Some(Click::Move(vec![folder.clone()]));
                        }
                        if resp.clicked() {
                            click = Some(Click::Row(row, ui.input(|i| i.modifiers)));
                        }
                        if resp.secondary_clicked() {
                            click = Some(Click::Menu(folder.clone()));
                        }
                        resp.context_menu(|ui| {
                            // a right click outside the marked rows means this row alone
                            let these = if targets.contains(folder) { targets.clone() } else { vec![folder.clone()] };
                            let label = match (hidden, these.len()) {
                                (false, 1) => tr("Im Spiel ausblenden"),
                                (false, n) => tf("{} Strecken ausblenden", &[&n]),
                                (true, 1) => tr("Wieder einblenden"),
                                (true, n) => tf("{} Strecken einblenden", &[&n]),
                            };
                            let single = these.len() == 1;
                            if ui.button(label).clicked() {
                                click = Some(Click::Move(these));
                                ui.close();
                            }
                            if ui.button(tr("Ordner öffnen")).clicked() {
                                theme::open_in_explorer(&dir);
                                ui.close();
                            }
                            if !hidden && single && ui.button(tr("Löschen …")).clicked() {
                                click = Some(Click::Delete(folder.clone()));
                                ui.close();
                            }
                        });
                    }
                    if shown.is_empty() {
                        ui.add_space(20.0);
                        let text = if hidden && list.is_empty() { tr("Hier landen Strecken, die du gerade nicht im Spiel sehen willst. Du kannst sie jederzeit zurückholen.") } else { tr("Keine Strecke gefunden") };
                        ui.vertical_centered(|ui| ui.label(RichText::new(text).color(MUTED)));
                    }
                });

                match click {
                    Some(Click::Row(row, mods)) => {
                        let folder = shown[row].clone();
                        if mods.command || mods.shift {
                            // the route that is open counts as marked already
                            self.park.marked = targets.iter().cloned().collect();
                        }
                        let from = self.park.anchor.as_ref().or(self.selected.as_ref()).and_then(|a| shown.iter().position(|f| f == a));
                        if mods.shift && from.is_some() {
                            let from = from.unwrap_or(row);
                            self.park.marked = shown[from.min(row)..=from.max(row)].iter().cloned().collect();
                        } else if mods.command {
                            if !self.park.marked.remove(&folder) {
                                self.park.marked.insert(folder.clone());
                            }
                            self.park.anchor = Some(folder);
                        } else {
                            self.park.marked = [folder.clone()].into();
                            self.park.anchor = Some(folder.clone());
                            if !hidden {
                                if let Some(route) = self.routes.iter().find(|r| r.folder == folder).cloned() {
                                    self.ask_leave(scenario_pending::Leave::Route(route));
                                }
                            }
                        }
                    }
                    Some(Click::Menu(folder)) => {
                        if !targets.contains(&folder) {
                            self.park.marked = [folder].into();
                        }
                    }
                    Some(Click::Move(folders)) => {
                        // "Rückgängig" moves against the direction of the last action
                        let undo = self.park.undo.as_ref().filter(|u| u.0 == folders).map(|u| !u.1);
                        self.park_routes(folders, undo.unwrap_or(!hidden));
                    }
                    Some(Click::Delete(folder)) => self.ask_delete_route(&folder),
                    None => {}
                }
            });
    }

    /// Closes the hint for good.
    fn close_hiding_hint(&mut self) {
        self.park.hint = Some(false);
        if let Err(e) = crate::vehicle_pictures::save_setting(HINT, "0") {
            self.status = e.to_string();
        }
    }

    /// What hiding routes is good for, above the list until it is closed or the function was used.
    fn hiding_hint(&mut self, ui: &mut egui::Ui) {
        let show = *self.park.hint.get_or_insert_with(|| crate::vehicle_pictures::setting(HINT).as_deref() != Some("0"));
        if !show {
            return;
        }
        egui::Frame::new().fill(ACCENT.gamma_multiply(0.10)).stroke(Stroke::new(1.0, ACCENT.gamma_multiply(0.4))).corner_radius(8.0).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Aufgaben im Spiel schneller finden")).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("✕").on_hover_text(tr("Hinweis schließen")).clicked() {
                        self.close_hiding_hint();
                    }
                });
            });
            ui.add(egui::Label::new(RichText::new(tr("Blende Strecken aus, die du gerade nicht fährst: Das Menü im Train Simulator wird übersichtlicher. Gelöscht wird nichts.")).size(12.5)).wrap());
        });
        ui.add_space(4.0);
    }

    /// Right of the list while the hidden routes are shown: they cannot be opened.
    pub(crate) fn hidden_routes_card(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new(tr("Ausgeblendete Strecken")).size(20.0).strong());
            ui.label(RichText::new(tr("Zum Bearbeiten eine Strecke erst wieder einblenden.")).color(MUTED));
            ui.add_space(8.0);
            let folder = route_park::parked_dir(&PathBuf::from(self.railworks.trim()));
            ui.label(RichText::new(folder.display().to_string()).monospace().size(12.0).color(MUTED));
        });
    }
}
