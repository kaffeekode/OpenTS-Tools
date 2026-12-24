//! Opens a real `.GeoPcDx` and a real `.XSec` as text through serz64 and saves them back (to temp copies).
//! Opt-in: skipped without `TS_RAILWORKS`. The install is only read.
use std::fs;
use std::path::{Path, PathBuf};
use ts_core::editor::{open_document, save_document};

fn first_with_ext(dir: &Path, ext: &str, max_len: u64, depth: usize) -> Option<PathBuf> {
    for e in fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let md = e.metadata().ok()?;
        if md.is_dir() && depth > 0 {
            if let Some(f) = first_with_ext(&p, ext, max_len, depth - 1) {
                return Some(f);
            }
        } else if md.is_file() && md.len() < max_len && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
            return Some(p);
        }
    }
    None
}

fn round_trip(rw: &Path, ext: &str) {
    let serz = rw.join("serz64.exe");
    if !serz.is_file() {
        eprintln!("skipped: serz64 missing");
        return;
    }
    let Some(src) = first_with_ext(&rw.join("Assets"), ext, 300_000, 3) else {
        eprintln!("skipped: no loose .{ext} found");
        return;
    };
    let work = std::env::temp_dir().join(format!("ts-tools-geo-real-{ext}"));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap();
    let copy = work.join(src.file_name().unwrap());
    fs::copy(&src, &copy).unwrap();
    let text = open_document(&copy, &serz, &work).unwrap_or_else(|e| panic!("open {}: {e}", src.display()));
    assert!(text.contains('<'), "no XML from {}", src.display());
    save_document(&copy, &text, &serz, &work).unwrap_or_else(|e| panic!("save {}: {e}", src.display()));
    let again = open_document(&copy, &serz, &work).unwrap();
    assert_eq!(again.matches('<').count(), text.matches('<').count(), "round trip changed the document");
    assert!(work.join(format!("{}.bak", copy.file_name().unwrap().to_string_lossy())).is_file());
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn geopcdx_round_trip() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    round_trip(&rw, "GeoPcDx");
}

#[test]
fn xsec_round_trip() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    round_trip(&rw, "XSec");
}
