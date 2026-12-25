//! Saves a copy of the game's `ConsistTemplates.bin` through `serz64`; only copies in the temp folder are written.
//! Skipped unless `TS_RAILWORKS` points to an install.
use std::path::{Path, PathBuf};
use ts_core::consist_build::{load_saved, save_named_consist, saved_path, Library, SavedConsist};
use ts_core::editor::open_document;

/// A fresh install folder in temp with a copy of the game's file, and a work folder.
fn setup(name: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return None };
    let serz = rw.join("serz64.exe");
    if !serz.is_file() || !saved_path(&rw).is_file() {
        eprintln!("skipped: no saved consists");
        return None;
    }
    let base = std::env::temp_dir().join(format!("ts-tools-consist-templates-test-{name}"));
    let _ = std::fs::remove_dir_all(&base);
    let copy = base.join("rw");
    std::fs::create_dir_all(copy.join("Content")).unwrap();
    std::fs::copy(saved_path(&rw), saved_path(&copy)).unwrap();
    Some((copy, serz, base.join("work")))
}

fn clean(copy: &Path) {
    let _ = std::fs::remove_dir_all(copy.parent().unwrap());
}

fn new_consist(like: &SavedConsist, name: &str) -> SavedConsist {
    SavedConsist { id: "123456789".into(), name: name.into(), key: "00000000-0000-4000-8000-000000000000".into(), entries: like.entries.clone() }
}

fn names(list: &[SavedConsist]) -> Vec<&str> {
    list.iter().map(|c| c.name.as_str()).collect()
}

#[test]
fn saving_unchanged_consists_loses_nothing() {
    let Some((copy, serz, work)) = setup("keep") else { return };
    let before = open_document(&saved_path(&copy), &serz, &work).unwrap();
    let mut lib = Library::load(&copy, &serz, &work).unwrap();
    assert!(lib.save(&serz, &work).unwrap());
    assert_eq!(open_document(&saved_path(&copy), &serz, &work).unwrap(), before);

    // a rename and a flip keep the elements of every vehicle and consist
    if let Some(c) = lib.consists.first_mut().filter(|c| !c.entries.is_empty()) {
        c.name = "Test".into();
        c.entries[0].flipped = !c.entries[0].flipped;
        let list = lib.consists.clone();
        assert!(lib.save(&serz, &work).unwrap());
        let after = open_document(&saved_path(&copy), &serz, &work).unwrap();
        for tag in ["<Loaded ", "<LocoName>", "<ID>", "<EngineType ", "<cConsistTemplateEntry "] {
            assert_eq!(after.matches(tag).count(), before.matches(tag).count(), "{tag}");
        }
        assert_eq!(load_saved(&copy, &serz, &work).unwrap(), list);
    }
    clean(&copy);
}

#[test]
fn saving_never_drops_consists_the_user_did_not_delete() {
    let Some((copy, serz, work)) = setup("drop") else { return };
    let original = load_saved(&copy, &serz, &work).unwrap();
    let Some(first) = original.first().cloned() else { return };

    // a consist appended after loading (here by another writer): nothing is written
    let mut stale = Library::load(&copy, &serz, &work).unwrap();
    let scenario = "<r><cConsist d:id=\"1\"><cOwnedEntity><iBlueprintLibrary-cAbsoluteBlueprintID><Provider>P</Provider><Product>Q</Product><BlueprintID>W\\a.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></cOwnedEntity></cConsist></r>";
    let mut lib = stale.clone();
    save_named_consist(&copy, scenario, 1, "Appended", &serz, &work).unwrap();
    let bytes = std::fs::read(saved_path(&copy)).unwrap();
    stale.consists.clear();
    assert!(!stale.save(&serz, &work).unwrap());
    assert_eq!(std::fs::read(saved_path(&copy)).unwrap(), bytes);

    // "Save as Named Consist" from the same screen: taken over, then "Save" keeps it, unsaved edits included
    lib.consists[0].name = "Renamed".into();
    lib.take_appended(&serz, &work).unwrap();
    lib.consists.push(new_consist(&first, "Added"));
    assert!(lib.save(&serz, &work).unwrap());
    let now = load_saved(&copy, &serz, &work).unwrap();
    assert_eq!(now.len(), original.len() + 2);
    assert!(["Renamed", "Appended", "Added"].iter().all(|n| names(&now).contains(n)));

    // deleting is still possible, down to an empty file, which can be loaded and filled again
    lib.consists.clear();
    assert!(lib.save(&serz, &work).unwrap());
    let mut lib = Library::load(&copy, &serz, &work).unwrap();
    assert!(lib.consists.is_empty());
    save_named_consist(&copy, scenario, 1, "Named", &serz, &work).unwrap();
    lib.take_appended(&serz, &work).unwrap();
    assert_eq!(names(&lib.consists), ["Named"]);
    lib.consists.clear();
    lib.consists.push(new_consist(&first, "Again"));
    assert!(lib.save(&serz, &work).unwrap());
    assert_eq!(names(&load_saved(&copy, &serz, &work).unwrap()), ["Again"]);
    clean(&copy);
}
