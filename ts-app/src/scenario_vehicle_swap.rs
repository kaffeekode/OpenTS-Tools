//! Swapping vehicles: the vehicle picker of the swap rules window (candidates only from the vehicle cache of the
//! providers the user chose, see `vehicle_store`; suggestions of the same class as the replaced vehicle first, ranked
//! by similarity and recent use, the other classes folded away) and the write of the swaps chosen in the workspace.
//!
//! Saving all marks of a scenario is one write of `Scenario.bin` and `ScenarioProperties.xml` on a background thread
//! (`ts_core::scenario_marks::save_marks_in`: all or nothing, numbered backups); before it both files are kept in memory
//! so the last save can be undone from the message bar.
//! The swapped vehicles keep their wagon numbers unless "Wagennummern des alten Fahrzeugs übernehmen" is switched off
//! ([`numbers_checkbox`]); then they get new ones (see `vehicle_swap::swap_vehicles_numbered`).

use super::*;
use ts_core::scenario_marks::{self as sm, Refusal, SaveError, SaveInput, SaveReport, ScenarioMarks, TrainOp};
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{parse_bp, spawn_slot, ScenUi, Slot};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use crate::theme::{self, *};
use egui::text::{LayoutJob, TextFormat};
use egui::FontId;
use ts_core::scenario_consists::VehicleKind;
use ts_core::vehicle_cache::{self as vc, CachedVehicle, VehicleCache, VehicleClass, Want};
use ts_core::scenario_props::ScenarioSnapshot;
use ts_core::scenario_time::TimeRefusal;
use ts_core::vehicle_swap::{self as vs, NewVehicle, SwapReport, Target};
use crate::vehicle_store::{class_label, want_label};

pub(crate) fn kind_label(k: VehicleKind) -> String {
    tr(match k {
        VehicleKind::Engine => "Lok",
        VehicleKind::Wagon => "Wagen",
        VehicleKind::Tender => "Tender",
        VehicleKind::Unknown => "unbekannt",
    })
}

/// A blueprint path in three colours: provider, product, id (`\` separators muted).
pub(crate) fn bp_text(bp: &BlueprintRef, [prov, prod, id]: [Color32; 3]) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = FontId::monospace(12.5);
    let f = |c: Color32| TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    job.append(&bp.provider, 0.0, f(prov));
    job.append("\\", 0.0, f(MUTED));
    job.append(&bp.product, 0.0, f(prod));
    job.append("\\", 0.0, f(MUTED));
    job.append(&bp.id.replace('/', "\\"), 0.0, f(id));
    job
}

/// Colours of an installed blueprint: provider and product stressed.
pub(crate) const INSTALLED: [Color32; 3] = [ACCENT, ACCENT, TEXT];

/// Swapped vehicles get new wagon numbers on save (off by default: they keep the old vehicle's number). One switch for
/// the app session, read by [`App::spawn_save`].
static RENEW_NUMBERS: AtomicBool = AtomicBool::new(false);

/// The checkbox "Wagennummern des alten Fahrzeugs übernehmen" for the save of the pending swaps (on = keep the
/// numbers, off = new numbers).
// Meant for the save controls of the workspace head (`scenario_pending::save_controls`), which this module does not draw.
#[allow(dead_code)]
pub(crate) fn numbers_checkbox(ui: &mut egui::Ui) {
    let mut keep = !RENEW_NUMBERS.load(Ordering::Relaxed);
    if ui
        .checkbox(&mut keep, tr("Wagennummern des alten Fahrzeugs übernehmen"))
        .on_hover_text(tr("An: das neue Fahrzeug bekommt die Nummer des alten (Standard). Aus: neue Nummern vergeben – aus der Nummernliste des neuen Fahrzeugs, sonst die alte Nummer mit drei neuen Ziffern am Ende; der Eintrag in der Startaufstellung wird mitgeändert. Fahrzeuge, die ein Fahrauftrag nennt, behalten ihre Nummer. Im Spiel noch nicht geprüft."))
        .changed()
    {
        RENEW_NUMBERS.store(!keep, Ordering::Relaxed);
    }
}

/// What a background save hands back: the files before it (for undo), the swaps with their blueprints read, the marks
/// and how many changes they were, and what the write did.
pub(crate) struct SaveDone {
    snap: ScenarioSnapshot,
    jobs: Vec<(Vec<Target>, NewVehicle)>,
    marks: ScenarioMarks,
    changes: usize,
    result: Result<SaveReport, SaveError>,
}

