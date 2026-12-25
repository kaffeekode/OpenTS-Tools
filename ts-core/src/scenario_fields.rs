//! Scenario Editor fields Display Name / Description / Briefing / Duration / Day-Month-Year of a scenario
//! and the multi-selection "Delete selected scenarios" / "Make selected scenarios Standard".
//!
//! Where the values live (read from real files, sandbox `011a865e-...\Scenarios\21e0870f-...` and the 1273 installed
//! `ScenarioProperties.xml`): only in `ScenarioProperties.xml`:
//! * `<DisplayName>`, `<Description>`, `<Briefing>`: `Localisation-cUserLocalisedString` with `<English>`, `<French>`,
//!   `<Italian>`, `<German>`, `<Spanish>`, `<Dutch>`, `<Polish>`, `<Russian>`, `<Other/>` and a `<Key>` GUID.
//!   Text is plain XML-escaped (`&amp; &lt; &gt; &apos; &quot;`), line breaks are literal; no HTML markup occurs
//!   in the installed files (`&lt;...&gt;` is only literal placeholder text like `<supply briefing>`).
//! * `<DurationMins d:type="sInt32">`, `<StartDD>`, `<StartMM>`, `<StartYYYY>` (all sInt32).
//! * `<Author d:type="cDeltaString">`: one plain XML-escaped text, not localised (present in all 1307 installed files,
//!   right after `<AuthoredLanguage>` and `<Version>`; e.g. `A &amp; B`). How the game shows it was not checked.
//!   `Scenario.bin` carries none of them (checked: no DurationMins/Briefing, DisplayName only of markers/services).
//!
//! Behaviour not verified against a real RailWorks run. The validation messages ("Invalid Start Day, must be between 1 and 31." /
//! "Invalid Start Month, must be between 1 and 12." / "The time must be in 24hour format") are our own. ASSUMPTION: all five of
//! English/French/Italian/German/Spanish are set (as in Make Dead); Dutch/Polish/Russian/Key stay. These fields do not need
//! `Scenario.bin` to be rewritten.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

const LANGS: [&str; 5] = ["English", "French", "Italian", "German", "Spanish"];

/// The editable text/number fields of a scenario.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScenarioFields {
    pub display_name: String,
    pub description: String,
    pub briefing: String,
    /// `<Author>` (plain text, the same for every language).
    pub author: String,
    pub duration_mins: i32,
    pub day: i32,
    pub month: i32,
    pub year: i32,
}

fn io_err(m: impl Into<String>) -> Error {
    Error::Io(std::io::Error::other(m.into()))
}

