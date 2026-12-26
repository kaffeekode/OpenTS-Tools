//! Dialogs that change a route's files, each opened from an existing place and each with preview and confirmation:
//!
//! * replace / remove an existing scenery object (right click on a row of "Alle benutzten Assets mit Kachel"),
//! * swap a track type in `Tracks.bin` (button next to "Gleise heben oder senken" in the route tools),
//! * delete a route (right click on the route in the list).
//!
//! Logic: `ts_core::substitute`, `ts_core::trackswap`, `ts_core::tools`. Layout is our own; not verified on screen.

use super::*;
use crate::i18n::{tf, tr};
use crate::theme::{self, *};
use ts_core::content::{ItemKind, MissingPlace};
use ts_core::substitute::{apply_plan, plan_route, SubstitutePlan, TileOutcome};
use eframe::egui::Margin;
use std::path::Path;
use ts_core::trackswap::{self, SwapDone, TrackType};

enum Msg {
    ScenePlan(Result<SubstitutePlan, String>),
    SceneDone(Vec<(PathBuf, TileOutcome)>),
    TrackScan(Result<Vec<TrackType>, String>),
    TrackCands(Vec<BlueprintRef>),
    TrackDone(Result<SwapDone, String>),
}

/// Replace / remove an existing scenery object in all loose tiles.
struct SceneDlg {
    from: BlueprintRef,
    remove: bool,
    to: String,
    busy: bool,
    plan: Option<SubstitutePlan>,
    results: Option<Vec<(PathBuf, TileOutcome)>>,
    error: Option<String>,
    /// Start the preview at once (opened from the missing list).
    auto: bool,
}

/// What the missing list can do about one missing blueprint of the route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowFix {
    /// Objects in loose scenery tiles: replace or remove them; `other` more uses stay.
    Scenery { other: usize },
    /// A track type in `Tracks.bin`: the track swap does it.
    Track,
    /// Only in loose loft, road or other network files: cannot be replaced here.
    Network,
    /// Only inside `.ap` archives.
    Packed,
    /// Named by `RouteProperties.xml`, not placed anywhere.
    RouteFile,
    Unknown,
}

pub(crate) fn row_fix(path: &str, places: &[&MissingPlace], in_route_file: bool) -> RowFix {
    let scenery = places.iter().filter(|p| !p.packed && p.kind == ItemKind::Scenery).count();
    let is_track = path.replace('/', "\\").to_lowercase().contains("\\railnetwork\\track\\");
    if scenery > 0 {
        RowFix::Scenery { other: places.len() - scenery }
    } else if places.is_empty() {
        if in_route_file { RowFix::RouteFile } else { RowFix::Unknown }
    } else if is_track && places.iter().any(|p| !p.packed && p.kind == ItemKind::Track) {
        RowFix::Track
    } else if places.iter().any(|p| !p.packed) {
        RowFix::Network
    } else {
        RowFix::Packed
    }
}

/// The replacement as typed, in the form the tiles use (`Provider\Product\Path\Name.xml`).
pub(crate) fn clean_target(text: &str) -> Option<BlueprintRef> {
    let mut t = text.trim().replace('/', "\\");
    let lower = t.to_ascii_lowercase();
    for (compiled, source) in [(".bin", ".xml"), (".proxybin", ".proxyxml")] {
        if lower.ends_with(compiled) {
            t.truncate(t.len() - compiled.len());
            t.push_str(source);
        }
    }
    parse_blueprint_path(&t)
}

/// A reason of the core, with what it usually means.
fn why_text(why: &str) -> String {
    let hint = if why.contains("os error 5)") || why.contains("os error 32)") {
        tr("Keine Schreibrechte, oder ein anderes Programm (Spiel, Editor, Virenscanner) hält die Datei offen.")
    } else if why == "no SERZ header" {
        tr("Keine gültige Spieldatei (kein SERZ-Kopf).")
    } else if why == "changed since the preview" || why == "hit count differs from the preview" {
        tr("Die Datei hat sich seit der Vorschau geändert.")
    } else {
        return why.to_string();
    };
    format!("{hint}\n{why}")
}

