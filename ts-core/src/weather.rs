//! Route weather: the `<WeatherBlueprint>` of `RouteProperties.xml` names one weather blueprint
//! (Provider, Product, `Weather\<name>.xml`). The weather dialog lets the user pick one
//! from `Assets\...\Weather`. Only loose weather files are listed (not those inside `.ap`).

use std::fs;
use std::io;
use std::path::Path;

use crate::error::{Error, Result};

/// One weather blueprint: provider, product and blueprint id (`Weather\Name.xml`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WeatherRef {
    pub provider: String,
    pub product: String,
    pub id: String,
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

/// Keeps the list of the scan of `assets` in `file`: the first line names the folder, then one blueprint per line.
pub fn save_list(file: &Path, assets: &Path, list: &[WeatherRef]) -> io::Result<()> {
    let mut out = format!("{}\n", assets.display());
    for w in list {
        out.push_str(&format!("{}\t{}\t{}\n", w.provider, w.product, w.id));
    }
    fs::write(file, out)
}

/// The list kept by [`save_list`]; `None` without a file or when it belongs to another `Assets` folder.
pub fn load_list(file: &Path, assets: &Path) -> Option<Vec<WeatherRef>> {
    let text = fs::read_to_string(file).ok()?;
    let mut lines = text.lines();
    if lines.next()? != assets.display().to_string() {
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
    Some(WeatherRef {
        provider: between(blk, "<Provider", "</Provider>")?.2.to_string(),
        product: between(blk, "<Product", "</Product>")?.2.to_string(),
        id: between(blk, "<BlueprintID", "</BlueprintID>")?.2.to_string(),
    })
}

/// `xml` with the weather blueprint replaced.
pub fn with_weather(xml: &str, w: &WeatherRef) -> Option<String> {
    let (a, b) = weather_block(xml)?;
    let mut blk = xml[a..b].to_string();
    for (tag, val) in [("Provider", &w.provider), ("Product", &w.product), ("BlueprintID", &w.id)] {
        let (s, e, _) = between(&blk, &format!("<{tag}"), &format!("</{tag}>"))?;
        blk.replace_range(s..e, val);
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

/// Like [`list_weather`], plus the weather files inside `.ap` archives that sit in a `Provider\Product`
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
    out.sort();
    out.dedup();
    out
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
    fn reads_and_replaces() {
        let w = route_weather(XML).unwrap();
        assert_eq!((w.provider.as_str(), w.product.as_str(), w.id.as_str()), ("DTG", "Academy", "Weather\\Cloudy.xml"));
        let new = with_weather(XML, &clear()).unwrap();
        assert_eq!(route_weather(&new).unwrap(), clear());
        assert!(new.ends_with("<Z/></a>"));
        assert!(with_weather("<a/>", &clear()).is_none());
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
