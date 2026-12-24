//! "List QD consists" report of the QD menu (spreadsheet of all QD consists/fragments of a PreLoad folder).
//!
//! # What is read
//! Every `.bin` of the chosen folder is converted with serz into `Tempfiles\`, and the tags `ConsistBlueprint`/
//! `ConsistFragmentBlueprint`, `MetadataBlueprint`, `SR_FileMatch`, `EraStartYear`, `EraEndYear`, `DrivableConsist`, `Digits`,
//! `LocoName`, `<cConsistEntry` and `ValidBuildAndDriveRoutes/RouteGUID` are read. A fragment listing in consist mode (and
//! vice versa) is refused. The columns below are our own choice built from that tag list; output is `.csv` or `.xlsx`.
//! The only QD batch operation is "Add selected routes to all selected QD Consists", which `qd::add_routes_to_files`
//! implements.
//!
//! Behaviour not verified against a real RailWorks run.

use std::fs;
use std::path::{Path, PathBuf};

use crate::consists::{element_range, parse_consist, ConsistKind};
use crate::error::Result;

/// One row of the report.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QdRow {
    pub file: String,
    pub kind: String,
    pub name: String,
    pub loco_name: String,
    pub engine_type: String,
    pub consist_type: String,
    pub drivable: String,
    pub era_start: String,
    pub era_end: String,
    pub digits: String,
    pub vehicles: usize,
    pub routes: usize,
}

/// Header line of [`rows_to_table`].
pub const HEADER: [&str; 12] = [
    "File", "Type", "Name", "Loco name", "Engine", "Consist type", "Drivable", "Era start", "Era end", "Digits", "Vehicles", "Routes",
];

fn tag(xml: &str, t: &str) -> String {
    element_range(xml, t, 0).map(|(s, e, _)| xml[s..e].trim().to_string()).unwrap_or_default()
}

/// Row of one converted QD file; `None` when it is neither a consist nor a fragment.
pub fn row_of(xml: &str, file: &str) -> Option<QdRow> {
    let c = parse_consist(xml)?;
    let is_consist = c.kind == ConsistKind::Consist;
    Some(QdRow {
        file: file.to_string(),
        kind: if is_consist { "Consist" } else { "Fragment" }.into(),
        name: c.name.clone(),
        loco_name: c.loco_name.clone(),
        engine_type: c.engine_type.clone(),
        consist_type: c.consist_type.clone(),
        drivable: if is_consist { tag(xml, "DrivableConsist") } else { String::new() },
        era_start: tag(xml, "EraStartYear"),
        era_end: tag(xml, "EraEndYear"),
        digits: tag(xml, "Digits"),
        vehicles: c.vehicles.len(),
        routes: crate::qd::valid_routes(xml).len(),
    })
}

/// Reads every `.bin` directly in `folder` (serz conversion) and returns the rows sorted by file name.
/// `only` restricts to consists or fragments (a warning applies when the listing holds the other kind).
pub fn list_folder(folder: &Path, serz: &Path, work: &Path, only: Option<ConsistKind>) -> Result<Vec<QdRow>> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bin")))
        .collect();
    files.sort();
    let mut rows = Vec::new();
    for p in files {
        let Ok(xml) = crate::editor::open_document(&p, serz, work) else { continue };
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if let Some(r) = row_of(&xml, &name) {
            if only.is_none_or(|k| (k == ConsistKind::Consist) == (r.kind == "Consist")) {
                rows.push(r);
            }
        }
    }
    Ok(rows)
}

