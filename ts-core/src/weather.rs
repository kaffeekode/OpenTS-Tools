//! Route weather: the `<WeatherBlueprint>` of `RouteProperties.xml` names one weather blueprint
//! (Provider, Product, `Weather\<name>.xml`). The weather dialog lets the user pick one
//! from `Assets\...\Weather`. Only loose weather files are listed (not those inside `.ap`).

use std::fs;
use std::io;
use std::path::Path;

use crate::error::{Error, Result};
use crate::route_info::unescape;

/// One weather blueprint: provider, product and blueprint id (`Weather\Name.xml`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WeatherRef {
    pub provider: String,
    pub product: String,
    pub id: String,
}

/// Lower case, `\` as separator, without the `.xml`/`.bin` ending.
fn plain(path: &str) -> String {
    let mut s = path.to_lowercase().replace('/', "\\");
    if s.ends_with(".xml") || s.ends_with(".bin") {
        s.truncate(s.len() - 4);
    }
    s
}

impl WeatherRef {
    /// File name of the blueprint without folder and ending.
    pub fn name(&self) -> &str {
        let file = self.id.rsplit(['\\', '/']).next().unwrap_or_default();
        match file.len().checked_sub(4).and_then(|i| file.split_at_checked(i)) {
            Some((stem, ext)) if ext.eq_ignore_ascii_case(".xml") || ext.eq_ignore_ascii_case(".bin") => stem,
            _ => file,
        }
    }

    /// `Provider\Product\Weather\Name.xml`.
    pub fn path(&self) -> String {
        format!("{}\\{}\\{}", self.provider, self.product, self.id)
    }

    /// The same blueprint: case, separators and `.xml`/`.bin` do not matter.
    pub fn same(&self, other: &WeatherRef) -> bool {
        plain(&self.path()) == plain(&other.path())
    }

    /// Whether the search text finds this weather. A text with `\` or `/` or ending in `.xml`/`.bin` is a path or
    /// a part of one (everything up to an `Assets` folder is ignored); anything else is a list of words that must
    /// all be in "provider · name product".
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().trim_matches('"').trim().to_lowercase();
        let whole_name = query.ends_with(".xml") || query.ends_with(".bin");
        if whole_name || query.contains(['\\', '/']) {
            let query = plain(&query);
            let mut parts: Vec<&str> = query.split('\\').map(str::trim).filter(|p| !matches!(*p, "" | "..." | "…")).collect();
            if let Some(at) = parts.iter().rposition(|p| *p == "assets") {
                parts.drain(..=at);
            }
            let mut wanted = parts.join("\\");
            // `Provider\Product\` must not find `Product2`
            if query.ends_with('\\') && !wanted.is_empty() {
                wanted.push('\\');
            }
            let path = plain(&self.path());
            // a file name with its ending is meant exactly: `Rain.xml` is neither `Rain 2` nor `Heavy Rain`
            return if whole_name { format!("\\{path}").ends_with(&format!("\\{wanted}")) } else { path.contains(&wanted) };
        }
        let text = format!("{} · {} {}", self.provider, self.name(), self.product).to_lowercase();
        query.split_whitespace().all(|w| text.contains(w))
    }
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<(usize, usize, &'a str)> {
    let a = s.find(open)?;
    let gt = s[a..].find('>')? + a + 1;
    let b = s[gt..].find(close)? + gt;
    Some((gt, b, &s[gt..b]))
}

fn weather_block(xml: &str) -> Option<(usize, usize)> {
    let a = xml.find("<WeatherBlueprint>")?;
    let b = xml[a..].find("</WeatherBlueprint>")? + a;
    Some((a, b))
}

/// Marks the kept list's format; a list without it is read again (older ones lack the packed weathers).
const LIST_FORMAT: &str = "weather-list 2";

/// Keeps the list of the scan of `assets` in `file`: the first line names the folder, then one blueprint per line.
pub fn save_list(file: &Path, assets: &Path, list: &[WeatherRef]) -> io::Result<()> {
    let mut out = format!("{LIST_FORMAT}\t{}\n", assets.display());
    for w in list {
        out.push_str(&format!("{}\t{}\t{}\n", w.provider, w.product, w.id));
    }
    fs::write(file, out)
}

