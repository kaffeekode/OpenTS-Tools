//! A train set ("Verband") in place of vehicles of a scenario, and the sets that stand in a train.
//!
//! Nothing here writes: a replacement is a number of the ordinary marks of [`PendingSwaps`] (assignments, deletions,
//! vehicles to insert, flips) made into one undo step, which "Speichern" writes like any other. Before it is taken,
//! the write is tried on the scenario text and the result is compared with what was meant.

use std::collections::{BTreeSet, HashMap};

use crate::assets::normalize;
use crate::consists::Vehicle;
use crate::route::BlueprintRef;
use crate::scenario_consists::{parse_scenario_consists, ScenarioConsist, VehicleKind};
use crate::scenario_marks::Refusal;
use crate::swap_plan::{Origin, PendingSwaps};
use crate::train_sets::TrainSet;
use crate::vehicle_swap::Target;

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

/// Marks one train in `p`.
fn mark(p: &mut PendingSwaps, c: &ScenarioConsist, place: &Place, parts: &[Part]) -> Result<(), Skip> {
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
    // the player's locomotive as marked so far
    let driven = c.is_player.then(|| {
        let marked = c.vehicles.iter().find(|v| p.edit_of(c.index, v.pos).is_some_and(|e| e.drive)).map(|v| v.pos);
        let new = c.vehicles.iter().find(|v| p.edit_of(c.index, v.pos).is_some_and(|e| e.drive_new.is_some())).map(|v| v.pos);
        marked.or(new).or(c.driven)
    });
    let driven = driven.flatten().filter(|d| chosen.contains(d));
    // the range that takes over the player's cab
    let cab = driven.and_then(|d| place.ranges.iter().position(|r| r.0.contains(&d)));
    p.clear_vehicles(&chosen.iter().map(|x| (c.index, *x)).collect::<Vec<_>>());
    for (k, (ps, turned)) in place.ranges.iter().enumerate() {
        let parts = oriented(parts, *turned);
        let n = ps.len().min(parts.len());
        let drive = if cab == Some(k) { Some(parts.iter().position(|x| x.kind == VehicleKind::Engine).ok_or(Skip::PlayerWithoutEngine)?) } else { None };
        let vehicle = |pos: usize| c.vehicles.iter().find(|v| v.pos == pos).ok_or(Skip::Locked);
        for i in 0..n {
            let v = vehicle(ps[i])?;
            let part = &parts[i];
            let target = Target { consist: c.index, pos: v.pos, flipped: v.flipped, old: v.blueprint.clone() };
            p.assign(&[target], &part.blueprint, Origin::Manual);
            let flip = v.flipped != part.flipped;
            let further = flip || part.loaded.is_some() || drive == Some(i) || (i + 1 == n && parts.len() > n);
            if part.reskin && further {
                return Err(Skip::Reskin);
            }
            p.edit(c.index, v.pos, &v.blueprint, |e| {
                e.flip = flip;
                e.loaded = part.loaded;
                e.drive = drive == Some(i);
                if e.drive {
                    e.drive_new = None;
                }
            });
        }
        let gone: Vec<(usize, usize, BlueprintRef)> = ps[n..].iter().map(|x| vehicle(*x).map(|v| (c.index, v.pos, v.blueprint.clone()))).collect::<Result<_, _>>()?;
        p.delete(&gone);
        if parts.len() > n {
            let anchor = vehicle(ps[n - 1])?;
            // a new vehicle starts turned like the one it is inserted behind
            let base = parts[n - 1].flipped;
            let more = &parts[n..];
            p.edit(c.index, anchor.pos, &anchor.blueprint, |e| {
                e.add = more.iter().map(|x| x.blueprint.clone()).collect();
                e.flip_new = more.iter().enumerate().filter(|(_, x)| x.flipped != base).map(|(j, _)| j).collect();
                e.load_new = more.iter().enumerate().filter_map(|(j, x)| Some((j, x.loaded?))).collect();
                e.drive_new = drive.and_then(|d| d.checked_sub(n));
                if e.drive_new.is_some() {
                    e.drive = false;
                }
            });
        }
    }
    Ok(())
}

/// Whether the tried text `out` holds train `c` as meant.
fn verify(out: &[ScenarioConsist], before: &[ScenarioConsist], c: &ScenarioConsist, want: &[(String, bool)]) -> Result<(), Skip> {
    let new = out.iter().find(|x| x.index == c.index).ok_or(Skip::Unexpected)?;
    let old = before.iter().find(|x| x.index == c.index).ok_or(Skip::Unexpected)?;
    let got: Vec<Shown> = new.vehicles.iter().map(|v| Shown { blueprint: v.blueprint.clone(), flipped: v.flipped }).collect();
    if !same(&got, want) {
        return Err(Skip::Unexpected);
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
    let try_write = |p: &PendingSwaps| p.without_deleted_trains().dry_run(xml, file_start).map(|x| parse_scenario_consists(&x));
    let before = match try_write(&base) {
        Ok(x) => x,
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
    if found.iter().all(|(p, c)| mark(&mut all, c, p, parts).is_ok()) {
        if let Ok(out) = try_write(&all) {
            if found.iter().zip(&wanted).all(|((_, c), want)| verify(&out, &before, c, want).is_ok()) {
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
        let result = mark(&mut trial, c, p, parts).and_then(|_| {
            let out = try_write(&trial).map_err(Skip::Refused)?;
            verify(&out, &before, c, want)
        });
        o.skip = result.err();
    }
    let mut work = base;
    for (o, (p, c)) in outcomes.iter_mut().zip(&found).filter(|(o, _)| o.skip.is_none()) {
        if let Err(why) = mark(&mut work, c, p, parts) {
            o.skip = Some(why);
        }
    }
    let failed = match try_write(&work) {
        Ok(out) => found.iter().zip(&wanted).zip(&outcomes).filter(|(_, o)| o.skip.is_none()).find_map(|(((_, c), want), _)| verify(&out, &before, c, want).err()),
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
        // the only locomotive is one of the added vehicles: the write would leave the driven one unclear
        assert_eq!(out[0].skip, Some(Skip::DrivenUnclear));
        assert!(p.is_empty());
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
}
