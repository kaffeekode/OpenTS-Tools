//! Scenario tab, list page: search, a table of the route's scenarios (tick boxes, sortable by name), one toolbar
//! (edit, clone, actions for the ticked rows). The edit page for one scenario is in `scenario_editor_view`.
//!
//! Also holds the state of the whole tab and helpers shared with the edit page (message bar, dialogs, background slots).

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_editor_view::EditState;
use crate::theme::{self, *};
use eframe::egui::Margin;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use ts_core::scenario_fields as sf;
use ts_core::scenario_items as si;
use ts_core::vehicle_swap::{missing_totals, MissingGroup};

/// Result of a background job, filled by the worker thread and taken by the UI.
pub(crate) type Slot<T> = Arc<Mutex<Option<Result<T, String>>>>;

/// Runs `job` on a thread; its result appears in the returned slot.
pub(crate) fn spawn_slot<T: Send + 'static>(job: impl FnOnce() -> Result<T, String> + Send + 'static) -> Slot<T> {
    let slot: Slot<T> = Arc::new(Mutex::new(None));
    let s = slot.clone();
    thread::spawn(move || {
        let r = job();
        if let Ok(mut g) = s.lock() {
            *g = Some(r);
        }
    });
    slot
}

/// Takes the finished result out of `slot` (and clears it); asks for a repaint while it is still running.
pub(crate) fn poll_slot<T>(ui: &egui::Ui, slot: &mut Option<Slot<T>>) -> Option<Result<T, String>> {
    let done = slot.as_ref()?.lock().ok().and_then(|mut g| g.take());
    if done.is_some() {
        *slot = None;
    } else {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    done
}

/// Message of the last action: text and whether it succeeded.
pub(crate) type Msg = Option<(String, bool)>;

pub(crate) fn to_msg(r: Result<String, String>) -> Msg {
    Some(match r {
        Ok(t) => (t, true),
        Err(t) => (t, false),
    })
}

/// The one place where the result of the last action is shown (green = done, red = failed).
pub(crate) fn msg_bar(ui: &mut egui::Ui, msg: &mut Msg) {
    msg_bar_with(ui, msg, None);
}

/// [`msg_bar`] with an optional action button (e.g. "Rückgängig"); returns true when it was clicked.
pub(crate) fn msg_bar_with(ui: &mut egui::Ui, msg: &mut Msg, action: Option<&str>) -> bool {
    let mut clicked = false;
    let Some((text, ok)) = msg.clone() else { return false };
    let c = if ok { OK } else { BAD };
    egui::Frame::new()
        .fill(c.gamma_multiply(0.14))
        .stroke(egui::Stroke::new(1.0, c.gamma_multiply(0.55)))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let text_width = (ui.available_width() - msg_bar_reserved(ui, action)).max(80.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(if ok { "✓" } else { "×" }).color(c).strong());
                // long texts (e.g. two results after a save) wrap beside the buttons
                ui.vertical(|ui| {
                    ui.set_width(text_width);
                    // a single line sits in the middle of the row, level with the icon and the buttons
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let text_height = ui.painter().layout(text.clone(), font, c, text_width).size().y;
                    let row = ui.spacing().interact_size.y;
                    if text_height < row {
                        ui.add_space((row - text_height) / 2.0);
                    }
                    // a very long report scrolls instead of pushing the page away
                    egui::ScrollArea::vertical().id_salt("msg_text").max_height(msg_bar_max_text(ui)).auto_shrink([false, true]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(c)).wrap());
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✕").on_hover_text(tr("Meldung ausblenden")).clicked() {
                        *msg = None;
                    }
                    if let Some(a) = action {
                        if ui.button(RichText::new(format!("↶ {a}")).strong()).clicked() {
                            clicked = true;
                        }
                    }
                });
            });
        });
    clicked
}

/// The width of a message bar that is not for its text: icon, buttons and the gaps between them.
fn msg_bar_reserved(ui: &egui::Ui, action: Option<&str>) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = |t: String| ui.painter().layout_no_wrap(t, font.clone(), OK).size().x;
    let gap = ui.spacing().item_spacing.x;
    let button = |t: String| width(t) + 2.0 * ui.spacing().button_padding.x + gap;
    width("✓".into()) + gap + button("✕".into()) + action.map_or(0.0, |a| button(format!("↶ {a}"))) + gap
}

/// The most room the text of a message bar takes: a third of the window.
fn msg_bar_max_text(ui: &egui::Ui) -> f32 {
    (ui.ctx().content_rect().height() / 3.0).max(64.0)
}

