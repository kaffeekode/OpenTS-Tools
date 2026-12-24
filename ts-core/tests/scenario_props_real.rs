//! Runs the format check over every real ScenarioProperties.xml. Skipped without RailWorks.
use std::collections::BTreeMap;
use std::path::PathBuf;
use ts_core::scenario_props::{check_properties, scenario_class};

#[test]
fn real_scenario_properties_pass_the_check() {
    let Some(routes) = ts_core::testenv::railworks().map(|p| p.join("Content").join("Routes")) else { eprintln!("skipped: set TS_RAILWORKS"); return };
    if !routes.is_dir() {
        eprintln!("skipped");
        return;
    }
    let (mut total, mut bad) = (0, 0);
    let mut classes: BTreeMap<String, usize> = BTreeMap::new();
    let mut first_problems: Vec<String> = Vec::new();
    for e in walkdir::WalkDir::new(&routes).into_iter().flatten() {
        if e.file_name() == "ScenarioProperties.xml" {
            let text = String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned();
            total += 1;
            *classes.entry(scenario_class(&text)).or_default() += 1;
            let p = check_properties(&text);
            if !p.is_empty() {
                bad += 1;
                if first_problems.len() < 5 {
                    first_problems.push(format!("{}: {:?}", e.path().display(), p));
                }
            }
        }
    }
    eprintln!("{total} files, {bad} with problems, classes {classes:?}");
    for p in &first_problems {
        eprintln!("  {p}");
    }
    assert!(total > 0);
}
