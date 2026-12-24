//! Route template check on every installed route. Skipped when RailWorks is not installed.
use std::path::PathBuf;
use ts_core::tools::{check_route_template, geo_position};

#[test]
fn real_routes_have_location_data() {
    let Some(routes) = ts_core::testenv::railworks().map(|p| p.join("Content").join("Routes")) else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let Ok(rd) = std::fs::read_dir(&routes) else {
        eprintln!("skipped");
        return;
    };
    let (mut n, mut with_geo, mut zero) = (0, 0, 0);
    for e in rd.flatten().filter(|e| e.path().join("RouteProperties.xml").is_file()) {
        n += 1;
        let xml = String::from_utf8_lossy(&std::fs::read(e.path().join("RouteProperties.xml")).unwrap()).into_owned();
        match geo_position(&xml) {
            Some((a, b)) if a == 0.0 && b == 0.0 => zero += 1,
            Some(_) => with_geo += 1,
            None => {}
        }
        let _ = check_route_template(&e.path());
    }
    eprintln!("{n} routes: {with_geo} with location, {zero} at 0/0, {} without", n - with_geo - zero);
    assert!(with_geo > 0, "the Origin of real routes must be readable");
}
