//! Route markers from GPS formats to `.dcsv` rows (X = longitude, Y = latitude, Name).
//!
//! Supported: KML (`Placemark` with `name` and `Point/coordinates`), GPX (`wpt`, `rtept`, `trkpt`
//! with `lat`/`lon` and `name`), OziExplorer waypoint files (`.wpt`) and CSV (`name,lat,lon` or
//! `lon,lat,name`, see [`parse_markers_csv`]). The marker-set blueprint is written from typed
//! name/longitude/latitude ([`marker_set_blueprint`]).

use std::io;
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::dcsv::Row;
use crate::error::{Error, Result};

fn bad(msg: impl Into<String>) -> Error {
    Error::Io(io::Error::other(msg.into()))
}

/// KML: every `Placemark` that has a point.
pub fn parse_kml(xml: &str) -> Result<Vec<Row>> {
    let mut reader = Reader::from_str(xml);
    let (mut rows, mut buf) = (Vec::new(), Vec::new());
    let (mut in_placemark, mut name, mut coords) = (false, String::new(), String::new());
    let mut field: Option<&'static str> = None;
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                let n = e.local_name();
                match n.as_ref() {
                    "Placemark" => {
                        in_placemark = true;
                        name.clear();
                        coords.clear();
                    }
                    "name" if in_placemark && name.is_empty() => field = Some("name"),
                    "coordinates" if in_placemark => field = Some("coordinates"),
                    _ => {}
                }
            }
            Event::Text(t) => match field {
                Some("name") => name.push_str(t.into_inner().trim()),
                Some("coordinates") => coords.push_str(&t.into_inner()),
                _ => {}
            },
            Event::CData(t) => match field {
                Some("name") => name.push_str(t.into_inner().trim()),
                Some("coordinates") => coords.push_str(&t.into_inner()),
                _ => {}
            },
            Event::End(e) => {
                field = None;
                if e.local_name().as_ref() == "Placemark" && in_placemark {
                    in_placemark = false;
                    // The first `lon,lat[,alt]` tuple; a line or polygon is not a marker.
                    let first = coords.split_whitespace().next().unwrap_or("");
                    let mut it = first.split(',').map(|v| v.trim().parse::<f32>());
                    if let (Some(Ok(x)), Some(Ok(y))) = (it.next(), it.next()) {
                        rows.push(Row { x, y, name: name.clone() });
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(rows)
}

/// GPX: waypoints, route points and track points (`lat`, `lon`, optional `name`).
pub fn parse_gpx(xml: &str) -> Result<Vec<Row>> {
    let mut reader = Reader::from_str(xml);
    let (mut rows, mut buf) = (Vec::new(), Vec::new());
    let mut current: Option<(f32, f32, String)> = None;
    let mut in_name = false;
    loop {
        let ev = reader.read_event_into(&mut buf)?;
        match &ev {
            Event::Start(e) | Event::Empty(e) => {
                let n = e.local_name();
                if matches!(n.as_ref(), "wpt" | "rtept" | "trkpt") {
                    let (mut lat, mut lon) = (None, None);
                    for a in e.attributes().flatten() {
                        let v = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).unwrap_or_default().trim().parse::<f32>().ok();
                        match a.key.local_name().as_ref() {
                            "lat" => lat = v,
                            "lon" => lon = v,
                            _ => {}
                        }
                    }
                    if let (Some(lat), Some(lon)) = (lat, lon) {
                        current = Some((lon, lat, String::new()));
                    }
                    if matches!(ev, Event::Empty(_)) {
                        if let Some((x, y, name)) = current.take() {
                            rows.push(Row { x, y, name });
                        }
                    }
                } else if n.as_ref() == "name" && current.is_some() {
                    in_name = true;
                }
            }
            Event::Text(t) if in_name => {
                if let Some(c) = current.as_mut() {
                    c.2.push_str(t.clone().into_inner().trim());
                }
            }
            Event::End(e) => {
                let n = e.local_name();
                if n.as_ref() == "name" {
                    in_name = false;
                } else if matches!(n.as_ref(), "wpt" | "rtept" | "trkpt") {
                    if let Some((x, y, name)) = current.take() {
                        rows.push(Row { x, y, name });
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(rows)
}

/// OziExplorer waypoint file: four header lines, then
/// `number,name,latitude,longitude,...` per line.
pub fn parse_ozi_wpt(text: &str) -> Result<Vec<Row>> {
    if !text.trim_start().starts_with("OziExplorer Waypoint File") {
        return Err(bad("keine OziExplorer-.wpt-Datei"));
    }
    let mut rows = Vec::new();
    for line in text.lines().skip(4) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() < 4 {
            continue;
        }
        if let (Ok(lat), Ok(lon)) = (f[2].trim().parse::<f32>(), f[3].trim().parse::<f32>()) {
            rows.push(Row { x: lon, y: lat, name: f[1].trim().to_string() });
        }
    }
    Ok(rows)
}

/// CSV markers. The columns are found by the header (`name`, `lat`/`latitude`/`y`, `lon`/`lng`/
/// `longitude`/`x`); without a header the columns are `name,lat,lon`.
pub fn parse_markers_csv(text: &str) -> Result<Vec<Row>> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(first) = lines.next() else { return Ok(Vec::new()) };
    let head: Vec<String> = first.split(',').map(|s| s.trim().trim_matches('"').to_lowercase()).collect();
    let find = |names: &[&str]| head.iter().position(|h| names.contains(&h.as_str()));
    let (lat_i, lon_i, name_i, has_header) = match (find(&["lat", "latitude", "y"]), find(&["lon", "lng", "long", "longitude", "x"])) {
        (Some(la), Some(lo)) => (la, lo, find(&["name", "title", "label", "description"]), true),
        _ => (1, 2, Some(0), false),
    };
    let mut rows = Vec::new();
    let body: Vec<&str> = if has_header { lines.collect() } else { std::iter::once(first).chain(lines).collect() };
    for (n, line) in body.iter().enumerate() {
        let f: Vec<String> = line.split(',').map(|s| s.trim().trim_matches('"').to_string()).collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok());
        match (num(lon_i), num(lat_i)) {
            (Some(x), Some(y)) => rows.push(Row { x, y, name: name_i.and_then(|i| f.get(i).cloned()).unwrap_or_default() }),
            _ => return Err(bad(format!("Zeile {}: Länge/Breite fehlen oder sind keine Zahlen", n + 1 + has_header as usize))),
        }
    }
    Ok(rows)
}

/// Picks the parser by file extension (`kml`, `gpx`, `wpt`, `csv`).
pub fn read_markers(path: &Path) -> Result<Vec<Row>> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    match ext.as_str() {
        "kml" => parse_kml(&text),
        "gpx" => parse_gpx(&text),
        "wpt" => parse_ozi_wpt(&text),
        "csv" => parse_markers_csv(&text),
        other => Err(bad(format!("Dateityp .{other} wird nicht unterstützt (kml, gpx, wpt, csv)"))),
    }
}

/// Marker-set blueprint from a caller-supplied text template (`cGPSMarkerSetBlueprint`) (behaviour not verified). The template placeholders are `aaaa` display name (English, French,
/// Italian, German, Spanish), `bbbb` named-markers csv, `cccc` series-markers csv, `dddd`/`eeee`/`ffff`/`gggg`
/// series colour red/green/blue/alpha. The colours are replaced by the literal `0.0000` (the template's
/// `d:alt_encoding` attributes are left as they are); `bbbb` is filled for a Named file or `cccc` for a Series
/// file and the other is emptied; the caller passes the finished reference (e.g. `RouteName\RouteMarkers\Stations.csv`). `colour` (0..1
/// each) is our extension for colour sliders.
pub fn marker_set_blueprint_xml(template: &str, display_name: &str, named_csv: &str, series_csv: &str, colour: Option<[f32; 4]>) -> String {
    let esc = |s: &str| crate::consists::to_serz_text(s);
    let c = |i: usize| colour.map(|c| format!("{:.4}", c[i])).unwrap_or_else(|| "0.0000".to_string());
    template
        .replace("aaaa", &esc(display_name))
        .replace("bbbb", &esc(named_csv))
        .replace("cccc", &esc(series_csv))
        .replace("dddd", &c(0))
        .replace("eeee", &c(1))
        .replace("ffff", &c(2))
        .replace("gggg", &c(3))
}

/// Marker-set blueprint built by [`crate::skeletons::marker_set_blueprint`]; text arguments are plain (escaped here),
/// `colour` defaults to all zero like [`marker_set_blueprint_xml`].
pub fn marker_set_blueprint(display_name: &str, named_csv: &str, series_csv: &str, colour: Option<[f32; 4]>) -> String {
    let esc = |s: &str| crate::consists::to_serz_text(s);
    crate::skeletons::marker_set_blueprint(&esc(display_name), &esc(named_csv), &esc(series_csv), colour.unwrap_or([0.0; 4]))
}

/// Names of the track markers (`Network-cTrackMarkerProperty`) stored in a converted
/// `ScenarioNetworkProperties.xml` (the "Available Markers" list of the scenario editor; reads
/// `Entity/cOwnedEntity/Component/Network-cTrackMarkerComponent/DisplayName`). In real files the name is the
/// English text of `LocalisedDisplayName` (checked on a real file); a plain `DisplayName` text is accepted too.
/// Empty names are skipped. Behaviour not verified against a real RailWorks run.
pub fn track_marker_names(xml: &str) -> Vec<String> {
    use crate::consists::element_range;
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some((s, e, next)) = element_range(xml, "Network-cTrackMarkerComponent", pos) {
        pos = next.max(pos + 1);
        let block = &xml[s..e];
        let name = element_range(block, "English", 0)
            .map(|(a, b, _)| block[a..b].trim().to_string())
            .or_else(|| element_range(block, "DisplayName", 0).map(|(a, b, _)| block[a..b].trim().to_string()))
            .unwrap_or_default();
        if !name.is_empty() {
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kml_gpx_wpt_csv_give_lon_lat_name() {
        let kml = "<kml><Document><Placemark><name>Bemelen</name><Point><coordinates>5.76496,50.84173,0</coordinates></Point></Placemark><Placemark><name>Line</name><LineString><coordinates>1,2,0 3,4,0</coordinates></LineString></Placemark></Document></kml>";
        let rows = parse_kml(kml).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].x, rows[0].y, rows[0].name.as_str()), (5.76496, 50.84173, "Bemelen"));
        let gpx = r#"<gpx><wpt lat="50.84173" lon="5.76496"><name>Bemelen</name></wpt><trkseg><trkpt lat="1.5" lon="2.5"/></trkseg></gpx>"#;
        let g = parse_gpx(gpx).unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].x, g[0].y, g[0].name.as_str()), (5.76496, 50.84173, "Bemelen"));
        assert_eq!((g[1].x, g[1].y), (2.5, 1.5));
        let wpt = "OziExplorer Waypoint File Version 1.1\nWGS 84\nReserved 2\nReserved 3\n1,Bunde,50.8967,5.7368,0,0\n";
        let w = parse_ozi_wpt(wpt).unwrap();
        assert_eq!((w[0].x, w[0].y, w[0].name.as_str()), (5.7368, 50.8967, "Bunde"));
        let a = parse_markers_csv("name,lat,lon\nBocholtz,50.81694,6.00572").unwrap();
        assert_eq!((a[0].x, a[0].y, a[0].name.as_str()), (6.00572, 50.81694, "Bocholtz"));
        let b = parse_markers_csv("Wijlre,50.83296,5.89814").unwrap();
        assert_eq!((b[0].x, b[0].y, b[0].name.as_str()), (5.89814, 50.83296, "Wijlre"));
        assert!(parse_markers_csv("a,b,c\nx,y,z").is_err());
        assert!(parse_ozi_wpt("nope").is_err());
    }

    #[test]
    fn marker_set_blueprint_and_track_markers() {
        let tpl = "<E>aaaa</E><N>bbbb</N><S>cccc</S><R>dddd</R><G>eeee</G><B>ffff</B><A>gggg</A>";
        let x = marker_set_blueprint_xml(tpl, "Sta & Co", "R\\RouteMarkers\\s.csv", "", None);
        assert_eq!(x, "<E>Sta &amp; Co</E><N>R\\RouteMarkers\\s.csv</N><S></S><R>0.0000</R><G>0.0000</G><B>0.0000</B><A>0.0000</A>");
        let y = marker_set_blueprint_xml(tpl, "x", "", "t.csv", Some([1.0, 0.5, 0.0, 1.0]));
        assert!(y.contains("<R>1.0000</R><G>0.5000</G><B>0.0000</B><A>1.0000</A>") && y.contains("<S>t.csv</S>"));
        let net = "<Property><Network-cTrackMarkerProperty><Entity><cOwnedEntity><Component><Network-cTrackMarkerComponent><LocalisedDisplayName><Localisation-cUserLocalisedString><English>Reading Approach</English><French></French></Localisation-cUserLocalisedString></LocalisedDisplayName></Network-cTrackMarkerComponent></Component></cOwnedEntity></Entity></Network-cTrackMarkerProperty></Property><Network-cTrackMarkerComponent><LocalisedDisplayName><English></English></LocalisedDisplayName></Network-cTrackMarkerComponent>";
        assert_eq!(track_marker_names(net), vec!["Reading Approach".to_string()]);
    }
}

