//! `ScenarioProperties.xml`: reading the class, checking the format, changing the class.
//!
//! When a scenario is changed, `ScenarioProperties.xml.MD5` is deleted (the game recreates it); no MD5 is ever computed.
//! `make_standard` does the same.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::error::Result;

pub const STANDARD: &str = "eStandardScenarioClass";
pub const KNOWN_CLASSES: [&str; 5] = [
    "eStandardScenarioClass",
    "eTimetableScenarioClass",
    "eTemplateScenarioClass",
    "eCareerScenarioClass",
    "eFreeRoamScenarioClass",
];

/// Short German label for a class, for the UI.
pub fn class_label(class: &str) -> &str {
    match class {
        "eStandardScenarioClass" => "Standard",
        "eTimetableScenarioClass" => "Fahrplan",
        "eTemplateScenarioClass" => "Vorlage",
        "eCareerScenarioClass" => "Karriere",
        "eFreeRoamScenarioClass" => "Freie Fahrt",
        "" => "?",
        other => other,
    }
}

/// Range of the text of the first `<tag ...>text</tag>`.
fn text_range(xml: &str, tag: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    loop {
        let open = xml[at..].find(&format!("<{tag}"))? + at;
        let after = open + tag.len() + 1;
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>' | b'/')) {
            at = after;
            continue;
        }
        let gt = xml[open..].find('>')? + open;
        if xml.as_bytes()[gt - 1] == b'/' {
            return Some((gt + 1, gt + 1));
        }
        let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
        return Some((gt + 1, end));
    }
}

/// The `ScenarioClass` value, empty if missing.
pub fn scenario_class(xml: &str) -> String {
    text_range(xml, "ScenarioClass").map(|(a, b)| xml[a..b].trim().to_string()).unwrap_or_default()
}

/// Problems found in a `ScenarioProperties.xml`; empty means the format is fine.
/// (The exact rules are not known, these are: well-formed XML, root element,
/// scenario id, known class. An empty English name is normal: official scenarios use a
/// localisation key instead, 520 of 1263 installed files have none.)
pub fn check_properties(xml: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut first = true;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if first => {
                first = false;
                let name = e.local_name();
                let name: &str = name.as_ref();
                if name != "cScenarioProperties" {
                    problems.push(format!("Wurzelelement ist {name}, erwartet cScenarioProperties"));
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                problems.push(format!("kein gültiges XML: {e}"));
                return problems;
            }
            _ => {}
        }
        buf.clear();
    }
    if first {
        problems.push("leere Datei".into());
        return problems;
    }
    match text_range(xml, "DevString") {
        Some((a, b)) if xml[a..b].trim().len() == 36 => {}
        _ => problems.push("Szenario-ID (DevString) fehlt oder ist keine GUID".into()),
    }
    let class = scenario_class(xml);
    if class.is_empty() {
        problems.push("ScenarioClass fehlt".into());
    } else if !KNOWN_CLASSES.contains(&class.as_str()) {
        problems.push(format!("unbekannte ScenarioClass {class}"));
    }
    problems
}

/// Sets the `ScenarioClass`. `None` if the element is missing.
pub fn with_class(xml: &str, class: &str) -> Option<String> {
    let (a, b) = text_range(xml, "ScenarioClass")?;
    Some(format!("{}{}{}", &xml[..a], class, &xml[b..]))
}

/// Makes a Career or Timetable scenario a Standard scenario: `ScenarioProperties.xml` of the loose
/// scenario folder gets the Standard class (one-time `.bak`), its `.MD5` is deleted.
/// Returns the previous class. Fails for scenarios that only exist in an `.ap`.
pub fn make_standard(route_dir: &Path, folder: &str) -> Result<String> {
    set_class(route_dir, folder, STANDARD)
}

