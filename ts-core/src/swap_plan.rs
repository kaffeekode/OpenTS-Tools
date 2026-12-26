//! Planned vehicle swaps of one scenario, before anything is written.
//!
//! [`PendingSwaps`] holds at most one assignment per vehicle, keyed by (consist, position) as the editing functions
//! count them (both 1-based). Every change is one undo step; [`PendingSwaps::jobs`] turns the assignments into the
//! swaps that `vehicle_swap::swap_vehicles_in` writes in one go. Each assignment keeps the [`Target`] it was made for
//! (with the blueprint the vehicle had then), so a write checks that the file still fits.
//!
//! [`auto_assign`] enters suggestions for missing blueprints, but only those that fit the class with at least ●●○
//! (see [`Certainty`]); it never writes. [`scenario_missing_groups`] lists the missing blueprints of a scenario without
//! converting it (for the scenario list).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::assets::{normalize, AssetIndex};
use crate::error::Result;
use crate::route::BlueprintRef;
use crate::scenario_consists::{self as scc, ScenarioConsist, ScenarioVehicle, VehicleKind};
use crate::scenario_marks::{ScenarioMarks, TrainOp};
use crate::vehicle_cache::{self as vc, Certainty, ClassSource, Usage, VehicleCache, Want};
use crate::swap_fixup::BlueprintInfo;
use crate::vehicle_swap::{self as vs, MissingGroup, NewVehicle, Target};

/// How an assignment came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Chosen by the user.
    Manual,
    /// Entered by [`auto_assign`], with its certainty.
    Suggested(Certainty),
    /// From a saved swap rule.
    Rule,
}

/// One vehicle that is to get a new blueprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assign {
    /// The vehicle, with the blueprint it had when the assignment was made.
    pub target: Target,
    pub new: BlueprintRef,
    pub origin: Origin,
}

impl Assign {
    pub fn old(&self) -> &BlueprintRef {
        &self.target.old
    }
}

/// (consist, position), both 1-based.
type Key = (usize, usize);

/// Changes to one vehicle that keep it in its place (written with the swaps, see `scenario_consists::apply_marks`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    /// The blueprint the vehicle had when the mark was made.
    pub old: BlueprintRef,
    pub flip: bool,
    pub number: Option<String>,
    pub loaded: Option<bool>,
    /// Make it the driven locomotive (at most one vehicle per consist).
    pub drive: bool,
    /// Copies to insert directly after it.
    pub copies: usize,
    /// Other vehicles to insert directly after it (before the copies' successors), in this order.
    pub add: Vec<BlueprintRef>,
    /// Which of `add` (by its place) the player is to drive.
    pub drive_new: Option<usize>,
    /// Which of `add` are turned round.
    pub flip_new: BTreeSet<usize>,
    /// Which of `add` are to be loaded or empty; the others are loaded like the vehicle they go behind.
    pub load_new: BTreeMap<usize, bool>,
}

impl Edit {
    /// How the vehicle itself stands after the write; `file` = how it stands now.
    pub fn flipped_after(&self, file: bool) -> bool {
        file != self.flip
    }

    /// How `add[j]` stands: like the vehicle it goes behind (after its own flip), unless marked in `flip_new`.
    pub fn new_flipped(&self, file: bool, j: usize) -> bool {
        self.flipped_after(file) != self.flip_new.contains(&j)
    }

    /// Only what is to be inserted behind the vehicle (all that is left of the marks of a deleted one).
    ///
    /// `flip_new` and `load_new` are read against the vehicle they go behind, so its own flip and load move into them.
    fn inserts(&self) -> Edit {
        let flip_new = (0..self.add.len()).filter(|j| self.flip != self.flip_new.contains(j)).collect();
        let mut load_new = self.load_new.clone();
        if let Some(on) = self.loaded {
            for j in 0..self.add.len() {
                load_new.entry(j).or_insert(on);
            }
        }
        Edit { old: self.old.clone(), add: self.add.clone(), drive_new: self.drive_new, flip_new, load_new, ..Edit::default() }
    }

    fn is_nothing(&self) -> bool {
        !self.flip && self.number.is_none() && self.loaded.is_none() && !self.drive && self.copies == 0 && self.add.is_empty()
    }
}

/// The assignments of one scenario and their undo steps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PendingSwaps {
    by_vehicle: BTreeMap<Key, Assign>,
    /// Vehicles marked for deletion, with the blueprint each had then. Never also in `by_vehicle`.
    deletes: BTreeMap<Key, BlueprintRef>,
    edits: BTreeMap<Key, Edit>,
    /// Train actions, deleted consists and `ScenarioProperties.xml` values.
    other: ScenarioMarks,
    /// Per step what it changed.
    steps: Vec<Step>,
    /// What kind the vehicles are that are to come in (normalised path), for the dry run of [`PendingSwaps::check`].
    kinds: BTreeMap<String, VehicleKind>,
}

/// The vehicles one step changed, with what each had before.
#[derive(Debug, Clone, Default, PartialEq)]
struct Step {
    assigns: Vec<(Key, Option<Assign>)>,
    deletes: Vec<(Key, Option<BlueprintRef>)>,
    edits: Vec<(Key, Option<Edit>)>,
    /// The other marks as they were before, when the step changed them.
    other: Option<Box<ScenarioMarks>>,
    /// Steps of the same tag (typing in one field) are one step.
    tag: Option<String>,
}

/// The vehicles that go from one old blueprint to one new one (case and slashes ignored).
#[derive(Debug, Clone, PartialEq)]
pub struct PendingGroup {
    pub old: BlueprintRef,
    pub new: BlueprintRef,
    /// Origin of the first vehicle.
    pub origin: Origin,
    pub targets: Vec<Target>,
}