/// Header + rows as a string table (for CSV and xlsx).
pub fn rows_to_table(rows: &[QdRow]) -> Vec<Vec<String>> {
    let mut t = vec![HEADER.iter().map(|s| s.to_string()).collect::<Vec<_>>()];
    for r in rows {
        t.push(vec![
            r.file.clone(),
            r.kind.clone(),
            r.name.clone(),
            r.loco_name.clone(),
            r.engine_type.clone(),
            r.consist_type.clone(),
            r.drivable.clone(),
            r.era_start.clone(),
            r.era_end.clone(),
            r.digits.clone(),
            r.vehicles.to_string(),
            r.routes.to_string(),
        ]);
    }
    t
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV text (comma separated, CRLF).
pub fn to_csv(rows: &[QdRow]) -> String {
    rows_to_table(rows).iter().map(|r| r.iter().map(|c| csv_field(c)).collect::<Vec<_>>().join(",") + "\r\n").collect()
}

/// Writes the report as `.csv` or (any other extension, normally `.xlsx`) as a workbook.
pub fn save_report(path: &Path, rows: &[QdRow]) -> Result<()> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) {
        fs::write(path, to_csv(rows))?;
        Ok(())
    } else {
        crate::small_tools::write_xlsx(path, "QD Consists", &rows_to_table(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSIST: &str = r#"<cBlueprintLoader><Blueprint><cConsistBlueprint>
<ConsistEntry><cConsistEntry d:id="1"><BlueprintName><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>Loco\a.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintName><Flipped>eTrue</Flipped></cConsistEntry></ConsistEntry>
<LocoName><Localisation-cUserLocalisedString><English>Loco, A</English></Localisation-cUserLocalisedString></LocoName>
<DisplayName><Localisation-cUserLocalisedString><English>Train A</English></Localisation-cUserLocalisedString></DisplayName>
<EngineType>Electric</EngineType><DrivableConsist>eTrue</DrivableConsist><ConsistType>eConsistTypePassengerRegional</ConsistType>
<EraStartYear>1990</EraStartYear><EraEndYear>2010</EraEndYear>
<ValidBuildAndDriveRoutes><cConsistValidRoute d:id="1"><RouteGUID>g1</RouteGUID></cConsistValidRoute><cConsistValidRoute d:id="2"><RouteGUID>g2</RouteGUID></cConsistValidRoute></ValidBuildAndDriveRoutes>
</cConsistBlueprint></Blueprint></cBlueprintLoader>"#;

    #[test]
    fn row_and_csv() {
        let r = row_of(CONSIST, "a.bin").unwrap();
        assert_eq!((r.kind.as_str(), r.name.as_str(), r.drivable.as_str(), r.era_start.as_str(), r.vehicles, r.routes), ("Consist", "Train A", "eTrue", "1990", 1, 2));
        let csv = to_csv(&[r]);
        assert!(csv.starts_with("File,Type,Name"));
        assert!(csv.contains("\"Loco, A\""));
        assert!(row_of("<x/>", "b.bin").is_none());
    }
}

/// One line of the list over several `PreLoad` folders ("Save Grid" / "Load Grid").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridLine {
    pub folder: std::path::PathBuf,
    pub file: String,
    pub kind: String,
    pub name: String,
    pub loco: String,
    pub vehicles: usize,
}

/// The QD files of all `folders`; folders that cannot be read are skipped. `progress` gets the folders done.
pub fn grid_of(folders: &[std::path::PathBuf], serz: &Path, work: &Path, progress: &std::sync::atomic::AtomicUsize) -> Vec<GridLine> {
    let mut out = Vec::new();
    for folder in folders {
        for r in list_folder(folder, serz, work, None).unwrap_or_default() {
            out.push(GridLine { folder: folder.clone(), file: r.file, kind: r.kind, name: r.name, loco: r.loco_name, vehicles: r.vehicles });
        }
        progress.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    out
}

/// Tab-separated text of the list; tabs and line breaks inside a value become blanks.
pub fn grid_to_text(lines: &[GridLine]) -> String {
    let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ");
    lines.iter().map(|l| format!("{}\t{}\t{}\t{}\t{}\t{}\r\n", clean(&l.folder.to_string_lossy()), clean(&l.file), clean(&l.kind), clean(&l.name), clean(&l.loco), l.vehicles)).collect()
}

/// Reads [`grid_to_text`] back; other lines are left out.
pub fn grid_from_text(text: &str) -> Vec<GridLine> {
    text.lines()
        .filter_map(|line| {
            let c: Vec<&str> = line.split('\t').collect();
            let [folder, file, kind, name, loco, vehicles] = c[..] else { return None };
            Some(GridLine { folder: folder.into(), file: file.into(), kind: kind.into(), name: name.into(), loco: loco.into(), vehicles: vehicles.parse().ok()? })
        })
        .collect()
}

#[cfg(test)]
mod grid_tests {
    use super::*;

    #[test]
    fn grid_text_round_trips() {
        let lines = vec![GridLine { folder: "A\\PreLoad".into(), file: "x.bin".into(), kind: "Consist".into(), name: "Zug\t1".into(), loco: String::new(), vehicles: 3 }];
        let back = grid_from_text(&format!("junk\r\n{}", grid_to_text(&lines)));
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].name.as_str(), back[0].vehicles), ("Zug 1", 3));
    }
}
