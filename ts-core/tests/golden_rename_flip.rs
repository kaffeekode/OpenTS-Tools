//! Compares rename/flip with the reference output (files in $TS_TEST_DATA/gold3; skipped if absent).
fn norm(s: &str) -> String {
    // drop d:alt_encoding / d:precision attributes and whitespace, like gold3\diff.py
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(" d:") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let attr_end = tail.find('"').and_then(|q| tail[q + 1..].find('"').map(|e| q + 1 + e + 1)).unwrap_or(tail.len());
        let name = &tail[..tail.find('=').unwrap_or(0)];
        if name == "d:alt_encoding" || name == "d:precision" { rest = &tail[attr_end..]; } else { out.push(' '); rest = tail; }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join("")
}
fn read(n: &str) -> Option<String> { ts_core::testenv::data_text(&format!("gold3/{n}")) }

#[test]
fn rename_matches_the_reference() {
    let (Some(b), Some(a)) = (read("base_rename.xml"), read("after_rename.xml")) else { return };
    let out = ts_core::scenario_consists::rename_consist(&b, 3, "ZZ_Test").expect("consist 3");
    assert_eq!(norm(&out), norm(&a));
}

#[test]
fn flip_matches_the_reference() {
    let (Some(b), Some(a)) = (read("base_flip.xml"), read("after_flip.xml")) else { return };
    let out = ts_core::scenario_consists::flip_vehicle(&b, 1, 1).expect("vehicle");
    assert_eq!(norm(&out), norm(&a));
}

#[test]
fn swap_single_matches_the_reference() {
    let (Some(b), Some(a)) = (read("base_swap1.xml"), read("after_swap1.xml")) else { return };
    let new = ts_core::route::BlueprintRef { provider: "DTS_NL".into(), product: "RailVehicles".into(), id: r"Vollert KR50EX\Engine\KR50EX.xml".into() };
    let out = ts_core::scenario_consists::swap_single(&b, 2, 1, &new, Some("DTS_NL - KR 50 EX Shunter"), Some(40.0)).expect("vehicle");
    assert_eq!(norm(&out), norm(&a));
}

#[test]
fn trigger_distance_matches_the_reference() {
    let (Some(b), Some(a)) = (read("base_trig4.xml"), read("after_trig4.xml")) else { return };
    let out = ts_core::scenario_consists::set_trigger_distance(&b, 2, 100.0).expect("consist");
    assert_eq!(norm(&out), norm(&a));
}

#[test]
fn service_class_matches_the_reference() {
    for (b, a, c) in [("base_svcclass.xml", "after_svcclass.xml", 2), ("base_svcclass4.xml", "after_svcclass4.xml", 4)] {
        let (Some(b), Some(a)) = (read(b), read(a)) else { return };
        let out = ts_core::scenario_consists::reset_service_class(&b, c).expect("consist");
        assert_eq!(norm(&out), norm(&a));
    }
}

#[test]
fn duplicate_matches_the_reference() {
    let (Some(b), Some(a)) = (read("base_dup.xml"), read("after_dup.xml")) else { return };
    let out = ts_core::scenario_consists::duplicate_vehicle(&b, 1, 3).expect("vehicle");
    assert_eq!(norm(&out), norm(&a));
}

#[test]
fn start_time_and_change_number_match_the_reference() {
    if let (Some(b), Some(a)) = (read("base_st1b.xml"), read("after_st1b.xml")) {
        let out = ts_core::scenario_consists::set_consist_start_time(&b, 4, "0615").expect("consist 4");
        assert_eq!(norm(&out), norm(&a));
    }
    if let (Some(b), Some(a)) = (read("base_st3.xml"), read("after_st3.xml")) {
        let out = ts_core::scenario_consists::change_unique_numbers(&b, 2, &[1], "AB123", || 0).expect("vehicle");
        assert_eq!(norm(&out), norm(&a));
    }
}