impl PendingSwaps {
    /// Assigns `new` to every target, as one undo step. Returns the number of vehicles that changed.
    pub fn assign(&mut self, targets: &[Target], new: &BlueprintRef, origin: Origin) -> usize {
        self.assign_batch(&[(targets.to_vec(), new.clone(), origin)])
    }

    /// Several assignments as one undo step. A target whose old blueprint is the new one itself loses its assignment
    /// instead. Returns the number of vehicles that changed.
    pub fn assign_batch(&mut self, items: &[(Vec<Target>, BlueprintRef, Origin)]) -> usize {
        self.assign_all(items, false)
    }

    /// [`PendingSwaps::assign`] that also holds for the blueprint the vehicle already has: writing it takes the
    /// vehicle's repaint off.
    pub fn assign_plain(&mut self, target: &Target, new: &BlueprintRef) -> usize {
        self.assign_all(&[(vec![target.clone()], new.clone(), Origin::Manual)], true)
    }

    /// The user picks `new` for `targets` (one undo step). A repainted vehicle (`repainted`: consist, position) that
    /// gets its own blueprint is written again, which takes the repaint off; any other vehicle that gets the blueprint
    /// it has stays as it is.
    pub fn pick(&mut self, targets: &[Target], new: &BlueprintRef, repainted: &BTreeSet<(usize, usize)>) -> usize {
        let (plain, rest): (Vec<Target>, Vec<Target>) = targets.iter().cloned().partition(|t| repainted.contains(&(t.consist, t.pos)));
        let from = self.steps.len();
        let n = self.assign_all(&[(plain, new.clone(), Origin::Manual)], true) + self.assign_all(&[(rest, new.clone(), Origin::Manual)], false);
        self.merge_steps(from);
        n
    }

    fn assign_all(&mut self, items: &[(Vec<Target>, BlueprintRef, Origin)], keep_same: bool) -> usize {
        let mut step = Step::default();
        let mut touched: BTreeSet<Key> = BTreeSet::new();
        for (targets, new, origin) in items {
            let n = normalize(&new.path());
            for t in targets {
                if self.other.locked(t.consist) {
                    continue;
                }
                let key = (t.consist, t.pos);
                let next = (keep_same || normalize(&t.old.path()) != n).then(|| Assign { target: t.clone(), new: new.clone(), origin: *origin });
                let before = self.by_vehicle.get(&key).cloned();
                // a replacement keeps a vehicle that was marked for deletion
                if let Some(bp) = self.deletes.remove(&key) {
                    step.deletes.push((key, Some(bp)));
                }
                if before == next {
                    continue;
                }
                // undo goes back to the state before the whole step
                if touched.insert(key) {
                    step.assigns.push((key, before));
                }
                match next {
                    Some(a) => self.by_vehicle.insert(key, a),
                    None => self.by_vehicle.remove(&key),
                };
            }
        }
        self.push_step(step)
    }

    /// Removes the marks (assignment or deletion) of these vehicles, as one undo step. Returns how many there were.
    pub fn unassign(&mut self, keys: &[(usize, usize)]) -> usize {
        self.remove_marks(keys, true)
    }

    /// With `keep_inserts` a deletion that is taken back leaves what is to be inserted behind the vehicle.
    fn remove_marks(&mut self, keys: &[(usize, usize)], keep_inserts: bool) -> usize {
        let mut step = Step::default();
        for k in keys.iter().collect::<BTreeSet<_>>() {
            if let Some(a) = self.by_vehicle.remove(k) {
                step.assigns.push((*k, Some(a)));
            }
            let undeleted = self.deletes.remove(k);
            let was_deleted = undeleted.is_some();
            if let Some(bp) = undeleted {
                step.deletes.push((*k, Some(bp)));
                // "delete empty consists" no longer holds for a train that keeps a vehicle
                if self.other.gone.get(&k.0) == Some(&true) {
                    step.other.get_or_insert_with(|| Box::new(self.other.clone()));
                    self.other.gone.remove(&k.0);
                }
            }
            if keep_inserts && was_deleted {
                continue;
            }
            if let Some(e) = self.edits.remove(k) {
                step.edits.push((*k, Some(e)));
            }
        }
        self.push_step(step)
    }

    /// Marks these vehicles (consist, position, blueprint) for deletion, as one undo step; an assignment of them goes.
    /// Returns the number of vehicles newly marked.
    pub fn delete(&mut self, vehicles: &[(usize, usize, BlueprintRef)]) -> usize {
        let mut step = Step::default();
        for (consist, pos, bp) in vehicles {
            let key = (*consist, *pos);
            if self.deletes.contains_key(&key) || self.other.locked(*consist) {
                continue;
            }
            if let Some(a) = self.by_vehicle.remove(&key) {
                step.assigns.push((key, Some(a)));
            }
            if let Some(e) = self.edits.remove(&key) {
                let kept = Edit::inserts(&e);
                if !kept.is_nothing() {
                    self.edits.insert(key, kept);
                }
                step.edits.push((key, Some(e)));
            }
            self.deletes.insert(key, bp.clone());
            step.deletes.push((key, None));
        }
        self.push_step(step)
    }

    pub fn is_deleted(&self, consist: usize, pos: usize) -> bool {
        self.deletes.contains_key(&(consist, pos))
    }

    /// Marked in any way.
    pub fn is_marked(&self, consist: usize, pos: usize) -> bool {
        self.is_resolved(consist, pos) || self.edits.contains_key(&(consist, pos))
    }

