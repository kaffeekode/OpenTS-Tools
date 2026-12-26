//! "Replace asset in route" end to end on made-up routes in temp (opt-in, needs TS_RAILWORKS for serz64.exe).
use std::fs;
use std::path::{Path, PathBuf};
use ts_core::route::BlueprintRef;
use ts_core::substitute::{apply_plan, plan_route, Substitution, SubstitutePlan, TileOutcome};
use ts_core::trackswap::{scan_route, swap_route};

fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
    BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
}

/// serz64 of the install, and an empty temp folder.
fn setup(name: &str) -> Option<(PathBuf, PathBuf)> {
    let serz = ts_core::testenv::railworks().map(|p| p.join("serz64.exe")).filter(|p| p.is_file());
    let Some(serz) = serz else {
        eprintln!("skipped: set TS_RAILWORKS");
        return None;
    };
    let base = std::env::temp_dir().join(format!("ts-tools-replace-e2e-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    Some((serz, base))
}

/// `text` as serz writes it: bytes >= 0x80 of the ANSI name as U+FF00 + byte, markup escaped.
fn raw(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            c if (0xA0..=0xFF).contains(&(c as u32)) => char::from_u32(0xFF00 + c as u32).unwrap().to_string(),
            c => c.to_string(),
        })
        .collect()
}

fn abs(b: &BlueprintRef) -> String {
    format!(
        "<iBlueprintLibrary-cAbsoluteBlueprintID d:id=\"11\"><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">{}</Provider><Product d:type=\"cDeltaString\">{}</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">{}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>",
        raw(&b.provider), raw(&b.product), raw(&b.id)
    )
}

fn document(body: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cRecordSet xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\" d:id=\"1\">\n<Record>\n{body}\n</Record>\n</cRecordSet>")
}

fn scenery(objects: &[&BlueprintRef]) -> String {
    document(&objects.iter().enumerate().map(|(i, b)| format!("<cDynamicEntity d:id=\"{}\"><BlueprintID>{}</BlueprintID><Name d:type=\"cDeltaString\">n</Name></cDynamicEntity>", 20 + i, abs(b))).collect::<Vec<_>>().join("\n"))
}

fn write_bin(serz: &Path, base: &Path, file: &Path, xml: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    ts_core::editor::save_document(file, xml, serz, &base.join("make")).unwrap();
}

fn refs(serz: &Path, base: &Path, file: &Path) -> Vec<BlueprintRef> {
    let text = ts_core::editor::open_document(file, serz, &base.join("read")).unwrap();
    ts_core::route::extract_blueprints(&text).unwrap()
}

fn replace(serz: &Path, base: &Path, route: &Path, from: &BlueprintRef, to: &BlueprintRef) -> (SubstitutePlan, Vec<(PathBuf, TileOutcome)>) {
    let action = Substitution::Replace(to.clone());
    let plan = plan_route(route, serz, &base.join("cache"), from, &action).unwrap();
    let out = apply_plan(&plan, from, &action, serz, &base.join("work"));
    (plan, out)
}

fn old() -> BlueprintRef {
    bp("Anbieter", "Paket", "Scenery\\Alt\\Haus.xml")
}
fn new() -> BlueprintRef {
    bp("Neu", "Paket", "Scenery\\Neu\\Haus.xml")
}

