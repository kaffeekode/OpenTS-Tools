//! Missing vehicles of a whole route: the missing blueprints of every scenario put together, a replacement per
//! blueprint, a preview per scenario and the write of the ticked scenarios.
//!
//! The input per scenario is what `swap_plan::scenario_missing_groups` found (or `None` when its `Scenario.bin` could
//! not be read). [`aggregate`] merges the blueprints of all scenarios (case and slashes ignored), with the vehicle
//! count per scenario. [`proposal`] and [`candidates`] give the replacements of the same class with their certainty
//! (`vehicle_cache::best_replacement`, `suggest`, `explain`); only ●●● and ●●○ are proposed.
//!
//! The chosen replacements are swap rules (`swap_rules::Rule`). [`preview`] says per scenario what would change, from
//! the counts alone (nothing is read or written). [`write_all`] writes the scenarios of the preview marked
//! [`Status::Write`] one after the other through the given write function (in the app `swap_rules::apply_in`: one
//! transaction per scenario with `.bak`, targets taken from the file at the time of writing); a scenario that fails or
//! panics is reported and the next one is written all the same. Scenarios that exist only inside an `.ap` are never
//! written.

use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;

use crate::assets::normalize;
use crate::route::BlueprintRef;
use crate::scenario_consists::VehicleKind;
use crate::swap_rules::Rule;
use crate::vehicle_cache::{self as vc, Certainty, ClassSource, Progress, Reason, Usage, VehicleCache, Want};
use crate::vehicle_swap::{MissingGroup, NewVehicle, SwapOutcome};

/// What is known of one scenario of the route.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenarioInput {
    pub folder: String,
    /// `Scenario.bin` lies loose in the folder (only then it can be written).
    pub loose: bool,
    /// Its missing blueprints; `None` when it could not be read.
    pub groups: Option<Vec<MissingGroup>>,
}

/// One missing blueprint over all scenarios of the route.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteMissing {
    /// Spelling of the first occurrence.
    pub blueprint: BlueprintRef,
    pub kind: VehicleKind,
    /// Vehicles using it in all scenarios.
    pub vehicles: usize,
    /// Per scenario (in input order) the vehicles using it.
    pub scenarios: Vec<(String, usize)>,
}

/// The missing blueprints of all readable scenarios, merged (case and slashes ignored): most vehicles first, then by
/// path.
pub fn aggregate(inputs: &[ScenarioInput]) -> Vec<RouteMissing> {
    let mut rows: Vec<RouteMissing> = Vec::new();
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for s in inputs {
        for g in s.groups.iter().flatten() {
            let i = *at.entry(normalize(&g.blueprint.path())).or_insert_with(|| {
                rows.push(RouteMissing { blueprint: g.blueprint.clone(), kind: g.kind, vehicles: 0, scenarios: Vec::new() });
                rows.len() - 1
            });
            let r = &mut rows[i];
            r.vehicles += g.vehicles;
            if r.kind == VehicleKind::Unknown {
                r.kind = g.kind;
            }
            match r.scenarios.last_mut() {
                Some((f, n)) if *f == s.folder => *n += g.vehicles,
                _ => r.scenarios.push((s.folder.clone(), g.vehicles)),
            }
        }
    }
    rows.sort_by(|a, b| b.vehicles.cmp(&a.vehicles).then_with(|| a.blueprint.path().to_lowercase().cmp(&b.blueprint.path().to_lowercase())));
    rows
}

/// The scenarios ticked at first: every loose, readable one with at least one missing vehicle.
pub fn default_ticks(inputs: &[ScenarioInput]) -> BTreeSet<String> {
    inputs.iter().filter(|s| s.loose && s.groups.as_ref().is_some_and(|g| g.iter().any(|g| g.vehicles > 0))).map(|s| s.folder.clone()).collect()
}

/// A possible replacement: index into `VehicleCache::vehicles`, how sure it is and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub vehicle: usize,
    pub certainty: Certainty,
    pub reasons: Vec<Reason>,
}

fn candidate(cache: &VehicleCache, target: &BlueprintRef, vehicle: usize, want: Want, source: ClassSource, usage: &Usage) -> Candidate {
    let (certainty, reasons) = vc::explain(target, cache.vehicle(vehicle), want, source, usage);
    Candidate { vehicle, certainty, reasons }
}

/// The replacement proposed for `target` without asking (`vehicle_cache::best_replacement`: same class, at least ●●○).
pub fn proposal(cache: &VehicleCache, target: &BlueprintRef, want: Want, source: ClassSource, usage: &Usage) -> Option<Candidate> {
    let (i, _) = vc::best_replacement(cache, target, want, source, usage)?;
    Some(candidate(cache, target, i, want, source, usage))
}