/// How high [`msg_bar_with`] gets in a place `width` wide.
pub(crate) fn msg_bar_height(ui: &egui::Ui, text: &str, width: f32, action: Option<&str>) -> f32 {
    // inner margin 12 left and right, 8 above and below, 1 px frame
    let text_width = (width - 26.0 - msg_bar_reserved(ui, action)).max(80.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui.painter().layout(text.to_string(), font, OK, text_width);
    galley.size().y.min(msg_bar_max_text(ui)).max(ui.spacing().interact_size.y) + 20.0
}

/// A small modal window with `body`, OK and Cancel. Returns `Some(true)` for OK, `Some(false)` for Cancel/Escape.
pub(crate) fn dialog(ctx: &egui::Context, title: &str, text: &str, ok_label: &str, danger: bool, body: impl FnOnce(&mut egui::Ui)) -> Option<bool> {
    let mut out = None;
    let r = egui::Modal::new(egui::Id::unique("scenario_dialog")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(RichText::new(title).size(16.0).strong());
        if !text.is_empty() {
            ui.label(RichText::new(text).color(MUTED).size(12.5));
        }
        ui.add_space(6.0);
        body(ui);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let ok = if danger { theme::danger_button(ui, ok_label) } else { theme::primary_button(ui, ok_label) };
            if ok.clicked() {
                out = Some(true);
            }
            if ui.button(tr("Abbrechen")).clicked() {
                out = Some(false);
            }
        });
    });
    if out.is_none() && r.should_close() {
        out = Some(false);
    }
    out
}

/// `Provider/Product/RailVehicles/…/name.xml` (or with backslashes) to a blueprint reference.
pub(crate) fn parse_bp(t: &str) -> Option<ts_core::route::BlueprintRef> {
    let t = t.trim().replace('/', &char::from(92).to_string());
    let mut it = t.splitn(3, char::from(92));
    let (p, q, id) = (it.next()?, it.next()?, it.next()?);
    (!p.is_empty() && !q.is_empty() && !id.is_empty()).then(|| ts_core::route::BlueprintRef { provider: p.into(), product: q.into(), id: id.into() })
}

/// The table of used items (scenario, provider, product, blueprint, installed).
pub(crate) fn items_table(ui: &mut egui::Ui, id: &str, rows: &[si::ItemRow]) {
    egui::ScrollArea::vertical().id_salt(id).max_height(360.0).show(ui, |ui| {
        egui::Grid::new((id, "grid")).striped(true).num_columns(5).show(ui, |ui| {
            for h in ["Szenario", "Provider", "Product", "BlueprintID", "Status"] {
                ui.label(RichText::new(tr(h)).strong());
            }
            ui.end_row();
            for r in rows.iter().take(5000) {
                ui.label(&r.scenario);
                ui.label(&r.item.provider);
                ui.label(&r.item.product);
                ui.label(&r.item.id);
                match r.installed {
                    Some(true) => ui.label(tr("vorhanden")),
                    Some(false) => ui.label(RichText::new(tr("fehlt")).color(WARN)),
                    None => ui.label(""),
                };
                ui.end_row();
            }
        });
    });
}

/// Sort order of the scenario list.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ListSort {
    /// Most missing vehicles first (then unreadable, then not counted yet).
    #[default]
    MissingDesc,
    NameAsc,
    NameDesc,
}

/// The rows sorted by `sort`: by name, or by missing vehicles (counted rows by count descending, then unreadable ones,
/// then those still being counted; equal ones by name). `missing` gives the count of a folder: `Some(Some(n))`
/// counted, `Some(None)` unreadable, `None` not counted yet.
pub(crate) fn sorted_folders(list: &[ts_core::tools::ScenarioEntry], sort: ListSort, missing: impl Fn(&str) -> Option<Option<usize>>) -> Vec<String> {
    let mut rows: Vec<&ts_core::tools::ScenarioEntry> = list.iter().collect();
    let name = |s: &ts_core::tools::ScenarioEntry| (s.name.to_lowercase(), s.folder.clone());
    match sort {
        ListSort::NameAsc => rows.sort_by_cached_key(|s| name(s)),
        ListSort::NameDesc => {
            rows.sort_by_cached_key(|s| name(s));
            rows.reverse();
        }
        ListSort::MissingDesc => rows.sort_by_cached_key(|s| {
            let rank = match missing(&s.folder) {
                Some(Some(n)) => (0, usize::MAX - n),
                Some(None) => (1, 0),
                None => (2, 0),
            };
            (rank, name(s))
        }),
    }
    rows.into_iter().map(|s| s.folder.clone()).collect()
}

/// Indices into `list` in the order of `frozen` (the order of the last finished count); rows not in it follow at the
/// bottom in the order of `list`.
pub(crate) fn stable_order(list: &[ts_core::tools::ScenarioEntry], frozen: &[String]) -> Vec<usize> {
    let at: HashMap<&str, usize> = frozen.iter().enumerate().map(|(i, f)| (f.as_str(), i)).collect();
    let mut idx: Vec<usize> = (0..list.len()).collect();
    idx.sort_by_key(|&i| (at.get(list[i].folder.as_str()).copied().unwrap_or(usize::MAX), i));
    idx
}

#[derive(Default)]
pub(crate) enum Page {
    #[default]
    List,
    /// Edit page of the scenario with this folder id.
    Edit(String),
}