/// Sets the `ScenarioClass` of the loose scenario `folder` to one of [`KNOWN_CLASSES`] (one-time `.bak`, read back,
/// `.MD5` deleted; nothing is written when the class is already that). Returns the previous class. Fails for scenarios
/// that only exist in an `.ap`. Only the class element changes: whatever else a class may need (e.g. a timetable or
/// career data) is not created; not checked in the game.
pub fn set_class(route_dir: &Path, folder: &str, class: &str) -> Result<String> {
    let err = |m: &str| crate::error::Error::Io(io::Error::other(m.to_string()));
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(err("ungültiger Ordnername"));
    }
    if !KNOWN_CLASSES.contains(&class) {
        return Err(err("unbekannte Szenario-Klasse"));
    }
    let path = route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml");
    if !path.is_file() {
        return Err(err("ScenarioProperties.xml liegt nur in einer .ap-Datei (erst klonen oder entpacken)"));
    }
    let old_bytes = fs::read(&path)?;
    let xml = String::from_utf8_lossy(&old_bytes).into_owned();
    let old = scenario_class(&xml);
    if old == class {
        return Ok(old);
    }
    let new = with_class(&xml, class).ok_or_else(|| err("ScenarioClass fehlt"))?;
    let bak = path.with_extension("xml.bak");
    if !bak.exists() {
        fs::copy(&path, &bak)?;
    }
    crate::editor::unlock(&path);
    fs::write(&path, &new)?;
    // read back: the file must have the new class, else the old bytes go back
    if scenario_class(&String::from_utf8_lossy(&fs::read(&path)?)) != class {
        crate::editor::unlock(&path);
        fs::write(&path, &old_bytes)?;
        return Err(err("Prüfung nach dem Schreiben fehlgeschlagen, alte Datei zurückgeschrieben"));
    }
    let md5 = path.with_extension("xml.MD5");
    if md5.is_file() {
        fs::remove_file(md5)?;
    }
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<cScenarioProperties><ID><cGUID><DevString>03619995-64a8-41fa-bf8f-f97e56385424</DevString></cGUID></ID><DisplayName><Localisation-cUserLocalisedString><English>Name</English></Localisation-cUserLocalisedString></DisplayName><ScenarioClass d:type="cDeltaString">eCareerScenarioClass</ScenarioClass></cScenarioProperties>"#;

    #[test]
    fn converts_time_both_ways() {
        assert_eq!(convert_time("85800").as_deref(), Some("23:50:00"));
        assert_eq!(convert_time("09:00").as_deref(), Some("32400"));
        assert_eq!(convert_time("x"), None);
        assert_eq!(convert_time("90000"), None);
    }

    #[test]
    fn reads_and_checks() {
        assert_eq!(scenario_class(XML), "eCareerScenarioClass");
        assert!(check_properties(XML).is_empty());
        assert!(!check_properties("<cScenarioProperties><a></cScenarioProperties>").is_empty());
        assert!(!check_properties("<other/>").is_empty());
        let p = check_properties("<cScenarioProperties><ScenarioClass>eBogus</ScenarioClass></cScenarioProperties>");
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn make_standard_changes_class_backs_up_and_drops_md5() {
        let base = std::env::temp_dir().join("ts-tools-std-test");
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("Scenarios").join("abc");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), XML).unwrap();
        fs::write(dir.join("ScenarioProperties.xml.MD5"), [1u8; 16]).unwrap();
        assert_eq!(make_standard(&base, "abc").unwrap(), "eCareerScenarioClass");
        let now = fs::read_to_string(dir.join("ScenarioProperties.xml")).unwrap();
        assert_eq!(scenario_class(&now), STANDARD);
        assert!(check_properties(&now).is_empty());
        assert!(dir.join("ScenarioProperties.xml.bak").is_file());
        assert!(!dir.join("ScenarioProperties.xml.MD5").exists());
        assert!(make_standard(&base, "missing").is_err());
        assert!(make_standard(&base, "..").is_err());
    }

    #[test]
    fn set_class_to_each_known_class_keeps_the_rest() {
        let base = std::env::temp_dir().join(format!("ts-tools-class-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("Scenarios").join("abc");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), XML).unwrap();
        fs::write(dir.join("ScenarioProperties.xml.MD5"), [1u8; 16]).unwrap();
        let read = || fs::read_to_string(dir.join("ScenarioProperties.xml")).unwrap();
        let mut prev = "eCareerScenarioClass".to_string();
        for c in KNOWN_CLASSES.iter().rev() {
            assert_eq!(set_class(&base, "abc", c).unwrap(), prev);
            let now = read();
            assert_eq!(scenario_class(&now), *c);
            assert!(check_properties(&now).is_empty());
            assert_eq!(now.replace(c, "eCareerScenarioClass"), XML, "only the class changed");
            prev = c.to_string();
        }
        assert_eq!(fs::read_to_string(dir.join("ScenarioProperties.xml.bak")).unwrap(), XML, "backup is one-time");
        assert!(!dir.join("ScenarioProperties.xml.MD5").exists());
        // the same class again: nothing written, no new .MD5 removal needed
        fs::write(dir.join("ScenarioProperties.xml.MD5"), [1u8; 16]).unwrap();
        assert_eq!(set_class(&base, "abc", &prev).unwrap(), prev);
        assert!(dir.join("ScenarioProperties.xml.MD5").exists(), "unchanged file keeps its .MD5");
        assert!(set_class(&base, "abc", "eBogusScenarioClass").is_err());
        assert!(set_class(&base, "missing", STANDARD).is_err());
        assert!(set_class(&base, "..", STANDARD).is_err());
        let _ = fs::remove_dir_all(&base);
    }
}

/// Removes the empty consists from the loose `Scenario.bin` of `folder` (one-time `Scenario.bin.bak`,
/// the `.MD5` file is deleted). Returns how many were removed.
pub fn delete_empty_consists_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path) -> crate::error::Result<usize> {
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(crate::error::Error::Io(std::io::Error::other("ungültiger Ordnername")));
    }
    let file = route_dir.join("Scenarios").join(folder).join("Scenario.bin");
    if !file.is_file() {
        return Err(crate::error::Error::Io(std::io::Error::other("Scenario.bin liegt nicht lose im Ordner (nur in .ap)")));
    }
    let text = crate::editor::open_document(&file, serz, work)?;
    let (new, n) = crate::scenario_consists::delete_empty_consists(&text);
    if n > 0 {
        crate::editor::backup_rotating(&file)?;
        crate::editor::save_document(&file, &new, serz, work)?;
        let mut md5 = file.as_os_str().to_owned();
        md5.push(".MD5");
        let _ = std::fs::remove_file(PathBuf::from(md5));
    }
    Ok(n)
}