/// XML-escapes text the way the game's files have it.
pub fn escape(text: &str) -> String {
    let mut o = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '\'' => o.push_str("&apos;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

/// Reverses [`escape`] (also `&#NN;` / `&#xNN;`).
pub fn unescape(text: &str) -> String {
    let mut o = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        o.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(semi) = rest.find(';').filter(|&s| s <= 10) else {
            o.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..semi];
        let rep = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "apos" => Some('\''),
            "quot" => Some('"'),
            _ => name
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match rep {
            Some(c) => {
                o.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                o.push('&');
                rest = &rest[1..];
            }
        }
    }
    o.push_str(rest);
    o
}

/// Range `(start of "<Tag>", end after "</Tag>")` of the first `<Tag>...</Tag>` (exact tag name).
fn block_range(xml: &str, tag: &str) -> Option<(usize, usize)> {
    let open = format!("<{tag}>");
    let a = xml.find(&open)?;
    let close = format!("</{tag}>");
    let b = xml[a..].find(&close)? + a + close.len();
    Some((a, b))
}

/// Range of the text content of `<lang ...>text</lang>` inside `block`, and whether it was self-closing
/// (then the range is the `/>`-ending tag itself, to be expanded).
pub(crate) fn lang_text(block: &str, lang: &str) -> Option<(usize, usize, bool)> {
    let mut at = 0;
    loop {
        let open = block[at..].find(&format!("<{lang}"))? + at;
        let after = open + lang.len() + 1;
        if !matches!(block.as_bytes().get(after), Some(b' ' | b'>' | b'/')) {
            at = after;
            continue;
        }
        let gt = block[open..].find('>')? + open;
        if block.as_bytes()[gt - 1] == b'/' {
            return Some((open, gt + 1, true));
        }
        let end = block[gt..].find(&format!("</{lang}>"))? + gt;
        return Some((gt + 1, end, false));
    }
}

/// Sets the text (already escaped) of `<lang>` inside `block`; a self-closing tag is expanded, a missing language is skipped.
pub(crate) fn set_lang(block: &str, lang: &str, esc: &str) -> String {
    let Some((s, e, selfclosing)) = lang_text(block, lang) else { return block.to_string() };
    if selfclosing {
        let tagtxt = &block[s..e];
        let head = tagtxt[..tagtxt.len() - 2].trim_end();
        format!("{}{}>{}</{lang}>{}", &block[..s], head, esc, &block[e..])
    } else {
        format!("{}{}{}", &block[..s], esc, &block[e..])
    }
}

/// English text (unescaped) of a localised element `<Tag><Localisation-cUserLocalisedString>...`.
pub fn read_localised(xml: &str, tag: &str) -> Option<String> {
    let (a, b) = block_range(xml, tag)?;
    let block = &xml[a..b];
    lang_text(block, "English")?;
    // English first; many scenarios leave it empty and fill only their own language
    let text = LANGS.iter().filter_map(|l| lang_text(block, l)).find(|(s, e, selfclosing)| !selfclosing && !block[*s..*e].is_empty());
    Some(text.map(|(s, e, _)| unescape(&block[s..e])).unwrap_or_default())
}

/// Sets English/French/Italian/German/Spanish of `<Tag>` to `text` (escaped). Languages missing in the block are skipped.
/// `None` if the element or its English entry is missing.
pub fn with_localised(xml: &str, tag: &str, text: &str) -> Option<String> {
    let (a, b) = block_range(xml, tag)?;
    let mut block = xml[a..b].to_string();
    lang_text(&block, "English")?;
    let esc = escape(text);
    for lang in LANGS {
        block = set_lang(&block, lang, &esc);
    }
    Some(format!("{}{}{}", &xml[..a], block, &xml[b..]))
}

/// Range of the text of the first `<tag ...>text</tag>` with exactly that name (`<AuthoredLanguage>` is not `<Author>`)
/// and whether the element is written `<tag .../>` (then the range covers that whole tag, to be expanded).
fn plain_range(xml: &str, tag: &str) -> Option<(usize, usize, bool)> {
    let mut at = 0;
    loop {
        let open = xml[at..].find(&format!("<{tag}"))? + at;
        let after = open + tag.len() + 1;
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>' | b'/' | b'\t')) {
            at = after;
            continue;
        }
        let gt = xml[open..].find('>')? + open;
        if xml.as_bytes()[gt - 1] == b'/' {
            return Some((open, gt + 1, true));
        }
        let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
        return Some((gt + 1, end, false));
    }
}

/// Text (unescaped) of a plain text element such as `<Author d:type="cDeltaString">`; `None` if it is missing.
pub fn read_plain(xml: &str, tag: &str) -> Option<String> {
    let (a, b, selfclosing) = plain_range(xml, tag)?;
    Some(if selfclosing { String::new() } else { unescape(&xml[a..b]) })
}

/// Sets a plain text element (escaped; a self-closing element is expanded). `None` if it is missing.
pub fn with_plain(xml: &str, tag: &str, text: &str) -> Option<String> {
    let (a, b, selfclosing) = plain_range(xml, tag)?;
    let esc = escape(text);
    Some(if selfclosing {
        let head = xml[a..b - 2].trim_end();
        format!("{}{}>{}</{tag}>{}", &xml[..a], head, esc, &xml[b..])
    } else {
        format!("{}{}{}", &xml[..a], esc, &xml[b..])
    })
}

fn int_range(xml: &str, tag: &str) -> Option<(usize, usize)> {
    let open = xml.find(&format!("<{tag} "))?;
    let gt = xml[open..].find('>')? + open;
    let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
    Some((gt + 1, end))
}

/// Value of an `sInt32` element.
pub fn read_int(xml: &str, tag: &str) -> Option<i32> {
    let (a, b) = int_range(xml, tag)?;
    xml[a..b].trim().parse().ok()
}

