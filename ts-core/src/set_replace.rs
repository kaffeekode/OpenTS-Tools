//! A train set ("Verband") in place of vehicles of a scenario, and the sets that stand in a train.
//!
//! Nothing here writes: a replacement is a number of the ordinary marks of [`PendingSwaps`] (assignments, deletions,
//! vehicles to insert, flips) made into one undo step, which "Speichern" writes like any other. Before it is taken,
//! the write is tried on the scenario text and the result is compared with what was meant.

use std::collections::{BTreeSet, HashMap};

use crate::assets::normalize;
use crate::consists::Vehicle;
use crate::route::{fix_serz_text, BlueprintRef};
use crate::scenario_consists::{parse_scenario_consists, ScenarioConsist, VehicleKind};
use crate::scenario_details::{parse_extras, ScenarioExtras, WorkOrder};
use crate::scenario_marks::{Refusal, TrainOp};
use crate::swap_plan::{Origin, PendingSwaps};
use crate::train_sets::TrainSet;
use crate::vehicle_swap::{list_entries, Target};

/// One vehicle of the set that goes in.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub blueprint: BlueprintRef,
    pub flipped: bool,
    pub loaded: Option<bool>,
    /// What the blueprint says it is; `Unknown` = it could not be read.
    pub kind: VehicleKind,
    /// The blueprint is a repaint of another one.
    pub reskin: bool,
}

/// Where the set goes in one train.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub consist: usize,
    /// Each range: positions side by side (from the front), and whether the set goes in turned round.
    pub ranges: Vec<(Vec<usize>, bool)>,
}

/// Why a train is left as it is.
#[derive(Debug, Clone, PartialEq)]
pub enum Skip {
    /// The train is to be replaced or deleted, or is not there any more.
    Locked,
    /// The order of its vehicles is changed and not saved yet.
    Reordered,
    /// Vehicles or copies are still to be inserted in the chosen place.
    NewVehicles,
    /// The set is empty or a blueprint of it could not be read.
    Unreadable,
    /// A repaint would need a further change, which the write cannot do in one go.
    Reskin,
    /// The player's locomotive goes and the set has none.
    PlayerWithoutEngine,
    /// The train would have no powered vehicle.
    NoEngine,
    /// The driven locomotive would not be clear.
    DrivenUnclear,
    /// The write itself would refuse it.
    Refused(Refusal),
    /// The tried result is not what was meant.
    Unexpected,
    /// Driver instructions name vehicles of the train that would go or become another kind of vehicle.
    Orders(AffectedOrders),
}

/// The driver instructions a replacement would break.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AffectedOrders {
    /// The vehicle numbers concerned.
    pub numbers: Vec<String>,
    /// The orders (of any train of the scenario) naming them, each with only those numbers.
    pub orders: Vec<WorkOrder>,
}

/// A vehicle of a train as it is after the marks.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub blueprint: BlueprintRef,
    pub flipped: bool,
}

/// What happens to one train.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub consist: usize,
    pub before: Vec<Shown>,
    /// What it will be; empty when skipped.
    pub after: Vec<Shown>,
    pub skip: Option<Skip>,
}

/// The vehicles of train `c` as the marks leave them; `replace` puts a set into ranges of it.
fn sequence(p: &PendingSwaps, c: &ScenarioConsist, replace: Option<(&Place, &[Part])>) -> Vec<Shown> {
    let mut out = Vec::new();
    for v in &c.vehicles {
        if let Some((place, parts)) = replace {
            if let Some((ps, turned)) = place.ranges.iter().find(|r| r.0.contains(&v.pos)) {
                if ps.first() == Some(&v.pos) {
                    out.extend(oriented(parts, *turned).iter().map(|x| Shown { blueprint: x.blueprint.clone(), flipped: x.flipped }));
                }
                continue;
            }
        }
        let edit = p.edit_of(c.index, v.pos);
        let me = Shown {
            blueprint: p.get(c.index, v.pos).map_or_else(|| v.blueprint.clone(), |a| a.new.clone()),
            flipped: edit.map_or(v.flipped, |e| e.flipped_after(v.flipped)),
        };
        // the write copies the vehicle after its changes and inserts the new ones right behind it
        let copies = edit.map_or(0, |e| e.copies);
        if !p.is_deleted(c.index, v.pos) {
            out.extend(std::iter::repeat_n(me.clone(), 1 + copies));
        }
        if let Some(e) = edit {
            out.extend(e.add.iter().enumerate().map(|(j, bp)| Shown { blueprint: bp.clone(), flipped: e.new_flipped(v.flipped, j) }));
        }
    }
    out
}

/// The set front to back, or turned round as a whole.
fn oriented(parts: &[Part], turned: bool) -> Vec<Part> {
    let mut out = parts.to_vec();
    if turned {
        out.reverse();
        out.iter_mut().for_each(|x| x.flipped = !x.flipped);
    }
    out
}

fn same(a: &[Shown], b: &[(String, bool)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| normalize(&x.blueprint.path()) == y.0 && x.flipped == y.1)
}

/// What of the scenario text the marks have to respect.
#[derive(Default)]
struct Ties {
    /// Vehicle numbers driver instructions of any train refer to.
    ordered: BTreeSet<String>,
    orders: Vec<WorkOrder>,
    /// Vehicles (consist, position) with a repaint.
    repainted: BTreeSet<(usize, usize)>,
}

impl Ties {
    fn read(xml: &str) -> Self {
        let extras = parse_extras(xml);
        let mut ordered: BTreeSet<String> = extras.orders.iter().flat_map(|o| o.numbers.iter().cloned()).collect();
        // also lists that belong to no work order shown
        ordered.extend(list_entries(xml, 0, xml.len(), "RailVehicleNumber").into_iter().map(|(a, b)| fix_serz_text(xml[a..b].trim())).filter(|n| !n.is_empty()));
        let repainted = extras.vehicles.iter().filter(|(_, v)| v.reskin.as_ref().is_some_and(|r| !r.id.is_empty())).map(|(k, _)| *k).collect();
        Ties { ordered, orders: extras.orders, repainted }
    }

    /// The refusal for `numbers`, with the orders that name them.
    fn broken(&self, numbers: BTreeSet<String>) -> Skip {
        Skip::Orders(self.naming(numbers, &BTreeSet::new()))
    }

    /// The orders naming `numbers`, without those of the trains `without`.
    fn naming(&self, numbers: BTreeSet<String>, without: &BTreeSet<usize>) -> AffectedOrders {
        let orders = self
            .orders
            .iter()
            .filter(|o| !without.contains(&o.consist))
            .filter_map(|o| {
                let named: Vec<String> = o.numbers.iter().filter(|n| numbers.contains(*n)).cloned().collect();
                (!named.is_empty()).then(|| WorkOrder { numbers: named, ..o.clone() })
            })
            .collect();
        AffectedOrders { numbers: numbers.into_iter().collect(), orders }
    }
}