/// Deletes consist number `index` (1-based, as listed under "Fahrzeuge") from the loose `Scenario.bin` of `folder`
/// (one-time `.bak`, `.MD5` deleted). Returns whether one was removed.
pub fn delete_consist_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path, index: usize) -> crate::error::Result<bool> {
    let bad = |m: &str| crate::error::Error::Io(std::io::Error::other(m.to_string()));
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(bad("ungültiger Ordnername"));
    }
    let file = route_dir.join("Scenarios").join(folder).join("Scenario.bin");
    if !file.is_file() {
        return Err(bad("Scenario.bin liegt nicht lose im Ordner (nur in .ap)"));
    }
    let text = crate::editor::open_document(&file, serz, work)?;
    let (out, n) = crate::scenario_consists::delete_consist(&text, index);
    if n > 0 {
        crate::editor::backup_rotating(&file)?;
        crate::editor::save_document(&file, &out, serz, work)?;
        let mut md5 = file.as_os_str().to_owned();
        md5.push(".MD5");
        let _ = std::fs::remove_file(PathBuf::from(md5));
    }
    Ok(n > 0)
}

/// Applies `edit` to the converted XML of the loose `Scenario.bin` of `folder` (one-time `.bak`, `.MD5` deleted).
/// `edit` returns the new XML, or `None` if nothing fits. Returns whether the file was changed.
pub fn edit_scenario_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path, edit: impl FnOnce(&str) -> Option<String>) -> crate::error::Result<bool> {
    let bad = |m: &str| crate::error::Error::Io(std::io::Error::other(m.to_string()));
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(bad("ungültiger Ordnername"));
    }
    let file = route_dir.join("Scenarios").join(folder).join("Scenario.bin");
    if !file.is_file() {
        return Err(bad("Scenario.bin liegt nicht lose im Ordner (nur in .ap)"));
    }
    let text = crate::editor::open_document(&file, serz, work)?;
    let Some(out) = edit(&text) else { return Ok(false) };
    crate::editor::backup_rotating(&file)?;
    crate::editor::save_document(&file, &out, serz, work)?;
    let mut md5 = file.as_os_str().to_owned();
    md5.push(".MD5");
    let _ = std::fs::remove_file(PathBuf::from(md5));
    Ok(true)
}

/// Empties all loaded wagons of the loose `Scenario.bin` of `folder` (one-time `.bak`, `.MD5` deleted).
/// Returns the number of wagons emptied.
pub fn unload_wagons_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path) -> crate::error::Result<usize> {
    let bad = |m: &str| crate::error::Error::Io(std::io::Error::other(m.to_string()));
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(bad("ungültiger Ordnername"));
    }
    let file = route_dir.join("Scenarios").join(folder).join("Scenario.bin");
    if !file.is_file() {
        return Err(bad("Scenario.bin liegt nicht lose im Ordner (nur in .ap)"));
    }
    let text = crate::editor::open_document(&file, serz, work)?;
    let (out, n) = crate::scenario_consists::unload_wagons(&text);
    if n > 0 {
        crate::editor::backup_rotating(&file)?;
        crate::editor::save_document(&file, &out, serz, work)?;
        let mut md5 = file.as_os_str().to_owned();
        md5.push(".MD5");
        let _ = std::fs::remove_file(PathBuf::from(md5));
    }
    Ok(n)
}

