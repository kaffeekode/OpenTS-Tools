//! The marks of the open scenario: every change (vehicles, trains, all trains, `ScenarioProperties.xml`) is only
//! marked (`ts_core::swap_plan::PendingSwaps`); the head of the workspace then offers "Speichern (n)" (one write of
//! both files on a background thread, Strg+S) and "Verwerfen"; Strg+Z takes the last mark back.
//!
//! Leaving the scenario (back, next scenario), choosing another route or navigation tab, and closing the window are
//! requests ([`Leave`]) handled once per frame by [`App::scenario_guard`]: with marks it asks "Änderungen speichern?"
//! first; while a save runs the request waits for its end, so the result and its undo copy are never lost.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{dialog, poll_slot, to_msg, Page, ScenUi, Slot};
use crate::scenario_vehicle_swap::SaveDone;
use crate::theme::{self, *};
use std::sync::atomic::{AtomicUsize, Ordering};
use ts_core::scenario_consists::VehicleKind;
use ts_core::route::BlueprintRef;
use ts_core::scenario_consists::ScenarioConsist;
use ts_core::scenario_marks::{ScenarioMarks, TrainOp};
use ts_core::scenario_props as sp;
use ts_core::set_replace::{self as sr, AffectedOrders};
use std::collections::BTreeSet;
use ts_core::swap_plan::{self as plan, MissingWant, PendingSwaps};
use ts_core::vehicle_cache::{Usage, VehicleCache};
use ts_core::vehicle_swap::Target;

/// A way of leaving the open scenario.
pub(crate) enum Leave {
    /// Back to the scenario list.
    Back,
    /// Open another scenario of the route.
    Open(String),
    Route(RouteInfo),
    Nav(Tab),
    Close,
}

/// A save running on its thread.
struct Saving {
    folder: String,
    slot: Option<Slot<SaveDone>>,
    /// Blueprints read so far, of `total`.
    read: Arc<AtomicUsize>,
    total: usize,
    /// Where to go once it is written.
    after: Option<Leave>,
}

/// The marks of the open scenario and what is waiting on them.
#[derive(Default)]
pub(crate) struct PendingUi {
    swaps: PendingSwaps,
    /// Counts every change of `swaps` (for results computed from them).
    generation: u64,
    /// A leave request of this frame.
    leave: Option<Leave>,
    /// The leave request "Änderungen speichern?" asks about.
    asking: Option<Leave>,
    confirm_discard: bool,
    /// A write failed and the files could not be put back: nothing is written until "Rückgängig" restored them.
    pub(crate) broken: bool,
    saving: Option<Saving>,
    /// The message of the last failed save: "Erneut versuchen" in the message bar.
    retry: Option<String>,
    /// The driver instructions the marks break, and what that was worked out for: `generation` and the scenario text.
    orders: Option<(u64, Arc<String>, Option<AffectedOrders>)>,
}