/// State of the scenario tab. Nothing is persisted; it is reset when another route is selected.
#[derive(Default)]
pub(crate) struct ScenUi {
    pub page: Page,
    pub ed: EditState,
    /// The track map of the route for the "Karte" tab (development builds only).
    #[cfg(feature = "dev")]
    pub(crate) map: crate::map_view::MapUi,
    filter: String,
    sort: ListSort,
    /// Row order (folder ids) of the last finished count; kept while counting so rows do not jump.
    pub(crate) order: Vec<String>,
    /// What `order` was made for: sort, filter, only-missing, counted scenarios, listed scenarios.
    order_key: Option<(ListSort, String, bool, usize, usize)>,
    /// Row selected in the table (folder id).
    pub selected: Option<String>,
    /// Folders ticked for the bulk actions.
    pub ticked: BTreeSet<String>,
    /// Folders the open delete question is about.
    pub(crate) confirm_delete: Option<Vec<String>>,
    pub msg: Msg,
    items: Option<Vec<si::ItemRow>>,
    items_pending: Option<Slot<Vec<si::ItemRow>>>,
    /// Consists kept as "comparison A" (scenario name, consists); survives switching scenarios.
    pub cmp: Option<(String, Vec<ts_core::scenario_consists::ScenarioConsist>)>,
    /// Missing vehicle blueprints per scenario folder: `Some(groups)`, or `None` when its `Scenario.bin` could not be
    /// read. Filled in the background and by the edit page; reset with the route.
    pub missing_found: Arc<Mutex<HashMap<String, Option<Vec<MissingGroup>>>>>,
    scan_done: Arc<AtomicUsize>,
    scan_total: usize,
    pub(crate) scan_running: Arc<AtomicBool>,
    only_missing: bool,
    /// The selection was moved by key: scroll it into view.
    scroll_to_selected: bool,
    /// What the 📂 button of each scenario opens (loose folder or the `.ap` holding it), computed once per folder.
    open_paths: HashMap<String, Option<PathBuf>>,
    /// The window for saved swap rules (open for an explicit list of scenarios).
    pub rules: Option<crate::scenario_swap_rules::RulesDlg>,
    /// The open "Szenario klonen" dialog.
    clone_dlg: Option<CloneDlg>,
    /// Scenario to clone, picked in the right-click menu of the list or grid.
    pub(crate) clone_request: Option<String>,
    /// The "Raster" view of the list (see `scenario_grid_view`).
    pub grid: crate::scenario_grid_view::GridState,
}

/// State of the "Szenario klonen" dialog.
pub(crate) struct CloneDlg {
    /// Folder id of the scenario to clone.
    folder: String,
    /// The name typed so far.
    name: String,
    /// The name it was opened with (`<name> (Kopie)`); kept as is, every language gets the suffix as before.
    suggested: String,
    /// The name field still has to take the focus.
    focus: bool,
}

/// Draws the clone dialog. `Some(true)`: clone with the (checked) name; `Some(false)`: cancelled.
fn clone_dialog(ctx: &egui::Context, d: &mut CloneDlg, used: &[String]) -> Option<bool> {
    let mut out = None;
    let r = egui::Modal::new(egui::Id::unique("scenario_clone_dialog")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(RichText::new(tr("Szenario klonen")).size(16.0).strong());
        ui.label(RichText::new(tr("Der Name gilt für alle Sprachen, in denen das Szenario einen Namen hat.")).color(MUTED).size(12.5));
        ui.add_space(6.0);
        let field = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
        if d.focus {
            field.request_focus();
            d.focus = false;
        }
        let check = ts_core::tools::check_clone_name(&d.name, used);
        if let Err(p) = check {
            let why = match p {
                ts_core::tools::CloneNameProblem::Empty => tr("Bitte einen Namen eingeben."),
                ts_core::tools::CloneNameProblem::BadChar(c) => tf("Das Zeichen „{}“ ist im Namen nicht erlaubt.", &[&c]),
                ts_core::tools::CloneNameProblem::Taken => tr("Diesen Namen hat schon ein Szenario dieser Strecke."),
            };
            ui.label(RichText::new(why).color(WARN).size(12.5));
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(check.is_ok(), |ui| theme::primary_button(ui, &tr("Klonen"))).inner.clicked() {
                out = Some(true);
            }
            if ui.button(tr("Abbrechen")).clicked() {
                out = Some(false);
            }
        });
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if check.is_ok() {
                out = Some(true);
            } else {
                d.focus = true;
            }
        }
    });
    if out.is_none() && r.should_close() {
        out = Some(false);
    }
    out
}

impl App {
    pub(crate) fn route_dir(&self) -> PathBuf {
        PathBuf::from(self.railworks.trim()).join("Content").join("Routes").join(self.selected.clone().unwrap_or_default())
    }

