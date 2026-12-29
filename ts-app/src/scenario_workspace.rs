//! The scenario workspace: one open scenario as a page of its own. A header bar (back to the route's scenario list,
//! the scenario, its class, the tabs "Fahrzeuge" and "Eigenschaften"); on "Fahrzeuge" the list of all trains stays
//! open on the left ("Alle fehlenden" first, then the trains with missing vehicles, most first, then the complete
//! ones). On the right the chosen train as a strip of vehicle tiles in their order and under it one list of
//! replacements for the selected tiles ([`crate::scenario_replace`]). A click on a replacement marks it
//! (`scenario_pending`); "Speichern (n)" appears in the head once anything is marked. The result of the last write
//! stays in the message bar at the bottom.
//!
//! Long trains fold equal neighbours into one tile "×n" (double click unfolds it); the tiles wrap into rows.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_editor_consists::{blueprint_stem, consist_title, Train};
use crate::scenario_editor_view::{Dialog, Section};
use crate::scenario_list_view::{msg_bar_height, msg_bar_with, Page, ScenUi};
use crate::scenario_pending::{orders_warning, save_controls, Leave, PendingUi};
use crate::theme::{self, *};
use crate::vehicle_tiles::{group_runs, should_group, tiles_per_row, Tile, TileSub};
use eframe::egui::{pos2, vec2, Align, Key, KeyboardShortcut, Layout, Modifiers, Rect, Sense, UiBuilder};
use std::collections::{BTreeSet, HashMap, HashSet};
use ts_core::assets::normalize;
use ts_core::scenario_consists::{ScenarioConsist, VehicleKind};
use ts_core::scenario_marks::TrainOp;
use ts_core::swap_plan::{MissingWant, PendingSwaps};
use ts_core::vehicle_cache::{self as vc, ClassSource, VehicleCache, VehicleClass, Want};
use ts_core::vehicle_swap::{self as vs, MissingReason, Scope, Target};

pub(crate) const GAP: f32 = 8.0;
const PAD: f32 = 12.0;
const HEADER: f32 = 40.0;
const FOOTER: f32 = 44.0;
/// Rows of the train list.
const TRAIN_ROW: f32 = 40.0;
/// Width of the train list (narrow windows: [`LIST_NARROW`]).
const LIST_W: f32 = 288.0;
const LIST_NARROW: f32 = 240.0;
/// Titles of complete trains: a little quieter than those with missing vehicles.
const QUIET_TEXT: egui::Color32 = egui::Color32::from_rgb(188, 195, 209);

// ---------------------------------------------------------------------------------------------------------------------
// Pure helpers





/// "5" for one vehicle, "5–10" for a run.
pub(crate) fn span_label(first: usize, last: usize) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}–{last}")
    }
}

/// The order of the train list from (train number, missing vehicles): first the trains with missing vehicles, most
/// first (then by number), then the complete ones by number.
pub(crate) fn train_order(trains: &[(usize, usize)]) -> (Vec<usize>, Vec<usize>) {
    let mut missing: Vec<(usize, usize)> = trains.iter().copied().filter(|(_, n)| *n > 0).collect();
    missing.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut complete: Vec<usize> = trains.iter().filter(|(_, n)| *n == 0).map(|(i, _)| *i).collect();
    complete.sort_unstable();
    (missing.into_iter().map(|(i, _)| i).collect(), complete)
}

/// The name a vehicle is shown with: its display name from the cache when there is one, else the blueprint's file name
/// without `.xml`. The full path belongs in the tooltip only.
pub(crate) fn readable_name(display: Option<&str>, bp: &BlueprintRef) -> String {
    match display.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n.to_string(),
        None => blueprint_stem(bp).to_string(),
    }
}

/// The short class word on a tile ("E-Lok", "Wagen" …); unknown classes fall back on the kind of the entity.
pub(crate) fn class_word(class: VehicleClass, kind: VehicleKind) -> String {
    tr(match class {
        VehicleClass::ElectricLoco => "E-Lok",
        VehicleClass::DieselLoco => "Diesellok",
        VehicleClass::SteamLoco => "Dampflok",
        VehicleClass::Emu | VehicleClass::Dmu => "Triebzug",
        VehicleClass::PassengerCoach => "Wagen",
        VehicleClass::FreightWagon => "Güterwagen",
        VehicleClass::Tender => "Tender",
        VehicleClass::Other | VehicleClass::Unknown => match kind {
            VehicleKind::Engine => "Lok",
            VehicleKind::Wagon => "Wagen",
            VehicleKind::Tender => "Tender",
            VehicleKind::Unknown => "Fahrzeug",
        },
    })
}

/// "1 Fahrzeug" / "n Fahrzeuge".
pub(crate) fn vehicles_text(n: usize) -> String {
    if n == 1 {
        tr("1 Fahrzeug")
    } else {
        tf("{} Fahrzeuge", &[&n])
    }
}

/// "1 fehlt" / "n fehlen".
pub(crate) fn missing_text(n: usize) -> String {
    if n == 1 {
        tr("1 fehlt")
    } else {
        tf("{} fehlen", &[&n])
    }
}

/// A click on a tile that stands for the vehicles `span` (positions, in train order `order`): alone it selects just
/// them, Ctrl adds or removes them, Shift selects the range from the last clicked tile to the far end of this one.
pub(crate) fn select_span(sel: &mut BTreeSet<usize>, anchor: &mut Option<usize>, order: &[usize], span: &[usize], mods: Modifiers) {
    let Some(&first) = span.first() else { return };
    let at = |p: usize| order.iter().position(|x| *x == p);
    if mods.shift {
        if let (Some(a), Some(s), Some(e)) = (anchor.and_then(at), at(first), span.last().and_then(|p| at(*p))) {
            if !mods.command {
                sel.clear();
            }
            let (lo, hi) = if e >= a { (a.min(s), e) } else { (s, a) };
            sel.extend(order[lo..=hi].iter().copied());
            return;
        }
    }
    if mods.command {
        if span.iter().all(|p| sel.contains(p)) {
            for p in span {
                sel.remove(p);
            }
        } else {
            sel.extend(span.iter().copied());
        }
    } else {
        sel.clear();
        sel.extend(span.iter().copied());
    }
    *anchor = Some(first);
}

/// Moves `cur` by `delta` (+1 down, −1 up) over the entries where `can[i]` holds; without `cur` it starts at the
/// first (down) or last (up) of them; it stops at both ends. `None` when there is nothing to choose.
pub(crate) fn step_index(can: &[bool], cur: Option<usize>, delta: i32) -> Option<usize> {
    let picks: Vec<usize> = (0..can.len()).filter(|i| can[*i]).collect();
    let (first, last) = (*picks.first()?, *picks.last()?);
    let Some(c) = cur.filter(|c| *c < can.len()) else {
        return Some(if delta < 0 { last } else { first });
    };
    let at = match picks.binary_search(&c) {
        Ok(p) => p as i64 + delta as i64,
        // `c` itself cannot be chosen: the next one down is `picks[p]`, the next one up `picks[p - 1]`
        Err(p) if delta > 0 => p as i64 + delta as i64 - 1,
        Err(p) => p as i64 + delta as i64,
    };
    Some(picks[at.clamp(0, picks.len() as i64 - 1) as usize])
}

/// The scroll offset that shows the row at `top` (`h` high) in a view of `view_h` scrolled to `offset`.
pub(crate) fn scroll_into_view(offset: f32, view_h: f32, top: f32, h: f32) -> f32 {
    if top < offset {
        top
    } else if top + h > offset + view_h {
        (top + h - view_h).max(0.0)
    } else {
        offset
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// State

/// The list keys of one frame, read in `ws_keys` before anything is drawn.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct NavKeys {
    /// Up/Down while no text field has the focus: the train list.
    pub train_step: i32,
    /// Up/Down in the search field of the replacements: the highlighted candidate.
    pub cand_step: i32,
    /// Enter in the search field while a candidate is highlighted.
    pub enter: bool,
    /// Strg+F: focus the search field.
    pub find: bool,
}

/// Which vehicles a click on a replacement changes ("Gilt für").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WsScope {
    Selection,
    /// The default for one selected vehicle: every vehicle of the train with its blueprint.
    #[default]
    Train,
    Scenario,
}

/// What the replacement list offers a replacement for.
#[derive(Clone)]
pub(crate) struct ReplTarget {
    /// Normalised path of the replaced blueprint.
    pub key: String,
    pub old: BlueprintRef,
    pub kind: VehicleKind,
    /// Readable name of the replaced vehicle.
    pub name: String,
    /// All selected vehicles have this blueprint.
    pub same: bool,
    pub missing: bool,
    /// How many vehicles are selected.
    pub selected: usize,
    /// Not a replacement: the chosen vehicle is inserted behind the one at this position.
    pub insert: Option<usize>,
    /// The replaced vehicle is one still to be inserted: its place behind the target's vehicle.
    pub new_at: Option<usize>,
    /// The vehicles each scope changes (in the view of all missing ones only "Scenario").
    pub scopes: Vec<(WsScope, Vec<Target>)>,
}

impl ReplTarget {
    pub fn targets(&self, scope: WsScope) -> &[Target] {
        self.scopes.iter().find(|(s, _)| *s == scope).or(self.scopes.first()).map(|(_, t)| t.as_slice()).unwrap_or_default()
    }

    /// The scope in force: `chosen` when this target offers it for this selection.
    pub fn scope(&self, chosen: &Option<(BTreeSet<usize>, WsScope)>, selected: &BTreeSet<usize>) -> WsScope {
        let offered = |w: WsScope| self.scopes.iter().any(|(s, _)| *s == w);
        // a choice holds as long as the selection it was made for; several selected vehicles mean just those
        let default = if self.selected > 1 { WsScope::Selection } else { WsScope::Train };
        match chosen {
            Some((of, w)) if of == selected && offered(*w) => *w,
            _ if offered(default) => default,
            _ => self.scopes.first().map(|(s, _)| *s).unwrap_or_default(),
        }
    }
}

/// What "Vorschläge vormerken" depends on: generation of the offered cache, history generation, recent count, generation of the
/// marks, missing vehicles.
type SuggestKey = (u64, u64, usize, u64, usize);

/// State of the tab "Fahrzeuge"; reset whenever a scenario is opened.
#[derive(Default)]
pub(crate) struct WsState {
    /// Selected missing blueprint (normalised path) in the view "Alle fehlenden"; `None` = the first one.
    missing_sel: Option<String>,
    /// The "Gilt für" the user picked, with the selection it was picked for.
    pub scope: Option<(BTreeSet<usize>, WsScope)>,
    /// The head's "Speichern rückgängig" was clicked.
    undo_wanted: bool,
    /// The train new vehicles are picked for; they go behind the last selected vehicle, else at its end.
    insert: Option<usize>,
    /// The selected vehicle that is still to be inserted: (train, anchor position, place in its list).
    new_sel: Option<(usize, usize, usize)>,
    /// Vehicles of folded runs shown one by one: (train, position). All of the run, so that its parts stay open when a
    /// mark splits it.
    unfolded: HashSet<(usize, usize)>,
    /// What to suggest per replaced blueprint, for the cache generation `wants_gen`.
    wants: HashMap<String, (Want, ClassSource)>,
    wants_gen: u64,
    pub lib: crate::scenario_replace::Library,
    /// The marked swaps, the running save and the leave requests.
    pub pend: PendingUi,
    /// The count of "Vorschläge vormerken" and what it was computed for.
    suggest_n: Option<(SuggestKey, usize)>,
    /// The list keys of this frame.
    pub keys: NavKeys,
    /// Train sets: the frames in the tiles and the window "Durch Verband ersetzen".
    pub sets: crate::scenario_sets_view::SetsUi,
}

impl WsState {
    /// Ends picking a vehicle to insert and forgets the selected new one.
    pub(crate) fn clear_insert(&mut self) {
        self.insert = None;
        self.new_sel = None;
    }
}

/// Missing vehicles (normalised blueprint in `missing`) of `consists` without a mark.
fn open_missing<'a>(consists: impl IntoIterator<Item = &'a ScenarioConsist>, missing: &HashSet<String>, pending: &PendingSwaps) -> usize {
    consists.into_iter().map(|c| c.vehicles.iter().filter(|v| missing.contains(&normalize(&v.blueprint.path())) && !pending.is_resolved(c.index, v.pos)).count()).sum()
}

/// What is marked about train `c` (as it will be), for its row in the list: a few words or nothing.
fn train_note(m: &ts_core::scenario_marks::ScenarioMarks, file: &[ScenarioConsist], c: &ScenarioConsist) -> String {
    match m.gone.get(&c.index) {
        Some(false) => return tr("wird gelöscht"),
        Some(true) => return tr("leer, wird gelöscht"),
        None => {}
    }
    let mut out = Vec::new();
    if m.replacement(c.index).is_some() {
        out.push(tr("wird ersetzt"));
    } else if m.targets_consist(c.index) {
        out.push(tr("geändert"));
    }
    let start = |c: &ScenarioConsist| c.service.as_ref().map(|s| s.start_secs);
    if let (Some(new), old) = (start(c), file.iter().find(|x| x.index == c.index).and_then(start)) {
        if old != Some(new) {
            out.push(tf("Start {}", &[&ts_core::scenario_consists::hhmm(new)]));
        }
    }
    out.join(", ")
}