/// The seasons found in real `ScenarioProperties.xml` files.
pub const SEASONS: [&str; 4] = ["SEASON_SPRING", "SEASON_SUMMER", "SEASON_AUTUMN", "SEASON_WINTER"];

/// Start time in seconds after midnight (`<StartTime>`), if present.
pub fn start_time(xml: &str) -> Option<f32> {
    let (a, b) = text_range(xml, "StartTime")?;
    xml[a..b].trim().parse().ok()
}

/// Season (`<Season>`), if present.
pub fn season(xml: &str) -> Option<String> {
    let (a, b) = text_range(xml, "Season")?;
    Some(xml[a..b].trim().to_string())
}

/// Parses `HH:MM` or `HH:MM:SS` into seconds after midnight.
pub fn parse_clock(text: &str) -> Option<f32> {
    let parts: Vec<u32> = text.trim().split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    let (h, m, sec) = match parts.as_slice() {
        [h, m] => (*h, *m, 0),
        [h, m, s] => (*h, *m, *s),
        _ => return None,
    };
    (h < 24 && m < 60 && sec < 60).then_some((h * 3600 + m * 60 + sec) as f32)
}

/// Formats seconds after midnight as `HH:MM:SS`.
pub fn format_clock(seconds: f32) -> String {
    let t = seconds.max(0.0) as u32;
    format!("{:02}:{:02}:{:02}", (t / 3600) % 24, (t / 60) % 60, t % 60)
}

/// "Convert RW time to 24hr time": RailWorks stores times as seconds after midnight. Takes seconds (`85800`)
/// and gives `HH:MM:SS`, or takes `HH:MM[:SS]` and gives the seconds. `None` if neither fits.
pub fn convert_time(text: &str) -> Option<String> {
    let t = text.trim();
    if t.contains(':') {
        return parse_clock(t).map(|s| format!("{}", s as u32));
    }
    let secs: f32 = t.parse().ok()?;
    (secs >= 0.0 && secs < 86400.0).then(|| format_clock(secs))
}

/// Sets `<StartTime>` (text and the exact `alt_encoding`, the f32 as little-endian f64 hex).
pub fn with_start_time(xml: &str, seconds: f32) -> Option<String> {
    let open = xml.find("<StartTime ")?;
    let gt = xml[open..].find('>')? + open;
    let end = xml[gt..].find("</StartTime>")? + gt;
    let tag = &xml[open..gt];
    let enc: String = (seconds as f64).to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
    let new_tag = match tag.find("alt_encoding=\"") {
        Some(i) => {
            let from = i + "alt_encoding=\"".len();
            let to = tag[from..].find('"')? + from;
            format!("{}{}{}", &tag[..from], enc, &tag[to..])
        }
        None => tag.to_string(),
    };
    Some(format!("{}{}>{}{}", &xml[..open], new_tag, seconds as u32, &xml[end..]))
}

/// Sets `<Season>`.
pub fn with_season(xml: &str, season: &str) -> Option<String> {
    let (a, b) = text_range(xml, "Season")?;
    Some(format!("{}{}{}", &xml[..a], season, &xml[b..]))
}

#[cfg(test)]
mod start_tests {
    use super::*;

    const X: &str = "<a>\n\t<StartTime d:type=\"sFloat32\" d:alt_encoding=\"000000008048E940\" d:precision=\"string\">51780</StartTime>\n\t<Season d:type=\"cDeltaString\">SEASON_SUMMER</Season>\n</a>";

