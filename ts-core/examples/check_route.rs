//! Usage: cargo run -p ts-core --example check_route -- <RailWorks root> <route folder name | *>
use std::path::PathBuf;
use std::time::Instant;
use ts_core::{check_route, AssetIndex};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(args.get(1).expect("RailWorks root"));
    let route = args.get(2).expect("route folder name or *");

    let t = Instant::now();
    let index = AssetIndex::scan(&root.join("Assets"))?;
    println!("indexed {} files, {} archives in {:?}", index.len(), index.archive_count(), t.elapsed());

    let routes_dir = root.join("Content").join("Routes");
    let folders: Vec<String> = if route == "*" {
        let mut v: Vec<String> = std::fs::read_dir(&routes_dir)?
            .flatten()
            .filter(|e| e.path().join("RouteProperties.xml").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    } else {
        vec![route.clone()]
    };

    for name in folders {
        let route_file = routes_dir.join(&name).join("RouteProperties.xml");
        match check_route(&route_file, &index) {
            Ok(report) => {
                println!("== {name}: {} refs, {} missing, {} ambiguous", report.references.len(), report.missing.len(), report.ambiguous.len());
                for m in &report.missing {
                    println!("   MISSING {m}");
                }
                for (r, matches) in report.ambiguous.iter().take(5) {
                    println!("   AMBIG {r} -> {} matches, e.g. {}", matches.len(), matches[0]);
                }
            }
            Err(e) => println!("== {name}: ERROR {e}"),
        }
    }
    Ok(())
}
