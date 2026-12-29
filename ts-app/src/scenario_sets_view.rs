//! Train sets ("Verbände", own ones and the installed consists) in the scenario view: the window "Durch Verband ersetzen" (chosen vehicles, a whole train or
//! several trains) and the violet frame around a set that stands in a train. Replacing only marks, like every change
//! of a scenario (`ts_core::set_replace`); "Speichern" writes it.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_editor_consists::consist_label;
use crate::scenario_editor_view::Section;
use crate::scenario_list_view::{dialog, poll_slot, spawn_slot, ScenUi, Slot};
use crate::scenario_workspace::full_path;
use crate::theme::{self, *};
use eframe::egui::{vec2, Key, KeyboardShortcut, Modifiers, Sense, Stroke, StrokeKind};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime};
use ts_core::assets::normalize;
use ts_core::installed_sets::InstalledSet;
use ts_core::scenario_consists::{ScenarioConsist, ScenarioVehicle, VehicleKind};
use ts_core::scenario_details::{OrderKind, ScenarioExtras};
use ts_core::scenario_marks::TrainOp;
use ts_core::set_replace::{self as sr, AffectedOrders, Found, Matcher, Outcome, Part, Place, Shown, Skip};
use ts_core::swap_plan::PendingSwaps;
use ts_core::train_sets::{self as sets, TrainSet, TrainSetList};
use ts_core::vehicle_cache::{VehicleCache, VehicleClass};
use ts_core::vehicle_swap::{self as vs, NewVehicle};

/// Frame and name of a set that stands in a train.
pub(crate) const VIOLET: Color32 = Color32::from_rgb(178, 132, 255);
const ROW: f32 = 40.0;

/// What the window replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Selection,
    Train,
    Many,
}

/// The group a set is listed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// The best fitting ones for what is replaced, above the whole list.
    Suggested,
    /// Own sets of this route and of all routes.
    Here,
    /// Own sets of other routes.
    Other,
    /// The installed consists.
    Installed,
}

/// The sets as last read: the own ones ordered for the route, behind them the installed consists.
struct Lib {
    route: String,
    /// Time the file of the own sets was changed, to read it again only then.
    stamp: Option<SystemTime>,
    checked: Instant,
    /// Generation of the installed consists.
    installed: u64,
    /// Counts up with every reading.
    version: u64,
    list: TrainSetList,
    /// The first `own` entries of `list` are own sets.
    own: usize,
    error: Option<String>,
    matcher: Matcher,
    installed_matcher: Matcher,
    /// Lower-case search text per set, for a generation of the vehicle names.
    texts: Option<(u64, Arc<Vec<String>>)>,
}

impl Lib {
    fn group(&self, i: usize) -> Group {
        let s = &self.list.sets[i];
        if i >= self.own {
            Group::Installed
        } else if s.applies_to_all() || s.is_listed_for(&self.route) {
            Group::Here
        } else {
            Group::Other
        }
    }
}

/// Most suggestions shown.
const SUGGESTIONS: usize = 5;

/// What kind of train a chain of vehicles is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrainType {
    Loco,
    Unit,
    Wagons,
}

/// `None` when it cannot be told: a vehicle of unknown kind, or powered vehicles that are neither locomotive nor unit.
fn train_type(vehicles: impl Iterator<Item = Option<(VehicleKind, VehicleClass)>>) -> Option<TrainType> {
    let (mut unit, mut engine, mut loco) = (false, false, false);
    for v in vehicles {
        let (kind, class) = v?;
        let kind = if kind == VehicleKind::Unknown { class.kind() } else { kind };
        if kind == VehicleKind::Unknown {
            return None;
        }
        unit |= matches!(class, VehicleClass::Emu | VehicleClass::Dmu);
        engine |= kind == VehicleKind::Engine;
        loco |= matches!(class, VehicleClass::ElectricLoco | VehicleClass::DieselLoco | VehicleClass::SteamLoco);
    }
    match (unit, engine, loco) {
        (true, ..) => Some(TrainType::Unit),
        (_, false, _) => Some(TrainType::Wagons),
        (_, true, true) => Some(TrainType::Loco),
        _ => None,
    }
}

/// The sets that fit `target` best: of the same type and usable, the closest number of vehicles first, otherwise in
/// the order of the list. The sequence that already stands there and repeats of one sequence are left out.
fn suggest(list: &[TrainSet], target: &[Vehicle], wanted: TrainType, type_of: impl Fn(&TrainSet) -> Option<TrainType>, usable: impl Fn(&TrainSet) -> bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by_key(|&i| list[i].vehicles.len().abs_diff(target.len()));
    let mut taken: Vec<Vec<Vehicle>> = vec![target.to_vec()];
    let mut out = Vec::new();
    for i in order {
        let s = &list[i];
        if out.len() == SUGGESTIONS {
            break;
        }
        if s.vehicles.is_empty() || type_of(s) != Some(wanted) || !usable(s) {
            continue;
        }
        let chain: Vec<Vehicle> = s.vehicles.iter().map(|v| v.vehicle.clone()).collect();
        if taken.iter().any(|t| t.len() == chain.len() && !sets::occurrences_either_way(t, &chain).is_empty()) {
            continue;
        }
        taken.push(chain);
        out.push(i);
    }
    out
}

/// The vehicles a set is suggested for: the selected ones or the whole train it was opened from.
fn suggestion_target<'a>(w: &Win, file: &'a [ScenarioConsist]) -> Vec<&'a ScenarioVehicle> {
    let Some(c) = file.iter().find(|c| Some(c.index) == w.consist) else { return Vec::new() };
    let selection = w.mode == Mode::Selection || (w.mode == Mode::Many && w.sequence);
    if selection && !side_by_side(&w.selection) {
        return Vec::new();
    }
    c.vehicles.iter().filter(|v| !selection || w.selection.contains(&v.pos)).collect()
}

/// What the suggestions were worked out for: reading of the sets, vehicle cache, asset index, vehicles.
#[derive(PartialEq)]
struct SuggestKey {
    version: u64,
    cache: u64,
    index: usize,
    target: Vec<(Vehicle, VehicleKind)>,
}

/// What the preview was made for.
#[derive(Clone, PartialEq)]
struct PreviewKey {
    set: String,
    mode: Mode,
    sequence: bool,
    turn: bool,
    ticked: BTreeSet<usize>,
    generation: u64,
    /// The reading of the sets.
    version: u64,
}

struct Preview {
    key: PreviewKey,
    marks: PendingSwaps,
    outcomes: Vec<Outcome>,
}

