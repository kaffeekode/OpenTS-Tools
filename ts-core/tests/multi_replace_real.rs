//! Search and replace on a copy of a real scenery tile (`Content\Routes\<id>\Scenery\*.bin`) through serz64.
//! Opt-in: skipped without `TS_RAILWORKS` or without a loose tile. The install is only read.
use std::fs;
use std::path::{Path, PathBuf};
use ts_core::multi_replace::{apply, scan, Hooks, Outcome, Progress, Query, Serz, MAX_FILES};

fn loose_tile(rw: &Path) -> Option<PathBuf> {
    let mut tiles: Vec<(u64, PathBuf)> = Vec::new();
    for route in fs::read_dir(rw.join("Content").join("Routes")).ok()?.flatten() {
        for e in fs::read_dir(route.path().join("Scenery")).into_iter().flatten().flatten() {
            let p = e.path();
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bin")) && (2_000..2_000_000).contains(&len) {
                tiles.push((len, p));
            }
        }
        if tiles.len() >= 20 {
            break;
        }
    }
    tiles.sort();
    tiles.into_iter().next().map(|(_, p)| p)
}

#[test]
fn replace_in_a_real_tile_copy() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = Serz { exe: rw.join("serz64.exe") };
    let Some(tile) = (if serz.exe.is_file() { loose_tile(&rw) } else { None }) else { eprintln!("skipped: serz64 or loose tile missing"); return };
    let original = fs::read(&tile).unwrap();
    let dir = std::env::temp_dir().join(format!("ts-mr-real-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("tiles")).unwrap();
    let copy = dir.join("tiles").join(tile.file_name().unwrap());
    fs::copy(&tile, &copy).unwrap();

    use ts_core::multi_replace::BinConverter;
    let xml = serz.to_xml(&copy, &dir.join("probe")).unwrap();
    let open = "<BlueprintID d:type=\"cDeltaString\">";
    let Some(at) = xml.find(open) else { eprintln!("skipped: no BlueprintID in {}", tile.display()); return };
    let rest = &xml[at + open.len()..];
    let value = rest[..rest.find('<').unwrap()].to_string();
    assert!(!value.is_empty());
    let new_value = if value.to_ascii_lowercase().ends_with(".xml") { format!("{}_mr.xml", &value[..value.len() - 4]) } else { format!("{value}_mr") };

    let p = Progress::default();
    let work = dir.join("work");
    let q = Query { find: value.clone(), replace: new_value.clone(), case_sensitive: true, whole_word: false };
    let before = scan(&dir.join("tiles"), "*.bin", false, &q, Some(&serz), &work, &p, MAX_FILES);
    assert!(before.skipped.is_empty(), "{:?}", before.skipped);
    assert_eq!(before.files.len(), 1);
    let n = before.total_hits();
    assert!(n >= 1);
    let r = apply(&before.files, &q, Some(&serz), &work, &p, Hooks::default());
    assert!(matches!(&r[0].1, Outcome::Done { hits, .. } if *hits == n), "{:?}", r[0].1);
    let mut bak = copy.as_os_str().to_owned();
    bak.push(".bak");
    assert_eq!(fs::read(PathBuf::from(bak)).unwrap(), original);

    let renamed_contains_old = new_value.contains(&value);
    let q2 = Query { find: new_value, replace: String::new(), case_sensitive: true, whole_word: false };
    let after = scan(&dir.join("tiles"), "*.bin", false, &q2, Some(&serz), &work, &p, MAX_FILES);
    assert_eq!(after.total_hits(), n);
    let gone = scan(&dir.join("tiles"), "*.bin", false, &Query { find: value, ..q2 }, Some(&serz), &work, &p, MAX_FILES);
    if !renamed_contains_old {
        assert_eq!(gone.total_hits(), 0);
    }

    assert_eq!(fs::read(&tile).unwrap(), original, "the install must not change");
    let _ = fs::remove_dir_all(&dir);
}