/// Sets an `sInt32` element. `None` if missing.
pub fn with_int(xml: &str, tag: &str, value: i32) -> Option<String> {
    let (a, b) = int_range(xml, tag)?;
    Some(format!("{}{}{}", &xml[..a], value, &xml[b..]))
}

/// Reads all fields from a `ScenarioProperties.xml` text; missing numbers are 0.
pub fn read_fields(xml: &str) -> ScenarioFields {
    ScenarioFields {
        display_name: read_localised(xml, "DisplayName").unwrap_or_default(),
        description: read_localised(xml, "Description").unwrap_or_default(),
        briefing: read_localised(xml, "Briefing").unwrap_or_default(),
        author: read_plain(xml, "Author").unwrap_or_default(),
        duration_mins: read_int(xml, "DurationMins").unwrap_or(0),
        day: read_int(xml, "StartDD").unwrap_or(0),
        month: read_int(xml, "StartMM").unwrap_or(0),
        year: read_int(xml, "StartYYYY").unwrap_or(0),
    }
}

/// Validation as the messages say (day 1-31, month 1-12) plus sanity limits for duration and year.
pub fn validate(f: &ScenarioFields) -> std::result::Result<(), String> {
    if !(1..=31).contains(&f.day) {
        return Err("Invalid Start Day, must be between 1 and 31.".into());
    }
    if !(1..=12).contains(&f.month) {
        return Err("Invalid Start Month, must be between 1 and 12.".into());
    }
    if !(1..=9999).contains(&f.year) {
        return Err("Ungültiges Startjahr (1-9999).".into());
    }
    if f.author.contains(['\r', '\n']) {
        return Err("Autor: bitte ohne Zeilenumbruch.".into());
    }
    if !(0..=100_000).contains(&f.duration_mins) {
        return Err("Ungültige Dauer (Minuten).".into());
    }
    Ok(())
}

/// Applies all fields to the text of a `ScenarioProperties.xml`. Fails if a validation fails or an element is missing.
pub fn apply_fields(xml: &str, f: &ScenarioFields) -> std::result::Result<String, String> {
    validate(f)?;
    let miss = |t: &str| format!("<{t}> fehlt in ScenarioProperties.xml");
    let mut x = with_localised(xml, "DisplayName", &f.display_name).ok_or_else(|| miss("DisplayName"))?;
    x = with_localised(&x, "Description", &f.description).ok_or_else(|| miss("Description"))?;
    x = with_localised(&x, "Briefing", &f.briefing).ok_or_else(|| miss("Briefing"))?;
    // rewritten only when it changed (else the file keeps its own spelling); a missing element is an error only when
    // there is an author to write
    match read_plain(&x, "Author") {
        Some(old) if old == f.author => {}
        Some(_) => x = with_plain(&x, "Author", &f.author).ok_or_else(|| miss("Author"))?,
        None if f.author.is_empty() => {}
        None => return Err(miss("Author")),
    }
    x = with_int(&x, "DurationMins", f.duration_mins).ok_or_else(|| miss("DurationMins"))?;
    x = with_int(&x, "StartDD", f.day).ok_or_else(|| miss("StartDD"))?;
    x = with_int(&x, "StartMM", f.month).ok_or_else(|| miss("StartMM"))?;
    x = with_int(&x, "StartYYYY", f.year).ok_or_else(|| miss("StartYYYY"))?;
    Ok(x)
}

fn plain(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['\\', '/', ':'])
}

fn props_path(route_dir: &Path, folder: &str) -> Result<PathBuf> {
    if !plain(folder) {
        return Err(io_err("ungültiger Ordnername"));
    }
    let p = route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml");
    if !p.is_file() {
        return Err(io_err("ScenarioProperties.xml liegt nur in einer .ap-Datei (erst klonen oder entpacken)"));
    }
    Ok(p)
}

/// Reads the fields of the loose `ScenarioProperties.xml` of `folder`.
pub fn read_fields_in(route_dir: &Path, folder: &str) -> Result<ScenarioFields> {
    let p = props_path(route_dir, folder)?;
    Ok(read_fields(&String::from_utf8_lossy(&fs::read(p)?)))
}