    #[test]
    fn reads_and_sets_time_and_season() {
        assert_eq!(start_time(X), Some(51780.0));
        assert_eq!(season(X).as_deref(), Some("SEASON_SUMMER"));
        assert_eq!(format_clock(51780.0), "14:23:00");
        assert_eq!(parse_clock("14:23"), Some(51780.0));
        assert_eq!(parse_clock("25:00"), None);
        let y = with_start_time(X, 3600.0).unwrap();
        assert_eq!(start_time(&y), Some(3600.0));
        assert!(y.contains("alt_encoding=\"000000000080AC40\"") || y.contains(&format!("alt_encoding=\"{}\"", (3600f64).to_le_bytes().iter().map(|b| format!("{b:02X}")).collect::<String>())));
        let z = with_season(&y, "SEASON_WINTER").unwrap();
        assert_eq!(season(&z).as_deref(), Some("SEASON_WINTER"));
        // The encoding for 51780 round-trips.
        assert!(with_start_time(X, 51780.0).unwrap() == X);
    }
}

/// Which drivers (trains) of a scenario to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trains {
    All,
    /// Only the driver with `<PlayerDriver>1`.
    PlayerOnly,
}

fn encode_f32_attr(tag: &str, value: f32) -> String {
    let enc: String = (value as f64).to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
    match tag.find("alt_encoding=\"") {
        Some(a) => {
            let from = a + "alt_encoding=\"".len();
            match tag[from..].find('"') {
                Some(q) => format!("{}{}{}", &tag[..from], enc, &tag[from + q..]),
                None => tag.to_string(),
            }
        }
        None => tag.to_string(),
    }
}

/// Rewrites the number inside `<name ...>NUMBER</name>` at `open` (start of the opening tag) with `f`.
/// Returns the new text for `xml[open..end_of_closing_tag]` and the end position, or None.
fn rewrite_number(xml: &str, open: usize, name: &str, f: impl Fn(f32) -> f32) -> Option<(String, usize)> {
    let gt = xml[open..].find('>')? + open;
    let close = format!("</{name}>");
    let end = xml[gt..].find(&close)? + gt;
    let old: f32 = xml[gt + 1..end].trim().parse().ok()?;
    let new = f(old);
    let text = if new.fract() == 0.0 { format!("{}", new as i64) } else { format!("{new}") };
    Some((format!("{}>{}{}", encode_f32_attr(&xml[open..gt], new), text, close), end + close.len()))
}

/// Changes the trains in the converted XML of a `Scenario.bin`: every `<cDriver>` has a
/// `<StartTime>` (seconds after midnight) directly followed by `<StartSpeed>`. `delta` shifts the time
/// (not wrapped: past midnight it exceeds 24 h; callers refuse a negative result), `speed` replaces the start speed (value as stored in the file).
/// Instruction timers (`<StartTime>` inside driver instructions) and timetable times (`sTimeOfDay`) are
/// left alone. Returns the new XML and the number of drivers changed.
pub fn edit_trains(xml: &str, which: Trains, delta: Option<f32>, speed: Option<f32>) -> (String, usize) {
    // Checked against a recorded run: "Change start speed of driven consist" with 30 mph stored
    // `13` (= Int(30 / 2.24), no fraction) in `<Speed>` of the consist's FIRST vehicle (after `<TotalMass>`) and left
    // the driver's `<StartSpeed>` at 0. Here `speed` is that stored value; the caller divides mph by 2.24.
    let (mut out, mut pos, mut n) = (String::with_capacity(xml.len()), 0, 0);
    while let Some(i) = xml[pos..].find("<cConsist") {
        let start = pos + i;
        if !matches!(xml.as_bytes().get(start + 9), Some(b' ' | b'>')) {
            out.push_str(&xml[pos..start + 9]);
            pos = start + 9;
            continue;
        }
        let Some(end) = xml[start..].find("</cConsist>").map(|e| start + e) else { break };
        out.push_str(&xml[pos..start]);
        let block = &xml[start..end];
        let (mut new_block, k) = edit_driver_times(block, which, delta, None);
        if k > 0 {
            n += k;
            if let Some(sp) = speed {
                if let Some(tm) = new_block.find("<TotalMass") {
                    if let Some(i2) = new_block[tm..].find("<Speed ").map(|x| x + tm) {
                        if let Some((text, e2)) = rewrite_number(&new_block, i2, "Speed", |_| sp.trunc()) {
                            new_block = format!("{}{}{}", &new_block[..i2], text, &new_block[e2..]);
                        }
                    }
                }
            }
        }
        out.push_str(&new_block);
        pos = end;
    }
    out.push_str(&xml[pos..]);
    (out, n)
}