/// The open window.
struct Win {
    mode: Mode,
    /// The train it was opened from.
    consist: Option<usize>,
    /// The vehicles that were selected then (positions of the file).
    selection: Vec<usize>,
    /// "Several trains": everywhere the selected sequence stands, else whole trains.
    sequence: bool,
    ticked: BTreeSet<usize>,
    /// The ticks were set for the present kind of "several trains".
    ticks_set: bool,
    query: String,
    /// The list for the query and the reading of the sets: `Err` = a heading, else an index of the sets.
    rows: Option<((String, u64), Vec<Result<usize, Group>>)>,
    suggestions: Option<(SuggestKey, Vec<usize>)>,
    /// Rows of the suggestions above the list, as last drawn.
    suggested_rows: usize,
    cursor: Option<usize>,
    chosen: Option<String>,
    turn: bool,
    /// Per blueprint (normalised path) its kind and whether it is a repaint.
    kinds: HashMap<String, (VehicleKind, bool)>,
    reading: Option<Slot<Vec<(String, VehicleKind, bool)>>>,
    preview: Option<Preview>,
    /// The preview being worked out on its thread.
    working: Option<(PreviewKey, Option<Slot<(PendingSwaps, Vec<Outcome>)>>)>,
    focus: bool,
}

/// Why vehicles of a train cannot be saved as a set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoSet {
    Locked,
    Gap,
    TooFew,
    Marked,
}

impl NoSet {
    fn text(self) -> String {
        match self {
            NoSet::Locked => tr("Wird schon ersetzt oder gelöscht."),
            NoSet::Gap => tr("Wähle mindestens 2 Fahrzeuge nebeneinander."),
            NoSet::TooFew => tr("Ein Verband braucht mindestens 2 Fahrzeuge."),
            NoSet::Marked => tr("Für diese Fahrzeuge sind Änderungen vorgemerkt. Erst speichern."),
        }
    }
}

/// The vehicles of train `c` of the file (all of them, or the `selection`) for a new set. A repainted vehicle is
/// stored as its repaint. Marks that would make the set differ from what is shown after saving are refused.
fn set_vehicles(pending: &PendingSwaps, c: &ScenarioConsist, extras: &ScenarioExtras, selection: Option<&BTreeSet<usize>>) -> Result<Vec<sets::SetVehicle>, NoSet> {
    let marks = pending.scenario();
    if marks.locked(c.index) {
        return Err(NoSet::Locked);
    }
    let chosen: Vec<_> = c.vehicles.iter().filter(|v| selection.is_none_or(|s| s.contains(&v.pos))).collect();
    if selection.is_some() && !side_by_side(&chosen.iter().map(|v| v.pos).collect::<Vec<_>>()) {
        return Err(NoSet::Gap);
    }
    if chosen.len() < sets::MIN_VEHICLES {
        return Err(if selection.is_some() { NoSet::Gap } else { NoSet::TooFew });
    }
    if marks.order.contains_key(&c.index) || marks.ops.iter().any(|o| matches!(o, TrainOp::LoadAll { .. })) {
        return Err(NoSet::Marked);
    }
    let mut out = Vec::new();
    for (k, v) in chosen.iter().enumerate() {
        // behind the last vehicle of a selection something new does not belong to it
        let inside = selection.is_none() || k + 1 < chosen.len();
        let edited = pending.edit_of(c.index, v.pos).is_some_and(|e| e.flip || e.loaded.is_some() || (inside && (e.copies > 0 || !e.add.is_empty())));
        if edited || pending.get(c.index, v.pos).is_some() || pending.is_deleted(c.index, v.pos) {
            return Err(NoSet::Marked);
        }
        let details = extras.vehicles.get(&(c.index, v.pos));
        let reskin = details.and_then(|d| d.reskin.as_ref()).filter(|r| !r.id.is_empty());
        let mut vehicle = sets::SetVehicle::from(Vehicle { blueprint: reskin.unwrap_or(&v.blueprint).clone(), flipped: v.flipped });
        // a repaint with a loading state could not be put into a train again
        vehicle.loaded = details.and_then(|d| d.loaded).filter(|_| reskin.is_none());
        out.push(vehicle);
    }
    Ok(out)
}

/// The open dialog "Als Zugverband speichern".
struct SaveSet {
    name: String,
    this_route: bool,
    vehicles: Vec<sets::SetVehicle>,
    error: Option<String>,
    focus: bool,
}

/// The menu entry "Als Zugverband speichern …" for train `consist`: whole, or the selected vehicles.
pub(crate) fn save_set_entry(ui: &mut egui::Ui, st: &mut ScenUi, consist: usize, selected: bool) {
    let Some(c) = st.ed.consists.as_ref().and_then(|l| l.iter().find(|c| c.index == consist)) else { return };
    let vehicles = set_vehicles(st.ed.ws.pend.swaps(), c, &st.ed.extras, selected.then_some(&st.ed.vehicles_sel));
    let r = ui.add_enabled(vehicles.is_ok(), egui::Button::new(tr("Als Zugverband speichern …")));
    match vehicles {
        Ok(vehicles) if r.clicked() => {
            st.ed.ws.sets.save = Some(SaveSet { name: String::new(), this_route: false, vehicles, error: None, focus: true });
            ui.close();
        }
        Ok(_) => {}
        Err(why) => {
            r.on_disabled_hover_text(why.text());
        }
    }
}

/// State of the sets in the scenario view; part of the state of the open scenario.
#[derive(Default)]
pub(crate) struct SetsUi {
    lib: Option<Lib>,
    win: Option<Win>,
    save: Option<SaveSet>,
    /// A button or menu asked for the window: the train and what to replace.
    pub(crate) request: Option<(Option<usize>, Mode)>,
    index_asked: bool,
}

impl SetsUi {
    /// The window is open: the keys of the page belong to it.
    pub(crate) fn open(&self) -> bool {
        self.win.is_some() || self.save.is_some()
    }
}

fn sets_file() -> PathBuf {
    sets::file_in(&std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default())
}

/// The own sets for the route and behind them the installed consists; how many are own ones.
fn available_sets(route: &str, installed: &[InstalledSet]) -> (TrainSetList, usize, Option<String>) {
    let (own, error) = match sets::load(&sets_file()) {
        Ok(list) => (list, None),
        Err(e) => (TrainSetList::default(), Some(e.to_string())),
    };
    let mut all: Vec<TrainSet> = own.sorted_for_route(route).into_iter().cloned().collect();
    let count = all.len();
    all.extend(installed.iter().map(|s| TrainSet {
        id: format!("installed:{}", s.source),
        name: s.name.clone(),
        routes: Vec::new(),
        vehicles: s.vehicles.iter().cloned().map(Into::into).collect(),
        extra: Default::default(),
    }));
    (TrainSetList { sets: all, extra: Default::default() }, count, error)
}

