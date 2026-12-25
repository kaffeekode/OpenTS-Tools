//! Quick-Drive consists and consist fragments (`Assets\<Provider>\<Product>\PreLoad\*.bin`).
//!
//! The converted XML is a `cBlueprintLoader` with either a `cConsistBlueprint` (loco + wagons,
//! names, engine and consist type) or a `cConsistFragmentBlueprint` (a named run of wagons).
//! Each vehicle is a `cConsistEntry` with a blueprint reference and a `Flipped` flag.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use walkdir::WalkDir;

use crate::error::Result;
use crate::route::{extract_blueprints, fix_serz_text, BlueprintRef};
use crate::AssetIndex;

/// One vehicle of a consist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vehicle {
    pub blueprint: BlueprintRef,
    pub flipped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsistKind {
    Consist,
    Fragment,
}

#[derive(Debug, Clone)]
pub struct Consist {
    pub kind: ConsistKind,
    /// English display name (consist) or `Name` (fragment).
    pub name: String,
    pub loco_name: String,
    pub engine_type: String,
    pub consist_type: String,
    pub drivable: bool,
    pub vehicles: Vec<Vehicle>,
}

/// Body of the first `<tag ...>...</tag>` at or after `from`, and the position behind it.
fn element<'a>(xml: &'a str, tag: &str, from: usize) -> Option<(&'a str, usize)> {
    let mut at = from;
    loop {
        let open = xml[at..].find(&format!("<{tag}"))? + at;
        let after = open + tag.len() + 1;
        // `<cConsistEntry` must not match `<cConsistEntryX`.
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>' | b'/')) {
            at = after;
            continue;
        }
        let gt = xml[open..].find('>')? + open;
        if xml.as_bytes()[gt - 1] == b'/' {
            return Some(("", gt + 1));
        }
        let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
        return Some((&xml[gt + 1..end], end + tag.len() + 3));
    }
}

/// Resolves the five predefined XML entities and numeric character references.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';').filter(|n| *n <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let name = &tail[1..semi];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=semi]),
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

fn text_of(xml: &str, tag: &str) -> String {
    element(xml, tag, 0)
        .map(|(t, _)| unescape(&fix_serz_text(t.trim())))
        .unwrap_or_default()
}

/// Parses the converted XML of a consist or fragment.
pub fn parse_consist(xml: &str) -> Option<Consist> {
    let (kind, body) = if let Some((b, _)) = element(xml, "cConsistBlueprint", 0) {
        (ConsistKind::Consist, b)
    } else if let Some((b, _)) = element(xml, "cConsistFragmentBlueprint", 0) {
        (ConsistKind::Fragment, b)
    } else {
        return None;
    };
    let mut vehicles = Vec::new();
    let mut pos = 0;
    while let Some((entry, next)) = element(body, "cConsistEntry", pos) {
        pos = next;
        let blueprint = extract_blueprints(entry).ok()?.into_iter().next();
        if let Some(blueprint) = blueprint {
            vehicles.push(Vehicle { blueprint, flipped: text_of(entry, "Flipped") == "eTrue" });
        }
    }
    let english = |tag: &str| {
        element(body, tag, 0)
            .map(|(b, _)| text_of(b, "English"))
            .unwrap_or_default()
    };
    let name = match kind {
        ConsistKind::Consist => english("DisplayName"),
        ConsistKind::Fragment => text_of(body, "Name"),
    };
    Some(Consist {
        kind,
        name,
        loco_name: english("LocoName"),
        engine_type: text_of(body, "EngineType"),
        consist_type: text_of(body, "ConsistType"),
        drivable: text_of(body, "DrivableConsist") == "eTrue",
        vehicles,
    })
}

impl Consist {
    /// Vehicle blueprints that are not installed (compiled spelling accepted).
    pub fn missing(&self, index: &AssetIndex) -> Vec<String> {
        let list: Vec<BlueprintRef> = self.vehicles.iter().map(|v| v.blueprint.clone()).collect();
        crate::missing_blueprints(&list, index)
    }
}

/// Range of the body of the first `<tag ...>body</tag>` at or after `from`:
/// (body start, body end, position behind the closing tag). Self-closing tags have an empty body.
pub(crate) fn element_range(xml: &str, tag: &str, from: usize) -> Option<(usize, usize, usize)> {
    let mut at = from;
    loop {
        let open = xml[at..].find(&format!("<{tag}"))? + at;
        let after = open + tag.len() + 1;
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>' | b'/')) {
            at = after;
            continue;
        }
        let gt = xml[open..].find('>')? + open;
        if xml.as_bytes()[gt - 1] == b'/' {
            return Some((gt + 1, gt + 1, gt + 1));
        }
        let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
        return Some((gt + 1, end, end + tag.len() + 3));
    }
}

