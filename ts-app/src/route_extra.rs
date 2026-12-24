//! Route extras in existing places: the details of `RouteProperties.xml` in the overview, the automatic health check
//! behind the warning marker of the route list, and the list of all used assets with tiles (in "Objekt suchen").
//!
//! Logic: `ts_core::route_info`. Layout is our own; not verified on screen.

use super::*;
use crate::i18n::{tf, tr};
use crate::theme::{self, *};
use std::collections::HashMap;
use std::time::SystemTime;
use ts_core::route_info::{self, RouteProblem, RouteSummary, UsedAsset};

enum Msg {
    /// Result of the health check of generation `.0`.
    Health(u64, HashMap<String, Vec<RouteProblem>>),
    /// All placed objects of a route (or the reason it failed).
    AllUsed(String, Result<Vec<ObjectHit>, String>),
}

/// The state of the three features; one field of [`App`].
pub(crate) struct RouteExtra {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// Counts the route list loads, so a late result of an older load is ignored.
    generation: u64,
    problems: HashMap<String, Vec<RouteProblem>>,
    /// Folder, modification time of the loose file, summary: re-read when the file changes.
    summary: Option<(String, Option<SystemTime>, RouteSummary)>,
    all_running: bool,
    /// Folder, every placed object, the same grouped per asset.
    all: Option<(String, Vec<ObjectHit>, Vec<UsedAsset>)>,
}

impl Default for RouteExtra {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, generation: 0, problems: HashMap::new(), summary: None, all_running: false, all: None }
    }
}

fn problem_text(p: &RouteProblem) -> String {
    match p {
        RouteProblem::Unreadable(e) => tf("RouteProperties.xml nicht lesbar: {}", &[e]),
        RouteProblem::NotRouteProperties => tr("RouteProperties.xml ist keine Streckendatei (kein <cRouteProperties>)."),
        RouteProblem::NotWellFormed(e) => tf("RouteProperties.xml ist kein gültiges XML: {}", &[e]),
        RouteProblem::NoId => tr("RouteProperties.xml hat keinen <ID>-Block."),
    }
}

impl App {
    /// Starts the read-only check of every route's `RouteProperties.xml` in a background thread (once per route list load).
    pub(crate) fn start_route_health(&mut self) {
        self.rex.generation += 1;
        self.rex.problems.clear();
        let generation = self.rex.generation;
        let list: Vec<(String, PathBuf)> = self.routes.iter().map(|r| (r.folder.clone(), r.route_file.clone())).collect();
        let tx = self.rex.tx.clone();
        thread::spawn(move || {
            let found = list
                .into_iter()
                .filter_map(|(folder, file)| {
                    let p = route_info::route_problems(ts_core::routes::read_route_xml(&file));
                    (!p.is_empty()).then_some((folder, p))
                })
                .collect();
            let _ = tx.send(Msg::Health(generation, found));
        });
    }

    /// Takes the results of the background threads; called every frame.
    pub(crate) fn poll_route_extra(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rex.rx.try_recv() {
            match m {
                Msg::Health(g, found) if g == self.rex.generation => self.rex.problems = found,
                Msg::Health(..) => {}
                Msg::AllUsed(folder, result) => {
                    self.rex.all_running = false;
                    match result {
                        Ok(hits) => {
                            let agg = route_info::used_assets(&hits);
                            self.rex.all = Some((folder, hits, agg));
                        }
                        Err(e) => self.status = tf("Fehler: {}", &[&e]),
                    }
                }
            }
            ctx.request_repaint();
        }
        if self.rex.all_running {
            ctx.request_repaint();
        }
    }

    /// Forgets the list of all used assets (after a write that changed the tiles).
    pub(crate) fn invalidate_used_assets(&mut self) {
        self.rex.all = None;
    }

    /// The tooltip of the warning marker of a route in the list, `None` for a healthy route.
    pub(crate) fn route_problem_text(&self, folder: &str) -> Option<String> {
        let p = self.rex.problems.get(folder)?;
        Some(p.iter().map(problem_text).collect::<Vec<_>>().join("\n"))
    }

    fn selected_route_file(&self) -> Option<PathBuf> {
        let folder = self.selected.as_ref()?;
        Some(PathBuf::from(self.railworks.trim()).join("Content").join("Routes").join(folder).join("RouteProperties.xml"))
    }

    /// Reads the details of the selected route's `RouteProperties.xml` again when the selection or the file changed.
    pub(crate) fn refresh_route_summary(&mut self) {
        let (Some(folder), Some(file)) = (self.selected.clone(), self.selected_route_file()) else { return };
        let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        if matches!(&self.rex.summary, Some((f, t, _)) if *f == folder && *t == mtime) {
            return;
        }
        let summary = ts_core::routes::read_route_xml(&file).map(|x| route_info::parse_summary(&x)).unwrap_or_default();
        self.rex.summary = Some((folder, mtime, summary));
    }

