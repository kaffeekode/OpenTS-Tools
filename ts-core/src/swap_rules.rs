//! Saved swap rules ("old vehicle → new vehicle") and applying them to one or several scenarios the user picked.
//!
//! Rules are grouped into named presets and kept in one text file (UTF-8):
//!
//! ```text
//! # comment
//! [Preset name]
//! Provider\Product\RailVehicles\old.xml => Provider\Product\RailVehicles\new.xml
//! ```
//!
//! Applying works on an explicit list of scenario folders only. A preview reads each scenario (loose or inside an
//! `.ap`) and counts the vehicles each rule would swap; writing goes through `vehicle_swap::swap_in` scenario by
//! scenario, each with its own `.bak`. Scenarios that exist only inside an `.ap` are not written.

use std::collections::BTreeSet;
use std::path::Path;

use crate::assets::normalize;
use crate::error::Result;
use crate::route::BlueprintRef;
use crate::scenario_consists::{self as scc, ScenarioConsist, VehicleKind};
use crate::set_replace::{self, AffectedOrders};
use crate::swap_plan::{Origin, PendingSwaps};
use crate::vehicle_swap::{self as vs, NewVehicle, SwapOutcome, Target};

/// One rule: every vehicle using `old` becomes `new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub old: BlueprintRef,
    pub new: BlueprintRef,
}

/// A named list of rules.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Preset {
    pub name: String,
    pub rules: Vec<Rule>,
}

/// `Provider\Product\id` (or with `/`) to a blueprint; `None` unless all three parts are there.
pub fn parse_path(t: &str) -> Option<BlueprintRef> {
    let t = t.trim().replace('/', "\\");
    let mut it = t.splitn(3, '\\');
    let (p, q, id) = (it.next()?.trim(), it.next()?.trim(), it.next()?.trim());
    (!p.is_empty() && !q.is_empty() && !id.is_empty()).then(|| BlueprintRef { provider: p.into(), product: q.into(), id: id.into() })
}

/// Reads the preset file text. Lines that are neither a header, a rule nor a comment are reported as
/// `(line number, line)` and skipped; rules before the first header go into a preset named "".
pub fn parse_presets(text: &str) -> (Vec<Preset>, Vec<(usize, String)>) {
    let mut out: Vec<Preset> = Vec::new();
    let mut bad = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let l = line.trim().trim_start_matches('\u{feff}');
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(name) = l.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            out.push(Preset { name: name.trim().to_string(), rules: Vec::new() });
            continue;
        }
        let rule = l.split_once("=>").and_then(|(a, b)| Some(Rule { old: parse_path(a)?, new: parse_path(b)? }));
        match rule {
            Some(r) => {
                if out.is_empty() {
                    out.push(Preset::default());
                }
                out.last_mut().expect("pushed above").rules.push(r);
            }
            None => bad.push((n + 1, line.to_string())),
        }
    }
    (out, bad)
}

/// The preset file text for `presets` (readable by [`parse_presets`]).
pub fn format_presets(presets: &[Preset]) -> String {
    let mut s = String::from("# Fahrzeugtausch-Regeln: [Name], darunter je Zeile  alt => neu  (Provider\\Product\\BlueprintID)\n");
    for p in presets {
        s.push_str(&format!("\n[{}]\n", p.name.replace(['[', ']', '\n'], "")));
        for r in &p.rules {
            s.push_str(&format!("{} => {}\n", r.old.path(), r.new.path()));
        }
    }
    s
}

/// Reads the preset file; a missing file is an empty list.
pub fn load_presets(path: &Path) -> Result<(Vec<Preset>, Vec<(usize, String)>)> {
    match std::fs::read(path) {
        Ok(b) => Ok(parse_presets(&String::from_utf8_lossy(&b))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), Vec::new())),
        Err(e) => Err(e.into()),
    }
}

/// Writes the preset file (through a temporary file next to it and a rename, so it is never half written).
pub fn save_presets(path: &Path, presets: &[Preset]) -> Result<()> {
    crate::editor::write_atomic(path, format_presets(presets).as_bytes())
}

/// One change of the preset file: reads it again (so changes made meanwhile, e.g. by another window, are kept),
/// applies `change` and writes it back. Returns the presets as written and what `change` returned. A file with lines
/// that are not understood is not written (they would be lost).
pub fn modify_presets<R>(path: &Path, change: impl FnOnce(&mut Vec<Preset>) -> R) -> Result<(Vec<Preset>, R)> {
    let (mut presets, bad) = load_presets(path)?;
    if let Some((n, _)) = bad.first() {
        return Err(crate::error::Error::Io(std::io::Error::other(format!("Regeldatei hat {} unverständliche Zeilen (z. B. Zeile {n}) – nicht geändert", bad.len()))));
    }
    let r = change(&mut presets);
    save_presets(path, &presets)?;
    Ok((presets, r))
}