#[test]
fn replaces_names_with_umlauts_and_ampersand() {
    let Some((serz, base)) = setup("names") else { return };
    for (i, from) in [bp("Anbieter", "Paket", "Scenery\\Häuser\\Straße.xml"), bp("A & B", "Paket", "Scenery\\Kind & Co.xml")].iter().enumerate() {
        let route = base.join(format!("r{i}"));
        let tile = route.join("Scenery").join("t.bin");
        write_bin(&serz, &base, &tile, &scenery(&[from, &new()]));
        let (plan, out) = replace(&serz, &base, &route, from, &bp("Neu", "P & Q", "Scenery\\Grün.xml"));
        assert_eq!(plan.total_items(), 1, "{from:?}");
        assert!(matches!(out[0].1, TileOutcome::Done { .. }), "{out:?}");
        assert!(refs(&serz, &base, &tile).contains(&bp("Neu", "P & Q", "Scenery\\Grün.xml")));
    }
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_route_path_with_forward_slashes_works() {
    let Some((serz, base)) = setup("slash") else { return };
    let route = base.join("route");
    write_bin(&serz, &base, &route.join("Scenery").join("t.bin"), &scenery(&[&old()]));
    let slashed = PathBuf::from(route.to_string_lossy().replace('\\', "/"));
    let (plan, out) = replace(&serz, &base, &slashed, &old(), &new());
    assert_eq!(plan.total_items(), 1);
    assert!(matches!(out[0].1, TileOutcome::Done { .. }), "{out:?}");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_tile_that_cannot_be_read_is_named_not_swallowed() {
    let Some((serz, base)) = setup("broken") else { return };
    let route = base.join("route");
    write_bin(&serz, &base, &route.join("Scenery").join("good.bin"), &scenery(&[&old()]));
    fs::write(route.join("Scenery").join("broken.bin"), b"no SERZ file").unwrap();
    let (plan, _) = replace(&serz, &base, &route, &old(), &new());
    assert_eq!(plan.total_items(), 1);
    assert_eq!(plan.unreadable.len(), 1, "{:?}", plan.unreadable);
    assert!(plan.unreadable[0].0.ends_with("broken.bin"));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn read_only_files_are_written() {
    let Some((serz, base)) = setup("readonly") else { return };
    let route = base.join("route");
    let tile = route.join("Scenery").join("t.bin");
    write_bin(&serz, &base, &tile, &scenery(&[&old()]));
    let mut perm = fs::metadata(&tile).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&tile, perm).unwrap();
    let (_, out) = replace(&serz, &base, &route, &old(), &new());
    assert!(matches!(out[0].1, TileOutcome::Done { .. }), "{out:?}");
    assert!(refs(&serz, &base, &tile).contains(&new()));
    let _ = fs::remove_dir_all(&base);
}

/// Another program holds one tile open without letting it be replaced.
#[cfg(windows)]
#[test]
fn a_locked_tile_is_reported_and_stays_as_it_was_while_the_others_are_written() {
    use std::os::windows::fs::OpenOptionsExt;
    let Some((serz, base)) = setup("locked") else { return };
    let route = base.join("route");
    let (a, b) = (route.join("Scenery").join("a.bin"), route.join("Scenery").join("b.bin"));
    write_bin(&serz, &base, &a, &scenery(&[&old()]));
    write_bin(&serz, &base, &b, &scenery(&[&old()]));
    let before = fs::read(&b).unwrap();
    // FILE_SHARE_READ only: reading works, renaming over the file does not
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&b).unwrap();
    let (_, out) = replace(&serz, &base, &route, &old(), &new());
    drop(lock);
    assert!(matches!(out[0].1, TileOutcome::Done { .. }), "{out:?}");
    let TileOutcome::Failed(why) = &out[1].1 else { panic!("{out:?}") };
    assert!(why.contains("os error"), "{why}");
    assert!(!why.contains("restoring failed"), "the original is intact: {why}");
    assert_eq!(fs::read(&b).unwrap(), before);
    assert!(refs(&serz, &base, &a).contains(&new()));
    let _ = fs::remove_dir_all(&base);
}

/// No write right on the folder (only the temp folder of this test is touched, and reset again).
#[cfg(windows)]
#[test]
fn a_folder_without_write_right_is_reported() {
    let Some((serz, base)) = setup("acl") else { return };
    let route = base.join("route");
    let dir = route.join("Scenery");
    let tile = dir.join("t.bin");
    write_bin(&serz, &base, &tile, &scenery(&[&old()]));
    let before = fs::read(&tile).unwrap();
    let icacls = |args: &[&str]| assert!(std::process::Command::new("icacls").arg(&dir).args(args).output().unwrap().status.success());
    let user = std::env::var("USERNAME").unwrap();
    // "add file" denied: neither a backup nor a temporary file can be made
    icacls(&["/deny", &format!("{user}:(WD)")]);
    let (_, out) = replace(&serz, &base, &route, &old(), &new());
    icacls(&["/remove:d", &user]);
    let TileOutcome::Failed(why) = &out[0].1 else { panic!("{out:?}") };
    assert!(why.contains("os error 5"), "{why}");
    assert_eq!(fs::read(&tile).unwrap(), before);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn swaps_a_track_type_with_ampersand() {
    let Some((serz, base)) = setup("track") else { return };
    let route = base.join("route");
    let from = bp("A & B", "Paket", "RailNetwork\\Track\\Alt & gut.xml");
    let to = bp("C & D", "Paket", "RailNetwork\\Track\\Neu & besser.xml");
    write_bin(&serz, &base, &route.join("Networks").join("Tracks.bin"), &document(&format!("<cSection d:id=\"5\"><BlueprintID>{}</BlueprintID></cSection>", abs(&from))));
    let types = scan_route(&route, &serz, &base.join("scan")).unwrap();
    assert_eq!(types[0].blueprint, from);
    assert_eq!(swap_route(&route, &serz, &base.join("swap"), &from, &to, 1).unwrap().replaced, 1);
    assert_eq!(scan_route(&route, &serz, &base.join("scan")).unwrap()[0].blueprint, to);
    let _ = fs::remove_dir_all(&base);
}

fn zip_of(ap: &Path, entries: &[(&str, &Path)]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(ap).unwrap());
    for (name, file) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, &fs::read(file).unwrap()).unwrap();
    }
    zip.finish().unwrap();
}