    /// Assigned, marked for deletion or in a consist that is replaced or deleted: its blueprint will not stay.
    pub fn is_resolved(&self, consist: usize, pos: usize) -> bool {
        self.by_vehicle.contains_key(&(consist, pos)) || self.is_deleted(consist, pos) || self.other.locked(consist)
    }

    /// The marks that are no vehicle marks.
    pub fn scenario(&self) -> &ScenarioMarks {
        &self.other
    }

    /// Changes the train actions, deleted consists and scenario values with `f`, as one undo step. Vehicle marks that
    /// no longer fit go in the same step: those of replaced or deleted consists, single load states when all are
    /// loaded or unloaded, the driven loco elsewhere when another train becomes the player's. Consecutive changes with
    /// the same `tag` are one step (typing in a field). Returns 1 if something changed.
    pub fn change(&mut self, tag: Option<&str>, f: impl FnOnce(&mut ScenarioMarks)) -> usize {
        let before = self.other.clone();
        f(&mut self.other);
        let other = &mut self.other;
        let targeted: BTreeSet<usize> = other.ops.iter().filter_map(TrainOp::consist).chain(other.gone.keys().copied()).chain(other.order.keys().copied()).collect();
        other.expect.retain(|c, _| targeted.contains(c));
        let locked: Vec<usize> = other.order.keys().copied().filter(|c| other.locked(*c)).collect();
        for c in locked {
            other.order.remove(&c);
        }
        if before == self.other {
            return 0;
        }
        let pushed = |pick: fn(&TrainOp) -> bool| {
            let last = |m: &ScenarioMarks| (m.ops.iter().filter(|o| pick(o)).count(), m.ops.iter().rev().find(|o| pick(o)).cloned());
            let (a, b) = (last(&before), last(&self.other));
            (b.0 >= a.0 && a != b).then_some(b.1).flatten()
        };
        let load = pushed(|o| matches!(o, TrainOp::LoadAll { .. })).is_some();
        let player = match pushed(|o| matches!(o, TrainOp::Player { .. })) {
            Some(TrainOp::Player { consist }) => Some(consist),
            _ => None,
        };
        let mut step = Step { other: Some(Box::new(before)), tag: tag.map(str::to_string), ..Step::default() };
        let keys: BTreeSet<Key> = self.by_vehicle.keys().chain(self.deletes.keys()).chain(self.edits.keys()).copied().collect();
        for key in keys {
            // "delete empty" keeps the deletions that empty the consist
            if self.other.locked(key.0) {
                if let Some(a) = self.by_vehicle.remove(&key) {
                    step.assigns.push((key, Some(a)));
                }
                if let Some(bp) = self.deletes.remove(&key) {
                    step.deletes.push((key, Some(bp)));
                }
                if let Some(e) = self.edits.remove(&key) {
                    step.edits.push((key, Some(e)));
                }
                continue;
            }
            let Some(old) = self.edits.get(&key) else { continue };
            let mut e = old.clone();
            if load {
                e.loaded = None;
            }
            if player.is_some_and(|p| p != key.0) {
                e.drive = false;
                e.drive_new = None;
            }
            if e != *old {
                step.edits.push((key, Some(old.clone())));
                if e.is_nothing() {
                    self.edits.remove(&key);
                } else {
                    self.edits.insert(key, e);
                }
            }
        }
        let only_other = step.assigns.is_empty() && step.deletes.is_empty() && step.edits.is_empty();
        if only_other && tag.is_some() {
            if let Some(last) = self.steps.last() {
                if last.tag.as_deref() == tag {
                    if last.other.as_deref() == Some(&self.other) {
                        self.steps.pop();
                    }
                    return 1;
                }
            }
        }
        self.steps.push(step);
        1
    }

    pub fn edit_of(&self, consist: usize, pos: usize) -> Option<&Edit> {
        self.edits.get(&(consist, pos))
    }

    /// Changes the edits of one vehicle with `f`, as one undo step (an edit that ends up empty is dropped, so flipping
    /// twice leaves no mark). `drive` moves from any other vehicle of the consist. Of a vehicle marked for deletion
    /// only the vehicles inserted behind it change. Returns 1 if something changed.
    pub fn edit(&mut self, consist: usize, pos: usize, blueprint: &BlueprintRef, f: impl FnOnce(&mut Edit)) -> usize {
        let key = (consist, pos);
        if self.other.locked(consist) {
            return 0;
        }
        let before = self.edits.get(&key).cloned();
        let mut next = before.clone().unwrap_or_else(|| Edit { old: blueprint.clone(), ..Edit::default() });
        f(&mut next);
        if self.is_deleted(consist, pos) {
            // the vehicle itself cannot be changed any more (a stored edit of it has neither)
            (next.flip, next.loaded) = (false, None);
            next = next.inserts();
        }
        let next = (!next.is_nothing()).then_some(next);
        if before == next {
            return 0;
        }
        let mut step = Step::default();
        if next.as_ref().is_some_and(|e| e.drive || e.drive_new.is_some()) {
            let others: Vec<Key> = self.edits.iter().filter(|(k, e)| k.0 == consist && **k != key && (e.drive || e.drive_new.is_some())).map(|(k, _)| *k).collect();
            for k in others {
                let Some(mut e) = self.edits.remove(&k) else { continue };
                step.edits.push((k, Some(e.clone())));
                e.drive = false;
                e.drive_new = None;
                if !e.is_nothing() {
                    self.edits.insert(k, e);
                }
            }
        }
        match next {
            Some(e) => self.edits.insert(key, e),
            None => self.edits.remove(&key),
        };
        step.edits.push((key, before));
        self.push_step(step);
        1
    }