/// Why a save was refused, naming the change.
pub(crate) fn refusal_text(folder: &str, r: &Refusal, marks: &ScenarioMarks) -> String {
    match r {
        Refusal::Stale(c) => tf("Zug {} sieht inzwischen anders aus als beim Vormerken (bitte neu laden und die Vormerkung neu setzen)", &[c]),
        Refusal::Op(i, why) => {
            let line = marks.ops.get(*i).map(crate::scenario_pending::op_line).unwrap_or_default();
            let why = why.map(player_refusal).unwrap_or_else(|| tr("passt nicht zur Datei"));
            format!("{line} – {why}")
        }
        Refusal::Vehicle(v) => match v.why {
            Some(why) => crate::scenario_editor_consists::delete_refusal(why, folder, v.consist, v.pos),
            None => tf("Szenario {}: Fahrzeug {} in Consist {} ließ sich nicht ändern.", &[&folder, &v.pos, &v.consist]),
        },
        Refusal::Consist(c) => tf("Zug {} ließ sich nicht löschen", &[c]),
        Refusal::Time(t) => time_refusal(*t),
        Refusal::Props(e) => format!("ScenarioProperties.xml: {e}"),
    }
}

pub(crate) fn time_refusal(why: TimeRefusal) -> String {
    match why {
        TimeRefusal::BeforeStart { consist } => tf("Zug {}: eine Fahrplanzeit läge dann vor dem Szenariostart. Den Szenariostart früher oder den Zug später legen, oder beide zusammen verschieben.", &[&consist]),
        TimeRefusal::NoStart { consist } => tf("Zug {}: eine Szenario-Startzeit ist nicht lesbar, die Fahrplanzeiten lassen sich nicht umrechnen.", &[&consist]),
        TimeRefusal::NegativeStart { consist } => tf("Zug {}: die Startzeit würde negativ.", &[&consist]),
    }
}

pub(crate) fn player_refusal(why: ts_core::scenario_consists::PlayerRefusal) -> String {
    use ts_core::scenario_consists::PlayerRefusal as R;
    tr(match why {
        R::NoConsist => "Consist nicht vorhanden.",
        R::NoDriver => "Dieser Consist hat keinen Fahrer (loser Consist).",
        R::NoEngine => "Dieser Consist hat keine Lok.",
        R::AlreadyPlayer => "Das ist schon der Spielerzug.",
        R::NoFlag => "Der Fahrer dieses Consists hat kein PlayerDriver-Feld; nichts geändert.",
        R::Unclear => "In diesem Szenario steht PlayerControlled außerhalb des Fahrers; unklar, was dazugehört, daher nichts geändert.",
    })
}

/// Search and choice of a replacement vehicle from the vehicle cache.
pub(crate) struct Picker {
    query: String,
    /// Only vehicles of this provider (one of the cached ones).
    provider: Option<String>,
    manual: String,
    pub chosen: Option<BlueprintRef>,
    /// Kind and class of the chosen vehicle when it is in the cache.
    pub chosen_kind: Option<VehicleKind>,
    chosen_class: Option<VehicleClass>,
    chosen_in_archive: bool,
    /// Suggestions (same class) and the other vehicles: indices into the cache with score.
    main: Vec<(usize, f32)>,
    others: Vec<(usize, f32)>,
    /// What the lists were computed for: query, provider, cache generation, what was wanted, recent count, history
    /// generation.
    key: Option<(String, Option<String>, u64, Want, usize, u64)>,
    /// What to suggest, for (cache generation, normalised target, kind).
    want: Option<((u64, String, VehicleKind), Want)>,
}

impl Default for Picker {
    fn default() -> Self {
        Self { query: String::new(), provider: None, manual: String::new(), chosen: None, chosen_kind: None, chosen_class: None, chosen_in_archive: false, main: Vec::new(), others: Vec::new(), key: None, want: None }
    }
}

impl Picker {
    fn choose(&mut self, v: &CachedVehicle) {
        self.chosen = Some(v.blueprint.clone());
        self.chosen_kind = Some(v.kind);
        self.chosen_class = Some(v.class);
        self.chosen_in_archive = v.in_archive;
    }

    pub(crate) fn clear(&mut self) {
        self.chosen = None;
        self.chosen_kind = None;
        self.chosen_class = None;
        self.chosen_in_archive = false;
    }

    fn set(&mut self, bp: BlueprintRef, cache: &VehicleCache) {
        match cache.find(&bp) {
            Some(v) => self.choose(v),
            None => {
                self.clear();
                self.chosen = Some(bp);
            }
        }
    }
}