/// The best `max` replacements for `target` that `want` accepts, best first, each with its certainty and reasons.
pub fn candidates(cache: &VehicleCache, target: &BlueprintRef, want: Want, source: ClassSource, usage: &Usage, max: usize) -> Vec<Candidate> {
    let (main, _) = vc::suggest(cache, target, want, "", None, usage);
    main.into_iter().take(max).map(|(i, _)| candidate(cache, target, i, want, source, usage)).collect()
}

/// What happens to a scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Is written.
    Write,
    /// Would change, but lies only inside an `.ap`: skipped.
    ApOnly,
    /// Could not be read.
    Unreadable,
    /// None of the chosen replacements concerns it.
    Nothing,
    /// Would change, but is not ticked.
    NotTicked,
}

/// The preview of one scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenarioPreview {
    pub folder: String,
    pub status: Status,
    /// The rules that concern it, each with the vehicles it swaps there.
    pub swaps: Vec<(Rule, usize)>,
}

impl ScenarioPreview {
    pub fn vehicles(&self) -> usize {
        self.swaps.iter().map(|(_, n)| n).sum()
    }
}

/// What the chosen replacements `rules` (one per missing blueprint) would change in each scenario, in input order.
/// Only counts are used; nothing is read.
pub fn preview(inputs: &[ScenarioInput], rules: &[Rule], ticked: &BTreeSet<String>) -> Vec<ScenarioPreview> {
    inputs
        .iter()
        .map(|s| {
            let Some(groups) = &s.groups else { return ScenarioPreview { folder: s.folder.clone(), status: Status::Unreadable, swaps: Vec::new() } };
            let swaps: Vec<(Rule, usize)> = rules
                .iter()
                .filter(|r| normalize(&r.old.path()) != normalize(&r.new.path()))
                .filter_map(|r| {
                    let key = normalize(&r.old.path());
                    let n: usize = groups.iter().filter(|g| normalize(&g.blueprint.path()) == key).map(|g| g.vehicles).sum();
                    (n > 0).then(|| (r.clone(), n))
                })
                .collect();
            let status = if swaps.is_empty() {
                Status::Nothing
            } else if !s.loose {
                Status::ApOnly
            } else if !ticked.contains(&s.folder) {
                Status::NotTicked
            } else {
                Status::Write
            };
            ScenarioPreview { folder: s.folder.clone(), status, swaps }
        })
        .collect()
}

/// The distinct new blueprints of the scenarios to write (to read each once before writing).
pub fn new_blueprints(plan: &[ScenarioPreview]) -> Vec<BlueprintRef> {
    let mut seen = BTreeSet::new();
    plan.iter()
        .filter(|p| p.status == Status::Write)
        .flat_map(|p| p.swaps.iter().map(|(r, _)| r.new.clone()))
        .filter(|b| seen.insert(normalize(&b.path())))
        .collect()
}