    /// Number of undo steps.
    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    /// Notes what kind a vehicle is that is to come in.
    pub fn know(&mut self, blueprint: &BlueprintRef, kind: VehicleKind) {
        self.kinds.insert(normalize(&blueprint.path()), kind);
    }

    /// The noted kind of a vehicle that is to come in; `Unknown` when none was noted.
    pub fn incoming_kind(&self, blueprint: &BlueprintRef) -> VehicleKind {
        self.kinds.get(&normalize(&blueprint.path())).copied().unwrap_or_default()
    }

    /// A vehicle as far as the dry run knows it: its blueprint and, where noted, its kind.
    fn stand_in(&self, blueprint: &BlueprintRef) -> NewVehicle {
        let info = self.kinds.get(&normalize(&blueprint.path())).map(|k| BlueprintInfo { kind: Some(*k), ..BlueprintInfo::default() });
        NewVehicle { blueprint: blueprint.clone(), name: None, mass: None, info }
    }

    /// Whether every mark fits the scenario text `xml` as it is read now (a dry run of the write).
    /// `file_start` is the scenario start as `ScenarioProperties.xml` has it now.
    pub fn check(&self, xml: &str, file_start: Option<f32>) -> std::result::Result<(), crate::scenario_marks::Refusal> {
        self.dry_run(xml, file_start).map(drop)
    }

    /// The scenario text as it would be written, as far as it can be told without reading the new blueprints.
    pub fn dry_run(&self, xml: &str, file_start: Option<f32>) -> std::result::Result<String, crate::scenario_marks::Refusal> {
        let mut out = xml.to_string();
        for (targets, new) in self.jobs() {
            out = vs::swap_vehicles(&out, &targets, &self.stand_in(&new), true).xml;
        }
        let added: Vec<NewVehicle> = self.edits.values().flat_map(|e| &e.add).map(|b| self.stand_in(b)).collect();
        crate::scenario_marks::apply_scenario_xml_with(&out, &self.other, &self.edit_list(), &self.deletions(), &added, file_start)
    }

    /// Takes every mark of these vehicles (consist, position) away, also what was to be inserted behind them.
    pub fn clear_vehicles(&mut self, keys: &[(usize, usize)]) -> usize {
        self.remove_marks(keys, false)
    }

    /// Makes one undo step of all steps after the first `from`.
    pub fn merge_steps(&mut self, from: usize) {
        if self.steps.len() <= from + 1 {
            return;
        }
        let later = self.steps.split_off(from);
        let mut one = Step::default();
        let (mut assigns, mut deletes, mut edits) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for step in later {
            // undo goes back to what was there before the first of them
            one.assigns.extend(step.assigns.into_iter().filter(|x| assigns.insert(x.0)));
            one.deletes.extend(step.deletes.into_iter().filter(|x| deletes.insert(x.0)));
            one.edits.extend(step.edits.into_iter().filter(|x| edits.insert(x.0)));
            one.other = one.other.or(step.other);
        }
        self.steps.push(one);
    }

    /// The marks without the trains to be deleted, so that the consists keep their numbers in a dry run.
    pub fn without_deleted_trains(&self) -> PendingSwaps {
        let mut out = self.clone();
        out.other.gone.clear();
        out
    }

    /// The targets that have no assignment or deletion yet.
    pub fn unresolved(&self, mut targets: Vec<Target>) -> Vec<Target> {
        targets.retain(|t| !self.is_resolved(t.consist, t.pos));
        targets
    }

    /// The edits to write, each with the blueprint its vehicle has once the swaps are written.
    pub fn edit_list(&self) -> Vec<(usize, usize, Edit)> {
        self.edits
            .iter()
            .map(|(k, e)| {
                let mut e = e.clone();
                if let Some(a) = self.by_vehicle.get(k) {
                    e.old = a.new.clone();
                }
                (k.0, k.1, e)
            })
            .collect()
    }

    /// The deletions to write, last vehicle first, so that the positions of the others stay valid.
    pub fn deletions(&self) -> Vec<(usize, usize, BlueprintRef)> {
        self.deletes.iter().rev().map(|((c, p), bp)| (*c, *p, bp.clone())).collect()
    }

    fn push_step(&mut self, step: Step) -> usize {
        let keys: BTreeSet<Key> = step.assigns.iter().map(|x| x.0).chain(step.deletes.iter().map(|x| x.0)).chain(step.edits.iter().map(|x| x.0)).collect();
        let n = keys.len();
        if n > 0 {
            self.steps.push(step);
        }
        n
    }

    /// Takes every mark of one train back (its vehicles, its actions, its deletion), as one undo step.
    pub fn forget_train(&mut self, consist: usize) -> usize {
        let keys: Vec<Key> = self.by_vehicle.keys().chain(self.deletes.keys()).chain(self.edits.keys()).filter(|k| k.0 == consist).copied().collect();
        let targeted = self.other.targets_consist(consist);
        let before = self.other.clone();
        let steps = self.steps.len();
        let n = self.remove_marks(&keys, false);
        if targeted {
            self.other.forget_consist(consist);
            self.other.expect.remove(&consist);
            if self.steps.len() == steps {
                self.steps.push(Step::default());
            }
            if let Some(s) = self.steps.last_mut() {
                s.other = Some(Box::new(before));
            }
        }
        n + usize::from(targeted)
    }

    /// Takes the last step back (every vehicle gets the assignment it had before). False when there is none.
    pub fn undo_last(&mut self) -> bool {
        let Some(step) = self.steps.pop() else { return false };
        for (key, before) in step.assigns {
            match before {
                Some(a) => self.by_vehicle.insert(key, a),
                None => self.by_vehicle.remove(&key),
            };
        }
        for (key, before) in step.deletes {
            match before {
                Some(bp) => self.deletes.insert(key, bp),
                None => self.deletes.remove(&key),
            };
        }
        for (key, before) in step.edits {
            match before {
                Some(e) => self.edits.insert(key, e),
                None => self.edits.remove(&key),
            };
        }
        if let Some(before) = step.other {
            self.other = *before;
        }
        true
    }

