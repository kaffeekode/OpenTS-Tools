//! Curve tables (`.dcsv`) of a locomotive: which `.dcsv` file belongs to which curve, load and save.
//!
//! Behaviour not verified against a real RailWorks run. The caption/axis table comes from
//! research; the XML tags were checked on real diesel/electric simulation blueprints
//! (`TractiveForceVSpeed`, `TractiveEffortVThrottle`, `BrakeEffortVsSpeed`,
//! `TractiveEffortVFieldDivertProportion`), the steam tags are guesses (see [`Curve::aliases`]).
//! In the sim XML each curve is `<Tag><cCSVContainer><CsvFile>Provider\Product\...\Name</CsvFile>`;
//! the path is relative to `Assets` and has no extension.

use std::fs;
use std::path::{Path, PathBuf};

use crate::dcsv::{self, Row};
use crate::error::{Error, Result};

/// One of the eight curves.
#[derive(Debug, Clone, Copy)]
pub struct Curve {
    pub caption: &'static str,
    /// Tag in the sim XML (primary name).
    pub xml_tag: &'static str,
    pub x_label: &'static str,
    pub y_label: &'static str,
}

impl Curve {
    /// Other tag spellings seen in real blueprints, tried after `xml_tag`.
    pub fn aliases(&self) -> &'static [&'static str] {
        match self.caption {
            "TractiveEffortVsThrottle" => &["TractiveEffortVThrottle"],
            "TractiveEffortVsSpeed" => &["TractiveForceVSpeed"],
            "DynamicBrakeEffortVsSpeed" => &["BrakeEffortVsSpeed"],
            "TractiveEffortVsCutoff" => &["TractiveEffortVCutoff"],
            "ConditionChangeVsTemp" => &["ConditionChangeVTemp"],
            "BurnRateVsSteamUsageRate" => &["BurnRateVSteamUsageRate"],
            _ => &[],
        }
    }
}

const fn c(caption: &'static str, x: &'static str, y: &'static str) -> Curve {
    Curve { caption, xml_tag: caption, x_label: x, y_label: y }
}

pub const CURVES: [Curve; 8] = [
    c("TractiveEffortVsThrottle", "Throttle", "Tractive Effort"),
    c("ConditionChangeVsTemp", "Temp", "Condition Change"),
    c("TractiveEffortLinearVsSpeed", "Speed", "Tractive Effort Linear"),
    c("TractiveEffortVsCutoff", "Cutoff", "Tractive Effort"),
    c("DynamicBrakeEffortVsSpeed", "Speed", "Dynamic Brake Effort"),
    c("TractiveEffortVsSpeed", "Speed", "Tractive Effort"),
    c("TractiveEffortVFieldDivertProportion", "Field Divert Proportion", "Tractive Effort"),
    c("BurnRateVsSteamUsageRate", "Steam Usage", "Burn Rate"),
];

fn tag_block<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let mut at = 0;
    while let Some(i) = xml[at..].find(&format!("<{tag}")) {
        let open = at + i;
        let after = open + tag.len() + 1;
        match xml.as_bytes().get(after) {
            Some(b'>') => {
                let end = xml[after..].find(&format!("</{tag}>")).map_or(xml.len(), |e| e + after);
                return Some(&xml[after + 1..end]);
            }
            Some(b' ') => {
                let gt = xml[after..].find('>')? + after;
                if xml.as_bytes()[gt - 1] == b'/' {
                    return None;
                }
                let end = xml[gt..].find(&format!("</{tag}>")).map_or(xml.len(), |e| e + gt);
                return Some(&xml[gt + 1..end]);
            }
            _ => at = after,
        }
    }
    None
}

/// The `CsvFile` text (relative to `Assets`, without extension) of `curve` in the sim XML.
pub fn csv_file_of(sim_xml: &str, curve: &Curve) -> Option<String> {
    std::iter::once(curve.xml_tag).chain(curve.aliases().iter().copied()).find_map(|tag| {
        let block = tag_block(sim_xml, tag)?;
        let inner = tag_block(block, "CsvFile")?;
        let t = inner.trim();
        (!t.is_empty()).then(|| t.to_string())
    })
}