impl App {
    /// The picker: the provider choice on first use, then search, provider filter, suggestions of the same class as
    /// the vehicle being replaced, the other vehicles folded away, recently used, manual entry.
    pub(crate) fn picker_ui(&self, ui: &mut egui::Ui, id: &str, p: &mut Picker, target: &BlueprintRef, kind: VehicleKind) {
        let cache = self.vehicle_cache();
        let generation = self.vehicle_generation();
        let running = self.vehicle_scan_status(ui);
        let first_run = cache.selection.is_empty();
        if first_run || self.provider_panel_open() {
            self.provider_panel(ui, first_run);
        }
        if !first_run {
            let want_key = (generation, ts_core::assets::normalize(&target.path()), kind);
            let want = match &p.want {
                Some((k, w)) if *k == want_key => *w,
                _ => {
                    let w = self.vehicle_want(target, kind).0;
                    p.want = Some((want_key, w));
                    w
                }
            };
            let providers = cache.providers();
            if p.provider.as_ref().is_some_and(|x| !providers.iter().any(|(q, _)| q.eq_ignore_ascii_case(x))) {
                p.provider = None;
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut p.query).hint_text(tr("🔍 Suchen (Name oder Teile des Pfads, z. B. class66 ews)")).desired_width(300.0));
                let shown = p.provider.clone().unwrap_or_else(|| tr("Alle Anbieter"));
                egui::ComboBox::from_id_salt((id, "provider")).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut p.provider, None, tr("Alle Anbieter"));
                    for (q, n) in &providers {
                        ui.selectable_value(&mut p.provider, Some(q.clone()), format!("{q} ({n})"));
                    }
                })
                .response
                .on_hover_text(tr("Nur Fahrzeuge dieses Anbieters (aus dem Zwischenspeicher)."));
                if ui.add_enabled(!running, egui::Button::new(tr("Anbieter verwalten …"))).on_hover_text(tr("Anbieter hinzufügen oder entfernen, Zwischenspeicher neu einlesen.")).clicked() {
                    self.toggle_provider_panel();
                }
            });
            if !self.recent_vehicles.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr("Zuletzt verwendet:")).color(MUTED).size(12.0));
                    for r in self.recent_vehicles.iter().take(6) {
                        let short = r.id.rsplit(['\\', '/']).next().unwrap_or(&r.id).to_string();
                        if ui.small_button(short).on_hover_text(r.path()).clicked() {
                            p.set(r.clone(), &cache);
                        }
                    }
                });
            }
            let key = (p.query.clone(), p.provider.clone(), generation, want, self.recent_vehicles.len(), self.swap_history_gen);
            if p.key.as_ref() != Some(&key) {
                let (main, others) = vc::suggest(&cache, target, want, &p.query, p.provider.as_deref(), &self.usage());
                p.main = main;
                p.others = others;
                p.key = Some(key);
            }
            let hover = tr("Die Vorschläge haben dieselbe Art wie das bisherige Fahrzeug (E-Lok für E-Lok, Triebzug für Triebzug, Wagen für Wagen …). Zuerst kommen die Fahrzeuge, gegen die dieses Fahrzeug schon am häufigsten getauscht wurde, dann ähnliche: gleicher Anbieter und gleiches Paket, ähnlicher Name, zuletzt verwendete. Die Liste enthält nur installierte Fahrzeuge der zwischengespeicherten Anbieter.");
            ui.label(RichText::new(tf("Vorschläge – {}: {} Fahrzeuge", &[&want_label(want), &p.main.len()])).strong().size(12.5)).on_hover_text(hover);
            let rows = p.main.clone();
            self.vehicle_rows(ui, (id, "main"), p, &cache, &rows, target, want, 220.0);
            if !p.others.is_empty() {
                egui::CollapsingHeader::new(RichText::new(tf("Weitere Fahrzeuge (andere Art) ({})", &[&p.others.len()])).color(MUTED)).id_salt((id, "others")).default_open(false).show(ui, |ui| {
                    let rows = p.others.clone();
                    self.vehicle_rows(ui, (id, "others"), p, &cache, &rows, target, want, 200.0);
                });
            }
        }
        egui::CollapsingHeader::new(tr("Blueprint von Hand eingeben")).id_salt((id, "manual")).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut p.manual).hint_text(tr("Provider/Product/RailVehicles/…/name.xml")).desired_width(420.0));
                crate::bp_pick::button(ui, self.index.as_ref(), crate::bp_pick::Kind::Vehicle, true, &mut p.manual);
                if ui.button(tr("Übernehmen")).clicked() {
                    match parse_bp(&p.manual) {
                        Some(bp) => p.set(bp, &cache),
                        None => p.clear(),
                    }
                }
            });
        });
        if let Some(c) = &p.chosen {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Gewählt:")).strong());
                ui.label(bp_text(c, INSTALLED));
                if let Some(k) = p.chosen_class {
                    ui.label(RichText::new(class_label(k)).color(MUTED));
                }
                if p.chosen_in_archive {
                    ui.label(RichText::new(".ap").color(MUTED)).on_hover_text(tr("Liegt nur in einer .ap-Datei"));
                }
            });
            if self.index.as_deref().is_some_and(|i| !vs::is_installed(c, i)) {
                ui.colored_label(WARN, tr("⚠ Dieser Blueprint ist selbst nicht installiert."));
            }
            if kind != VehicleKind::Unknown && p.chosen_kind.is_some_and(|k| k != kind && k != VehicleKind::Unknown) {
                ui.colored_label(WARN, tf("⚠ Art passt nicht: bisher {}, neu {}.", &[&kind_label(kind), &kind_label(p.chosen_kind.unwrap_or_default())]));
            }
        }
    }

    /// Rows of cached vehicles (indices with score) in a scrolling list; a click chooses one.
    #[allow(clippy::too_many_arguments)]
    fn vehicle_rows(&self, ui: &mut egui::Ui, id: (&str, &str), p: &mut Picker, cache: &VehicleCache, rows: &[(usize, f32)], target: &BlueprintRef, want: Want, height: f32) {
        let row_h = ui.spacing().interact_size.y;
        let want_kind = want.kind();
        egui::Frame::new().stroke(egui::Stroke::new(1.0, BORDER)).corner_radius(6.0).inner_margin(4.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if rows.is_empty() {
                ui.label(RichText::new(tr("Keine passenden Fahrzeuge im Zwischenspeicher.")).color(MUTED).italics());
                return;
            }
            egui::ScrollArea::vertical().id_salt(id).max_height(height).auto_shrink([false, true]).show_rows(ui, row_h, rows.len(), |ui, range| {
                for &(i, score) in &rows[range] {
                    let v = cache.vehicle(i);
                    let on = p.chosen.as_ref().is_some_and(|b| ts_core::assets::normalize(&b.path()) == ts_core::assets::normalize(&v.blueprint.path()));
                    ui.horizontal(|ui| {
                        let r = ui.selectable_label(on, bp_text(&v.blueprint, [TEXT, TEXT, TEXT]));
                        ui.label(RichText::new(class_label(v.class)).color(MUTED).size(11.5));
                        let times = self.swap_history.count(target, &v.blueprint);
                        if times > 0 {
                            theme::chip(ui, tf("★ {}× gewählt", &[&times]), OK).on_hover_text(tr("So oft wurde das bisherige Fahrzeug schon gegen dieses getauscht; darum steht es weit oben."));
                        }
                        if want_kind != VehicleKind::Unknown && v.kind != VehicleKind::Unknown && v.kind != want_kind {
                            theme::chip(ui, tf("⚠ {} statt {}", &[&kind_label(v.kind), &kind_label(want_kind)]), WARN).on_hover_text(tr("Andere Fahrzeugart als das bisherige: der Lok-/Wagen-/Tender-Teil wird beim Tausch umgebaut."));
                        }
                        if v.in_archive {
                            ui.label(RichText::new(".ap").color(MUTED).size(11.5)).on_hover_text(tr("Liegt nur in einer .ap-Datei"));
                        }
                        if !v.name.is_empty() {
                            ui.label(RichText::new(&v.name).color(MUTED).size(11.5));
                        }
                        if r.on_hover_text(format!("{}\n{}", v.blueprint.path(), tf("Ähnlichkeit {}", &[&format!("{score:.1}")]))).clicked() {
                            p.choose(v);
                        }
                    });
                }
            });
        });
    }

    /// Recently used vehicles and the swap history, for ranking the suggestions.
    pub(crate) fn usage(&self) -> vc::Usage<'_> {
        vc::Usage { recent: &self.recent_vehicles, history: Some(&self.swap_history) }
    }

    /// Notes in the swap history which vehicles the swapped targets had before and what they got (saved at once).
    fn remember_swaps(&mut self, jobs: &[(Vec<Target>, NewVehicle)]) {
        for (targets, nv) in jobs {
            let mut olds: Vec<BlueprintRef> = Vec::new();
            for t in targets {
                if !olds.iter().any(|o| ts_core::assets::normalize(&o.path()) == ts_core::assets::normalize(&t.old.path())) {
                    olds.push(t.old.clone());
                }
            }
            // a vehicle written again to lose its repaint is no swap to remember
            olds.retain(|o| ts_core::assets::normalize(&o.path()) != ts_core::assets::normalize(&nv.blueprint.path()));
            for o in &olds {
                self.swap_history.record(o, &nv.blueprint);
            }
        }
        self.swap_history_gen += 1;
        let _ = self.swap_history.save(&crate::vehicle_store::history_path());
    }

    fn remember_vehicle(&mut self, bp: &BlueprintRef) {
        let key = ts_core::assets::normalize(&bp.path());
        self.recent_vehicles.retain(|r| ts_core::assets::normalize(&r.path()) != key);
        self.recent_vehicles.insert(0, bp.clone());
        self.recent_vehicles.truncate(10);
    }

    /// Starts the write of the marks of scenario `folder` on a thread: keeps the files in memory for undo, reads the
    /// new blueprints (counted in `read`), then writes and checks everything in one go.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn_save(&self, folder: &str, jobs: Vec<(Vec<Target>, BlueprintRef)>, deletes: Vec<(usize, usize, BlueprintRef)>, edits: Vec<(usize, usize, ts_core::swap_plan::Edit)>, marks: ScenarioMarks, changes: usize, read: Arc<AtomicUsize>) -> Slot<SaveDone> {
        let (route, folder) = (self.route_dir(), folder.to_string());
        let rw = PathBuf::from(self.railworks.trim());
        let index = self.index.clone();
        let renew = RENEW_NUMBERS.load(Ordering::Relaxed);
        let job = crate::close_guard::WriteJob::start();
        spawn_slot(move || {
            let _job = job;
            let snap = ts_core::scenario_props::snapshot_scenario(&route, &folder).map_err(|e| e.to_string())?;
            let (assets, serz, tmp) = (rw.join("Assets"), rw.join("serz64.exe"), std::env::temp_dir());
            let jobs: Vec<(Vec<Target>, NewVehicle)> = jobs
                .into_iter()
                .map(|(targets, bp)| {
                    let nv = NewVehicle::read(&bp, true, index.as_deref(), &assets, &serz, &tmp.join("ts-tools-swap-bp"));
                    read.fetch_add(1, Ordering::Relaxed);
                    (targets, nv)
                })
                .collect();
            let added: Vec<NewVehicle> = edits.iter().flat_map(|e| &e.2.add).map(|bp| NewVehicle::read(bp, true, index.as_deref(), &assets, &serz, &tmp.join("ts-tools-swap-bp"))).collect();
            let input = SaveInput { jobs: &jobs, renew_numbers: renew, edits: &edits, deletes: &deletes, marks: &marks, added: &added };
            let mut result = sm::save_marks_in(&route, &folder, &input, &serz, &tmp.join("ts-tools-save"));
            // a half written pair of files: try once more to put both back
            if let Err(SaveError::RestoreFailed(e)) = &result {
                if ts_core::scenario_props::restore_scenario(&route, &snap).is_ok() {
                    result = Err(SaveError::Failed(e.clone()));
                }
            }
            Ok(SaveDone { snap, jobs, marks, changes, result })
        })
    }

    /// Takes the result of a background save: notes the swaps, keeps the files for undo, returns the message and
    /// whether the files were written. Everything is read again in any case.
    pub(crate) fn finish_save(&mut self, st: &mut ScenUi, folder: &str, done: Result<SaveDone, String>) -> (Result<String, String>, bool) {
        let SaveDone { snap, jobs, marks, changes, result } = match done {
            Ok(d) => d,
            Err(e) => return (Err(tf("Speichern fehlgeschlagen: {}. Nichts wurde geändert.", &[&e])), false),
        };
        self.reload_scenario(st);
        let report = match result {
            Ok(r) => r,
            Err(SaveError::Refused(r)) => return (Err(tf("Speichern fehlgeschlagen: {}. Nichts wurde geändert.", &[&refusal_text(folder, &r, &marks)])), false),
            Err(SaveError::Failed(e)) => return (Err(tf("Speichern fehlgeschlagen: {}. Nichts wurde geändert.", &[&e])), false),
            Err(SaveError::RestoreFailed(e)) => {
                let msg = tf("Schreiben fehlgeschlagen und nicht vollständig zurückgesetzt: {} – „Rückgängig“ stellt den Stand vor dem Speichern wieder her.", &[&e]);
                st.ed.undo = Some((snap, msg.clone()));
                st.ed.ws.pend.broken = true;
                return (Err(msg), false);
            }
        };
        st.ed.vehicles_sel.clear();
        if !marks.gone.is_empty() || marks.ops.iter().any(|o| matches!(o, TrainOp::Insert { .. })) {
            st.ed.consist_sel = None;
        }
        let mut msg = tf("Szenario {}: {} Änderungen gespeichert (Sicherung angelegt).", &[&folder, &changes]);
        let mut ok = true;
        if let Some(rep) = &report.swap {
            for (_, nv) in &jobs {
                self.remember_vehicle(&nv.blueprint);
            }
            self.remember_swaps(&jobs);
            let (text, fine) = report_text(folder, rep, self.index.as_deref(), &jobs.iter().map(|(_, nv)| nv.blueprint.clone()).collect::<Vec<_>>());
            msg = format!("{msg} {text}");
            ok = fine;
        }
        if report.no_preload {
            msg = format!("{msg} {}", tr("ScenarioProperties.xml liegt nicht lose: Vorladeliste nicht ergänzt."));
        }
        st.ed.undo = Some((snap, msg.clone()));
        (if ok { Ok(msg) } else { Err(msg) }, true)
    }

    /// Reads the trains and `ScenarioProperties.xml` of the open scenario again, and the scenario list.
    pub(crate) fn reload_scenario(&mut self, st: &mut ScenUi) {
        st.ed.reload_consists = true;
        st.ed.loaded = false;
        self.scenarios = list_scenarios(&self.route_dir(), &self.language);
    }

    /// Writes the kept file back (undo of the last swap).
    pub(crate) fn undo_swap(&mut self, st: &mut ScenUi, folder: &str) {
        let Some((snap, _)) = st.ed.undo.take() else { return };
        st.ed.msg = Some(match ts_core::scenario_props::restore_scenario(&self.route_dir(), &snap) {
            Ok(()) => {
                st.ed.ws.pend.broken = false;
                self.reload_scenario(st);
                (tf("Szenario {}: letzte Änderung rückgängig gemacht.", &[&folder]), true)
            }
            Err(e) => {
                let msg = tf("Rückgängig fehlgeschlagen: {}", &[&e]);
                // it stays available as long as the files are half written
                if st.ed.ws.pend.broken {
                    st.ed.undo = Some((snap, msg.clone()));
                }
                (msg, false)
            }
        });
    }
}