impl PendingUi {
    pub(crate) fn swaps(&self) -> &PendingSwaps {
        &self.swaps
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Looks the marks over again (when they or the scenario text `xml` changed) for driver instructions they break.
    pub(crate) fn check_orders(&mut self, xml: &Arc<String>) {
        if self.orders.as_ref().is_some_and(|(g, x, _)| *g == self.generation && Arc::ptr_eq(x, xml)) {
            return;
        }
        let found = (!self.swaps.is_empty() && !xml.is_empty()).then(|| sr::broken_orders(&self.swaps, xml)).flatten();
        self.orders = Some((self.generation, xml.clone(), found));
    }

    /// The driver instructions the marks would break (as of the last [`PendingUi::check_orders`]).
    pub(crate) fn broken_orders(&self) -> Option<&AffectedOrders> {
        self.orders.as_ref().filter(|(g, ..)| *g == self.generation && !self.swaps.is_empty()).and_then(|o| o.2.as_ref())
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// A window of the pending swaps is open (its keys belong to it).
    pub(crate) fn modal_open(&self) -> bool {
        self.asking.is_some() || self.confirm_discard
    }

    pub(crate) fn request(&mut self, l: Leave) {
        self.leave = Some(l);
    }

    /// Marks `new`, picked by the user, for `targets` (one undo step, see [`PendingSwaps::pick`]); `repainted` = the
    /// vehicles with a repaint. Returns the number of vehicles that changed.
    pub(crate) fn mark(&mut self, targets: &[Target], new: &BlueprintRef, repainted: &BTreeSet<(usize, usize)>) -> usize {
        self.changed(|s| s.pick(targets, new, repainted))
    }

    /// Notes what kind a vehicle is that is to come in (for the dry run of the marks).
    pub(crate) fn know(&mut self, blueprint: &BlueprintRef, kind: VehicleKind) {
        self.swaps.know(blueprint, kind);
    }

    /// Removes the marks of these vehicles (consist, position), as one undo step.
    pub(crate) fn unmark(&mut self, keys: &[(usize, usize)]) -> usize {
        self.changed(|s| s.unassign(keys))
    }

    /// Marks these vehicles for deletion (one undo step). Returns the number newly marked.
    pub(crate) fn mark_delete(&mut self, vehicles: &[(usize, usize, BlueprintRef)]) -> usize {
        self.changed(|s| s.delete(vehicles))
    }

    /// Marks a change of one vehicle that keeps it in its place (flip, number, load, driven loco, copy).
    pub(crate) fn mark_edit(&mut self, consist: usize, pos: usize, blueprint: &BlueprintRef, f: impl FnOnce(&mut plan::Edit)) -> usize {
        self.changed(|s| s.edit(consist, pos, blueprint, f))
    }

    /// Marks a train action, a deletion or a value of the scenario (see [`PendingSwaps::change`]).
    pub(crate) fn change(&mut self, tag: Option<&str>, f: impl FnOnce(&mut ScenarioMarks)) -> usize {
        self.changed(|s| s.change(tag, f))
    }

    /// Takes every mark of one train back.
    pub(crate) fn forget_train(&mut self, consist: usize) -> usize {
        self.changed(|s| s.forget_train(consist))
    }

    /// Takes over marks that were made from these with one further undo step (a train set put in).
    pub(crate) fn adopt(&mut self, marks: PendingSwaps) {
        self.changed(|s| {
            let added = usize::from(marks.step_count() > s.step_count());
            *s = marks;
            added
        });
    }

    /// Takes the last mark back. False when there is none.
    pub(crate) fn undo(&mut self) -> bool {
        self.changed(|s| usize::from(s.undo_last())) > 0
    }

    /// Marks the sure suggestions for the missing blueprints (`swap_plan::auto_assign`); returns how many blueprints
    /// got one.
    pub(crate) fn suggest(&mut self, consists: &[ScenarioConsist], missing: &[MissingWant], cache: &VehicleCache, usage: &Usage) -> usize {
        let mut n = 0;
        self.changed(|s| {
            let entered = plan::auto_assign(s, consists, missing, cache, usage);
            for (_, new, _) in &entered {
                if let Some(kind) = crate::scenario_workspace::known_kind(cache, new) {
                    s.know(new, kind);
                }
            }
            n = entered.len();
            n
        });
        n
    }

    fn changed(&mut self, f: impl FnOnce(&mut PendingSwaps) -> usize) -> usize {
        let n = f(&mut self.swaps);
        if n > 0 {
            self.generation += 1;
        }
        n
    }

    fn discard(&mut self) {
        self.swaps.clear();
        self.generation += 1;
    }

    /// "Erneut versuchen" belongs to the shown message `msg`.
    pub(crate) fn can_retry(&self, msg: &str) -> bool {
        !self.swaps.is_empty() && self.retry.as_deref() == Some(msg)
    }
}

/// The warning about driver instructions that marks or swaps would break: each order with its place and train.
pub(crate) fn orders_warning(lost: &AffectedOrders, file: &[ScenarioConsist]) -> String {
    format!("⚠ {}", crate::scenario_sets_view::orders_text(lost, file))
}

/// `+0:10:00` style text of a shift in seconds.
pub(crate) fn delta_text(secs: i64) -> String {
    let a = secs.unsigned_abs();
    format!("{}{}:{:02}:{:02}", if secs < 0 { '−' } else { '+' }, a / 3600, a / 60 % 60, a % 60)
}

/// One marked train action in words.
pub(crate) fn op_line(op: &TrainOp) -> String {
    match op {
        TrainOp::Rename { consist, name } => tf("Zug {}: Name «{}»", &[consist, name]),
        TrainOp::StartTime { consist, secs } => tf("Zug {}: Startzeit {}", &[consist, &sp::format_clock(*secs as f32)]),
        TrainOp::Trigger { consist, metres } => tf("Zug {}: Startabstand {} m", &[consist, metres]),
        TrainOp::Class { consist, class } => tf("Zug {}: Service Class {}", &[consist, class]),
        TrainOp::Stop { consist, stop, .. } => tf("Zug {}: Zeiten von Halt {} geändert", &[consist, &(stop + 1)]),
        TrainOp::Player { consist } => tf("Zug {}: wird Spielerzug", &[consist]),
        TrainOp::Replace { consist, from, .. } => tf("Zug {}: ersetzt durch Consist aus «{}»", &[consist, from]),
        TrainOp::Insert { name, .. } => tf("Consist «{}» einfügen", &[name]),
        TrainOp::LoadAll { on: true } => tr("Alle Wagen beladen"),
        TrainOp::LoadAll { on: false } => tr("Alle Wagen entladen"),
        TrainOp::Shift { secs, .. } => tf("Startzeiten aller Züge {}", &[&delta_text(*secs)]),
        TrainOp::EditTrains { player_only, secs, speed } => {
            let mut what = Vec::new();
            if let Some(s) = secs {
                what.push(delta_text(*s as i64));
            }
            if let Some(v) = speed {
                what.push(tf("{} mph", &[&format!("{:.0}", v * 2.24)]));
            }
            let who = tr(if *player_only { "Spielerzug" } else { "Alle Züge" });
            format!("{who}: {}", what.join(", "))
        }
    }
}

/// What "Speichern (n)" will write, one line per change (vehicles in one line).
pub(crate) fn pending_lines(p: &PendingSwaps) -> Vec<String> {
    let mut out = Vec::new();
    if p.vehicles() > 0 {
        out.push(tf("{} Fahrzeuge (Tausch, Änderungen, Löschen)", &[&p.vehicles()]));
    }
    let m = p.scenario();
    out.extend(m.ops.iter().map(op_line));
    out.extend(m.gone.iter().map(|(c, only_empty)| if *only_empty { tf("Zug {}: leer, wird gelöscht", &[c]) } else { tf("Zug {}: wird gelöscht", &[c]) }));
    let pr = &m.props;
    let fields: Vec<String> = [
        (!pr.names.is_empty(), "Namen"),
        (pr.description.is_some(), "Beschreibung"),
        (pr.briefing.is_some(), "Briefing"),
        (pr.author.is_some(), "Autor"),
        (pr.duration.is_some(), "Dauer"),
        (pr.day.is_some() || pr.month.is_some() || pr.year.is_some(), "Datum"),
        (pr.start.is_some(), "Startzeit"),
        (pr.season.is_some(), "Jahreszeit"),
        (pr.weather.is_some(), "Wetter"),
        (pr.class.is_some(), "Szenario-Klasse"),
    ]
    .into_iter()
    .filter(|x| x.0)
    .map(|x| tr(x.1))
    .collect();
    if !fields.is_empty() {
        out.push(tf("Eigenschaften: {}", &[&fields.join(", ")]));
    }
    out
}

/// The save controls at the right of the workspace head, laid out right to left: while a save runs its spinner and
/// step; with marks the one primary button "Speichern (n)" (hover: what it writes) and a quiet "Verwerfen"; else
/// nothing. Returns true for "Speichern".
pub(crate) fn save_controls(ui: &mut egui::Ui, p: &mut PendingUi) -> bool {
    ui.spacing_mut().item_spacing.x = 8.0;
    if let Some(s) = &p.saving {
        let read = s.read.load(Ordering::Relaxed);
        let step = if read < s.total { tf("Blueprints lesen ({}/{})", &[&(read + 1), &s.total]) } else { tr("Dateien schreiben und prüfen") };
        ui.label(RichText::new(tf("Wird gespeichert … {}", &[&step])).color(MUTED).size(12.5));
        ui.add(egui::Spinner::new().size(16.0));
        return false;
    }
    if p.swaps.is_empty() {
        return false;
    }
    let text = tf("Speichern ({})", &[&p.swaps.changes()]);
    let save = ui.add(egui::Button::new(RichText::new(text).color(egui::Color32::WHITE).strong()).fill(PRIMARY).min_size(egui::vec2(0.0, 32.0)));
    let lines = pending_lines(&p.swaps);
    let clicked = save
        .on_hover_ui(|ui| {
            for l in lines.iter().take(20) {
                ui.label(l);
            }
            if lines.len() > 20 {
                ui.label(tf("… und {} weitere", &[&(lines.len() - 20)]));
            }
            ui.label(RichText::new(tr("Strg+S – schreibt alle Vormerkungen; vorher wird eine nummerierte Sicherung angelegt")).color(MUTED).size(12.0));
        })
        .clicked();
    if ui.add(egui::Button::new(RichText::new(tr("Verwerfen …")).color(MUTED)).frame(false)).on_hover_text(tr("Alle Vormerkungen verwerfen; die Dateien bleiben unverändert. Strg+Z nimmt nur die letzte zurück.")).clicked() {
        p.confirm_discard = true;
    }
    if !p.swaps.groups().is_empty() {
        crate::scenario_vehicle_swap::numbers_checkbox(ui);
    }
    if p.broken_orders().is_some() {
        ui.label(RichText::new(tr("⚠ Fahraufträge betroffen")).color(WARN).strong()).on_hover_text(tr("Die Einzelheiten stehen unten. Speichern ist trotzdem möglich."));
    }
    clicked
}

impl App {
    /// Asks to leave the open scenario (see [`Leave`]); handled at the end of the frame.
    pub(crate) fn ask_leave(&mut self, l: Leave) {
        self.scen.ed.ws.pend.request(l);
    }

    /// Starts writing the marks of `folder` on a thread; `after` is where to go once written.
    pub(crate) fn start_save(&self, st: &mut ScenUi, folder: &str, after: Option<Leave>) {
        if st.ed.ws.pend.saving.is_some() || st.ed.ws.pend.swaps.is_empty() {
            return;
        }
        if let Some(field) = st.ed.invalid_field() {
            st.ed.msg = Some((tf("Nicht gespeichert: ungültige Eingabe im Feld «{}» (Eigenschaften).", &[&field]), false));
            return;
        }
        if st.ed.ws.pend.broken {
            st.ed.msg = Some((tr("Erst mit „Rückgängig“ (Strg+Z) den Stand vor dem fehlgeschlagenen Speichern wiederherstellen."), false));
            return;
        }
        let p = &mut st.ed.ws.pend;
        let jobs = p.swaps.jobs();
        let deletes = p.swaps.deletions();
        let edits = p.swaps.edit_list();
        let read = Arc::new(AtomicUsize::new(0));
        let total = jobs.len();
        let slot = self.spawn_save(folder, jobs, deletes, edits, p.swaps.scenario().clone(), p.swaps.changes(), read.clone());
        p.saving = Some(Saving { folder: folder.to_string(), slot: Some(slot), read, total, after });
        p.retry = None;
    }

    /// Once per frame, after the pages: a cancelled window close, the end of a running save, leave requests and the
    /// windows "Änderungen speichern?" and "verwerfen?".
    pub(crate) fn scenario_guard(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut st = std::mem::take(&mut self.scen);
        let held = !st.ed.ws.pend.swaps.is_empty() || st.ed.ws.pend.saving.is_some();
        if held && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            st.ed.ws.pend.leave = Some(Leave::Close);
        }
        let mut go: Option<Leave> = None;
        if let Some(s) = st.ed.ws.pend.saving.as_mut() {
            if let Some(done) = poll_slot(ui, &mut s.slot) {
                let folder = s.folder.clone();
                let after = st.ed.ws.pend.saving.take().and_then(|s| s.after);
                let (res, written) = self.finish_save(&mut st, &folder, done);
                let p = &mut st.ed.ws.pend;
                if written {
                    p.discard();
                    go = after;
                } else if let Err(e) = &res {
                    p.retry = (!p.broken).then(|| e.clone());
                }
                st.ed.msg = to_msg(res);
            }
        }
        if let Some(l) = st.ed.ws.pend.leave.take() {
            let p = &mut st.ed.ws.pend;
            match p.saving.as_mut() {
                Some(s) => s.after = Some(l),
                None if p.swaps.is_empty() => go = Some(l),
                None => p.asking = Some(l),
            }
        }
        let folder = match &st.page {
            Page::Edit(f) => Some(f.clone()),
            Page::List => None,
        };
        if st.ed.ws.pend.asking.is_some() {
            let warning = st.ed.ws.pend.broken_orders().map(|lost| orders_warning(lost, st.ed.consists.as_deref().unwrap_or_default()));
            match leave_dialog(&ctx, st.ed.ws.pend.swaps.changes(), warning.as_deref()) {
                Some(LeaveAnswer::Save) => {
                    let after = st.ed.ws.pend.asking.take();
                    if let Some(f) = &folder {
                        self.start_save(&mut st, f, after);
                    }
                }
                Some(LeaveAnswer::Discard) => {
                    st.ed.ws.pend.discard();
                    go = st.ed.ws.pend.asking.take();
                }
                Some(LeaveAnswer::Cancel) => st.ed.ws.pend.asking = None,
                None => {}
            }
        }
        if st.ed.ws.pend.confirm_discard {
            let n = st.ed.ws.pend.swaps.changes();
            match dialog(&ctx, &tf("{} vorgemerkte Änderungen verwerfen?", &[&n]), &tr("Die Dateien bleiben unverändert."), &tr("Verwerfen"), true, |_| {}) {
                Some(true) => {
                    st.ed.ws.pend.discard();
                    st.ed.ws.pend.confirm_discard = false;
                }
                Some(false) => st.ed.ws.pend.confirm_discard = false,
                None => {}
            }
        }
        self.scen = st;
        if let Some(l) = go {
            self.leave_now(&ctx, l);
        }
    }

    fn leave_now(&mut self, ctx: &egui::Context, l: Leave) {
        match l {
            Leave::Back => {
                self.scen.page = Page::List;
                self.scen.ed = Default::default();
            }
            Leave::Open(f) => {
                self.scen.page = Page::Edit(f.clone());
                self.scen.ed = Default::default();
                self.scen.selected = Some(f);
            }
            Leave::Route(r) => self.select_route(r),
            Leave::Nav(t) => self.tab = t,
            Leave::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }
}

enum LeaveAnswer {
    Save,
    Discard,
    Cancel,
}

/// "Änderungen speichern?" with Speichern / Nicht speichern / Abbrechen (Escape = Abbrechen).
fn leave_dialog(ctx: &egui::Context, changes: usize, warning: Option<&str>) -> Option<LeaveAnswer> {
    let mut out = None;
    let r = egui::Modal::new(egui::Id::unique("pending_leave_dialog")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(RichText::new(tr("Änderungen speichern?")).size(16.0).strong());
        ui.label(RichText::new(tf("{} Änderungen sind vorgemerkt und noch nicht gespeichert.", &[&changes])).color(MUTED).size(12.5));
        if let Some(w) = warning {
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt("leave_orders").max_height(200.0).show(ui, |ui| ui.label(RichText::new(w).color(WARN)));
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, &tr("Speichern")).clicked() {
                out = Some(LeaveAnswer::Save);
            }
            if ui.button(tr("Nicht speichern")).clicked() {
                out = Some(LeaveAnswer::Discard);
            }
            if ui.button(tr("Abbrechen")).clicked() {
                out = Some(LeaveAnswer::Cancel);
            }
        });
    });
    if out.is_none() && r.should_close() {
        out = Some(LeaveAnswer::Cancel);
    }
    out
}