/// The list kept by [`save_list`]; `None` without a file or when it belongs to another `Assets` folder.
pub fn load_list(file: &Path, assets: &Path) -> Option<Vec<WeatherRef>> {
    let text = fs::read_to_string(file).ok()?;
    let mut lines = text.lines();
    if lines.next()? != format!("{LIST_FORMAT}\t{}", assets.display()) {
        return None;
    }
    Some(
        lines
            .filter_map(|l| {
                let mut p = l.split('\t');
                Some(WeatherRef { provider: p.next()?.into(), product: p.next()?.into(), id: p.next()?.into() })
            })
            .collect(),
    )
}

/// The weather blueprint named in a `RouteProperties.xml`.
pub fn route_weather(xml: &str) -> Option<WeatherRef> {
    let (a, b) = weather_block(xml)?;
    let blk = &xml[a..b];
    let text = |tag: &str| Some(unescape(between(blk, &format!("<{tag}"), &format!("</{tag}>"))?.2));
    Some(WeatherRef { provider: text("Provider")?, product: text("Product")?, id: text("BlueprintID")? })
}

/// `xml` with the weather blueprint replaced.
pub fn with_weather(xml: &str, w: &WeatherRef) -> Option<String> {
    let (a, b) = weather_block(xml)?;
    let mut blk = xml[a..b].to_string();
    for (tag, val) in [("Provider", &w.provider), ("Product", &w.product), ("BlueprintID", &w.id)] {
        let (s, e, _) = between(&blk, &format!("<{tag}"), &format!("</{tag}>"))?;
        blk.replace_range(s..e, &val.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
    }
    Some(format!("{}{}{}", &xml[..a], blk, &xml[b..]))
}

/// Weather blueprints found as loose files below `assets`: every `Weather` folder that is a direct
/// child of a `Provider\Product` folder, by file stem (`.xml` or `.bin`).
pub fn list_weather(assets: &Path) -> Vec<WeatherRef> {
    let mut out = Vec::new();
    for prov in fs::read_dir(assets).into_iter().flatten().flatten() {
        for prod in fs::read_dir(prov.path()).into_iter().flatten().flatten() {
            let dir = prod.path().join("Weather");
            for f in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = f.path();
                let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if ext != "xml" && ext != "bin" {
                    continue;
                }
                let Some(stem) = p.file_stem() else { continue };
                out.push(WeatherRef {
                    provider: prov.file_name().to_string_lossy().to_string(),
                    product: prod.file_name().to_string_lossy().to_string(),
                    id: format!("Weather\\{}.xml", stem.to_string_lossy()),
                });
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Like [`list_weather`], plus the weathers packed in a product's `Blueprints.pak` and the files inside `.ap` archives that sit in a `Provider\Product`
/// folder (entries are relative to the archive's folder). Slower: every archive is opened.
pub fn list_weather_with_archives(assets: &Path) -> Vec<WeatherRef> {
    let mut out = list_weather(assets);
    for ap in crate::tools::list_ap_files(assets) {
        let Some(product_dir) = ap.parent() else { continue };
        let Ok(rel) = product_dir.strip_prefix(assets) else { continue };
        let comps: Vec<_> = rel.components().collect();
        if comps.len() != 2 {
            continue;
        }
        let provider = comps[0].as_os_str().to_string_lossy().to_string();
        let product = comps[1].as_os_str().to_string_lossy().to_string();
        let Ok(entries) = crate::tools::list_ap_entries(&ap) else { continue };
        for (name, _) in entries {
            let parts: Vec<&str> = name.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
            if parts.len() != 2 || !parts[0].eq_ignore_ascii_case("weather") {
                continue;
            }
            let lower = parts[1].to_ascii_lowercase();
            let Some(stem) = lower.strip_suffix(".xml").or_else(|| lower.strip_suffix(".bin")) else { continue };
            let stem = &parts[1][..stem.len()];
            out.push(WeatherRef { provider: provider.clone(), product: product.clone(), id: format!("Weather\\{stem}.xml") });
        }
    }
    for provider in fs::read_dir(assets).into_iter().flatten().flatten() {
        for product in fs::read_dir(provider.path()).into_iter().flatten().flatten() {
            let Ok(names) = pak_names(&product.path().join("Blueprints.pak")) else { continue };
            for name in names {
                let parts: Vec<&str> = name.split(['/', '\\']).collect();
                if parts.len() != 2 || !parts[0].eq_ignore_ascii_case("weather") {
                    continue;
                }
                let Some((stem, ext)) = parts[1].rsplit_once('.') else { continue };
                if !ext.eq_ignore_ascii_case("xml") && !ext.eq_ignore_ascii_case("bin") {
                    continue;
                }
                out.push(WeatherRef {
                    provider: provider.file_name().to_string_lossy().to_string(),
                    product: product.file_name().to_string_lossy().to_string(),
                    id: format!("Weather\\{stem}.xml"),
                });
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A name of a `.pak` entry: UTF-8 or, in older ones, a single byte per character (Latin-1 covers the umlauts).
fn entry_name(b: &[u8]) -> String {
    std::str::from_utf8(b).map_or_else(|_| b.iter().map(|&c| char::from(c)).collect(), str::to_string)
}

/// The entry names of a `Blueprints.pak`, the packed blueprints of a product: a 20 byte header (`2ULB`, version 1,
/// entry count, file length), then 24 bytes per entry (name length, name offset, data length, data offset, time).
/// Only this table and the names are read.
fn pak_names(path: &Path) -> io::Result<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a Blueprints.pak");
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = [0u8; 20];
    file.read_exact(&mut head)?;
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let size = u64::from(u32_at(&head, 8)) * 24;
    if &head[..4] != b"2ULB" || u32_at(&head, 4) != 1 || size > len {
        return Err(bad());
    }
    let mut table = vec![0; size as usize];
    file.read_exact(&mut table)?;
    // the names lie next to each other: read them in one go, not one by one
    let spans: Vec<(u64, u64)> = table.chunks_exact(24).map(|e| (u64::from(u32_at(e, 4)), u64::from(u32_at(e, 0)))).collect();
    let start = spans.iter().map(|s| s.0).min().unwrap_or(0);
    let end = spans.iter().map(|s| s.0 + s.1).max().unwrap_or(0);
    if end > len || end - start > 32 << 20 {
        return Err(bad());
    }
    let mut blob = vec![0; (end - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut blob)?;
    let names = spans.iter().map(|&(at, n)| entry_name(&blob[(at - start) as usize..(at - start + n) as usize])).collect();
    Ok(names)
}

/// Sets the weather of a loose route (one-time `RouteProperties.xml.bak`, `.MD5` deleted).
/// Returns the previous weather.
pub fn set_route_weather(route_dir: &Path, w: &WeatherRef) -> Result<Option<WeatherRef>> {
    let err = |m: &str| Error::Io(io::Error::other(m.to_string()));
    let path = route_dir.join("RouteProperties.xml");
    let xml = String::from_utf8_lossy(&fs::read(&path)?).into_owned();
    let old = route_weather(&xml);
    let new = with_weather(&xml, w).ok_or_else(|| err("kein <WeatherBlueprint> in RouteProperties.xml"))?;
    let bak = path.with_extension("xml.bak");
    if !bak.exists() {
        fs::copy(&path, &bak)?;
    }
    fs::write(&path, new)?;
    let md5 = path.with_extension("xml.MD5");
    if md5.is_file() {
        fs::remove_file(md5)?;
    }
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<a><WeatherBlueprint><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type="cDeltaString">DTG</Provider><Product d:type="cDeltaString">Academy</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type="cDeltaString">Weather\Cloudy.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></WeatherBlueprint><Z/></a>"#;

    fn clear() -> WeatherRef {
        WeatherRef { provider: "Kuju".into(), product: "RailSimulatorCore".into(), id: "Weather\\RW_Clear.xml".into() }
    }

    #[test]
    fn the_kept_list_belongs_to_one_assets_folder() {
        let file = std::env::temp_dir().join(format!("ts-weather-list-{}.txt", std::process::id()));
        let list = vec![WeatherRef { provider: "DTG".into(), product: "Academy".into(), id: "Weather\\Cloudy.xml".into() }];
        save_list(&file, Path::new("A"), &list).unwrap();
        assert_eq!(load_list(&file, Path::new("A")), Some(list));
        assert_eq!(load_list(&file, Path::new("B")), None);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(load_list(&file, Path::new("A")), None);
    }

    #[test]
    fn lists_the_weathers_of_a_packed_blueprint_file() {
        let assets = std::env::temp_dir().join(format!("ts-weather-pak-{}", std::process::id()));
        let product = assets.join("Acme").join("Line");
        fs::create_dir_all(&product).unwrap();
        let names = ["Weather\\Packed Fog.bin", "Weather\\Deeper\\No.bin", "Scenery\\Tree.bin"];
        let mut at = 20 + 24 * names.len();
        let (mut table, mut blob) = (Vec::<u8>::new(), Vec::<u8>::new());
        for n in names {
            for v in [n.len(), at, 0, 0, 0, 0] {
                table.extend((v as u32).to_le_bytes());
            }
            blob.extend(n.as_bytes());
            at += n.len();
        }
        let mut pak = b"2ULB".to_vec();
        for v in [1, names.len(), at, 0] {
            pak.extend((v as u32).to_le_bytes());
        }
        pak.extend(table);
        pak.extend(blob);
        fs::write(product.join("Blueprints.pak"), &pak).unwrap();
        let found = list_weather_with_archives(&assets);
        assert_eq!(found, vec![WeatherRef { provider: "Acme".into(), product: "Line".into(), id: "Weather\\Packed Fog.xml".into() }]);
        // cut off: ignored, no panic
        fs::write(product.join("Blueprints.pak"), &pak[..50]).unwrap();
        assert!(list_weather_with_archives(&assets).is_empty());
        fs::remove_dir_all(&assets).unwrap();
    }

    #[test]
    fn entry_names_of_both_encodings() {
        assert_eq!(entry_name("Frühnebel".as_bytes()), "Frühnebel");
        assert_eq!(entry_name(b"Fr\xfchnebel"), "Frühnebel");
    }

    #[test]
    fn reads_and_replaces() {
        let w = route_weather(XML).unwrap();
        assert_eq!((w.provider.as_str(), w.product.as_str(), w.id.as_str()), ("DTG", "Academy", "Weather\\Cloudy.xml"));
        let new = with_weather(XML, &clear()).unwrap();
        assert_eq!(route_weather(&new).unwrap(), clear());
        assert!(new.ends_with("<Z/></a>"));
        assert!(with_weather("<a/>", &clear()).is_none());
    }

    fn weather(provider: &str, product: &str, name: &str) -> WeatherRef {
        WeatherRef { provider: provider.into(), product: product.into(), id: format!("Weather\\{name}.xml") }
    }

    #[test]
    fn a_pasted_path_finds_the_weather() {
        let w = weather("Acme Rail", "North Line", "Heavy Rain");
        for q in [
            r"Acme Rail\North Line\Weather\Heavy Rain.xml",
            "acme rail/north line/weather/heavy rain.bin",
            r#" "X:\Games\RailWorks\Assets\Acme Rail\North Line\Weather\Heavy Rain.bin" "#,
            r"...\Assets\ACME RAIL\North Line\Weather\Heavy Rain.xml",
            r"Assets\Acme Rail\",
            r"Acme Rail\North Line\",
            r"Acme Rail\North Line",
            r"North Line\Weather",
            r"\Weather\Heavy",
            "Heavy Rain.xml",
            r"Acme Rail / North Line / Weather\Heavy Rain.xml",
        ] {
            assert!(w.matches(q), "{q}");
        }
        for q in [r"Acme Rail\North\", r"Acme Rail\South Line", r"Other\North Line\Weather\Heavy Rain.xml", "Light Rain.xml", "Rain.xml", r"Acme Rail\North Line\Weather\Heavy.xml"] {
            assert!(!w.matches(q), "{q}");
        }
        assert!(!weather("Acme Rail", "North Line 2", "Heavy Rain").matches(r"Acme Rail\North Line\"));
    }

    #[test]
    fn the_word_search_still_works() {
        let w = weather("Acme Rail", "North Line", "Heavy Rain");
        for q in ["", "  ", "rain", "rain acme", "north heavy", "acme rail · heavy"] {
            assert!(w.matches(q), "{q}");
        }
        assert!(!w.matches("rain snow"));
        assert!(!w.matches("weather"));
    }

    #[test]
    fn the_same_weather_in_another_spelling() {
        let a = weather("Acme", "Line", "Rain");
        assert!(a.same(&WeatherRef { provider: "ACME".into(), product: "line".into(), id: "weather/rain.BIN".into() }));
        assert!(!a.same(&weather("Acme", "Line", "Rain2")));
        assert_eq!(a.name(), "Rain");
    }

    #[test]
    fn special_characters_are_escaped_in_the_file() {
        let w = weather("A & B", "<Line>", "Rain & Snow");
        let xml = with_weather(XML, &w).unwrap();
        assert!(xml.contains("A &amp; B") && xml.contains("&lt;Line&gt;"), "{xml}");
        assert_eq!(route_weather(&xml).unwrap(), w);
    }

    #[test]
    fn writes_with_backup_once() {
        let dir = std::env::temp_dir().join("ts-tools-weather-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("RouteProperties.xml"), XML).unwrap();
        fs::write(dir.join("RouteProperties.xml.MD5"), [1u8; 16]).unwrap();
        let old = set_route_weather(&dir, &clear()).unwrap().unwrap();
        assert_eq!(old.provider, "DTG");
        set_route_weather(&dir, &WeatherRef { id: "Weather\\X.xml".into(), ..clear() }).unwrap();
        assert_eq!(fs::read_to_string(dir.join("RouteProperties.xml.bak")).unwrap(), XML);
        assert!(!dir.join("RouteProperties.xml.MD5").exists());
        assert_eq!(route_weather(&fs::read_to_string(dir.join("RouteProperties.xml")).unwrap()).unwrap().id, "Weather\\X.xml");
    }
}

/// The weather of a loose scenario (`ScenarioProperties.xml`).
pub fn scenario_weather(route_dir: &Path, folder: &str) -> Option<WeatherRef> {
    let path = route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml");
    route_weather(&String::from_utf8_lossy(&fs::read(path).ok()?))
}

/// Sets the weather of a loose scenario in its `ScenarioProperties.xml` (one-time `.bak`, `.MD5` deleted).
/// Whether `Scenario.bin` also carries weather data is not known; only the properties file is changed.
pub fn set_scenario_weather(route_dir: &Path, folder: &str, w: &WeatherRef) -> Result<Option<WeatherRef>> {
    let err = |m: &str| Error::Io(io::Error::other(m.to_string()));
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(err("ungültiger Ordnername"));
    }
    let path = route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml");
    if !path.is_file() {
        return Err(err("ScenarioProperties.xml liegt nur in einer .ap-Datei (erst klonen oder entpacken)"));
    }
    let xml = String::from_utf8_lossy(&fs::read(&path)?).into_owned();
    let old = route_weather(&xml);
    let new = with_weather(&xml, w).ok_or_else(|| err("kein <WeatherBlueprint> in ScenarioProperties.xml"))?;
    let bak = path.with_extension("xml.bak");
    if !bak.exists() {
        fs::copy(&path, &bak)?;
    }
    fs::write(&path, new)?;
    let md5 = path.with_extension("xml.MD5");
    if md5.is_file() {
        fs::remove_file(md5)?;
    }
    Ok(old)
}

#[cfg(test)]
mod scenario_tests {
    use super::*;

    const XML: &str = r#"<a><WeatherBlueprint><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>DTG</Provider><Product>Academy</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>Weather\Cloudy.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></WeatherBlueprint><WeatherExtensionBlueprint></WeatherExtensionBlueprint></a>"#;

    #[test]
    fn sets_scenario_weather() {
        let dir = std::env::temp_dir().join("ts-tools-scen-weather-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Scenarios").join("s1")).unwrap();
        fs::write(dir.join("Scenarios").join("s1").join("ScenarioProperties.xml"), XML).unwrap();
        let clear = WeatherRef { provider: "Kuju".into(), product: "RailSimulatorCore".into(), id: "Weather\\RW_Clear.xml".into() };
        assert_eq!(scenario_weather(&dir, "s1").unwrap().id, "Weather\\Cloudy.xml");
        set_scenario_weather(&dir, "s1", &clear).unwrap();
        assert_eq!(scenario_weather(&dir, "s1").unwrap(), clear);
        assert!(dir.join("Scenarios").join("s1").join("ScenarioProperties.xml.bak").is_file());
        assert!(set_scenario_weather(&dir, "..", &clear).is_err());
        assert!(set_scenario_weather(&dir, "nope", &clear).is_err());
    }
}