/// Reads the sets (again) when the installed consists or the file changed; the file is looked at once in two seconds.
fn refresh<'a>(lib: &'a mut Option<Lib>, route: &str, (installed, generation): &(Arc<Vec<InstalledSet>>, u64)) -> &'a mut Lib {
    static VERSION: AtomicU64 = AtomicU64::new(0);
    let stale = match lib {
        Some(l) if l.route != route || l.installed != *generation => true,
        Some(l) if l.checked.elapsed().as_secs() < 2 => false,
        Some(l) => {
            l.checked = Instant::now();
            std::fs::metadata(sets_file()).and_then(|m| m.modified()).ok() != l.stamp
        }
        None => true,
    };
    if stale {
        *lib = None;
    }
    lib.get_or_insert_with(|| {
        let stamp = std::fs::metadata(sets_file()).and_then(|m| m.modified()).ok();
        let (list, own, error) = available_sets(route, installed);
        let matcher = Matcher::new(&list.sets[..own]);
        let installed_matcher = Matcher::new(&list.sets[own..]);
        let version = VERSION.fetch_add(1, Ordering::Relaxed);
        Lib { route: route.to_string(), stamp, checked: Instant::now(), installed: *generation, version, list, own, error, matcher, installed_matcher, texts: None }
    })
}

/// Own sets first; the installed consists only where no own set stands.
fn find_sets(lib: &Lib, chain: &[Option<Vehicle>]) -> Vec<Found> {
    let mut found = lib.matcher.find(chain);
    let mut rest = chain.to_vec();
    for f in &found {
        rest[f.start..f.start + f.len].iter_mut().for_each(|v| *v = None);
    }
    found.extend(lib.installed_matcher.find(&rest).into_iter().map(|f| Found { set: f.set + lib.own, ..f }));
    found.sort_by_key(|f| f.start);
    found
}

fn search_form(text: &str) -> String {
    text.to_lowercase().replace('/', "\\")
}

/// The vehicles of train `c` as they will be, `None` where no set can reach over (deleted, something inserted behind).
fn chain(pending: &PendingSwaps, c: &ScenarioConsist) -> Vec<Option<Vehicle>> {
    let mut out = Vec::new();
    for v in &c.vehicles {
        let edit = pending.edit_of(c.index, v.pos);
        out.push((!pending.is_deleted(c.index, v.pos)).then(|| Vehicle { blueprint: pending.get(c.index, v.pos).map_or_else(|| v.blueprint.clone(), |a| a.new.clone()), flipped: v.flipped != edit.is_some_and(|e| e.flip) }));
        if edit.is_some_and(|e| e.copies > 0 || !e.add.is_empty()) {
            out.push(None);
        }
    }
    out
}

/// The sets standing in a train: name and the positions of its vehicles.
pub(crate) type Standing = Vec<(String, Vec<usize>)>;

/// Positions that stand side by side, and at least one.
fn side_by_side(ps: &[usize]) -> bool {
    !ps.is_empty() && ps.windows(2).all(|w| w[1] == w[0] + 1)
}

fn file_vehicles(c: &ScenarioConsist) -> Vec<Vehicle> {
    c.vehicles.iter().map(|v| Vehicle { blueprint: v.blueprint.clone(), flipped: v.flipped }).collect()
}

/// Whether train `c` reads like `like` only the other way round.
fn reversed(like: &ScenarioConsist, c: &ScenarioConsist) -> bool {
    let (a, b) = (file_vehicles(like), file_vehicles(c));
    a.len() == b.len() && sets::occurrences_either_way(&a, &b).first().is_some_and(|h| h.1)
}

/// The places "everywhere the selected sequence stands" finds in train `c`; marked vehicles do not count.
fn sequence_hits(pending: &PendingSwaps, seq: &[Vehicle], c: &ScenarioConsist) -> Vec<(Vec<usize>, bool)> {
    sets::occurrences_either_way(seq, &file_vehicles(c))
        .into_iter()
        .map(|(at, turned)| (c.vehicles[at..at + seq.len()].iter().map(|v| v.pos).collect::<Vec<_>>(), turned))
        .filter(|(ps, _)| side_by_side(ps) && !ps.iter().any(|p| pending.is_marked(c.index, *p)))
        .collect()
}

/// The selected vehicles of the train the window was opened from, when they can be searched for.
fn selected_sequence(pending: &PendingSwaps, w: &Win, file: &[ScenarioConsist]) -> Option<Vec<Vehicle>> {
    let c = file.iter().find(|c| Some(c.index) == w.consist)?;
    (side_by_side(&w.selection) && !w.selection.iter().any(|p| pending.is_marked(c.index, *p))).then(|| c.vehicles.iter().filter(|v| w.selection.contains(&v.pos)).map(|v| Vehicle { blueprint: v.blueprint.clone(), flipped: v.flipped }).collect())
}

fn places(pending: &PendingSwaps, w: &Win, file: &[ScenarioConsist]) -> Vec<Place> {
    let current = file.iter().find(|c| Some(c.index) == w.consist);
    let all = |c: &ScenarioConsist| c.vehicles.iter().map(|v| v.pos).collect::<Vec<_>>();
    match w.mode {
        Mode::Selection => current.filter(|_| side_by_side(&w.selection)).map(|c| Place { consist: c.index, ranges: vec![(w.selection.clone(), w.turn)] }).into_iter().collect(),
        Mode::Train => current.map(|c| Place { consist: c.index, ranges: vec![(all(c), w.turn)] }).into_iter().collect(),
        Mode::Many => {
            let seq = w.sequence.then(|| selected_sequence(pending, w, file)).flatten();
            file.iter()
                .filter(|c| w.ticked.contains(&c.index))
                .filter_map(|c| {
                    let ranges: Vec<(Vec<usize>, bool)> = match (&seq, w.sequence) {
                        (Some(seq), _) => sequence_hits(pending, seq, c).into_iter().map(|(ps, t)| (ps, t != w.turn)).collect(),
                        (None, false) => vec![(all(c), current.is_some_and(|x| reversed(x, c)) != w.turn)],
                        (None, true) => Vec::new(),
                    };
                    (!ranges.is_empty()).then_some(Place { consist: c.index, ranges })
                })
                .collect()
        }
    }
}

fn skip_text(folder: &str, why: &Skip, marks: &PendingSwaps, file: &[ScenarioConsist]) -> String {
    match why {
        Skip::Locked => tr("Wird schon ersetzt oder gelöscht."),
        Skip::Reordered => tr("Die Reihenfolge ist geändert. Erst speichern."),
        Skip::NewVehicles => tr("An dieser Stelle sind neue Fahrzeuge vorgemerkt. Erst speichern oder den ganzen Zug ersetzen."),
        Skip::Unreadable => tr("Ein Blueprint des Verbands lässt sich nicht lesen."),
        Skip::Reskin => tr("Ein Reskin des Verbands bräuchte hier eine weitere Änderung. Das geht nicht in einem Schritt."),
        Skip::PlayerWithoutEngine => tr("Die gefahrene Lok würde ersetzt, der Verband hat keine."),
        Skip::NoEngine => tr("Der Zug hätte kein Triebfahrzeug mehr."),
        Skip::DrivenUnclear => tr("Danach wäre nicht klar, welche Lok gefahren wird."),
        Skip::Refused(r) => crate::scenario_vehicle_swap::refusal_text(folder, r, marks.scenario()),
        Skip::Unexpected => tr("Das Ergebnis passt nicht zum Verband."),
        Skip::Orders(lost) => orders_text(lost, file),
    }
}