/// Writes a marker set of a route: `<name>.dcsv` with the rows and `<name>.bin`, the blueprint that names it, both in
/// `<assets>\<provider>\<product>\RouteMarkers`. `colour` set = series markers (a line in that colour), else named
/// markers. Existing files are never overwritten.
#[allow(clippy::too_many_arguments)]
pub fn write_marker_set(assets: &Path, provider: &str, product: &str, name: &str, rows: &[Row], colour: Option<[f32; 4]>, serz: &Path, work: &Path) -> Result<std::path::PathBuf> {
    let plain = |s: &str| !s.is_empty() && !s.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) && !s.starts_with('.');
    let invalid = |m: String| Error::Io(io::Error::new(io::ErrorKind::InvalidInput, m));
    if ![provider, product, name].iter().all(|s| plain(s)) {
        return Err(invalid("Provider, Product und Name: nur einfache Namen".into()));
    }
    let product_dir = assets.join(provider).join(product);
    if !product_dir.is_dir() {
        return Err(invalid(format!("{} gibt es nicht", product_dir.display())));
    }
    let dir = product_dir.join("RouteMarkers");
    let (dcsv, bin) = (dir.join(format!("{name}.dcsv")), dir.join(format!("{name}.bin")));
    if let Some(p) = [&dcsv, &bin].into_iter().find(|p| p.exists()) {
        return Err(invalid(format!("{} gibt es schon", p.display())));
    }
    let reference = format!("{provider}\\{product}\\RouteMarkers\\{name}");
    let (named, series) = if colour.is_some() { ("", reference.as_str()) } else { (reference.as_str(), "") };
    let xml = marker_set_blueprint(name, named, series, colour);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&dcsv, crate::dcsv::rows_to_dcsv(rows))?;
    if let Err(e) = crate::editor::save_document(&bin, &xml, serz, work) {
        let _ = std::fs::remove_file(&dcsv);
        return Err(e);
    }
    Ok(bin)
}
