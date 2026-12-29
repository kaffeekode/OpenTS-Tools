//! Route tab "Fehlende Fahrzeuge": the missing vehicles of all scenarios of the route at once.
//!
//! One row per missing blueprint (vehicles, scenarios, the replacement with its certainty), the scenarios to change
//! (every loose one with missing vehicles ticked at first; those only inside an `.ap` are shown as not changeable),
//! a preview per scenario that follows every change at once, and the write after an explicit confirmation. The write
//! runs on a thread, one scenario after the other through `ts_core::swap_rules::apply_in` (one transaction with `.bak`
//! per scenario); a failed scenario is reported and the others are written all the same. The logic is in
//! `ts_core::route_missing`; the missing blueprints per scenario come from the count of the scenario list.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{poll_slot, spawn_slot, Page, Slot};
use crate::scenario_vehicle_swap::report_text;
use crate::scenario_workspace::{Act, ReplTarget, WsScope};
use crate::theme::{self, *};
use eframe::egui::{vec2, Sense};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use ts_core::assets::normalize;
use ts_core::scenario_consists::VehicleKind;
use ts_core::route_missing::{self as rm, Candidate, RouteMissing, ScenarioInput, ScenarioPreview, Status};
use ts_core::swap_rules::{self as rules, Rule};
use ts_core::vehicle_cache::{self as vc, Certainty, ClassSource, Progress, Reason, Want};
use ts_core::vehicle_swap::{self as vs, MissingReason, NewVehicle, SwapOutcome};

const ROW: f32 = 28.0;
const HEAD: f32 = 24.0;

/// Per scenario what the write did, and the new blueprints written.
type RunResult = (Vec<(String, SwapOutcome)>, Vec<BlueprintRef>);

/// What is suggested for one missing blueprint.
struct Suggestion {
    proposal: Option<Candidate>,
    candidates: Vec<Candidate>,
}

/// Per scenario the warning about driver instructions the planned write would break, or that they could not be read.
type Warnings = Vec<(String, String)>;

/// The look at the driver instructions for one plan.
struct OrderCheck {
    plan: Vec<ScenarioPreview>,
    slot: Option<Slot<Warnings>>,
    found: Option<Warnings>,
    /// Set when the check is no longer wanted.
    cancel: Arc<AtomicBool>,
}

impl Drop for OrderCheck {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Numbers the work folders of the order checks: two of them may run at the same time.
static ORDER_CHECKS: AtomicUsize = AtomicUsize::new(0);

/// A running write.
struct WriteJob {
    progress: Arc<Progress>,
    /// The preview being written.
    plan: Vec<ScenarioPreview>,
    /// The scenarios being written, in order (folder ids).
    folders: Vec<String>,
    slot: Slot<RunResult>,
}

/// State of the tab; reset when another route is selected (not while a write runs).
pub(crate) struct RouteMissingUi {
    route: Option<String>,
    inputs: Vec<ScenarioInput>,
    rows: Vec<RouteMissing>,
    /// Whether `Scenario.bin` lies loose, per folder (looked up once).
    loose: HashMap<String, bool>,
    ticked: BTreeSet<String>,
    /// The ticks were set to the default once the count was complete.
    ticks_set: bool,
    /// Suggestions per missing blueprint (normalised path), for (cache generation, history generation).
    suggestions: HashMap<String, Suggestion>,
    suggestions_key: (u64, u64),
    /// The replacement the user chose per missing blueprint (normalised path); `None` = keep it missing. Blueprints
    /// not in here get their proposal.
    chosen: HashMap<String, Option<BlueprintRef>>,
    /// The row whose replacement list is shown (normalised path).
    sel: Option<String>,
    /// State of that list, the same as in the scenario workspace.
    panel: crate::scenario_list_view::ScenUi,
    keep_flip: bool,
    name_mass: bool,
    /// The preview the user confirmed; any change of the preview takes the confirmation back.
    confirmed: Option<Vec<ScenarioPreview>>,
    orders: Option<OrderCheck>,
    job: Option<WriteJob>,
    results: Option<RunResult>,
}

impl Default for RouteMissingUi {
    fn default() -> Self {
        RouteMissingUi {
            route: None,
            inputs: Vec::new(),
            rows: Vec::new(),
            loose: HashMap::new(),
            ticked: BTreeSet::new(),
            ticks_set: false,
            suggestions: HashMap::new(),
            suggestions_key: (0, 0),
            chosen: HashMap::new(),
            sel: None,
            panel: Default::default(),
            keep_flip: true,
            name_mass: true,
            confirmed: None,
            orders: None,
            job: None,
            results: None,
        }
    }
}

impl RouteMissingUi {
    /// The clicked row, else the first one.
    fn selected_row(&self) -> Option<&RouteMissing> {
        self.rows.iter().find(|r| Some(normalize(&r.blueprint.path())) == self.sel).or_else(|| self.rows.first())
    }