fn edit_driver_times(xml: &str, which: Trains, delta: Option<f32>, speed: Option<f32>) -> (String, usize) {
    let (mut out, mut pos, mut n) = (String::with_capacity(xml.len()), 0, 0);
    while let Some(i) = xml[pos..].find("<cDriver ") {
        let start = pos + i;
        let Some(block_end) = xml[start..].find("</cDriver>").map(|e| start + e) else { break };
        let block = &xml[start..block_end];
        let player = block.find("<PlayerDriver").and_then(|p| {
            let gt = block[p..].find('>')? + p + 1;
            Some(block[gt..].trim_start().starts_with('1'))
        });
        let selected = which == Trains::All || player == Some(true);
        // The driver's own start time: `<StartTime ..>..</StartTime>` followed by `<StartSpeed`.
        let st = block.match_indices("<StartTime ").find(|(i, _)| {
            block[*i..].find("</StartTime>").map(|e| block[*i + e + 12..].trim_start().starts_with("<StartSpeed")).unwrap_or(false)
        });
        let (Some((st, _)), true) = (st, selected) else {
            out.push_str(&xml[pos..block_end]);
            pos = block_end;
            continue;
        };
        out.push_str(&xml[pos..start]);
        let mut new_block = block.to_string();
        // Speed first (it comes after the time, so the offsets of the time stay valid).
        if let Some(sp) = speed {
            if let Some(i2) = new_block[st..].find("<StartSpeed ").map(|x| x + st) {
                if let Some((text, end)) = rewrite_number(&new_block, i2, "StartSpeed", |_| sp) {
                    new_block = format!("{}{}{}", &new_block[..i2], text, &new_block[end..]);
                }
            }
        }
        if let Some(d) = delta {
            if let Some((text, end)) = rewrite_number(&new_block, st, "StartTime", |t| (t + d).round()) {
                new_block = format!("{}{}{}", &new_block[..st], text, &new_block[end..]);
            }
        }
        out.push_str(&new_block);
        pos = block_end;
        n += 1;
    }
    out.push_str(&xml[pos..]);
    (out, n)
}

/// Changes the trains of the loose `Scenario.bin` of `folder` (see [`edit_trains`]; one-time `.bak`,
/// `.MD5` deleted). Returns how many drivers were changed.
pub fn edit_trains_in(route_dir: &Path, folder: &str, which: Trains, delta: Option<f32>, speed: Option<f32>, serz: &Path, work: &Path) -> crate::error::Result<usize> {
    let err = |m: &str| crate::error::Error::Io(std::io::Error::other(m.to_string()));
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(err("ungültiger Ordnername"));
    }
    let file = route_dir.join("Scenarios").join(folder).join("Scenario.bin");
    if !file.is_file() {
        return Err(err("Scenario.bin liegt nicht lose im Ordner (nur in .ap)"));
    }
    let text = crate::editor::open_document(&file, serz, work)?;
    let (mut new, n) = edit_trains(&text, which, delta, speed);
    if n > 0 {
        // the times of a computer train count from the scenario start: they move with its start
        let before = crate::scenario_consists::parse_scenario_consists(&text);
        let after = crate::scenario_consists::parse_scenario_consists(&new);
        if after.iter().any(|c| c.service.as_ref().is_some_and(|s| s.start_secs < 0.0)) {
            return Err(err("eine Zugstartzeit würde negativ; nichts geändert"));
        }
        let steps: std::collections::BTreeMap<usize, f64> = before
            .iter()
            .zip(&after)
            .filter(|(a, _)| !a.is_player)
            .filter_map(|(a, b)| Some((a.index, (b.service.as_ref()?.start_secs - a.service.as_ref()?.start_secs) as f64)))
            .collect();
        new = crate::scenario_time::retime(&new, |c| Some(steps.get(&c).copied().unwrap_or(0.0))).map_err(|e| err(&e.to_string()))?;
        crate::editor::backup_rotating(&file)?;
        crate::editor::save_document(&file, &new, serz, work)?;
        let mut md5 = file.as_os_str().to_owned();
        md5.push(".MD5");
        let _ = fs::remove_file(PathBuf::from(md5));
    }
    Ok(n)
}

#[cfg(test)]
mod shift_tests {
    use super::*;