/// The vehicle numbers orders would lose, and each order naming them with its place and train.
pub(crate) fn orders_text(lost: &AffectedOrders, file: &[ScenarioConsist]) -> String {
    let mut text = tf("Fahraufträge nennen Fahrzeuge, die wegfielen oder ihre Art verlören: Nr. {}", &[&lost.numbers.join(", ")]);
    for o in &lost.orders {
        let kind = match &o.kind {
            OrderKind::PickUp { front: false } => tr("Aufnehmen (hinten)"),
            OrderKind::PickUp { front: true } => tr("Aufnehmen (vorn)"),
            OrderKind::DropOff => tr("Absetzen"),
            OrderKind::Other(t) => t.clone(),
        };
        let train = file.iter().find(|c| c.index == o.consist).map(consist_label).unwrap_or_default();
        let line = [kind, o.place.clone(), train].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        text.push_str(&format!("\n{line}: {}", o.numbers.join(", ")));
    }
    text
}

impl App {
    fn set_names(&self, cache: &VehicleCache, list: &[Shown]) -> String {
        let mut out: Vec<(String, usize)> = Vec::new();
        for s in list {
            let mut name = self.vehicle_name(cache, &s.blueprint);
            if s.flipped {
                name = format!("{name} ({})", tr("gedreht"));
            }
            match out.last_mut() {
                Some(l) if l.0 == name => l.1 += 1,
                _ => out.push((name, 1)),
            }
        }
        out.into_iter().map(|(n, k)| if k > 1 { format!("{n} ×{k}") } else { n }).collect::<Vec<_>>().join(" · ")
    }

    /// The sets standing in train `c` as it will be, in the order of the train.
    pub(crate) fn standing_sets(&mut self, ui: &egui::Ui, st: &mut ScenUi, pending: &PendingSwaps, c: &ScenarioConsist) -> Standing {
        if pending.scenario().order.contains_key(&c.index) || pending.scenario().locked(c.index) {
            return Vec::new();
        }
        let route = self.route_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let installed = self.installed_train_sets(ui);
        let lib = refresh(&mut st.ed.ws.sets.lib, &route, &installed);
        if lib.list.sets.is_empty() {
            return Vec::new();
        }
        let chain = chain(pending, c);
        // the position of the file behind each place of the chain
        let mut at = Vec::new();
        for v in &c.vehicles {
            at.push(v.pos);
            if pending.edit_of(c.index, v.pos).is_some_and(|e| e.copies > 0 || !e.add.is_empty()) {
                at.push(v.pos);
            }
        }
        find_sets(lib, &chain).into_iter().map(|Found { start, len, set }| (lib.list.sets[set].name.clone(), at[start..start + len].to_vec())).collect()
    }