/// Those of `targets` that carry a repaint.
pub(crate) fn repainted(extras: &ts_core::scenario_details::ScenarioExtras, targets: &[Target]) -> BTreeSet<(usize, usize)> {
    targets.iter().map(|t| (t.consist, t.pos)).filter(|k| reskin_of(extras, *k).is_some()).collect()
}

/// The repaint vehicle (consist, position) carries in the file.
fn reskin_of(extras: &ts_core::scenario_details::ScenarioExtras, key: (usize, usize)) -> Option<&BlueprintRef> {
    extras.vehicles.get(&key).and_then(|d| d.reskin.as_ref()).filter(|r| !r.id.is_empty())
}

/// Whether a new vehicle can be a driven one, as far as its class tells before it is written.
/// The vehicles of `blueprint` a replacement in the whole scenario changes: not those of replaced or deleted trains and
/// not the deleted ones (unless all are deleted: then the replacement brings them back).
fn replaceable(consists: &[ScenarioConsist], blueprint: &BlueprintRef, pending: &PendingSwaps) -> Vec<Target> {
    let mut all = vs::targets_using(consists, blueprint);
    all.retain(|t| !pending.scenario().locked(t.consist));
    if all.iter().any(|t| !pending.is_deleted(t.consist, t.pos)) {
        all.retain(|t| !pending.is_deleted(t.consist, t.pos));
    }
    all
}

/// The kind of a vehicle that is to come in, where the vehicle data know it.
pub(crate) fn known_kind(cache: &vc::VehicleCache, bp: &BlueprintRef) -> Option<VehicleKind> {
    let found = cache.find(bp);
    // what the blueprint itself says goes before what its class suggests
    if let Some(v) = found.filter(|v| v.kind != VehicleKind::Unknown) {
        return Some(v.kind);
    }
    match found.map(|x| x.class).unwrap_or_else(|| vc::guess_class(bp)) {
        VehicleClass::FreightWagon | VehicleClass::PassengerCoach => Some(VehicleKind::Wagon),
        VehicleClass::Tender => Some(VehicleKind::Tender),
        VehicleClass::Unknown => None,
        _ => Some(VehicleKind::Engine),
    }
}

fn may_drive(cache: &vc::VehicleCache, bp: &BlueprintRef) -> bool {
    let class = cache.find(bp).map(|x| x.class).unwrap_or_else(|| vc::guess_class(bp));
    !matches!(class, VehicleClass::FreightWagon | VehicleClass::PassengerCoach | VehicleClass::Tender)
}

/// The marks of a vehicle that keep it in its place, in a few words. `file` = turned as it stands in the file now:
/// the note says how it will stand, not what is done to it.
fn edit_note(e: &ts_core::swap_plan::Edit, file: bool) -> String {
    let mut out = Vec::new();
    if e.drive {
        out.push(tr("gefahrene Lok"));
    }
    if e.flip {
        out.push(if e.flipped_after(file) { tr("gedreht") } else { tr("nicht mehr gedreht") });
    }
    if let Some(n) = &e.number {
        out.push(tf("Nr. {}", &[n]));
    }
    match e.loaded {
        Some(true) => out.push(tr("beladen")),
        Some(false) => out.push(tr("entladen")),
        None => {}
    }
    if e.copies > 0 {
        out.push(tf("+{} Kopie", &[&e.copies]));
    }
    if !e.add.is_empty() {
        out.push(tf("+{} neu", &[&e.add.len()]));
    }
    out.join(", ")
}

/// What a click asks for once everything is drawn.
pub(crate) enum Act {
    Train(Train),
    Assign(Vec<Target>, BlueprintRef),
    /// Insert the vehicle behind the one of the target.
    Insert(Target, BlueprintRef),
    InsertDone,
    /// Take back one vehicle to be inserted: (consist, position of its anchor, place in the list).
    InsertRemove(usize, usize, usize),
    /// The player is to drive an inserted vehicle: the same three.
    InsertDrive(usize, usize, usize),
    InsertFlip(usize, usize, usize),
    /// Another vehicle instead of an inserted one.
    InsertChange(usize, usize, usize, BlueprintRef),
    /// Remove the marks of these vehicles (consist, position).
    Unassign(Vec<(usize, usize)>),
    /// Mark these vehicles (consist, position, blueprint) for deletion.
    Delete(Vec<(usize, usize, BlueprintRef)>),
    /// Take back every mark of this train.
    Forget(usize),
    Open(String),
}

/// A quiet text button (no frame, MUTED text, 12.5).
pub(crate) fn quiet(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(MUTED).size(12.5)).frame(false))
}

/// The text of why a blueprint is not installed.
pub(crate) fn missing_reason_text(bp: &BlueprintRef, index: &AssetIndex) -> String {
    match vs::missing_reason(bp, index) {
        MissingReason::Provider => tf("Nicht installiert: Anbieter {} fehlt", &[&bp.provider]),
        MissingReason::Product => tf("Nicht installiert: Paket {} fehlt", &[&bp.product]),
        MissingReason::File => tf("Nicht installiert: Datei fehlt im Paket {}", &[&bp.product]),
    }
}

/// A full blueprint path for a tooltip.
pub(crate) fn full_path(bp: &BlueprintRef) -> String {
    bp.path().replace('/', "\\")
}

/// `text` in one line of at most `max_w`, cut with "…".
pub(crate) fn elided(ui: &egui::Ui, text: &str, font: egui::FontId, color: egui::Color32, max_w: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.painter().layout_job(job)
}

/// A red pill "n fehlen" (11, BAD on a faint BAD fill, 18 high), right aligned at `right`; returns its rect.
fn paint_missing_badge(ui: &egui::Ui, right: f32, cy: f32, text: &str) -> Rect {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(11.0), BAD);
    let r = Rect::from_min_max(pos2(right - g.size().x - 12.0, cy - 9.0), pos2(right, cy + 9.0));
    ui.painter().rect_filled(r, 9.0, BAD.gamma_multiply(0.14));
    ui.painter().galley(r.center() - g.size() / 2.0, g, BAD);
    r
}