    fn driver(player: u8, t: &str, enc: &str) -> String {
        format!("<cConsist><RailVehicles><v><TotalMass d:type=\"sFloat32\" d:alt_encoding=\"0000000000804540\" d:precision=\"string\">43</TotalMass><Speed d:type=\"sFloat32\" d:alt_encoding=\"0000000000000000\" d:precision=\"string\">0</Speed></v></RailVehicles><Driver><cDriver d:id=\"1\"><PlayerDriver d:type=\"bool\">{player}</PlayerDriver><StartTime d:type=\"sFloat32\" d:alt_encoding=\"{enc}\" d:precision=\"string\">{t}</StartTime>\n<StartSpeed d:type=\"sFloat32\" d:alt_encoding=\"0000000000000000\" d:precision=\"string\">0</StartSpeed><I><StartTime d:type=\"sFloat32\" d:alt_encoding=\"0000000000000000\" d:precision=\"string\">0</StartTime></I></cDriver></Driver></cConsist>")
    }

    #[test]
    fn changes_driver_times_only_and_respects_the_player_filter() {
        let x = format!("<r>{}{}</r>", driver(1, "54300", "000000008083EA40"), driver(0, "85800", "0000000080F2F440"));
        let (all, n) = edit_trains(&x, Trains::All, Some(600.0), None);
        assert_eq!(n, 2);
        // past midnight the time exceeds 24 h, it is not wrapped
        assert!(all.contains(">54900</StartTime>") && all.contains(">86400</StartTime>\n"));
        assert!(all.contains("alt_encoding=\"0000000080CEEA40\"")); // real encoding of 54900
        assert_eq!(all.matches("</StartTime></I>").count(), 2); // instruction timers untouched, still 0
        let (p, n) = edit_trains(&x, Trains::PlayerOnly, Some(600.0), Some(5.0));
        assert_eq!(n, 1);
        assert!(p.contains(">54900</StartTime>") && p.contains(">85800</StartTime>"));
        assert_eq!(p.matches(">5</Speed>").count(), 1, "only the player's first vehicle gets the speed");
        assert!(p.contains("alt_encoding=\"0000000000001440\""), "5 as f64");
        assert_eq!(p.matches(">0</StartSpeed>").count(), 2, "StartSpeed stays");
        let (q, _) = edit_trains(&x, Trains::PlayerOnly, None, Some(13.39));
        assert!(q.contains(">13</Speed>"), "no fraction, like the original");
        assert_eq!(edit_trains(&p, Trains::PlayerOnly, Some(-600.0), None).0.matches(">54300</StartTime>").count(), 1);
    }
}

/// The loose `Scenario.bin` of a scenario and its `.MD5` (if any), and the loose `ScenarioProperties.xml` with its
/// `.MD5` (if any), as they are now, to undo the next edit. The one-time `.bak` cannot serve for that: it keeps the
/// state before the first edit ever.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioSnapshot {
    pub folder: String,
    /// `None`: no loose file then (the scenario lies in an `.ap`).
    bin: Option<Vec<u8>>,
    md5: Option<Vec<u8>>,
    props: Option<(Vec<u8>, Option<Vec<u8>>)>,
}

fn scenario_bin_path(route_dir: &Path, folder: &str) -> Result<PathBuf> {
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(crate::error::Error::Io(io::Error::other("ungültiger Ordnername")));
    }
    Ok(route_dir.join("Scenarios").join(folder).join("Scenario.bin"))
}

fn md5_of(file: &Path) -> PathBuf {
    let mut md5 = file.as_os_str().to_owned();
    md5.push(".MD5");
    PathBuf::from(md5)
}