#[cfg(windows)]
#[test]
fn the_check_says_what_is_packed_forgets_replaced_tiles_and_survives_a_broken_file() {
    let Some((serz, base)) = setup("check") else { return };
    let route = base.join("route");
    let index = ts_core::AssetIndex::scan(&base).unwrap();
    let both = base.join("both.bin");
    let only = base.join("only.bin");
    let packed = bp("Anbieter", "Paket", "Scenery\\Nur\\Gepackt.xml");
    write_bin(&serz, &base, &both, &scenery(&[&old()]));
    write_bin(&serz, &base, &only, &scenery(&[&packed]));
    fs::create_dir_all(route.join("Scenery")).unwrap();
    fs::copy(&both, route.join("Scenery").join("both.bin")).unwrap();
    let ap = route.join("MainContent.ap");
    zip_of(&ap, &[("Scenery/both.bin", &both), ("Scenery/only.bin", &only)]);
    // a tile another program holds open
    let locked = route.join("Scenery").join("locked.bin");
    fs::copy(&both, &locked).unwrap();
    let lock = std::os::windows::fs::OpenOptionsExt::share_mode(fs::OpenOptions::new().read(true), 0).open(&locked).unwrap();
    let check = || ts_core::content::check_content(&route, &serz, &index, &base.join("cwork"), &base.join("ccache")).unwrap();
    let before = check();
    assert_eq!(before.route_missing.len(), 2);
    let place = |r: &ts_core::content::ContentReport, b: &BlueprintRef| r.missing_places.iter().filter(|p| p.path == b.path()).map(|p| (p.kind, p.packed)).collect::<Vec<_>>();
    assert_eq!(place(&before, &old()), [(ts_core::content::ItemKind::Scenery, false)]);
    assert_eq!(place(&before, &packed), [(ts_core::content::ItemKind::Scenery, true)]);
    assert_eq!(before.unreadable.len(), 1, "{:?}", before.unreadable);
    assert!(before.unreadable[0].0.ends_with("locked.bin"));
    drop(lock);
    fs::remove_file(&locked).unwrap();
    let ap_bytes = fs::read(&ap).unwrap();
    let mut perm = fs::metadata(&ap).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&ap, perm.clone()).unwrap();
    let (plan, out) = replace(&serz, &base, &route, &old(), &new());
    assert_eq!((plan.total_items(), plan.packed_tiles), (1, 1));
    assert!(matches!(out[0].1, TileOutcome::Done { .. }), "{out:?}");
    // the archive still holds the old tile, the game reads the loose one
    assert_eq!(check().route_missing, [packed.path(), new().path()]);
    assert_eq!(fs::read(&ap).unwrap(), ap_bytes);
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    fs::set_permissions(&ap, perm).unwrap();
    let _ = fs::remove_dir_all(&base);
}