/// Writes every scenario of `plan` marked [`Status::Write`], one after the other: `write(folder, rules)` gets the rules
/// of that scenario only, each with its read new vehicle from `news`. A failed or panicking write is reported and the
/// next scenario is written all the same. `progress.total` is set to the number of scenarios, `progress.done` counts
/// up; once `progress.cancel` is set, the scenarios not started yet are reported as not written. Returns per scenario
/// what the write did, in plan order.
pub fn write_all(plan: &[ScenarioPreview], news: &[NewVehicle], progress: &Progress, mut write: impl FnMut(&str, &[(Rule, NewVehicle)]) -> SwapOutcome) -> Vec<(String, SwapOutcome)> {
    let todo: Vec<&ScenarioPreview> = plan.iter().filter(|p| p.status == Status::Write).collect();
    progress.total.store(todo.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let mut out = Vec::new();
    for p in todo {
        let outcome = if progress.cancel.load(Ordering::Relaxed) {
            SwapOutcome::Failed("abgebrochen – nicht geschrieben".into())
        } else {
            let with_new: Option<Vec<(Rule, NewVehicle)>> = p
                .swaps
                .iter()
                .map(|(r, _)| news.iter().find(|n| normalize(&n.blueprint.path()) == normalize(&r.new.path())).map(|n| (r.clone(), n.clone())))
                .collect();
            match with_new {
                None => SwapOutcome::Failed("neues Fahrzeug nicht gelesen – nicht geschrieben".into()),
                Some(rules) => catch_unwind(AssertUnwindSafe(|| write(&p.folder, &rules))).unwrap_or_else(|_| SwapOutcome::Failed("interner Fehler beim Schreiben".into())),
            }
        };
        out.push((p.folder.clone(), outcome));
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vehicle_cache::{SwapHistory, VehicleClass};
    use crate::vehicle_swap::SwapReport;

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    fn group(id: &str, vehicles: usize) -> MissingGroup {
        MissingGroup { blueprint: bp("Gone", "Pack", id), kind: VehicleKind::Unknown, vehicles, consists: vec![1] }
    }

    fn input(folder: &str, loose: bool, groups: Option<Vec<MissingGroup>>) -> ScenarioInput {
        ScenarioInput { folder: folder.into(), loose, groups }
    }

    fn inputs() -> Vec<ScenarioInput> {
        vec![
            input("a", true, Some(vec![group("RV\\loco.xml", 1), group("RV\\wagon.xml", 4)])),
            input("b", true, Some(vec![group("rv/WAGON.xml", 2)])),
            input("c", false, Some(vec![group("RV\\loco.xml", 3)])),
            input("d", true, None),
            input("e", true, Some(vec![])),
        ]
    }

    #[test]
    fn blueprints_are_merged_over_the_scenarios() {
        let rows = aggregate(&inputs());
        let got: Vec<(&str, usize, Vec<(&str, usize)>)> = rows.iter().map(|r| (r.blueprint.id.as_str(), r.vehicles, r.scenarios.iter().map(|(f, n)| (f.as_str(), *n)).collect())).collect();
        assert_eq!(got, vec![("RV\\wagon.xml", 6, vec![("a", 4), ("b", 2)]), ("RV\\loco.xml", 4, vec![("a", 1), ("c", 3)])]);
        assert!(aggregate(&[]).is_empty());
    }

    #[test]
    fn only_loose_readable_scenarios_with_missing_vehicles_are_ticked() {
        assert_eq!(default_ticks(&inputs()), ["a", "b"].iter().map(|s| s.to_string()).collect());
    }

    #[test]
    fn preview_says_per_scenario_what_changes() {
        let rules = vec![
            Rule { old: bp("gone", "pack", "RV/Wagon.xml"), new: bp("N", "M", "RV\\w.xml") },
            Rule { old: bp("Gone", "Pack", "RV\\loco.xml"), new: bp("N", "M", "RV\\l.xml") },
            // a rule to the blueprint itself changes nothing
            Rule { old: bp("Gone", "Pack", "RV\\x.xml"), new: bp("Gone", "Pack", "RV\\x.xml") },
        ];
        let ticked: BTreeSet<String> = ["a", "c", "d"].iter().map(|s| s.to_string()).collect();
        let p = preview(&inputs(), &rules, &ticked);
        let got: Vec<(&str, Status, usize, usize)> = p.iter().map(|s| (s.folder.as_str(), s.status, s.swaps.len(), s.vehicles())).collect();
        assert_eq!(got, vec![("a", Status::Write, 2, 5), ("b", Status::NotTicked, 1, 2), ("c", Status::ApOnly, 1, 3), ("d", Status::Unreadable, 0, 0), ("e", Status::Nothing, 0, 0)]);
        assert_eq!(new_blueprints(&p).iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), vec!["RV\\w.xml", "RV\\l.xml"]);
        // no rule: nothing anywhere
        assert!(preview(&inputs(), &[], &ticked).iter().all(|s| matches!(s.status, Status::Nothing | Status::Unreadable)));
    }

    fn cache_with(list: &[(&str, &str, &str)]) -> VehicleCache {
        let mut text = String::from("TS-VEHICLE-CACHE\t2\nS\tP\n");
        for (file, kind, class) in list {
            text.push_str(&format!("F\t{}\t0\t1\t1\t{kind}\t{class}\t\tname\n", file.replace('\\', "\\\\")));
        }
        VehicleCache::from_text(&text)
    }

    #[test]
    fn proposals_are_of_the_class_and_at_least_guessed() {
        let cache = cache_with(&[("P\\Q\\RailVehicles\\Electric\\BR185\\br185.bin", "E", "E"), ("P\\Q\\RailVehicles\\Diesel\\BR218\\br218.bin", "E", "D"), ("P\\Q\\RailVehicles\\Freight\\Fals\\fals.bin", "W", "G")]);
        let target = bp("Gone", "Pack", "RailVehicles\\BR185\\a.xml");
        let want = Want::Class(VehicleClass::ElectricLoco);
        let p = proposal(&cache, &target, want, ClassSource::Guessed, &Usage::default()).unwrap();
        assert_eq!((cache.vehicle(p.vehicle).blueprint.id.as_str(), p.certainty), ("RailVehicles\\Electric\\BR185\\br185.xml", Certainty::Medium));
        assert_eq!(p.reasons.first(), Some(&Reason::SameClass(VehicleClass::ElectricLoco)));
        // only the kind known: nothing proposed, but the engines are offered
        let kind = Want::Kind(VehicleKind::Engine);
        assert!(proposal(&cache, &target, kind, ClassSource::KindOnly, &Usage::default()).is_none());
        let all = candidates(&cache, &target, kind, ClassSource::KindOnly, &Usage::default(), 10);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|c| c.certainty == Certainty::Low));
        assert_eq!(candidates(&cache, &target, kind, ClassSource::KindOnly, &Usage::default(), 1).len(), 1);
        // chosen before: sure, even when only the kind is known
        let mut h = SwapHistory::default();
        h.record(&target, &bp("P", "Q", "RailVehicles\\Diesel\\BR218\\br218.xml"));
        let usage = Usage { recent: &[], history: Some(&h) };
        let p = proposal(&cache, &target, kind, ClassSource::KindOnly, &usage).unwrap();
        assert_eq!((cache.vehicle(p.vehicle).blueprint.id.as_str(), p.certainty), ("RailVehicles\\Diesel\\BR218\\br218.xml", Certainty::High));
    }

    fn nv(id: &str) -> NewVehicle {
        NewVehicle { blueprint: bp("N", "M", id), name: None, mass: None, info: None }
    }

    #[test]
    fn one_failed_scenario_does_not_stop_the_others() {
        let rules = vec![Rule { old: bp("Gone", "Pack", "RV\\wagon.xml"), new: bp("N", "M", "RV\\w.xml") }, Rule { old: bp("Gone", "Pack", "RV\\loco.xml"), new: bp("N", "M", "RV\\l.xml") }];
        let mut list = inputs();
        list.push(input("f", true, Some(vec![group("RV\\loco.xml", 1)])));
        let ticked: BTreeSet<String> = ["a", "b", "c", "f"].iter().map(|s| s.to_string()).collect();
        let plan = preview(&list, &rules, &ticked);
        let progress = Progress::default();
        let mut calls: Vec<(String, Vec<String>)> = Vec::new();
        let res = write_all(&plan, &[nv("RV\\w.xml"), nv("RV\\l.xml")], &progress, |f, rules| {
            calls.push((f.to_string(), rules.iter().map(|(r, n)| format!("{}>{}", r.old.id, n.blueprint.id)).collect()));
            match f {
                "a" => SwapOutcome::Failed("kaputt".into()),
                "b" => panic!("boom"),
                _ => SwapOutcome::WrittenOk(SwapReport::default()),
            }
        });
        // the .ap-only scenario is never written; each gets only its own rules
        assert_eq!(calls, vec![("a".into(), vec!["RV\\wagon.xml>RV\\w.xml".into(), "RV\\loco.xml>RV\\l.xml".into()]), ("b".into(), vec!["RV\\wagon.xml>RV\\w.xml".into()]), ("f".into(), vec!["RV\\loco.xml>RV\\l.xml".into()])]);
        let got: Vec<(&str, bool)> = res.iter().map(|(f, o)| (f.as_str(), o.file_changed())).collect();
        assert_eq!(got, vec![("a", false), ("b", false), ("f", true)]);
        assert!(matches!(&res[1].1, SwapOutcome::Failed(t) if t.contains("interner Fehler")));
        assert_eq!((progress.done.load(Ordering::Relaxed), progress.total.load(Ordering::Relaxed)), (3, 3));
        // a new vehicle that was not read: that scenario fails, nothing is called for it
        let res = write_all(&plan, &[nv("RV\\l.xml")], &Progress::default(), |_, _| SwapOutcome::WrittenOk(SwapReport::default()));
        assert_eq!(res.iter().map(|(_, o)| o.file_changed()).collect::<Vec<_>>(), vec![false, false, true]);
        // cancelled: nothing more is written, every scenario is still reported
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        let res = write_all(&plan, &[nv("RV\\w.xml"), nv("RV\\l.xml")], &progress, |_, _| unreachable!("cancelled"));
        assert_eq!(res.len(), 3);
        assert!(res.iter().all(|(_, o)| matches!(o, SwapOutcome::Failed(t) if t.contains("abgebrochen"))));
    }
}