/// The bytes of a file, `None` when there is no such file (any other read error is an error, so that an undo never
/// removes a file it merely failed to read).
fn read_optional(file: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(file) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Reads the snapshot of the loose `Scenario.bin` and `ScenarioProperties.xml` of `folder`, as far as they exist.
pub fn snapshot_scenario(route_dir: &Path, folder: &str) -> Result<ScenarioSnapshot> {
    let file = scenario_bin_path(route_dir, folder)?;
    let props_file = file.with_file_name("ScenarioProperties.xml");
    let props = match read_optional(&props_file)? {
        Some(p) => Some((p, read_optional(&md5_of(&props_file))?)),
        None => None,
    };
    Ok(ScenarioSnapshot { folder: folder.to_string(), bin: read_optional(&file)?, md5: read_optional(&md5_of(&file))?, props })
}

/// Writes a snapshot back: `Scenario.bin`, `ScenarioProperties.xml` and, where they had one, their `.MD5` (the `.bak`
/// files are left as they are). A `ScenarioProperties.xml` that did not exist then (the loose override of a scenario
/// in an `.ap`) is removed again. Every file is tried; the first error is returned.
pub fn restore_scenario(route_dir: &Path, snap: &ScenarioSnapshot) -> Result<()> {
    let file = scenario_bin_path(route_dir, &snap.folder)?;
    let props_file = file.with_file_name("ScenarioProperties.xml");
    // an unchanged file is not written again (it may be read-only or in use)
    let put = |path: &Path, bytes: &[u8]| -> io::Result<()> {
        if fs::read(path).ok().as_deref() == Some(bytes) {
            return Ok(());
        }
        fs::write(path, bytes)
    };
    let mut results = Vec::new();
    if let Some(b) = &snap.bin {
        results.push(put(&file, b));
        if let Some(m) = &snap.md5 {
            results.push(put(&md5_of(&file), m));
        }
    }
    match &snap.props {
        Some((p, m)) => {
            results.push(put(&props_file, p));
            if let Some(m) = m {
                results.push(put(&md5_of(&props_file), m));
            }
        }
        None if props_file.is_file() => results.push(fs::remove_file(&props_file)),
        None => {}
    }
    results.into_iter().collect::<io::Result<Vec<()>>>()?;
    Ok(())
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn restores_bin_and_md5() {
        let route = std::env::temp_dir().join(format!("ts-snap-{}", std::process::id()));
        let dir = route.join("Scenarios").join("s1");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Scenario.bin"), b"before").unwrap();
        fs::write(dir.join("Scenario.bin.MD5"), b"m").unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), b"props before").unwrap();
        fs::write(dir.join("ScenarioProperties.xml.MD5"), b"pm").unwrap();
        let snap = snapshot_scenario(&route, "s1").unwrap();
        fs::write(dir.join("Scenario.bin"), b"after").unwrap();
        fs::remove_file(dir.join("Scenario.bin.MD5")).unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), b"props after").unwrap();
        fs::remove_file(dir.join("ScenarioProperties.xml.MD5")).unwrap();
        restore_scenario(&route, &snap).unwrap();
        assert_eq!(fs::read(dir.join("Scenario.bin")).unwrap(), b"before");
        assert_eq!(fs::read(dir.join("Scenario.bin.MD5")).unwrap(), b"m");
        assert_eq!(fs::read(dir.join("ScenarioProperties.xml")).unwrap(), b"props before");
        assert_eq!(fs::read(dir.join("ScenarioProperties.xml.MD5")).unwrap(), b"pm");
        assert!(snapshot_scenario(&route, "..").is_err());
        let _ = fs::remove_dir_all(&route);
    }
}

/// Transfers consist `n2` (1-based) of scenario `folder2` over consist `n1` of scenario `folder1` (same route; see
/// `scenario_consists::transfer_consist`; `.bak` and `.MD5` handling like the other edits; scenario 2 stays untouched).
pub fn transfer_consist_in(route_dir: &Path, folder1: &str, n1: usize, folder2: &str, n2: usize, serz: &Path, work: &Path) -> crate::error::Result<bool> {
    let bad = |m: &str| crate::error::Error::Io(std::io::Error::other(m.to_string()));
    if folder2.is_empty() || folder2.contains([char::from(92), '/', ':']) || folder2 == ".." {
        return Err(bad("ungültiger Ordnername"));
    }
    let f2 = route_dir.join("Scenarios").join(folder2).join("Scenario.bin");
    if !f2.is_file() {
        return Err(bad("Quell-Scenario.bin liegt nicht lose im Ordner (nur in .ap)"));
    }
    let xml2 = crate::editor::open_document(&f2, serz, work)?;
    let Some(fragment) = crate::scenario_consists::consist_block(&xml2, n2) else { return Ok(false) };
    // the same rules as the mark "take over": the times count from the start of the scenario they are in
    let start = crate::scenario_fields::scenario_start(route_dir, folder2);
    let file_start = crate::scenario_fields::scenario_start(route_dir, folder1);
    let mut marks = crate::scenario_marks::ScenarioMarks::default();
    marks.push(crate::scenario_marks::TrainOp::Replace { consist: n1, from: folder2.to_string(), fragment: fragment.into(), start });
    let mut refused = None;
    let done = edit_scenario_in(route_dir, folder1, serz, work, |x| match crate::scenario_marks::apply_scenario_xml_with(x, &marks, &[], &[], &[], file_start) {
        Ok(out) => Some(out),
        Err(crate::scenario_marks::Refusal::Time(why)) => {
            refused = Some(why);
            None
        }
        Err(_) => None,
    })?;
    match refused {
        Some(why) => Err(bad(&why.to_string())),
        None => Ok(done),
    }
}