/// Adds `rule` to `preset`; a rule for the same old vehicle (any case) is replaced. Returns true when it replaced one.
pub fn upsert_rule(preset: &mut Preset, rule: Rule) -> bool {
    let key = normalize(&rule.old.path());
    match preset.rules.iter_mut().find(|r| normalize(&r.old.path()) == key) {
        Some(r) => {
            *r = rule;
            true
        }
        None => {
            preset.rules.push(rule);
            false
        }
    }
}

/// The vehicles each rule swaps in a scenario: per rule (same order) its targets. A vehicle is taken by the first rule
/// that names its blueprint; rules are applied to the scenario as it was (no chains: a → b, b → c turns a into b).
pub fn rule_targets(consists: &[ScenarioConsist], rules: &[Rule]) -> Vec<Vec<Target>> {
    let mut taken: BTreeSet<(usize, usize)> = BTreeSet::new();
    rules
        .iter()
        .map(|r| {
            vs::targets_using(consists, &r.old)
                .into_iter()
                .filter(|t| normalize(&r.old.path()) != normalize(&r.new.path()) && taken.insert((t.consist, t.pos)))
                .collect()
        })
        .collect()
}

/// Preview of the rules for one scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewRow {
    pub folder: String,
    /// `Scenario.bin` lies loose in the folder (only then it can be written).
    pub loose: bool,
    /// Vehicles per rule (same order as the rules).
    pub per_rule: Vec<usize>,
    /// Distinct consists touched.
    pub consists: usize,
    /// Why the scenario could not be read.
    pub error: Option<String>,
    /// Driver instructions the swaps would break, with the trains of the scenario to name them.
    pub orders: Option<(AffectedOrders, Vec<ScenarioConsist>)>,
}

impl PreviewRow {
    pub fn vehicles(&self) -> usize {
        self.per_rule.iter().sum()
    }
}

/// The driver instructions the rules would break in the scenario text `xml` (see [`set_replace::broken_orders`]).
/// `kinds` = what the new vehicle of each rule is (same order).
pub fn broken_orders(xml: &str, rules: &[Rule], kinds: &[VehicleKind]) -> Option<AffectedOrders> {
    let consists = scc::parse_scenario_consists(xml);
    let mut marks = PendingSwaps::default();
    for ((targets, r), kind) in rule_targets(&consists, rules).into_iter().zip(rules).zip(kinds) {
        marks.know(&r.new, *kind);
        marks.assign(&targets, &r.new, Origin::Manual);
    }
    set_replace::broken_orders(&marks, xml)
}

/// Counts what `rules` would swap in each of the scenario `folders` (read only; loose or inside an `.ap`) and which
/// driver instructions that breaks; `kinds` = what the new vehicle of each rule is (same order).
pub fn preview(route_dir: &Path, folders: &[String], serz: &Path, work: &Path, rules: &[Rule], kinds: &[VehicleKind]) -> Vec<PreviewRow> {
    folders
        .iter()
        .map(|f| {
            let loose = route_dir.join("Scenarios").join(f).join("Scenario.bin").is_file();
            match scc::read_scenario_xml(route_dir, f, serz, &work.join(f)) {
                Ok(xml) => {
                    let consists = scc::parse_scenario_consists(&xml);
                    let t = rule_targets(&consists, rules);
                    let all: Vec<Target> = t.iter().flatten().cloned().collect();
                    let orders = broken_orders(&xml, rules, kinds);
                    PreviewRow { folder: f.clone(), loose, per_rule: t.iter().map(Vec::len).collect(), consists: vs::consist_count(&all), error: None, orders: orders.map(|o| (o, consists)) }
                }
                Err(e) => PreviewRow { folder: f.clone(), loose, per_rule: vec![0; rules.len()], consists: 0, error: Some(e.to_string()), orders: None },
            }
        })
        .collect()
}

