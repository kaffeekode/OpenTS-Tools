//! Usage: cargo run --release -p ts-core --example content_check -- <RailWorks root> <route folder>
use std::path::PathBuf;
use std::time::Instant;
use ts_core::{content::check_content_in, AssetIndex};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(args.get(1).expect("RailWorks root"));
    let route = args.get(2).expect("route folder");
    let work = std::env::temp_dir().join("ts-content-check");

    let t = Instant::now();
    let index = AssetIndex::scan(&root.join("Assets")).unwrap();
    println!("index: {} entries in {:?}", index.len(), t.elapsed());

    let t = Instant::now();
    let no_scen = std::env::args().any(|a| a == "--noscen");
    let dirs: &[&str] = if no_scen { &["Networks", "Scenery"] } else { &["Networks", "Scenery", "Scenarios"] };
    let report = check_content_in(
        &root.join("Content").join("Routes").join(route),
        &root.join("serz64.exe"),
        &index,
        &work,
        &std::env::temp_dir().join("ts-serz-cache"),
        dirs,
    )
    .unwrap();
    println!(
        "content: {} compiled -> {} xml in {:?}; {} refs, {} missing, {} ambiguous",
        report.compiled_files, report.xml_files, t.elapsed(),
        report.references.len(), report.missing.len(), report.ambiguous.len()
    );
    println!(
        "route (Strecke/Scenery): {} missing | scenarios (Aufgaben): {} missing in {} scenarios",
        report.route_missing.len(),
        report.scenario_missing_count(),
        report.scenarios.len()
    );
    if std::env::args().any(|a| a == "--scen") {
        for s in &report.scenarios {
            println!("  SCENARIO {} [{}]: {} missing", s.name, s.folder, s.missing.len());
        }
    }
    for m in report.route_missing.iter().take(if std::env::args().any(|a| a == "--all") { usize::MAX } else { 50 }) {
        println!("  MISSING {m}");
    }
    if std::env::args().any(|a| a == "--places") {
        let assets = std::path::Path::new(&std::env::args().nth(1).unwrap()).join("Assets");
        for line in ts_core::content::line_report(&assets, &report.missing_places) {
            println!("{line}");
        }
    }
    if std::env::args().any(|a| a == "--locstats") {
        use ts_core::assets::Location;
        let (mut loose, mut archived, mut none) = (0usize, 0usize, 0usize);
        let mut archived_examples = Vec::new();
        for b in &report.blueprints {
            let path = b.path();
            let compiled = if let Some(s) = path.strip_suffix(".xml") {
                format!("{s}.bin")
            } else {
                path.clone()
            };
            match index.locate(&compiled).or_else(|| index.locate(&path)) {
                Some(Location::Loose(_)) => loose += 1,
                Some(Location::Archive { ap, .. }) => {
                    archived += 1;
                    if archived_examples.len() < 5 || std::env::args().any(|a| a == "--locall") {
                        archived_examples.push(format!("{path}  in  {}", ap.display()));
                    }
                }
                None => none += 1,
            }
        }
        println!("locations of {} blueprints: loose {loose}, only in .ap {archived}, not found {none}", report.blueprints.len());
        for e in archived_examples {
            println!("  AP {e}");
        }
    }

    if std::env::args().any(|a| a == "--extras") {
        let t = Instant::now();
        let extra = ts_core::extra::check_extras(
            &report.blueprints,
            &index,
            &root.join("serz64.exe"),
            &std::env::temp_dir().join("ts-extra-work"),
            &std::env::temp_dir().join("ts-serz-cache"),
        )
        .unwrap();
        println!(
            "extras in {:?}: geometry {} used / {} missing, audio {} / {}, textures {} / {}, unreadable {}",
            t.elapsed(),
            extra.geometry.used.len(), extra.geometry.missing.len(),
            extra.audio.used.len(), extra.audio.missing.len(),
            extra.textures.used.len(), extra.textures.missing.len(),
            extra.unreadable.len()
        );
        for (label, list) in [
            ("GEOMETRY", &extra.geometry.missing),
            ("AUDIO", &extra.audio.missing),
            ("TEXTURE", &extra.textures.missing),
            ("UNREADABLE", &extra.unreadable),
        ] {
            for m in list.iter().take(15) {
                println!("  {label} {m}");
            }
        }
    }
}