    /// Drops every assignment and every undo step (after a write or when discarding).
    pub fn clear(&mut self) {
        self.by_vehicle.clear();
        self.deletes.clear();
        self.edits.clear();
        self.other = ScenarioMarks::default();
        self.steps.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.by_vehicle.is_empty() && self.deletes.is_empty() && self.edits.is_empty() && self.other.is_empty()
    }

    /// Number of marked changes: vehicles, train actions, deleted consists and scenario values.
    pub fn changes(&self) -> usize {
        self.vehicles() + self.other.count()
    }

    /// Number of marked vehicles.
    pub fn vehicles(&self) -> usize {
        self.by_vehicle.keys().chain(self.deletes.keys()).chain(self.edits.keys()).collect::<BTreeSet<_>>().len()
    }

    /// The assignment of vehicle `pos` of consist `consist`.
    pub fn get(&self, consist: usize, pos: usize) -> Option<&Assign> {
        self.by_vehicle.get(&(consist, pos))
    }

    /// Number of distinct consists with an assignment.
    pub fn consists(&self) -> usize {
        self.by_vehicle.keys().chain(self.deletes.keys()).chain(self.edits.keys()).map(|k| k.0).collect::<BTreeSet<_>>().len()
    }

    /// The assignments grouped by old and new blueprint, in the order of their first vehicle.
    pub fn groups(&self) -> Vec<PendingGroup> {
        let mut out: Vec<PendingGroup> = Vec::new();
        let mut at: BTreeMap<(String, String), usize> = BTreeMap::new();
        for a in self.by_vehicle.values() {
            let key = (normalize(&a.old().path()), normalize(&a.new.path()));
            let i = *at.entry(key).or_insert_with(|| {
                out.push(PendingGroup { old: a.old().clone(), new: a.new.clone(), origin: a.origin, targets: Vec::new() });
                out.len() - 1
            });
            out[i].targets.push(a.target.clone());
        }
        out
    }

    /// The swaps to write: the targets of each new blueprint (in vehicle order), for `vehicle_swap::swap_vehicles_in`
    /// once the new blueprints are read.
    pub fn jobs(&self) -> Vec<(Vec<Target>, BlueprintRef)> {
        let mut out: Vec<(Vec<Target>, BlueprintRef)> = Vec::new();
        let mut at: BTreeMap<String, usize> = BTreeMap::new();
        for a in self.by_vehicle.values() {
            let i = *at.entry(normalize(&a.new.path())).or_insert_with(|| {
                out.push((Vec::new(), a.new.clone()));
                out.len() - 1
            });
            out[i].0.push(a.target.clone());
        }
        out
    }
}

/// A missing blueprint and what its replacement should be (see `vehicle_cache::want_for`).
#[derive(Debug, Clone, PartialEq)]
pub struct MissingWant {
    pub group: MissingGroup,
    pub want: Want,
    pub source: ClassSource,
}

/// For every missing blueprint: its best replacement of exactly the wanted class with at least ●●○
/// (`vehicle_cache::best_replacement`), for those of its vehicles in `consists` that are not marked yet. Everything
/// is one undo step; nothing is written. Returns what was entered: old and new blueprint, certainty.
pub fn auto_assign(pending: &mut PendingSwaps, consists: &[ScenarioConsist], missing: &[MissingWant], cache: &VehicleCache, usage: &Usage) -> Vec<(BlueprintRef, BlueprintRef, Certainty)> {
    let mut items = Vec::new();
    let mut entered = Vec::new();
    for m in missing {
        let targets = pending.unresolved(vs::targets_using(consists, &m.group.blueprint));
        if targets.is_empty() {
            continue;
        }
        let Some((i, certainty)) = vc::best_replacement(cache, &m.group.blueprint, m.want, m.source, usage) else { continue };
        let new = cache.vehicle(i).blueprint.clone();
        entered.push((m.group.blueprint.clone(), new.clone(), certainty));
        items.push((targets, new, Origin::Suggested(certainty)));
    }
    pending.assign_batch(&items);
    entered
}