/// The message after a swap in scenario `folder`: what was written and what the read-back found; false when a
/// problem was found or a new blueprint is not installed.
pub(crate) fn report_text(folder: &str, rep: &SwapReport, index: Option<&AssetIndex>, news: &[BlueprintRef]) -> (String, bool) {
    let mut t = tf("Szenario {}: {} Fahrzeuge in {} Zügen getauscht (Sicherung angelegt).", &[&folder, &rep.swapped, &rep.consists]);
    if rep.renumbered > 0 {
        t.push(' ');
        t.push_str(&tf("{} Fahrzeuge haben neue Wagennummern bekommen.", &[&rep.renumbered]));
    }
    if rep.props.player > 0 {
        t.push(' ');
        t.push_str(&tr("Lok-Eintrag der Szenario-Auswahl angepasst."));
    }
    if rep.props.preloads > 0 {
        t.push(' ');
        t.push_str(&tf("{} Pakete zur Vorladeliste hinzugefügt.", &[&rep.props.preloads]));
    }
    if rep.props != Default::default() {
        t.push(' ');
        t.push_str(&tr("(ScenarioProperties.xml.bak angelegt)"));
    }
    let mut ok = true;
    if rep.problems.is_empty() {
        t.push(' ');
        t.push_str(&tr("Prüfung nach dem Schreiben: in Ordnung."));
    } else {
        ok = false;
        t.push(' ');
        t.push_str(&tf("Prüfung nach dem Schreiben meldet: {}", &[&rep.problems.join("; ")]));
    }
    let missing: Vec<String> = news.iter().filter(|b| index.is_some_and(|i| !vs::is_installed(b, i))).map(|b| b.path()).collect();
    if !missing.is_empty() {
        ok = false;
        t.push(' ');
        t.push_str(&tf("Achtung, nicht installiert: {}", &[&missing.join(", ")]));
    }
    (t, ok)
}