    /// The replacement of a missing blueprint; nothing until the user chose one or took over the recommendations.
    fn replacement(&self, key: &str) -> Option<BlueprintRef> {
        self.chosen.get(key).cloned().flatten()
    }

    /// The recommendations for the rows the user has not decided on.
    fn open_recommendations(&self, cache: &vc::VehicleCache) -> Vec<(String, BlueprintRef)> {
        self.rows
            .iter()
            .map(|r| normalize(&r.blueprint.path()))
            .filter(|k| !self.chosen.contains_key(k))
            .filter_map(|k| {
                let p = self.suggestions.get(&k)?.proposal.as_ref()?;
                let b = cache.vehicle(p.vehicle).blueprint.clone();
                Some((k, b))
            })
            .collect()
    }
}

fn reason_text(r: &Reason) -> String {
    match r {
        Reason::SameClass(c) => tf("Gleiche Klasse: {}", &[&crate::vehicle_store::class_label(*c)]),
        Reason::SameProvider | Reason::SameProduct => tr("Gleicher Anbieter/Paket"),
        Reason::ChosenBefore(n) => tf("{}× zuvor gewählt", &[n]),
        Reason::SimilarName(a, b) => tf("Ähnlicher Name: {} ↔ {}", &[a, b]),
        Reason::RecentlyUsed => tr("Zuletzt verwendet"),
    }
}

fn certainty_text(c: Certainty) -> String {
    tr(match c {
        Certainty::High => "Klasse aus dem Blueprint gelesen",
        Certainty::Medium => "Klasse aus dem Ordnernamen geraten",
        Certainty::Low => "Nur gleiche Art (Lok/Wagen) – wird nicht automatisch vorgeschlagen",
    })
}

/// One to three dots for how sure a replacement is; certainty and reasons on hover.
fn certainty_dots(ui: &mut egui::Ui, c: &Candidate) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 16.0), Sense::hover());
    let n = c.certainty as usize;
    let fill = match c.certainty {
        Certainty::High => OK,
        Certainty::Medium => TEXT,
        Certainty::Low => MUTED,
    };
    for i in 0..3 {
        let r = egui::Rect::from_center_size(egui::pos2(rect.left() + 5.0 + i as f32 * 10.0, rect.center().y), vec2(10.0, 10.0));
        paint_icon(ui.painter(), r, 10.0, if i < n { Icon::Dot } else { Icon::Ring }, if i < n { fill } else { MUTED });
    }
    let mut text = certainty_text(c.certainty);
    for r in &c.reasons {
        text.push('\n');
        text.push_str(&reason_text(r));
    }
    resp.on_hover_text(text)
}

/// A glyph and a word for a state (never colour alone).
fn state(ui: &mut egui::Ui, icon: Icon, color: Color32, text: &str) {
    theme::icon(ui, icon, 12.0, color);
    ui.label(RichText::new(text).color(color));
}

/// A head line (24 high, CARD) with the labels at the given column widths.
fn head(ui: &mut egui::Ui, cols: &[(f32, &str)]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEAD), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, CARD);
    let mut x = rect.left() + 8.0;
    for (w, t) in cols {
        ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, tr(t), egui::FontId::proportional(12.5), MUTED);
        x += w + 8.0;
    }
}

fn missing_text(bp: &BlueprintRef, index: Option<&AssetIndex>) -> String {
    match index.map(|i| vs::missing_reason(bp, i)) {
        Some(MissingReason::Provider) => tf("Nicht installiert: Anbieter {} fehlt", &[&bp.provider]),
        Some(MissingReason::Product) => tf("Nicht installiert: Paket {} fehlt", &[&bp.product]),
        Some(MissingReason::File) | None => tf("Nicht installiert: Datei fehlt im Paket {}", &[&bp.product]),
    }
}

fn file_stem(bp: &BlueprintRef) -> String {
    let file = bp.id.rsplit(['\\', '/']).next().unwrap_or(&bp.id);
    file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file).to_string()
}