/// The distinct missing vehicle blueprints of scenario `folder` (loose or in an `.ap`), as
/// `vehicle_swap::missing_groups` gives them. The `Scenario.bin` is read directly (the kind of the vehicles is then
/// unknown); only if that fails it is converted with `serz64` in `work`.
pub fn scenario_missing_groups(route_dir: &Path, folder: &str, serz: &Path, work: &Path, index: &AssetIndex) -> Result<Vec<MissingGroup>> {
    let bytes = scc::read_scenario_bin(route_dir, folder)?;
    let consists = match crate::serz_read::consist_vehicle_refs(&bytes) {
        Ok(refs) => {
            let mut list: Vec<ScenarioConsist> = Vec::new();
            for (c, blueprint) in refs {
                if list.last().is_none_or(|l| l.index != c) {
                    list.push(ScenarioConsist { index: c, vehicles: Vec::new(), has_driver: false, is_player: false, driven: None, service: None });
                }
                let Some(l) = list.last_mut() else { continue };
                let pos = l.vehicles.len() + 1;
                l.vehicles.push(ScenarioVehicle { blueprint, number: String::new(), pos, flipped: false, kind: VehicleKind::Unknown });
            }
            list
        }
        Err(_) => scc::read_scenario_consists(route_dir, folder, serz, work)?,
    };
    Ok(vs::missing_groups(&consists, |b| !vs::is_installed(b, index)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vehicle_cache::{CachedVehicle, Reason, SwapHistory, VehicleClass};

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    fn t(consist: usize, pos: usize, old: &str) -> Target {
        Target { consist, pos, flipped: false, old: bp("P", "Q", old) }
    }

    #[test]
    fn deleting_keeps_what_was_inserted_behind_the_vehicle() {
        let mut p = PendingSwaps::default();
        let x = bp("P", "Q", "x.xml");
        p.edit(1, 1, &x, |e| {
            e.add.push(bp("N", "M", "w.xml"));
            e.flip = true;
        });
        assert_eq!(p.delete(&[(1, 1, x.clone())]), 1);
        let kept = p.edit_of(1, 1).expect("the insert stays");
        // turned like the vehicle it was to go behind, which now goes itself
        assert_eq!((kept.add.len(), kept.flip, kept.flip_new.contains(&0)), (1, false, true));
        // the inserted vehicle can still be changed, the deleted one itself cannot
        assert_eq!(p.edit(1, 1, &x, |e| {
            e.flip_new.remove(&0);
        }), 1);
        assert_eq!(p.edit(1, 1, &x, |e| e.flip = true), 0);
        // taking the deletion back keeps the insert
        assert_eq!(p.unassign(&[(1, 1)]), 1);
        assert!(!p.is_deleted(1, 1));
        assert_eq!(p.edit_of(1, 1).map(|e| e.add.len()), Some(1));
        // undo step by step: deleted again, not turned, then the state before the deletion
        assert!(p.undo_last() && p.is_deleted(1, 1));
        assert!(p.undo_last() && p.edit_of(1, 1).is_some_and(|e| e.flip_new.contains(&0)));
        assert!(p.undo_last() && !p.is_deleted(1, 1));
        assert_eq!(p.edit_of(1, 1).map(|e| e.flip), Some(true));
    }

    #[test]
    fn suggestions_leave_marked_vehicles_and_fill_the_others() {
        let mut p = PendingSwaps::default();
        p.delete(&[(1, 1, bp("P", "Q", "x.xml"))]);
        let open = p.unresolved(vec![t(1, 1, "x.xml"), t(1, 2, "x.xml")]);
        assert_eq!(open.iter().map(|t| t.pos).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn assign_undo_and_jobs() {
        let mut p = PendingSwaps::default();
        let (a, b) = (bp("N", "M", "a.xml"), bp("N", "M", "b.xml"));
        assert_eq!(p.assign(&[t(1, 1, "x.xml"), t(1, 2, "x.xml"), t(2, 1, "y.xml")], &a, Origin::Manual), 3);
        assert_eq!((p.vehicles(), p.consists()), (3, 2));
        // the same again changes nothing and is no undo step
        assert_eq!(p.assign(&[t(1, 1, "x.xml")], &a, Origin::Manual), 0);
        // a second choice for one vehicle; undo gives it its first choice back, not nothing
        assert_eq!(p.assign(&[t(1, 2, "x.xml")], &b, Origin::Manual), 1);
        assert_eq!(p.get(1, 2).map(|x| x.new.id.as_str()), Some("b.xml"));
        let jobs = p.jobs();
        assert_eq!(jobs.iter().map(|(ts, n)| (n.id.as_str(), ts.iter().map(|t| (t.consist, t.pos)).collect::<Vec<_>>())).collect::<Vec<_>>(), vec![("a.xml", vec![(1, 1), (2, 1)]), ("b.xml", vec![(1, 2)])]);
        let groups = p.groups();
        assert_eq!(groups.iter().map(|g| (g.old.id.as_str(), g.new.id.as_str(), g.targets.len())).collect::<Vec<_>>(), vec![("x.xml", "a.xml", 1), ("x.xml", "b.xml", 1), ("y.xml", "a.xml", 1)]);
        assert!(p.undo_last());
        assert_eq!(p.get(1, 2).map(|x| x.new.id.as_str()), Some("a.xml"), "previous assignment restored");
        // assigning a vehicle its own blueprint (any spelling) removes its assignment
        assert_eq!(p.assign(&[t(2, 1, "y.xml")], &bp("p", "q", "Y.XML"), Origin::Manual), 1);
        assert!(p.get(2, 1).is_none());
        assert!(p.undo_last());
        assert!(p.get(2, 1).is_some());
        // removing, and undoing the removal
        assert_eq!(p.unassign(&[(1, 1), (1, 1), (9, 9)]), 1);
        assert!(p.get(1, 1).is_none());
        assert!(p.undo_last());
        assert_eq!(p.get(1, 1).map(|x| x.origin), Some(Origin::Manual));
        // the very first step undone: empty again
        assert!(p.undo_last());
        assert!(p.is_empty());
        assert!(!p.undo_last());
        p.assign(&[t(1, 1, "x.xml")], &a, Origin::Rule);
        p.clear();
        assert!(p.is_empty() && !p.undo_last());
    }

    fn cache_with(list: &[(&str, VehicleClass)]) -> VehicleCache {
        let mut text = String::from("TS-VEHICLE-CACHE\t2\nS\tP\n");
        for (file, class) in list {
            let code = match class {
                VehicleClass::ElectricLoco => "E",
                VehicleClass::DieselLoco => "D",
                VehicleClass::FreightWagon => "G",
                _ => "?",
            };
            let kind = if *class == VehicleClass::FreightWagon { "W" } else { "E" };
            text.push_str(&format!("F\t{}\t0\t1\t1\t{kind}\t{code}\t\tname\n", file.replace('\\', "\\\\")));
        }
        VehicleCache::from_text(&text)
    }

    fn consist(index: usize, ids: &[&str]) -> ScenarioConsist {
        ScenarioConsist {
            index,
            has_driver: false,
            is_player: false, driven: None,
            service: None,
            vehicles: ids.iter().enumerate().map(|(i, id)| ScenarioVehicle { blueprint: bp("Gone", "Pack", id), number: String::new(), pos: i + 1, flipped: false, kind: VehicleKind::Engine }).collect(),
        }
    }

    #[test]
    fn auto_assign_enters_only_sure_suggestions_of_the_class() {
        let cache = cache_with(&[
            ("P\\Q\\RailVehicles\\Electric\\BR185\\br185.bin", VehicleClass::ElectricLoco),
            ("P\\Q\\RailVehicles\\Diesel\\BR218\\br218.bin", VehicleClass::DieselLoco),
            ("P\\Q\\RailVehicles\\Freight\\Fals\\fals.bin", VehicleClass::FreightWagon),
        ]);
        let consists = vec![consist(1, &["RailVehicles\\BR185\\a.xml", "RailVehicles\\X\\b.xml", "RailVehicles\\BR185\\a.xml"]), consist(2, &["RailVehicles\\Z\\c.xml"])];
        let groups = vs::missing_groups(&consists, |_| true);
        let want = |id: &str, want: Want, source: ClassSource| MissingWant { group: groups.iter().find(|g| g.blueprint.id == id).unwrap().clone(), want, source };
        let missing = vec![
            want("RailVehicles\\BR185\\a.xml", Want::Class(VehicleClass::ElectricLoco), ClassSource::Guessed),
            // only the kind is known: never entered
            want("RailVehicles\\X\\b.xml", Want::Kind(VehicleKind::Engine), ClassSource::KindOnly),
            // a class read from the blueprint, but nothing of that class cached
            want("RailVehicles\\Z\\c.xml", Want::Class(VehicleClass::SteamLoco), ClassSource::Blueprint),
        ];
        let mut p = PendingSwaps::default();
        let got = auto_assign(&mut p, &consists, &missing, &cache, &Usage::default());
        assert_eq!(got.iter().map(|(o, n, c)| (o.id.as_str(), n.id.as_str(), *c)).collect::<Vec<_>>(), vec![("RailVehicles\\BR185\\a.xml", "RailVehicles\\Electric\\BR185\\br185.xml", Certainty::Medium)]);
        assert_eq!(p.vehicles(), 2, "every vehicle of that blueprint");
        assert!(p.get(1, 2).is_none() && p.get(2, 1).is_none());
        assert_eq!(p.get(1, 1).map(|a| a.origin), Some(Origin::Suggested(Certainty::Medium)));
        // a second run leaves assigned blueprints alone; one undo takes the whole run back
        assert!(auto_assign(&mut p, &consists, &missing, &cache, &Usage::default()).is_empty());
        assert!(p.undo_last() && p.is_empty());
        // chosen before: the history makes it sure even when only the kind is known, as long as it fits
        let mut h = SwapHistory::default();
        h.record(&bp("Gone", "Pack", "RailVehicles\\X\\b.xml"), &bp("P", "Q", "RailVehicles\\Diesel\\BR218\\br218.xml"));
        let usage = Usage { recent: &[], history: Some(&h) };
        let got = auto_assign(&mut p, &consists, &missing[1..2], &cache, &usage);
        assert_eq!(got.iter().map(|(_, n, c)| (n.id.as_str(), *c)).collect::<Vec<_>>(), vec![("RailVehicles\\Diesel\\BR218\\br218.xml", Certainty::High)]);
    }

    #[test]
    fn explain_names_the_reasons_of_the_rank() {
        let cache = cache_with(&[("Gone\\Pack\\RailVehicles\\BR185\\br185_v2.bin", VehicleClass::ElectricLoco), ("Other\\Misc\\RailVehicles\\Wagons\\box.bin", VehicleClass::FreightWagon)]);
        let target = bp("Gone", "Pack", "RailVehicles\\BR185\\br185.xml");
        let v = cache.find(&bp("gone", "pack", "railvehicles/br185/BR185_v2.xml")).unwrap().clone();
        let mut h = SwapHistory::default();
        h.record(&target, &v.blueprint);
        h.record(&target, &v.blueprint);
        let recent = [v.blueprint.clone()];
        let usage = Usage { recent: &recent, history: Some(&h) };
        let (c, reasons) = vc::explain(&target, &v, Want::Class(VehicleClass::ElectricLoco), ClassSource::Guessed, &usage);
        assert_eq!(c, Certainty::High, "chosen before");
        assert_eq!(reasons, vec![Reason::SameClass(VehicleClass::ElectricLoco), Reason::ChosenBefore(2), Reason::SameProduct, Reason::SimilarName("br185".into(), "br185_v2".into()), Reason::RecentlyUsed]);
        let other: &CachedVehicle = cache.find(&bp("Other", "Misc", "RailVehicles\\Wagons\\box.xml")).unwrap();
        let (c, reasons) = vc::explain(&target, other, Want::Class(VehicleClass::ElectricLoco), ClassSource::Blueprint, &Usage::default());
        assert_eq!((c, reasons), (Certainty::Low, vec![]));
        assert_eq!(vc::explain(&target, &v, Want::Class(VehicleClass::ElectricLoco), ClassSource::Blueprint, &Usage::default()).0, Certainty::High);
        assert_eq!(vc::explain(&target, &v, Want::Kind(VehicleKind::Engine), ClassSource::KindOnly, &Usage::default()).0, Certainty::Low);
    }

    /// Bytes of a minimal `Scenario.bin` with the given consists (blueprint ids under provider `P`, product `Q`).
    fn scenario_bin(trains: &[&[&str]]) -> Vec<u8> {
        fn s(b: &mut Vec<u8>, t: &str) {
            b.extend([0xFF, 0xFF]);
            b.extend((t.chars().count() as u32).to_le_bytes());
            b.extend(t.as_bytes());
        }
        fn open(b: &mut Vec<u8>, name: &str) {
            b.extend([0xFF, b'P']);
            s(b, name);
            b.extend([0u8; 8]);
        }
        fn close(b: &mut Vec<u8>, name: &str) {
            b.extend([0xFF, b'p']);
            s(b, name);
        }
        const ABS: &str = "iBlueprintLibrary::cAbsoluteBlueprintID";
        let mut b = b"SERZ\0\0\x01\0".to_vec();
        open(&mut b, "cRecordSet");
        for t in trains {
            open(&mut b, "cConsist");
            open(&mut b, "RailVehicles");
            for id in t.iter() {
                open(&mut b, "cOwnedEntity");
                open(&mut b, ABS);
                for (k, v) in [("Provider", "P"), ("Product", "Q"), ("BlueprintID", id)] {
                    b.extend([0xFF, b'V']);
                    s(&mut b, k);
                    s(&mut b, "cDeltaString");
                    s(&mut b, v);
                }
                close(&mut b, ABS);
                close(&mut b, "cOwnedEntity");
            }
            close(&mut b, "RailVehicles");
            close(&mut b, "cConsist");
        }
        close(&mut b, "cRecordSet");
        b
    }

    #[test]
    fn missing_groups_of_a_scenario_file() {
        let root = std::env::temp_dir().join(format!("ts-swapplan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let assets = root.join("Assets");
        let rv = assets.join("P").join("Q").join("RailVehicles");
        std::fs::create_dir_all(&rv).unwrap();
        std::fs::write(rv.join("ok.bin"), b"SERZ\0\0\x01\0..cWagonBlueprint..").unwrap();
        let index = AssetIndex::scan(&assets).unwrap();
        let route = root.join("route");
        let dir = route.join("Scenarios").join("s");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Scenario.bin"), scenario_bin(&[&["RailVehicles\\gone.xml", "RailVehicles\\ok.xml", "railvehicles/GONE.xml"], &["RailVehicles\\other.xml"]])).unwrap();
        let groups = scenario_missing_groups(&route, "s", Path::new("C:/nope/serz64.exe"), &root.join("work"), &index).unwrap();
        assert_eq!(groups.iter().map(|g| (g.blueprint.id.as_str(), g.vehicles, g.consists.clone())).collect::<Vec<_>>(), vec![("RailVehicles\\gone.xml", 2, vec![1]), ("RailVehicles\\other.xml", 1, vec![2])]);
        assert_eq!(vs::missing_totals(&groups), (3, 2, 2));
        assert!(scenario_missing_groups(&route, "..", Path::new("x"), &root.join("work"), &index).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod delete_tests {
    use super::*;

    #[test]
    fn deletions_are_marks_with_undo() {
        let bp = BlueprintRef { provider: "p".into(), product: "q".into(), id: "a.xml".into() };
        let mut p = PendingSwaps::default();
        assert_eq!(p.delete(&[(1, 2, bp.clone()), (1, 5, bp.clone())]), 2);
        assert!(!p.is_empty() && p.is_marked(1, 2) && p.vehicles() == 2 && p.consists() == 1);
        assert_eq!(p.deletions().iter().map(|d| d.1).collect::<Vec<_>>(), vec![5, 2]);
        assert_eq!(p.unassign(&[(1, 2)]), 1);
        assert!(!p.is_deleted(1, 2));
        assert!(p.undo_last() && p.is_deleted(1, 2));
        assert!(p.undo_last() && p.is_empty());
    }
}

#[cfg(test)]
mod edit_tests {
    use super::*;

    #[test]
    fn edits_are_marks_with_undo() {
        let bp = |id: &str| BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() };
        let mut p = PendingSwaps::default();
        assert_eq!(p.edit(1, 1, &bp("a.xml"), |e| e.flip = true), 1);
        assert!(p.is_marked(1, 1) && !p.is_resolved(1, 1) && !p.is_empty() && p.vehicles() == 1);
        // flipping back leaves nothing
        assert_eq!(p.edit(1, 1, &bp("a.xml"), |e| e.flip = !e.flip), 1);
        assert!(p.is_empty());
        assert!(p.undo_last() && p.is_marked(1, 1));
        // the driven loco is one per consist
        p.edit(1, 2, &bp("a.xml"), |e| e.drive = true);
        p.edit(1, 3, &bp("a.xml"), |e| e.drive = true);
        assert!(p.edit_of(1, 2).is_none() && p.edit_of(1, 3).is_some_and(|e| e.drive));
        assert!(p.undo_last() && p.edit_of(1, 2).is_some_and(|e| e.drive) && p.edit_of(1, 3).is_none());
        // a deletion drops the edits, undo brings them back; a deleted vehicle takes no edit
        p.delete(&[(1, 1, bp("a.xml"))]);
        assert!(p.edit_of(1, 1).is_none() && p.edit(1, 1, &bp("a.xml"), |e| e.copies += 1) == 0);
        assert!(p.undo_last() && p.edit_of(1, 1).is_some_and(|e| e.flip));
        // the write expects the new blueprint of a swapped vehicle
        p.assign(&[Target { consist: 1, pos: 1, flipped: false, old: bp("a.xml") }], &bp("b.xml"), Origin::Manual);
        assert_eq!(p.edit_list()[0].2.old.id, "b.xml");
        p.clear();
        assert!(p.is_empty());
    }
}
