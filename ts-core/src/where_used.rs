//! "Where is it used?" of the asset list. Behaviour not verified against a real RailWorks run.
//!
//! What it does:
//! * The first pieces of the selected grid row(s) are taken: columns 1 and 2 joined as `Provider\Product` and the trimmed column 0
//!   (blueprint/asset name).
//! * For every chosen scenario (route folder + scenario folder), `<route>\Scenarios\<folder>\Scenario.bin` is copied to
//!   `\TempFiles\` and converted with `serz.exe`. In the XML every `<BlueprintID d:type` (value between `>` and `<`) is compared,
//!   together with the Provider/Product that precede it, with the asset. A hit appends `<asset> found in <scenario> - <...>` + CRLF
//!   to the report.
//! * Then `\Content\ConsistTemplates.bin` is converted the same way; per `<cConsistTemplateEntry` Provider/Product/BlueprintID are
//!   compared and a hit gives `... found in Consist <English name>` + CRLF.
//! * No hit at all: `<asset> is not used in any scenarios`.
//! The pure test is [`crate::asset_tools::references_blueprint`]; the exact report line layout (the part after ` - `) is guessed.
//! Here the scenario list is simply "all loose scenarios of all routes below `Content\Routes`" (scenarios packed in `.ap` files
//! are not looked into).
use std::fs;
use std::path::Path;

use crate::asset_tools::references_blueprint;
use crate::editor::open_document;

/// One hit: where the blueprint was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedIn {
    /// `Scenario <route>\<scenario folder>` or `Consist Templates`.
    pub place: String,
}

/// Is `Provider\Product\blueprint` referenced in this (serz'd) XML?
pub fn xml_uses(xml: &str, provider: &str, product: &str, blueprint: &str) -> bool {
    references_blueprint(xml, provider, product, blueprint)
}

/// Report text like the message box: one line per hit, or the "not used" line.
pub fn report(asset: &str, hits: &[UsedIn]) -> String {
    if hits.is_empty() {
        return format!("{asset} is not used in any scenarios");
    }
    hits.iter().map(|h| format!("{asset} found in {}\r\n", h.place)).collect()
}

/// Scans `<railworks>\Content\Routes\*\Scenarios\*\Scenario.bin` and `<railworks>\Content\ConsistTemplates.bin`.
/// `progress` is called with the place being read. Unreadable files are skipped.
pub fn where_used(railworks: &Path, provider: &str, product: &str, blueprint: &str, serz: &Path, work: &Path, mut progress: impl FnMut(&str)) -> Vec<UsedIn> {
    let mut hits = Vec::new();
    // hidden routes use their assets all the same
    let mut route_dirs: Vec<_> = [crate::route_park::active_dir(railworks), crate::route_park::parked_dir(railworks)]
        .iter()
        .flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    route_dirs.sort();
    for route in route_dirs {
        let rname = route.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut scens: Vec<_> = fs::read_dir(route.join("Scenarios")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("Scenario.bin").is_file()).collect();
        scens.sort();
        for s in scens {
            let place = format!("Scenario {rname}\\{}", s.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            progress(&place);
            if let Ok(xml) = open_document(&s.join("Scenario.bin"), serz, work) {
                if xml_uses(&xml, provider, product, blueprint) {
                    hits.push(UsedIn { place });
                }
            }
        }
    }
    let ct = railworks.join("Content").join("ConsistTemplates.bin");
    if ct.is_file() {
        progress("Consist Templates");
        if let Ok(xml) = open_document(&ct, serz, work) {
            if xml_uses(&xml, provider, product, blueprint) {
                hits.push(UsedIn { place: "Consist Templates".into() });
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: &str = "<a><Provider d:type=\"cDeltaString\">Kuju</Provider><Product d:type=\"cDeltaString\">RailSimulator</Product><BlueprintID d:type=\"cDeltaString\">RailVehicles\\Diesel\\X\\Engine.xml</BlueprintID></a>";

    #[test]
    fn finds_and_reports() {
        assert!(xml_uses(X, "kuju", "RailSimulator", "RailVehicles\\Diesel\\X\\Engine.bin"));
        assert!(!xml_uses(X, "Kuju", "Other", "RailVehicles\\Diesel\\X\\Engine"));
        assert_eq!(report("Engine", &[]), "Engine is not used in any scenarios");
        assert_eq!(report("Engine", &[UsedIn { place: "Scenario R\\S".into() }]), "Engine found in Scenario R\\S\r\n");
    }
}