impl App {
    /// Missing vehicles over all counted scenarios of the route (for the tab badge).
    pub(crate) fn route_missing_vehicles(&self) -> usize {
        self.scen.missing_found.lock().map(|m| m.values().flatten().flatten().map(|g| g.vehicles).sum()).unwrap_or(0)
    }

    fn scenario_name(&self, folder: &str) -> String {
        self.scenarios.iter().find(|s| s.folder == folder).map(|s| s.name.clone()).unwrap_or_else(|| folder.to_string())
    }

    /// The tab "Fehlende Fahrzeuge".
    pub(crate) fn tab_route_missing(&mut self, ui: &mut egui::Ui) {
        let mut st = std::mem::take(&mut self.rmiss);
        if st.route != self.selected && st.job.is_none() {
            st = RouteMissingUi { route: self.selected.clone(), ..Default::default() };
        }
        // the count of the scenario list fills `missing_found`; started here too
        let mut scen = std::mem::take(&mut self.scen);
        self.scan_missing(ui, &mut scen);
        self.scen = scen;
        self.poll_route_write(ui, &mut st);
        self.update_inputs(&mut st);
        self.update_suggestions(&mut st);
        self.route_missing_body(ui, &mut st);
        self.rmiss = st;
    }

    /// Takes the result of a finished write: the written scenarios are counted again, an open one is reloaded and the
    /// swaps go into the swap history.
    fn poll_route_write(&mut self, ui: &egui::Ui, st: &mut RouteMissingUi) {
        let Some(job) = st.job.as_ref() else { return };
        let Some(r) = poll_slot(ui, &mut Some(job.slot.clone())) else { return };
        let Some(job) = st.job.take() else { return };
        st.confirmed = None;
        st.orders = None;
        let (res, news) = match r {
            Ok(x) => x,
            Err(e) => (job.folders.iter().map(|f| (f.clone(), SwapOutcome::Failed(e.clone()))).collect(), Vec::new()),
        };
        let written: Vec<&String> = res.iter().filter(|(_, o)| o.file_changed()).map(|(f, _)| f).collect();
        if st.route == self.selected {
            if let Ok(mut m) = self.scen.missing_found.lock() {
                for f in &written {
                    m.remove(*f);
                }
            }
            if let Page::Edit(open) = &self.scen.page {
                if written.iter().any(|f| *f == open) {
                    self.scen.ed.undo = None;
                    self.scen.ed.missing = None;
                    self.scen.ed.reload_consists = true;
                }
            }
        }
        // every rule written somewhere counts once in the history
        let mut recorded = BTreeSet::new();
        for p in job.plan.iter().filter(|p| written.contains(&&p.folder)) {
            for (rule, _) in &p.swaps {
                if recorded.insert((normalize(&rule.old.path()), normalize(&rule.new.path()))) {
                    self.swap_history.record(&rule.old, &rule.new);
                }
            }
        }
        if !recorded.is_empty() {
            self.swap_history_gen += 1;
            let _ = self.swap_history.save(&crate::vehicle_store::history_path());
        }
        // also in the status bar: the tab state is gone once another route is selected
        let ok = res.iter().filter(|(_, o)| o.file_changed()).count();
        self.status = tf("Ergebnis: {} Szenarien geschrieben, {} fehlgeschlagen", &[&ok, &(res.len() - ok)]);
        st.results = Some((res, news));
    }

    /// Rebuilds the scenario inputs and the rows from the current count (not while writing, nor for another route).
    fn update_inputs(&self, st: &mut RouteMissingUi) {
        if st.job.is_some() || st.route != self.selected {
            return;
        }
        let Ok(found) = self.scen.missing_found.lock() else { return };
        let route_dir = self.route_dir();
        st.inputs = self
            .scenarios
            .iter()
            .filter_map(|s| {
                let groups = found.get(&s.folder)?.clone();
                let loose = *st.loose.entry(s.folder.clone()).or_insert_with(|| route_dir.join("Scenarios").join(&s.folder).join("Scenario.bin").is_file());
                Some(ScenarioInput { folder: s.folder.clone(), loose, groups })
            })
            .collect();
        st.rows = rm::aggregate(&st.inputs);
        if !st.ticks_set && st.inputs.len() == self.scenarios.len() {
            st.ticked = rm::default_ticks(&st.inputs);
            st.ticks_set = true;
        }
    }