/// Escapes text for XML and re-encodes ANSI characters the way `serz64` expects them
/// (bytes 0x80 and up as U+FF00 + byte).
pub(crate) fn to_serz_text(text: &str) -> String {
    const CP1252_80_9F: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) >= 0xA0 && (c as u32) <= 0xFF => out.push(char::from_u32(0xFF00 + c as u32).unwrap_or(c)),
            c => match CP1252_80_9F.iter().position(|x| *x == c) {
                Some(i) => out.push(char::from_u32(0xFF80 + i as u32).unwrap_or(c)),
                None => out.push(c),
            },
        }
    }
    out
}

fn set_tag_text(xml: &mut String, tag: &str, value: &str) -> bool {
    let Some((start, end, _)) = element_range(xml, tag, 0) else { return false };
    xml.replace_range(start..end, &to_serz_text(value));
    true
}

/// Rewrites the converted XML of a consist or fragment with a new name and vehicle list.
/// Everything else of the file stays as it is. For a consist the name goes into every
/// language of `DisplayName`.
pub fn rebuild_xml(xml: &str, name: &str, vehicles: &[Vehicle]) -> Option<String> {
    let mut out = xml.to_string();
    // 1) Name.
    if let Some((bs, be, _)) = element_range(&out, "cConsistBlueprint", 0) {
        let _ = (bs, be);
        if let Some((ds, de, _)) = element_range(&out, "DisplayName", 0) {
            let mut block = out[ds..de].to_string();
            for lang in crate::routes::LANGUAGES {
                set_tag_text(&mut block, lang, name);
            }
            out.replace_range(ds..de, &block);
        }
    } else if element_range(&out, "cConsistFragmentBlueprint", 0).is_some() {
        set_tag_text(&mut out, "Name", name);
    } else {
        return None;
    }
    // 2) Vehicles: the plain `ConsistEntry` list.
    let (start, end, _) = element_range(&out, "ConsistEntry", 0)?;
    let mut list = String::new();
    for (i, v) in vehicles.iter().enumerate() {
        let b = &v.blueprint;
        list.push_str(&format!(
            "\n\t\t\t\t<cConsistEntry d:id=\"{}\">\n\t\t\t\t\t<BlueprintName>\n\t\t\t\t\t\t<iBlueprintLibrary-cAbsoluteBlueprintID>\n\t\t\t\t\t\t\t<BlueprintSetID>\n\t\t\t\t\t\t\t\t<iBlueprintLibrary-cBlueprintSetID>\n\t\t\t\t\t\t\t\t\t<Provider d:type=\"cDeltaString\">{}</Provider>\n\t\t\t\t\t\t\t\t\t<Product d:type=\"cDeltaString\">{}</Product>\n\t\t\t\t\t\t\t\t</iBlueprintLibrary-cBlueprintSetID>\n\t\t\t\t\t\t\t</BlueprintSetID>\n\t\t\t\t\t\t\t<BlueprintID d:type=\"cDeltaString\">{}</BlueprintID>\n\t\t\t\t\t\t</iBlueprintLibrary-cAbsoluteBlueprintID>\n\t\t\t\t\t</BlueprintName>\n\t\t\t\t\t<Flipped d:type=\"cDeltaString\">{}</Flipped>\n\t\t\t\t</cConsistEntry>",
            10_000 + i * 7,
            to_serz_text(&b.provider),
            to_serz_text(&b.product),
            to_serz_text(&b.id),
            if v.flipped { "eTrue" } else { "eFalse" }
        ));
    }
    list.push_str("\n\t\t\t");
    // A self-closing `<ConsistEntry/>` has no body to replace.
    if start == end && out[..start].ends_with("/>") {
        out.replace_range(start - 2..start, &format!(">{list}</ConsistEntry>"));
    } else {
        out.replace_range(start..end, &list);
    }
    Some(out)
}

/// Opens a consist file as XML text (cached conversion), rewrites it and saves it back as `.bin`
/// (with a one-time `.bak`).
pub fn save_consist(path: &Path, serz: &Path, work: &Path, name: &str, vehicles: &[Vehicle]) -> Result<()> {
    let xml = crate::editor::open_document(path, serz, work)?;
    let new = rebuild_xml(&xml, name, vehicles)
        .ok_or_else(|| crate::error::Error::Io(std::io::Error::other("keine Consist-Datei")))?;
    crate::editor::save_document(path, &new, serz, work)
}