/// The driver instructions of `xml` (the scenario as read) that the marks `p` would break: they name a vehicle that is
/// deleted (alone or with its train) or becomes another kind of vehicle. A new vehicle whose kind is not known counts
/// as another kind. Orders of trains that are deleted or replaced themselves go with them and are not listed.
pub fn broken_orders(p: &PendingSwaps, xml: &str) -> Option<AffectedOrders> {
    let marks = p.scenario();
    // only values of the scenario marked: no need to read the text at all
    if p.vehicles() == 0 && marks.gone.is_empty() && marks.ops.is_empty() {
        return None;
    }
    let ties = Ties::read(xml);
    if ties.ordered.is_empty() {
        return None;
    }
    let trains = parse_scenario_consists(xml);
    let going: BTreeSet<usize> = trains.iter().map(|c| c.index).filter(|c| marks.gone.get(c) == Some(&false) || marks.replacement(*c).is_some()).collect();
    let mut lost = BTreeSet::new();
    for c in &trains {
        for v in c.vehicles.iter().filter(|v| ties.ordered.contains(&v.number)) {
            let other_kind = p.get(c.index, v.pos).is_some_and(|a| {
                let kind = p.incoming_kind(&a.new);
                normalize(&a.new.path()) != normalize(&v.blueprint.path()) && (kind == VehicleKind::Unknown || kind != v.kind)
            });
            if going.contains(&c.index) || p.is_deleted(c.index, v.pos) || other_kind {
                lost.insert(v.number.clone());
            }
        }
    }
    // a number only the going trains' own orders name is missed by nobody
    lost.retain(|n| {
        let mut naming = ties.orders.iter().filter(|o| o.numbers.contains(n)).peekable();
        naming.peek().is_none() || naming.any(|o| !going.contains(&o.consist))
    });
    (!lost.is_empty()).then(|| ties.naming(lost, &going))
}