    /// Works out what to suggest for rows that have no suggestion yet (all again when the cache or the history changed).
    fn update_suggestions(&self, st: &mut RouteMissingUi) {
        let key = (self.vehicle_generation(), self.swap_history_gen);
        if st.suggestions_key != key {
            st.suggestions.clear();
            st.suggestions_key = key;
        }
        let todo: Vec<&RouteMissing> = st.rows.iter().filter(|r| !st.suggestions.contains_key(&normalize(&r.blueprint.path()))).collect();
        if todo.is_empty() {
            return;
        }
        let cache = self.vehicle_cache();
        let usage = vc::Usage { recent: &self.recent_vehicles, history: Some(&self.swap_history) };
        let mut add = Vec::new();
        for r in todo {
            let (want, source): (Want, ClassSource) = self.vehicle_want(&r.blueprint, r.kind);
            let proposal = rm::proposal(&cache, &r.blueprint, want, source, &usage);
            let candidates = rm::candidates(&cache, &r.blueprint, want, source, &usage, 12);
            add.push((normalize(&r.blueprint.path()), Suggestion { proposal, candidates }));
        }
        st.suggestions.extend(add);
    }

    /// The chosen replacements as rules (one per missing blueprint that has one).
    fn route_rules(&self, st: &RouteMissingUi) -> Vec<Rule> {
        st.rows.iter().filter_map(|r| st.replacement(&normalize(&r.blueprint.path())).map(|new| Rule { old: r.blueprint.clone(), new })).collect()
    }

