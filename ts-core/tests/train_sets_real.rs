//! Expands fragment entries of real PreLoad consists (read only). Skipped when RailWorks is not installed.
use std::collections::HashMap;

use ts_core::consists::{check_consists_in, find_preload_folders};
use ts_core::train_sets::{expand_fragments, is_fragment, read_fragment};
use ts_core::AssetIndex;

#[test]
fn expands_the_fragments_of_real_consists() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    if !serz.is_file() {
        eprintln!("skipped: no serz64.exe");
        return;
    }
    let index = AssetIndex::scan(&rw.join("Assets")).unwrap();
    let cache = std::env::temp_dir().join("ts-tools-cache");
    let (mut with, mut ok) = (0, 0);
    // per unresolved fragment whether it is installed at all
    let mut bad: HashMap<String, bool> = HashMap::new();
    for folder in find_preload_folders(&rw.join("Assets")) {
        let Ok(list) = check_consists_in(&folder, &serz, &index, &cache) else { continue };
        for c in list.iter().filter(|c| c.consist.vehicles.iter().any(|v| is_fragment(&v.blueprint))) {
            with += 1;
            match expand_fragments(&c.consist.vehicles, &|b| read_fragment(&index, b)) {
                Ok(v) => {
                    assert!(v.iter().all(|x| !is_fragment(&x.blueprint)));
                    ok += 1;
                }
                Err(b) => {
                    let installed = ts_core::vehicle_swap::is_installed(&b, &index);
                    bad.insert(b.path(), installed);
                }
            }
        }
        if with >= 400 {
            break;
        }
    }
    let installed: Vec<&String> = bad.iter().filter(|(_, i)| **i).map(|(p, _)| p).collect();
    eprintln!("consists with fragments: {with}, expanded: {ok}; unresolved fragments: {}, of them installed: {}", bad.len(), installed.len());
    for p in installed.iter().take(10) {
        eprintln!("  installed but unreadable: {p}");
    }
}