/// Which part goes onto which place of a range: pairs (part, place), both ascending. A part without a place is inserted
/// behind the one before it, a place without a part is deleted. `need` = per place the kind its vehicle has to stay.
/// From the front if that keeps every needed place, else the pairing with the most places that does.
fn align(parts: &[Part], need: &[Option<VehicleKind>]) -> Option<Vec<(usize, usize)>> {
    let (p, s) = (parts.len(), need.len());
    let fits = |i: usize, j: usize| need[j].is_none_or(|k| parts[i].kind == k);
    let front = p.min(s);
    if (0..front).all(|i| fits(i, i)) && need[front..].iter().all(Option::is_none) {
        return Some((0..front).map(|i| (i, i)).collect());
    }
    // best[i][j]: pairs still possible from part i and place j on, and the step to take (0 pair, 1 delete, 2 insert)
    let mut best: Vec<Vec<Option<(usize, u8)>>> = vec![vec![None; s + 1]; p + 1];
    best[p][s] = Some((0, 0));
    for i in (0..=p).rev() {
        for j in (0..=s).rev() {
            if i == p && j == s {
                continue;
            }
            let pair = (i < p && j < s && fits(i, j)).then(|| best[i + 1][j + 1].map(|b| (b.0 + 1, 0))).flatten();
            let delete = (j < s && need[j].is_none()).then(|| best[i][j + 1].map(|b| (b.0, 1))).flatten();
            // the first part of the set needs a place: nothing is inserted in front of the range
            let insert = (i < p && i > 0).then(|| best[i + 1][j].map(|b| (b.0, 2))).flatten();
            best[i][j] = [pair, delete, insert].into_iter().flatten().reduce(|a, b| if b.0 > a.0 { b } else { a });
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < p || j < s {
        match best[i][j]?.1 {
            0 => {
                out.push((i, j));
                i += 1;
                j += 1;
            }
            1 => j += 1,
            _ => i += 1,
        }
    }
    Some(out)
}

/// Marks one train in `p`.
fn mark(p: &mut PendingSwaps, c: &ScenarioConsist, place: &Place, parts: &[Part], ties: &Ties) -> Result<(), Skip> {
    if parts.is_empty() || parts.iter().any(|x| x.kind == VehicleKind::Unknown) {
        return Err(Skip::Unreadable);
    }
    let marks = p.scenario();
    if marks.gone.contains_key(&c.index) || marks.locked(c.index) {
        return Err(Skip::Locked);
    }
    if marks.order.contains_key(&c.index) {
        return Err(Skip::Reordered);
    }
    let whole = place.ranges.len() == 1 && place.ranges[0].0.len() == c.vehicles.len();
    let chosen: BTreeSet<usize> = place.ranges.iter().flat_map(|r| r.0.iter().copied()).collect();
    if place.ranges.is_empty() || place.ranges.iter().any(|r| r.0.is_empty() || r.0.windows(2).any(|w| w[1] != w[0] + 1)) || chosen.len() != place.ranges.iter().map(|r| r.0.len()).sum::<usize>() || chosen.iter().any(|x| !c.vehicles.iter().any(|v| v.pos == *x)) {
        return Err(Skip::Locked);
    }
    if !whole && chosen.iter().any(|x| p.edit_of(c.index, *x).is_some_and(|e| e.copies > 0 || !e.add.is_empty())) {
        return Err(Skip::NewVehicles);
    }
    // the player's train as the marks have it, and its locomotive as marked so far
    let is_player = marks.ops.iter().rev().find_map(|o| match o {
        TrainOp::Player { consist } => Some(*consist == c.index),
        _ => None,
    });
    let driven = is_player.unwrap_or(c.is_player).then(|| {
        let marked = c.vehicles.iter().find(|v| p.edit_of(c.index, v.pos).is_some_and(|e| e.drive)).map(|v| v.pos);
        let new = c.vehicles.iter().find(|v| p.edit_of(c.index, v.pos).is_some_and(|e| e.drive_new.is_some())).map(|v| v.pos);
        marked.or(new).or(c.driven)
    });
    let driven = driven.flatten().filter(|d| chosen.contains(d));
    // the range that takes over the player's cab
    let cab = driven.and_then(|d| place.ranges.iter().position(|r| r.0.contains(&d)));
    p.clear_vehicles(&chosen.iter().map(|x| (c.index, *x)).collect::<Vec<_>>());
    let vehicle = |pos: usize| c.vehicles.iter().find(|v| v.pos == pos).ok_or(Skip::Locked);
    for (k, (ps, turned)) in place.ranges.iter().enumerate() {
        let parts = oriented(parts, *turned);
        let drive = if cab == Some(k) { Some(parts.iter().position(|x| x.kind == VehicleKind::Engine).ok_or(Skip::PlayerWithoutEngine)?) } else { None };
        let old = ps.iter().map(|x| vehicle(*x)).collect::<Result<Vec<_>, _>>()?;
        let need: Vec<Option<VehicleKind>> = old.iter().map(|v| ties.ordered.contains(&v.number).then_some(v.kind)).collect();
        let pairs = align(&parts, &need).ok_or_else(|| {
            let lost = old.iter().enumerate().filter(|(j, _)| need[*j].is_some_and(|k| parts.get(*j).is_none_or(|x| x.kind != k))).map(|(_, v)| v.number.clone());
            let mut lost: BTreeSet<String> = lost.collect();
            // only the order of the set does not fit: every named vehicle of the range is concerned
            if lost.is_empty() {
                lost = old.iter().filter(|v| ties.ordered.contains(&v.number)).map(|v| v.number.clone()).collect();
            }
            ties.broken(lost)
        })?;
        for (n, &(i, j)) in pairs.iter().enumerate() {
            let (v, part) = (old[j], &parts[i]);
            let more = &parts[i + 1..pairs.get(n + 1).map_or(parts.len(), |x| x.0)];
            let target = Target { consist: c.index, pos: v.pos, flipped: v.flipped, old: v.blueprint.clone() };
            if !part.reskin && ties.repainted.contains(&(c.index, v.pos)) && normalize(&v.blueprint.path()) == normalize(&part.blueprint.path()) {
                p.assign_plain(&target, &part.blueprint);
            } else {
                p.assign(&[target], &part.blueprint, Origin::Manual);
            }
            let flip = v.flipped != part.flipped;
            let drive_here = drive == Some(i);
            let drive_new = drive.and_then(|d| d.checked_sub(i + 1)).filter(|d| *d < more.len());
            if part.reskin && (flip || part.loaded.is_some() || drive_here || !more.is_empty()) {
                return Err(Skip::Reskin);
            }
            p.edit(c.index, v.pos, &v.blueprint, |e| {
                e.flip = flip;
                e.loaded = part.loaded;
                e.drive = drive_here;
                if drive_here {
                    e.drive_new = None;
                }
                if !more.is_empty() {
                    // a new vehicle starts turned like the one it is inserted behind
                    e.add = more.iter().map(|x| x.blueprint.clone()).collect();
                    e.flip_new = more.iter().enumerate().filter(|(_, x)| x.flipped != part.flipped).map(|(j, _)| j).collect();
                    e.load_new = more.iter().enumerate().filter_map(|(j, x)| Some((j, x.loaded?))).collect();
                    e.drive_new = drive_new;
                    if drive_new.is_some() {
                        e.drive = false;
                    }
                }
            });
        }
        let gone: Vec<(usize, usize, BlueprintRef)> = old.iter().enumerate().filter(|(j, _)| !pairs.iter().any(|x| x.1 == *j)).map(|(_, v)| (c.index, v.pos, v.blueprint.clone())).collect();
        p.delete(&gone);
    }
    Ok(())
}

/// A tried write, read once for all trains it is checked for.
struct Tried {
    consists: Vec<ScenarioConsist>,
    /// Only read when the scenario has repaints.
    extras: Option<ScenarioExtras>,
}

/// Whether the tried write holds train `c` as meant.
fn verify(tried: &Tried, before: &[ScenarioConsist], c: &ScenarioConsist, place: &Place, parts: &[Part], want: &[(String, bool)], ties: &Ties) -> Result<(), Skip> {
    let out = &tried.consists;
    let new = out.iter().find(|x| x.index == c.index).ok_or(Skip::Unexpected)?;
    let old = before.iter().find(|x| x.index == c.index).ok_or(Skip::Unexpected)?;
    let got: Vec<Shown> = new.vehicles.iter().map(|v| Shown { blueprint: v.blueprint.clone(), flipped: v.flipped }).collect();
    if !same(&got, want) {
        return Err(Skip::Unexpected);
    }
    // the vehicles orders name are still there, each as what it was
    let chosen = c.vehicles.iter().filter(|v| place.ranges.iter().any(|r| r.0.contains(&v.pos)));
    let count = |x: &ScenarioConsist, n: &str, k: VehicleKind| x.vehicles.iter().filter(|v| v.number == n && v.kind == k).count();
    let lost: BTreeSet<String> = chosen.filter(|v| ties.ordered.contains(&v.number) && count(new, &v.number, v.kind) < count(c, &v.number, v.kind)).map(|v| v.number.clone()).collect();
    if !lost.is_empty() {
        return Err(ties.broken(lost));
    }
    // a vehicle the set wants plain carries no repaint any more
    if let Some(left) = tried.extras.as_ref().filter(|_| parts.iter().any(|x| !x.reskin)) {
        let plain: BTreeSet<String> = parts.iter().filter(|x| !x.reskin && !parts.iter().any(|y| y.reskin && normalize(&y.blueprint.path()) == normalize(&x.blueprint.path()))).map(|x| normalize(&x.blueprint.path())).collect();
        let dirty = |v: &crate::scenario_consists::ScenarioVehicle| plain.contains(&normalize(&v.blueprint.path())) && left.vehicles.get(&(c.index, v.pos)).is_some_and(|d| d.reskin.as_ref().is_some_and(|r| !r.id.is_empty()));
        // outside the chosen places repaints stay as they are
        if place.ranges.iter().map(|r| r.0.len()).sum::<usize>() == c.vehicles.len() && new.vehicles.iter().any(dirty) {
            return Err(Skip::Unexpected);
        }
    }
    let engine = |x: &ScenarioConsist| x.vehicles.iter().any(|v| v.kind == VehicleKind::Engine);
    if old.has_driver && engine(old) && !engine(new) {
        return Err(Skip::NoEngine);
    }
    if old.driven.is_some() && new.driven.is_none() {
        return Err(Skip::DrivenUnclear);
    }
    Ok(())
}

/// The marks `pending` with the set `parts` put into `places`, as one further undo step, and what happens to each
/// train. A train that cannot take it is left out with the reason; the others are not affected. `xml` is the
/// scenario text as read, `file_start` the scenario start it was read with, `file` its trains.
pub fn replace(pending: &PendingSwaps, xml: &str, file_start: Option<f32>, file: &[ScenarioConsist], places: &[Place], parts: &[Part]) -> (PendingSwaps, Vec<Outcome>) {
    let steps = pending.step_count();
    let mut base = pending.clone();
    for x in parts {
        base.know(&x.blueprint, x.kind);
    }
    let found: Vec<(&Place, &ScenarioConsist)> = places.iter().filter_map(|p| Some((p, file.iter().find(|c| c.index == p.consist)?))).collect();
    let mut outcomes: Vec<Outcome> = found.iter().map(|(p, c)| Outcome { consist: p.consist, before: sequence(pending, c, None), after: Vec::new(), skip: None }).collect();
    let try_write = |p: &PendingSwaps| p.without_deleted_trains().dry_run(xml, file_start);
    let ties = Ties::read(xml);
    let read = |text: String| Tried { consists: parse_scenario_consists(&text), extras: (!ties.repainted.is_empty()).then(|| parse_extras(&text)) };
    let before = match try_write(&base) {
        Ok(x) => parse_scenario_consists(&x),
        // the marks made so far do not fit: nothing is added to them
        Err(why) => {
            outcomes.iter_mut().for_each(|o| o.skip = Some(Skip::Refused(why.clone())));
            return (pending.clone(), outcomes);
        }
    };
    let wanted: Vec<Vec<(String, bool)>> = found.iter().map(|(p, c)| sequence(&base, c, Some((p, parts))).into_iter().map(|s| (normalize(&s.blueprint.path()), s.flipped)).collect()).collect();
    let accept = |o: &mut Outcome, p: &PendingSwaps, c: &ScenarioConsist| o.after = sequence(p, c, None);
    // all at once first: one try of the write instead of one per train
    let mut all = base.clone();
    if found.iter().all(|(p, c)| mark(&mut all, c, p, parts, &ties).is_ok()) {
        if let Ok(out) = try_write(&all).map(read) {
            if found.iter().zip(&wanted).all(|((p, c), want)| verify(&out, &before, c, p, parts, want, &ties).is_ok()) {
                for (o, (_, c)) in outcomes.iter_mut().zip(&found) {
                    accept(o, &all, c);
                }
                all.merge_steps(steps);
                return (all, outcomes);
            }
        }
    }
    // each train by itself (they do not depend on each other), then those that fit together
    for ((o, (p, c)), want) in outcomes.iter_mut().zip(&found).zip(&wanted) {
        let mut trial = base.clone();
        let result = mark(&mut trial, c, p, parts, &ties).and_then(|_| {
            let out = read(try_write(&trial).map_err(Skip::Refused)?);
            verify(&out, &before, c, p, parts, want, &ties)
        });
        o.skip = result.err();
    }
    let mut work = base;
    for (o, (p, c)) in outcomes.iter_mut().zip(&found).filter(|(o, _)| o.skip.is_none()) {
        if let Err(why) = mark(&mut work, c, p, parts, &ties) {
            o.skip = Some(why);
        }
    }
    let failed = match try_write(&work).map(read) {
        Ok(out) => found.iter().zip(&wanted).zip(&outcomes).filter(|(_, o)| o.skip.is_none()).find_map(|(((p, c), want), _)| verify(&out, &before, c, p, parts, want, &ties).err()),
        Err(why) => Some(Skip::Refused(why)),
    };
    if let Some(why) = failed {
        outcomes.iter_mut().filter(|o| o.skip.is_none()).for_each(|o| o.skip = Some(why.clone()));
    }
    if outcomes.iter().all(|o| o.skip.is_some()) {
        return (pending.clone(), outcomes);
    }
    for (o, (_, c)) in outcomes.iter_mut().zip(&found).filter(|(o, _)| o.skip.is_none()) {
        accept(o, &work, c);
    }
    work.merge_steps(steps);
    (work, outcomes)
}

fn key(bp: &BlueprintRef, flipped: bool) -> (String, bool) {
    (normalize(&bp.path()), flipped)
}

/// A set standing in a train.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// Index in the chain, from 0.
    pub start: usize,
    pub len: usize,
    /// Index of the set in the list the matcher was built from.
    pub set: usize,
}

/// Looks up which sets stand in a train, fast with many sets.
#[derive(Debug, Default)]
pub struct Matcher {
    /// Sets by their first vehicle, longest first.
    by_first: HashMap<(String, bool), Vec<(Vec<(String, bool)>, usize)>>,
}

impl Matcher {
    pub fn new(sets: &[TrainSet]) -> Self {
        let mut by_first: HashMap<(String, bool), Vec<(Vec<(String, bool)>, usize)>> = HashMap::new();
        for (i, s) in sets.iter().enumerate().filter(|(_, s)| s.vehicles.len() > 1) {
            let keys: Vec<_> = s.vehicles.iter().map(|v| key(&v.vehicle.blueprint, v.vehicle.flipped)).collect();
            by_first.entry(keys[0].clone()).or_default().push((keys, i));
        }
        for list in by_first.values_mut() {
            list.sort_by_key(|x| std::cmp::Reverse(x.0.len()));
        }
        Matcher { by_first }
    }

    /// The sets that stand in `chain` in their own direction, from the front, the longest first, without overlaps.
    /// `None` in the chain is a place no set reaches over.
    pub fn find(&self, chain: &[Option<Vehicle>]) -> Vec<Found> {
        let keys: Vec<Option<(String, bool)>> = chain.iter().map(|v| v.as_ref().map(|v| key(&v.blueprint, v.flipped))).collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < keys.len() {
            let hit = keys[i].as_ref().and_then(|k| self.by_first.get(k)).and_then(|list| {
                list.iter().find(|(want, _)| keys.get(i..i + want.len()).is_some_and(|have| have.iter().zip(want).all(|(a, b)| a.as_ref() == Some(b))))
            });
            // equal wagons in a longer row are no set standing there
            let hit = hit.filter(|(want, _)| {
                let one = &want[0];
                want.iter().any(|k| k != one) || !(i.checked_sub(1).is_some_and(|j| keys[j].as_ref() == Some(one)) || keys.get(i + want.len()).is_some_and(|k| k.as_ref() == Some(one)))
            });
            match hit {
                Some((want, set)) => {
                    out.push(Found { start: i, len: want.len(), set: *set });
                    i += want.len();
                }
                None => i += 1,
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(id: &str) -> BlueprintRef {
        BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }
    }

    fn entity(id: &str, n: u32, flipped: u8) -> String {
        let comp = if id.starts_with("loco") { "cEngine" } else { "cWagon" };
        format!("<cOwnedEntity><Component><{comp}><Flipped d:type=\"bool\">{flipped}</Flipped><UniqueNumber d:type=\"cDeltaString\">{n}</UniqueNumber><cCargoComponent><IsPreLoaded d:type=\"cDeltaString\">eFalse</IsPreLoaded></cCargoComponent></{comp}></Component><BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID><ReskinBlueprintID/><Name>x</Name></cOwnedEntity>")
    }

    /// One train; `player` = `None`: a loose one without driver. Vehicles: (blueprint, turned).
    fn train(n: u32, player: Option<bool>, driven: usize, vehicles: &[(&str, u8)]) -> String {
        let v: String = vehicles.iter().enumerate().map(|(i, x)| entity(x.0, n * 100 + i as u32, x.1)).collect();
        let driver = match player {
            Some(p) => format!("<cDriver><PlayerDriver d:type=\"bool\">{}</PlayerDriver></cDriver>", u8::from(p)),
            None => "<d:nil/>".into(),
        };
        format!("<Record><cConsist d:id=\"{n}\"><RailVehicles>{v}</RailVehicles><DriverEngineIndex d:type=\"sInt32\">{driven}</DriverEngineIndex><Driver>{driver}</Driver></cConsist></Record>")
    }

    fn scenario(trains: &[String]) -> (String, Vec<ScenarioConsist>) {
        let xml = format!("<cRecordSet>{}</cRecordSet>", trains.concat());
        let list = parse_scenario_consists(&xml);
        (xml, list)
    }

    fn part(id: &str, flipped: bool) -> Part {
        let kind = if id.starts_with("loco") { VehicleKind::Engine } else { VehicleKind::Wagon };
        Part { blueprint: bp(id), flipped, loaded: None, kind, reskin: false }
    }

    fn place(consist: usize, ps: &[usize]) -> Place {
        Place { consist, ranges: vec![(ps.to_vec(), false)] }
    }

    fn ids(list: &[Shown]) -> Vec<String> {
        list.iter().map(|s| format!("{}{}", s.blueprint.id.trim_end_matches(".xml"), if s.flipped { "~" } else { "" })).collect()
    }

    fn written(p: &PendingSwaps, xml: &str, consist: usize) -> ScenarioConsist {
        parse_scenario_consists(&p.dry_run(xml, None).unwrap()).into_iter().find(|c| c.index == consist).unwrap()
    }

    fn mixed() -> (String, Vec<ScenarioConsist>) {
        scenario(&[train(1, Some(true), 0, &[("loco.xml", 0), ("a.xml", 1), ("a.xml", 0), ("b.xml", 0)])])
    }

    #[test]
    fn shorter_equal_and_longer_than_the_chosen_wagons() {
        let (xml, file) = mixed();
        for (set, want) in [
            (vec![part("c.xml", false)], vec!["loco", "c", "b"]),
            (vec![part("c.xml", true), part("d.xml", false)], vec!["loco", "c~", "d", "b"]),
            (vec![part("c.xml", false), part("d.xml", false), part("e.xml", true), part("f.xml", false)], vec!["loco", "c", "d", "e~", "f", "b"]),
        ] {
            let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[2, 3])], &set);
            assert_eq!(out[0].skip, None);
            assert_eq!(ids(&out[0].before), ["loco", "a~", "a", "b"]);
            assert_eq!(ids(&out[0].after), want);
            assert_eq!(written(&p, &xml, 1).vehicles.len(), want.len());
            assert_eq!(p.step_count(), 1);
        }
    }

    #[test]
    fn a_new_vehicle_behind_a_turned_one_stands_as_the_set_says() {
        let (xml, file) = mixed();
        let set = [part("c.xml", true), part("d.xml", false), part("e.xml", true)];
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[4])], &set);
        assert_eq!(out[0].skip, None);
        let got: Vec<(String, bool)> = written(&p, &xml, 1).vehicles.iter().map(|v| (v.blueprint.id.clone(), v.flipped)).collect();
        assert_eq!(got[3..], [("c.xml".into(), true), ("d.xml".into(), false), ("e.xml".into(), true)]);
    }

    #[test]
    fn added_vehicles_get_the_load_of_the_set_and_other_trains_stay() {
        let (xml, file) = scenario(&[
            train(1, Some(true), 0, &[("loco.xml", 0), ("a.xml", 0)]),
            train(2, Some(false), 0, &[("loco.xml", 0), ("a.xml", 1)]),
        ]);
        let mut set = [part("c.xml", false), part("d.xml", false), part("e.xml", false)];
        set[1].loaded = Some(true);
        set[2].loaded = Some(false);
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[2])], &set);
        assert_eq!(out[0].skip, None);
        let text = p.dry_run(&xml, None).unwrap();
        let loads: Vec<&str> = text.split("<IsPreLoaded d:type=\"cDeltaString\">").skip(1).map(|x| x.split('<').next().unwrap()).collect();
        assert_eq!(loads, ["eFalse", "eFalse", "eTrue", "eFalse", "eFalse", "eFalse"]);
        assert_eq!(written(&p, &xml, 2), file[1]);
    }

    /// The tiles and the preview show a vehicle as turned as the write leaves it.
    #[test]
    fn new_vehicles_behind_one_that_is_flipped_show_as_written() {
        let (xml, file) = mixed();
        let mut p = PendingSwaps::default();
        // 2 stands turned in the file and is turned back
        p.edit(1, 2, &bp("a.xml"), |e| {
            e.flip = true;
            e.copies = 1;
            e.add = vec![bp("c.xml"), bp("d.xml")];
            e.flip_new = [1].into();
        });
        let shown: Vec<bool> = sequence(&p, &file[0], None).iter().map(|s| s.flipped).collect();
        assert_eq!(shown, written(&p, &xml, 1).vehicles.iter().map(|v| v.flipped).collect::<Vec<_>>());
        let e = p.edit_of(1, 2).unwrap();
        assert_eq!((e.flipped_after(true), e.new_flipped(true, 0), e.new_flipped(true, 1)), (false, false, true));
    }

    #[test]
    fn the_player_keeps_the_own_locomotive_when_another_comes_in_front_of_it() {
        // the index counts locomotives only: the first one, at position 3
        let (xml, file) = scenario(&[train(1, Some(true), 0, &[("a.xml", 0), ("a.xml", 0), ("loco.xml", 0)])]);
        assert_eq!(file[0].driven, Some(3));
        for (set, want) in [(vec![part("loco2.xml", false)], 2), (vec![part("loco2.xml", false), part("c.xml", false), part("d.xml", false)], 4)] {
            let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2])], &set);
            assert_eq!(out[0].skip, None);
            let new = written(&p, &xml, 1);
            assert_eq!(new.driven, Some(want));
            assert_eq!(new.vehicles[want - 1].blueprint.id, "loco.xml");
        }
    }

    #[test]
    fn a_mirrored_range_turns_order_and_vehicles() {
        let (xml, file) = mixed();
        let set = [part("c.xml", false), part("d.xml", false)];
        let (_, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[Place { consist: 1, ranges: vec![(vec![2, 3], true)] }], &set);
        assert_eq!(ids(&out[0].after), ["loco", "d~", "c~", "b"]);
    }

    #[test]
    fn the_player_drives_the_first_locomotive_of_the_set() {
        let (xml, file) = mixed();
        let set = [part("c.xml", false), part("loco2.xml", false)];
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2, 3, 4])], &set);
        assert_eq!(out[0].skip, None);
        assert_eq!(written(&p, &xml, 1).driven, Some(2));
        // the locomotive as one of the new vehicles
        let set = [part("c.xml", false), part("d.xml", false), part("loco2.xml", false)];
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2])], &set);
        assert_eq!(out[0].skip, None);
        assert_eq!(written(&p, &xml, 1).driven, Some(3));
        // wagons only: the player's locomotive stays
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[2])], &[part("c.xml", false)]);
        assert_eq!(out[0].skip, None);
        assert_eq!(written(&p, &xml, 1).driven, Some(1));
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2, 3, 4])], &[part("c.xml", false)]);
        assert_eq!(out[0].skip, Some(Skip::PlayerWithoutEngine));
        assert!(p.is_empty() && p.step_count() == 0);
    }

    #[test]
    fn a_train_without_engine_is_left_out_and_the_others_are_marked() {
        let (xml, file) = scenario(&[
            train(1, Some(false), 0, &[("loco.xml", 0), ("a.xml", 0)]),
            train(2, Some(false), 0, &[("a.xml", 0), ("loco.xml", 0)]),
            train(3, None, 0, &[("a.xml", 0), ("a.xml", 0)]),
        ]);
        let places = [place(1, &[1, 2]), place(2, &[1]), place(3, &[1, 2])];
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &places, &[part("b.xml", false)]);
        assert!(out[0].skip.is_some() && out[0].after.is_empty());
        assert_eq!((&out[1].skip, &out[2].skip), (&None, &None));
        assert_eq!(p.step_count(), 1);
        assert!(p.get(1, 1).is_none());
        assert_eq!(written(&p, &xml, 3).vehicles.len(), 1);
    }

    #[test]
    fn a_computer_train_keeps_a_clear_driven_locomotive() {
        let (xml, file) = scenario(&[train(1, Some(false), 0, &[("loco.xml", 0), ("a.xml", 0)])]);
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1])], &[part("b.xml", false), part("loco2.xml", false)]);
        // the only locomotive is one of the added vehicles: it is the driven one
        assert_eq!(out[0].skip, None);
        assert_eq!(written(&p, &xml, 1).driven, Some(2));
    }

    #[test]
    fn earlier_marks_go_and_one_undo_brings_them_back() {
        let (xml, file) = mixed();
        let mut before = PendingSwaps::default();
        before.assign(&[Target { consist: 1, pos: 2, flipped: true, old: bp("a.xml") }], &bp("z.xml"), Origin::Manual);
        before.edit(1, 2, &bp("a.xml"), |e| e.number = Some("7777".into()));
        before.delete(&[(1, 3, bp("a.xml"))]);
        before.know(&bp("z.xml"), VehicleKind::Wagon);
        let (mut p, out) = replace(&before, &xml, None, &file, &[place(1, &[2, 3])], &[part("c.xml", false), part("d.xml", false)]);
        assert_eq!(out[0].skip, None);
        assert_eq!(ids(&out[0].before), ["loco", "z~", "b"]);
        assert_eq!(ids(&out[0].after), ["loco", "c", "d", "b"]);
        assert!(!p.is_deleted(1, 3) && p.edit_of(1, 2).is_some_and(|e| e.number.is_none()));
        assert_eq!(p.step_count(), before.step_count() + 1);
        assert!(p.undo_last());
        assert_eq!(p.jobs(), before.jobs());
        assert_eq!(p.deletions(), before.deletions());
        assert_eq!(p.edit_list(), before.edit_list());
        assert_eq!(p.step_count(), before.step_count());
    }

    #[test]
    fn a_whole_train_drops_its_insertions_and_a_part_refuses_them() {
        let (xml, file) = mixed();
        let mut before = PendingSwaps::default();
        before.edit(1, 2, &bp("a.xml"), |e| e.copies = 1);
        let (_, out) = replace(&before, &xml, None, &file, &[place(1, &[2])], &[part("c.xml", false)]);
        assert_eq!(out[0].skip, Some(Skip::NewVehicles));
        let (_, out) = replace(&before, &xml, None, &file, &[place(1, &[1, 2, 3, 4])], &[part("loco.xml", false), part("c.xml", false)]);
        assert_eq!(out[0].skip, None);
        assert_eq!(ids(&out[0].after), ["loco", "c"]);
    }

    #[test]
    fn repaints_unreadable_and_locked_trains_are_refused() {
        let (xml, file) = mixed();
        let one = [place(1, &[2])];
        let mut reskin = part("c.xml", false);
        reskin.reskin = true;
        // a.xml at 2 stands turned, so the repaint would need a flip
        assert_eq!(replace(&PendingSwaps::default(), &xml, None, &file, &one, &[reskin.clone()]).1[0].skip, Some(Skip::Reskin));
        reskin.flipped = true;
        assert_eq!(replace(&PendingSwaps::default(), &xml, None, &file, &one, &[reskin]).1[0].skip, None);
        let mut unknown = part("c.xml", false);
        unknown.kind = VehicleKind::Unknown;
        assert_eq!(replace(&PendingSwaps::default(), &xml, None, &file, &one, &[unknown]).1[0].skip, Some(Skip::Unreadable));
        let mut gone = PendingSwaps::default();
        gone.change(None, |m| m.delete_consist(1));
        assert_eq!(replace(&gone, &xml, None, &file, &one, &[part("c.xml", false)]).1[0].skip, Some(Skip::Locked));
    }

    /// Undoing nothing of the set: vehicles stand the same after the vehicle they were inserted behind is deleted.
    #[test]
    fn deleting_the_anchor_leaves_the_new_vehicles_as_they_stood() {
        let (xml, file) = mixed();
        let set = [part("c.xml", true), part("d.xml", true), part("e.xml", false)];
        let (mut p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[4])], &set);
        assert_eq!(out[0].skip, None);
        let tail = |p: &PendingSwaps| written(p, &xml, 1).vehicles.iter().skip(3).map(|v| (v.blueprint.id.clone(), v.flipped)).collect::<Vec<_>>();
        let want = tail(&p)[1..].to_vec();
        p.delete(&[(1, 4, bp("b.xml"))]);
        assert_eq!(tail(&p), want);
        // the anchor comes back: the new vehicles still stand the same
        p.unassign(&[(1, 4)]);
        assert_eq!(written(&p, &xml, 1).vehicles.iter().skip(4).map(|v| (v.blueprint.id.clone(), v.flipped)).collect::<Vec<_>>(), want);
    }

    #[test]
    fn a_deleted_anchor_passes_its_load_to_the_new_vehicles() {
        let (xml, _) = mixed();
        let mut p = PendingSwaps::default();
        p.edit(1, 4, &bp("b.xml"), |e| {
            e.loaded = Some(true);
            e.add = vec![bp("c.xml")];
        });
        p.delete(&[(1, 4, bp("b.xml"))]);
        let text = p.dry_run(&xml, None).unwrap();
        assert!(text.rsplit("<IsPreLoaded d:type=\"cDeltaString\">").next().unwrap().starts_with("eTrue"));
    }

    fn index_of(xml: &str, consist: usize) -> String {
        let (a, b) = crate::scenario_consists::consist_span(xml, consist).unwrap();
        xml[a..b].split("<DriverEngineIndex d:type=\"sInt32\">").nth(1).unwrap().split('<').next().unwrap().to_string()
    }

    fn two_trains() -> (String, Vec<ScenarioConsist>) {
        scenario(&[train(1, Some(true), 0, &[("loco.xml", 0), ("a.xml", 0)]), train(2, Some(false), 0, &[("loco.xml", 0), ("a.xml", 0)])])
    }

    #[test]
    fn the_driven_index_stays_valid_when_the_only_locomotive_is_appended() {
        let (xml, file) = two_trains();
        let set = [part("b.xml", false), part("b.xml", false), part("loco2.xml", false)];
        let (mut p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2])], &set);
        assert_eq!(out[0].skip, None);
        p.change(None, |m| m.push(crate::scenario_marks::TrainOp::Player { consist: 2 }));
        let text = p.dry_run(&xml, None).unwrap();
        assert_eq!(index_of(&text, 1), "0");
        assert_eq!(parse_scenario_consists(&text)[0].driven, Some(3));
    }

    #[test]
    fn the_new_player_train_can_take_a_set_too() {
        let (xml, file) = two_trains();
        let set = [part("b.xml", false), part("b.xml", false), part("loco2.xml", false)];
        let mut before = PendingSwaps::default();
        before.change(None, |m| m.push(crate::scenario_marks::TrainOp::Player { consist: 2 }));
        let (p, out) = replace(&before, &xml, None, &file, &[place(1, &[1, 2]), place(2, &[1, 2])], &set);
        assert_eq!((&out[0].skip, &out[1].skip), (&None, &None));
        let text = p.dry_run(&xml, None).unwrap();
        let after = parse_scenario_consists(&text);
        assert_eq!((index_of(&text, 1), index_of(&text, 2)), ("0".into(), "0".into()));
        assert_eq!((after[0].driven, after[1].driven, after[1].is_player), (Some(3), Some(3), true));
    }

    #[test]
    fn an_index_of_a_second_locomotive_does_not_dangle() {
        let (xml, file) = scenario(&[train(1, Some(false), 1, &[("loco.xml", 0), ("loco.xml", 0), ("a.xml", 0)])]);
        let set = [part("b.xml", false), part("b.xml", false), part("loco2.xml", false)];
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2])], &set);
        assert_eq!(out[0].skip, None);
        let text = p.dry_run(&xml, None).unwrap();
        assert_eq!(index_of(&text, 1), "0");
    }

    fn reskinned(xml: &str, nth: usize) -> String {
        let empty = "<ReskinBlueprintID/>";
        let at = xml.match_indices(empty).nth(nth).unwrap().0;
        let skin = "<ReskinBlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>skin.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></ReskinBlueprintID>";
        format!("{}{skin}{}", &xml[..at], &xml[at + empty.len()..])
    }

    #[test]
    fn a_plain_vehicle_of_the_set_takes_the_repaint_off() {
        let (xml, _) = mixed();
        let xml = reskinned(&xml, 3);
        let file = parse_scenario_consists(&xml);
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[4])], &[part("b.xml", false)]);
        assert_eq!(out[0].skip, None);
        assert!(p.get(1, 4).is_some());
        assert!(!p.dry_run(&xml, None).unwrap().contains("skin.xml"));
    }

    /// `trains` with a pick-up order of train `at` for the numbers `numbers`.
    fn ordered(trains: &[String], at: usize, numbers: &[u32]) -> (String, Vec<ScenarioConsist>) {
        let list: String = numbers.iter().map(|n| format!("<e d:type=\"cDeltaString\">{n}</e>")).collect();
        let order = format!("<cDriverInstructionTarget><DisplayName>Yard</DisplayName><Operation>AddToBack</Operation><DueTime>600</DueTime><RailVehicleNumber>{list}</RailVehicleNumber></cDriverInstructionTarget></cDriver>");
        let mut trains = trains.to_vec();
        trains[at] = trains[at].replace("</cDriver>", &order);
        scenario(&trains)
    }

    fn numbered_kinds(p: &PendingSwaps, xml: &str, consist: usize) -> Vec<(String, String)> {
        written(p, xml, consist).vehicles.iter().map(|v| (v.number.clone(), v.blueprint.id.clone())).collect()
    }

    #[test]
    fn a_number_an_order_names_stays_on_a_vehicle_of_its_kind() {
        // the order of train 2 names the locomotive (102) of train 1
        let (xml, file) = ordered(&[train(1, Some(false), 0, &[("a.xml", 0), ("a.xml", 0), ("loco.xml", 0)]), train(2, Some(true), 0, &[("loco.xml", 0)])], 1, &[102]);
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2, 3])], &[part("loco2.xml", false)]);
        assert_eq!(out[0].skip, None);
        assert_eq!(numbered_kinds(&p, &xml, 1), [("102".into(), "loco2.xml".into())]);
        // the locomotive further back in the set than it stood
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2, 3])], &[part("b.xml", false), part("loco2.xml", false), part("c.xml", false), part("d.xml", false)]);
        assert_eq!(out[0].skip, None);
        let got = numbered_kinds(&p, &xml, 1);
        assert_eq!(got.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["b.xml", "loco2.xml", "c.xml", "d.xml"]);
        assert_eq!(got[1].0, "102");
    }

    #[test]
    fn a_set_that_cannot_keep_an_ordered_number_leaves_the_train() {
        let loco_wagon = [train(1, Some(true), 0, &[("loco.xml", 0), ("a.xml", 0)])];
        // the locomotive 100 cannot come behind a wagon that is inserted before it
        let (xml, file) = ordered(&loco_wagon, 0, &[100]);
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2])], &[part("b.xml", false), part("loco2.xml", false)]);
        assert!(matches!(&out[0].skip, Some(Skip::Orders(o)) if o.numbers == ["100"] && o.orders.len() == 1 && o.orders[0].place == "Yard"), "{:?}", out[0].skip);
        assert!(p.is_empty() && out[0].after.is_empty());
        // a wagon that would go without another in its place
        let (xml, file) = ordered(&loco_wagon, 0, &[101]);
        let (_, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2])], &[part("loco2.xml", false)]);
        assert!(matches!(&out[0].skip, Some(Skip::Orders(o)) if o.numbers == ["101"]), "{:?}", out[0].skip);
        // a wagon that would become a locomotive
        let (_, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[2])], &[part("loco2.xml", false)]);
        assert!(matches!(&out[0].skip, Some(Skip::Orders(_))), "{:?}", out[0].skip);
        // other vehicles of the train are free
        let (_, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1])], &[part("loco2.xml", false)]);
        assert_eq!(out[0].skip, None);
    }

    #[test]
    fn renewed_numbers_take_the_orders_with_them() {
        let (xml, file) = ordered(&[train(1, Some(false), 0, &[("a.xml", 0), ("a.xml", 0), ("loco.xml", 0)]), train(2, Some(true), 0, &[("loco.xml", 0)])], 1, &[102]);
        let (p, out) = replace(&PendingSwaps::default(), &xml, None, &file, &[place(1, &[1, 2, 3])], &[part("b.xml", false), part("loco2.xml", false)]);
        assert_eq!(out[0].skip, None);
        let jobs: Vec<_> = p.jobs().into_iter().map(|(t, b)| {
            let kind = if b.id.starts_with("loco") { VehicleKind::Engine } else { VehicleKind::Wagon };
            (t, crate::vehicle_swap::NewVehicle { blueprint: b, name: None, mass: None, info: Some(crate::swap_fixup::BlueprintInfo { kind: Some(kind), ..Default::default() }) })
        }).collect();
        let swapped = crate::vehicle_swap::swap_text(&xml, &jobs, true, true).unwrap();
        let text = crate::scenario_marks::apply_scenario_xml(&swapped.xml, p.scenario(), &p.edit_list(), &p.deletions()).unwrap();
        let after = parse_scenario_consists(&text);
        let loco = after[0].vehicles.iter().find(|v| v.blueprint.id == "loco2.xml").unwrap();
        assert_eq!(parse_extras(&text).orders[0].numbers, [loco.number.clone()]);
    }

    #[test]
    fn sets_are_found_longest_first_and_forward_only() {
        let set = |ids: &[&str]| TrainSet { id: ids.concat(), name: ids.concat(), routes: Vec::new(), vehicles: ids.iter().map(|i| Vehicle { blueprint: bp(i), flipped: false }.into()).collect(), extra: Default::default() };
        let sets = [set(&["a", "b"]), set(&["a", "b", "c"]), set(&["c"])];
        let m = Matcher::new(&sets);
        let chain: Vec<Option<Vehicle>> = ["a", "b", "c", "b", "a", "b"].iter().map(|i| Some(Vehicle { blueprint: bp(i), flipped: false })).collect();
        assert_eq!(m.find(&chain), [Found { start: 0, len: 3, set: 1 }, Found { start: 4, len: 2, set: 0 }]);
        let mut cut = chain.clone();
        cut[1] = None;
        assert_eq!(m.find(&cut), [Found { start: 4, len: 2, set: 0 }]);
        let pair = [set(&["a", "a"])];
        let row = |n: usize| vec![Some(Vehicle { blueprint: bp("a"), flipped: false }); n];
        assert_eq!(Matcher::new(&pair).find(&row(2)).len(), 1);
        assert!(Matcher::new(&pair).find(&row(5)).is_empty());
    }

    fn order(place: &str, numbers: &[u32]) -> String {
        let list: String = numbers.iter().map(|n| format!("<e d:type=\"cDeltaString\">{n}</e>")).collect();
        format!("<cDriverInstructionTarget><DisplayName>{place}</DisplayName><Operation>AddToBack</Operation><DueTime>600</DueTime><RailVehicleNumber>{list}</RailVehicleNumber></cDriverInstructionTarget>")
    }

    /// Train 1 (numbers 100..) is ordered to pick up wagons 200 and 300 of the loose trains 2 and 3; train 2 names its
    /// own wagon 201 as well.
    fn with_orders() -> (String, Vec<ScenarioConsist>) {
        let one = train(1, Some(true), 0, &[("loco.xml", 0), ("a.xml", 0)]).replace("</cDriver>", &format!("{}{}</cDriver>", order("Musterhof", &[200]), order("Beispielweiler", &[300])));
        let two = train(2, Some(false), 0, &[("a.xml", 0), ("a.xml", 0)]).replace("</cDriver>", &format!("{}</cDriver>", order("Probstadt", &[201])));
        scenario(&[one, two, train(3, None, 0, &[("a.xml", 0)])])
    }

    fn target(file: &[ScenarioConsist], consist: usize, pos: usize) -> Target {
        let v = &file[consist - 1].vehicles[pos - 1];
        Target { consist, pos, flipped: v.flipped, old: v.blueprint.clone() }
    }

    fn numbers(p: &PendingSwaps, xml: &str) -> Vec<String> {
        broken_orders(p, xml).map_or_else(Vec::new, |x| x.numbers)
    }

    #[test]
    fn deleting_a_named_vehicle_is_told_with_its_order() {
        let (xml, file) = with_orders();
        let mut p = PendingSwaps::default();
        p.delete(&[(1, 2, bp("a.xml"))]);
        assert_eq!(broken_orders(&p, &xml), None, "nobody names 101");
        p.delete(&[(2, 1, bp("a.xml"))]);
        let lost = broken_orders(&p, &xml).unwrap();
        assert_eq!(lost.numbers, ["200"]);
        assert_eq!(lost.orders.iter().map(|o| (o.consist, o.place.as_str(), o.numbers.clone())).collect::<Vec<_>>(), [(1, "Musterhof", vec!["200".to_string()])]);
        assert!(p.undo_last());
        assert_eq!(broken_orders(&p, &xml), None);
        assert_eq!(file.len(), 3);
    }

    #[test]
    fn another_or_unknown_kind_is_told_the_same_kind_is_not() {
        let (xml, file) = with_orders();
        // all equal wagons of the scenario at once
        let all: Vec<Target> = [(1, 2), (2, 1), (2, 2), (3, 1)].iter().map(|x| target(&file, x.0, x.1)).collect();
        for (kind, want) in [(Some(VehicleKind::Wagon), vec![]), (Some(VehicleKind::Engine), vec!["200", "201", "300"]), (Some(VehicleKind::Tender), vec!["200", "201", "300"]), (None, vec!["200", "201", "300"])] {
            let mut p = PendingSwaps::default();
            if let Some(kind) = kind {
                p.know(&bp("z.xml"), kind);
            }
            p.assign(&all, &bp("z.xml"), Origin::Manual);
            assert_eq!(numbers(&p, &xml), want, "{kind:?}");
        }
    }

    #[test]
    fn marked_properties_alone_break_no_orders() {
        let (xml, _) = with_orders();
        let mut p = PendingSwaps::default();
        p.change(None, |m| m.props.author = Some("Nobody".into()));
        assert_eq!(broken_orders(&p, &xml), None);
    }

    #[test]
    fn orders_of_a_deleted_train_go_with_it() {
        let (xml, _) = with_orders();
        let mut p = PendingSwaps::default();
        // the train with the orders for 200 and 300 goes: they miss nothing any more
        p.change(None, |m| {
            m.gone.insert(1, false);
        });
        assert_eq!(broken_orders(&p, &xml), None);
        // train 2 goes: 200 is missed by train 1, its own order for 201 goes with it
        let mut p = PendingSwaps::default();
        p.change(None, |m| {
            m.gone.insert(2, false);
        });
        assert_eq!(numbers(&p, &xml), ["200"]);
    }

    #[test]
    fn picking_the_own_blueprint_takes_only_a_repaint_off() {
        let skin = "<ReskinBlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>R</Provider><Product>S</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>skin.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></ReskinBlueprintID>";
        let painted = entity("a.xml", 100, 0).replace("<ReskinBlueprintID/>", skin);
        let plain = entity("a.xml", 101, 0);
        let (xml, file) = scenario(&[format!("<Record><cConsist d:id=\"1\"><RailVehicles>{painted}{plain}</RailVehicles><Driver><d:nil/></Driver></cConsist></Record>")]);
        let both = [target(&file, 1, 1), target(&file, 1, 2)];
        let repainted = BTreeSet::from([(1, 1)]);
        let mut p = PendingSwaps::default();
        assert_eq!(p.pick(&both, &bp("a.xml"), &repainted), 1);
        assert!(p.get(1, 1).is_some() && p.get(1, 2).is_none());
        assert_eq!(p.step_count(), 1);
        assert_eq!(broken_orders(&p, &xml), None);
        let out = p.dry_run(&xml, None).unwrap();
        assert!(!out.contains("skin.xml"));
        assert_eq!(parse_scenario_consists(&out), file, "only the repaint goes");
        // another repaint of the same vehicle arrives
        let info = crate::swap_fixup::BlueprintInfo { kind: Some(VehicleKind::Wagon), reskin_of: Some(bp("a.xml")), ..Default::default() };
        let other = crate::vehicle_swap::NewVehicle { blueprint: bp("skin2.xml"), name: None, mass: None, info: Some(info) };
        let mut p = PendingSwaps::default();
        assert_eq!(p.pick(&both[..1], &other.blueprint, &repainted), 1);
        let out = crate::vehicle_swap::swap_vehicles(&xml, &p.jobs()[0].0, &other, true).xml;
        assert!(out.contains("<BlueprintID>skin2.xml</BlueprintID>") && !out.contains(">skin.xml<"));
        assert_eq!(parse_scenario_consists(&out)[0].vehicles[0].blueprint, bp("a.xml"));
    }

    #[test]
    fn swap_rules_tell_the_orders_they_break_and_keep_repaints_of_equal_rules() {
        let (xml, file) = with_orders();
        let rule = |new: &str| crate::swap_rules::Rule { old: bp("a.xml"), new: bp(new) };
        assert_eq!(crate::swap_rules::broken_orders(&xml, &[rule("z.xml")], &[VehicleKind::Wagon]), None);
        assert_eq!(crate::swap_rules::broken_orders(&xml, &[rule("z.xml")], &[VehicleKind::Engine]).unwrap().numbers, ["200", "201", "300"]);
        assert!(crate::swap_rules::rule_targets(&file, &[rule("a.xml")])[0].is_empty());
    }
}
