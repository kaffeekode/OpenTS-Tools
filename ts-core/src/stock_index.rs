//! "Save Stock Index" (`index.csv`): one line per rolling-stock blueprint below
//! `Assets\<provider>`. Format (recorded from a real run for DTS_NL, 30 lines, CRLF, no header):
//! `Provider,Product,Path,Name,Yes,Category,Blueprint, N`, where `Path` is relative to the product folder with
//! backslashes, `Name` is `"<English DisplayName>"` of the blueprint, `Yes` the "In Scene" column,
//! `Category` the `EngineType` of an engine blueprint or `Freight Wagon` for wagons, `Blueprint` the root element
//! (`EngineBlueprint`/`WagonBlueprint`) and `N` the 1-based running number after a space.
//! Not verified: categories of passenger wagons or steam/DMU/EMU engines (only Diesel, Electric and wagons were seen).
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockRow {
    pub provider: String,
    pub product: String,
    pub path: String,
    pub name: String,
    pub category: String,
    pub blueprint: String,
}

fn has_railvehicles(rel: &Path) -> bool {
    rel.components().any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("RailVehicles"))
}

fn bins_below(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            bins_below(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bin")) {
            out.push(p);
        }
    }
}

/// Classifies a converted blueprint XML: `(category, blueprint root)` for engines and wagons, `None` otherwise.
pub fn classify(xml: &str) -> Option<(String, &'static str)> {
    let engine = xml.find("<cEngineBlueprint");
    let wagon = xml.find("<cWagonBlueprint");
    match (engine, wagon) {
        (Some(e), w) if w.is_none_or(|w| e < w) => {
            let t = xml.find("<EngineType")?;
            let gt = xml[t..].find('>')? + t + 1;
            let end = xml[gt..].find('<')? + gt;
            Some((xml[gt..end].trim().to_string(), "EngineBlueprint"))
        }
        (_, Some(_)) => Some(("Freight Wagon".to_string(), "WagonBlueprint")),
        _ => None,
    }
}

fn english_display_name(xml: &str) -> Option<String> {
    let d = xml.find("<DisplayName>")?;
    let e = xml[d..].find("<English")? + d;
    let gt = xml[e..].find('>')? + e + 1;
    let end = xml[gt..].find('<')? + gt;
    Some(xml[gt..end].trim().to_string())
}

/// Reads all rolling-stock blueprints of one provider folder (e.g. `Assets\DTS_NL`).
pub fn read_provider(provider_dir: &Path, serz: &Path, work: &Path) -> Result<Vec<StockRow>> {
    let provider = provider_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut products: Vec<_> = fs::read_dir(provider_dir)?.flatten().filter(|e| e.path().is_dir()).collect();
    products.sort_by_key(|e| e.file_name().to_string_lossy().into_owned());
    let mut rows = Vec::new();
    for prod in products {
        let mut bins = Vec::new();
        bins_below(&prod.path(), &mut bins);
        for bin in bins {
            let rel = bin.strip_prefix(prod.path()).unwrap_or(&bin);
            if !has_railvehicles(Path::new(&prod.file_name()).join(rel.parent().unwrap_or(rel)).as_path()) {
                continue;
            }
            let Ok(xml) = crate::editor::open_document(&bin, serz, work) else { continue };
            let Some((category, root)) = classify(&xml) else { continue };
            let stem = bin.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            rows.push(StockRow {
                provider: provider.clone(),
                product: prod.file_name().to_string_lossy().into_owned(),
                path: rel.to_string_lossy().replace('/', "\\"),
                name: english_display_name(&xml).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{provider} - {stem}")),
                category,
                blueprint: root.to_string(),
            });
        }
    }
    Ok(rows)
}

/// The text of `index.csv` for the rows (CRLF, no trailing line break after the last line).
pub fn to_csv(rows: &[StockRow]) -> String {
    rows.iter()
        .enumerate()
        .map(|(i, r)| format!("{},{},{},{},Yes,{},{}, {}", r.provider, r.product, r.path, r.name, r.category, r.blueprint, i + 1))
        .collect::<Vec<_>>()
        .join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_blueprints() {
        assert_eq!(classify("<cEngineBlueprint><EngineType d:type=\"cDeltaString\">Diesel</EngineType>"), Some(("Diesel".into(), "EngineBlueprint")));
        assert_eq!(classify("<cWagonBlueprint>"), Some(("Freight Wagon".into(), "WagonBlueprint")));
        assert_eq!(classify("<cBogieBlueprint>"), None);
    }

    #[test]
    fn formats_like_the_reference() {
        let r = StockRow { provider: "P".into(), product: "Q".into(), path: "a/b.bin".into(), name: "P - b".into(), category: "Diesel".into(), blueprint: "EngineBlueprint".into() };
        assert_eq!(to_csv(&[r.clone(), r]), "P,Q,a/b.bin,P - b,Yes,Diesel,EngineBlueprint, 1\r\nP,Q,a/b.bin,P - b,Yes,Diesel,EngineBlueprint, 2");
    }
}

/// All providers below `Assets` (folder order without regard to case; not verified against a real RailWorks run for
/// more than one provider). Providers without rolling stock simply add no lines.
pub fn read_all(assets: &Path, serz: &Path, work: &Path) -> Result<Vec<StockRow>> {
    let mut providers: Vec<_> = fs::read_dir(assets)?.flatten().filter(|e| e.path().is_dir()).collect();
    providers.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    let mut rows = Vec::new();
    for p in providers {
        rows.extend(read_provider(&p.path(), serz, work)?);
    }
    Ok(rows)
}