/// Opens the folder of a blueprint (or the `.ap` holding it, or the deepest folder there is).
pub(crate) fn open_blueprint_folder(index: Option<&AssetIndex>, assets: &std::path::Path, bp: &BlueprintRef) {
    if let Some(p) = ts_core::open_path::asset_open_path_in(index, assets, &bp.path()) {
        theme::open_in_explorer(&p);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Tiles







impl App {
    /// The readable name of a blueprint (display name from the cache, else the file name).
    pub(crate) fn vehicle_name(&self, cache: &VehicleCache, bp: &BlueprintRef) -> String {
        readable_name(cache.find(bp).map(|v| v.name.as_str()), bp)
    }

    /// The workspace of scenario `folder`, drawn in place of the route page.
    pub(crate) fn scenario_workspace(&mut self, ui: &mut egui::Ui, folder: &str) {
        let mut st = std::mem::take(&mut self.scen);
        if !st.ed.loaded {
            self.load_scenario_edit(&mut st.ed, folder);
        }
        let Some(sc) = self.scenarios.iter().find(|s| s.folder == folder).cloned() else {
            st.page = Page::List;
            self.scen = st;
            return;
        };
        self.ensure_consists(ui, &mut st, folder);
        let loose = self.route_dir().join("Scenarios").join(folder).join("Scenario.bin").is_file();
        self.ws_keys(ui, &mut st, folder);
        let full = ui.available_rect_before_wrap();
        let header = Rect::from_min_size(full.min, vec2(full.width(), HEADER));
        let back = {
            let mut h = ui.new_child(UiBuilder::new().max_rect(header.shrink2(vec2(PAD, 0.0))).layout(Layout::left_to_right(Align::Center)));
            ui.painter().rect_filled(header, 8.0, CARD);
            self.ws_header(&mut h, &mut st, &sc)
        };
        let mut bottom = full.bottom();
        // taller when the text needs more than one line
        let msg_rect = st.ed.msg.as_ref().map(|(t, _)| {
            let (action, _) = self.msg_action(&st);
            let height = msg_bar_height(ui, t, full.width(), action.as_deref()).max(FOOTER);
            let r = Rect::from_min_max(pos2(full.left(), bottom - height), pos2(full.right(), bottom));
            bottom -= height + GAP;
            r
        });
        // above it, as long as the marks would break driver instructions: which ones (saving stays possible)
        st.ed.ws.pend.check_orders(&st.ed.extras.xml);
        let warning = st.ed.ws.pend.broken_orders().map(|lost| orders_warning(lost, st.ed.consists.as_deref().unwrap_or_default()));
        let warn_rect = warning.as_ref().map(|w| {
            let height = (ui.painter().layout(w.clone(), egui::FontId::proportional(12.5), WARN, full.width() - 24.0).size().y + 16.0).min(110.0);
            let r = Rect::from_min_max(pos2(full.left(), bottom - height), pos2(full.right(), bottom));
            bottom -= height + GAP;
            r
        });
        let body = Rect::from_min_max(pos2(full.left(), header.bottom() + GAP), pos2(full.right(), bottom));
        let mut act = None;
        if st.ed.section == Section::Vehicles {
            act = self.vehicles_tab(ui, &mut st, body, folder, loose);
        } else {
            ui.painter().rect_filled(body, 8.0, PANEL);
            let mut p = ui.new_child(UiBuilder::new().max_rect(body.shrink(PAD)).layout(Layout::top_down(Align::Min)));
            p.set_clip_rect(body.intersect(ui.clip_rect()));
            if st.ed.section == Section::Timetable {
                self.timetable_tab(&mut p, &mut st, folder, loose);
            } else {
            #[cfg(feature = "dev")]
            if st.ed.section.is_map() {
                self.map_tab(&mut p, &mut st);
            } else {
                self.properties_tab(&mut p, &mut st, folder, &sc);
            }
            #[cfg(not(feature = "dev"))]
            self.properties_tab(&mut p, &mut st, folder, &sc);
            }
        }
        if let (Some(r), Some(w)) = (warn_rect, &warning) {
            ui.painter().rect_filled(r, 8.0, WARN.gamma_multiply(0.12));
            let mut f = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 8.0))).layout(Layout::top_down(Align::Min)));
            egui::ScrollArea::vertical().id_salt("ws_orders_warning").auto_shrink([false, false]).show(&mut f, |ui| {
                ui.label(RichText::new(w).color(WARN).size(12.5));
            });
        }
        if let Some(r) = msg_rect {
            let mut f = ui.new_child(UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)));
            let (action, retry) = self.msg_action(&st);
            let undoable = self.msg_undoable(&st);
            let clicked = msg_bar_with(&mut f, &mut st.ed.msg, action.as_deref());
            // undo belongs to the save: another action's message ends it, closing the message does not (the head keeps it)
            if !st.ed.ws.pend.broken && st.ed.undo.as_ref().is_some_and(|(_, m)| st.ed.msg.as_ref().is_some_and(|(t, _)| t != m)) {
                st.ed.undo = None;
            }
            if clicked && action.is_some() {
                if retry && !undoable {
                    self.start_save(&mut st, folder, None);
                } else {
                    self.undo_swap(&mut st, folder);
                }
            }
        }
        ui.allocate_rect(full, Sense::hover());
        if std::mem::take(&mut st.ed.ws.undo_wanted) {
            self.undo_swap(&mut st, folder);
        }
        let saving = st.ed.ws.pend.is_saving();
        match act {
            Some(Act::Train(t)) => self.run_train(&mut st, folder, t),
            Some(Act::Assign(targets, new)) if !saving => self.ws_assign(&mut st, targets, new),
            Some(Act::Insert(t, new)) if !saving => {
                self.know_vehicle(&mut st, &new);
                st.ed.ws.pend.mark_edit(t.consist, t.pos, &t.old, |e| e.add.push(new));
            }
            Some(Act::InsertDone) => st.ed.ws.insert = None,
            Some(Act::InsertDrive(consist, pos, j)) if !saving => {
                let bp = st.ed.consists.iter().flatten().find(|c| c.index == consist).and_then(|c| c.vehicles.iter().find(|v| v.pos == pos)).map(|v| v.blueprint.clone());
                if let Some(bp) = bp {
                    self.mark_checked(&mut st, folder, |_, st| {
                        st.ed.ws.pend.mark_edit(consist, pos, &bp, |e| {
                            e.drive = false;
                            e.drive_new = Some(j);
                        });
                    });
                }
            }
            Some(a @ (Act::InsertFlip(consist, pos, j) | Act::InsertChange(consist, pos, j, _))) if !saving => {
                if let Act::InsertChange(.., new) = &a {
                    self.know_vehicle(&mut st, new);
                }
                let bp = st.ed.consists.iter().flatten().find(|c| c.index == consist).and_then(|c| c.vehicles.iter().find(|v| v.pos == pos)).map(|v| v.blueprint.clone());
                if let Some(bp) = bp {
                    self.mark_checked(&mut st, folder, |_, st| { st.ed.ws.pend.mark_edit(consist, pos, &bp, |e| match a {
                        Act::InsertChange(.., new) => {
                            if let Some(x) = e.add.get_mut(j) {
                                *x = new;
                            }
                        }
                        _ => {
                            if !e.flip_new.remove(&j) {
                                e.flip_new.insert(j);
                            }
                        }
                    }); });
                }
            }
            Some(Act::InsertRemove(consist, pos, j)) if !saving => {
                st.ed.ws.new_sel = None;
                let bp = st.ed.consists.iter().flatten().find(|c| c.index == consist).and_then(|c| c.vehicles.iter().find(|v| v.pos == pos)).map(|v| v.blueprint.clone());
                if let Some(bp) = bp {
                    self.mark_checked(&mut st, folder, |_, st| {
                    if st.ed.ws.pend.swaps().scenario().order.contains_key(&consist) {
                        st.ed.ws.pend.change(None, |m| {
                            if let Some(order) = m.order.get_mut(&consist) {
                                order.retain(|i| *i != (pos, j + 1));
                                for i in order.iter_mut().filter(|i| i.0 == pos && i.1 > j + 1) {
                                    i.1 -= 1;
                                }
                            }
                        });
                    }
                    st.ed.ws.pend.mark_edit(consist, pos, &bp, |e| {
                        if j < e.add.len() {
                            e.add.remove(j);
                            e.drive_new = e.drive_new.filter(|d| *d != j).map(|d| d - usize::from(d > j));
                            e.flip_new = e.flip_new.iter().filter(|d| **d != j).map(|d| d - usize::from(*d > j)).collect();
                            e.load_new = e.load_new.iter().filter(|d| *d.0 != j).map(|(d, on)| (d - usize::from(*d > j), *on)).collect();
                        }
                    });
                    });
                }
            }
            Some(Act::Unassign(keys)) if !saving => self.mark_checked(&mut st, folder, |_, st| {
                st.ed.ws.pend.unmark(&keys);
            }),
            Some(Act::Delete(vehicles)) if !saving => self.mark_checked(&mut st, folder, |_, st| {
                st.ed.ws.pend.mark_delete(&vehicles);
            }),
            Some(Act::Forget(c)) if !saving => {
                st.ed.ws.pend.forget_train(c);
            }
            Some(Act::Open(f)) => st.ed.ws.pend.request(Leave::Open(f)),
            _ => {}
        }
        self.editor_dialogs(ui, &mut st, folder, &sc);
        let can_mark = loose && st.ed.consists_pending.is_none() && !st.ed.ws.pend.is_saving();
        self.sets_window(ui, &mut st, folder, can_mark);
        if st.rules.is_some() {
            self.rules_window(ui, &mut st);
        }
        if back {
            st.ed.ws.pend.request(Leave::Back);
        }
        self.scen = st;
        if std::mem::take(&mut self.scen.ed.rescan_assets) {
            // reads the scenario again as well; marks and the open page stay
            self.refresh_checks();
        }
    }

    /// Whether the message bar offers "Rückgängig": not while marks exist, they are positions in the file as it is
    /// now (after a half written save the marks refer to exactly the files it restores).
    fn msg_undoable(&self, st: &ScenUi) -> bool {
        st.ed.undo.is_some() && (st.ed.ws.pend.swaps().is_empty() || st.ed.ws.pend.broken)
    }

    /// The button of the message bar, and whether the shown message can be retried.
    fn msg_action(&self, st: &ScenUi) -> (Option<String>, bool) {
        let retry = st.ed.msg.as_ref().is_some_and(|(t, _)| st.ed.ws.pend.can_retry(t)) && !st.ed.ws.pend.is_saving();
        let action = if self.msg_undoable(st) { Some(tr("Rückgängig")) } else { retry.then(|| tr("Erneut versuchen")) };
        (action, retry)
    }

    /// The keys of the workspace: Strg+S saves (also while typing), Strg+Z takes the last mark back (or, without marks,
    /// the last save while its message stands), Escape clears the search, then leaves the field, then drops the vehicle
    /// selection. Open menus and windows keep their keys.
    ///
    /// On "Fahrzeuge": Strg+F focuses the search field of the replacements; in it Up/Down move the highlighted
    /// candidate and Enter marks it; with no text field focused Up/Down choose the previous or next train.
    fn ws_keys(&mut self, ui: &egui::Ui, st: &mut ScenUi, folder: &str) {
        let ctx = ui.ctx().clone();
        st.ed.ws.keys = NavKeys::default();
        if st.ed.dialog.is_some() || st.ed.ws.pend.modal_open() || st.rules.is_some() || st.ed.ws.sets.open() {
            return;
        }
        let menu_open = egui::Popup::is_any_open(&ctx);
        let typing = ctx.egui_wants_keyboard_input();
        let saving = st.ed.ws.pend.is_saving();
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S))) {
            self.start_save(st, folder, None);
        }
        if !typing && !saving && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Z))) && (st.ed.ws.pend.broken || !st.ed.ws.pend.undo()) && st.ed.undo.is_some() {
            self.undo_swap(st, folder);
        }
        if st.ed.section == Section::Vehicles && !menu_open {
            let keys = &mut st.ed.ws.keys;
            keys.find = ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F)));
            let step = |ctx: &egui::Context| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown) as i32 - i.consume_key(Modifiers::NONE, Key::ArrowUp) as i32);
            let search = st.ed.ws.lib.search_id.is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
            if search {
                keys.cand_step = step(&ctx);
                keys.enter = st.ed.ws.lib.highlighted() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            } else if !ctx.text_edit_focused() {
                keys.train_step = step(&ctx);
                // a focused button would follow the arrows as well
                if keys.train_step != 0 {
                    ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id);
                        }
                    });
                }
            }
        }
        if menu_open || !ctx.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        if typing {
            if st.ed.ws.lib.query.is_empty() {
                ctx.memory_mut(|m| m.stop_text_input());
            } else {
                st.ed.ws.lib.query.clear();
            }
        } else if !st.ed.vehicles_sel.is_empty() {
            st.ed.vehicles_sel.clear();
            st.ed.vehicle_anchor = None;
        }
    }

    /// The header bar: back to the route, scenario name, class, tabs. Returns true for "back".
    fn ws_header(&self, ui: &mut egui::Ui, st: &mut ScenUi, sc: &ts_core::tools::ScenarioEntry) -> bool {
        ui.spacing_mut().item_spacing.x = GAP;
        let route = self.selected.clone().unwrap_or_default();
        let route_name = self.routes.iter().find(|r| r.folder == route).map(|r| r.display_name(&self.language).to_string()).unwrap_or_else(|| route.clone());
        let route_dir = self.route_dir();
        let mut back = theme::icon_button(ui, Icon::ArrowLeft, MUTED, true).on_hover_text(tr("Zurück zur Szenario-Liste")).clicked();
        // on a narrow window the route (the arrow stays) and the class give their room to the tabs
        let narrow = ui.available_width() < 900.0;
        if !narrow {
            ui.scope(|ui| {
                ui.set_max_width(220.0);
                let button = egui::Button::new(RichText::new(&route_name).size(14.0).color(MUTED)).frame(false).truncate();
                back |= ui.add(button).on_hover_text(tr("Zurück zur Szenario-Liste")).clicked();
            });
            theme::folder_button(ui, Some(&route_dir), &tr("Streckenordner öffnen"));
            theme::icon(ui, Icon::ChevronRight, 12.0, MUTED);
        }
        // the count of the tab: missing vehicles without a mark
        let missing = st.ed.missing.as_ref().map(|g| {
            let set: HashSet<String> = g.iter().map(|g| normalize(&g.blueprint.path())).collect();
            open_missing(st.ed.consists.iter().flatten(), &set, st.ed.ws.pend.swaps())
        });
        // the tabs keep their room; the name is cut
        let tabs_w = if cfg!(feature = "dev") { 450.0 } else { 380.0 };
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - tabs_w - if narrow { 50.0 } else { 140.0 }).max(80.0));
            self.scenario_switch(ui, st, sc);
        });
        theme::folder_button(ui, st.ed.open_path.as_deref(), &tr("Szenario-Ordner öffnen"));
        if !narrow {
            theme::outline_tag(ui, &ts_core::scenario_props::class_label(&sc.class), ACCENT);
        }
        if !sc.problems.is_empty() {
            theme::icon(ui, Icon::Warning, 12.0, WARN).on_hover_text(sc.problems.join("\n"));
        }
        // the two halves of the scenario, right behind its name and framed, so that they are seen
        ui.add_space(16.0);
        egui::Frame::new().stroke(egui::Stroke::new(1.0, BORDER)).corner_radius(8).inner_margin(2).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let props = st.ed.section.is_props();
                let vehicles = st.ed.section == Section::Vehicles;
                let count = missing.map(|n| (n, if n > 0 { BAD } else { MUTED }));
                if theme::tab_text(ui, &tr("Fahrzeuge"), count, vehicles).clicked() && !vehicles {
                    st.ed.section = Section::Vehicles;
                }
                if theme::tab_text(ui, &tr("Eigenschaften"), None, props).clicked() && !props {
                    st.ed.section = st.ed.props_section.unwrap_or(Section::General);
                }
                let timetable = st.ed.section == Section::Timetable;
                if theme::tab_text(ui, &tr("Fahrplan"), None, timetable).clicked() && !timetable {
                    st.ed.section = Section::Timetable;
                }
                #[cfg(feature = "dev")]
                if theme::tab_text(ui, &tr("Karte"), None, st.ed.section.is_map()).clicked() && !st.ed.section.is_map() {
                    st.ed.section = Section::Map;
                }
            });
        });
        back
    }

    /// The scenario's name; a click lists the route's scenarios (in the order of the list page) to switch without
    /// going back. Marked changes are asked about first, like on every way out.
    fn scenario_switch(&self, ui: &mut egui::Ui, st: &mut ScenUi, sc: &ts_core::tools::ScenarioEntry) {
        let button = egui::Button::new(RichText::new(&sc.name).size(17.0).strong()).right_text("▾").frame(false).truncate();
        let mut pick = None;
        let (response, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            ui.set_min_width(460.0);
            let missing: HashMap<String, usize> = st.missing_found.lock().map(|m| m.iter().filter_map(|(f, g)| g.as_ref().map(|g| (f.clone(), ts_core::vehicle_swap::missing_totals(g).0))).collect()).unwrap_or_default();
            let mut order: Vec<&ts_core::tools::ScenarioEntry> = self.scenarios.iter().collect();
            order.sort_by_key(|s| st.order.iter().position(|f| *f == s.folder).unwrap_or(usize::MAX));
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for s in order {
                    let count = missing.get(&s.folder).filter(|n| **n > 0).map(|n| format!("⚠ {n}")).unwrap_or_default();
                    let item = egui::Button::new(&s.name).selected(s.folder == sc.folder).right_text(RichText::new(count).color(BAD)).truncate();
                    if ui.add(item).clicked() {
                        if s.folder != sc.folder {
                            pick = Some(s.folder.clone());
                        }
                        ui.close();
                    }
                }
            });
        });
        response.on_hover_text(format!("{}\n{}\n{}", sc.name, sc.folder, tr("Klick: anderes Szenario dieser Strecke öffnen")));
        if let Some(f) = pick {
            st.ed.ws.pend.request(Leave::Open(f));
        }
    }

    /// The tab "Fahrzeuge": the open train list on the left, the chosen train (or all missing vehicles) on the right.
    fn vehicles_tab(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, body: Rect, folder: &str, loose: bool) -> Option<Act> {
        let list_w = if body.width() >= 1000.0 { LIST_W } else { LIST_NARROW };
        let list_rect = Rect::from_min_size(body.min, vec2(list_w, body.height()));
        let main_rect = Rect::from_min_max(pos2(list_rect.right() + 24.0, body.top() + 8.0), pos2(body.right() - 8.0, body.bottom()));
        let consists = st.ed.consists.clone().unwrap_or_default();
        let missing_set: Option<HashSet<String>> = st.ed.missing.as_ref().map(|g| g.iter().map(|g| normalize(&g.blueprint.path())).collect());
        let busy = st.ed.consists_pending.is_some();
        // marks need the loose file and the trains read
        let mark = loose && !busy && !st.ed.ws.pend.is_saving();
        let shown = st.ed.ws.pend.swaps().scenario().preview(&consists);
        ui.painter().rect_filled(list_rect, 8.0, PANEL);
        let mut list = ui.new_child(UiBuilder::new().max_rect(list_rect.shrink2(vec2(8.0, PAD))).layout(Layout::top_down(Align::Min)));
        list.set_clip_rect(list_rect.intersect(ui.clip_rect()));
        let mut act = self.train_list(&mut list, st, &consists, &shown, missing_set.as_ref(), mark);
        let mut main = ui.new_child(UiBuilder::new().max_rect(main_rect).layout(Layout::top_down(Align::Min)));
        main.set_clip_rect(main_rect.intersect(ui.clip_rect()));
        main.spacing_mut().item_spacing.y = 0.0;
        act = self.main_view(&mut main, st, &consists, &shown, missing_set.as_ref(), folder, loose, mark).or(act);
        act
    }

    /// Selects train `index` (`None` = all missing) and, in a train, its first missing vehicle.
    pub(crate) fn select_train(st: &mut ScenUi, consists: &[ScenarioConsist], index: Option<usize>, missing: Option<&HashSet<String>>) {
        if st.ed.consist_sel == index {
            return;
        }
        st.ed.consist_sel = index;
        st.ed.vehicles_sel.clear();
        st.ed.vehicle_anchor = None;
        st.ed.ws.scope = None;
        st.ed.ws.unfolded.clear();
        if let (Some(i), Some(m)) = (index, missing) {
            if let Some(v) = consists.iter().find(|c| c.index == i).and_then(|c| c.vehicles.iter().find(|v| m.contains(&normalize(&v.blueprint.path())))) {
                st.ed.vehicles_sel.insert(v.pos);
                st.ed.vehicle_anchor = Some(v.pos);
            }
        }
    }

    /// The train list: a line with the counts and "⋯", "Alle fehlenden", the trains with missing vehicles (most first),
    /// a hairline, the complete trains; the player's train always stands first, set apart by a hairline. Right click on a train opens its actions.
    fn train_list(&self, ui: &mut egui::Ui, st: &mut ScenUi, file: &[ScenarioConsist], consists: &[ScenarioConsist], missing: Option<&HashSet<String>>, mark: bool) -> Option<Act> {
        let mut act = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        let pending = st.ed.ws.pend.swaps().clone();
        // the order follows the file (missing vehicles as read), so rows do not jump while marking; the badge counts
        // the missing vehicles without a mark
        let raw = |c: &ScenarioConsist| missing.map(|m| c.vehicles.iter().filter(|v| m.contains(&normalize(&v.blueprint.path()))).count()).unwrap_or(0);
        let open_of = |c: &ScenarioConsist| missing.map(|m| open_missing([c], m, &pending)).unwrap_or(0);
        let (with_missing, complete) = train_order(&file.iter().map(|c| (c.index, raw(c))).collect::<Vec<_>>());
        let total_open = missing.map(|m| open_missing(consists, m, &pending));
        let trains_open = consists.iter().filter(|c| open_of(c) > 0).count();
        let player = consists.iter().find(|c| c.is_player).map(|c| c.index);
        // Up/Down: the previous or next row in the order drawn below (the player's train, "Alle fehlenden", the rest)
        let step = st.ed.ws.keys.train_step;
        let moved = step != 0 && st.ed.consists.is_some();
        if moved {
            let order: Vec<Option<usize>> = player.map(Some).into_iter().chain([None]).chain(with_missing.iter().chain(&complete).filter(|i| Some(**i) != player).map(|i| Some(*i))).collect();
            let cur = order.iter().position(|x| *x == st.ed.consist_sel);
            if let Some(k) = step_index(&vec![true; order.len()], cur, step) {
                Self::select_train(st, consists, order[k], missing);
            }
        }
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            ui.add_space(4.0);
            let mut line = tf("{} Züge", &[&consists.len()]);
            if let Some(n) = total_open.filter(|n| *n > 0) {
                line.push_str(" · ");
                line.push_str(&missing_text(n));
            }
            ui.label(RichText::new(line).color(MUTED).size(12.5));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = theme::icon_button(ui, Icon::Dots, MUTED, true).on_hover_text(tr("Weitere Aktionen"));
                egui::Popup::menu(&r).show(|ui| self.more_menu(ui, st, consists));
                if quiet(ui, &format!("⟳ {}", tr("Neu laden"))).on_hover_text(tr("Liest das Szenario und die installierten Fahrzeuge noch einmal.")).clicked() {
                    st.ed.rescan_assets = true;
                }
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("ws_trains").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let hairline = |ui: &mut egui::Ui| {
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
                ui.painter().rect_filled(Rect::from_min_max(pos2(line.left() + 12.0, line.center().y), pos2(line.right() - 12.0, line.center().y + 1.0)), 0.0, HAIRLINE);
            };
            // the player's train always stands first, set apart from the rest
            let mut row = |ui: &mut egui::Ui, st: &mut ScenUi, c: &ScenarioConsist, has_missing: bool| {
                let (title, more) = consist_title(c);
                let open = open_of(c);
                let marked = c.vehicles.iter().filter(|v| pending.is_marked(c.index, v.pos)).count();
                let badge = (open > 0).then(|| missing_text(open));
                let note = train_note(pending.scenario(), file, c);
                let r = self.train_row(ui, ui.scope_id().with(("ws_train", c.index)), st.ed.consist_sel == Some(c.index), Some(c.index), &title, more, &vehicles_text(c.vehicles.len()), &note, c.is_player, badge, has_missing);
                let r = if open == 0 && marked > 0 { r.on_hover_text(tf("{} vorgemerkt", &[&marked])) } else { r };
                if moved && st.ed.consist_sel == Some(c.index) {
                    r.scroll_to_me(None);
                }
                if r.clicked() || r.secondary_clicked() {
                    Self::select_train(st, consists, Some(c.index), missing);
                }
                r.context_menu(|ui| {
                    if let Some(a) = self.train_menu(ui, st, c, mark) {
                        act = Some(a);
                    }
                });
            };
            if let Some(c) = player.and_then(|i| consists.iter().find(|c| c.index == i)) {
                row(ui, st, c, raw(c) > 0);
                hairline(ui);
            }
            // "Alle fehlenden"
            let r = self.train_row(ui, ui.scope_id().with("ws_all_missing"), st.ed.consist_sel.is_none(), None, &tr("Alle fehlenden"), None, &match total_open {
                None => tr("Prüfung läuft"),
                Some(0) => tr("Alles vorhanden"),
                Some(_) => tf("in {} Zügen", &[&trains_open]),
            }, "", false, total_open.filter(|n| *n > 0).map(|n| n.to_string()), true);
            if moved && st.ed.consist_sel.is_none() {
                r.scroll_to_me(None);
            }
            if r.clicked() {
                Self::select_train(st, consists, None, missing);
            }
            for i in with_missing.iter().filter(|i| Some(**i) != player) {
                if let Some(c) = consists.iter().find(|c| c.index == *i) {
                    row(ui, st, c, true);
                }
            }
            if with_missing.iter().any(|i| Some(*i) != player) && complete.iter().any(|i| Some(*i) != player) {
                hairline(ui);
            }
            for i in complete.iter().filter(|i| Some(**i) != player) {
                if let Some(c) = consists.iter().find(|c| c.index == *i) {
                    row(ui, st, c, false);
                }
            }
            // consists to be inserted: they have no number yet
            let inserted: Vec<(usize, String)> = pending.scenario().ops.iter().enumerate().filter_map(|(i, o)| match o {
                TrainOp::Insert { name, .. } => Some((i, name.clone())),
                _ => None,
            }).collect();
            for (i, name) in inserted {
                ui.add_space(6.0);
                let r = ui.add(egui::Label::new(RichText::new(tf("+ {} (wird eingefügt)", &[&name])).color(ACCENT).size(12.5)).truncate().sense(Sense::click()));
                r.context_menu(|ui| {
                    if ui.add_enabled(mark, egui::Button::new(tr("Vormerkung entfernen"))).clicked() {
                        st.ed.ws.pend.change(None, |m| {
                            m.ops.remove(i);
                        });
                        ui.close();
                    }
                });
            }
            if consists.is_empty() && st.ed.consists.is_some() {
                ui.add_space(12.0);
                ui.label(RichText::new(tr("Leer")).color(MUTED));
            }
        });
        act
    }

    /// One row of the train list (40 high, two lines): number, title, "+N" muted, the red badge on the right; under it
    /// the vehicle count and "Spieler". `all` = the row "Alle fehlenden" (bold, no number, badge with only the count).
    #[allow(clippy::too_many_arguments)]
    fn train_row(&self, ui: &mut egui::Ui, id: egui::Id, selected: bool, number: Option<usize>, title: &str, more: Option<usize>, line2: &str, note: &str, player: bool, badge: Option<String>, has_missing: bool) -> egui::Response {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), TRAIN_ROW), Sense::hover());
        let resp = ui.interact(rect, id, Sense::click());
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let p = ui.painter();
        if selected {
            p.rect_filled(rect, 6.0, SEL);
        } else if resp.hovered() {
            p.rect_filled(rect, 6.0, CARD_HOVER);
        }
        let all = number.is_none();
        let y1 = rect.top() + 4.0;
        let mut x = rect.left() + 12.0;
        let indent = if all { 0.0 } else { 24.0 };
        if let Some(n) = number {
            let g = p.layout_no_wrap(n.to_string(), egui::FontId::proportional(13.0), MUTED);
            p.galley(pos2(x, y1), g, MUTED);
            x += indent;
        }
        let mut right = rect.right() - 12.0;
        if let Some(b) = &badge {
            right = paint_missing_badge(ui, right, y1 + 9.0, b).left() - 6.0;
        }
        let more_g = more.map(|m| p.layout_no_wrap(format!("+{m}"), egui::FontId::proportional(13.0), MUTED));
        let more_w = more_g.as_ref().map(|g| g.size().x + 6.0).unwrap_or(0.0);
        let color = if selected || all {
            STRONG
        } else if has_missing {
            TEXT
        } else {
            QUIET_TEXT
        };
        let g = elided(ui, title, egui::FontId::proportional(if all { 13.5 } else { 13.0 }), color, (right - x - more_w).max(20.0));
        let title_w = g.size().x;
        p.galley(pos2(x, y1), g, color);
        if let Some(g) = more_g {
            p.galley(pos2(x + title_w + 6.0, y1), g, MUTED);
        }
        // second line
        let y2 = rect.top() + 22.0;
        let g = p.layout_no_wrap(line2.to_string(), egui::FontId::proportional(11.0), MUTED);
        let lw = g.size().x;
        let x2 = rect.left() + 12.0 + indent;
        p.galley(pos2(x2, y2), g, MUTED);
        let mut x3 = x2 + lw;
        if player {
            let g = p.layout_no_wrap(format!(" · {}", tr("Spieler")), egui::FontId::proportional(11.0), ACCENT);
            let w = g.size().x;
            p.galley(pos2(x3, y2), g, ACCENT);
            x3 += w;
        }
        if !note.is_empty() {
            let g = elided(ui, &format!(" · {note}"), egui::FontId::proportional(11.0), ACCENT, rect.right() - 8.0 - x3);
            p.galley(pos2(x3, y2), g, ACCENT);
        }
        resp
    }

    /// The menu "⋯" of the trains: remember them for a comparison, replace several by a train set.
    fn more_menu(&self, ui: &mut egui::Ui, st: &mut ScenUi, consists: &[ScenarioConsist]) {
        if ui.add_enabled(!consists.is_empty(), egui::Button::new(tr("Als Vergleich A merken"))).on_hover_text(tr("Danach ein anderes Szenario öffnen; der Vergleich steht unter Eigenschaften › Züge-Aktionen.")).clicked() {
            let name = self.scenarios.iter().find(|s| Some(&s.folder) == self.scen_folder(st).as_ref()).map(|s| s.name.clone()).unwrap_or_default();
            st.cmp = Some((name, consists.to_vec()));
            st.ed.msg = Some((tr("Vergleich A gemerkt. Jetzt ein anderes Szenario öffnen."), true));
            ui.close();
        }
        if ui.add_enabled(!consists.is_empty(), egui::Button::new(tr("Mehrere Züge durch Verband ersetzen …"))).clicked() {
            st.ed.ws.sets.request = Some((st.ed.consist_sel, crate::scenario_sets_view::Mode::Many));
            ui.close();
        }
    }

    /// The actions on train `c` (the selected one, as it will be): remove its marks, rename, start time, start
    /// distance, service class, take over from another scenario, delete. All of them are only marked.
    fn train_menu(&self, ui: &mut egui::Ui, st: &mut ScenUi, c: &ScenarioConsist, mark: bool) -> Option<Act> {
        let mut act = None;
        let name = c.service.as_ref().map(|s| s.name.clone()).unwrap_or_default();
        let start = c.service.as_ref().map(|s| ts_core::scenario_consists::hhmm(s.start_secs)).unwrap_or_default();
        let swaps = st.ed.ws.pend.swaps();
        let marked = swaps.scenario().targets_consist(c.index) || c.vehicles.iter().any(|v| swaps.is_marked(c.index, v.pos));
        let deleted = swaps.scenario().gone.get(&c.index) == Some(&false);
        if marked {
            if ui.add_enabled(mark, egui::Button::new(tr("Vormerkungen des Zugs entfernen"))).clicked() {
                act = Some(Act::Forget(c.index));
                ui.close();
            }
            ui.separator();
        }
        crate::scenario_details_view::train_menu_orders(ui, st);
        ui.separator();
        crate::scenario_sets_view::save_set_entry(ui, st, c.index, false);
        ui.add_enabled_ui(mark && !deleted, |ui| {
            if ui.button(tr("Umbenennen …")).on_hover_text(tr("Setzt den Dienstnamen in EN/FR/IT/DE/ES.")).clicked() {
                st.ed.dialog = Some(Dialog::Train(Train::Rename(name)));
                ui.close();
            }
            if ui.button(tr("Startzeit …")).on_hover_text(tr("Setzt <StartTime> des Consists auf HHMM.")).clicked() {
                st.ed.dialog = Some(Dialog::Train(Train::StartTime(start)));
                ui.close();
            }
            if ui.button(tr("Startabstand …")).on_hover_text(tr("Der AI-Consist startet, wenn der Spielerzug näher als X Meter ist.")).clicked() {
                st.ed.dialog = Some(Dialog::Train(Train::Trigger(String::new())));
                ui.close();
            }
            if ui.button(tr("Service Class auf 0")).on_hover_text(tr("Setzt ServiceClass des gewählten Consists auf 0.")).clicked() {
                act = Some(Act::Train(Train::ServiceClass));
                ui.close();
            }
            crate::scenario_editor_consists::train_menu_class(ui, st, c, mark);
            if ui.button(tr("Von anderem Szenario übernehmen …")).on_hover_text(tr("Ersetzt den gewählten Consist wörtlich durch einen Consist eines anderen Szenarios. Nicht gegen einen echten RailWorks-Lauf geprüft.")).clicked() {
                st.ed.dialog = Some(Dialog::Train(Train::Transfer(None, String::new(), None, None)));
                ui.close();
            }
            crate::scenario_editor_consists::train_menu_more(ui, st, c, mark);
            if ui.button(tr("Zug durch Verband ersetzen …")).clicked() {
                st.ed.ws.sets.request = Some((Some(c.index), crate::scenario_sets_view::Mode::Train));
                ui.close();
            }
            ui.separator();
            if ui.button(RichText::new(tr("Zum Löschen vormerken")).color(BAD)).on_hover_text(tr("Der Zug bleibt bis „Speichern“ in der Datei; Strg+Z nimmt die Vormerkung zurück.")).clicked() {
                act = Some(Act::Train(Train::Delete));
                ui.close();
            }
        });
        act
    }

    /// The folder of the open scenario.
    fn scen_folder(&self, st: &ScenUi) -> Option<String> {
        match &st.page {
            Page::Edit(f) => Some(f.clone()),
            Page::List => None,
        }
    }

    /// What to suggest for the replaced blueprint `bp` (cached per cache generation).
    pub(crate) fn ws_want(&self, ws: &mut WsState, key: &str, bp: &BlueprintRef, kind: VehicleKind) -> (Want, ClassSource) {
        let generation = self.vehicle_generation();
        if ws.wants_gen != generation {
            ws.wants.clear();
            ws.wants_gen = generation;
        }
        if let Some(w) = ws.wants.get(key) {
            return *w;
        }
        let w = self.vehicle_want(bp, kind);
        ws.wants.insert(key.to_string(), w);
        w
    }

    /// The head of the right side: title (number and "+N" muted) with a line of counts under it; on the right the save
    /// controls and, before them, `extra` as a quiet link. Returns (save clicked, extra clicked).
    #[allow(clippy::too_many_arguments)]
    fn main_head(&self, ui: &mut egui::Ui, st: &mut ScenUi, number: Option<usize>, title: &str, more: Option<usize>, stats: &str, hint: Option<String>, extra: Option<(String, String, bool)>) -> (bool, bool) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::hover());
        let mut save = false;
        let mut extra_clicked = false;
        let mut right = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        save |= save_controls(&mut right, &mut st.ed.ws.pend);
        if st.ed.undo.is_some() && st.ed.msg.is_none() && st.ed.ws.pend.swaps().is_empty() {
            right.add_space(8.0);
            st.ed.ws.undo_wanted |= right.add(egui::Button::new(RichText::new(format!("↶ {}", tr("Speichern rückgängig"))).color(ACCENT).size(12.5)).frame(false)).clicked();
        }
        if let Some((text, tip, enabled)) = extra {
            right.add_space(8.0);
            let r = right.add_enabled(enabled, egui::Button::new(RichText::new(text).color(ACCENT).size(12.5)).frame(false));
            extra_clicked = r.on_hover_text(tip).clicked();
        }
        let used = rect.right() - right.min_rect().left();
        let left_w = (rect.width() - used - 16.0).max(80.0);
        let p = ui.painter();
        let mut x = rect.left();
        let y = rect.top();
        if let Some(n) = number {
            let g = p.layout_no_wrap(format!("{n} ·"), egui::FontId::proportional(16.0), MUTED);
            let w = g.size().x;
            p.galley(pos2(x, y), g, MUTED);
            x += w + 6.0;
        }
        let more_g = more.map(|m| p.layout_no_wrap(format!("+{m}"), egui::FontId::proportional(16.0), MUTED));
        let more_w = more_g.as_ref().map(|g| g.size().x + 6.0).unwrap_or(0.0);
        let g = elided(ui, title, egui::FontId::proportional(16.0), STRONG, (rect.left() + left_w - x - more_w).max(40.0));
        let tw = g.size().x;
        let title_rect = Rect::from_min_size(pos2(x, y), g.size());
        p.galley(pos2(x, y), g, STRONG);
        if let Some(g) = more_g {
            p.galley(pos2(x + tw + 6.0, y), g, MUTED);
        }
        p.galley(pos2(rect.left(), y + 23.0), elided(ui, stats, egui::FontId::proportional(12.5), MUTED, left_w), MUTED);
        if let Some(h) = hint {
            ui.interact(title_rect, ui.scope_id().with("ws_head_title"), Sense::hover()).on_hover_text(h);
        }
        (save, extra_clicked)
    }

    /// The right side: loading and error states, "Alle fehlenden" or the chosen train.
    #[allow(clippy::too_many_arguments)]
    fn main_view(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, consists: &[ScenarioConsist], shown: &[ScenarioConsist], missing: Option<&HashSet<String>>, folder: &str, loose: bool, mark: bool) -> Option<Act> {
        if let Some(e) = st.ed.consists_err.clone() {
            ui.colored_label(BAD, e);
            if quiet(ui, &tr("Neu laden")).clicked() {
                st.ed.reload_consists = true;
            }
            return None;
        }
        if st.ed.consists.is_none() {
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0));
                ui.label(RichText::new(tr("Züge werden gelesen …")).color(MUTED));
            });
            return None;
        }
        match st.ed.consist_sel.and_then(|i| shown.iter().find(|c| c.index == i)) {
            None => self.missing_view(ui, st, consists, folder, loose, mark),
            Some(c) => self.train_view(ui, st, consists, c, missing, folder, loose, mark),
        }
    }

    /// Under the head: the note that the scenario only lies in an `.ap` file.
    fn packed_note(ui: &mut egui::Ui, loose: bool) {
        if !loose {
            ui.horizontal(|ui| {
                ui.set_height(24.0);
                theme::icon(ui, Icon::Warning, 12.0, WARN);
                ui.add(egui::Label::new(RichText::new(tr("Liegt nur in einer .ap-Datei – zum Ändern zuerst entpacken.")).color(WARN).size(12.5)).truncate());
            });
        }
    }

    /// View "Alle fehlenden": one tile per missing blueprint ("×n" when several vehicles use it), the replacements for
    /// the chosen one (for all its vehicles in the scenario) and, quietly, "Vorschläge vormerken".
    fn missing_view(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, consists: &[ScenarioConsist], folder: &str, loose: bool, mark: bool) -> Option<Act> {
        let index = self.index.clone();
        let Some(groups) = st.ed.missing.clone() else {
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0));
                ui.label(RichText::new(tr("Fehlende Fahrzeuge werden geprüft, sobald der Asset-Index fertig ist …")).color(MUTED));
            });
            return None;
        };
        if groups.is_empty() {
            let (save, _) = self.main_head(ui, st, None, &tr("Alle fehlenden"), None, &tr("Alles vorhanden"), None, None);
            if save {
                self.start_save(st, folder, None);
            }
            return self.nothing_missing(ui, st, consists);
        }
        let cache = self.vehicle_cache();
        let sel_key = st.ed.ws.missing_sel.clone().filter(|k| groups.iter().any(|g| normalize(&g.blueprint.path()) == *k)).unwrap_or_else(|| normalize(&groups[0].blueprint.path()));
        // "Vorschläge vormerken": how many blueprints it would mark (a dry run, kept until anything it depends on changes)
        let wants: Vec<MissingWant> = groups
            .iter()
            .map(|g| {
                let (want, source) = self.ws_want(&mut st.ed.ws, &normalize(&g.blueprint.path()), &g.blueprint, g.kind);
                MissingWant { group: g.clone(), want, source }
            })
            .collect();
        let (nv, _, nb) = vs::missing_totals(&groups);
        // suggestions come only from the offered providers (see `vehicle_store::ProviderMode`)
        let (offered, offered_gen) = self.offered_cache(&st.ed.ws.lib.extra.selection());
        let key = (offered_gen, self.swap_history_gen, self.recent_vehicles.len(), st.ed.ws.pend.generation(), nv);
        let n_suggest = match st.ed.ws.suggest_n {
            Some((k, n)) if k == key => n,
            _ => {
                let mut dry = st.ed.ws.pend.swaps().clone();
                let n = ts_core::swap_plan::auto_assign(&mut dry, consists, &wants, &offered, &self.usage()).len();
                st.ed.ws.suggest_n = Some((key, n));
                n
            }
        };
        let trains: BTreeSet<usize> = groups.iter().flat_map(|g| g.consists.iter().copied()).collect();
        let stats = format!("{} · {} · {}", missing_text(nv), tf("{} Blueprints", &[&nb]), tf("in {} Zügen", &[&trains.len()]));
        let extra = (n_suggest > 0).then(|| (tf("Vorschläge vormerken ({})", &[&n_suggest]), tr("Merkt für jeden fehlenden Blueprint den passendsten Ersatz vor, nur bei sicherer Klasse. Nichts wird gespeichert."), mark));
        let (save, suggest) = self.main_head(ui, st, None, &tr("Alle fehlenden"), None, &stats, None, extra);
        if save {
            self.start_save(st, folder, None);
        }
        if suggest {
            st.ed.ws.pend.suggest(consists, &wants, &offered, &self.usage());
        }
        Self::packed_note(ui, loose);
        ui.add_space(16.0);
        let pending = st.ed.ws.pend.swaps().clone();
        let (per_row, tile_w) = tiles_per_row(ui.available_width(), self.tile_pictures);
        let mut tiles = Vec::with_capacity(groups.len());
        let mut targets_of = Vec::with_capacity(groups.len());
        for g in &groups {
            let key = normalize(&g.blueprint.path());
            // replaced and deleted trains take no vehicle marks
            let targets = replaceable(consists, &g.blueprint, &pending);
            let marked: Vec<&BlueprintRef> = targets.iter().filter_map(|t| pending.get(t.consist, t.pos).map(|a| &a.new)).collect();
            let all_marked = !marked.is_empty() && marked.len() == targets.len();
            let class = cache.find(&g.blueprint).map(|v| v.class).unwrap_or_else(|| vc::guess_class(&g.blueprint));
            let mut tooltip = vec![full_path(&g.blueprint), tf("{} Fahrzeuge in {} Zügen", &[&g.vehicles, &g.consists.len()])];
            if let Some(i) = index.as_deref() {
                tooltip.push(missing_reason_text(&g.blueprint, i));
            }
            if let Some(n) = marked.first().filter(|_| !all_marked) {
                tooltip.push(tf("{} von {} Fahrzeugen vorgemerkt", &[&marked.len(), &targets.len()]));
                tooltip.push(full_path(n));
            }
            tiles.push(Tile {
                span: Vec::new(),
                top: class_word(class, g.kind),
                count: Some(g.vehicles),
                name: self.vehicle_name(&cache, &g.blueprint),
                sub: TileSub::Missing,
                pending: marked.first().filter(|_| all_marked).map(|n| self.vehicle_name(&cache, n)),
                note: None,
                missing: true,
                selected: key == sel_key,
                also: false,
                turned: None,
                player: None,
                bp: marked.first().filter(|_| all_marked).map(|n| (*n).clone()).unwrap_or_else(|| g.blueprint.clone()),
                pic: None,
                tooltip,
            });
            targets_of.push((key, marked.len(), targets));
        }
        let resps = self.strip(ui, "ws_missing_strip", &mut tiles, per_row, tile_w);
        let mut sel_key = sel_key;
        let mut act = None;
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        for (r, (g, (key, n_marked, targets))) in resps.iter().zip(groups.iter().zip(&targets_of)) {
            if r.clicked() || r.secondary_clicked() {
                sel_key = key.clone();
            }
            r.context_menu(|ui| {
                let marked: Vec<(usize, usize)> = targets.iter().filter(|t| pending.get(t.consist, t.pos).is_some()).map(|t| (t.consist, t.pos)).collect();
                if ui.add_enabled(mark && *n_marked > 0, egui::Button::new(tr("Zuweisung entfernen"))).clicked() {
                    act = Some(Act::Unassign(marked));
                    ui.close();
                }
                if ui.button(tr("Blueprint-Pfad kopieren")).clicked() {
                    ui.ctx().copy_text(g.blueprint.path());
                    ui.close();
                }
                if ui.button(tr("Ordner öffnen")).on_hover_text(tr("Ordner des Blueprints öffnen (liegt er in einer .ap-Datei, wird diese markiert; fehlt er, der tiefste vorhandene Ordner)")).clicked() {
                    open_blueprint_folder(index.as_deref(), &assets, &g.blueprint);
                    ui.close();
                }
            });
        }
        st.ed.ws.missing_sel = Some(sel_key.clone());
        ui.add_space(24.0);
        if let Some(g) = groups.iter().find(|g| normalize(&g.blueprint.path()) == sel_key) {
            let t = ReplTarget {
                key: sel_key.clone(),
                old: g.blueprint.clone(),
                kind: g.kind,
                name: self.vehicle_name(&cache, &g.blueprint),
                same: true,
                missing: true,
                selected: g.vehicles,
                insert: None,
                new_at: None,
                scopes: vec![(WsScope::Scenario, replaceable(consists, &g.blueprint, &pending))],
            };
            act = self.replacement_panel(ui, st, &t, mark).or(act);
        }
        act
    }

    /// "Alles vorhanden": no vehicle of the scenario is missing.
    fn nothing_missing(&self, ui: &mut egui::Ui, st: &mut ScenUi, consists: &[ScenarioConsist]) -> Option<Act> {
        let current = self.scen_folder(st).unwrap_or_default();
        let others: Vec<String> = match st.missing_found.lock() {
            Ok(m) => self.scenarios.iter().filter(|s| s.folder != current && m.get(&s.folder).is_some_and(|g| g.as_ref().is_some_and(|g| !g.is_empty()))).map(|s| s.folder.clone()).collect(),
            Err(_) => Vec::new(),
        };
        let mut act = None;
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            theme::icon(ui, Icon::Check, 16.0, OK);
            ui.label(RichText::new(tr("Alles vorhanden")).size(17.0).strong());
            let n: usize = consists.iter().map(|c| c.vehicles.len()).sum();
            ui.label(RichText::new(tf("Alle {} Fahrzeuge sind installiert.", &[&n])).color(MUTED));
            ui.add_space(8.0);
            if !others.is_empty() && ui.add(egui::Button::new(RichText::new(tf("Nächstes Szenario mit Fehlenden ({})", &[&others.len()])).color(ACCENT)).frame(false)).clicked() {
                // the next one after this in the list order of the route, else the first
                let pos = self.scenarios.iter().position(|s| s.folder == current).unwrap_or(0);
                let next = self.scenarios.iter().cycle().skip(pos + 1).take(self.scenarios.len()).find(|s| others.contains(&s.folder)).map(|s| s.folder.clone());
                act = next.map(Act::Open);
            }
        });
        act
    }

    /// View of one train: the strip of its vehicles (equal neighbours folded in long trains), the replacements for the
    /// selected ones; right click on a tile offers the vehicle actions.
    #[allow(clippy::too_many_arguments)]
    fn train_view(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, consists: &[ScenarioConsist], c: &ScenarioConsist, missing: Option<&HashSet<String>>, folder: &str, loose: bool, mark: bool) -> Option<Act> {
        let index = self.index.clone();
        let cache = self.vehicle_cache();
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        st.ed.vehicles_sel.retain(|v| c.vehicles.iter().any(|x| x.pos == *v));
        let pending = st.ed.ws.pend.swaps().clone();
        let is_missing = |bp: &BlueprintRef| missing.is_some_and(|m| m.contains(&normalize(&bp.path())));
        let (per_row, tile_w) = tiles_per_row(ui.available_width(), self.tile_pictures);
        // a train whose order is changed shows every vehicle by itself
        let new_order = pending.scenario().order.get(&c.index).cloned();
        let grouped = should_group(c.vehicles.len(), per_row) && new_order.is_none();
        // head
        let (title, more) = consist_title(c);
        let open = missing.map(|m| open_missing([c], m, &pending)).unwrap_or(0);
        let marked = c.vehicles.iter().filter(|v| pending.is_marked(c.index, v.pos)).count();
        // tiles: runs of equal vehicles (same blueprint, same mark) in long trains
        let keys: Vec<(String, Option<String>, String)> = c.vehicles.iter().map(|v| (normalize(&v.blueprint.path()), if pending.is_deleted(c.index, v.pos) { Some(String::from("\u{0}delete")) } else { pending.get(c.index, v.pos).map(|a| normalize(&a.new.path())) }, format!("{:?}", pending.edit_of(c.index, v.pos).map(|e| (e.flip, &e.number, e.loaded, e.drive, e.copies, &e.add, &e.flip_new, e.drive_new, (!e.add.is_empty()).then_some(v.pos)))))).collect();
        let standing = self.standing_sets(ui, st, &pending, c);
        let mut keys = keys;
        for (n, (_, positions)) in standing.iter().enumerate() {
            for (k, v) in c.vehicles.iter().enumerate() {
                if positions.contains(&v.pos) {
                    keys[k].2.push_str(&format!("#{n}"));
                }
            }
        }
        let unfolded = &st.ed.ws.unfolded;
        let runs = group_runs(&keys, grouped, |r| c.vehicles[r].iter().any(|v| unfolded.contains(&(c.index, v.pos))));
        // the run each unfolded vehicle belongs to, to fold it again on double click
        let folded_runs = group_runs(&keys, grouped, |_| false);
        let deleted = pending.scenario().gone.get(&c.index) == Some(&false);
        let replaced = pending.scenario().replacement(c.index).is_some();
        let locked = deleted || replaced;
        // the marked changes of this train come first: the line is cut when it is long
        let mut stats = String::new();
        for o in pending.scenario().ops.iter().filter(|o| o.consist() == Some(c.index)) {
            let line = crate::scenario_pending::op_line(o);
            stats.push_str(line.split_once(": ").map_or(line.as_str(), |x| x.1));
            stats.push_str(" · ");
        }
        if deleted {
            stats.push_str(&format!("{} · ", tr("wird gelöscht")));
        }
        stats.push_str(&vehicles_text(c.vehicles.len()));
        if runs.len() < c.vehicles.len() {
            stats.push_str(&format!(", {}", tr("gleiche nebeneinander zusammengefasst")));
        }
        if open > 0 {
            stats.push_str(&format!(" · {}", missing_text(open)));
        }
        if marked > 0 {
            stats.push_str(&format!(" · {}", tf("{} vorgemerkt", &[&marked])));
        }
        let hint = c.service.as_ref().map(|sv| format!("{} · {} · {}", sv.class_label(), if sv.destination.is_empty() { "–".to_string() } else { sv.destination.clone() }, ts_core::scenario_consists::hhmm(sv.start_secs)));
        let (save, _) = self.main_head(ui, st, Some(c.index), &title, more, &stats, hint, None);
        if save {
            self.start_save(st, folder, None);
        }
        Self::packed_note(ui, loose);
        ui.add_space(16.0);
        if c.vehicles.is_empty() {
            ui.label(RichText::new(tr("Leer")).color(MUTED));
            return None;
        }
        // what a click on a replacement would change, from the current selection
        let selected: Vec<usize> = st.ed.vehicles_sel.iter().copied().collect();
        let inserting = st.ed.ws.insert == Some(c.index) && mark && !locked;
        let insert_at = inserting.then(|| selected.last().copied().or_else(|| c.vehicles.last().map(|v| v.pos))).flatten().filter(|p| !pending.is_deleted(c.index, *p));
        let insert_target = insert_at.and_then(|p| c.vehicles.iter().find(|v| v.pos == p)).map(|v| ReplTarget {
            same: true,
            key: normalize(&v.blueprint.path()),
            old: v.blueprint.clone(),
            kind: v.kind,
            name: self.vehicle_name(&cache, &v.blueprint),
            missing: false,
            selected: 1,
            insert: Some(v.pos),
            new_at: None,
            scopes: vec![(WsScope::Selection, vec![Target { consist: c.index, pos: v.pos, flipped: v.flipped, old: v.blueprint.clone() }])],
        });
        let replace_target = selected.first().and_then(|p| c.vehicles.iter().find(|v| v.pos == *p)).filter(|_| !locked && !inserting).map(|v0| {
            let scopes = [(WsScope::Selection, Scope::Selected), (WsScope::Train, Scope::SameInConsist), (WsScope::Scenario, Scope::SameInScenario)];
            let key = normalize(&v0.blueprint.path());
            ReplTarget {
                same: selected.iter().all(|p| c.vehicles.iter().any(|v| v.pos == *p && normalize(&v.blueprint.path()) == key)),
                key,
                old: v0.blueprint.clone(),
                kind: v0.kind,
                name: self.vehicle_name(&cache, &v0.blueprint),
                missing: is_missing(&v0.blueprint),
                selected: selected.len(),
                insert: None,
                new_at: None,
                scopes: scopes.iter().filter_map(|(w, s)| {
                    let all: Vec<Target> = vs::swap_targets(consists, c.index, &selected, *s).into_iter().filter(|t| !pending.scenario().locked(t.consist)).collect();
                    // deleted vehicles stay deleted; only a selection of nothing else is replaced anyway
                    let live: Vec<Target> = all.iter().filter(|t| !pending.is_deleted(t.consist, t.pos)).cloned().collect();
                    let targets = if live.is_empty() && *w == WsScope::Selection { all } else { live };
                    (!targets.is_empty()).then_some((*w, targets))
                }).collect(),
            }
        });
        // a selected vehicle that is still to be inserted is replaced like any other
        let new_sel = st.ed.ws.new_sel.filter(|s| s.0 == c.index && mark && !locked);
        let new_target = new_sel.and_then(|(_, pos, j)| {
            let bp = pending.edit_of(c.index, pos)?.add.get(j)?.clone();
            let v = c.vehicles.iter().find(|v| v.pos == pos)?;
            Some(ReplTarget {
                same: true,
                key: normalize(&bp.path()),
                old: bp.clone(),
                kind: if may_drive(&cache, &bp) { VehicleKind::Engine } else { VehicleKind::Wagon },
                name: self.vehicle_name(&cache, &bp),
                missing: false,
                selected: 1,
                insert: None,
                new_at: Some(j),
                scopes: vec![(WsScope::Selection, vec![Target { consist: c.index, pos: v.pos, flipped: v.flipped, old: v.blueprint.clone() }])],
            })
        });
        let target = new_target.or(insert_target).or(replace_target);
        let affected: HashSet<usize> = target.as_ref().map(|t| t.targets(t.scope(&st.ed.ws.scope, &st.ed.vehicles_sel)).iter().filter(|x| x.consist == c.index).map(|x| x.pos).collect()).unwrap_or_default();
        // an inserted vehicle the player is to drive: (anchor position, place in its list)
        let drive_new = c.vehicles.iter().find_map(|v| pending.edit_of(c.index, v.pos).and_then(|e| e.drive_new).map(|j| (v.pos, j)));
        // the locomotive the player will drive after saving
        let marked_drive = c.vehicles.iter().find(|v| pending.edit_of(c.index, v.pos).is_some_and(|e| e.drive)).map(|v| v.pos);
        let driven = (c.is_player && drive_new.is_none()).then(|| marked_drive.or(c.driven)).flatten();
        let tiles: Vec<Tile> = runs
            .iter()
            .map(|r| {
                let vs_ = &c.vehicles[r.clone()];
                let v = &vs_[0];
                let last = &vs_[vs_.len() - 1];
                let bad = is_missing(&v.blueprint);
                let mark = pending.get(c.index, v.pos).map(|a| a.new.clone());
                let class = cache.find(&v.blueprint).map(|x| x.class).unwrap_or_else(|| vc::guess_class(&v.blueprint));
                let top = if vs_.len() > 1 { span_label(v.pos, last.pos) } else { format!("{} · {}", v.pos, class_word(class, v.kind)) };
                let mut tooltip = vec![full_path(&v.blueprint)];
                // marked with its own blueprint: written again without the repaint
                let unpaint = mark.as_ref().is_some_and(|new| normalize(&new.path()) == normalize(&v.blueprint.path()));
                if let (true, Some(skin)) = (unpaint, reskin_of(&st.ed.extras, (c.index, v.pos))) {
                    tooltip.push(tf("Lackierung wird entfernt: {}", &[&full_path(skin)]));
                } else if let Some(new) = &mark {
                    tooltip[0] = full_path(new);
                    tooltip.push(tf("Bisher: {}", &[&full_path(&v.blueprint)]));
                } else if let (true, Some(i)) = (bad, index.as_deref()) {
                    tooltip.push(missing_reason_text(&v.blueprint, i));
                }
                if vs_.len() == 1 && !v.number.is_empty() {
                    tooltip.push(tf("Nummer {}", &[&v.number]));
                }
                // the direction as it will be after saving
                let flip = |x: &ts_core::scenario_consists::ScenarioVehicle| pending.edit_of(c.index, x.pos).is_some_and(|e| e.flip);
                let turned = vs_.iter().filter(|x| x.flipped != flip(x)).count();
                if turned > 0 {
                    tooltip.push(if vs_.len() == 1 { tr("Gedreht") } else { tf("{} von {} gedreht", &[&turned, &vs_.len()]) });
                }
                let note = pending.edit_of(c.index, v.pos).map(|e| edit_note(e, v.flipped));
                if let Some(n) = &note {
                    tooltip.push(tf("Vorgemerkt: {}", &[n]));
                }
                for bp in pending.edit_of(c.index, v.pos).iter().flat_map(|e| &e.add) {
                    tooltip.push(tf("Neu dahinter: {}", &[&self.vehicle_name(&cache, bp)]));
                }
                let player = vs_.iter().any(|x| Some(x.pos) == driven).then(|| marked_drive.is_some());
                if player.is_some() {
                    tooltip.push(tr("Spielerfahrzeug"));
                }
                if vs_.len() > 1 {
                    tooltip.push(tr("Doppelklick klappt auf"));
                } else if grouped && folded_runs.iter().any(|f| f.contains(&r.start) && f.len() > 1) {
                    tooltip.push(tr("Doppelklick klappt zu"));
                }
                Tile {
                    span: vs_.iter().map(|x| x.pos).collect(),
                    top,
                    count: (vs_.len() > 1).then_some(vs_.len()),
                    name: self.vehicle_name(&cache, &v.blueprint),
                    sub: if bad { TileSub::Missing } else { TileSub::Provider(v.blueprint.provider.clone()) },
                    pending: if deleted || pending.is_deleted(c.index, v.pos) { Some(tr("wird gelöscht")) } else { mark.as_ref().map(|n| { let name = if unpaint { tr("ohne Lackierung") } else { self.vehicle_name(&cache, n) }; match &note { Some(e) => format!("{name} · {e}"), None => name } }) },
                    note,
                    missing: bad,
                    selected: vs_.iter().any(|x| st.ed.vehicles_sel.contains(&x.pos)),
                    also: vs_.iter().any(|x| affected.contains(&x.pos)),
                    turned: (turned > 0).then(|| vs_.iter().any(|x| flip(x))),
                    player,
                    bp: mark.clone().unwrap_or_else(|| v.blueprint.clone()),
                    pic: None,
                    tooltip,
                }
            })
            .collect();
        // the vehicles to be inserted stand in the train as tiles of their own: `owner` names the run of each tile,
        // `added` marks a new one by its place in the list of its anchor
        let (mut owner, mut added) = (Vec::new(), Vec::new());
        let mut shown = Vec::new();
        for (k, t) in tiles.into_iter().enumerate() {
            shown.push(t);
            owner.push(k);
            added.push(None);
            let last = &c.vehicles[runs[k].end - 1];
            let at = last.pos;
            for (j, bp) in pending.edit_of(c.index, at).into_iter().flat_map(|e| e.add.iter().enumerate()) {
                let name = self.vehicle_name(&cache, bp);
                // the direction as it will be after saving
                let turned = pending.edit_of(c.index, at).is_some_and(|e| e.new_flipped(last.flipped, j));
                let mut tooltip = vec![full_path(bp), tf("Neu hinter Nr. {}", &[&at])];
                if turned {
                    tooltip.push(tr("Gedreht"));
                }
                shown.push(Tile {
                    span: vec![at],
                    top: tr("neu"),
                    count: None,
                    name: name.clone(),
                    sub: TileSub::Provider(bp.provider.clone()),
                    pending: None,
                    note: Some(tr("wird eingefügt")),
                    missing: false,
                    selected: st.ed.ws.new_sel == Some((c.index, at, j)),
                    also: false,
                    turned: turned.then_some(true),
                    player: (drive_new == Some((at, j))).then_some(true),
                    bp: bp.clone(),
                    pic: None,
                    tooltip,
                });
                owner.push(k);
                added.push(Some(j));
            }
        }
        // what each tile stands for, and the tiles in the new order
        let items: Vec<ts_core::scenario_marks::Item> = owner.iter().zip(&added).map(|(k, j)| match j {
            Some(j) => (c.vehicles[runs[*k].end - 1].pos, j + 1),
            None => (c.vehicles[runs[*k].start].pos, 0),
        }).collect();
        let mut show: Vec<usize> = (0..shown.len()).collect();
        if let Some(order) = &new_order {
            show = ts_core::scenario_marks::arrange(&items, order).iter().filter_map(|i| items.iter().position(|x| x == i)).collect();
        }
        let mut shown: Vec<Option<Tile>> = shown.into_iter().map(Some).collect();
        let mut tiles: Vec<Tile> = show.iter().filter_map(|i| shown[*i].take()).collect();
        let owner: Vec<usize> = show.iter().map(|i| owner[*i]).collect();
        let added: Vec<Option<usize>> = show.iter().map(|i| added[*i]).collect();
        let items: Vec<ts_core::scenario_marks::Item> = show.iter().map(|i| items[*i]).collect();
        if new_order.is_some() {
            for (n, t) in tiles.iter_mut().enumerate() {
                if added[n].is_none() {
                    let v = &c.vehicles[runs[owner[n]].start];
                    let class = cache.find(&v.blueprint).map(|x| x.class).unwrap_or_else(|| vc::guess_class(&v.blueprint));
                    t.top = format!("{} · {}", n + 1, class_word(class, v.kind));
                }
            }
        }
        if let Some(positions) = crate::scenario_sets_view::name_chips(ui, &standing) {
            st.ed.ws.new_sel = None;
            st.ed.vehicle_anchor = positions.first().copied();
            st.ed.vehicles_sel = positions.into_iter().collect();
        }
        let resps = self.strip(ui, &format!("ws_strip_{}", c.index), &mut tiles, per_row, tile_w);
        let spans: Vec<Option<Vec<usize>>> = tiles.iter().zip(&added).map(|(t, j)| j.is_none().then(|| t.span.clone())).collect();
        crate::scenario_sets_view::paint_frames(ui, &resps, &spans, &standing);
        if let Some((from, to)) = crate::vehicle_tiles::dropped(ui, &resps).filter(|_| mark && !locked) {
            // a folded run moves as one
            let of = |k: usize| -> Vec<ts_core::scenario_marks::Item> {
                match added[k] {
                    Some(_) => vec![items[k]],
                    None => c.vehicles[runs[owner[k]].clone()].iter().map(|v| (v.pos, 0)).collect(),
                }
            };
            let moved = of(from);
            let mut new: Vec<_> = (0..items.len()).filter(|k| *k != from).flat_map(of).collect();
            let at = (to..items.len()).find(|k| *k != from).and_then(|k| new.iter().position(|i| *i == of(k)[0])).unwrap_or(new.len());
            new.splice(at..at, moved);
            // the order of the file again is no change
            let mut natural = new.clone();
            natural.sort_unstable();
            let (consist, signature) = (c.index, ts_core::scenario_marks::signature(c));
            st.ed.ws.pend.change(None, |m| {
                if new == natural {
                    m.order.remove(&consist);
                } else {
                    m.order.insert(consist, new);
                    m.expect.entry(consist).or_insert(signature);
                }
            });
            return None;
        }
        let mods = ui.input(|i| i.modifiers);
        let order: Vec<usize> = c.vehicles.iter().map(|v| v.pos).collect();
        let mut act = None;
        let mut click: Option<(usize, Modifiers)> = None;
        let mut toggle: Option<usize> = None;
        let mut select_same: Option<String> = None;
        for (k, (r, t)) in resps.iter().zip(&tiles).enumerate() {
            if r.clicked() {
                click = Some((k, mods));
            }
            if r.double_clicked() && added[k].is_none() {
                toggle = Some(owner[k]);
            }
            if r.secondary_clicked() && !t.span.iter().all(|p| st.ed.vehicles_sel.contains(p)) {
                click = Some((k, Modifiers::NONE));
            }
            if let Some(j) = added[k] {
                let at = t.span[0];
                let can_drive = c.is_player && may_drive(&cache, &t.bp);
                r.context_menu(|ui| {
                    if ui.add_enabled(mark, egui::Button::new(tr("Drehen"))).clicked() {
                        act = Some(Act::InsertFlip(c.index, at, j));
                        ui.close();
                    }
                    if ui.add_enabled(mark && can_drive, egui::Button::new(tr("Als gefahrene Lok setzen"))).clicked() {
                        act = Some(Act::InsertDrive(c.index, at, j));
                        ui.close();
                    }
                    if ui.add_enabled(mark, egui::Button::new(RichText::new(tr("Entfernen")).color(BAD))).clicked() {
                        act = Some(Act::InsertRemove(c.index, at, j));
                        ui.close();
                    }
                });
                continue;
            }
            let v = &c.vehicles[runs[owner[k]].start];
            r.context_menu(|ui| {
                let one = st.ed.vehicles_sel.len() <= 1;
                let marked: Vec<(usize, usize)> = st.ed.vehicles_sel.iter().filter(|p| pending.is_marked(c.index, **p)).map(|p| (c.index, *p)).collect();
                if ui.add_enabled(mark && !marked.is_empty(), egui::Button::new(tr("Vormerkung entfernen"))).clicked() {
                    act = Some(Act::Unassign(marked));
                    ui.close();
                }
                if ui.button(tr("Alle gleichen auswählen")).on_hover_text(tr("Wählt alle Fahrzeuge dieses Zugs mit demselben Blueprint.")).clicked() {
                    select_same = Some(normalize(&v.blueprint.path()));
                    ui.close();
                }
                // the details are read from the file, which does not hold a replacing train yet
                if !replaced {
                    crate::scenario_details_view::vehicle_menu_details(ui, st, c, v);
                }
                if ui.button(tr("Blueprint-Pfad kopieren")).clicked() {
                    ui.ctx().copy_text(v.blueprint.path());
                    ui.close();
                }
                if ui.button(tr("Ordner öffnen")).on_hover_text(tr("Ordner des Blueprints öffnen (liegt er in einer .ap-Datei, wird diese markiert; fehlt er, der tiefste vorhandene Ordner)")).clicked() {
                    open_blueprint_folder(index.as_deref(), &assets, &v.blueprint);
                    ui.close();
                }
                if ui.add_enabled(mark && !locked, egui::Button::new(tr("Durch Verband ersetzen …"))).clicked() {
                    st.ed.ws.sets.request = Some((Some(c.index), crate::scenario_sets_view::Mode::Selection));
                    ui.close();
                }
                crate::scenario_sets_view::save_set_entry(ui, st, c.index, true);
                ui.separator();
                let doomed_one = st.ed.vehicles_sel.first().is_some_and(|p| pending.is_deleted(c.index, *p));
                ui.add_enabled_ui(mark && !locked && one && !doomed_one, |ui| {
                    if ui.button(tr("Drehen")).on_hover_text(tr("Kippt nur <Flipped> des Fahrzeugs.")).clicked() {
                        act = Some(Act::Train(Train::Flip));
                        ui.close();
                    }
                    if ui.button(tr("Nummer ändern …")).clicked() {
                        let number = pending.edit_of(c.index, v.pos).and_then(|e| e.number.clone()).unwrap_or_else(|| v.number.clone());
                        st.ed.dialog = Some(Dialog::Train(Train::Number(number)));
                        ui.close();
                    }
                    if ui.button(tr("Fahrzeug dahinter einfügen …")).clicked() {
                        st.ed.ws.insert = Some(c.index); if let Some((_, pos, _)) = st.ed.ws.new_sel.take() { st.ed.vehicles_sel = [pos].into(); }
                        ui.close();
                    }
                    if ui.button(tr("Duplizieren")).on_hover_text(tr("Fügt eine wörtliche Kopie des Fahrzeugs direkt dahinter ein, nur die UniqueNumber ist neu. Position und d:ids bleiben unverändert.")).clicked() {
                        act = Some(Act::Train(Train::Duplicate));
                        ui.close();
                    }
                    let mut load = None;
                    crate::scenario_editor_consists::vehicle_menu_load(ui, &mut load);
                    if let Some(t) = load {
                        act = Some(Act::Train(t));
                    }
                    let replacement = pending.get(c.index, v.pos).map(|a| may_drive(&cache, &a.new));
                    crate::scenario_editor_consists::vehicle_menu_more(ui, st, c, v, replacement);
                });
                let doomed: Vec<(usize, usize, BlueprintRef)> = c.vehicles.iter().filter(|x| st.ed.vehicles_sel.contains(&x.pos) && !pending.is_deleted(c.index, x.pos)).map(|x| (c.index, x.pos, x.blueprint.clone())).collect();
                let tip = tr("Das Fahrzeug bleibt bis „Speichern“ in der Datei; Strg+Z nimmt die Vormerkung zurück.");
                if ui.add_enabled(mark && !locked && !doomed.is_empty(), egui::Button::new(RichText::new(tr("Zum Löschen vormerken")).color(BAD))).on_hover_text(tip).clicked() {
                    act = Some(Act::Delete(doomed));
                    ui.close();
                }
                // the replacement counts for all equal ones by default; deleting them all is its own, named entry
                let key = normalize(&v.blueprint.path());
                let equal: Vec<(usize, usize, BlueprintRef)> = c.vehicles.iter().filter(|x| normalize(&x.blueprint.path()) == key && !pending.is_deleted(c.index, x.pos)).map(|x| (c.index, x.pos, x.blueprint.clone())).collect();
                if one && equal.len() > 1 && ui.add_enabled(mark && !locked, egui::Button::new(RichText::new(tf("Alle {} gleichen zum Löschen vormerken", &[&equal.len()])).color(BAD))).clicked() {
                    act = Some(Act::Delete(equal));
                    ui.close();
                }
            });
        }
        if let Some((k, m)) = click {
            match added[k] {
                Some(j) => {
                    st.ed.ws.new_sel = Some((c.index, tiles[k].span[0], j));
                    st.ed.ws.insert = None;
                    st.ed.vehicles_sel.clear();
                }
                None => {
                    st.ed.ws.new_sel = None;
                    select_span(&mut st.ed.vehicles_sel, &mut st.ed.vehicle_anchor, &order, &tiles[k].span, m);
                }
            }
        }
        if let Some(k) = toggle {
            let start = runs[k].start;
            if runs[k].len() > 1 {
                st.ed.ws.unfolded.extend(c.vehicles[runs[k].clone()].iter().map(|v| (c.index, v.pos)));
            } else if let Some(f) = folded_runs.iter().find(|f| f.contains(&start) && f.len() > 1) {
                for v in &c.vehicles[f.clone()] {
                    st.ed.ws.unfolded.remove(&(c.index, v.pos));
                }
            }
        }
        if let Some(k) = select_same {
            st.ed.vehicles_sel = c.vehicles.iter().filter(|v| normalize(&v.blueprint.path()) == k).map(|v| v.pos).collect();
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if !inserting && ui.add_enabled(mark && !locked, egui::Button::new(tr("+ Fahrzeug hinzufügen"))).on_hover_text(tr("Fügt ein beliebiges Fahrzeug hinter dem gewählten ein, ohne Auswahl am Zugende.")).clicked() {
                st.ed.ws.insert = Some(c.index); if let Some((_, pos, _)) = st.ed.ws.new_sel.take() { st.ed.vehicles_sel = [pos].into(); }
            }
            if ui.add_enabled(mark && !locked, egui::Button::new(RichText::new(tr("Durch Verband ersetzen …")).color(crate::scenario_sets_view::VIOLET))).on_hover_text(tr("Ersetzt die gewählten Fahrzeuge, den Zug oder mehrere Züge durch einen Verband.")).clicked() {
                let mode = if st.ed.vehicles_sel.is_empty() { crate::scenario_sets_view::Mode::Train } else { crate::scenario_sets_view::Mode::Selection };
                st.ed.ws.sets.request = Some((Some(c.index), mode));
            }
        });
        ui.add_space(12.0);
        match &target {
            Some(t) => act = self.replacement_panel(ui, st, t, mark).or(act),
            None if inserting => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Hinter einem zum Löschen vorgemerkten Fahrzeug lässt sich nichts einfügen.")).color(MUTED));
                    if ui.button(tr("Fertig")).clicked() {
                        act = Some(Act::InsertDone);
                    }
                });
            }
            None if locked => {
                ui.label(RichText::new(tr("Dieser Zug wird beim Speichern ersetzt oder gelöscht; seine Fahrzeuge lassen sich erst danach ändern.")).color(MUTED));
            }
            None => {
                ui.label(RichText::new(tr("Wähle oben ein Fahrzeug, um es zu ersetzen.")).color(MUTED));
            }
        }
        act
    }

    /// A click on a replacement: marks `new` for `targets` (one undo step); in the view of all missing ones the
    /// selection moves on to the next blueprint without a mark.
    /// Tells the marks what kind `new` is, so that their dry run can tell a locomotive from a wagon.
    fn know_vehicle(&self, st: &mut ScenUi, new: &BlueprintRef) {
        if let Some(kind) = known_kind(&self.vehicle_cache(), new) {
            st.ed.ws.pend.know(new, kind);
        }
    }

    fn ws_assign(&mut self, st: &mut ScenUi, targets: Vec<Target>, new: BlueprintRef) {
        self.know_vehicle(st, &new);
        let repainted = repainted(&st.ed.extras, &targets);
        st.ed.ws.pend.mark(&targets, &new, &repainted);
        if st.ed.consist_sel.is_some() {
            return;
        }
        let (Some(groups), Some(consists)) = (&st.ed.missing, &st.ed.consists) else { return };
        let pending = st.ed.ws.pend.swaps();
        let open = |g: &&vs::MissingGroup| vs::targets_using(consists, &g.blueprint).iter().any(|t| !pending.is_resolved(t.consist, t.pos));
        let at = st.ed.ws.missing_sel.as_ref().and_then(|k| groups.iter().position(|g| normalize(&g.blueprint.path()) == *k)).unwrap_or(0);
        if let Some(g) = groups.iter().skip(at + 1).chain(groups.iter().take(at)).find(open) {
            st.ed.ws.missing_sel = Some(normalize(&g.blueprint.path()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_says_how_a_vehicle_will_stand() {
        let e = ts_core::swap_plan::Edit { flip: true, ..Default::default() };
        assert_eq!((edit_note(&e, false), edit_note(&e, true)), (tr("gedreht"), tr("nicht mehr gedreht")));
    }
    use crate::vehicle_tiles::TILE_MIN;

    fn bp(id: &str) -> BlueprintRef {
        BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }
    }

    #[test]
    fn tiles_fill_the_row() {
        // 8 tiles of at least 96 fit into 830, 6 with pictures
        assert_eq!(tiles_per_row(830.0, true).0, 6);
        let (n, w) = tiles_per_row(830.0, false);
        assert_eq!(n, 8);
        assert!(w >= TILE_MIN && (n as f32 * w + (n - 1) as f32 * GAP) <= 830.01, "{w}");
        // wide windows get more tiles, not wider ones; at least one per row
        let (n, w) = tiles_per_row(2000.0, false);
        assert!(n == 19 && w < TILE_MIN + GAP, "{n} {w}");
        assert_eq!(tiles_per_row(50.0, false), (1, 50.0));
        // the 8-vehicle train stays ungrouped, the long one folds
        assert!(!should_group(8, 8));
        assert!(should_group(32, 8));
    }

    #[test]
    fn equal_neighbours_fold_into_runs() {
        let keys = ["loco", "a", "a", "a", "b", "loco", "a", "a"];
        assert_eq!(group_runs(&keys, true, |_| false), vec![0..1, 1..4, 4..5, 5..6, 6..8]);
        // not grouped: one tile each
        assert_eq!(group_runs(&keys, false, |_| false).len(), keys.len());
        // an unfolded run (the one holding vehicle 2) is shown one by one, the others stay folded
        assert_eq!(group_runs(&keys, true, |r| r.contains(&2)), vec![0..1, 1..2, 2..3, 3..4, 4..5, 5..6, 6..8]);
        // a mark in the middle splits it: what is left of it stays open
        let split = ["a", "a", "gone", "a", "a"];
        assert_eq!(group_runs(&split, true, |r| [0, 1, 2, 3, 4].iter().any(|k| r.contains(k))).len(), 5);
        assert!(group_runs::<&str>(&[], true, |_| false).is_empty());
        assert_eq!(span_label(5, 10), "5–10");
        assert_eq!(span_label(3, 3), "3");
    }

    #[test]
    fn trains_with_missing_vehicles_come_first() {
        let (missing, complete) = train_order(&[(1, 4), (2, 0), (3, 7), (4, 0), (5, 5), (11, 2), (14, 1), (7, 6), (6, 0)]);
        assert_eq!(missing, vec![3, 7, 5, 1, 11, 14]);
        assert_eq!(complete, vec![2, 4, 6]);
        // equal counts keep the number order
        assert_eq!(train_order(&[(9, 2), (3, 2)]).0, vec![3, 9]);
    }

    #[test]
    fn labels_are_readable() {
        let b = bp("RailVehicles\\Coaches\\NS_ICR\\nsicr2de.xml");
        assert_eq!(readable_name(Some("NS ICR B10 bin"), &b), "NS ICR B10 bin");
        assert_eq!(readable_name(Some("  "), &b), "nsicr2de");
        assert_eq!(readable_name(None, &bp("RailVehicles/x/NS 1700.XML")), "NS 1700");
        assert_eq!(class_word(VehicleClass::ElectricLoco, VehicleKind::Engine), "E-Lok");
        assert_eq!(class_word(VehicleClass::PassengerCoach, VehicleKind::Wagon), "Wagen");
        assert_eq!(class_word(VehicleClass::Unknown, VehicleKind::Engine), "Lok");
        assert_eq!(class_word(VehicleClass::Unknown, VehicleKind::Unknown), "Fahrzeug");
        assert_eq!(missing_text(1), "1 fehlt");
        assert_eq!(missing_text(7), "7 fehlen");
        assert_eq!(vehicles_text(1), "1 Fahrzeug");
        assert_eq!(vehicles_text(32), "32 Fahrzeuge");
    }

    #[test]
    fn arrow_keys_step_over_choosable_rows() {
        // rows 0 and 3 cannot be chosen (a note, a section head)
        let can = [false, true, true, false, true];
        // nothing highlighted yet: down starts at the first, up at the last choosable row
        assert_eq!(step_index(&can, None, 1), Some(1));
        assert_eq!(step_index(&can, None, -1), Some(4));
        // the head in between is skipped
        assert_eq!(step_index(&can, Some(2), 1), Some(4));
        assert_eq!(step_index(&can, Some(4), -1), Some(2));
        // both ends stop, no wrap
        assert_eq!(step_index(&can, Some(4), 1), Some(4));
        assert_eq!(step_index(&can, Some(1), -1), Some(1));
        // from a row that cannot be chosen: the next one in that direction
        assert_eq!(step_index(&can, Some(3), 1), Some(4));
        assert_eq!(step_index(&can, Some(3), -1), Some(2));
        assert_eq!(step_index(&can, Some(0), -1), Some(1));
        // an index past the end (the rows got shorter) starts again
        assert_eq!(step_index(&can, Some(9), 1), Some(1));
        // nothing to choose
        assert_eq!(step_index(&[false, false], Some(0), 1), None);
        assert_eq!(step_index(&[], None, -1), None);
    }

    #[test]
    fn the_highlighted_row_scrolls_into_view() {
        // view of 320 (8 rows of 40) at the top: row 3 is visible, row 9 scrolls so it is the last one shown
        assert_eq!(scroll_into_view(0.0, 320.0, 120.0, 40.0), 0.0);
        assert_eq!(scroll_into_view(0.0, 320.0, 360.0, 40.0), 80.0);
        // scrolled down, row 1 comes back to the top
        assert_eq!(scroll_into_view(200.0, 320.0, 40.0, 40.0), 40.0);
    }

    #[test]
    fn tiles_select_their_whole_run() {
        let order: Vec<usize> = (1..=10).collect();
        let (mut sel, mut anchor) = (BTreeSet::new(), None);
        // a click on the run 5–10 selects all of it
        select_span(&mut sel, &mut anchor, &order, &[5, 6, 7, 8, 9, 10], Modifiers::NONE);
        assert_eq!(sel.iter().copied().collect::<Vec<_>>(), vec![5, 6, 7, 8, 9, 10]);
        assert_eq!(anchor, Some(5));
        // Ctrl adds a single tile, and takes a whole run away again
        select_span(&mut sel, &mut anchor, &order, &[1], Modifiers::COMMAND);
        assert!(sel.contains(&1) && sel.len() == 7);
        select_span(&mut sel, &mut anchor, &order, &[5, 6, 7, 8, 9, 10], Modifiers::COMMAND);
        assert_eq!(sel.iter().copied().collect::<Vec<_>>(), vec![1]);
        // Shift from the anchor to the far end of the clicked run
        select_span(&mut sel, &mut anchor, &order, &[2], Modifiers::NONE);
        select_span(&mut sel, &mut anchor, &order, &[5, 6, 7], Modifiers::SHIFT);
        assert_eq!(sel.iter().copied().collect::<Vec<_>>(), vec![2, 3, 4, 5, 6, 7]);
        // backwards
        select_span(&mut sel, &mut anchor, &order, &[8], Modifiers::NONE);
        select_span(&mut sel, &mut anchor, &order, &[3, 4], Modifiers::SHIFT);
        assert_eq!(sel.iter().copied().collect::<Vec<_>>(), vec![3, 4, 5, 6, 7, 8]);
    }
}
