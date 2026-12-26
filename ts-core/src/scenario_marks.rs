//! Everything besides the vehicle marks of [`crate::swap_plan::PendingSwaps`] that changes a scenario before
//! "Speichern": actions on trains and on all trains ([`TrainOp`]), deleted trains and the values of
//! `ScenarioProperties.xml` ([`PropsMarks`]), and the one write of all marks ([`save_marks_in`]).
//!
//! Order of the write (consist numbers are those of the file as it is now): the vehicle swaps; the train actions in the
//! order they were marked (all keep the consists where they are, inserted ones are appended); the vehicle changes,
//! copies and deletions; start speeds (they go into the first vehicle that is left); deleted consists, last first.
//! `Scenario.bin` and `ScenarioProperties.xml` are written as one change.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use crate::route::BlueprintRef;
use crate::scenario_consists::{self as scc, MarkRefusal, PlayerRefusal, ScenarioConsist};
use crate::scenario_fields as sf;
use crate::scenario_props::{self as sp, Trains};
use crate::scenario_stops::{self as stops, StopTimes};
use crate::scenario_time::{self as stime, ShiftOptions, TimeRefusal};
use crate::swap_plan::Edit;
use crate::vehicle_swap::{self as vs, NewVehicle, SwapReport, Target};
use crate::weather::WeatherRef;

/// One marked action on the trains. Consist numbers are 1-based, as in [`ScenarioConsist::index`].
#[derive(Debug, Clone, PartialEq)]
pub enum TrainOp {
    /// The service name (EN/FR/IT/DE/ES).
    Rename { consist: usize, name: String },
    /// Start time in seconds after midnight.
    StartTime { consist: usize, secs: i64 },
    /// Distance in metres at which the computer train starts.
    Trigger { consist: usize, metres: f32 },
    Class { consist: usize, class: i32 },
    /// The times of stop `stop` (see [`crate::scenario_stops`]), seconds after the service start.
    Stop { consist: usize, stop: usize, times: StopTimes },
    /// Make it the player's train.
    Player { consist: usize },
    /// Replace the consist by `fragment` (a whole `<cConsist>` of another scenario); `from` names its source.
    /// `start` is the scenario start of the source, which the times of the fragment count from.
    Replace { consist: usize, from: String, fragment: Arc<str>, start: Option<f32> },
    /// Append a saved loose consist.
    Insert { name: String, fragment: Arc<str> },
    /// Load or unload all wagons.
    LoadAll { on: bool },
    /// Shift all train start times; `with_start` = the scenario start was moved along by the same step, `card` = the
    /// step of "move the trains along" of the start time card.
    Shift { secs: i64, with_start: bool, card: bool },
    /// Shift start times (past midnight they exceed 24 h; negative is refused) and/or set the start speed (stored value) of all or the player train.
    EditTrains { player_only: bool, secs: Option<f32>, speed: Option<f32> },
}

impl TrainOp {
    /// The one consist the action is about.
    pub fn consist(&self) -> Option<usize> {
        match self {
            TrainOp::Rename { consist, .. } | TrainOp::StartTime { consist, .. } | TrainOp::Trigger { consist, .. } | TrainOp::Class { consist, .. } | TrainOp::Stop { consist, .. } | TrainOp::Player { consist } | TrainOp::Replace { consist, .. } => Some(*consist),
            _ => None,
        }
    }

    /// Whether `next`, marked right after `self`, simply takes its place.
    fn replaced_by(&self, next: &TrainOp) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(next)
            && match next {
                TrainOp::Rename { .. } | TrainOp::StartTime { .. } | TrainOp::Trigger { .. } | TrainOp::Class { .. } => self.consist() == next.consist(),
                TrainOp::Player { .. } | TrainOp::LoadAll { .. } => true,
                _ => false,
            }
    }
}

/// Marked values of `ScenarioProperties.xml`; `None` / missing = as in the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropsMarks {
    /// Display name per language (`crate::LANGUAGES` names).
    pub names: BTreeMap<String, String>,
    pub description: Option<String>,
    pub briefing: Option<String>,
    pub author: Option<String>,
    pub duration: Option<i32>,
    pub day: Option<i32>,
    pub month: Option<i32>,
    pub year: Option<i32>,
    /// Seconds after midnight.
    pub start: Option<f32>,
    pub season: Option<String>,
    pub weather: Option<WeatherRef>,
    pub class: Option<String>,
}

impl PropsMarks {
    pub fn count(&self) -> usize {
        usize::from(!self.names.is_empty()) + [self.description.is_some(), self.briefing.is_some(), self.author.is_some(), self.duration.is_some(), self.day.is_some(), self.month.is_some(), self.year.is_some(), self.start.is_some(), self.season.is_some(), self.weather.is_some(), self.class.is_some()].iter().filter(|x| **x).count()
    }

    /// Only names are marked: they can be written for a scenario that lies in an `.ap` (as a loose override).
    pub fn only_names(&self) -> bool {
        self.count() == usize::from(!self.names.is_empty())
    }
}

/// The marks of one scenario that are no vehicle marks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScenarioMarks {
    /// In the order they were marked.
    pub ops: Vec<TrainOp>,
    /// Consists to delete; `true` = only if it has no vehicle then ("delete empty consists").
    pub gone: BTreeMap<usize, bool>,
    /// Per consist an action or deletion is about: the vehicles it had when marked. The write checks them.
    pub expect: BTreeMap<usize, Vec<String>>,
    /// Per consist the new order of its vehicles (see [`Item`]).
    pub order: BTreeMap<usize, Vec<Item>>,
    pub props: PropsMarks,
}

/// A vehicle of a train as it will be written: (position in the file, 0) = the vehicle there with its copies,
/// (position, j + 1) = the j-th vehicle to be inserted behind it.
pub type Item = (usize, usize);

/// `base` (the items in the order of the file) brought into `order`. An item `order` does not name (added later) goes
/// behind the one in front of it in `base`; an item of `order` that is not in `base` is left out.
pub fn arrange(base: &[Item], order: &[Item]) -> Vec<Item> {
    let mut out: Vec<Item> = order.iter().copied().filter(|i| base.contains(i)).collect();
    for (k, item) in base.iter().enumerate() {
        if !out.contains(item) {
            let at = base[..k].iter().rev().find_map(|p| out.iter().position(|x| x == p)).map_or(0, |i| i + 1);
            out.insert(at, *item);
        }
    }
    out
}

/// The vehicle list a consist is recognised by.
pub fn signature(c: &ScenarioConsist) -> Vec<String> {
    c.vehicles.iter().map(|v| crate::assets::normalize(&v.blueprint.path())).collect()
}