/// Copies of real files: a few loose tiles of one route (in the game or hidden) and, of another route whose content is
/// packed, its main archive.
#[test]
fn copies_of_real_route_files() {
    let Some((serz, base)) = setup("real") else { return };
    let rw = ts_core::testenv::railworks().unwrap();
    let routes: Vec<PathBuf> = ["Content", "Content_Deactivated"].iter().flat_map(|c| fs::read_dir(rw.join(c).join("Routes")).into_iter().flatten().flatten().map(|e| e.path())).collect();
    let tiles = |r: &Path, dir: &str| -> Vec<PathBuf> {
        fs::read_dir(r.join(dir)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bin") && fs::metadata(p).is_ok_and(|m| (20_000..300_000).contains(&m.len()))).take(2).collect()
    };
    let dirs = ["Scenery", "Networks\\Loft Tiles", "Networks\\Road Tiles", "Networks\\Track Tiles"];
    if let Some(src) = routes.iter().find(|r| dirs.iter().all(|d| !tiles(r, d).is_empty())) {
        let route = base.join("loose");
        for d in dirs {
            fs::create_dir_all(route.join(d)).unwrap();
            for t in tiles(src, d) {
                fs::copy(&t, route.join(d).join(t.file_name().unwrap())).unwrap();
            }
        }
        let others: Vec<(PathBuf, Vec<u8>)> = dirs[1..].iter().flat_map(|d| fs::read_dir(route.join(d)).unwrap().flatten().map(|e| (e.path(), fs::read(e.path()).unwrap()))).collect();
        let first = fs::read_dir(route.join("Scenery")).unwrap().flatten().next().unwrap().path();
        let from = refs(&serz, &base, &first).into_iter().find(|b| !b.provider.is_empty() && !b.id.is_empty()).unwrap();
        let (plan, out) = replace(&serz, &base, &route, &from, &new());
        assert!(plan.total_items() > 0 && plan.unreadable.is_empty(), "{from:?} {plan:?}");
        assert!(out.iter().all(|(_, o)| matches!(o, TileOutcome::Done { .. })), "{out:?}");
        assert!(!refs(&serz, &base, &first).contains(&from));
        // only Scenery is written
        assert!(others.iter().all(|(p, b)| fs::read(p).unwrap() == *b));
    } else {
        eprintln!("skipped: no route with loose tiles of every kind");
    }
    let packed = routes.iter().map(|r| r.join("MainContent.ap")).find(|a| fs::metadata(a).is_ok_and(|m| m.len() < 600_000_000) && tiles(a.parent().unwrap(), "Scenery").is_empty());
    if let Some(ap) = packed {
        let route = base.join("packed");
        fs::create_dir_all(&route).unwrap();
        fs::copy(&ap, route.join("MainContent.ap")).unwrap();
        let before = fs::read(route.join("MainContent.ap")).unwrap();
        let (plan, _) = replace(&serz, &base, &route, &old(), &new());
        eprintln!("packed route: {} scenery tiles only in the archive", plan.packed_tiles);
        assert!(plan.tiles.is_empty());
        assert_eq!(fs::read(route.join("MainContent.ap")).unwrap(), before);
    } else {
        eprintln!("skipped: no packed route");
    }
    let _ = fs::remove_dir_all(&base);
}

/// "Search and replace" on the folder of a hidden route, with a read-only and a locked file.
#[cfg(windows)]
#[test]
fn search_and_replace_works_on_a_hidden_route_and_names_what_it_could_not_write() {
    use std::os::windows::fs::OpenOptionsExt;
    use ts_core::multi_replace as mr;
    let Some((serz, base)) = setup("multi") else { return };
    let dir = base.join("Content_Deactivated").join("Routes").join("made-up").join("Scenery");
    let (a, b) = (dir.join("a.bin"), dir.join("b.bin"));
    write_bin(&serz, &base, &a, &scenery(&[&old()]));
    write_bin(&serz, &base, &b, &scenery(&[&old()]));
    let mut perm = fs::metadata(&a).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&a, perm).unwrap();
    let before = fs::read(&b).unwrap();
    let q = mr::Query { find: old().id, replace: new().id, case_sensitive: true, whole_word: false };
    let conv = mr::Serz { exe: serz.clone() };
    let progress = mr::Progress::default();
    let found = mr::scan(&base, "*.bin", true, &q, Some(&conv), &base.join("scan"), &progress, mr::MAX_FILES);
    let found: Vec<mr::FileHits> = found.files.into_iter().filter(|f| f.path.starts_with(&dir)).collect();
    assert_eq!(found.len(), 2);
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&b).unwrap();
    let out = mr::apply(&found, &q, Some(&conv), &base.join("apply"), &progress, mr::Hooks::default());
    drop(lock);
    assert!(matches!(out[0].1, mr::Outcome::Done { .. }), "{out:?}");
    assert!(matches!(&out[1].1, mr::Outcome::Failed(mr::Fail::Write { restored: true, .. })), "{out:?}");
    assert_eq!(fs::read(&b).unwrap(), before);
    let _ = fs::remove_dir_all(&base);
}