/// Applies the rules (each with its read new vehicle) to the loose `Scenario.bin` of `folder` in one write, like
/// `vehicle_swap::swap_vehicles_in` (backups, checks, one change for both files). The targets are taken from the file
/// as it is at the time of writing. Nothing to swap leaves the files untouched.
pub fn apply_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path, rules: &[(Rule, NewVehicle)], keep_flip: bool) -> SwapOutcome {
    vs::swap_in(route_dir, folder, serz, work, keep_flip, |xml| {
        let consists = scc::parse_scenario_consists(xml);
        let plain: Vec<Rule> = rules.iter().map(|(r, _)| r.clone()).collect();
        rule_targets(&consists, &plain).into_iter().zip(rules).map(|(t, (_, nv))| (t, nv.clone())).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario_consists::ScenarioVehicle;

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    #[test]
    fn preset_file_round_trip() {
        let text = "\u{feff}# x\n[Class 66]\nDTG/Pack/RV/a.xml => DTG\\Pack\\RV\\b.xml\n  broken line\n[Wagen]\nP\\Q\\RV\\w.xml=>N\\M\\RV\\v.xml\n";
        let (p, bad) = parse_presets(text);
        assert_eq!(bad, vec![(4, "  broken line".to_string())]);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].name, "Class 66");
        assert_eq!(p[0].rules, vec![Rule { old: bp("DTG", "Pack", "RV\\a.xml"), new: bp("DTG", "Pack", "RV\\b.xml") }]);
        assert_eq!(p[1].rules[0].new, bp("N", "M", "RV\\v.xml"));
        let again = parse_presets(&format_presets(&p));
        assert_eq!(again, (p, Vec::new()));
        assert_eq!(parse_presets("A\\B\\c.xml => D\\E\\f.xml").0[0].name, "", "rules before a header");
    }

    #[test]
    fn changes_reload_the_file_and_write_it_whole() {
        let dir = std::env::temp_dir().join(format!("ts-swaprules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("rules.txt");
        let rule = |o: &str| Rule { old: bp("P", "Q", o), new: bp("N", "M", "n.xml") };
        // window A adds to preset X
        modify_presets(&f, |p| p.push(Preset { name: "X".into(), rules: vec![rule("a.xml")] })).unwrap();
        // meanwhile another writer added preset Y: a later change of A keeps it
        let (mut other, _) = load_presets(&f).unwrap();
        other.push(Preset { name: "Y".into(), rules: vec![rule("b.xml")] });
        save_presets(&f, &other).unwrap();
        let (now, found) = modify_presets(&f, |p| p.iter_mut().find(|x| x.name == "X").map(|x| upsert_rule(x, rule("c.xml")))).unwrap();
        assert_eq!(found, Some(false));
        assert_eq!(now.iter().map(|p| (p.name.as_str(), p.rules.len())).collect::<Vec<_>>(), vec![("X", 2), ("Y", 1)]);
        assert_eq!(load_presets(&f).unwrap().0, now);
        assert!(std::fs::read_dir(&dir).unwrap().count() == 1, "no temporary file left");
        // a file with lines not understood is not overwritten
        std::fs::write(&f, "[X]\ngarbage\n").unwrap();
        assert!(modify_presets(&f, |p| p.clear()).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "[X]\ngarbage\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_replaces_the_rule_for_the_same_old_vehicle() {
        let mut p = Preset::default();
        assert!(!upsert_rule(&mut p, Rule { old: bp("P", "Q", "a.xml"), new: bp("N", "M", "b.xml") }));
        assert!(upsert_rule(&mut p, Rule { old: bp("p", "q", "A.XML"), new: bp("N", "M", "c.xml") }));
        assert_eq!(p.rules.len(), 1);
        assert_eq!(p.rules[0].new.id, "c.xml");
    }

    fn consist(index: usize, ids: &[&str]) -> ScenarioConsist {
        ScenarioConsist {
            index,
            has_driver: false,
            is_player: false, driven: None,
            service: None,
            vehicles: ids.iter().enumerate().map(|(i, id)| ScenarioVehicle { blueprint: bp("P", "Q", id), number: String::new(), pos: i + 1, flipped: false, kind: VehicleKind::Wagon }).collect(),
        }
    }

    #[test]
    fn each_vehicle_is_taken_by_the_first_rule_only() {
        let list = vec![consist(1, &["a.xml", "b.xml", "a.xml"]), consist(2, &["b.xml"])];
        let rules = vec![
            Rule { old: bp("P", "Q", "a.xml"), new: bp("P", "Q", "b.xml") },
            Rule { old: bp("p", "q", "B.xml"), new: bp("N", "M", "c.xml") },
            Rule { old: bp("P", "Q", "a.xml"), new: bp("X", "Y", "z.xml") },
            Rule { old: bp("P", "Q", "b.xml"), new: bp("P", "Q", "b.xml") },
        ];
        let t = rule_targets(&list, &rules);
        let pos = |v: &Vec<Target>| v.iter().map(|t| (t.consist, t.pos)).collect::<Vec<_>>();
        assert_eq!(pos(&t[0]), vec![(1, 1), (1, 3)]);
        assert_eq!(pos(&t[1]), vec![(1, 2), (2, 1)], "the original b's, not the a's just turned into b");
        assert!(t[2].is_empty() && t[3].is_empty(), "taken already / swap to itself");
    }
}
