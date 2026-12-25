//! The installed consists of a real RailWorks (read only). Skipped when it is not installed.
use std::time::Instant;

use ts_core::consists::{check_consists_in, find_preload_folders, parse_consist};
use ts_core::installed_sets::{build, refresh, ConsistCache, Progress};
use ts_core::AssetIndex;

#[test]
fn lists_the_installed_consists_and_reads_nothing_twice() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let (assets, serz) = (rw.join("Assets"), rw.join("serz64.exe"));
    let index = AssetIndex::scan(&assets).unwrap();
    let work = std::env::temp_dir().join("ts-tools-cache");
    let file = std::env::temp_dir().join(format!("ts_installed_sets_real_{}.json", std::process::id()));

    let t = Instant::now();
    let (cache, first) = refresh(&assets, &index, &[], &serz, &work, &ConsistCache::default(), &Progress::default());
    eprintln!("cold: {:.1?} {first:?}", t.elapsed());
    cache.save(&file).unwrap();
    let t = Instant::now();
    let loaded = ConsistCache::load(&file);
    eprintln!("cache file: {} KB, loaded in {:.0?}", std::fs::metadata(&file).unwrap().len() / 1024, t.elapsed());
    assert!(loaded == cache);
    let _ = std::fs::remove_file(&file);
    let t = Instant::now();
    let (again, second) = refresh(&assets, &index, &[], &serz, &work, &loaded, &Progress::default());
    eprintln!("warm: {:.1?} {second:?}", t.elapsed());
    assert_eq!(second.read, 0);
    assert!(again == cache);
    let t = Instant::now();
    let sets = build(&cache, Some(&index));
    let incomplete = sets.iter().filter(|s| s.missing > 0).count();
    let vehicles: usize = sets.iter().map(|s| s.vehicles.len()).sum();
    eprintln!("sets: {} ({incomplete} incomplete, {vehicles} vehicles), built in {:.1?}", sets.len(), t.elapsed());
}

/// The built-in reader and `serz64` see the same names and vehicles.
#[test]
fn built_in_reader_matches_serz() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let (assets, serz) = (rw.join("Assets"), rw.join("serz64.exe"));
    if !serz.is_file() {
        eprintln!("skipped: no serz64.exe");
        return;
    }
    let index = AssetIndex::scan(&assets).unwrap();
    let out = std::env::temp_dir().join(format!("ts_serz_compare_{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let (mut compared, mut unread) = (0, 0);
    let mut different = Vec::new();
    // every 10th folder is a fair sample and keeps the run short
    for folder in find_preload_folders(&assets).iter().step_by(10) {
        for c in check_consists_in(folder, &serz, &index, &out).unwrap() {
            let xml = out.join("one.xml");
            let _ = std::fs::remove_file(&xml);
            let status = std::process::Command::new(&serz).arg(&c.path).arg(format!("/xml:{}", xml.display())).output();
            let Some(other) = status.ok().and_then(|_| std::fs::read(&xml).ok()).and_then(|b| parse_consist(&String::from_utf8_lossy(&b))) else {
                unread += 1;
                continue;
            };
            compared += 1;
            if other.name != c.consist.name || other.vehicles != c.consist.vehicles || other.kind != c.consist.kind {
                different.push(c.path.display().to_string());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&out);
    eprintln!("compared {compared}, serz could not read {unread}, different {}", different.len());
    assert!(different.is_empty(), "{:#?}", &different[..different.len().min(10)]);
}