fn unreadable_list(ui: &mut egui::Ui, list: &[(PathBuf, String)]) {
    if list.is_empty() {
        return;
    }
    ui.colored_label(BAD, tf("{} Kacheln nicht lesbar und deshalb nicht geprüft:", &[&list.len()]));
    egui::ScrollArea::vertical().id_salt("scene_unreadable").max_height(100.0).show(ui, |ui| {
        for (p, why) in list {
            ui.colored_label(BAD, format!("{}: {}", tile_name(p), why_text(why)));
        }
    });
}

/// Swap a track type of `Tracks.bin`.
struct TrackDlg {
    types: Option<Vec<TrackType>>,
    cands: Option<Vec<BlueprintRef>>,
    from: Option<usize>,
    to: Option<usize>,
    filter: String,
    confirm: bool,
    busy: bool,
    result: Option<Result<SwapDone, String>>,
}

/// State of the dialogs; one field of [`App`].
pub(crate) struct RouteEdit {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    scene: Option<SceneDlg>,
    track: Option<TrackDlg>,
    /// Route folder waiting for the delete confirmation.
    delete: Option<String>,
    /// The ticked providers list of the provider tab.
    pre: PreloadUi,
}

/// The list of single ticked providers (`RBlueprintSetPreLoad`) in the provider tab.
#[derive(Default)]
struct PreloadUi {
    hide_unused: bool,
    add: String,
    /// Entry waiting for the confirmation to untick it.
    ask_remove: Option<(String, String)>,
    /// Route folder, file time and ticked pairs of `RouteProperties.xml` (read again when the file changes).
    cache: Option<(String, Option<std::time::SystemTime>, Vec<(String, String)>)>,
}

impl Default for RouteEdit {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, scene: None, track: None, delete: None, pre: PreloadUi::default() }
    }
}

fn tile_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn fmt_mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

impl RouteEdit {
    /// Opens the replace / remove dialog for a row of the used-assets list (`path` is `Provider\Product\Id`).
    pub(crate) fn open_scene(&mut self, path: &str, remove: bool) {
        let Some(from) = parse_blueprint_path(path) else { return };
        self.scene = Some(SceneDlg { from, remove, to: String::new(), busy: false, plan: None, results: None, error: None, auto: false });
    }

    /// The same dialog with the replacement filled in and the preview started.
    pub(crate) fn open_scene_planned(&mut self, path: &str, remove: bool, to: &str) {
        self.open_scene(path, remove);
        if let Some(d) = self.scene.as_mut() {
            d.to = if remove { String::new() } else { to.trim().to_string() };
            d.auto = remove || clean_target(to).is_some();
        }
    }
}

impl App {
    /// Opens the track swap dialog and starts reading `Tracks.bin` and the track blueprints of the index.
    pub(crate) fn open_track_dialog(&mut self) {
        let Some(folder) = self.selected.clone() else { return };
        let root = PathBuf::from(self.railworks.trim());
        let (dir, serz) = (root.join("Content").join("Routes").join(&folder), root.join("serz64.exe"));
        self.redit.track = Some(TrackDlg { types: None, cands: None, from: None, to: None, filter: String::new(), confirm: false, busy: true, result: None });
        let tx = self.redit.tx.clone();
        thread::spawn(move || {
            let work = std::env::temp_dir().join("ts-tools-trackswap-scan");
            let _ = tx.send(Msg::TrackScan(trackswap::scan_route(&dir, &serz, &work).map_err(|e| e.to_string())));
        });
        self.start_index_build();
        self.load_track_candidates();
    }