    /// The dialog that stores vehicles of a train as an own set; the scenario is not changed.
    fn save_set_dialog(&mut self, ctx: &egui::Context, st: &mut ScenUi) {
        let Some(mut d) = st.ed.ws.sets.save.take() else { return };
        let answer = dialog(ctx, &tr("Als Zugverband speichern"), &tf("{} Fahrzeuge", &[&d.vehicles.len()]), &tr("Speichern"), false, |ui| {
            ui.label(tr("Name"));
            let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
            if std::mem::take(&mut d.focus) {
                r.request_focus();
            }
            ui.checkbox(&mut d.this_route, tr("Für diese Strecke"));
            if let Some(e) = &d.error {
                ui.label(RichText::new(e).color(BAD));
            }
        });
        match answer {
            Some(true) => {
                let route = d.this_route.then(|| self.route_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                match self.create_train_set(&d.name, route, d.vehicles.clone()) {
                    // not `st.ed.msg`: that would end the undo of the last scenario save
                    Ok(()) => {
                        self.status = tf("Verband „{}“ gespeichert.", &[&d.name.trim()]);
                        st.ed.ws.sets.lib = None;
                        return;
                    }
                    Err(e) => d.error = Some(e),
                }
            }
            Some(false) => return,
            None => {}
        }
        st.ed.ws.sets.save = Some(d);
    }

    /// Opens the window when asked for and draws it. `mark` = the scenario can be changed right now.
    pub(crate) fn sets_window(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str, mark: bool) {
        self.save_set_dialog(ui.ctx(), st);
        if let Some((consist, mode)) = st.ed.ws.sets.request.take() {
            let selection: Vec<usize> = if consist.is_some() && consist == st.ed.consist_sel { st.ed.vehicles_sel.iter().copied().collect() } else { Vec::new() };
            st.ed.ws.sets.lib = None;
            st.ed.ws.sets.win = Some(Win {
                mode: if mode == Mode::Selection && selection.is_empty() { Mode::Train } else { mode },
                consist,
                selection,
                sequence: false,
                ticked: BTreeSet::new(),
                ticks_set: false,
                query: String::new(),
                rows: None,
                suggestions: None,
                suggested_rows: 0,
                cursor: None,
                chosen: None,
                turn: false,
                kinds: HashMap::new(),
                reading: None,
                preview: None,
                working: None,
                focus: true,
            });
        }
        if st.ed.ws.sets.win.is_none() {
            return;
        }
        // closed when the trains are read again or written
        if !mark || st.ed.section != Section::Vehicles {
            st.ed.ws.sets.win = None;
            return;
        }
        if self.index.is_none() && !std::mem::replace(&mut st.ed.ws.sets.index_asked, true) {
            self.start_index_build();
        }
        let Some(mut w) = st.ed.ws.sets.win.take() else { return };
        let route = self.route_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let installed = self.installed_train_sets(ui);
        refresh(&mut st.ed.ws.sets.lib, &route, &installed);
        let Some(mut lib) = st.ed.ws.sets.lib.take() else { return };
        let open = self.sets_window_inner(ui, st, folder, &mut w, &mut lib);
        st.ed.ws.sets.lib = Some(lib);
        if open {
            st.ed.ws.sets.win = Some(w);
        }
    }

    /// The window; false closes it.
    fn sets_window_inner(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str, w: &mut Win, lib: &mut Lib) -> bool {
        let ctx = ui.ctx().clone();
        let file = st.ed.consists.clone().unwrap_or_default();
        let pending = st.ed.ws.pend.swaps().clone();
        let cache = self.vehicle_cache();
        let index = self.index.clone();
        // a fragment that could not be resolved is no vehicle
        let installed = |s: &TrainSet| index.as_deref().is_some_and(|i| !s.vehicles.is_empty() && s.vehicles.iter().all(|v| !sets::is_fragment(&v.blueprint) && vs::is_installed(&v.blueprint, i)));
        if let Some(done) = poll_slot(ui, &mut w.reading) {
            for (k, kind, reskin) in done.unwrap_or_default() {
                w.kinds.insert(k, (kind, reskin));
            }
        }
        // the list for the query
        if w.rows.as_ref().is_none_or(|r| r.0 .0 != w.query || r.0 .1 != lib.version) {
            let words: Vec<String> = w.query.split_whitespace().map(search_form).collect();
            let generation = self.vehicle_generation();
            if !words.is_empty() && lib.texts.as_ref().is_none_or(|t| t.0 != generation) {
                let mut names: HashMap<String, String> = HashMap::new();
                let texts = lib.list.sets.iter().map(|s| {
                    let mut parts = vec![s.name.clone()];
                    parts.extend(s.routes.iter().map(|r| r.name.clone()));
                    for v in &s.vehicles {
                        let path = v.blueprint.path();
                        parts.push(names.entry(path.clone()).or_insert_with(|| self.vehicle_name(&cache, &v.blueprint)).clone());
                        parts.push(path);
                    }
                    search_form(&parts.join("\n"))
                });
                lib.texts = Some((generation, Arc::new(texts.collect())));
            }
            let mut rows = Vec::new();
            let mut heading = None;
            for i in 0..lib.list.sets.len() {
                if !words.is_empty() && !lib.texts.as_ref().is_some_and(|t| words.iter().all(|w| t.1[i].contains(w.as_str()))) {
                    continue;
                }
                let group = lib.group(i);
                if heading != Some(group) {
                    heading = Some(group);
                    rows.push(Err(group));
                }
                rows.push(Ok(i));
            }
            w.cursor = rows.iter().position(|r| r.is_ok());
            w.suggested_rows = 0;
            w.rows = Some(((w.query.clone(), lib.version), rows));
        }
        // suggestions above the list while nothing is searched for, worked out again only when their key changes
        let target = suggestion_target(w, &file);
        let key = SuggestKey {
            version: lib.version,
            cache: self.vehicle_generation(),
            index: index.as_ref().map_or(0, |i| Arc::as_ptr(i) as usize),
            target: target.iter().map(|v| (Vehicle { blueprint: v.blueprint.clone(), flipped: v.flipped }, v.kind)).collect(),
        };
        if w.suggestions.as_ref().is_none_or(|s| s.0 != key) {
            let cached = |bp: &BlueprintRef| cache.find(bp).map(|c| (c.kind, c.class));
            let wanted = train_type(key.target.iter().map(|(v, kind)| Some((*kind, cached(&v.blueprint).map_or(VehicleClass::Unknown, |c| c.1))))).filter(|_| !key.target.is_empty());
            let chain: Vec<Vehicle> = key.target.iter().map(|t| t.0.clone()).collect();
            let found = wanted.map_or_else(Vec::new, |wanted| suggest(&lib.list.sets, &chain, wanted, |s| train_type(s.vehicles.iter().map(|v| cached(&v.blueprint))), installed));
            w.suggestions = Some((key, found));
        }
        let mut rows = w.rows.as_ref().map(|r| r.1.clone()).unwrap_or_default();
        let suggested: &[usize] = w.suggestions.as_ref().filter(|_| w.query.trim().is_empty()).map_or(&[], |s| &s.1);
        let (listed, above) = (rows.iter().filter(|r| r.is_ok()).count(), if suggested.is_empty() { 0 } else { suggested.len() + 1 });
        if above > 0 {
            rows.splice(0..0, std::iter::once(Err(Group::Suggested)).chain(suggested.iter().map(|&i| Ok(i))));
        }
        // the highlighted row stays the same one of the list when the suggestions come, change or go
        if above != w.suggested_rows {
            let before = std::mem::replace(&mut w.suggested_rows, above);
            w.cursor = match w.cursor {
                Some(c) if c >= before => Some(c - before + above),
                _ => rows.iter().skip(above).position(|r| r.is_ok()).map(|c| c + above),
            };
        }
        let sequence = selected_sequence(&pending, w, &file);
        if sequence.is_none() {
            w.sequence = false;
        }
        // the trains that can be ticked, with what they hold
        let trains: Vec<(usize, String)> = if w.mode == Mode::Many {
            file.iter()
                .filter(|c| !c.vehicles.is_empty() && !pending.scenario().locked(c.index) && !pending.scenario().gone.contains_key(&c.index))
                .filter_map(|c| match sequence.as_ref().filter(|_| w.sequence) {
                    Some(seq) => {
                        let n = sequence_hits(&pending, seq, c).len();
                        (n > 0).then(|| (c.index, format!("{} · {n}×", consist_label(c))))
                    }
                    None => Some((c.index, consist_label(c))),
                })
                .collect()
        } else {
            Vec::new()
        };
        if w.mode == Mode::Many && !std::mem::replace(&mut w.ticks_set, true) {
            let current = file.iter().find(|c| Some(c.index) == w.consist);
            w.ticked = trains
                .iter()
                .map(|t| t.0)
                .filter(|i| w.sequence || current.is_some_and(|x| file.iter().find(|c| c.index == *i).is_some_and(|c| x.index == c.index || file_vehicles(x) == file_vehicles(c) || reversed(x, c))))
                .collect();
        }
        // the preview, made again when the choice or the marks changed
        let chosen = w.chosen.as_ref().and_then(|id| lib.list.get(id)).filter(|s| installed(s)).cloned();
        let ready = chosen.as_ref().is_some_and(|s| s.vehicles.iter().all(|v| w.kinds.contains_key(&normalize(&v.blueprint.path()))));
        if let Some(s) = chosen.as_ref().filter(|_| !ready && w.reading.is_none()) {
            let mut todo: Vec<BlueprintRef> = s.vehicles.iter().map(|v| v.blueprint.clone()).filter(|b| !w.kinds.contains_key(&normalize(&b.path()))).collect();
            todo.sort_by_key(|b| normalize(&b.path()));
            todo.dedup_by_key(|b| normalize(&b.path()));
            let rw = PathBuf::from(self.railworks.trim());
            let index = index.clone();
            w.reading = Some(spawn_slot(move || {
                let (assets, serz, tmp) = (rw.join("Assets"), rw.join("serz64.exe"), std::env::temp_dir().join("ts-tools-set-bp"));
                Ok(todo
                    .into_iter()
                    .map(|bp| {
                        let info = NewVehicle::read(&bp, false, index.as_deref(), &assets, &serz, &tmp).info;
                        let kind = info.as_ref().and_then(|i| i.kind).unwrap_or_default();
                        (normalize(&bp.path()), kind, info.is_some_and(|i| i.reskin_of.is_some()))
                    })
                    .collect())
            }));
            ctx.request_repaint();
        }
        match chosen.as_ref().filter(|_| ready) {
            Some(s) => {
                let key = PreviewKey { set: s.id.clone(), mode: w.mode, sequence: w.sequence, turn: w.turn, ticked: w.ticked.clone(), generation: st.ed.ws.pend.generation(), version: lib.version };
                if w.preview.as_ref().is_some_and(|p| p.key != key) {
                    w.preview = None;
                }
                if let Some((of, slot)) = w.working.as_mut() {
                    if let Some(done) = poll_slot(ui, slot) {
                        // a result for a choice made since then is dropped
                        if let (Ok((marks, outcomes)), true) = (done, *of == key) {
                            w.preview = Some(Preview { key: key.clone(), marks, outcomes });
                        }
                        w.working = None;
                    }
                }
                if w.preview.is_none() && w.working.is_none() {
                    let parts: Vec<Part> = s
                        .vehicles
                        .iter()
                        .map(|v| {
                            let (kind, reskin) = w.kinds[&normalize(&v.blueprint.path())];
                            Part { blueprint: v.blueprint.clone(), flipped: v.flipped, loaded: v.loaded, kind, reskin }
                        })
                        .collect();
                    let places = places(&pending, w, &file);
                    let (marks, xml, start, trains) = (pending.clone(), st.ed.extras.xml.clone(), st.ed.file.time_base, file.clone());
                    w.working = Some((key, Some(spawn_slot(move || Ok(sr::replace(&marks, &xml, start, &trains, &places, &parts))))));
                    ctx.request_repaint();
                }
            }
            None => w.preview = None,
        }
        let mut keep = true;
        let mut apply = false;
        let screen = ctx.content_rect();
        let size = vec2((screen.width() - 80.0).clamp(640.0, 1100.0), (screen.height() - 220.0).clamp(240.0, 700.0));
        let modal = egui::Modal::new(egui::Id::unique("sets_replace_window")).show(&ctx, |ui| {
            ui.set_width(size.x);
            ui.label(RichText::new(tr("Durch Verband ersetzen")).size(16.0).strong());
            ui.horizontal(|ui| {
                let nr = match (w.selection.first(), w.selection.last()) {
                    (Some(a), Some(b)) if a != b => format!("{a}–{b}"),
                    (Some(a), _) => a.to_string(),
                    _ => String::new(),
                };
                let selection = w.consist.is_some() && side_by_side(&w.selection);
                if ui.add_enabled(selection, egui::Button::selectable(w.mode == Mode::Selection, if selection { tf("Auswahl: Nr. {}", &[&nr]) } else { tr("Auswahl") })).on_disabled_hover_text(tr("Wähle im Zug ein Fahrzeug oder mehrere nebeneinander.")).clicked() {
                    w.mode = Mode::Selection;
                }
                if ui.add_enabled(w.consist.is_some(), egui::Button::selectable(w.mode == Mode::Train, tr("Ganzer Zug"))).clicked() {
                    w.mode = Mode::Train;
                }
                if ui.add(egui::Button::selectable(w.mode == Mode::Many, tr("Mehrere Züge"))).clicked() {
                    w.mode = Mode::Many;
                }
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                ui.set_height(size.y);
                let left = size.x * 0.4;
                ui.vertical(|ui| {
                    ui.set_width(left);
                    let field = ui.add(egui::TextEdit::singleline(&mut w.query).hint_text(tr("Verband oder Fahrzeug suchen …")).desired_width(f32::INFINITY));
                    if ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F))) || std::mem::take(&mut w.focus) {
                        field.request_focus();
                    }
                    let mut step = 0;
                    if field.has_focus() || field.lost_focus() {
                        step = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown) as i32 - i.consume_key(Modifiers::NONE, Key::ArrowUp) as i32);
                        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                            if let Some(Ok(i)) = w.cursor.and_then(|c| rows.get(c)).filter(|r| r.is_ok_and(|i| installed(&lib.list.sets[i]))) {
                                w.chosen = Some(lib.list.sets[*i].id.clone());
                            }
                            field.request_focus();
                        }
                    }
                    if step != 0 {
                        let mut at = w.cursor.unwrap_or(0) as i32 + step;
                        while at >= 0 && (at as usize) < rows.len() && rows[at as usize].is_err() {
                            at += step;
                        }
                        if at >= 0 && (at as usize) < rows.len() {
                            w.cursor = Some(at as usize);
                        }
                    }
                    ui.label(RichText::new(tf("{} passend", &[&listed])).color(MUTED).size(12.0));
                    if let Some(e) = &lib.error {
                        ui.label(RichText::new(tf("Verbände nicht lesbar: {}", &[e])).color(BAD));
                    } else if lib.list.sets.is_empty() {
                        ui.label(RichText::new(tr("Noch keine Verbände. Sie werden unter Rollmaterial angelegt.")).color(MUTED));
                    }
                    if index.is_none() {
                        ui.label(RichText::new(tr("Asset-Index wird aufgebaut …")).color(MUTED));
                    }
                    let mut area = egui::ScrollArea::vertical().id_salt("sets_replace_list").auto_shrink([false, false]);
                    let pitch = ROW + ui.spacing().item_spacing.y;
                    if let Some(c) = w.cursor.filter(|_| step != 0) {
                        area = area.vertical_scroll_offset((c as f32 * pitch - ui.available_height() / 2.0).max(0.0));
                    }
                    area.show_rows(ui, ROW, rows.len(), |ui, range| {
                        for at in range {
                            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                            let i = match rows[at] {
                                Err(group) => {
                                    let text = match group {
                                        Group::Suggested => tr("Vorschläge"),
                                        Group::Here => tr("Für diese Strecke"),
                                        Group::Other => tr("Andere Strecken"),
                                        Group::Installed => tr("Installierte Consists"),
                                    };
                                    ui.painter().text(rect.left_bottom() + vec2(4.0, -6.0), egui::Align2::LEFT_BOTTOM, text, egui::FontId::proportional(12.0), MUTED);
                                    continue;
                                }
                                Ok(i) => i,
                            };
                            let s = &lib.list.sets[i];
                            let usable = installed(s);
                            let on = w.chosen.as_ref() == Some(&s.id);
                            if on {
                                ui.painter().rect_filled(rect, 6.0, SEL);
                            } else if r.hovered() || w.cursor == Some(at) {
                                ui.painter().rect_filled(rect, 6.0, CARD_HOVER);
                            }
                            let clip = ui.painter().with_clip_rect(rect.shrink2(vec2(8.0, 0.0)).intersect(ui.clip_rect()));
                            clip.text(rect.left_top() + vec2(8.0, 4.0), egui::Align2::LEFT_TOP, &s.name, egui::FontId::proportional(13.0), if usable { STRONG } else { MUTED });
                            let first: Vec<String> = s.vehicles.iter().take(3).map(|v| self.vehicle_name(&cache, &v.blueprint)).collect();
                            let mut line = format!("{} · {}", tf("{} Fahrzeuge", &[&s.vehicles.len()]), first.join(", "));
                            // installed consists often share their name: the package tells them apart
                            if let Some(source) = s.id.strip_prefix("installed:") {
                                line = format!("{} · {line}", source.split('\\').take(2).collect::<Vec<_>>().join("\\"));
                            }
                            if !usable && index.is_some() {
                                line = format!("{} · {line}", tr("Fahrzeuge fehlen"));
                            }
                            clip.text(rect.left_top() + vec2(8.0, 22.0), egui::Align2::LEFT_TOP, line, egui::FontId::proportional(11.0), if usable || index.is_none() { MUTED } else { BAD });
                            let r = r.on_hover_text(s.vehicles.iter().take(30).map(|v| full_path(&v.blueprint)).collect::<Vec<_>>().join("\n"));
                            if r.clicked() && usable {
                                w.chosen = Some(s.id.clone());
                                w.cursor = Some(at);
                            }
                        }
                    });
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    if w.mode == Mode::Many {
                        ui.horizontal(|ui| {
                            if ui.radio(!w.sequence, tr("Ganze Züge")).clicked() && w.sequence {
                                w.sequence = false;
                                w.ticks_set = false;
                            }
                            if ui.add_enabled(sequence.is_some(), egui::RadioButton::new(w.sequence, tr("Überall, wo die gewählte Folge steht"))).clicked() && !w.sequence {
                                w.sequence = true;
                                w.ticks_set = false;
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.button(tr("Alle")).clicked() {
                                w.ticked = trains.iter().map(|t| t.0).collect();
                            }
                            if ui.button(tr("Keine")).clicked() {
                                w.ticked.clear();
                            }
                        });
                        egui::ScrollArea::vertical().id_salt("sets_replace_trains").max_height(size.y * 0.3).auto_shrink([false, true]).show(ui, |ui| {
                            for (i, label) in &trains {
                                let mut on = w.ticked.contains(i);
                                if ui.checkbox(&mut on, label).changed() {
                                    if on {
                                        w.ticked.insert(*i);
                                    } else {
                                        w.ticked.remove(i);
                                    }
                                }
                            }
                        });
                        ui.separator();
                    }
                    ui.checkbox(&mut w.turn, tr("Verband andersherum einsetzen"));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().id_salt("sets_replace_preview").auto_shrink([false, false]).show(ui, |ui| {
                        if w.reading.is_some() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(tr("Blueprints lesen …")).color(MUTED));
                            });
                        }
                        if w.working.is_some() && w.preview.is_none() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(tr("Vorschau wird berechnet …")).color(MUTED));
                            });
                        }
                        let Some(p) = &w.preview else {
                            if w.chosen.is_none() {
                                ui.label(RichText::new(tr("Wähle links einen Verband.")).color(MUTED));
                            }
                            return;
                        };
                        if p.outcomes.is_empty() {
                            let hint = if w.mode == Mode::Selection { tr("Wähle im Zug ein Fahrzeug oder mehrere nebeneinander.") } else { tr("Kein Zug gewählt.") };
                            ui.label(RichText::new(hint).color(MUTED));
                        }
                        for o in &p.outcomes {
                            let label = file.iter().find(|c| c.index == o.consist).map(consist_label).unwrap_or_default();
                            ui.label(RichText::new(label).strong());
                            ui.add(egui::Label::new(RichText::new(tf("Vorher: {}", &[&self.set_names(&cache, &o.before)])).color(MUTED).size(12.0)).wrap());
                            match &o.skip {
                                Some(why) => {
                                    ui.add(egui::Label::new(RichText::new(tf("Wird ausgelassen: {}", &[&skip_text(folder, why, &p.marks, &file)])).color(BAD).size(12.0)).wrap());
                                }
                                None => {
                                    ui.add(egui::Label::new(RichText::new(tf("Nachher: {}", &[&self.set_names(&cache, &o.after)])).size(12.0)).wrap());
                                    if o.after.len() > o.before.len() {
                                        ui.add(egui::Label::new(RichText::new(tr("Der Zug wird länger. Ob der Platz am Gleis reicht, ist nicht geprüft.")).color(WARN).size(12.0)).wrap());
                                    }
                                }
                            }
                            ui.add_space(8.0);
                        }
                    });
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let n = w.preview.as_ref().map_or(0, |p| p.outcomes.iter().filter(|o| o.skip.is_none()).count());
                ui.add_enabled_ui(n > 0, |ui| {
                    if theme::primary_button(ui, &tf("Vormerken ({})", &[&n])).on_hover_text(tr("Geschrieben wird erst mit „Speichern“; Strg+Z nimmt alles in einem Schritt zurück.")).clicked() {
                        apply = true;
                    }
                });
                if ui.button(tr("Abbrechen")).clicked() {
                    keep = false;
                }
            });
        });
        if apply {
            if let Some(p) = w.preview.take() {
                st.ed.ws.pend.adopt(p.marks);
                st.ed.vehicles_sel.clear();
                st.ed.vehicle_anchor = None;
                st.ed.ws.clear_insert();
            }
            return false;
        }
        keep && !modal.should_close()
    }
}

