//! Small stand-alone tools of the main menu: Excel (`.xlsx`) output, open, `.ap` single file
//! extraction and search, Find MainContent.ap / Scenario.ap, Generate GUID, Set DCSV Precision, Add Route Thumbnail,
//! Route Template, Run RailWorks with a selected save.
//!
//! Behaviour not verified against a real RailWorks run.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};

fn err(m: impl Into<String>) -> Error {
    Error::Io(io::Error::other(m.into()))
}

// ---------------------------------------------------------------- Excel, open

fn column_name(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn is_plain_number(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty()
        && t.len() < 16
        && t.parse::<f64>().map(|v| v.is_finite()).unwrap_or(false)
        && !t.starts_with('+')
        && !(t.len() > 1 && t.starts_with('0') && !t.starts_with("0."))
        && !t.eq_ignore_ascii_case("nan")
        && !t.to_ascii_lowercase().contains(['e', 'i', 'n'])
}

/// Worksheet XML for the rows (plain numbers as numbers, the rest as inline strings).
pub fn sheet_xml(rows: &[Vec<String>]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    for (r, row) in rows.iter().enumerate() {
        out.push_str(&format!("<row r=\"{}\">", r + 1));
        for (c, cell) in row.iter().enumerate() {
            let at = format!("{}{}", column_name(c), r + 1);
            if cell.is_empty() {
                continue;
            }
            if is_plain_number(cell) {
                out.push_str(&format!("<c r=\"{at}\"><v>{}</v></c>", cell.trim()));
            } else {
                out.push_str(&format!("<c r=\"{at}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>", xml_escape(cell)));
            }
        }
        out.push_str("</row>");
    }
    out.push_str("</sheetData></worksheet>");
    out
}

/// Writes `rows` as a one-sheet Excel workbook.
pub fn write_xlsx(path: &Path, sheet_name: &str, rows: &[Vec<String>]) -> Result<()> {
    use zip::write::SimpleFileOptions;
    let name: String = sheet_name.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(31).collect();
    let name = if name.is_empty() { "Report".to_string() } else { name };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut zip = zip::ZipWriter::new(File::create(path)?);
    let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let parts: [(&str, String); 5] = [
        ("[Content_Types].xml", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>".into()),
        ("_rels/.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>".into()),
        ("xl/workbook.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"{}\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>", xml_escape(&name))),
        ("xl/_rels/workbook.xml.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>".into()),
        ("xl/worksheets/sheet1.xml", sheet_xml(rows)),
    ];
    for (n, body) in parts {
        zip.start_file(n, opt)?;
        zip.write_all(body.as_bytes())?;
    }
    zip.finish()?;
    Ok(())
}

/// Opens a file with its default program (`cmd /c start`).
pub fn open_default(path: &Path) -> Result<()> {
    if !path.exists() {
        return Err(err(format!("{} nicht gefunden", path.display())));
    }
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").arg("start").arg("").arg(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn()?;
    Ok(())
}

// ---------------------------------------------------------------- .ap archives

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApKind {
    All,
    MainContent,
    Scenario,
}

/// "Find all .AP / MainContent.ap / Scenario.ap files" below `root`. `Scenario` matches every `.ap` whose name
/// contains "scenario" (route packs ship `...Scenarios.ap`).
pub fn find_ap(root: &Path, kind: ApKind) -> Vec<PathBuf> {
    crate::tools::list_ap_files(root)
        .into_iter()
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            match kind {
                ApKind::All => true,
                ApKind::MainContent => n == "maincontent.ap",
                ApKind::Scenario => n.contains("scenario"),
            }
        })
        .collect()
}

/// Entries of the archives whose name contains `needle` (case-insensitive), at most `limit`: (archive, entry, size).
pub fn search_ap(aps: &[PathBuf], needle: &str, limit: usize) -> Vec<(PathBuf, String, u64)> {
    let needle = needle.to_ascii_lowercase();
    let mut out = Vec::new();
    for ap in aps {
        let Ok(entries) = crate::tools::list_ap_entries(ap) else { continue };
        for (name, size) in entries {
            if name.to_ascii_lowercase().contains(&needle) {
                out.push((ap.clone(), name, size));
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

/// Extracts one entry below `dest_dir`, keeping its folders. Returns the written file.
pub fn extract_ap_entry(ap: &Path, entry: &str, dest_dir: &Path) -> Result<PathBuf> {
    let mut zip = zip::ZipArchive::new(File::open(ap)?)?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let Ok(name) = file.name() else { continue };
        if name.replace('\\', "/").eq_ignore_ascii_case(&entry.replace('\\', "/")) {
            let rel: PathBuf = name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".." && !p.contains(':')).collect();
            let target = dest_dir.join(rel);
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&target, buf)?;
            return Ok(target);
        }
    }
    Err(err(format!("{entry} nicht in {}", ap.display())))
}

// ---------------------------------------------------------------- GUID

/// `count` new GUIDs; `braces`/`upper` select the spelling (`{..}` / upper case).
pub fn generate_guids(count: usize, braces: bool, upper: bool) -> Vec<String> {
    (0..count.clamp(1, 1000))
        .map(|_| {
            let g = crate::tools::new_route_id();
            let g = if upper { g.to_ascii_uppercase() } else { g };
            if braces { format!("{{{g}}}") } else { g }
        })
        .collect()
}

// ---------------------------------------------------------------- DCSV precision

/// Rounds every X/Y of a `.dcsv` to `decimals` places (default of the `0.0000` format: 4) and writes it
/// back as XML after a numbered backup. Returns the number of rows.
pub fn set_dcsv_precision(path: &Path, decimals: u32, serz: &Path, work: &Path) -> Result<usize> {
    let mut rows = crate::dcsv::read_dcsv_file(path, serz, work)?;
    let k = 10f64.powi(decimals.min(8) as i32);
    let round = |v: f32| ((v as f64 * k).round() / k) as f32;
    for r in &mut rows {
        r.x = round(r.x);
        r.y = round(r.y);
    }
    crate::editor::backup_numbered(path)?;
    fs::write(path, crate::dcsv::rows_to_dcsv(&rows))?;
    Ok(rows.len())
}

// ---------------------------------------------------------------- route thumbnail

const THUMB_XML_HEAD: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cHcTextureGroup xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\" d:id=\"32136776\">\n\t<Texture>\n\t\t<cHcTexture d:id=\"3807136\">\n\t\t\t<Width d:type=\"sUInt32\">256</Width>\n\t\t\t<Height d:type=\"sUInt32\">128</Height>\n\t\t\t<Name d:type=\"cDeltaString\">PreLoad\\NAME</Name>\n\t\t\t<Data>\n\t\t\t\t<cHcTextureData d:id=\"32138856\">\n\t\t\t\t\t<Mip>\n\t\t\t\t\t\t<cHcImageDx d:id=\"37749936\">\n\t\t\t\t\t\t\t<Format d:type=\"cDeltaString\">HC_IMAGE_FORMAT_COMPRESSED</Format>\n\t\t\t\t\t\t\t<IsSwizzled d:type=\"bool\">0</IsSwizzled>\n\t\t\t\t\t\t\t<Width d:type=\"sUInt16\">256</Width>\n\t\t\t\t\t\t\t<Height d:type=\"sUInt16\">128</Height>\n\t\t\t\t\t\t\t<d:blob d:size=\"16384\">00</d:blob>\n\t\t\t\t\t\t</cHcImageDx>\n\t\t\t\t\t</Mip>\n\t\t\t\t\t<TextureBlob/>\n\t\t\t\t\t<Palette>\n\t\t\t\t\t\t<d:nil/>\n\t\t\t\t\t</Palette>\n\t\t\t\t</cHcTextureData>\n\t\t\t</Data>\n\t\t</cHcTexture>\n\t</Texture>\n</cHcTextureGroup>\n";

/// Browse-filter choice of the thumbnail metadata: location tag and era tag (`eTrue` for the chosen ones).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    Africa,
    Asia,
    Australia,
    Europe,
    NorthAmerica,
    SouthAmerica,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Era {
    Modern,
    Historic,
    Heritage,
}

/// The route metadata blueprint (built from a caller-supplied template text).
pub fn route_metadata_xml(route_name: &str, route_guid: &str, texture_id: &str, location: Location, era: Era) -> String {
    let flag = |b: bool| if b { "eTrue" } else { "eFalse" };
    let tag = |n: &str, v: bool| format!("\t\t\t\t\t\t\t<{n} d:type=\"cDeltaString\">{}</{n}>\n", flag(v));
    let mut browse = String::new();
    for (n, v) in [
        ("Africa", location == Location::Africa),
        ("Asia", location == Location::Asia),
        ("Australia", location == Location::Australia),
        ("Europe", location == Location::Europe),
        ("NorthAmerica", location == Location::NorthAmerica),
        ("SouthAmerica", location == Location::SouthAmerica),
        ("Modern", era == Era::Modern),
        ("Historic", era == Era::Historic),
        ("Heritage", era == Era::Heritage),
    ] {
        browse.push_str(&tag(n, v));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cBlueprintLoader xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\">\n\t<Blueprint>\n\t\t<cMetadataBlueprint>\n\t\t\t<MetaData>\n\t\t\t\t<cMetadataBlueprint-cRouteMetaDataEntry d:id=\"{}\">\n\t\t\t\t\t<Name d:type=\"cDeltaString\">{}</Name>\n\t\t\t\t\t<BrowseFiltering>\n\t\t\t\t\t\t<cBrowseFiltering>\n{browse}\t\t\t\t\t\t\t<CustomTag/>\n\t\t\t\t\t\t</cBrowseFiltering>\n\t\t\t\t\t</BrowseFiltering>\n\t\t\t\t\t<ThumbnailTexture>\n\t\t\t\t\t\t<cMetadataBlueprint-cMetaDataThumbnailTexture>\n\t\t\t\t\t\t\t<ThumbnailTextureID d:type=\"cDeltaString\">{}</ThumbnailTextureID>\n\t\t\t\t\t\t\t<CoordsLeft d:type=\"sInt32\">0</CoordsLeft>\n\t\t\t\t\t\t\t<CoordsTop d:type=\"sInt32\">0</CoordsTop>\n\t\t\t\t\t\t\t<CoordsWidth d:type=\"sInt32\">-1</CoordsWidth>\n\t\t\t\t\t\t\t<CoordsHeight d:type=\"sInt32\">-1</CoordsHeight>\n\t\t\t\t\t\t</cMetadataBlueprint-cMetaDataThumbnailTexture>\n\t\t\t\t\t</ThumbnailTexture>\n\t\t\t\t\t<RouteGUID d:type=\"cDeltaString\">{}</RouteGUID>\n\t\t\t\t</cMetadataBlueprint-cRouteMetaDataEntry>\n\t\t\t</MetaData>\n\t\t</cMetadataBlueprint>\n\t</Blueprint>\n</cBlueprintLoader>\n",
        20000 + (route_guid.bytes().map(|b| b as u32).sum::<u32>() % 9000),
        xml_escape(route_name),
        xml_escape(texture_id),
        xml_escape(route_guid)
    )
}

/// "Add Route Thumbnail / Loading Picture": a 256x128 DXT1 `.dds` (6 mipmaps) becomes `<preload>\<name>.TgPcDx`, and
/// `<preload>\<meta_name>.bin` is the metadata blueprint that points the route GUID to it. `preload` is the route's
/// `Assets\<Provider>\<Product>\PreLoad` folder (the texture id is built from the two folder names above it).
#[allow(clippy::too_many_arguments)]
pub fn add_route_thumbnail(
    dds: &Path,
    preload: &Path,
    name: &str,
    meta_name: &str,
    route_name: &str,
    route_guid: &str,
    location: Location,
    era: Era,
    serz: &Path,
    work: &Path,
) -> Result<(PathBuf, PathBuf)> {
    let bad = |s: &str| s.is_empty() || s.contains(['\\', '/', ':', ' ']);
    if bad(name) || bad(meta_name) {
        return Err(err("Namen dürfen nicht leer sein und keine Leerzeichen oder Pfadzeichen enthalten"));
    }
    let mips = crate::textures::dds_to_mips(&fs::read(dds)?)?;
    let top = mips.first().ok_or_else(|| err("keine Mips"))?;
    if (top.width, top.height) != (256, 128) {
        return Err(err(format!("Das Bild muss 256*128 Pixel haben (ist {}*{})", top.width, top.height)));
    }
    fs::create_dir_all(work)?;
    fs::create_dir_all(preload)?;
    let tex_xml = crate::textures::xml_with_mips(&THUMB_XML_HEAD.replace("NAME", name), &mips)?;
    let tex_src = work.join("thumb.xml");
    fs::write(&tex_src, tex_xml)?;
    let tex_bin = work.join("thumb.bin");
    crate::editor::save_document(&tex_bin, &fs::read_to_string(&tex_src)?, serz, work)?;
    let tex_out = preload.join(format!("{name}.TgPcDx"));
    fs::copy(&tex_bin, &tex_out)?;
    let mut parts: Vec<String> = preload.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let id = match parts.iter().rposition(|p| p.eq_ignore_ascii_case("Assets")) {
        Some(i) => {
            parts.drain(..=i);
            format!("{}\\[00]{name}", parts.join("\\"))
        }
        None => format!("PreLoad\\[00]{name}"),
    };
    let meta_src = work.join("meta.bin");
    crate::editor::save_document(&meta_src, &route_metadata_xml(route_name, route_guid, &id, location, era), serz, work)?;
    let meta_out = preload.join(format!("{meta_name}.bin"));
    fs::copy(&meta_src, &meta_out)?;
    Ok((tex_out, meta_out))
}

// ---------------------------------------------------------------- route template


/// Route template blueprint XML. `us` picks the US weather/product variant. With `advanced` (18 values: provider,
/// product, blueprint id for spring/summer/autumn/winter sky, weather and terrain) the advanced template is used.
pub fn route_template_xml(name: &str, longitude: &str, latitude: &str, us: bool, advanced: Option<&[String; 18]>) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(err("Name fehlt"));
    }
    let num = |s: &str| s.trim().replace(',', ".").parse::<f64>().map(|v| v.to_string()).map_err(|_| err(format!("{s}: keine Zahl")));
    let (lon, lat) = (num(longitude)?, num(latitude)?);
    let variant = match advanced {
        Some(v) => crate::skeletons_route::RouteVariant::Advanced(v),
        None if us => crate::skeletons_route::RouteVariant::Us,
        None => crate::skeletons_route::RouteVariant::Eu,
    };
    Ok(crate::skeletons_route::delta_route(variant, name, &lon, &lat))
}