    fn load_track_candidates(&mut self) {
        let (Some(index), Some(d)) = (self.index.clone(), self.redit.track.as_ref()) else { return };
        if d.cands.is_some() {
            return;
        }
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let tx = self.redit.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Msg::TrackCands(trackswap::candidates(&index, &assets)));
        });
    }

    /// Asks to delete the route folder (opened by the right click on the route list).
    pub(crate) fn ask_delete_route(&mut self, folder: &str) {
        self.redit.delete = Some(folder.to_string());
    }

    /// Takes the results of the background threads; called every frame.
    pub(crate) fn poll_route_edit(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.redit.rx.try_recv() {
            match m {
                Msg::ScenePlan(r) => {
                    if let Some(d) = self.redit.scene.as_mut() {
                        d.busy = false;
                        match r {
                            Ok(p) => d.plan = Some(p),
                            Err(e) => d.error = Some(e),
                        }
                    }
                }
                Msg::SceneDone(res) => {
                    let done = res.iter().filter(|(_, r)| matches!(r, TileOutcome::Done { .. })).count();
                    self.status = if done == res.len() {
                        tf("{} Kacheln geändert (nummerierte Sicherung je Kachel). Liste „Alle benutzten Assets“ neu laden.", &[&done])
                    } else {
                        tf("{} Kacheln geändert, {} nicht geändert. Die Gründe stehen im Fenster.", &[&done, &(res.len() - done)])
                    };
                    if let Some(d) = self.redit.scene.as_mut() {
                        d.busy = false;
                        d.results = Some(res);
                    }
                    self.invalidate_used_assets();
                    if done > 0 {
                        self.recheck_route();
                    }
                }
                Msg::TrackScan(r) => {
                    if let Some(d) = self.redit.track.as_mut() {
                        d.busy = false;
                        match r {
                            Ok(t) => d.types = Some(t),
                            Err(e) => d.result = Some(Err(e)),
                        }
                    }
                }
                Msg::TrackCands(c) => {
                    if let Some(d) = self.redit.track.as_mut() {
                        d.cands = Some(c);
                    }
                }
                Msg::TrackDone(r) => {
                    if let Some(d) = self.redit.track.as_mut() {
                        d.busy = false;
                        d.confirm = false;
                        let written = r.is_ok();
                        if let Ok(done) = &r {
                            self.status = tf("{} Gleis-Einträge getauscht (Sicherung: {}).", &[&done.replaced, &tile_name(&done.backup)]);
                        }
                        d.result = Some(r);
                        if written {
                            self.recheck_route();
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
        if self.redit.track.as_ref().is_some_and(|d| d.cands.is_none()) && self.index.is_some() {
            self.load_track_candidates();
        }
        if self.redit.scene.as_ref().is_some_and(|d| d.busy) || self.redit.track.as_ref().is_some_and(|d| d.busy) {
            ctx.request_repaint();
        }
    }

    /// Draws the open dialogs; called every frame.
    pub(crate) fn route_edit_dialogs(&mut self, ctx: &egui::Context) {
        self.scene_dialog(ctx);
        self.track_dialog(ctx);
        self.delete_route_dialog(ctx);
        self.preload_remove_dialog(ctx);
    }

    fn route_properties_dir(&self) -> Option<PathBuf> {
        let folder = self.selected.as_ref()?;
        Some(PathBuf::from(self.railworks.trim()).join("Content").join("Routes").join(folder))
    }

    /// The ticked providers of the selected route (cached by file time).
    fn ticked_providers(&mut self) -> Vec<(String, String)> {
        let (Some(dir), Some(folder)) = (self.route_properties_dir(), self.selected.clone()) else { return Vec::new() };
        let file = dir.join("RouteProperties.xml");
        let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        if !matches!(&self.redit.pre.cache, Some((f, t, _)) if *f == folder && *t == mtime) {
            let list = std::fs::read(&file).map(|b| ts_core::providers_edit::ticked(&String::from_utf8_lossy(&b))).unwrap_or_default();
            self.redit.pre.cache = Some((folder, mtime, list));
        }
        self.redit.pre.cache.as_ref().map(|c| c.2.clone()).unwrap_or_default()
    }

    /// Single providers of `RouteProperties.xml`, inside the card "Preload-Liste" of the provider tab. `used` are the
    /// providers the route uses (provider, product, blueprints).
    pub(crate) fn preload_list_ui(&mut self, ui: &mut egui::Ui, used: &[(String, String, usize)]) {
        let Some(dir) = self.route_properties_dir() else { return };
        let ticked = self.ticked_providers();
        let same = |a: &(String, String), p: &str, q: &str| a.0.eq_ignore_ascii_case(p) && a.1.eq_ignore_ascii_case(q);
        // ticked entries first in file order, then the used ones that are not ticked
        let mut rows: Vec<(String, String, bool, usize)> = ticked
            .iter()
            .map(|t| (t.0.clone(), t.1.clone(), true, used.iter().find(|u| same(t, &u.0, &u.1)).map_or(0, |u| u.2)))
            .collect();
        for u in used {
            if !ticked.iter().any(|t| same(t, &u.0, &u.1)) {
                rows.push((u.0.clone(), u.1.clone(), false, u.2));
            }
        }
        ui.add_space(6.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tf("Eingetragene Provider · {}", &[&ticked.len()])).strong());
            ui.checkbox(&mut self.redit.pre.hide_unused, tr("Unbenutzte ausblenden"));
        });
        let mut toggle: Option<(String, String, bool)> = None;
        egui::ScrollArea::vertical().id_salt("preload_rows").max_height(200.0).show(ui, |ui| {
            for (p, q, on, n) in &rows {
                if self.redit.pre.hide_unused && *n == 0 {
                    continue;
                }
                ui.horizontal(|ui| {
                    let mut state = *on;
                    if ui.checkbox(&mut state, format!("{p}\\{q}")).changed() {
                        toggle = Some((p.clone(), q.clone(), state));
                    }
                    if *n > 0 {
                        theme::chip(ui, tf("{} benutzt", &[n]), MUTED);
                    } else {
                        theme::chip(ui, tr("nicht benutzt"), WARN);
                    }
                });
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.redit.pre.add).hint_text(tr("Provider\\Product")).desired_width(280.0).margin(Margin::symmetric(8, 6)));
            let parts = self.redit.pre.add.trim().split_once('\\').map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).filter(|(a, b)| !a.is_empty() && !b.is_empty());
            if ui.add_enabled(parts.is_some(), egui::Button::new(tr("Hinzufügen"))).on_hover_text(tr("Trägt diesen Provider und dieses Product in RouteProperties.xml ein (nummerierte Sicherung).")).clicked() {
                toggle = parts.map(|(a, b)| (a, b, true));
                self.redit.pre.add.clear();
            }
        });
        match toggle {
            Some((p, q, true)) => {
                self.status = match ts_core::providers_edit::tick_numbered(&dir, &[(p.clone(), q.clone())]) {
                    Ok((0, _)) => tf("{} ist schon eingetragen.", &[&format!("{p}\\{q}")]),
                    Ok((_, b)) => tf("{} eingetragen (Sicherung: {}).", &[&format!("{p}\\{q}"), &b.map(|b| tile_name(&b)).unwrap_or_default()]),
                    Err(e) => tf("Schreiben fehlgeschlagen: {}", &[&e]),
                };
            }
            Some((p, q, false)) => self.redit.pre.ask_remove = Some((p, q)),
            None => {}
        }
    }

    fn preload_remove_dialog(&mut self, ctx: &egui::Context) {
        let Some((p, q)) = self.redit.pre.ask_remove.clone() else { return };
        let Some(dir) = self.route_properties_dir() else { return };
        let used = self.derived.as_ref().and_then(|d| d.providers.iter().find(|u| u.provider.eq_ignore_ascii_case(&p) && u.product.eq_ignore_ascii_case(&q)).map(|u| u.used)).unwrap_or(0);
        let mut answer = None;
        let r = egui::Modal::new(egui::Id::unique("route_preload_remove")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(RichText::new(tr("Provider austragen")).size(16.0).strong());
            ui.label(RichText::new(format!("{p}\\{q}")).monospace());
            ui.add_space(4.0);
            ui.label(tr("Der Eintrag wird aus der Preload-Liste (RBlueprintSetPreLoad) in RouteProperties.xml entfernt. Dateien der Strecke bleiben unverändert; es entsteht eine nummerierte Sicherung."));
            if used > 0 {
                ui.colored_label(WARN, tf("Die Strecke benutzt {} Blueprints dieses Pakets. Ohne Eintrag lädt der Editor sie evtl. nicht.", &[&used]));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if danger_button(ui, &tr("Ja, austragen")).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr("Abbrechen")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_none() && r.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.redit.pre.ask_remove = None;
                self.status = match ts_core::providers_edit::untick_numbered(&dir, &[(p.clone(), q.clone())]) {
                    Ok((0, _)) => tr("Eintrag nicht gefunden, nichts geändert."),
                    Ok((_, b)) => tf("{} ausgetragen (Sicherung: {}).", &[&format!("{p}\\{q}"), &b.map(|b| tile_name(&b)).unwrap_or_default()]),
                    Err(e) => tf("Schreiben fehlgeschlagen: {}", &[&e]),
                };
            }
            Some(false) => self.redit.pre.ask_remove = None,
            None => {}
        }
    }

    fn scene_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.redit.scene.take() else { return };
        let Some(folder) = self.selected.clone() else { return };
        let root = PathBuf::from(self.railworks.trim());
        let (dir, serz) = (root.join("Content").join("Routes").join(&folder), root.join("serz64.exe"));
        let assets = root.join("Assets");
        let to_ref = clean_target(&d.to);
        let to_exists = to_ref.as_ref().and_then(|t| self.index.as_ref().map(|ix| ts_core::compiled_alternatives(&t.path()).iter().any(|p| ix.contains_exact(p)))).unwrap_or(true);
        let action = match (d.remove, &to_ref) {
            (true, _) => Some(Substitution::Remove),
            (false, Some(t)) => Some(Substitution::Replace(t.clone())),
            _ => None,
        };
        let mut start_plan = std::mem::take(&mut d.auto);
        let mut apply = false;
        let mut close = false;
        let r = egui::Modal::new(egui::Id::unique("route_scene_dialog")).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.label(RichText::new(tr(if d.remove { "Objekt entfernen" } else { "Objekt ersetzen" })).size(16.0).strong());
            ui.label(RichText::new(d.from.path()).monospace().size(12.5));
            ui.add_space(4.0);
            ui.label(RichText::new(tr("Wirkt auf lose Scenery-Kacheln der Strecke. Objekte in .ap-Archiven und Gleise bleiben unverändert. Von jeder geänderten Kachel entsteht eine nummerierte Sicherung (.bak, .bak1 …).")).color(MUTED).size(12.0));
            if d.remove {
                ui.label(RichText::new(tr("Entfernt werden Objekte, die dieses Blueprint selbst sind. Ein Asset-Block, der es nur aufzählt (z. B. als Baum), bleibt erhalten.")).color(MUTED).size(12.0));
            } else {
                ui.add_space(6.0);
                ui.label(tr("Ersatz (Provider\\Product\\Pfad):"));
                let free = d.results.is_none() && !d.busy;
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let picked = crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Object(&assets), free, &mut d.to);
                        let edit = ui.add_enabled(free, egui::TextEdit::singleline(&mut d.to).hint_text(tr("Provider\\Product\\Pfad\\Objekt.xml")).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
                        if picked || edit.changed() {
                            d.plan = None;
                            d.error = None;
                        }
                    });
                });
                if to_ref.is_some() && !to_exists {
                    ui.colored_label(WARN, tr("Dieses Ersatz-Asset wurde in Assets nicht gefunden."));
                }
            }
            ui.add_space(8.0);
            if let Some(res) = &d.results {
                let ok = res.iter().filter(|(_, r)| matches!(r, TileOutcome::Done { .. })).count();
                let items: usize = res.iter().map(|(_, r)| if let TileOutcome::Done { items, .. } = r { *items } else { 0 }).sum();
                let failed = res.len() - ok;
                ui.colored_label(if failed == 0 { OK } else { WARN }, tf("{} Objekte in {} Kacheln geändert.", &[&items, &ok]));
                if failed > 0 {
                    ui.colored_label(BAD, tf("{} Kacheln wurden NICHT geändert:", &[&failed]));
                }
                egui::ScrollArea::vertical().id_salt("scene_failed").max_height(160.0).show(ui, |ui| {
                    for (p, r) in res {
                        match r {
                            TileOutcome::Skipped(w) | TileOutcome::Failed(w) => {
                                ui.colored_label(BAD, format!("{}: {}", tile_name(p), why_text(w))).on_hover_text(p.display().to_string());
                            }
                            TileOutcome::Done { .. } => {}
                        }
                    }
                });
                if let Some(p) = &d.plan {
                    unreadable_list(ui, &p.unreadable);
                }
            } else if let Some(e) = &d.error {
                ui.colored_label(BAD, tf("Fehler: {}", &[e]));
            } else if let Some(p) = &d.plan {
                if p.tiles.is_empty() {
                    ui.colored_label(WARN, tr("Keine passenden Objekte in losen Kacheln gefunden."));
                } else {
                    ui.label(RichText::new(tf("{} Objekte in {} Kacheln", &[&p.total_items(), &p.tiles.len()])).strong());
                    if p.total_kept_nested() > 0 {
                        ui.label(RichText::new(tf("{} Asset-Blöcke, die es nur aufzählen, bleiben erhalten.", &[&p.total_kept_nested()])).color(MUTED).size(12.0));
                    }
                    egui::ScrollArea::vertical().id_salt("scene_tiles").max_height(140.0).show(ui, |ui| {
                        for t in &p.tiles {
                            ui.label(RichText::new(format!("{} · {}×{}", tile_name(&t.path), t.items, if t.kept_nested > 0 { format!(" (+{})", t.kept_nested) } else { String::new() })).monospace().size(12.0));
                        }
                    });
                }
                if p.packed_tiles > 0 {
                    ui.colored_label(WARN, tf("{} Kacheln liegen nur in .ap-Archiven der Strecke: sie werden weder geprüft noch geändert.", &[&p.packed_tiles]));
                }
                unreadable_list(ui, &p.unreadable);
            } else if d.busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Kacheln werden gelesen (beim ersten Mal langsam) …"));
                });
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if d.results.is_none() {
                    let can = action.is_some() && !d.busy;
                    if d.plan.is_none() && ui.add_enabled(can, egui::Button::new(tr("Vorschau"))).clicked() {
                        start_plan = true;
                    }
                    if let Some(p) = d.plan.as_ref().filter(|p| p.total_items() > 0) {
                        let label = if d.remove { tf("Ja, {} Objekte in {} Kacheln entfernen", &[&p.total_items(), &p.tiles.len()]) } else { tf("Ja, {} Objekte in {} Kacheln ersetzen", &[&p.total_items(), &p.tiles.len()]) };
                        if danger_button(ui, &label).clicked() {
                            apply = true;
                        }
                    }
                }
                if ui.button(tr(if d.results.is_some() { "Schließen" } else { "Abbrechen" })).clicked() {
                    close = true;
                }
            });
        });
        // while writing, the dialog stays: it is where the result and the errors appear
        if d.busy && d.plan.is_some() {
            close = false;
        } else if r.should_close() {
            close = true;
        }
        if start_plan {
            if let Some(action) = action.clone() {
                d.busy = true;
                d.error = None;
                let (tx, from) = (self.redit.tx.clone(), d.from.clone());
                thread::spawn(move || {
                    let cache = std::env::temp_dir().join("ts-tools-cache");
                    let _ = tx.send(Msg::ScenePlan(plan_route(&dir, &serz, &cache, &from, &action).map_err(|e| e.to_string())));
                });
            }
        } else if apply {
            if let (Some(action), Some(plan)) = (action, d.plan.clone()) {
                d.busy = true;
                let (tx, from) = (self.redit.tx.clone(), d.from.clone());
                let job = crate::close_guard::WriteJob::start();
                thread::spawn(move || {
                    let _job = job;
                    let work = std::env::temp_dir().join("ts-tools-scene-work");
                    let _ = tx.send(Msg::SceneDone(apply_plan(&plan, &from, &action, &serz, &work)));
                });
            }
        }
        if !close {
            self.redit.scene = Some(d);
        }
    }

    fn track_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.redit.track.take() else { return };
        let Some(folder) = self.selected.clone() else { return };
        let root = PathBuf::from(self.railworks.trim());
        let (dir, serz) = (root.join("Content").join("Routes").join(&folder), root.join("serz64.exe"));
        let mut close = false;
        let mut go = false;
        let r = egui::Modal::new(egui::Id::unique("route_track_dialog")).show(ctx, |ui| {
            ui.set_width(660.0);
            ui.label(RichText::new(tr("Gleistyp tauschen")).size(16.0).strong());
            ui.label(RichText::new(tr("Ersetzt einen Gleistyp (Provider, Product und Pfad zusammen) in Networks\\Tracks.bin. Signale, Gleisregeln und Marker bleiben unverändert. Es entsteht eine nummerierte Sicherung (Tracks.bin.bak, .bak1 …); Höhenunterschiede danach mit „Gleise heben oder senken“ ausgleichen.")).color(MUTED).size(12.0));
            ui.add_space(6.0);
            if d.busy && d.types.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Tracks.bin wird gelesen …"));
                });
            }
            if let Some(Err(e)) = &d.result {
                ui.colored_label(BAD, tf("Fehler: {}", &[e]));
            }
            let locked = d.busy || matches!(d.result, Some(Ok(_)));
            if let Some(types) = &d.types {
                ui.label(RichText::new(tf("Benutzte Gleistypen · {}", &[&types.len()])).strong());
                egui::ScrollArea::vertical().id_salt("track_used").max_height(130.0).show(ui, |ui| {
                    for (i, t) in types.iter().enumerate() {
                        let text = format!("{} · {}×", t.blueprint.path(), t.count);
                        if ui.add_enabled_ui(!locked, |ui| ui.selectable_label(d.from == Some(i), RichText::new(text).monospace().size(12.0))).inner.clicked() {
                            d.from = Some(i);
                            d.confirm = false;
                        }
                    }
                });
                if types.is_empty() {
                    ui.colored_label(WARN, tr("Keine Gleistypen in Tracks.bin gefunden."));
                }
                ui.add_space(6.0);
                ui.label(RichText::new(tr("Ersatz aus den Assets (RailNetwork\\Track)")).strong());
                ui.add(egui::TextEdit::singleline(&mut d.filter).hint_text(tr("🔍  Filtern …")).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
                match &d.cands {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("Asset-Index wird gelesen …"));
                        });
                    }
                    Some(c) => {
                        let f = d.filter.trim().to_lowercase();
                        egui::ScrollArea::vertical().id_salt("track_cands").max_height(150.0).show(ui, |ui| {
                            let mut shown = 0;
                            for (i, b) in c.iter().enumerate() {
                                if !f.is_empty() && !b.path().to_lowercase().contains(&f) {
                                    continue;
                                }
                                shown += 1;
                                if shown > 300 {
                                    ui.label(RichText::new(tr("… weitere mit dem Filter eingrenzen")).color(MUTED));
                                    break;
                                }
                                if ui.add_enabled_ui(!locked, |ui| ui.selectable_label(d.to == Some(i), RichText::new(b.path()).monospace().size(12.0))).inner.clicked() {
                                    d.to = Some(i);
                                    d.confirm = false;
                                }
                            }
                            if c.is_empty() {
                                ui.colored_label(WARN, tr("Keine Gleistypen im Asset-Index gefunden."));
                            }
                        });
                    }
                }
            }
            ui.add_space(8.0);
            let pair = match (&d.types, &d.cands, d.from, d.to) {
                (Some(t), Some(c), Some(a), Some(b)) => Some((t[a].clone(), c[b].clone())),
                _ => None,
            };
            if let Some(Ok(done)) = &d.result {
                ui.colored_label(OK, tf("{} Gleis-Einträge getauscht (Sicherung: {}).", &[&done.replaced, &tile_name(&done.backup)]));
            } else if let Some((from, to)) = &pair {
                ui.label(RichText::new(tf("{} Einträge: {} → {}", &[&from.count, &from.blueprint.path(), &to.path()])).monospace().size(12.0));
            }
            ui.horizontal(|ui| {
                if !matches!(d.result, Some(Ok(_))) {
                    match (&pair, d.confirm) {
                        (Some((from, _)), true) => {
                            if danger_button(ui, &tf("Ja, {} Einträge tauschen", &[&from.count])).clicked() {
                                go = true;
                            }
                        }
                        (Some(_), false) => {
                            if ui.add_enabled(!d.busy, egui::Button::new(tr("Tauschen …"))).clicked() {
                                d.confirm = true;
                            }
                        }
                        (None, _) => {
                            ui.add_enabled(false, egui::Button::new(tr("Tauschen …")));
                        }
                    }
                }
                if d.busy && d.types.is_some() {
                    ui.spinner();
                }
                if ui.button(tr(if matches!(d.result, Some(Ok(_))) { "Schließen" } else { "Abbrechen" })).clicked() {
                    close = true;
                }
            });
        });
        if r.should_close() {
            close = true;
        }
        if go {
            if let (Some(types), Some(c), Some(a), Some(b)) = (&d.types, &d.cands, d.from, d.to) {
                let (from, to, expected) = (types[a].blueprint.clone(), c[b].clone(), types[a].count);
                d.busy = true;
                let tx = self.redit.tx.clone();
                let job = crate::close_guard::WriteJob::start();
                thread::spawn(move || {
                    let _job = job;
                    let work = std::env::temp_dir().join("ts-tools-trackswap-work");
                    let _ = tx.send(Msg::TrackDone(trackswap::swap_route(&dir, &serz, &work, &from, &to, expected).map_err(|e| e.to_string())));
                });
            }
        }
        if !close {
            self.redit.track = Some(d);
        }
    }

    fn delete_route_dialog(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.redit.delete.clone() else { return };
        let routes = PathBuf::from(self.railworks.trim()).join("Content").join("Routes");
        let name = self.routes.iter().find(|r| r.folder == folder).map(|r| r.display_name(&self.language).to_string()).unwrap_or_else(|| folder.clone());
        let sum = ts_core::tools::delete_summary(&routes.join(&folder));
        let mut answer = None;
        let r = egui::Modal::new(egui::Id::unique("route_delete_dialog")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new(tr("Strecke löschen")).size(16.0).strong());
            ui.label(RichText::new(name).strong());
            ui.label(RichText::new(format!("Content\\Routes\\{folder}")).monospace().size(12.0));
            ui.add_space(4.0);
            ui.label(tf("Der Ordner der Strecke wird mit allen {} Dateien ({} MB) endgültig und ohne Sicherung gelöscht, darunter Kacheln, Szenarien und {} .ap-Archive im Streckenordner.", &[&sum.files, &fmt_mb(sum.bytes), &sum.archives]));
            ui.label(RichText::new(tr("Inhalte, die in Archiven unter Assets liegen, werden nicht berührt.")).color(MUTED).size(12.0));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if danger_button(ui, &tr("Ja, löschen")).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr("Abbrechen")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_none() && r.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.redit.delete = None;
                match ts_core::tools::delete_route(&routes, &folder) {
                    Ok(()) => {
                        self.routes.retain(|r| r.folder != folder);
                        if self.selected.as_deref() == Some(folder.as_str()) {
                            self.selected = None;
                            self.report = None;
                        }
                        self.status = tf("Route {} gelöscht.", &[&folder]);
                    }
                    Err(e) => self.status = tf("Löschen fehlgeschlagen: {}", &[&e]),
                }
            }
            Some(false) => self.redit.delete = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(kind: ItemKind, packed: bool) -> MissingPlace {
        MissingPlace { path: String::new(), position: None, file: String::new(), kind, packed }
    }

    #[test]
    fn a_row_offers_only_what_can_work() {
        let (s, p, t, l) = (place(ItemKind::Scenery, false), place(ItemKind::Scenery, true), place(ItemKind::Track, false), place(ItemKind::Loft, false));
        assert_eq!(row_fix("A\\B\\x.xml", &[&s, &p, &l], false), RowFix::Scenery { other: 2 });
        assert_eq!(row_fix("A\\B\\x.xml", &[&p], false), RowFix::Packed);
        assert_eq!(row_fix("A\\B\\RailNetwork\\Track\\x.xml", &[&t], false), RowFix::Track);
        assert_eq!(row_fix("A\\B\\x.xml", &[&l], false), RowFix::Network);
        assert_eq!(row_fix("A\\B\\x.xml", &[&t], false), RowFix::Network);
        assert_eq!(row_fix("A\\B\\x.xml", &[], true), RowFix::RouteFile);
    }

    #[test]
    fn a_typed_replacement_takes_the_form_of_the_tiles() {
        let b = clean_target(" A/B/Scenery/x.BIN ").unwrap();
        assert_eq!(b.path(), "A\\B\\Scenery\\x.xml");
        assert!(clean_target("x.xml").is_none());
    }
}
