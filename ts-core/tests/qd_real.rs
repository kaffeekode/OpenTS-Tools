//! QD build/add-routes round trip through the real serz64.exe (skipped without RailWorks).
//! Not compared with reference files recorded from a real run: only "serz accepts it and it reads back".
use std::path::PathBuf;
use ts_core::consists::{parse_consist, ConsistKind, Vehicle};
use ts_core::qd::*;
use ts_core::route::BlueprintRef;

fn rw() -> Option<PathBuf> {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return None };
    rw.join("serz64.exe").is_file().then_some(rw)
}

#[test]
fn builds_binary_consist_and_fragment_and_adds_routes() {
    let Some(rw) = rw() else { return eprintln!("skipped") };
    let serz = rw.join("serz64.exe");
    let tmp = std::env::temp_dir().join("ts-tools-qd-real");
    let _ = std::fs::remove_dir_all(&tmp);
    let (pre, work) = (tmp.join("PreLoad"), tmp.join("work"));
    let v = |id: &str| Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }, flipped: false };
    let spec = QdSpec {
        file_name: "My_QD".into(),
        loco_name: "Loco \u{c4}".into(),
        display_name: "Zug".into(),
        engine_type: "Diesel".into(),
        vehicles: vec![v("L\\l.xml"), v("W\\w.xml")],
        ..Default::default()
    };
    let bin = build_consist_file(&pre, &serz, &work, &spec).unwrap();
    assert!(build_consist_file(&pre, &serz, &work, &spec).is_err(), "name must be unique");
    let xml = read_qd(&bin, &serz, &work).unwrap();
    let c = parse_consist(&xml).unwrap();
    assert_eq!((c.name.as_str(), c.vehicles.len()), ("Zug", 2));
    assert_eq!(c.loco_name, "Loco \u{c4}");
    assert!(check_qd(&xml).is_empty());

    let frag = build_fragment_file(&pre, &serz, &work, "Test Fragment", &spec.vehicles).unwrap();
    assert!(build_fragment_file(&pre, &serz, &work, "NoWord", &spec.vehicles).is_err());
    let f = parse_consist(&read_qd(&frag, &serz, &work).unwrap()).unwrap();
    assert_eq!((f.kind, f.vehicles.len()), (ConsistKind::Fragment, 2));

    // Add a real route of the install (first folder with a RouteProperties.xml) as valid route.
    let routes = rw.join("Content").join("Routes");
    let mut folders: Vec<String> = std::fs::read_dir(&routes)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("RouteProperties.xml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    folders.sort();
    if let Some(folder) = folders.into_iter().next() {
        let guid = route_guid(&std::fs::read_to_string(routes.join(&folder).join("RouteProperties.xml")).unwrap()).unwrap();
        let res = add_routes_to_files(&routes, &[folder.clone()], &[bin.clone(), frag.clone()], &serz, &work).unwrap();
        assert_eq!(res[0].added, 1);
        assert!(res[1].error.is_some());
        let xml = read_qd(&bin, &serz, &work).unwrap();
        assert_eq!(valid_routes(&xml), vec![guid]);
        let again = add_routes_to_files(&routes, &[folder], &[bin], &serz, &work).unwrap();
        assert_eq!(again[0].added, 0);
    }
}

/// A discovered real consist (and a multi-route one, when the install has it) survives a serz round trip
/// plus an edit and a route addition; checked only against properties of the file itself.
#[test]
fn discovered_files_round_trip_edit_and_add_route() {
    let Some(rw) = rw() else { return eprintln!("skipped") };
    let serz = rw.join("serz64.exe");
    let samples = ts_core::testenv::qd_samples();
    let Some(base) = samples.consist.as_deref() else { return eprintln!("skipped: no QD consist found") };
    let tmp = std::env::temp_dir().join("ts-tools-qd-real-discovered");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    for (i, xml) in [Some(base), samples.multi_route.as_deref(), samples.fragment.as_deref()].into_iter().flatten().enumerate() {
        let bin = tmp.join(format!("d{i}.bin"));
        let work = tmp.join("work");
        save_document_for_test(&bin, xml, &serz, &work);
        let back = read_qd(&bin, &serz, &work).unwrap();
        let (a, b) = (parse_consist(xml).unwrap(), parse_consist(&back).unwrap());
        assert_eq!((a.kind, a.vehicles.len(), &a.name), (b.kind, b.vehicles.len(), &b.name));
        assert_eq!(valid_routes(xml), valid_routes(&back));
        if a.kind == ConsistKind::Consist {
            let e = QdEdit { display_name: Some("Edited Name".into()), ..Default::default() };
            save_qd_edit(&bin, &serz, &work, &e).unwrap();
            let edited = parse_consist(&read_qd(&bin, &serz, &work).unwrap()).unwrap();
            assert_eq!((edited.name.as_str(), edited.vehicles.len()), ("Edited Name", a.vehicles.len()));
        }
    }
}

fn save_document_for_test(bin: &std::path::Path, xml: &str, serz: &std::path::Path, work: &std::path::Path) {
    ts_core::editor::save_document(bin, xml, serz, work).unwrap();
}

#[test]
fn reports_discovery() {
    if rw().is_none() {
        return;
    }
    let s = ts_core::testenv::qd_samples();
    eprintln!("qd discovery: consist={} fragment={} multi={}", s.consist.is_some(), s.fragment.is_some(), s.multi_route.is_some());
}
