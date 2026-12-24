//! "Items not used" on a real route. Skipped when RailWorks is not installed.
use std::path::PathBuf;
use ts_core::content::{check_content, unused_items};
use ts_core::AssetIndex;

#[test]
fn unused_items_of_a_used_product_are_a_subset_of_its_files() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let route = rw.join("Content").join("Routes").join("47b6f7ad-85b8-667f-975a-5aeb7c18d28c");
    if !rw.join("serz64.exe").is_file() || !route.is_dir() {
        eprintln!("skipped");
        return;
    }
    let tmp = std::env::temp_dir();
    let index = AssetIndex::scan(&rw.join("Assets")).unwrap();
    let report = check_content(&route, &rw.join("serz64.exe"), &index, &tmp.join("ts-tools-unused-work"), &tmp.join("ts-tools-cache")).unwrap();
    let first = report.blueprints.iter().find(|b| b.path().to_lowercase().contains("\\scenery\\")).expect("a scenery blueprint");
    let unused = unused_items(&index, &report.blueprints, &first.provider, &first.product);
    let all = index.keys_under(&format!("{}\\{}\\scenery\\", first.provider, first.product));
    eprintln!("{}\\{}: {} xml-unused of {} scenery files; first: {:?}", first.provider, first.product, unused.len(), all.len(), unused.first());
    assert!(unused.len() <= all.len());
    assert!(!unused.contains(&ts_core::assets::normalize(&first.path())));
}