/// Writes the fields into the loose `ScenarioProperties.xml` of `folder` (one-time `.xml.bak`, `.MD5` deleted).
pub fn edit_fields_in(route_dir: &Path, folder: &str, f: &ScenarioFields) -> Result<()> {
    let p = props_path(route_dir, folder)?;
    let old_bytes = fs::read(&p)?;
    let xml = String::from_utf8_lossy(&old_bytes).into_owned();
    let new = apply_fields(&xml, f).map_err(io_err)?;
    let bak = p.with_extension("xml.bak");
    if !bak.exists() {
        fs::copy(&p, &bak)?;
    }
    crate::editor::unlock(&p);
    fs::write(&p, &new)?;
    // read back: the file must give exactly the values just written, else the old bytes go back
    if read_fields(&String::from_utf8_lossy(&fs::read(&p)?)) != read_fields(&new) {
        crate::editor::unlock(&p);
        fs::write(&p, &old_bytes)?;
        return Err(io_err("Prüfung nach dem Schreiben fehlgeschlagen, alte Datei zurückgeschrieben"));
    }
    let md5 = p.with_extension("xml.MD5");
    if md5.is_file() {
        fs::remove_file(md5)?;
    }
    Ok(())
}

/// Raw text of `ScenarioProperties.xml` of scenario `folder`: the loose file wins (as in RailWorks), else the first
/// `Scenarios/<folder>/ScenarioProperties.xml` entry of a `*.ap` in the route folder. The flag tells if it was loose.
/// The scenario's start time in seconds after midnight, also for a scenario that only lies in an archive.
/// All times of stops and orders count from it.
pub fn scenario_start(route_dir: &Path, folder: &str) -> Option<f32> {
    read_props_text(route_dir, folder).ok().and_then(|(xml, _)| crate::scenario_props::start_time(&xml))
}

pub(crate) fn read_props_text(route_dir: &Path, folder: &str) -> Result<(String, bool)> {
    if !plain(folder) {
        return Err(io_err("ungültiger Ordnername"));
    }
    let loose = route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml");
    if loose.is_file() {
        return Ok((String::from_utf8_lossy(&fs::read(loose)?).into_owned(), true));
    }
    let want = format!("scenarios/{folder}/scenarioproperties.xml").to_ascii_lowercase();
    let mut aps: Vec<PathBuf> = fs::read_dir(route_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ap")))
        .collect();
    aps.sort();
    for ap in aps {
        let Ok(file) = fs::File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            let Ok(name) = entry.name().map(|n| n.replace('\\', "/").to_ascii_lowercase()) else { continue };
            if name == want {
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut entry, &mut bytes)?;
                return Ok((String::from_utf8_lossy(&bytes).into_owned(), false));
            }
        }
    }
    Err(io_err("ScenarioProperties.xml nicht gefunden"))
}

/// Text (unescaped) of every language of `<DisplayName>`: key = language name from [`crate::LANGUAGES`]; languages
/// missing in the file are not in the map, empty ones map to "". Reads the loose file, else the `.ap` entry.
pub fn read_names(route_dir: &Path, folder: &str) -> Result<BTreeMap<String, String>> {
    let (xml, _) = read_props_text(route_dir, folder)?;
    let (a, b) = block_range(&xml, "DisplayName").ok_or_else(|| io_err("<DisplayName> fehlt in ScenarioProperties.xml"))?;
    let block = &xml[a..b];
    Ok(crate::LANGUAGES
        .iter()
        .filter_map(|l| {
            let (s, e, sc) = lang_text(block, l)?;
            Some((l.to_string(), if sc { String::new() } else { unescape(&block[s..e]) }))
        })
        .collect())
}

/// [`set_names`] on the text of a `ScenarioProperties.xml`.
pub(crate) fn with_names(xml: &str, names: &BTreeMap<String, Option<String>>) -> Result<String> {
    let (a, b) = block_range(xml, "DisplayName").ok_or_else(|| io_err("<DisplayName> fehlt in ScenarioProperties.xml"))?;
    let mut block = xml[a..b].to_string();
    for (lang, text) in names {
        if !crate::LANGUAGES.contains(&lang.as_str()) {
            return Err(io_err(format!("unbekannte Sprache: {lang}")));
        }
        let esc = escape(text.as_deref().unwrap_or(""));
        if lang_text(&block, lang).is_some() {
            block = set_lang(&block, lang, &esc);
        } else if !esc.is_empty() {
            let close = "</Localisation-cUserLocalisedString>";
            let at = block.find(close).ok_or_else(|| io_err("<DisplayName> hat keine Localisation-cUserLocalisedString"))?;
            block.insert_str(at, &format!("<{lang} d:type=\"cDeltaString\">{esc}</{lang}>\n"));
        }
    }
    Ok(format!("{}{}{}", &xml[..a], block, &xml[b..]))
}