/// Labels of the six blueprints of the advanced route template, in the order of the 18 values
/// (provider, product, blueprint id each).
pub const ADVANCED_PARTS: [&str; 6] = ["Himmel Frühling", "Himmel Sommer", "Himmel Herbst", "Himmel Winter", "Wetter", "Gelände"];

/// The 18 values the simple template uses (the stock Kuju skies, weather and terrain; `us` picks the US weather and
/// terrain), as the starting point of the advanced dialog.
pub fn default_advanced(us: bool) -> [String; 18] {
    let core = "RailSimulatorCore";
    let (wp, wid, tp) = if us { ("RailSimulatorUS", "Weather\\US Weather 01.xml", "RailSimulatorUS") } else { (core, "Weather\\Default.xml", "RailSimulator") };
    let rows: [(&str, &str, &str); 6] = [
        ("Kuju", core, "TimeOfDay\\Core_Spring.xml"),
        ("Kuju", core, "TimeOfDay\\Core_Summer.xml"),
        ("Kuju", core, "TimeOfDay\\Core_Autumn.xml"),
        ("Kuju", core, "TimeOfDay\\Core_Winter.xml"),
        ("Kuju", wp, wid),
        ("Kuju", tp, "Environment\\Terrain\\Texturing.xml"),
    ];
    let mut v: [String; 18] = Default::default();
    for (i, (a, b, c)) in rows.iter().enumerate() {
        v[i * 3] = a.to_string();
        v[i * 3 + 1] = b.to_string();
        v[i * 3 + 2] = c.to_string();
    }
    v
}