/// `<railworks>\Assets\<csv_file>.dcsv` (a given extension is kept); `None` if no such file exists.
pub fn resolve_curve_path(railworks: &Path, csv_file: &str) -> Option<PathBuf> {
    let rel = csv_file.trim().replace('/', "\\");
    let base = railworks.join("Assets").join(rel.trim_start_matches('\\'));
    if base.extension().is_some_and(|e| e.eq_ignore_ascii_case("dcsv")) && base.is_file() {
        return Some(base);
    }
    let mut s = base.into_os_string();
    s.push(".dcsv");
    let p = PathBuf::from(s);
    p.is_file().then_some(p)
}

/// "No <Name>.dcsv file found for this loco".
pub fn missing_message(curve: &Curve) -> String {
    format!("No {}.dcsv file found for this loco", curve.caption)
}

/// Loads the table of `curve`: `Ok(None)` if the blueprint has no such curve or the file is missing.
pub fn load_curve(sim_xml: &str, curve: &Curve, railworks: &Path, serz: &Path, work: &Path) -> Result<Option<(PathBuf, Vec<Row>)>> {
    let Some(file) = csv_file_of(sim_xml, curve) else { return Ok(None) };
    let Some(path) = resolve_curve_path(railworks, &file) else { return Ok(None) };
    let rows = dcsv::read_dcsv_file(&path, serz, work)?;
    Ok(Some((path, rows)))
}

/// Saves the table as XML `.dcsv` (via `dcsv::rows_to_dcsv`) after a numbered backup.
pub fn save_curve(path: &Path, rows: &[Row]) -> Result<()> {
    if path.is_file() {
        crate::editor::backup_numbered(path)?;
    }
    fs::write(path, dcsv::rows_to_dcsv(rows)).map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_table() {
        assert_eq!(CURVES.len(), 8);
        assert_eq!(CURVES[0].caption, "TractiveEffortVsThrottle");
        assert_eq!(CURVES[7].x_label, "Steam Usage");
        assert_eq!(CURVES[7].y_label, "Burn Rate");
        assert_eq!(CURVES[6].x_label, "Field Divert Proportion");
        assert!(CURVES.iter().all(|c| c.xml_tag == c.caption));
    }

    #[test]
    fn csv_file_of_synthetic() {
        let xml = r#"<cEngineSimBlueprint><A>
<TractiveForceVSpeed><cCSVContainer><CsvFile d:type="cDeltaString">P\Q\Sim\TractiveEffortVsSpeed</CsvFile></cCSVContainer></TractiveForceVSpeed>
<TractiveEffortVThrottle><cCSVContainer><CsvFile d:type="cDeltaString"> P\Q\Sim\Thr </CsvFile></cCSVContainer></TractiveEffortVThrottle>
<TractiveEffortVsCutoff/></A></cEngineSimBlueprint>"#;
        assert_eq!(csv_file_of(xml, &CURVES[5]).as_deref(), Some(r"P\Q\Sim\TractiveEffortVsSpeed"));
        assert_eq!(csv_file_of(xml, &CURVES[0]).as_deref(), Some(r"P\Q\Sim\Thr"));
        assert_eq!(csv_file_of(xml, &CURVES[3]), None);
        assert_eq!(csv_file_of(xml, &CURVES[4]), None);
        assert_eq!(missing_message(&CURVES[3]), "No TractiveEffortVsCutoff.dcsv file found for this loco");
    }

    #[test]
    fn numbered_backups_and_save() {
        let dir = std::env::temp_dir().join(format!("ts-curves-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.dcsv");
        let rows = vec![Row { x: 1.0, y: 2.0, name: String::new() }];
        fs::write(&f, "orig").unwrap();
        save_curve(&f, &rows).unwrap();
        save_curve(&f, &rows).unwrap();
        assert_eq!(fs::read_to_string(dir.join("x.dcsv.bak")).unwrap(), "orig");
        assert!(dir.join("x.dcsv.bak1").is_file());
        assert_eq!(dcsv::parse_dcsv(&fs::read_to_string(&f).unwrap()).unwrap(), rows);
        for _ in 0..49 {
            crate::editor::backup_numbered(&f).unwrap();
        }
        assert!(dir.join("x.dcsv.bak50").is_file());
        assert!(crate::editor::backup_numbered(&f).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