    /// Template, skies, weather, terrain and position of the route as one compact card of the overview.
    pub(crate) fn route_details_card(&self, ui: &mut egui::Ui) {
        let Some((folder, _, s)) = &self.rex.summary else { return };
        if self.selected.as_ref() != Some(folder) {
            return;
        }
        let seasons = [tr("Frühling"), tr("Sommer"), tr("Herbst"), tr("Winter")];
        let line = |ui: &mut egui::Ui, text: String| {
            ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0)).wrap());
        };
        let none = || "—".to_string();
        theme::titled_card(ui, &tr("Streckendetails"), "", |ui| {
            egui::Grid::new("route_details").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new(tr("Template")).color(MUTED));
                line(ui, s.template.as_ref().map(route_info::describe_bp).unwrap_or_else(none));
                ui.end_row();
                ui.label(RichText::new(tr("Himmel")).color(MUTED));
                ui.vertical(|ui| {
                    let (set, lines) = route_info::sky_lines(&s.skies);
                    if lines.is_empty() {
                        line(ui, none());
                    }
                    if let Some(set) = set {
                        line(ui, set);
                    }
                    for (i, t) in lines {
                        line(ui, format!("{}: {}", seasons[i], t));
                    }
                });
                ui.end_row();
                ui.label(RichText::new(tr("Wetter")).color(MUTED));
                line(ui, s.weather.as_ref().map(route_info::describe_bp).unwrap_or_else(none));
                ui.end_row();
                ui.label(RichText::new(tr("Gelände")).color(MUTED));
                line(ui, s.terrain.as_ref().map(route_info::describe_bp).unwrap_or_else(none));
                ui.end_row();
                ui.label(RichText::new(tr("Position")).color(MUTED));
                line(
                    ui,
                    match (s.lat_long, &s.utm_zone) {
                        (Some((lat, long)), Some(z)) => format!("{lat:.4}, {long:.4} · UTM {z}"),
                        (Some((lat, long)), None) => format!("{lat:.4}, {long:.4}"),
                        _ => none(),
                    },
                );
                ui.end_row();
                ui.label(RichText::new(tr("Preload-Einträge")).color(MUTED));
                line(ui, s.preloads.to_string());
                ui.end_row();
            });
        });
    }

    /// "Alle benutzten Assets": every placed object of the route with its tile, inside the "Objekt suchen" card.
    /// The search field above filters the list; the CSV has one row per placed object.
    pub(crate) fn all_used_ui(&mut self, ui: &mut egui::Ui) {
        let Some(folder) = self.selected.clone() else { return };
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let busy = self.rex.all_running;
            if ui
                .add_enabled(!busy, egui::Button::new(tr("Alle benutzten Assets mit Kachel")))
                .on_hover_text(tr("Liest alle Objekte der Strecke (Gleise, Scenery) und listet jedes benutzte Asset mit seinen Kacheln. Beim ersten Mal langsam."))
                .clicked()
            {
                self.rex.all_running = true;
                let root = PathBuf::from(self.railworks.trim());
                let (dir, serz) = (root.join("Content").join("Routes").join(&folder), root.join("serz64.exe"));
                let tx = self.rex.tx.clone();
                thread::spawn(move || {
                    let tmp = std::env::temp_dir();
                    let result = ts_core::content::all_used_objects(&dir, &serz, &tmp.join("ts-tools-used-work"), &tmp.join("ts-tools-cache")).map_err(|e| e.to_string());
                    let _ = tx.send(Msg::AllUsed(folder, result));
                });
            }
            if busy {
                ui.spinner();
            }
        });
        let Some((f, hits, agg)) = &self.rex.all else { return };
        if self.selected.as_ref() != Some(f) {
            return;
        }
        let needle = self.obj_query.trim().to_lowercase();
        let shown: Vec<&UsedAsset> = agg.iter().filter(|a| needle.is_empty() || a.path.to_lowercase().contains(&needle)).collect();
        let mut csv = false;
        let mut open: Option<(String, bool)> = None;
        ui.horizontal(|ui| {
            theme::chip(ui, tf("{} Assets, {} Objekte", &[&agg.len(), &hits.len()]), ACCENT);
            if shown.len() != agg.len() {
                theme::chip(ui, tf("{} angezeigt", &[&shown.len()]), MUTED);
            }
            csv = ui.button(tr("Als CSV")).on_hover_text(tr("Eine Zeile je Objekt mit Kachel und Position.")).clicked();
        });
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
        egui::ScrollArea::vertical().id_salt("used_all").max_height(300.0).show_rows(ui, row_h, shown.len(), |ui, range| {
            for a in &shown[range] {
                let row = ui.add(egui::Label::new(RichText::new(format!("{} · {}× · {}", a.path, a.count, route_info::tiles_text(&a.tiles, 4))).monospace()).sense(egui::Sense::click()));
                row.on_hover_text(tr("Rechtsklick: Objekt ersetzen oder entfernen")).context_menu(|ui| {
                    if ui.button(tr("Ersetzen …")).clicked() {
                        open = Some((a.path.clone(), false));
                        ui.close();
                    }
                    if ui.button(tr("Entfernen …")).clicked() {
                        open = Some((a.path.clone(), true));
                        ui.close();
                    }
                });
            }
        });
        if let Some((path, remove)) = open {
            self.redit.open_scene(&path, remove);
        }
        if csv {
            self.pend.csv_job = Some(("used_assets", route_info::USED_CSV_HEADER, route_info::used_csv_rows(hits)));
        }
    }
}