/// Violet frames around the tiles of the sets in `standing`; `spans` are the positions each tile stands for (`None`
/// for a vehicle still to be inserted).
pub(crate) fn paint_frames(ui: &egui::Ui, resps: &[egui::Response], spans: &[Option<Vec<usize>>], standing: &Standing) {
    for (_, positions) in standing {
        for (r, span) in resps.iter().zip(spans) {
            if span.as_ref().is_some_and(|s| !s.is_empty() && s.iter().all(|p| positions.contains(p))) {
                let p = ui.painter().with_clip_rect(r.interact_rect.expand(4.0).intersect(ui.clip_rect()));
                if r.interact_rect.is_positive() {
                    p.rect_stroke(r.rect.expand(1.0), 7.0, Stroke::new(2.0, VIOLET), StrokeKind::Outside);
                }
            }
        }
    }
}

/// The names of the sets in the train; a click selects all vehicles of one.
pub(crate) fn name_chips(ui: &mut egui::Ui, standing: &Standing) -> Option<Vec<usize>> {
    if standing.is_empty() {
        return None;
    }
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        for (name, positions) in standing {
            let range = match (positions.first(), positions.last()) {
                (Some(a), Some(b)) => format!("{a}–{b}"),
                _ => String::new(),
            };
            let chip = theme::chip(ui, format!("{name} · {range}"), VIOLET);
            if ui.interact(chip.rect, chip.id.with("pick"), Sense::click()).on_hover_text(tr("Verband: ein Klick wählt alle seine Fahrzeuge.")).clicked() {
                picked = Some(positions.clone());
            }
        }
    });
    ui.add_space(6.0);
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use ts_core::scenario_details::VehicleDetails;
    use ts_core::swap_plan::Origin;
    use ts_core::vehicle_swap::Target;

    #[test]
    fn own_sets_go_before_installed_consists() {
        let vehicle = |id: &str| Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }, flipped: false };
        let set = |ids: &[&str]| TrainSet { id: ids.concat(), name: ids.concat(), routes: Vec::new(), vehicles: ids.iter().map(|i| vehicle(i).into()).collect(), extra: Default::default() };
        let list = TrainSetList { sets: vec![set(&["b", "c"]), set(&["a", "b", "c"]), set(&["d", "e"])], extra: Default::default() };
        let (matcher, installed_matcher) = (Matcher::new(&list.sets[..1]), Matcher::new(&list.sets[1..]));
        let lib = Lib { route: String::new(), stamp: None, checked: Instant::now(), installed: 0, version: 0, own: 1, error: None, matcher, installed_matcher, texts: None, list };
        let chain: Vec<Option<Vehicle>> = ["a", "b", "c", "d", "e"].iter().map(|i| Some(vehicle(i))).collect();
        assert_eq!(find_sets(&lib, &chain), [Found { start: 1, len: 2, set: 0 }, Found { start: 3, len: 2, set: 2 }]);
    }

    #[test]
    fn a_set_takes_the_vehicles_as_the_file_has_them_and_refuses_marked_ones() {
        let bp = |id: &str| BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() };
        let vehicle = |pos: usize, id: &str, flipped| ScenarioVehicle { blueprint: bp(id), number: pos.to_string(), pos, flipped, kind: VehicleKind::Wagon };
        let c = ScenarioConsist { index: 1, vehicles: vec![vehicle(1, "a", false), vehicle(2, "b", true), vehicle(3, "c", false)], has_driver: false, is_player: false, driven: None, service: None };
        let mut extras = ScenarioExtras::default();
        extras.vehicles.insert((1, 1), VehicleDetails { loaded: Some(true), ..Default::default() });
        extras.vehicles.insert((1, 2), VehicleDetails { loaded: Some(true), reskin: Some(bp("skin")), ..Default::default() });
        let get = |p: &PendingSwaps, sel: Option<&[usize]>| {
            let sel: Option<BTreeSet<usize>> = sel.map(|s| s.iter().copied().collect());
            set_vehicles(p, &c, &extras, sel.as_ref()).map(|v| v.into_iter().map(|v| (v.blueprint.id.clone(), v.flipped, v.loaded)).collect::<Vec<_>>())
        };
        let none = PendingSwaps::default();
        // the repaint stays, without a loading state
        assert_eq!(get(&none, None), Ok(vec![("a".into(), false, Some(true)), ("skin".into(), true, None), ("c".into(), false, None)]));
        assert_eq!(get(&none, Some(&[2, 3])), Ok(vec![("skin".into(), true, None), ("c".into(), false, None)]));
        assert_eq!(get(&none, Some(&[1, 3])), Err(NoSet::Gap));
        assert_eq!(get(&none, Some(&[2])), Err(NoSet::Gap));

        let marked = |f: &dyn Fn(&mut PendingSwaps)| {
            let mut p = PendingSwaps::default();
            f(&mut p);
            p
        };
        let flip = marked(&|p| {
            p.edit(1, 1, &bp("a"), |e| e.flip = true);
        });
        assert_eq!(get(&flip, None), Err(NoSet::Marked));
        assert!(get(&flip, Some(&[2, 3])).is_ok());
        let delete = marked(&|p| {
            p.delete(&[(1, 2, bp("b"))]);
        });
        assert_eq!(get(&delete, Some(&[1, 2])), Err(NoSet::Marked));
        let swap = marked(&|p| {
            p.assign(&[Target { consist: 1, pos: 3, flipped: false, old: bp("c") }], &bp("d"), Origin::Manual);
        });
        assert_eq!(get(&swap, None), Err(NoSet::Marked));
        // something new behind the last selected vehicle stands outside the selection, in between it does not
        let insert = marked(&|p| {
            p.edit(1, 2, &bp("b"), |e| e.copies = 1);
        });
        assert!(get(&insert, Some(&[1, 2])).is_ok());
        assert_eq!(get(&insert, Some(&[2, 3])), Err(NoSet::Marked));
        assert_eq!(get(&insert, None), Err(NoSet::Marked));
        let order = marked(&|p| {
            p.change(None, |m| {
                m.order.insert(1, vec![(2, 0), (1, 0), (3, 0)]);
            });
        });
        assert_eq!(get(&order, None), Err(NoSet::Marked));
        let gone = marked(&|p| {
            p.change(None, |m| {
                m.gone.insert(1, false);
            });
        });
        assert_eq!(get(&gone, None), Err(NoSet::Locked));
    }

    #[test]
    fn the_train_type_is_only_told_when_it_is_sure() {
        use VehicleClass as C;
        use VehicleKind as K;
        let of = |v: &[(K, C)]| train_type(v.iter().map(|x| Some(*x)));
        let wagon = (K::Wagon, C::PassengerCoach);
        assert_eq!(of(&[(K::Engine, C::ElectricLoco), wagon]), Some(TrainType::Loco));
        assert_eq!(of(&[(K::Engine, C::Emu), wagon]), Some(TrainType::Unit));
        assert_eq!(of(&[wagon, (K::Unknown, C::FreightWagon)]), Some(TrainType::Wagons));
        assert_eq!(of(&[(K::Engine, C::Unknown), wagon]), None);
        assert_eq!(of(&[(K::Unknown, C::Unknown), wagon]), None);
        assert_eq!(train_type([Some(wagon), None].into_iter()), None);
    }

    #[test]
    fn suggestions_are_usable_of_the_type_and_closest_in_length() {
        let vehicle = |id: &str| Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }, flipped: false };
        let set = |ids: &[&str]| TrainSet { id: ids.concat(), name: ids.concat(), routes: Vec::new(), vehicles: ids.iter().map(|i| vehicle(i).into()).collect(), extra: Default::default() };
        // the standing sequence, one too long, a repeat, another type, not usable, and more of the right length
        let list = [set(&["a", "b"]), set(&["c", "d", "e", "f"]), set(&["c", "d"]), set(&["c", "d"]), set(&["x", "y"]), set(&["u", "v"]), set(&["e", "f", "g"]), set(&["g", "h"]), set(&["i", "j"]), set(&["k", "l"]), set(&["m", "n"])];
        let type_of = |s: &TrainSet| Some(if s.id == "xy" { TrainType::Wagons } else { TrainType::Loco });
        let found = suggest(&list, &[vehicle("a"), vehicle("b")], TrainType::Loco, type_of, |s| s.id != "uv");
        assert_eq!(found, [2, 7, 8, 9, 10]);
        let found = suggest(&list[..7], &[vehicle("a"), vehicle("b")], TrainType::Loco, type_of, |s| s.id != "uv");
        assert_eq!(found, [2, 6, 1]);
    }

    #[test]
    fn only_neighbours_stand_side_by_side() {
        assert!(side_by_side(&[2]) && side_by_side(&[2, 3, 4]));
        assert!(!side_by_side(&[]) && !side_by_side(&[2, 4]));
    }
}