impl ScenarioMarks {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.gone.is_empty() && self.order.is_empty() && self.props.count() == 0
    }

    /// Number of marked changes.
    pub fn count(&self) -> usize {
        self.ops.len() + self.gone.len() + self.order.len() + self.props.count()
    }

    /// Whether `Scenario.bin` has something to do.
    pub fn touches_trains(&self) -> bool {
        !self.ops.is_empty() || !self.gone.is_empty() || !self.order.is_empty()
    }

    /// The vehicles of the consist cannot be marked: it is replaced or deleted.
    pub fn locked(&self, consist: usize) -> bool {
        self.gone.get(&consist) == Some(&false) || self.replacement(consist).is_some()
    }

    /// The consist that replaces `consist`: its source and XML.
    pub fn replacement(&self, consist: usize) -> Option<(&str, &str)> {
        self.ops.iter().rev().find_map(|o| match o {
            TrainOp::Replace { consist: c, from, fragment, .. } if *c == consist => Some((from.as_str(), &**fragment)),
            _ => None,
        })
    }

    /// Something about this one consist is marked.
    pub fn targets_consist(&self, consist: usize) -> bool {
        self.gone.contains_key(&consist) || self.order.contains_key(&consist) || self.ops.iter().any(|o| o.consist() == Some(consist))
    }

    /// Adds an action. Taking over another consist drops the earlier actions on this one.
    pub fn push(&mut self, op: TrainOp) {
        if let TrainOp::Replace { consist, .. } = op {
            self.ops.retain(|o| o.consist() != Some(consist));
        }
        if let TrainOp::Shift { secs, with_start, card: false } = op {
            if let Some(TrainOp::Shift { secs: last, with_start: w, card: false }) = self.ops.last_mut() {
                if *w == with_start {
                    *last += secs;
                    if *last == 0 {
                        self.ops.pop();
                    }
                    return;
                }
            }
        }
        // one mark per stop: the newest values count
        if let TrainOp::Stop { consist, stop, .. } = op {
            self.drop_stop(consist, stop);
        }
        if self.ops.last().is_some_and(|last| last.replaced_by(&op)) {
            self.ops.pop();
        }
        self.ops.push(op);
    }

    /// Takes the mark of one stop back.
    pub fn drop_stop(&mut self, consist: usize, stop: usize) {
        self.ops.retain(|o| !matches!(o, TrainOp::Stop { consist: c, stop: s, .. } if *c == consist && *s == stop));
    }

    /// Marks consist `consist` for deletion; its other actions are dropped.
    pub fn delete_consist(&mut self, consist: usize) {
        self.ops.retain(|o| o.consist() != Some(consist));
        self.gone.insert(consist, false);
    }

    /// Takes every mark of the train back.
    pub fn forget_consist(&mut self, consist: usize) {
        self.ops.retain(|o| o.consist() != Some(consist));
        self.gone.remove(&consist);
        self.order.remove(&consist);
    }

    /// Sum of the "shift all" steps that also moved the scenario start.
    pub fn shifted_with_start(&self) -> i64 {
        self.ops.iter().map(|o| match o {
            TrainOp::Shift { secs, with_start: true, card: false } => *secs,
            _ => 0,
        }).sum()
    }

    /// Sets the step of "move the trains along" of the start time card (`0` removes it).
    pub fn set_card_shift(&mut self, secs: i64) {
        let at = self.ops.iter().position(|o| matches!(o, TrainOp::Shift { card: true, .. }));
        match at {
            Some(i) if secs == 0 => {
                self.ops.remove(i);
            }
            Some(i) => self.ops[i] = TrainOp::Shift { secs, with_start: false, card: true },
            None if secs != 0 => self.ops.push(TrainOp::Shift { secs, with_start: false, card: true }),
            None => {}
        }
    }

    pub fn has_card_shift(&self) -> bool {
        self.ops.iter().any(|o| matches!(o, TrainOp::Shift { card: true, .. }))
    }

    /// The consists as they will be (name, start time, class, player, replaced trains), for showing them; deleted ones
    /// stay in the list, inserted ones are not in it.
    pub fn preview(&self, consists: &[ScenarioConsist]) -> Vec<ScenarioConsist> {
        let mut out = consists.to_vec();
        for op in &self.ops {
            match op {
                TrainOp::Rename { consist, name } => service(&mut out, *consist, |s| s.name = name.clone()),
                TrainOp::StartTime { consist, secs } => service(&mut out, *consist, |s| set_start(s, *secs as f32)),
                TrainOp::Class { consist, class } => service(&mut out, *consist, |s| s.class_code = *class),
                TrainOp::Player { consist } => {
                    for c in &mut out {
                        c.is_player = c.index == *consist;
                    }
                }
                TrainOp::Replace { consist, fragment, .. } => {
                    if let (Some(slot), Some(mut new)) = (out.iter_mut().find(|c| c.index == *consist), scc::parse_scenario_consists(fragment).into_iter().next()) {
                        new.index = *consist;
                        *slot = new;
                    }
                }
                TrainOp::Shift { secs, .. } => {
                    for s in out.iter_mut().filter_map(|c| c.service.as_mut()) {
                        set_start(s, s.start_secs + *secs as f32);
                    }
                }
                TrainOp::EditTrains { player_only, secs: Some(d), .. } => {
                    for c in out.iter_mut().filter(|c| !*player_only || c.is_player) {
                        if let Some(s) = c.service.as_mut() {
                            set_start(s, (s.start_secs + d).round());
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }
}

fn set_start(s: &mut scc::ServiceInfo, secs: f32) {
    s.start_secs = secs;
}

fn service(list: &mut [ScenarioConsist], consist: usize, f: impl FnOnce(&mut scc::ServiceInfo)) {
    if let Some(s) = list.iter_mut().find(|c| c.index == consist).and_then(|c| c.service.as_mut()) {
        f(s);
    }
}

/// Why nothing was written: which marked change does not fit the file.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// The consist is not the one that was marked (the file changed meanwhile).
    Stale(usize),
    /// Action number `.0` of [`ScenarioMarks::ops`] failed; `.1` says why for "make player train".
    Op(usize, Option<PlayerRefusal>),
    Vehicle(MarkRefusal),
    /// The consist could not be deleted.
    Consist(usize),
    /// The times of a train cannot follow the changed start times.
    Time(TimeRefusal),
    /// A value of `ScenarioProperties.xml`, with the reason.
    Props(String),
}

/// Applies the train actions, vehicle marks and consist deletions to the XML of a `Scenario.bin` (swaps already
/// done). All or nothing: the first change that does not fit is returned.
pub fn apply_scenario_xml(xml: &str, marks: &ScenarioMarks, edits: &[(usize, usize, Edit)], deletes: &[(usize, usize, BlueprintRef)]) -> Result<String, Refusal> {
    apply_scenario_xml_with(xml, marks, edits, deletes, &[], None)
}

/// Moves the timetables of the computer trains after the actions `marks` turned `xml` into `out`: each by the change of
/// its train start minus the change of the scenario start, so it keeps its clock times unless both move together. A
/// train taken over from another scenario is measured against that train and that scenario's start. A train that is the
/// player's before or after keeps its values: they move with the scenario start.
fn retime_trains(xml: &str, out: &str, marks: &ScenarioMarks, file_start: Option<f32>) -> Result<String, Refusal> {
    let moves = marks.ops.iter().any(|o| matches!(o, TrainOp::StartTime { .. } | TrainOp::Shift { .. } | TrainOp::EditTrains { secs: Some(_), .. } | TrainOp::Replace { .. }));
    if !moves && marks.props.start.is_none_or(|s| Some(s) == file_start) {
        return Ok(out.to_string());
    }
    let mut base: BTreeMap<usize, (ScenarioConsist, Option<f32>)> = scc::parse_scenario_consists(xml).into_iter().map(|c| (c.index, (c, file_start))).collect();
    for op in &marks.ops {
        if let TrainOp::Replace { consist, fragment, start, .. } = op {
            if let Some(c) = scc::parse_scenario_consists(fragment).into_iter().next() {
                base.insert(*consist, (c, *start));
            }
        }
    }
    let new_start = marks.props.start.or(file_start);
    let steps: BTreeMap<usize, Option<f64>> = scc::parse_scenario_consists(out)
        .iter()
        .filter_map(|now| {
            let (old, old_start) = base.get(&now.index)?;
            let (a, b) = (old.service.as_ref()?, now.service.as_ref()?);
            if old.is_player || now.is_player {
                return None;
            }
            let train = b.start_secs as f64 - a.start_secs as f64;
            let scenario = match (*old_start, new_start) {
                (Some(o), Some(n)) => Some(n as f64 - o as f64),
                // neither is known and nothing changes it: the file as it is
                (None, None) if marks.props.start.is_none() && !marks.replacement(now.index).is_some() => Some(0.0),
                _ => None,
            };
            Some((now.index, scenario.map(|s| train - s)))
        })
        .collect();
    stime::retime(out, |c| steps.get(&c).copied().unwrap_or(Some(0.0))).map_err(Refusal::Time)
}

/// [`apply_scenario_xml`] with the read blueprints of the inserted vehicles (see [`scc::apply_marks_with`]) and the
/// scenario start as `ScenarioProperties.xml` has it now, which a changed one and the times are measured against.
pub fn apply_scenario_xml_with(xml: &str, marks: &ScenarioMarks, edits: &[(usize, usize, Edit)], deletes: &[(usize, usize, BlueprintRef)], added: &[NewVehicle], file_start: Option<f32>) -> Result<String, Refusal> {
    let mut out = xml.to_string();
    // the consists each start speed goes to, fixed at the place of its action
    let mut speeds: Vec<(usize, usize, f32)> = Vec::new();
    for (i, op) in marks.ops.iter().enumerate() {
        let refused = Refusal::Op(i, None);
        let next = match op {
            TrainOp::Rename { consist, name } => scc::rename_consist(&out, *consist, name),
            TrainOp::StartTime { consist, secs } => scc::set_consist_start_secs(&out, *consist, *secs),
            TrainOp::Trigger { consist, metres } => scc::set_trigger_distance(&out, *consist, *metres),
            TrainOp::Class { consist, class } => scc::set_service_class(&out, *consist, *class).or_else(|| if *class == 0 { scc::reset_service_class(&out, *consist) } else { None }),
            // written after the times have moved: typed values are meant as they are
            TrainOp::Stop { .. } => Some(out.clone()),
            TrainOp::Player { consist } => match scc::player_consist(&out, *consist, false) {
                Ok((x, _)) => Some(x),
                Err(PlayerRefusal::AlreadyPlayer) => continue,
                Err(why) => return Err(Refusal::Op(i, Some(why))),
            },
            TrainOp::Replace { consist, fragment, .. } => {
                // a speed marked before belongs to the train that goes
                speeds.retain(|s| s.1 != *consist);
                scc::transfer_consist(&out, *consist, fragment, 1)
            }
            TrainOp::Insert { fragment, .. } => scc::insert_consist(&out, fragment).map(|x| x.xml),
            TrainOp::LoadAll { on: true } => Some(scc::load_wagons(&out).0),
            TrainOp::LoadAll { on: false } => Some(scc::unload_wagons(&out).0),
            TrainOp::Shift { secs, .. } => stime::shift_scenario_xml(&out, *secs, ShiftOptions { train_starts: true, scenario_start: false }).ok().map(|x| x.0),
            TrainOp::EditTrains { player_only, secs, speed } => {
                let which = if *player_only { Trains::PlayerOnly } else { Trains::All };
                if let Some(v) = speed {
                    let mut n = 1;
                    while let Some((a, b)) = scc::consist_span(&out, n) {
                        if sp::edit_trains(&out[a..b], which, None, None).1 > 0 {
                            speeds.push((i, n, *v));
                        }
                        n += 1;
                    }
                }
                let new = match secs {
                    Some(d) => sp::edit_trains(&out, which, Some(*d), None).0,
                    None => out.clone(),
                };
                if secs.is_some() {
                    if let Some(c) = scc::parse_scenario_consists(&new).iter().find(|c| c.service.as_ref().is_some_and(|s| s.start_secs < 0.0)) {
                        return Err(Refusal::Time(TimeRefusal::NegativeStart { consist: c.index }));
                    }
                }
                Some(new)
            }
        };
        out = next.ok_or(refused)?;
    }
    out = retime_trains(xml, &out, marks, file_start)?;
    for (i, op) in marks.ops.iter().enumerate() {
        if let TrainOp::Stop { consist, stop, times } = op {
            out = stops::set_stop(&out, *consist, *stop, *times).ok_or(Refusal::Op(i, None))?;
        }
    }
    if !(edits.is_empty() && deletes.is_empty()) {
        out = scc::apply_marks_with(&out, edits, deletes, added).map_err(Refusal::Vehicle)?;
    }
    // the train made the player's has a locomotive, now that the new vehicles are in
    if let Some((i, consist)) = marks.ops.iter().enumerate().rev().find_map(|(i, o)| match o {
        TrainOp::Player { consist } => Some((i, *consist)),
        _ => None,
    }) {
        if !scc::parse_scenario_consists(&out).iter().any(|c| c.index == consist && c.vehicles.iter().any(|v| v.kind == scc::VehicleKind::Engine)) {
            return Err(Refusal::Op(i, Some(PlayerRefusal::NoEngine)));
        }
    }
    // the new order comes last: by then every vehicle to be written is there, in the order of the file
    for (&consist, order) in &marks.order {
        let n = scc::parse_scenario_consists(xml).iter().find(|c| c.index == consist).map(|c| c.vehicles.len()).ok_or(Refusal::Consist(consist))?;
        let (mut base, mut sizes) = (Vec::new(), Vec::new());
        for p in 1..=n {
            let edit = edits.iter().find(|e| e.0 == consist && e.1 == p).map(|e| &e.2);
            // what is inserted behind a deleted vehicle still comes in
            if !deletes.iter().any(|d| d.0 == consist && d.1 == p) {
                base.push((p, 0));
                sizes.push(1 + edit.map_or(0, |e| e.copies));
            }
            for j in 0..edit.map_or(0, |e| e.add.len()) {
                base.push((p, j + 1));
                sizes.push(1);
            }
        }
        let mut at = 1;
        let at: Vec<usize> = sizes.iter().map(|s| {
            at += s;
            at - s
        }).collect();
        let perm: Vec<usize> = arrange(&base, order).iter().filter_map(|i| base.iter().position(|b| b == i)).flat_map(|k| at[k]..at[k] + sizes[k]).collect();
        out = scc::reorder_vehicles(&out, consist, &perm).ok_or(Refusal::Consist(consist))?;
    }
    for (i, consist, speed) in speeds {
        let (a, b) = scc::consist_span(&out, consist).ok_or(Refusal::Op(i, None))?;
        let block = sp::edit_trains(&out[a..b], Trains::All, None, Some(speed)).0;
        out.replace_range(a..b, &block);
    }
    for (&consist, &only_empty) in marks.gone.iter().rev() {
        if only_empty {
            let (a, b) = scc::consist_span(&out, consist).ok_or(Refusal::Consist(consist))?;
            if out[a..b].contains("<cOwnedEntity") {
                continue;
            }
        }
        let (x, n) = scc::delete_consist(&out, consist);
        if n != 1 {
            return Err(Refusal::Consist(consist));
        }
        out = x;
    }
    Ok(out)
}

/// Applies the marked values to the text of a `ScenarioProperties.xml`; only marked values change.
pub fn apply_props(xml: &str, m: &PropsMarks) -> Result<String, String> {
    let miss = |t: &str| format!("<{t}> fehlt in ScenarioProperties.xml");
    let mut x = xml.to_string();
    if !m.names.is_empty() {
        let names = m.names.iter().map(|(l, t)| (l.clone(), Some(t.clone()))).collect();
        x = sf::with_names(&x, &names).map_err(|e| e.to_string())?;
    }
    for (tag, text) in [("Description", &m.description), ("Briefing", &m.briefing)] {
        if let Some(t) = text {
            x = sf::with_localised(&x, tag, t).ok_or_else(|| miss(tag))?;
        }
    }
    if let Some(a) = &m.author {
        if a.contains(['\r', '\n']) {
            return Err("Autor: bitte ohne Zeilenumbruch.".into());
        }
        x = sf::with_plain(&x, "Author", a).ok_or_else(|| miss("Author"))?;
    }
    for (tag, value, range) in [("DurationMins", m.duration, 0..=100_000), ("StartDD", m.day, 1..=31), ("StartMM", m.month, 1..=12), ("StartYYYY", m.year, 1..=9999)] {
        if let Some(v) = value {
            if !range.contains(&v) {
                return Err(format!("<{tag}>: {v} ist nicht erlaubt"));
            }
            x = sf::with_int(&x, tag, v).ok_or_else(|| miss(tag))?;
        }
    }
    if let Some(t) = m.start {
        if !(0.0..86400.0).contains(&t) {
            return Err("die Szenario-Startzeit muss zwischen 00:00 und 24:00 liegen".into());
        }
        x = sp::with_start_time(&x, t).ok_or_else(|| miss("StartTime"))?;
    }
    if let Some(s) = &m.season {
        x = sp::with_season(&x, s).ok_or_else(|| miss("Season"))?;
    }
    if let Some(w) = &m.weather {
        x = crate::weather::with_weather(&x, w).ok_or_else(|| miss("WeatherBlueprint"))?;
    }
    if let Some(c) = &m.class {
        if !sp::KNOWN_CLASSES.contains(&c.as_str()) {
            return Err(format!("unbekannte Szenario-Klasse {c}"));
        }
        x = sp::with_class(&x, c).ok_or_else(|| miss("ScenarioClass"))?;
    }
    Ok(x)
}

/// Everything marked of one scenario.
pub struct SaveInput<'a> {
    pub jobs: &'a [(Vec<Target>, NewVehicle)],
    pub renew_numbers: bool,
    pub edits: &'a [(usize, usize, Edit)],
    pub deletes: &'a [(usize, usize, BlueprintRef)],
    pub marks: &'a ScenarioMarks,
    /// The blueprints of the vehicles in [`Edit::add`], read; each needs its kind.
    pub added: &'a [NewVehicle],
}

/// What [`save_marks_in`] did.
#[derive(Debug, Default)]
pub struct SaveReport {
    /// The report of the swaps, when something was swapped.
    pub swap: Option<SwapReport>,
    /// Inserted consists whose products could not be added to the preload list (no loose `ScenarioProperties.xml`).
    pub no_preload: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SaveError {
    /// A change does not fit; nothing was written.
    Refused(Refusal),
    /// Reading, converting, checking or writing failed; both files are as before.
    Failed(String),
    /// Writing failed and the old bytes could not be put back.
    RestoreFailed(String),
}

/// The text of the `Scenario.bin` as it is to be written, and `props` with what follows from the vehicle changes.
/// The last value: wagon numbers were renewed.
fn planned_scenario(xml: &str, mut props: Option<String>, loose_props: bool, input: &SaveInput, file_start: Option<f32>, report: &mut SaveReport) -> Result<(String, Option<String>, bool), SaveError> {
    let failed = |e: String| SaveError::Failed(e);
    let marks = input.marks;
    let original = props.clone();
    let mut text = xml.to_string();
    let mut numbers = None;
    if !input.jobs.is_empty() {
        let swaps = vs::swap_text(&text, input.jobs, true, input.renew_numbers).map_err(failed)?;
        if let Some(p) = &props {
            if loose_props || marks.props.count() > 0 {
                let (x, c) = crate::swap_fixup::update_props(p, &swaps.sets, &swaps.player);
                let mut rep = swaps.report.clone();
                rep.props = c;
                report.swap = Some(rep);
                props = Some(x);
            }
        }
        if report.swap.is_none() {
            report.swap = Some(swaps.report.clone());
        }
        numbers = (swaps.report.renumbered > 0).then_some(());
        text = swaps.xml;
    }
    // a new vehicle whose kind is not known would keep the component of the vehicle it is copied from
    let read = |bp: &BlueprintRef| input.added.iter().find(|n| crate::assets::normalize(&n.blueprint.path()) == crate::assets::normalize(&bp.path()));
    for bp in input.edits.iter().flat_map(|e| &e.2.add) {
        match read(bp) {
            Some(n) if n.info.as_ref().is_some_and(|i| i.kind.is_some()) => {}
            _ => return Err(failed(format!("{}: Blueprint nicht lesbar – das Fahrzeug lässt sich nicht einfügen, nichts geschrieben", bp.path()))),
        }
    }
    let out = apply_scenario_xml_with(&text, marks, input.edits, input.deletes, input.added, file_start).map_err(SaveError::Refused)?;
    let vehicles_change = !input.jobs.is_empty() || !input.deletes.is_empty() || input.edits.iter().any(|e| !e.2.add.is_empty());
    if let (Some(p), Some(old), true) = (&props, &original, vehicles_change && (loose_props || marks.props.count() > 0)) {
        let vehicles: Vec<&NewVehicle> = input.jobs.iter().map(|j| &j.1).chain(input.added).collect();
        let (x, players) = crate::swap_fixup::follow_player(old, p, xml, &out, &vehicles);
        if let Some(swap) = report.swap.as_mut() {
            swap.props.player = players;
        }
        props = Some(x);
    }
    Ok((out, props, numbers.is_some()))
}

/// Writes all marks of scenario `folder` at once. Both new files are computed and checked first (the `Scenario.bin`
/// compiled with `serz64` and read back); then each file that changes gets a numbered backup and both are written as
/// one change: if one write fails, both keep their old bytes. Their `.MD5` files are deleted. For a scenario in an
/// `.ap`, names alone are written as a loose `ScenarioProperties.xml`.
pub fn save_marks_in(route_dir: &Path, folder: &str, input: &SaveInput, serz: &Path, work: &Path) -> Result<SaveReport, SaveError> {
    let failed = |e: String| SaveError::Failed(e);
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(failed("ungültiger Ordnername".into()));
    }
    let dir = route_dir.join("Scenarios").join(folder);
    let (bin_file, props_file) = (dir.join("Scenario.bin"), dir.join("ScenarioProperties.xml"));
    let marks = input.marks;
    let inserts: Vec<&str> = marks.ops.iter().filter_map(|o| match o {
        TrainOp::Insert { fragment, .. } => Some(&**fragment),
        _ => None,
    }).collect();
    let marked_bin = !(input.jobs.is_empty() && input.edits.is_empty() && input.deletes.is_empty()) || marks.touches_trains();
    let loose_props = props_file.is_file();
    if !loose_props && marks.props.count() > 0 && !marks.props.only_names() {
        return Err(SaveError::Refused(Refusal::Props("ScenarioProperties.xml liegt nur in einer .ap-Datei (erst klonen oder entpacken)".into())));
    }
    let old_props: Option<String> = if loose_props {
        Some(String::from_utf8(std::fs::read(&props_file).map_err(|e| failed(e.to_string()))?).map_err(|_| failed("ScenarioProperties.xml ist kein gültiges UTF-8".into()))?)
    } else if marks.props.count() > 0 {
        Some(sf::read_props_text(route_dir, folder).map_err(|e| failed(e.to_string()))?.0)
    } else {
        None
    };
    // also a scenario whose ScenarioProperties.xml only lies in an archive has a start the times count from
    let file_start = old_props.as_deref().and_then(sp::start_time).or_else(|| sf::scenario_start(route_dir, folder));
    // a changed scenario start moves the times of the computer trains in Scenario.bin
    let start_changes = marks.props.start.is_some() && marks.props.start != file_start;
    let touches_bin = marked_bin || start_changes;
    let mut props = old_props.clone();
    let mut report = SaveReport::default();
    let mut writes: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    if touches_bin {
        let loose_bin = bin_file.is_file();
        if marked_bin && !loose_bin {
            return Err(failed("Scenario.bin liegt nicht lose im Ordner (nur in .ap)".into()));
        }
        let xml = if loose_bin { crate::editor::open_document(&bin_file, serz, work) } else { scc::read_scenario_xml(route_dir, folder, serz, work) }.map_err(|e| failed(format!("Scenario.bin nicht lesbar: {e}")))?;
        let before = scc::parse_scenario_consists(&xml);
        for (c, want) in marks.expect.iter().filter(|(c, _)| marks.targets_consist(**c)) {
            if before.iter().find(|x| x.index == *c).map(signature).as_ref() != Some(want) {
                return Err(SaveError::Refused(Refusal::Stale(*c)));
            }
        }
        let (out, new_props, numbers) = planned_scenario(&xml, props.take(), loose_props, input, file_start, &mut report)?;
        props = new_props;
        // only the start time is marked and no train has times to move: Scenario.bin stays as it is
        if marked_bin || out != xml {
            if !loose_bin {
                return Err(failed("Scenario.bin liegt nur in einer .ap-Datei, die Fahrplanzeiten der KI-Züge müssten sich aber ändern (erst entpacken)".into()));
            }
            let (bytes, back) = crate::editor::compile_checked(&out, serz, work).map_err(|e| failed(format!("Umwandeln fehlgeschlagen: {e}")))?;
            let stops_differ = marks.ops.iter().filter_map(TrainOp::consist).any(|c| stops::stops(&out, c) != stops::stops(&back, c));
            let near = |a: &[Vec<f32>], b: &[Vec<f32>]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01));
            if stops_differ || !near(&stime::timetable_values(&out), &stime::timetable_values(&back)) || scc::parse_scenario_consists(&out) != scc::parse_scenario_consists(&back) || (numbers && vs::number_counts(&out) != vs::number_counts(&back)) {
                return Err(failed("Prüfung der umgewandelten Datei fehlgeschlagen – nichts geschrieben".into()));
            }
            writes.push((bin_file, bytes));
        }
    }
    let added: Vec<&NewVehicle> = input.added.iter().filter(|_| input.edits.iter().any(|e| !e.2.add.is_empty())).collect();
    if !(inserts.is_empty() && added.is_empty()) {
        match &props {
            Some(p) => {
                let mut sets: Vec<(String, String)> = Vec::new();
                for f in &inserts {
                    sets.extend(scc::blueprint_sets(f));
                }
                sets.extend(added.iter().flat_map(|n| n.preload_sets()));
                let mut seen = BTreeSet::new();
                sets.retain(|(p, q)| seen.insert((p.to_lowercase(), q.to_lowercase())));
                props = Some(crate::swap_fixup::update_props(p, &sets, &[]).0);
            }
            None => report.no_preload = true,
        }
    }
    if let Some(p) = &props {
        let new = apply_props(p, &marks.props).map_err(|e| SaveError::Refused(Refusal::Props(e)))?;
        // unchanged text is not written; a scenario in an .ap gets the loose file only when something changes
        if old_props.as_ref() != Some(&new) {
            writes.push((props_file.clone(), new.into_bytes()));
        }
    }
    if writes.is_empty() {
        return Ok(report);
    }
    for (p, _) in writes.iter().filter(|(p, _)| p.is_file()) {
        crate::editor::backup_rotating(p).map_err(|e| failed(format!("Sicherung fehlgeschlagen: {e}")))?;
    }
    let made_dir = !dir.is_dir();
    if made_dir {
        std::fs::create_dir_all(&dir).map_err(|e| failed(e.to_string()))?;
    }
    if let Err(e) = crate::editor::commit_files(&writes) {
        if made_dir {
            let _ = std::fs::remove_dir(&dir);
        }
        return Err(match e {
            crate::editor::CommitError::NothingWritten(e) => failed(format!("Schreiben fehlgeschlagen, alles zurückgesetzt: {e}")),
            crate::editor::CommitError::RestoreFailed(e) => SaveError::RestoreFailed(e),
        });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap_plan::PendingSwaps;

    fn blueprint(id: &str) -> BlueprintRef {
        BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }
    }

    fn vehicle(id: &str, n: &str, loaded: bool) -> String {
        let cargo = format!("<cCargoComponent><IsPreLoaded d:type=\"cDeltaString\">{}</IsPreLoaded></cCargoComponent>", if loaded { "eTrue" } else { "eFalse" });
        let comp = if id.starts_with("loco") { "cEngine" } else { "cWagon" };
        format!("<cOwnedEntity><{comp}><Flipped d:type=\"bool\">0</Flipped><UniqueNumber d:type=\"cDeltaString\">{n}</UniqueNumber>{cargo}<TotalMass d:type=\"sFloat32\">80</TotalMass><Speed d:type=\"sFloat32\">0</Speed></{comp}><BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID></cOwnedEntity>")
    }

    fn train(d: u32, name: &str, player: u8, start: u32, vehicles: &[String]) -> String {
        let loc: String = ["English", "French", "Italian", "German", "Spanish"].iter().map(|l| format!("<{l} d:type=\"cDeltaString\">{name}</{l}>")).collect();
        let v = vehicles.concat();
        format!("<Record>\n<cConsist d:id=\"{d}\">\n<RailVehicles>{v}</RailVehicles>\n<DriverEngineIndex d:type=\"sInt32\">0</DriverEngineIndex><Driver><cDriver d:id=\"9{d}\"><FinalDestination><d:nil/></FinalDestination><ServiceName><Localisation-cUserLocalisedString>{loc}</Localisation-cUserLocalisedString></ServiceName><PlayerDriver d:type=\"bool\">{player}</PlayerDriver><ServiceClass d:type=\"sInt32\">3</ServiceClass><StartTime d:type=\"sFloat32\" d:alt_encoding=\"0000000000000000\">{start}</StartTime>\n<StartSpeed d:type=\"sFloat32\">0</StartSpeed></cDriver></Driver></cConsist>\n</Record>")
    }

    fn scenario() -> String {
        format!(
            "<cRecordSet>\n{}\n{}\n{}\n</cRecordSet>",
            train(1, "A", 1, 25200, &[vehicle("loco.xml", "100", false), vehicle("w.xml", "200", true)]),
            train(2, "B", 0, 26000, &[vehicle("loco.xml", "300", false), vehicle("w.xml", "400", false), vehicle("w.xml", "500", false)]),
            train(3, "C", 0, 27000, &[vehicle("loco.xml", "600", false)]),
        )
    }

    fn marks(f: impl FnOnce(&mut ScenarioMarks)) -> ScenarioMarks {
        let mut m = ScenarioMarks::default();
        f(&mut m);
        m
    }

    #[test]
    fn combined_result_equals_the_steps_one_by_one() {
        let x = scenario();
        let m = marks(|m| {
            m.push(TrainOp::Rename { consist: 2, name: "New".into() });
            m.push(TrainOp::StartTime { consist: 2, secs: 30000 });
            m.push(TrainOp::Shift { secs: 600, with_start: false, card: false });
            m.push(TrainOp::Player { consist: 2 });
            m.push(TrainOp::Class { consist: 2, class: 7 });
            m.push(TrainOp::LoadAll { on: true });
            m.delete_consist(1);
        });
        let edits = vec![(2, 1, Edit { old: blueprint("loco.xml"), flip: true, ..Default::default() }), (2, 2, Edit { old: blueprint("w.xml"), copies: 1, ..Default::default() })];
        let deletes = vec![(2, 3, blueprint("w.xml"))];
        let got = apply_scenario_xml(&x, &m, &edits, &deletes).unwrap();
        let mut y = scc::rename_consist(&x, 2, "New").unwrap();
        y = scc::set_consist_start_secs(&y, 2, 30000).unwrap();
        y = stime::shift_scenario_xml(&y, 600, ShiftOptions::default()).unwrap().0;
        y = scc::set_player_consist(&y, 2).unwrap().0;
        y = scc::set_service_class(&y, 2, 7).unwrap();
        y = scc::load_wagons(&y).0;
        y = scc::flip_vehicle(&y, 2, 1).unwrap();
        y = scc::delete_vehicle(&y, 2, 3, None).unwrap().0;
        y = scc::duplicate_vehicle(&y, 2, 2).unwrap();
        y = scc::delete_consist(&y, 1).0;
        assert_eq!(got, y);
        let list = scc::parse_scenario_consists(&got);
        assert_eq!(list.len(), 2);
        let s = list[0].service.as_ref().unwrap();
        assert!(list[0].is_player && s.name == "New" && s.start_secs == 30600.0 && s.class_code == 7);
        // the preview shows the same for what it covers
        let p = m.preview(&scc::parse_scenario_consists(&x));
        let s = p[1].service.as_ref().unwrap();
        assert!(p[1].is_player && !p[0].is_player && s.name == "New" && s.start_secs == 30600.0 && s.class_code == 7);
        assert_eq!(p[2].service.as_ref().unwrap().start_secs, 27600.0);
    }

    #[test]
    fn replace_insert_empty_and_speed() {
        let x = scenario();
        let fragment: Arc<str> = scc::consist_block(&x, 3).unwrap().replace(">C<", ">Src<").into();
        let loose: Arc<str> = format!("<cConsist d:id=\"77\"><RailVehicles>{}</RailVehicles><Driver><d:nil/></Driver></cConsist>", vehicle("x.xml", "900", false)).into();
        let m = marks(|m| {
            m.push(TrainOp::Rename { consist: 1, name: "gone".into() });
            m.push(TrainOp::Replace { consist: 1, from: "S".into(), fragment: fragment.clone(), start: None });
            m.push(TrainOp::Insert { name: "i".into(), fragment: loose.clone() });
            m.push(TrainOp::LoadAll { on: true });
            m.push(TrainOp::EditTrains { player_only: false, secs: Some(60.0), speed: Some(13.0) });
            m.gone.insert(2, true);
            m.gone.insert(3, false);
        });
        assert!(m.locked(1) && m.locked(3) && !m.locked(2), "only-if-empty does not lock");
        assert_eq!(m.ops.len(), 4, "the rename went with the take-over");
        let got = apply_scenario_xml(&x, &m, &[], &[]).unwrap();
        let list = scc::parse_scenario_consists(&got);
        // 1 replaced, 2 not empty so kept, 3 deleted, the saved one appended
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].service.as_ref().unwrap().name, "Src");
        assert_eq!(list[1].service.as_ref().unwrap().start_secs, 26060.0);
        assert_eq!(list[2].vehicles[0].blueprint.id, "x.xml");
        assert!(got.contains(">eTrue</IsPreLoaded>") && !got[got.find("x.xml").unwrap() - 600..].contains(">eFalse</IsPreLoaded>"), "loading reaches the inserted one");
        // vehicles deleted first: now consist 2 is empty and goes too
        let all: Vec<(usize, usize, BlueprintRef)> = vec![(1, 2, blueprint("w.xml"))];
        assert!(apply_scenario_xml(&x, &marks(|m| m.delete_consist(2)), &[], &all).is_ok());
    }

    #[test]
    fn a_speed_follows_the_click_order_around_a_take_over() {
        let x = scenario();
        let fragment: Arc<str> = scc::consist_block(&x, 3).unwrap().into();
        let speed = TrainOp::EditTrains { player_only: false, secs: None, speed: Some(13.0) };
        let take = TrainOp::Replace { consist: 2, from: "S".into(), fragment, start: None };
        let speed_of = |ops: [TrainOp; 2]| {
            let got = apply_scenario_xml(&x, &marks(|m| ops.into_iter().for_each(|o| m.push(o))), &[], &[]).unwrap();
            let (a, b) = scc::consist_span(&got, 2).unwrap();
            got[a..b].contains(">13</Speed>")
        };
        assert!(!speed_of([speed.clone(), take.clone()]), "the new train keeps its own speed");
        assert!(speed_of([take, speed]));
    }

    #[test]
    fn delete_empty_looks_at_the_train_after_the_vehicle_deletions() {
        let x = scenario();
        let (a, b) = scc::consist_span(&x, 3).unwrap();
        let driver = a + x[a..b].find("<Driver>").unwrap();
        let end = a + x[a..b].find("</Driver>").unwrap() + "</Driver>".len();
        let mut x = x.clone();
        x.replace_range(driver..end, "<Driver><d:nil/></Driver>");
        let m = marks(|m| {
            m.gone.insert(3, true);
        });
        assert_eq!(scc::parse_scenario_consists(&apply_scenario_xml(&x, &m, &[], &[]).unwrap()).len(), 3, "not empty: kept");
        let got = apply_scenario_xml(&x, &m, &[], &[(3, 1, blueprint("loco.xml"))]).unwrap();
        assert_eq!(scc::parse_scenario_consists(&got).len(), 2);
    }

    #[test]
    fn a_change_that_does_not_fit_refuses_everything() {
        let x = scenario();
        let m = marks(|m| {
            m.push(TrainOp::Rename { consist: 1, name: "ok".into() });
            m.push(TrainOp::Trigger { consist: 2, metres: 100.0 });
        });
        assert_eq!(apply_scenario_xml(&x, &m, &[], &[]), Err(Refusal::Op(1, None)), "no trigger field");
        let m = marks(|m| m.push(TrainOp::Shift { secs: -30000, with_start: false, card: false }));
        assert_eq!(apply_scenario_xml(&x, &m, &[], &[]), Err(Refusal::Op(0, None)));
        assert_eq!(apply_scenario_xml(&x, &marks(|m| m.delete_consist(9)), &[], &[]), Err(Refusal::Consist(9)));
        // the driven loco of the player train cannot be deleted
        assert!(matches!(apply_scenario_xml(&x, &ScenarioMarks::default(), &[], &[(1, 1, blueprint("loco.xml"))]), Err(Refusal::Vehicle(_))));
    }

    #[test]
    fn repeated_marks_merge_only_when_next_to_each_other() {
        let m = marks(|m| {
            m.push(TrainOp::Player { consist: 1 });
            m.push(TrainOp::Player { consist: 2 });
            m.push(TrainOp::EditTrains { player_only: true, secs: Some(60.0), speed: None });
            m.push(TrainOp::Player { consist: 3 });
            m.push(TrainOp::Shift { secs: 60, with_start: true, card: false });
            m.push(TrainOp::Shift { secs: -60, with_start: true, card: false });
        });
        assert_eq!(m.ops.len(), 3, "{:?}", m.ops);
        let mut m = marks(|m| m.set_card_shift(60));
        m.set_card_shift(120);
        assert_eq!(m.ops, vec![TrainOp::Shift { secs: 120, with_start: false, card: true }]);
        m.set_card_shift(0);
        assert!(m.is_empty());
    }

    #[test]
    fn marks_lock_vehicles_and_undo_in_one_step() {
        let bp = blueprint("w.xml");
        let mut p = PendingSwaps::default();
        p.edit(1, 2, &bp, |e| e.loaded = Some(false));
        p.edit(2, 1, &bp, |e| e.drive = true);
        p.edit(2, 2, &bp, |e| e.flip = true);
        // loading all takes over from the single ones
        p.change(None, |m| m.push(TrainOp::LoadAll { on: true }));
        assert!(p.edit_of(1, 2).is_none() && p.edit_of(2, 2).is_some());
        // another player train: the driven loco elsewhere is dropped
        p.change(None, |m| m.push(TrainOp::Player { consist: 3 }));
        assert!(p.edit_of(2, 1).is_none());
        // deleting the consist drops its vehicle marks and forbids new ones
        p.change(None, |m| m.delete_consist(2));
        assert!(p.edit_of(2, 2).is_none() && p.is_resolved(2, 1) && p.edit(2, 1, &bp, |e| e.flip = true) == 0 && p.delete(&[(2, 1, bp.clone())]) == 0);
        assert!(p.undo_last() && p.edit_of(2, 2).is_some() && !p.is_resolved(2, 1));
        assert!(p.undo_last() && p.edit_of(2, 1).is_some_and(|e| e.drive));
        assert!(p.undo_last() && p.edit_of(1, 2).is_some() && p.scenario().is_empty());
        // "delete empty" goes when a vehicle is kept after all; forgetting a train is one step
        p.delete(&[(1, 2, bp.clone())]);
        p.change(None, |m| {
            m.gone.insert(1, true);
        });
        p.unassign(&[(1, 2)]);
        assert!(p.scenario().gone.is_empty());
        assert!(p.undo_last() && p.scenario().gone.contains_key(&1) && p.is_deleted(1, 2));
        p.forget_train(1);
        assert!(p.scenario().gone.is_empty() && !p.is_deleted(1, 2));
        assert!(p.undo_last() && p.scenario().gone.contains_key(&1) && p.is_deleted(1, 2));
        // typing in one field is one step; back to the file value leaves nothing
        let mut p = PendingSwaps::default();
        for t in ["a", "ab", "abc"] {
            p.change(Some("author"), |m| m.props.author = Some(t.into()));
        }
        assert!(p.undo_last() && p.is_empty() && !p.undo_last());
        p.change(Some("author"), |m| m.props.author = Some("a".into()));
        p.change(Some("author"), |m| m.props.author = None);
        assert!(p.is_empty() && !p.undo_last());
    }

    const PROPS: &str = "<c>\n<DisplayName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">Old</English><German d:type=\"cDeltaString\">Alt</German></Localisation-cUserLocalisedString></DisplayName>\n<Description><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">D</English><German d:type=\"cDeltaString\">Beschreibung</German></Localisation-cUserLocalisedString></Description>\n<StartDD d:type=\"sInt32\">1</StartDD>\n<Season d:type=\"cDeltaString\">SEASON_SUMMER</Season>\n</c>";

    #[test]
    fn props_change_only_what_is_marked() {
        let m = PropsMarks { day: Some(5), ..Default::default() };
        assert_eq!(apply_props(PROPS, &m).unwrap(), PROPS.replace(">1</StartDD>", ">5</StartDD>"));
        let m = PropsMarks { names: [("German".to_string(), "Neu".to_string())].into(), season: Some("SEASON_WINTER".into()), ..Default::default() };
        assert_eq!(apply_props(PROPS, &m).unwrap(), PROPS.replace(">Alt<", ">Neu<").replace("SUMMER", "WINTER"));
        assert!(apply_props(PROPS, &PropsMarks { day: Some(40), ..Default::default() }).is_err());
        assert!(apply_props(PROPS, &PropsMarks { year: Some(2000), ..Default::default() }).is_err(), "missing element");
    }

    fn entry_bp(id: &str) -> String {
        format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>")
    }

    /// The player's train `vehicles`, its locomotive `driven` (counted among locomotives), named in the scenario menu as
    /// `front`; the set `parts` goes into `ps` (empty: only vehicle `ps.0` gets the first part). Returns the `LocoBP` and
    /// the English loco name the menu has afterwards.
    fn menu_after(vehicles: &[&str], driven: usize, front: &str, parts: &[&str], ps: &[usize], single: Option<usize>) -> (String, String) {
        let kind = |id: &str| if id.starts_with("loco") { scc::VehicleKind::Engine } else { scc::VehicleKind::Wagon };
        let list: Vec<String> = vehicles.iter().enumerate().map(|(i, id)| vehicle(id, &format!("{i}00"), false).replace("</BlueprintID></cOwnedEntity>", "</BlueprintID><ReskinBlueprintID/><Name>x</Name></cOwnedEntity>")).collect();
        let t = train(1, "A", 1, 25200, &list).replace("</Localisation-cUserLocalisedString>", "<Key>k1</Key></Localisation-cUserLocalisedString>").replace("<DriverEngineIndex d:type=\"sInt32\">0<", &format!("<DriverEngineIndex d:type=\"sInt32\">{driven}<"));
        let xml = format!("<cRecordSet>{t}</cRecordSet>");
        let props = format!("<cScenarioProperties><FrontEndDriverList><sDriverFrontEndDetails d:id=\"1\"><ServiceName><Localisation-cUserLocalisedString><Key>k1</Key></Localisation-cUserLocalisedString></ServiceName><LocoName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">Old</English><Key>n</Key></Localisation-cUserLocalisedString></LocoName><LocoBP>{}</LocoBP><LocoAuthor>P</LocoAuthor><FilePath>P\\Q</FilePath></sDriverFrontEndDetails></FrontEndDriverList><RBlueprintSetPreLoad></RBlueprintSetPreLoad></cScenarioProperties>", entry_bp(front));
        let new_vehicle = |bp: &BlueprintRef| {
            let display = [("English".to_string(), format!("Name of {}", bp.id))].into();
            NewVehicle { blueprint: bp.clone(), name: None, mass: None, info: Some(crate::swap_fixup::BlueprintInfo { kind: Some(kind(&bp.id)), display, ..Default::default() }) }
        };
        let file = scc::parse_scenario_consists(&xml);
        let p = match single {
            Some(pos) => {
                let mut p = PendingSwaps::default();
                p.assign(&[Target { consist: 1, pos, flipped: false, old: file[0].vehicles[pos - 1].blueprint.clone() }], &blueprint(parts[0]), crate::swap_plan::Origin::Manual);
                p
            }
            None => {
                let set: Vec<_> = parts.iter().map(|id| crate::set_replace::Part { blueprint: blueprint(id), flipped: false, loaded: None, kind: kind(id), reskin: false }).collect();
                let place = crate::set_replace::Place { consist: 1, ranges: vec![(ps.to_vec(), false)] };
                let (p, out) = crate::set_replace::replace(&PendingSwaps::default(), &xml, None, &file, &[place], &set);
                assert_eq!(out[0].skip, None);
                p
            }
        };
        let jobs: Vec<(Vec<Target>, NewVehicle)> = p.jobs().into_iter().map(|(t, bp)| (t, new_vehicle(&bp))).collect();
        let edits = p.edit_list();
        let added: Vec<NewVehicle> = edits.iter().flat_map(|e| &e.2.add).map(new_vehicle).collect();
        let input = SaveInput { jobs: &jobs, renew_numbers: false, edits: &edits, deletes: &p.deletions(), marks: p.scenario(), added: &added };
        let (_, props, _) = planned_scenario(&xml, Some(props), true, &input, None, &mut SaveReport::default()).unwrap();
        let props = props.unwrap();
        let after = |a: &str, b: &str| props.split(a).nth(1).unwrap().split(b).next().unwrap().to_string();
        let bp = after("<LocoBP>", "</LocoBP>");
        (bp.split("<BlueprintID>").nth(1).unwrap().split('<').next().unwrap().to_string(), after("<English d:type=\"cDeltaString\">", "</English>"))
    }

    fn named(id: &str) -> (String, String) {
        (id.into(), format!("Name of {id}"))
    }

    #[test]
    fn the_scenario_menu_names_the_driven_locomotive_after_a_replacement() {
        assert_eq!(menu_after(&["loco.xml", "a.xml"], 0, "loco.xml", &["b.xml", "loco2.xml"], &[1, 2], None), named("loco2.xml"));
        assert_eq!(menu_after(&["a.xml", "a.xml", "loco.xml"], 0, "loco.xml", &["loco2.xml"], &[1, 2, 3], None), named("loco2.xml"));
        assert_eq!(menu_after(&["loco.xml", "a.xml"], 0, "loco.xml", &["b.xml", "b.xml", "loco2.xml"], &[1, 2], None), named("loco2.xml"));
        // a single wagon swapped to something else: nothing to say about the locomotive
        assert_eq!(menu_after(&["loco.xml", "a.xml"], 0, "loco.xml", &["b.xml"], &[], Some(2)), ("loco.xml".into(), "Old".into()));
    }

    #[test]
    fn the_scenario_menu_stays_when_another_locomotive_of_the_same_kind_is_swapped() {
        assert_eq!(menu_after(&["loco.xml", "a.xml", "loco.xml"], 0, "loco.xml", &["loco2.xml"], &[], Some(3)), ("loco.xml".into(), "Old".into()));
        assert_eq!(menu_after(&["loco.xml", "a.xml", "loco.xml"], 1, "loco.xml", &["loco2.xml"], &[], Some(3)), named("loco2.xml"));
    }

    #[test]
    fn a_repaint_taken_off_by_a_set_is_gone_in_the_written_text() {
        let skin = format!("<ReskinBlueprintID>{}</ReskinBlueprintID><Name>x</Name></cOwnedEntity>", entry_bp("skin.xml"));
        let list = [vehicle("loco.xml", "100", false), vehicle("a.xml", "200", false).replace("</BlueprintID></cOwnedEntity>", &format!("</BlueprintID>{skin}"))];
        let xml = format!("<cRecordSet>{}</cRecordSet>", train(1, "A", 1, 25200, &list));
        let file = scc::parse_scenario_consists(&xml);
        let set = [crate::set_replace::Part { blueprint: blueprint("a.xml"), flipped: false, loaded: None, kind: scc::VehicleKind::Wagon, reskin: false }];
        let place = crate::set_replace::Place { consist: 1, ranges: vec![(vec![2], false)] };
        let (p, out) = crate::set_replace::replace(&PendingSwaps::default(), &xml, None, &file, &[place], &set);
        assert_eq!(out[0].skip, None);
        let info = crate::swap_fixup::BlueprintInfo { kind: Some(scc::VehicleKind::Wagon), ..Default::default() };
        let jobs: Vec<(Vec<Target>, NewVehicle)> = p.jobs().into_iter().map(|(t, bp)| (t, NewVehicle { blueprint: bp, name: None, mass: None, info: Some(info.clone()) })).collect();
        let input = SaveInput { jobs: &jobs, renew_numbers: false, edits: &p.edit_list(), deletes: &p.deletions(), marks: p.scenario(), added: &[] };
        let (text, _, _) = planned_scenario(&xml, None, false, &input, None, &mut SaveReport::default()).unwrap();
        assert!(xml.contains("skin.xml") && !text.contains("skin.xml"));
    }
}