/// Checks the 18 values before they are used: none may be empty. The error names the part and the field.
pub fn check_advanced(v: &[String; 18]) -> Result<()> {
    for (i, part) in ADVANCED_PARTS.iter().enumerate() {
        for (j, field) in ["Provider", "Product", "BlueprintID"].iter().enumerate() {
            if v[i * 3 + j].trim().is_empty() {
                return Err(err(format!("{part}: {field} fehlt")));
            }
        }
    }
    Ok(())
}

/// Writes the template as `<folder>\<name>.xml` (the `TemplateRoutes` folder). Returns the file.
pub fn write_route_template(folder: &Path, name: &str, xml: &str) -> Result<PathBuf> {
    if name.trim().is_empty() || name.contains(['\\', '/', ':']) {
        return Err(err("ungültiger Dateiname"));
    }
    fs::create_dir_all(folder)?;
    let out = folder.join(format!("{}.xml", name.trim()));
    fs::write(&out, xml)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn xlsx_is_a_zip_with_the_cells() {
        let p = std::env::temp_dir().join("ts-tools-small-test.xlsx");
        write_xlsx(&p, "A/B", &[vec!["Name".into(), "n".into()], vec!["x<y".into(), "12.5".into()], vec!["007".into()]]).unwrap();
        let mut z = zip::ZipArchive::new(File::open(&p).unwrap()).unwrap();
        let mut s = String::new();
        z.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut s).unwrap();
        assert!(s.contains("<c r=\"B2\"><v>12.5</v></c>") && s.contains("x&lt;y") && s.contains("t=\"inlineStr\"><is><t xml:space=\"preserve\">007"));
        let mut w = String::new();
        z.by_name("xl/workbook.xml").unwrap().read_to_string(&mut w).unwrap();
        assert!(w.contains("name=\"AB\""));
        let _ = fs::remove_file(p);
    }

    #[test]
    fn column_names() {
        assert_eq!((column_name(0), column_name(25), column_name(26), column_name(27)), ("A".into(), "Z".into(), "AA".into(), "AB".into()));
    }

    #[test]
    fn ap_find_search_extract() {
        let base = std::env::temp_dir().join("ts-tools-small-ap");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        for n in ["MainContent.ap", "XScenarios.ap", "Other.ap"] {
            let mut z = zip::ZipWriter::new(File::create(base.join(n)).unwrap());
            z.start_file("Dir/File.xml", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"<a/>").unwrap();
            z.finish().unwrap();
        }
        assert_eq!(find_ap(&base, ApKind::MainContent).len(), 1);
        assert_eq!(find_ap(&base, ApKind::Scenario).len(), 1);
        assert_eq!(find_ap(&base, ApKind::All).len(), 3);
        let hits = search_ap(&find_ap(&base, ApKind::All), "file.XML", 10);
        assert_eq!(hits.len(), 3);
        let out = extract_ap_entry(&hits[0].0, &hits[0].1, &base.join("out")).unwrap();
        assert_eq!(fs::read_to_string(out).unwrap(), "<a/>");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn guids_have_the_right_shape() {
        let g = generate_guids(3, true, true);
        assert_eq!(g.len(), 3);
        assert!(g[0].starts_with('{') && g[0].len() == 38 && g[0] == g[0].to_ascii_uppercase());
    }

    #[test]
    fn template_substitutes_everything() {
        let eu = route_template_xml("My <Route>", "5,5", "50.1", false, None).unwrap();
        assert!(eu.contains("My &lt;Route&gt;") && eu.contains(">5.5<") && !eu.contains("aaaaa") && eu.contains("Default.xml"));
        let us = route_template_xml("R", "1", "2", true, None).unwrap();
        assert!(us.contains("US Weather 01.xml"));
        let vals: [String; 18] = std::array::from_fn(|i| format!("v{i}"));
        let adv = route_template_xml("R", "1", "2", false, Some(&vals)).unwrap();
        assert!(adv.contains(">v0<") && adv.contains(">v17<") && !adv.contains("uuuuu") && !adv.contains("ddddd"));
        assert!(route_template_xml("", "1", "2", false, None).is_err());
        assert!(route_template_xml("R", "x", "2", false, None).is_err());
    }

    #[test]
    fn advanced_defaults_build_the_same_skeleton_values() {
        for us in [false, true] {
            let d = default_advanced(us);
            assert!(check_advanced(&d).is_ok());
            let simple = route_template_xml("R", "1", "2", us, None).unwrap();
            let adv = route_template_xml("R", "1", "2", us, Some(&d)).unwrap();
            for v in &d {
                assert!(simple.contains(&format!(">{v}<")) || v.is_empty(), "{v}");
                assert!(adv.contains(&format!(">{v}<")), "{v}");
            }
        }
        let mut d = default_advanced(false);
        d[13] = "  ".into();
        assert!(check_advanced(&d).unwrap_err().to_string().contains("Wetter: Product"));
    }

    #[test]
    fn metadata_marks_the_chosen_tags() {
        let m = route_metadata_xml("N", "g", "id", Location::Europe, Era::Modern);
        assert!(m.contains("<Europe d:type=\"cDeltaString\">eTrue</Europe>") && m.contains("<Asia d:type=\"cDeltaString\">eFalse</Asia>"));
        assert!(m.contains("<Modern d:type=\"cDeltaString\">eTrue") && m.contains("<RouteGUID d:type=\"cDeltaString\">g<"));
    }
}