/// The consist or fragment in the bytes of a file (loose or from an archive): the built-in reader, `serz64` only for
/// what that one cannot read. `None` = it could not be converted, `Some(None)` = it is neither.
pub(crate) fn consist_from_bytes(bytes: &[u8], serz: &Path, work: &Path) -> Option<Option<Consist>> {
    if !bytes.starts_with(b"SERZ") {
        return Some(parse_consist(&String::from_utf8_lossy(bytes)));
    }
    if let Ok(xml) = crate::serz_read::to_xml(bytes) {
        return Some(parse_consist(&xml));
    }
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let dir = work.join(format!("consist-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(&dir).ok()?;
    let file = dir.join("consist.bin");
    let xml = fs::write(&file, bytes).ok().and_then(|_| crate::editor::open_document(&file, serz, &dir).ok());
    let _ = fs::remove_dir_all(&dir);
    Some(parse_consist(&xml?))
}

/// One consist file found on disk.
#[derive(Debug, Clone)]
pub struct ConsistFile {
    pub path: PathBuf,
    pub consist: Consist,
    pub missing: Vec<String>,
}

/// Every `PreLoad` folder below `assets` (case-insensitive name), sorted.
pub fn find_preload_folders(assets: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = WalkDir::new(assets)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_dir() && e.file_name().to_string_lossy().eq_ignore_ascii_case("preload"))
        .map(|e| e.into_path())
        .collect();
    out.sort();
    out
}

/// Reads and checks every `.bin` consist/fragment directly in `folder` (see [`consist_from_bytes`]).
pub fn check_consists_in(
    folder: &Path,
    serz: &Path,
    index: &AssetIndex,
    cache: &Path,
) -> Result<Vec<ConsistFile>> {
    fs::create_dir_all(cache)?;
    let files: Vec<PathBuf> = fs::read_dir(folder)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e.eq_ignore_ascii_case("bin")).unwrap_or(false))
        .collect();
    let mut out: Vec<ConsistFile> = files
        .par_iter()
        .filter_map(|p| {
            let consist = consist_from_bytes(&fs::read(p).ok()?, serz, cache)??;
            let missing = consist.missing(index);
            Some(ConsistFile { path: p.clone(), consist, missing })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSIST: &str = r#"<cBlueprintLoader><Blueprint><cConsistBlueprint>
<ConsistEntry>
<cConsistEntry d:id="1"><BlueprintName><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>Loco\a.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintName><Flipped>eTrue</Flipped></cConsistEntry>
<cConsistEntry d:id="2"><BlueprintName><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>Wagon\w.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintName><Flipped>eFalse</Flipped></cConsistEntry>
<cConsistEntry d:id="3"><BlueprintName><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>Wagon\w.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintName><Flipped>eFalse</Flipped></cConsistEntry>
</ConsistEntry>
<LocoName><Localisation-cUserLocalisedString><English>Loco A</English></Localisation-cUserLocalisedString></LocoName>
<DisplayName><Localisation-cUserLocalisedString><English>Train A</English><German>Zug A</German></Localisation-cUserLocalisedString></DisplayName>
<EngineType>Electric</EngineType><DrivableConsist>eTrue</DrivableConsist><ConsistType>eConsistTypePassengerRegional</ConsistType>
</cConsistBlueprint></Blueprint></cBlueprintLoader>"#;

    #[test]
    fn parses_a_consist_with_duplicate_wagons_in_order() {
        let c = parse_consist(CONSIST).unwrap();
        assert_eq!(c.kind, ConsistKind::Consist);
        assert_eq!((c.name.as_str(), c.loco_name.as_str(), c.engine_type.as_str()), ("Train A", "Loco A", "Electric"));
        assert!(c.drivable);
        assert_eq!(c.vehicles.len(), 3);
        assert!(c.vehicles[0].flipped && !c.vehicles[1].flipped);
        assert_eq!(c.vehicles[1].blueprint, c.vehicles[2].blueprint);
    }

    #[test]
    fn parses_a_fragment_and_rejects_other_files() {
        let frag = "<cBlueprintLoader><Blueprint><cConsistFragmentBlueprint><Name>REX</Name><ConsistEntry></ConsistEntry></cConsistFragmentBlueprint></Blueprint></cBlueprintLoader>";
        let f = parse_consist(frag).unwrap();
        assert_eq!((f.kind, f.name.as_str(), f.vehicles.len()), (ConsistKind::Fragment, "REX", 0));
        assert!(parse_consist("<x/>").is_none());
    }

    #[test]
    fn rebuild_changes_name_and_vehicles_and_keeps_the_rest() {
        let mut c = parse_consist(CONSIST).unwrap();
        c.vehicles.remove(0);
        c.vehicles[0].flipped = true;
        c.vehicles.push(c.vehicles[0].clone());
        let xml = rebuild_xml(CONSIST, "Zug Ä & Co", &c.vehicles).unwrap();
        let back = parse_consist(&xml).unwrap();
        assert_eq!(back.vehicles, c.vehicles);
        assert_eq!(back.name, "Zug Ä & Co");
        assert_eq!(back.engine_type, "Electric");
        assert!(xml.contains("<German>Zug "));
        // The umlaut is written the way serz64 reads it.
        assert!(xml.contains('\u{ffc4}'));
    }

    #[test]
    fn rebuild_fills_an_empty_fragment() {
        let frag = "<cBlueprintLoader><Blueprint><cConsistFragmentBlueprint><Name>A</Name><ConsistEntry/></cConsistFragmentBlueprint></Blueprint></cBlueprintLoader>";
        let v = Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: "w.xml".into() }, flipped: false };
        let xml = rebuild_xml(frag, "B", &[v.clone()]).unwrap();
        let f = parse_consist(&xml).unwrap();
        assert_eq!((f.name.as_str(), f.vehicles.len()), ("B", 1));
    }
}