/// Changes only the given languages of `<DisplayName>` (`Some(text)` sets, `Some("")`/`None` clears); other languages,
/// `Key` and the rest of the file stay byte-for-byte. A language element missing in the file is inserted.
/// If the scenario exists only inside an `.ap`, the `.ap` is NOT touched: the changed file is written as a LOOSE
/// override copy `Scenarios\<folder>\ScenarioProperties.xml` in the route folder (loose files win over `.ap` content).
/// An existing loose file gets a one-time `.xml.bak`; a stale `.MD5` is deleted.
pub fn set_names(route_dir: &Path, folder: &str, names: &BTreeMap<String, Option<String>>) -> Result<()> {
    let (xml, loose) = read_props_text(route_dir, folder)?;
    let new = with_names(&xml, names)?;
    let p = route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml");
    if loose {
        let bak = p.with_extension("xml.bak");
        if !bak.exists() {
            fs::copy(&p, &bak)?;
        }
    } else {
        fs::create_dir_all(p.parent().unwrap_or(route_dir))?;
    }
    crate::editor::unlock(&p);
    fs::write(&p, new)?;
    let md5 = p.with_extension("xml.MD5");
    if md5.is_file() {
        fs::remove_file(md5)?;
    }
    Ok(())
}

/// Outcome per scenario of a multi-selection action.
pub type MultiResult = Vec<(String, std::result::Result<String, String>)>;

/// "Delete Selected Scenario(s)": every folder in `folders`; one failure does not stop the others.
pub fn delete_scenarios(route_dir: &Path, folders: &[String]) -> MultiResult {
    folders
        .iter()
        .map(|f| (f.clone(), crate::tools::delete_scenario(route_dir, f).map(|_| "gelöscht".to_string()).map_err(|e| e.to_string())))
        .collect()
}

