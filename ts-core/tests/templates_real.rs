//! Route templates of the installed assets (read only). Skipped when RailWorks is not installed.
use std::path::PathBuf;
use ts_core::tools::{add_browse_filtering, check_route_template_xml, list_route_templates};

#[test]
fn real_templates() {
    let Some(assets) = ts_core::testenv::railworks().map(|p| p.join("Assets")) else { eprintln!("skipped: set TS_RAILWORKS"); return };
    if !assets.is_dir() {
        eprintln!("skipped");
        return;
    }
    let list = list_route_templates(&assets);
    let (mut with_block, mut without, mut flagged) = (0, 0, 0);
    for f in &list {
        let xml = String::from_utf8_lossy(&std::fs::read(f).unwrap()).into_owned();
        if xml.contains("<BrowseFiltering>") {
            with_block += 1;
        } else {
            without += 1;
            let fixed = add_browse_filtering(&xml).expect("a template without block can be fixed");
            assert!(fixed.contains("<BrowseFiltering>") && fixed.contains("<cRouteBlueprint"));
        }
        if !check_route_template_xml(&xml).is_empty() {
            flagged += 1;
        }
    }
    eprintln!("{} templates: {with_block} with filter block, {without} without, {flagged} flagged", list.len());
    assert!(!list.is_empty());
}