    fn route_missing_body(&mut self, ui: &mut egui::Ui, st: &mut RouteMissingUi) {
        let total = self.scenarios.len();
        let counted = st.inputs.len();
        let complete = self.index.is_some() && counted == total;
        let (vehicles, blueprints) = (st.rows.iter().map(|r| r.vehicles).sum::<usize>(), st.rows.len());
        let with_missing = st.inputs.iter().filter(|s| s.groups.as_ref().is_some_and(|g| !g.is_empty())).count();
        let running = st.job.is_some();

        ui.label(RichText::new(tr("Fehlende Fahrzeuge der Strecke")).size(17.0).strong());
        ui.horizontal_wrapped(|ui| {
            ui.label(tf("{} Fahrzeuge fehlen · {} Blueprints · {} Szenarien", &[&vehicles, &blueprints, &with_missing]));
            if self.index.is_none() {
                ui.spinner();
                ui.label(RichText::new(tr("Fehlende Fahrzeuge werden gezählt, sobald der Asset-Index fertig ist …")).color(MUTED).size(12.5));
            } else if !complete {
                ui.spinner();
                ui.label(RichText::new(tf("{} von {} Szenarien geprüft …", &[&counted, &total])).color(MUTED).size(12.5));
            }
        });
        if total == 0 {
            ui.label(RichText::new(tr("Diese Strecke hat keine Szenarien.")).color(MUTED));
            return;
        }
        if complete && st.rows.is_empty() && st.results.is_none() {
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::Check, 16.0, OK);
                ui.label(RichText::new(tr("Alles vorhanden")).size(17.0).strong());
            });
            ui.label(RichText::new(tr("In keinem Szenario der Strecke fehlen Fahrzeuge.")).color(MUTED));
            return;
        }

        let cache = self.vehicle_cache();
        self.vehicle_scan_status(ui);

        ui.add_enabled_ui(!running, |ui| {
            self.missing_table(ui, st, &cache);
            ui.add_space(8.0);
            self.missing_replacement(ui, st, &cache);
            ui.add_space(12.0);
            self.scenario_ticks(ui, st);
        });
        ui.add_space(12.0);
        self.route_preview(ui, st, complete);
        if let Some((res, news)) = &st.results {
            ui.add_space(12.0);
            self.route_results(ui, res, news);
        }
    }

    /// One row per missing blueprint: path, vehicles, scenarios, replacement, certainty.
    fn missing_table(&self, ui: &mut egui::Ui, st: &mut RouteMissingUi, cache: &vc::VehicleCache) {
        let w = ui.available_width();
        let (count_w, scen_w, arrow_w, fit_w) = (40.0, 56.0, 16.0, 36.0);
        let flex = ((w - 16.0 - count_w - scen_w - arrow_w - fit_w - 5.0 * 8.0) / 2.0).max(120.0);
        head(ui, &[(flex, "Fehlt"), (count_w, "Anz."), (scen_w, "Szen."), (arrow_w, ""), (flex, "Ersatz"), (fit_w, "Passt")]);
        let index = self.index.as_deref();
        let shown_row = st.selected_row().map(|r| normalize(&r.blueprint.path()));
        egui::ScrollArea::vertical().id_salt("route_missing_rows").max_height(7.0 * ROW).show(ui, |ui| {
        for r in &st.rows {
            let key = normalize(&r.blueprint.path());
            let current = st.replacement(&key);
            let sugg = st.suggestions.get(&key);
            let row = theme::table_row(ui, ui.scope_id().with(("route_missing_row", &key)), ROW, shown_row.as_deref() == Some(key.as_str()), |ui| {
                theme::row_cell(ui, flex, |ui| {
                    theme::icon(ui, Icon::Warning, 12.0, BAD);
                    let job = theme::bp_text_fit(ui, &r.blueprint, flex - 20.0, false);
                    ui.add(egui::Label::new(job).truncate()).on_hover_ui(|ui| {
                        ui.label(RichText::new(r.blueprint.path().replace('/', "\\")).monospace().size(12.5));
                        ui.label(missing_text(&r.blueprint, index));
                    });
                });
                theme::row_cell(ui, count_w, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(r.vehicles.to_string()).monospace().size(12.5)));
                });
                theme::row_cell(ui, scen_w, |ui| {
                    let lines: Vec<String> = r.scenarios.iter().map(|(f, n)| format!("{n} × {}", self.scenario_name(f))).collect();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(r.scenarios.len().to_string()).monospace().size(12.5)).on_hover_text(lines.join("\n")));
                });
                theme::row_cell(ui, arrow_w, |ui| theme::icon(ui, Icon::ArrowRight, 12.0, MUTED));
                theme::row_cell(ui, flex, |ui| match &current {
                    Some(b) => {
                        let job = theme::bp_text_fit(ui, b, flex - 8.0, false);
                        ui.add(egui::Label::new(job).truncate()).on_hover_text(b.path().replace('/', "\\"));
                    }
                    None => {
                        ui.label(RichText::new(tr("Kein Ersatz")).color(MUTED));
                    }
                });
                theme::row_cell(ui, fit_w, |ui| {
                    let shown = current.as_ref().and_then(|b| sugg?.candidates.iter().find(|c| normalize(&cache.vehicle(c.vehicle).blueprint.path()) == normalize(&b.path())));
                    if let Some(c) = shown {
                        certainty_dots(ui, c);
                    }
                });
            });
            if row.clicked() {
                st.sel = Some(key.clone());
            }
        }
        });
        let open = st.open_recommendations(cache);
        if !open.is_empty() && ui.button(tf("Empfehlungen übernehmen ({})", &[&open.len()])).on_hover_text(tr("Trägt für noch offene Zeilen den Ersatz derselben Klasse ein (●●● oder ●●○). Geschrieben wird dabei nichts.")).clicked() {
            st.chosen.extend(open.into_iter().map(|(k, b)| (k, Some(b))));
        }
    }

    /// The replacement list of the scenario workspace for the selected row.
    fn missing_replacement(&mut self, ui: &mut egui::Ui, st: &mut RouteMissingUi, cache: &vc::VehicleCache) {
        let Some(r) = st.selected_row().cloned() else { return };
        let key = normalize(&r.blueprint.path());
        // the list counts targets: one per missing vehicle of this blueprint, over all scenarios
        let targets = (1..=r.vehicles).map(|pos| vs::Target { consist: 0, pos, flipped: false, old: r.blueprint.clone() }).collect();
        let target = ReplTarget {
            key: key.clone(),
            old: r.blueprint.clone(),
            kind: r.kind,
            name: self.vehicle_name(cache, &r.blueprint),
            same: true,
            missing: true,
            selected: r.vehicles,
            new_at: None,
            insert: None,
            scopes: vec![(WsScope::Scenario, targets)],
        };
        if st.replacement(&key).is_some() && ui.button(tr("Nicht ersetzen (bleibt fehlend)")).clicked() {
            st.chosen.insert(key.clone(), None);
        }
        ui.add_space(4.0);
        let can = st.job.is_none();
        if let Some(Act::Assign(_, new)) = self.replacement_panel(ui, &mut st.panel, &target, can) {
            st.chosen.insert(key, Some(new));
        }
    }

    /// The scenarios with missing vehicles and their ticks.
    fn scenario_ticks(&self, ui: &mut egui::Ui, st: &mut RouteMissingUi) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Szenarien")).strong());
            if ui.add(egui::Button::new(RichText::new(tr("Alle änderbaren")).color(ACCENT)).frame(false)).clicked() {
                st.ticked = rm::default_ticks(&st.inputs);
                st.ticks_set = true;
            }
            if ui.add(egui::Button::new(RichText::new(tr("Keine")).color(ACCENT)).frame(false)).clicked() {
                st.ticked.clear();
                st.ticks_set = true;
            }
        });
        let w = ui.available_width();
        let (tick_w, count_w, state_w) = (24.0, 40.0, 220.0);
        let name_w = (w - 16.0 - tick_w - count_w - state_w - 3.0 * 8.0).max(120.0);
        head(ui, &[(tick_w, ""), (name_w, "Szenario"), (count_w, "Fehlt"), (state_w, "Status")]);
        for s in &st.inputs {
            let missing: Option<usize> = s.groups.as_ref().map(|g| g.iter().map(|g| g.vehicles).sum());
            if missing == Some(0) {
                continue;
            }
            let changeable = s.loose && missing.is_some();
            theme::table_row(ui, ui.scope_id().with(("route_missing_scen", &s.folder)), ROW, false, |ui| {
                theme::row_cell(ui, tick_w, |ui| {
                    let mut on = changeable && st.ticked.contains(&s.folder);
                    if ui.add_enabled(changeable, egui::Checkbox::without_text(&mut on)).changed() {
                        st.ticks_set = true;
                        if on {
                            st.ticked.insert(s.folder.clone());
                        } else {
                            st.ticked.remove(&s.folder);
                        }
                    }
                });
                theme::row_cell(ui, name_w, |ui| {
                    ui.add(egui::Label::new(self.scenario_name(&s.folder)).truncate()).on_hover_text(&s.folder);
                });
                theme::row_cell(ui, count_w, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(missing.map(|n| n.to_string()).unwrap_or_else(|| "–".into())).monospace().size(12.5)));
                });
                theme::row_cell(ui, state_w, |ui| match (missing, s.loose) {
                    (None, _) => state(ui, Icon::Warning, BAD, &tr("nicht lesbar")),
                    (Some(_), false) => {
                        state(ui, Icon::Cross, MUTED, &tr("nicht änderbar (nur in .ap)"));
                    }
                    (Some(_), true) => state(ui, Icon::Dot, if st.ticked.contains(&s.folder) { WARN } else { MUTED }, &tr(if st.ticked.contains(&s.folder) { "wird geändert" } else { "nicht angekreuzt" })),
                });
            });
        }
    }

    /// The preview per scenario, the confirmation and the write (or its progress).
    fn route_preview(&self, ui: &mut egui::Ui, st: &mut RouteMissingUi, complete: bool) {
        ui.label(RichText::new(tr("Vorschau – noch nichts geschrieben")).strong());
        let rules = self.route_rules(st);
        let plan = rm::preview(&st.inputs, &rules, &st.ticked);
        let shown: Vec<&ScenarioPreview> = plan.iter().filter(|p| p.status != Status::Nothing && p.status != Status::Unreadable).collect();
        if shown.is_empty() {
            ui.label(RichText::new(tr("Kein Ersatz gewählt: es würde nichts geändert.")).color(MUTED));
        }
        for p in &shown {
            ui.horizontal(|ui| {
                match p.status {
                    Status::Write => state(ui, Icon::Dot, WARN, &tr("wird geschrieben")),
                    Status::ApOnly => state(ui, Icon::Cross, MUTED, &tr("nur in .ap – wird übersprungen")),
                    _ => state(ui, Icon::Ring, MUTED, &tr("nicht angekreuzt")),
                }
                ui.label(RichText::new(self.scenario_name(&p.folder)).strong()).on_hover_text(&p.folder);
                let parts: Vec<String> = p.swaps.iter().map(|(r, n)| format!("{n} × {} → {}", file_stem(&r.old), file_stem(&r.new))).collect();
                ui.label(RichText::new(parts.join(" · ")).color(MUTED).size(12.5)).on_hover_text(p.swaps.iter().map(|(r, n)| format!("{n} × {} → {}", r.old.path(), r.new.path())).collect::<Vec<_>>().join("\n"));
            });
        }
        let writes: Vec<&ScenarioPreview> = plan.iter().filter(|p| p.status == Status::Write).collect();
        let vehicles: usize = writes.iter().map(|p| p.vehicles()).sum();
        if let Some(job) = &st.job {
            let (done, total) = (job.progress.done.load(Ordering::Relaxed), job.progress.total.load(Ordering::Relaxed));
            ui.horizontal(|ui| {
                let text = if total == 0 {
                    tr("Neue Blueprints werden gelesen …")
                } else {
                    let name = job.folders.get(done.min(total - 1)).map(|f| self.scenario_name(f)).unwrap_or_default();
                    tf("Szenario {} von {} wird geschrieben: {}", &[&(done + 1).min(total), &total, &name])
                };
                let frac = if total == 0 { 0.0 } else { done as f32 / total as f32 };
                ui.add(egui::ProgressBar::new(frac).desired_width(360.0).text(text));
                let cancelling = job.progress.cancel.load(Ordering::Relaxed);
                if ui.add_enabled(!cancelling, egui::Button::new(tr("Abbrechen"))).on_hover_text(tr("Hält nach dem Szenario an, das gerade geschrieben wird; die übrigen bleiben unverändert.")).clicked() {
                    job.progress.cancel.store(true, Ordering::Relaxed);
                }
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            return;
        }
        if writes.is_empty() {
            st.confirmed = None;
            return;
        }
        ui.label(tf("Insgesamt {} Fahrzeuge in {} Szenarien. Jedes Szenario wird einzeln geschrieben und bekommt beim ersten Schreiben eine .bak; schlägt eines fehl, werden die anderen trotzdem geschrieben.", &[&vehicles, &writes.len()]));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut st.keep_flip, tr("Flip-Zustand beibehalten"));
            ui.checkbox(&mut st.name_mass, tr("Name und Masse aus dem neuen Blueprint übernehmen"));
        });
        if !complete {
            ui.label(RichText::new(tr("Schreiben geht erst, wenn alle Szenarien geprüft sind.")).color(MUTED).size(12.5));
            st.confirmed = None;
            return;
        }
        let Some(warnings) = self.route_orders(ui, st, &plan) else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(tr("Fahraufträge werden geprüft …")).color(MUTED).size(12.5));
            });
            st.confirmed = None;
            return;
        };
        for (folder, warning) in &warnings {
            ui.colored_label(WARN, format!("{}: {warning}", self.scenario_name(folder)));
        }
        let mut ok = st.confirmed.as_ref() == Some(&plan);
        if ui.checkbox(&mut ok, tr("Vorschau geprüft – jetzt schreiben lassen")).changed() || !ok {
            st.confirmed = ok.then(|| plan.clone());
        }
        if ui.add_enabled(ok, egui::Button::new(RichText::new(tf("In {} Szenarien schreiben", &[&writes.len()])).color(Color32::WHITE).strong()).fill(PRIMARY)).clicked() {
            self.start_route_write(st, plan);
        }
    }

    /// The warnings about driver instructions for the scenarios `plan` writes, read on a thread; `None` while it runs.
    fn route_orders(&self, ui: &egui::Ui, st: &mut RouteMissingUi, plan: &[ScenarioPreview]) -> Option<Warnings> {
        if st.orders.as_ref().is_none_or(|c| c.plan != plan) {
            let rw = PathBuf::from(self.railworks.trim());
            let (route_dir, index, todo) = (self.route_dir(), self.index.clone(), plan.to_vec());
            let old_kinds: HashMap<String, VehicleKind> = st.rows.iter().map(|r| (normalize(&r.blueprint.path()), r.kind)).collect();
            let cancel = Arc::new(AtomicBool::new(false));
            let stop = cancel.clone();
            let slot = spawn_slot(move || {
                let work = std::env::temp_dir().join(format!("ts-tools-route-orders-{}-{}", std::process::id(), ORDER_CHECKS.fetch_add(1, Ordering::Relaxed)));
                let (serz, assets) = (rw.join("serz64.exe"), rw.join("Assets"));
                let wanted = rm::new_blueprints(&todo);
                let kinds: HashMap<String, VehicleKind> = wanted.iter().map(|b| (normalize(&b.path()), NewVehicle::read(b, false, index.as_deref(), &assets, &serz, &work.join("bp")).info.and_then(|i| i.kind).unwrap_or_default())).collect();
                let kind = |m: &HashMap<String, VehicleKind>, b: &BlueprintRef| m.get(&normalize(&b.path())).copied().unwrap_or_default();
                let mut found = Warnings::new();
                for p in todo.iter().filter(|p| p.status == Status::Write) {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    // swaps that keep the kind of vehicle break nothing
                    if p.swaps.iter().all(|(r, _)| kind(&old_kinds, &r.old) != VehicleKind::Unknown && kind(&old_kinds, &r.old) == kind(&kinds, &r.new)) {
                        continue;
                    }
                    match ts_core::scenario_consists::read_scenario_xml(&route_dir, &p.folder, &serz, &work.join(&p.folder)) {
                        Ok(xml) => {
                            let swaps: Vec<Rule> = p.swaps.iter().map(|(r, _)| r.clone()).collect();
                            let new: Vec<_> = swaps.iter().map(|r| kind(&kinds, &r.new)).collect();
                            if let Some(lost) = rules::broken_orders(&xml, &swaps, &new) {
                                found.push((p.folder.clone(), crate::scenario_pending::orders_warning(&lost, &ts_core::scenario_consists::parse_scenario_consists(&xml))));
                            }
                        }
                        Err(e) => found.push((p.folder.clone(), tf("⚠ Fahraufträge nicht prüfbar: {}", &[&e]))),
                    }
                }
                let _ = std::fs::remove_dir_all(&work);
                Ok(found)
            });
            st.orders = Some(OrderCheck { plan: plan.to_vec(), slot: Some(slot), found: None, cancel });
        }
        let check = st.orders.as_mut()?;
        if let Some(r) = poll_slot(ui, &mut check.slot) {
            // the thread itself failed: every scenario to write goes unchecked
            check.found = Some(r.unwrap_or_else(|e| plan.iter().filter(|p| p.status == Status::Write).map(|p| (p.folder.clone(), tf("⚠ Fahraufträge nicht prüfbar: {}", &[&e]))).collect()));
        }
        check.found.clone()
    }

    /// Starts the write of the scenarios marked to write in `plan` on a thread.
    fn start_route_write(&self, st: &mut RouteMissingUi, plan: Vec<ScenarioPreview>) {
        let rw = PathBuf::from(self.railworks.trim());
        let (route_dir, index, keep_flip, name_mass) = (self.route_dir(), self.index.clone(), st.keep_flip, st.name_mass);
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        let folders: Vec<String> = plan.iter().filter(|x| x.status == Status::Write).map(|x| x.folder.clone()).collect();
        st.results = None;
        let job_plan = plan.clone();
        let job = crate::close_guard::WriteJob::start();
        let slot = spawn_slot(move || {
            let _job = job;
            let (serz, assets, work) = (rw.join("serz64.exe"), rw.join("Assets"), std::env::temp_dir().join("ts-tools-route-missing"));
            let wanted = rm::new_blueprints(&plan);
            let news: Vec<NewVehicle> = wanted.iter().map(|b| NewVehicle::read(b, name_mass, index.as_deref(), &assets, &serz, &work.join("bp"))).collect();
            let res = rm::write_all(&plan, &news, &p, |folder, with_new| rules::apply_in(&route_dir, folder, &serz, &work.join(folder), with_new, keep_flip));
            Ok((res, wanted))
        });
        st.job = Some(WriteJob { progress, plan: job_plan, folders, slot });
    }

    /// The result per scenario of the last write.
    fn route_results(&self, ui: &mut egui::Ui, res: &[(String, SwapOutcome)], news: &[BlueprintRef]) {
        let ok = res.iter().filter(|(_, o)| o.file_changed()).count();
        ui.label(RichText::new(tf("Ergebnis: {} Szenarien geschrieben, {} fehlgeschlagen", &[&ok, &(res.len() - ok)])).strong());
        for (f, o) in res {
            let name = self.scenario_name(f);
            let (text, good) = match o {
                SwapOutcome::WrittenOk(rep) | SwapOutcome::WrittenWithWarnings(rep) => report_text(&name, rep, self.index.as_deref(), news),
                SwapOutcome::Failed(e) => (tf("Szenario {}: nicht geschrieben – {}", &[&name, e]), false),
                SwapOutcome::RestoreFailed(e) => (tf("Szenario {}: Schreiben fehlgeschlagen und nicht vollständig zurückgesetzt, bitte aus der .bak wiederherstellen – {}", &[&name, e]), false),
            };
            ui.horizontal_wrapped(|ui| {
                theme::icon(ui, if good { Icon::Check } else { Icon::Warning }, 12.0, if good { OK } else { BAD });
                ui.label(RichText::new(text).color(if good { TEXT } else { BAD }));
            });
        }
    }
}