/// "Make Selected Scenarios Standard": every folder in `folders`; the value is the previous class.
pub fn make_standard_many(route_dir: &Path, folders: &[String]) -> MultiResult {
    folders
        .iter()
        .map(|f| (f.clone(), crate::scenario_props::make_standard(route_dir, f).map_err(|e| e.to_string())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: &str = "<c>\n<DisplayName>\n<Localisation-cUserLocalisedString>\n<English d:type=\"cDeltaString\">Old</English>\n<French d:type=\"cDeltaString\">Old</French>\n<Italian d:type=\"cDeltaString\"/>\n<German d:type=\"cDeltaString\">Alt</German>\n<Spanish d:type=\"cDeltaString\">Old</Spanish>\n<Dutch d:type=\"cDeltaString\"></Dutch>\n<Other />\n<Key d:type=\"cDeltaString\">k1</Key>\n</Localisation-cUserLocalisedString>\n</DisplayName>\n<Description><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">D &amp; d</English></Localisation-cUserLocalisedString></Description>\n<Briefing><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\"></English></Localisation-cUserLocalisedString></Briefing>\n<DurationMins d:type=\"sInt32\">50</DurationMins>\n<StartDD d:type=\"sInt32\">1</StartDD>\n<StartMM d:type=\"sInt32\">7</StartMM>\n<StartYYYY d:type=\"sInt32\">2010</StartYYYY>\n</c>";

    #[test]
    fn escape_roundtrip() {
        let t = "a & b <c> 'd' \"e\"\nz";
        assert_eq!(unescape(&escape(t)), t);
        assert_eq!(unescape("&#65;&#x42;&bogus;&"), "AB&bogus;&");
    }

    #[test]
    fn reads_fields() {
        let f = read_fields(X);
        assert_eq!(f.display_name, "Old");
        assert_eq!(f.description, "D & d");
        assert_eq!(f.briefing, "");
        assert_eq!((f.duration_mins, f.day, f.month, f.year), (50, 1, 7, 2010));
    }

    #[test]
    fn applies_fields_and_keeps_the_rest() {
        let mut f = read_fields(X);
        f.display_name = "New <1>".into();
        f.briefing = "Line1\nLine2 'q'".into();
        f.duration_mins = 75;
        f.day = 31;
        f.month = 12;
        f.year = 2024;
        let y = apply_fields(X, &f).unwrap();
        assert_eq!(read_fields(&y), f);
        assert!(y.contains("<English d:type=\"cDeltaString\">New &lt;1&gt;</English>"));
        assert!(y.contains("<Italian d:type=\"cDeltaString\">New &lt;1&gt;</Italian>"), "self-closing expanded");
        assert!(y.contains("<German d:type=\"cDeltaString\">New &lt;1&gt;</German>"));
        assert!(y.contains("<Dutch d:type=\"cDeltaString\"></Dutch>") && y.contains("<Key d:type=\"cDeltaString\">k1</Key>"));
        assert!(y.contains("Line1\nLine2 &apos;q&apos;"));
        assert!(y.contains(">75</DurationMins>") && y.contains(">2024</StartYYYY>"));
        let mut bad = f.clone();
        bad.day = 32;
        assert!(apply_fields(X, &bad).unwrap_err().contains("Start Day"));
        bad.day = 1;
        bad.month = 13;
        assert!(apply_fields(X, &bad).unwrap_err().contains("Start Month"));
        assert!(apply_fields("<c/>", &f).is_err());
    }

    /// Layout of the real files: `<AuthoredLanguage>` comes right before `<Author>`.
    const WITH_AUTHOR: &str = "<cScenarioProperties>\r\n\t<DisplayName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">N</English></Localisation-cUserLocalisedString></DisplayName>\r\n\t<Description><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\"></English></Localisation-cUserLocalisedString></Description>\r\n\t<Briefing><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\"></English></Localisation-cUserLocalisedString></Briefing>\r\n\t<AuthoredLanguage d:type=\"cDeltaString\">de</AuthoredLanguage>\r\n\t<Version d:type=\"sFloat32\" d:alt_encoding=\"000000000000F03F\" d:precision=\"string\">1</Version>\r\n\t<Author d:type=\"cDeltaString\">A &amp; B</Author>\r\n\t<DurationMins d:type=\"sInt32\">50</DurationMins>\r\n\t<StartDD d:type=\"sInt32\">1</StartDD>\r\n\t<StartMM d:type=\"sInt32\">7</StartMM>\r\n\t<StartYYYY d:type=\"sInt32\">2010</StartYYYY>\r\n</cScenarioProperties>";

    #[test]
    fn author_is_read_and_written_and_authored_language_stays() {
        let f = read_fields(WITH_AUTHOR);
        assert_eq!(f.author, "A & B");
        // unchanged: byte for byte the same file
        assert_eq!(apply_fields(WITH_AUTHOR, &f).unwrap(), WITH_AUTHOR);
        let mut g = f.clone();
        g.author = "Neu <x> 'y'".into();
        let y = apply_fields(WITH_AUTHOR, &g).unwrap();
        assert!(y.contains("<Author d:type=\"cDeltaString\">Neu &lt;x&gt; &apos;y&apos;</Author>"));
        assert!(y.contains("<AuthoredLanguage d:type=\"cDeltaString\">de</AuthoredLanguage>"));
        assert_eq!(read_fields(&y), g);
        assert_eq!(y.replace("Neu &lt;x&gt; &apos;y&apos;", "A &amp; B"), WITH_AUTHOR, "nothing else changed");
        g.author = "zwei\nZeilen".into();
        assert!(apply_fields(WITH_AUTHOR, &g).unwrap_err().contains("Autor"));
        // self-closing element is expanded
        let sc = WITH_AUTHOR.replace("<Author d:type=\"cDeltaString\">A &amp; B</Author>", "<Author d:type=\"cDeltaString\"/>");
        assert_eq!(read_fields(&sc).author, "");
        g.author = "C".into();
        assert!(apply_fields(&sc, &g).unwrap().contains("<Author d:type=\"cDeltaString\">C</Author>"));
        // no <Author>: fine while empty, an error when there is one to write
        let mut h = read_fields(X);
        assert_eq!(h.author, "");
        assert!(apply_fields(X, &h).is_ok());
        h.author = "C".into();
        assert!(apply_fields(X, &h).unwrap_err().contains("Author"));
    }

    #[test]
    fn author_file_edit_makes_backup_and_drops_md5() {
        let base = std::env::temp_dir().join(format!("ts-tools-author-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("Scenarios").join("abc");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), WITH_AUTHOR).unwrap();
        fs::write(dir.join("ScenarioProperties.xml.MD5"), [1u8; 16]).unwrap();
        let mut f = read_fields_in(&base, "abc").unwrap();
        f.author = "Ich".into();
        edit_fields_in(&base, "abc", &f).unwrap();
        assert_eq!(read_fields_in(&base, "abc").unwrap().author, "Ich");
        assert_eq!(fs::read_to_string(dir.join("ScenarioProperties.xml.bak")).unwrap(), WITH_AUTHOR);
        assert!(!dir.join("ScenarioProperties.xml.MD5").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn file_edit_makes_backup_and_drops_md5() {
        let base = std::env::temp_dir().join("ts-tools-fields-test");
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("Scenarios").join("abc");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), X).unwrap();
        fs::write(dir.join("ScenarioProperties.xml.MD5"), [1u8; 16]).unwrap();
        let mut f = read_fields_in(&base, "abc").unwrap();
        f.description = "Neu".into();
        edit_fields_in(&base, "abc", &f).unwrap();
        assert_eq!(read_fields_in(&base, "abc").unwrap().description, "Neu");
        assert_eq!(fs::read_to_string(dir.join("ScenarioProperties.xml.bak")).unwrap(), X);
        assert!(!dir.join("ScenarioProperties.xml.MD5").exists());
        assert!(edit_fields_in(&base, "..", &f).is_err());
    }

    fn names(v: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        v.iter().map(|(l, t)| (l.to_string(), t.map(String::from))).collect()
    }

    const ONE: &str = "<c>\r\n<DisplayName>\r\n<Localisation-cUserLocalisedString>\r\n<English d:type=\"cDeltaString\"></English>\r\n<French d:type=\"cDeltaString\"/>\r\n<German d:type=\"cDeltaString\">Nur Deutsch</German>\r\n<Other/>\r\n<Key d:type=\"cDeltaString\">K</Key>\r\n</Localisation-cUserLocalisedString>\r\n</DisplayName>\r\n<Tail>x</Tail>\r\n</c>";

    #[test]
    fn names_single_language_multi_and_escaping() {
        let base = std::env::temp_dir().join("ts-tools-names-loose");
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("Scenarios").join("g1");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), ONE).unwrap();
        fs::write(dir.join("ScenarioProperties.xml.MD5"), [1u8; 16]).unwrap();
        let r = read_names(&base, "g1").unwrap();
        assert_eq!(r.get("German").map(String::as_str), Some("Nur Deutsch"));
        assert_eq!(r.get("English").map(String::as_str), Some(""));
        assert_eq!(r.get("French").map(String::as_str), Some(""));
        assert!(!r.contains_key("Dutch"));
        set_names(&base, "g1", &names(&[("English", Some("A & <B>")), ("French", Some("Fr")), ("Dutch", Some("Nl \"x\"")), ("German", None)])).unwrap();
        let r = read_names(&base, "g1").unwrap();
        assert_eq!(r["English"], "A & <B>");
        assert_eq!(r["French"], "Fr");
        assert_eq!(r["Dutch"], "Nl \"x\"");
        assert_eq!(r["German"], "");
        let y = fs::read_to_string(dir.join("ScenarioProperties.xml")).unwrap();
        assert!(y.contains("A &amp; &lt;B&gt;</English>") && y.contains("Nl &quot;x&quot;</Dutch>"));
        assert!(y.contains("<Key d:type=\"cDeltaString\">K</Key>") && y.ends_with("<Tail>x</Tail>\r\n</c>"));
        assert_eq!(fs::read_to_string(dir.join("ScenarioProperties.xml.bak")).unwrap(), ONE);
        assert!(!dir.join("ScenarioProperties.xml.MD5").exists());
        // untouched languages: changing nothing but Spanish keeps every other byte
        set_names(&base, "g1", &names(&[("Spanish", None)])).unwrap();
        assert_eq!(fs::read_to_string(dir.join("ScenarioProperties.xml")).unwrap(), y);
        assert_eq!(fs::read_to_string(dir.join("ScenarioProperties.xml.bak")).unwrap(), ONE, "backup is one-time");
        assert!(set_names(&base, "..", &names(&[])).is_err());
        assert!(set_names(&base, "g1", &names(&[("Klingon", Some("x"))])).is_err());
    }

    #[test]
    fn names_ap_only_writes_loose_copy() {
        use std::io::Write;
        let base = std::env::temp_dir().join("ts-tools-names-ap");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let mut z = zip::ZipWriter::new(fs::File::create(base.join("R Scenarios.ap")).unwrap());
        z.start_file("Scenarios\\g2\\ScenarioProperties.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(ONE.as_bytes()).unwrap();
        z.finish().unwrap();
        let ap_before = fs::read(base.join("R Scenarios.ap")).unwrap();
        assert_eq!(read_names(&base, "g2").unwrap()["German"], "Nur Deutsch");
        set_names(&base, "g2", &names(&[("English", Some("Only EN"))])).unwrap();
        let loose = base.join("Scenarios").join("g2").join("ScenarioProperties.xml");
        assert!(loose.is_file() && !base.join("Scenarios/g2/ScenarioProperties.xml.bak").exists());
        assert_eq!(fs::read(base.join("R Scenarios.ap")).unwrap(), ap_before);
        let r = read_names(&base, "g2").unwrap();
        assert_eq!((r["English"].as_str(), r["German"].as_str()), ("Only EN", "Nur Deutsch"));
        assert!(read_names(&base, "nope").is_err());
    }

    #[test]
    fn multi_delete_and_standard() {
        let base = std::env::temp_dir().join("ts-tools-multi-test");
        let _ = fs::remove_dir_all(&base);
        for n in ["a", "b", "c"] {
            let dir = base.join("Scenarios").join(n);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("ScenarioProperties.xml"),
                "<cScenarioProperties><ScenarioClass d:type=\"cDeltaString\">eCareerScenarioClass</ScenarioClass></cScenarioProperties>",
            )
            .unwrap();
        }
        let sel = vec!["a".to_string(), "b".to_string(), "zz".to_string()];
        let r = make_standard_many(&base, &sel);
        assert_eq!(r[0].1.as_deref(), Ok("eCareerScenarioClass"));
        assert!(r[2].1.is_err());
        assert_eq!(crate::scenario_props::scenario_class(&fs::read_to_string(base.join("Scenarios/b/ScenarioProperties.xml")).unwrap()), crate::scenario_props::STANDARD);
        assert_eq!(crate::scenario_props::scenario_class(&fs::read_to_string(base.join("Scenarios/c/ScenarioProperties.xml")).unwrap()), "eCareerScenarioClass");
        let d = delete_scenarios(&base, &sel);
        assert!(d[0].1.is_ok() && d[1].1.is_ok() && d[2].1.is_err());
        assert!(!base.join("Scenarios/a").exists() && base.join("Scenarios/c").exists());
    }

    /// Real sandbox file (skipped if absent): all values parse, a round trip through apply_fields keeps the file identical.
    #[test]
    fn real_sandbox_file_roundtrip() {
        let Some(p) = crate::testenv::data_file("t1/RailWorks/Content/Routes/011a865e-0942-45c8-9771-940f3491a4b7/Scenarios/21e0870f-ae74-4b93-abbd-8f4e5bba8ee4/ScenarioProperties.xml") else { return };
        let Ok(bytes) = fs::read(p) else { return };
        let xml = String::from_utf8_lossy(&bytes).into_owned();
        let f = read_fields(&xml);
        assert_eq!(f.display_name, "Stoptrein Roermond - Maastricht Randwyck");
        assert_eq!((f.duration_mins, f.day, f.month, f.year), (50, 1, 7, 2010));
        assert_eq!(apply_fields(&xml, &f).unwrap(), xml);
        let mut g = f.clone();
        g.display_name = "Test & Name".into();
        let y = apply_fields(&xml, &g).unwrap();
        assert_eq!(read_fields(&y).display_name, "Test & Name");
        assert!(y.contains("<Dutch d:type=\"cDeltaString\"></Dutch>"));
        assert!(crate::scenario_props::check_properties(&y).is_empty());
    }
}