    /// Writes a CSV into the output folder (file name `<route>_<name>.csv`).
    pub(crate) fn write_out_csv(&self, name: &str, header: &str, rows: &[String]) -> Result<String, String> {
        let dir = PathBuf::from(self.out_dir.trim());
        std::fs::create_dir_all(&dir).map_err(|e| tf("Export fehlgeschlagen: {}", &[&e]))?;
        let path = dir.join(format!("{}_{}.csv", self.selected.clone().unwrap_or_default(), name));
        write_csv(&path, header, rows).map_err(|e| tf("Export fehlgeschlagen: {}", &[&e]))?;
        Ok(tf("{} Zeilen geschrieben: {}", &[&rows.len(), &path.display()]))
    }

    /// Counts the missing vehicles of every listed scenario that has no count yet, one after the other on a thread
    /// (once the asset index, built when the route is selected, is there).
    pub(crate) fn scan_missing(&mut self, ui: &egui::Ui, st: &mut ScenUi) {
        if st.scan_running.load(Ordering::Relaxed) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
            return;
        }
        let Some(index) = self.index.clone() else { return };
        let todo: Vec<String> = match st.missing_found.lock() {
            Ok(m) => self.scenarios.iter().filter(|s| !m.contains_key(&s.folder)).map(|s| s.folder.clone()).collect(),
            Err(_) => return,
        };
        if todo.is_empty() {
            return;
        }
        st.scan_total = todo.len();
        st.scan_done.store(0, Ordering::Relaxed);
        st.scan_running.store(true, Ordering::Relaxed);
        let (found, done, running) = (st.missing_found.clone(), st.scan_done.clone(), st.scan_running.clone());
        let (route_dir, serz) = (self.route_dir(), PathBuf::from(self.railworks.trim()).join("serz64.exe"));
        thread::spawn(move || {
            let work = std::env::temp_dir().join("ts-tools-scenmissing");
            for f in todo {
                let groups = ts_core::swap_plan::scenario_missing_groups(&route_dir, &f, &serz, &work.join(&f), &index).ok();
                if let Ok(mut m) = found.lock() {
                    m.insert(f, groups);
                }
                done.fetch_add(1, Ordering::Relaxed);
            }
            running.store(false, Ordering::Relaxed);
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
    }

    /// The scenario tab: the list page or the edit page of one scenario.
    pub(crate) fn scenarios_tab(&mut self, ui: &mut egui::Ui) {
        if self.scenarios.is_empty() {
            self.scen = Default::default();
            ui.add_space(70.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("🗂").size(46.0).color(MUTED));
                ui.label(RichText::new(tr("Keine Szenarien")).size(20.0).strong());
                ui.label(RichText::new(tr("Diese Strecke hat keine Szenarien.")).color(MUTED));
            });
            return;
        }
        // an open scenario is drawn as the workspace in place of the route page (see `workspace_folder`)
        self.scen.page = Page::List;
        self.scenario_list(ui);
        if self.scen.rules.is_some() {
            let mut st = std::mem::take(&mut self.scen);
            self.rules_window(ui, &mut st);
            self.scen = st;
        }
    }

    /// The open scenario, when the workspace replaces the route page.
    pub(crate) fn workspace_folder(&self) -> Option<String> {
        match &self.scen.page {
            Page::Edit(f) if self.rtab == crate::route_view::RouteTab::Scenarios && self.scenarios.iter().any(|s| &s.folder == f) => Some(f.clone()),
            _ => None,
        }
    }

    fn scenario_list(&mut self, ui: &mut egui::Ui) {
        let mut st = std::mem::take(&mut self.scen);
        let route_dir = self.route_dir();
        let rw = PathBuf::from(self.railworks.trim());
        st.ticked.retain(|f| self.scenarios.iter().any(|s| &s.folder == f));
        if st.selected.as_ref().is_some_and(|f| !self.scenarios.iter().any(|s| &s.folder == f)) {
            st.selected = None;
        }
        if let Some(r) = poll_slot(ui, &mut st.items_pending) {
            st.msg = to_msg(r.as_ref().map(|rows| tf("{} Items aus {} Szenarien.", &[&rows.len(), &st.ticked.len()])).map_err(|e| tf("Items auflisten fehlgeschlagen: {}", &[&e])));
            st.items = r.ok();
        }

        self.scan_missing(ui, &mut st);
        let counts: HashMap<String, Option<usize>> = st.missing_found.lock().map(|m| m.iter().map(|(f, g)| (f.clone(), g.as_ref().map(|g| missing_totals(g).0))).collect()).unwrap_or_default();
        let missing_of = |f: &str| counts.get(f).copied();
        let filter = st.filter.to_lowercase();
        let shown: Vec<ts_core::tools::ScenarioEntry> = self
            .scenarios
            .iter()
            .filter(|s| filter.is_empty() || s.name.to_lowercase().contains(&filter) || s.folder.to_lowercase().contains(&filter))
            .filter(|s| !st.only_missing || missing_of(&s.folder).flatten().is_some_and(|n| n > 0))
            .cloned()
            .collect();
        // sorted again only when the count is not running (rows must not jump meanwhile), or when the user changes
        // the sort or the filter
        let scanning = st.scan_running.load(Ordering::Relaxed) || self.index.is_none();
        let key = (st.sort, filter.clone(), st.only_missing, counts.len(), self.scenarios.len());
        let user_change = st.order_key.as_ref().is_none_or(|k| (k.0, &k.1, k.2) != (key.0, &key.1, key.2));
        if (!scanning || user_change) && st.order_key.as_ref() != Some(&key) {
            st.order = sorted_folders(&shown, st.sort, missing_of);
            st.order_key = Some(key);
        }
        let list: Vec<ts_core::tools::ScenarioEntry> = stable_order(&shown, &st.order).into_iter().map(|i| shown[i].clone()).collect();
        let ticked: Vec<String> = st.ticked.iter().cloned().collect();
        let n = ticked.len();
        let mut open: Option<String> = None;
        let mut do_clone: Option<String> = None;
        let mut do_standard = false;
        let mut do_items = false;
        // taken before the filter field is drawn: Enter in that field must not open a scenario
        let keys_free = !ui.ctx().egui_wants_keyboard_input() && st.clone_dlg.is_none();

        // toolbar
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text(tr("🔍  Szenario suchen …")).desired_width(220.0).margin(Margin::symmetric(10, 8)));
            ui.add_space(8.0);
            let sel = st.selected.clone();
            ui.add_enabled_ui(sel.is_some(), |ui| {
                if theme::primary_button(ui, &tr("✏ Bearbeiten")).on_hover_text(tr("Öffnet das gewählte Szenario (auch per Doppelklick).")).clicked() {
                    open = sel.clone();
                }
                if ui.button(tr("Klonen …")).on_hover_text(tr("Legt in dieser Strecke eine Kopie des gewählten Szenarios mit neuem Namen und neuer ID an (neuer Ordner, ohne Spielstand). RailWorks zeigt sie eventuell erst nach einem Neustart.")).clicked() {
                    do_clone = sel.clone();
                }
            });
            ui.add_enabled_ui(n > 0, |ui| {
                ui.menu_button(tf("Mehrfachaktionen ({}) ▾", &[&n]), |ui| {
                    if ui.button(tr("Zum Standard machen")).on_hover_text(tr("Klasse der angekreuzten Szenarien auf Standard setzen (.bak wird angelegt).")).clicked() {
                        do_standard = true;
                        ui.close();
                    }
                    if ui.button(tr("Fahrzeuge nach Tauschregeln tauschen …")).on_hover_text(tr("Gespeicherte Regeln „alt → neu“ auf die angekreuzten Szenarien anwenden: erst Vorschau je Szenario, dann nach Bestätigung schreiben (je Szenario eine .bak).")).clicked() {
                        st.rules = Some(crate::scenario_swap_rules::RulesDlg::new(ticked.clone()));
                        ui.close();
                    }
                    if ui.button(tr("Verwendete Objekte auflisten")).on_hover_text(tr("Alle von den Szenarien benutzten Blueprints (Provider/Product/BlueprintID), nicht nur fehlende")).clicked() {
                        do_items = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new(tr("Löschen …")).color(BAD)).clicked() {
                        st.confirm_delete = Some(ticked.clone());
                        ui.close();
                    }
                });
            });
            crate::scenario_grid_view::view_toggle(ui, &mut st);
            if st.items_pending.is_some() {
                ui.spinner();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut st.only_missing, tr("Nur Szenarien mit fehlenden Fahrzeugen"));
            if st.scan_running.load(Ordering::Relaxed) {
                ui.spinner();
                ui.label(RichText::new(tf("Fehlende Fahrzeuge werden geprüft: {} von {} Szenarien …", &[&st.scan_done.load(Ordering::Relaxed), &st.scan_total])).color(MUTED).size(12.0));
            } else if self.index.is_none() {
                ui.label(RichText::new(tr("Fehlende Fahrzeuge werden geprüft, sobald der Asset-Index fertig ist …")).color(MUTED).size(12.0));
            } else {
                let with: usize = counts.values().filter(|c| c.is_some_and(|n| n > 0)).count();
                if with > 0 {
                    ui.label(RichText::new(tf("⚠ {} Szenarien mit fehlenden Fahrzeugen", &[&with])).color(BAD).size(12.5));
                }
            }
        });
        ui.label(RichText::new(tr("Zeile anklicken zum Auswählen, Doppelklick oder Enter öffnet das Szenario. Kästchen ankreuzen für Mehrfachaktionen.")).color(MUTED).size(12.0));

        // what the 📂 buttons open; the .ap files are read once for all folders not known yet
        let unknown: Vec<String> = list.iter().filter(|s| !st.open_paths.contains_key(&s.folder)).map(|s| s.folder.clone()).collect();
        if !unknown.is_empty() {
            let found = ts_core::open_path::scenario_open_paths(&route_dir, &unknown);
            for f in unknown {
                let p = found.get(&f).cloned();
                st.open_paths.insert(f, p);
            }
        }

        // keys while no text field has the focus: ↑/↓ move the selection, Enter opens it
        if keys_free && !list.is_empty() && !st.grid.on {
            let at = st.selected.as_ref().and_then(|f| list.iter().position(|s| &s.folder == f));
            let (up, down, enter) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)));
            let next = match (at, up, down) {
                (None, true, _) | (None, _, true) => Some(0),
                (Some(i), true, _) => Some(i.saturating_sub(1)),
                (Some(i), _, true) => Some((i + 1).min(list.len() - 1)),
                _ => None,
            };
            if let Some(i) = next {
                st.selected = Some(list[i].folder.clone());
                st.scroll_to_selected = true;
            }
            // only a row that is shown (the filter may hide the selected one)
            if enter {
                open = at.map(|i| list[i].folder.clone());
            }
        }

        // above the table: below a long list a failure would be out of sight
        msg_bar(ui, &mut st.msg);

        // table: the whole row is the click target (click = select, double click or Enter = open)
        if st.grid.on {
            if let Some(f) = self.grid_card(ui, &mut st, &list) {
                open = Some(f);
            }
        } else {
        theme::card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let gap = 14.0;
            let (w_box, w_class, w_miss) = (26.0, 110.0, 56.0);
            let w_name = (ui.available_width() - 12.0 - w_box - w_class - w_miss - 3.0 * gap).max(140.0);
            let head = |ui: &mut egui::Ui, t: &str| {
                ui.label(RichText::new(tr(t)).color(MUTED).size(12.0));
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.add_space(6.0);
                row_cell(ui, w_box, |ui| {
                    let all = !list.is_empty() && list.iter().all(|s| st.ticked.contains(&s.folder));
                    let mut all_box = all;
                    if ui.checkbox(&mut all_box, "").on_hover_text(tr("Alle / keine ankreuzen")).changed() {
                        for s in &list {
                            if all_box {
                                st.ticked.insert(s.folder.clone());
                            } else {
                                st.ticked.remove(&s.folder);
                            }
                        }
                    }
                });
                row_cell(ui, w_name, |ui| {
                    let arrow = match st.sort {
                        ListSort::NameAsc => " ▲",
                        ListSort::NameDesc => " ▼",
                        ListSort::MissingDesc => "",
                    };
                    if ui.add(egui::Button::new(RichText::new(format!("{}{arrow}", tr("Name"))).color(MUTED).size(12.5)).frame(false)).on_hover_text(tr("Nach Name sortieren")).clicked() {
                        st.sort = if st.sort == ListSort::NameAsc { ListSort::NameDesc } else { ListSort::NameAsc };
                    }
                });
                row_cell(ui, w_class, |ui| head(ui, "Klasse"));
                row_cell(ui, w_miss, |ui| {
                    let arrow = if st.sort == ListSort::MissingDesc { " ▼" } else { "" };
                    let b = ui.add(egui::Button::new(RichText::new(format!("{}{arrow}", tr("Fehlt"))).color(MUTED).size(12.5)).frame(false));
                    if b.on_hover_text(tr("Fahrzeuge, deren Blueprint unter Assets weder lose noch in einer .ap-Datei installiert ist. ? = Scenario.bin nicht lesbar, … = wird noch geprüft. Klick: meiste zuerst (umsortiert wird erst, wenn die Prüfung fertig ist).")).clicked() {
                        st.sort = ListSort::MissingDesc;
                    }
                });
            });
            let line = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover()).0;
            ui.painter().rect_filled(line, 0.0, HAIRLINE);
            for sc in &list {
                let selected = st.selected.as_deref() == Some(sc.folder.as_str());
                let open_path = st.open_paths.get(&sc.folder).cloned().flatten();
                let r = theme::table_row(ui, ui.scope_id().with(("scen_row", &sc.folder)), 28.0, selected, |ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    row_cell(ui, w_box, |ui| {
                        let mut on = st.ticked.contains(&sc.folder);
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                st.ticked.insert(sc.folder.clone());
                            } else {
                                st.ticked.remove(&sc.folder);
                            }
                        }
                    });
                    row_cell(ui, w_name, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let warn_w = if sc.problems.is_empty() { 0.0 } else { 18.0 };
                        ui.allocate_ui(egui::vec2((w_name - 26.0 - warn_w).max(20.0), 24.0), |ui| {
                            ui.add(egui::Label::new(RichText::new(&sc.name).strong()).truncate()).on_hover_text(format!("{}: {}", tr("Ordner-ID"), sc.folder));
                        });
                        if !sc.problems.is_empty() {
                            ui.label(RichText::new("⚠").color(WARN)).on_hover_text(sc.problems.join("\n"));
                        }
                        theme::folder_button(ui, open_path.as_deref(), &tr("Szenario-Ordner öffnen (oder die .ap-Datei, in der das Szenario liegt)"));
                    });
                    row_cell(ui, w_class, |ui| {
                        ui.label(class_label(&sc.class));
                    });
                    row_cell(ui, w_miss, |ui| match missing_of(&sc.folder) {
                        Some(Some(0)) => {
                            ui.label(RichText::new("—").color(MUTED));
                        }
                        Some(Some(n)) => {
                            ui.label(RichText::new(format!("⚠ {n}")).color(BAD).strong()).on_hover_text(tf("{} Fahrzeuge fehlen", &[&n]));
                        }
                        Some(None) => {
                            ui.label(RichText::new("?").color(MUTED)).on_hover_text(tr("Scenario.bin nicht lesbar"));
                        }
                        None => {
                            ui.label(RichText::new("…").color(MUTED));
                        }
                    });
                });
                if r.clicked() || r.secondary_clicked() {
                    st.selected = Some(sc.folder.clone());
                }
                r.context_menu(|ui| crate::scenario_grid_view::row_menu(ui, &mut st, &route_dir, &sc.folder));
                if selected && std::mem::take(&mut st.scroll_to_selected) {
                    r.scroll_to_me(None);
                }
                if r.double_clicked() {
                    open = Some(sc.folder.clone());
                }
            }
            if list.is_empty() {
                ui.label(RichText::new(tr("Kein Szenario passt zur Suche.")).color(MUTED));
            }
        });
        }
        self.empty_scenarios_dialog(ui, &mut st);

        // used items of the ticked scenarios, in a window
        if let Some(rows) = &st.items {
            let mut keep = true;
            let mut csv = false;
            egui::Window::new(tf("Verwendete Objekte · {}", &[&rows.len()])).id(egui::Id::unique("scen_items_win")).open(&mut keep).default_size([760.0, 440.0]).show(ui.ctx(), |ui| {
                if ui.button(tr("Als CSV speichern")).clicked() {
                    csv = true;
                }
                items_table(ui, "scen_items_list", rows);
            });
            if csv {
                st.msg = to_msg(self.write_out_csv("scenario_items", si::CSV_HEADER, &si::csv_rows(rows)));
            }
            if !keep || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                st.items = None;
            }
        }

        if let Some(targets) = st.confirm_delete.clone() {
            let n = targets.len();
            let names: Vec<String> = self.scenarios.iter().filter(|s| targets.contains(&s.folder)).map(|s| s.name.clone()).collect();
            match dialog(ui.ctx(), &tf("{} Szenarien löschen?", &[&n]), &tr("Die Ordner werden endgültig gelöscht. Nur lose Szenarien können gelöscht werden."), &tr("Löschen"), true, |ui| {
                egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                    for nm in &names {
                        ui.label(format!("• {nm}"));
                    }
                });
            }) {
                Some(true) => {
                    st.confirm_delete = None;
                    let res = sf::delete_scenarios(&route_dir, &targets);
                    let ok = res.iter().filter(|(_, r)| r.is_ok()).count();
                    let errs: Vec<String> = res.iter().filter_map(|(f, r)| r.as_ref().err().map(|e| format!("{f}: {e}"))).collect();
                    st.msg = Some((tf("{} von {} Szenarien gelöscht. {}", &[&ok, &n, &errs.join(" · ")]), errs.is_empty()));
                    for (f, r) in &res {
                        if r.is_ok() {
                            st.ticked.remove(f);
                        }
                    }
                    self.scenarios = list_scenarios(&route_dir, &self.language);
                }
                Some(false) => st.confirm_delete = None,
                None => {}
            }
        }
        if do_standard {
            let res = sf::make_standard_many(&route_dir, &ticked);
            let ok = res.iter().filter(|(_, r)| r.is_ok()).count();
            let errs: Vec<String> = res.iter().filter_map(|(f, r)| r.as_ref().err().map(|e| format!("{f}: {e}"))).collect();
            st.msg = Some((tf("{} von {} Szenarien auf Standard gesetzt (.bak angelegt). {}", &[&ok, &n, &errs.join(" · ")]), errs.is_empty()));
            self.scenarios = list_scenarios(&route_dir, &self.language);
        }
        if do_items {
            let (rd, fl, serz, index) = (route_dir.clone(), ticked.clone(), rw.join("serz64.exe"), self.index.clone());
            st.items = None;
            st.msg = None;
            st.items_pending = Some(spawn_slot(move || si::items_used(&rd, &fl, &serz, &std::env::temp_dir().join("ts-tools-scen-items"), index.as_deref()).map_err(|e| e.to_string())));
        }
        if let Some(f) = do_clone.or_else(|| st.clone_request.take()) {
            let base = self.scenarios.iter().find(|s| s.folder == f).map(|s| s.name.clone()).unwrap_or_else(|| f.clone());
            let suggested = format!("{base}{}", ts_core::tools::CLONE_NAME_SUFFIX);
            st.clone_dlg = Some(CloneDlg { folder: f, name: suggested.clone(), suggested, focus: true });
        }
        if let Some(d) = st.clone_dlg.as_mut() {
            let used: Vec<String> = self.scenarios.iter().map(|s| s.name.clone()).collect();
            match clone_dialog(ui.ctx(), d, &used) {
                Some(true) => {
                    let name = d.name.trim().to_string();
                    let name = (name != d.suggested.trim()).then_some(name);
                    st.msg = to_msg(clone_scenario(&route_dir, &d.folder, name.as_deref()).map(|(id, n)| tf("Szenario geklont: {} Dateien → {} (RailWorks ggf. neu starten)", &[&n, &id])).map_err(|e| tf("Klonen fehlgeschlagen: {}", &[&e])));
                    st.clone_dlg = None;
                    self.scenarios = list_scenarios(&route_dir, &self.language);
                }
                Some(false) => st.clone_dlg = None,
                None => {}
            }
        }
        if let Some(f) = open {
            st.page = Page::Edit(f.clone());
            // the workspace opens on "Fahrzeuge", view "Alle fehlenden" with the first row selected
            st.ed = EditState::default();
            st.selected = Some(f);
            st.msg = None;
        }
        self.scen = st;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_wraps_and_fits_its_bar() {
        let ctx = egui::Context::default();
        let text = "Szenario gespeichert (Sicherung angelegt). ".repeat(8);
        let (mut heights, mut asked) = (Vec::new(), Vec::new());
        for width in [500.0_f32, 2000.0] {
            // twice: the first frame only measures
            for _ in 0..2 {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, 400.0));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                    let mut msg = Some((text.clone(), true));
                    asked.push(msg_bar_height(&child, &text, width, Some("Rückgängig")));
                    msg_bar_with(&mut child, &mut msg, Some("Rückgängig"));
                    heights.push(child.min_rect().height());
                    assert!(child.min_rect().width() <= width + 0.5, "{:?} in {width}", child.min_rect());
                });
                out.textures_delta.clear();
            }
        }
        assert!(heights[1] > 1.5 * heights[3], "wrapped when narrow: {heights:?}");
        assert!(heights.iter().zip(&asked).all(|(h, a)| *h <= a + 0.5), "{heights:?} {asked:?}");
        // a report without end takes a third of the window at most
        let long = text.repeat(40);
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                msg_bar_with(&mut child, &mut Some((long.clone(), false)), None);
                let (got, asked) = (child.min_rect().height(), msg_bar_height(&child, &long, 800.0, None));
                assert!(asked <= 221.0 && got <= asked + 0.5, "{got} {asked}");
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn a_short_message_is_level_with_its_button() {
        let ctx = egui::Context::default();
        let mut centres = Vec::new();
        // twice: the first frame only measures
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(900.0, 400.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                msg_bar_with(&mut child, &mut Some(("Gespeichert".into(), true)), Some("Rückgängig"));
            });
            centres = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::epaint::Shape::Text(t) if t.galley.text() != "✕" => Some((t.galley.text().to_string(), t.pos.y + t.galley.rect.center().y)),
                    _ => None,
                })
                .collect();
            out.textures_delta.clear();
        }
        let at = |text: &str| centres.iter().find(|c| c.0 == text).unwrap_or_else(|| panic!("{text} not drawn: {centres:?}")).1;
        assert!((at("Gespeichert") - at("↶ Rückgängig")).abs() < 1.5, "{centres:?}");
    }

    fn entry(folder: &str, name: &str) -> ts_core::tools::ScenarioEntry {
        ts_core::tools::ScenarioEntry { route: "r".into(), folder: folder.into(), name: name.into(), class: String::new(), problems: Vec::new() }
    }

    #[test]
    fn missing_first_and_rows_stay_while_counting() {
        let list = vec![entry("a", "Alpha"), entry("b", "beta"), entry("c", "Gamma"), entry("d", "Delta"), entry("e", "Epsilon")];
        let counts: HashMap<&str, Option<usize>> = [("a", Some(0)), ("b", Some(3)), ("c", None), ("d", Some(3))].into_iter().collect();
        let missing = |f: &str| counts.get(f).copied();
        // most missing first (equal counts by name), then unreadable, then not counted yet
        assert_eq!(sorted_folders(&list, ListSort::MissingDesc, missing), vec!["b", "d", "a", "c", "e"]);
        assert_eq!(sorted_folders(&list, ListSort::NameAsc, missing), vec!["a", "b", "d", "e", "c"]);
        assert_eq!(sorted_folders(&list, ListSort::NameDesc, missing), vec!["c", "e", "d", "b", "a"]);
        // while counting the frozen order stays; rows it does not know (new or filtered in) go to the bottom
        let frozen = vec!["d".to_string(), "a".to_string()];
        let order: Vec<&str> = stable_order(&list, &frozen).into_iter().map(|i| list[i].folder.as_str()).collect();
        assert_eq!(order, vec!["d", "a", "b", "c", "e"]);
        assert_eq!(stable_order(&list, &[]), vec![0, 1, 2, 3, 4]);
    }
}
