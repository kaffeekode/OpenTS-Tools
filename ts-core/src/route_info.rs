//! What a route's `RouteProperties.xml` says about the route (template, skies, weather, terrain, position), the
//! automatic health check of that file for the route list, and the list of all used assets with their tiles.

use std::collections::BTreeMap;
use std::io;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::content::ObjectHit;
use crate::weather::WeatherRef;

/// Provider, product and blueprint id, as the route file names them.
pub type BpRef = WeatherRef;

/// The parts of `RouteProperties.xml` shown in the route overview. Missing parts are `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteSummary {
    /// The route template blueprint (the route's own `BlueprintID`).
    pub template: Option<BpRef>,
    /// Spring, summer, autumn, winter.
    pub skies: [Option<BpRef>; 4],
    pub weather: Option<BpRef>,
    pub terrain: Option<BpRef>,
    pub map: Option<BpRef>,
    /// Origin of the map projection (`Lat`, `Long`).
    pub lat_long: Option<(f64, f64)>,
    /// UTM zone, e.g. `32U`.
    pub utm_zone: Option<String>,
    /// Number of Provider/Product pairs in the preload list.
    pub preloads: usize,
}

pub(crate) fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The text of the first `<tag ...>text</tag>` in `s` (attributes allowed, exact tag name).
fn text_of(s: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut from = 0;
    while let Some(i) = s[from..].find(&open) {
        let a = from + i + open.len();
        match s[a..].chars().next() {
            Some(' ' | '>' | '\t' | '\r' | '\n') => {
                let gt = s[a..].find('>')? + a;
                let end = s[gt + 1..].find(&format!("</{tag}>"))? + gt + 1;
                return Some(unescape(s[gt + 1..end].trim()));
            }
            _ => from = a,
        }
    }
    None
}

/// The blueprint reference inside `<tag>...</tag>` (the block of a sky, weather, terrain or map entry).
fn blueprint_in(xml: &str, tag: &str) -> Option<BpRef> {
    let open = format!("<{tag}>");
    let a = xml.find(&open)? + open.len();
    let b = xml[a..].find(&format!("</{tag}>"))? + a;
    bp_from(&xml[a..b])
}

fn bp_from(block: &str) -> Option<BpRef> {
    let provider = text_of(block, "Provider")?;
    let product = text_of(block, "Product")?;
    let id = text_of(block, "BlueprintID")?;
    if provider.is_empty() && product.is_empty() && id.is_empty() {
        return None;
    }
    Some(BpRef { provider, product, id })
}

/// Reads the summary from the text of a `RouteProperties.xml`.
pub fn parse_summary(xml: &str) -> RouteSummary {
    // the template is the route's own `<BlueprintID>` (no attributes, with the reference as child)
    let template = xml.find("<BlueprintID>").and_then(|a| {
        let rest = &xml[a + "<BlueprintID>".len()..];
        let close = "</iBlueprintLibrary-cAbsoluteBlueprintID>";
        let end = rest.find(close).map(|e| e + close.len()).unwrap_or(rest.len());
        bp_from(&rest[..end])
    });
    let skies = ["SpringSkyBlueprint", "SummerSkyBlueprint", "AutumnSkyBlueprint", "WinterSkyBlueprint"].map(|t| blueprint_in(xml, t));
    let lat_long = crate::tools::geo_position(xml);
    let utm_zone = match (text_of(xml, "ZoneNumber"), text_of(xml, "ZoneLetter")) {
        (Some(n), Some(l)) => Some(format!("{n}{l}")),
        _ => None,
    };
    let preloads = xml
        .find("<RBlueprintSetPreLoad>")
        .and_then(|a| xml[a..].find("</RBlueprintSetPreLoad>").map(|b| &xml[a..a + b]))
        .map(|blk| blk.matches("<iBlueprintLibrary-cBlueprintSetID").count())
        .unwrap_or(0);
    RouteSummary {
        template,
        skies,
        weather: blueprint_in(xml, "WeatherBlueprint"),
        terrain: blueprint_in(xml, "TerrainBlueprint"),
        map: blueprint_in(xml, "MapBlueprint"),
        lat_long,
        utm_zone,
        preloads,
    }
}

/// `Provider\Product\BlueprintID` as one line.
pub fn describe_bp(b: &BpRef) -> String {
    format!("{}\\{}\\{}", b.provider, b.product, b.id)
}

/// The four skies for a compact display: when all four exist and share one Provider/Product, that pair (once) and the
/// four ids; otherwise no pair and the four full descriptions. Entries are `(season index 0..3, text)`; missing skies
/// are left out.
pub fn sky_lines(skies: &[Option<BpRef>; 4]) -> (Option<String>, Vec<(usize, String)>) {
    let all: Vec<&BpRef> = skies.iter().flatten().collect();
    let common = all.len() == 4 && all.iter().all(|b| b.provider == all[0].provider && b.product == all[0].product);
    let lines = skies
        .iter()
        .enumerate()
        .filter_map(|(i, b)| b.as_ref().map(|b| (i, if common { b.id.clone() } else { describe_bp(b) })))
        .collect();
    (common.then(|| format!("{}\\{}", all[0].provider, all[0].product)), lines)
}

/// Tiles as text, at most `max` of them, then `+N`: `(1, 2), (3, 4) +5`.
pub fn tiles_text(tiles: &[(i32, i32)], max: usize) -> String {
    let mut s = tiles.iter().take(max).map(|(x, z)| format!("({x}, {z})")).collect::<Vec<_>>().join(", ");
    if tiles.len() > max {
        s.push_str(&format!(" +{}", tiles.len() - max));
    }
    s
}

/// Why a route's `RouteProperties.xml` is broken (the route list marks such routes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteProblem {
    /// Neither a loose file nor one in an `.ap` could be read (reason of the system).
    Unreadable(String),
    /// The file has no `<cRouteProperties>` element.
    NotRouteProperties,
    /// The XML is not well-formed (parser message).
    NotWellFormed(String),
    /// No `<ID>` block with the route's GUID.
    NoId,
}

/// Read-only health check of the text of a `RouteProperties.xml`; only things that make the game refuse the
/// route. Hints such as a missing `<BrowseFiltering>` (which almost no installed route has) are not problems here.
pub fn route_problems(xml: io::Result<String>) -> Vec<RouteProblem> {
    let xml = match xml {
        Ok(x) => x,
        Err(e) => return vec![RouteProblem::Unreadable(e.to_string())],
    };
    let mut out = Vec::new();
    if !xml.contains("<cRouteProperties") {
        out.push(RouteProblem::NotRouteProperties);
    }
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                out.push(RouteProblem::NotWellFormed(e.to_string()));
                break;
            }
        }
        buf.clear();
    }
    if !out.contains(&RouteProblem::NotRouteProperties) && !xml.contains("<ID>") {
        out.push(RouteProblem::NoId);
    }
    out
}

/// One asset of the "all used assets" list: how often it is placed and on which tiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedAsset {
    pub path: String,
    pub count: usize,
    /// Tiles `(x, z)` it stands on, sorted; objects without a position are not counted here.
    pub tiles: Vec<(i32, i32)>,
}

/// Groups the hits per asset path (sorted by path), with the sorted distinct tiles.
pub fn used_assets(hits: &[ObjectHit]) -> Vec<UsedAsset> {
    let mut map: BTreeMap<String, UsedAsset> = BTreeMap::new();
    for h in hits {
        let e = map.entry(h.path.to_lowercase()).or_insert_with(|| UsedAsset { path: h.path.clone(), count: 0, tiles: Vec::new() });
        e.count += 1;
        if let Some(p) = h.position {
            e.tiles.push((p.tile_x, p.tile_z));
        }
    }
    map.into_values()
        .map(|mut a| {
            a.tiles.sort_unstable();
            a.tiles.dedup();
            a
        })
        .collect()
}

/// The CSV header and one row per placed object (the format of the missing-with-position report plus nothing else).
pub const USED_CSV_HEADER: &str = "Path,Kind,TileX,TileZ,X,Z,File";

/// One CSV row per hit, sorted like the list.
pub fn used_csv_rows(hits: &[ObjectHit]) -> Vec<String> {
    hits.iter()
        .map(|h| match h.position {
            Some(q) => format!("{},{},{},{},{:.1},{:.1},{}", h.path.replace(',', " "), h.kind.label(), q.tile_x, q.tile_z, q.x, q.z, h.file),
            None => format!("{},{},,,,,{}", h.path.replace(',', " "), h.kind.label(), h.file),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::ItemKind;
    use crate::placements::Position;

    fn bp(p: &str, q: &str, id: &str) -> String {
        format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">{p}</Provider><Product d:type=\"cDeltaString\">{q}</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>")
    }

    fn xml() -> String {
        format!(
            "<cRouteProperties><ID><cGUID><DevString d:type=\"cDeltaString\">g</DevString></cGUID></ID><BlueprintID>{}</BlueprintID><Skies><cRouteBlueprint-sSkies><SpringSkyBlueprint>{}</SpringSkyBlueprint><SummerSkyBlueprint>{}</SummerSkyBlueprint><AutumnSkyBlueprint></AutumnSkyBlueprint></cRouteBlueprint-sSkies></Skies><WeatherBlueprint>{}</WeatherBlueprint><TerrainBlueprint>{}</TerrainBlueprint><sGeoPosition><Lat d:type=\"sFloat64\">52.97</Lat><Long d:type=\"sFloat64\">10.5</Long></sGeoPosition><ZoneNumber d:type=\"sInt32\">32</ZoneNumber><ZoneLetter d:type=\"cDeltaString\">U</ZoneLetter><RBlueprintSetPreLoad><iBlueprintLibrary-cBlueprintSetID d:id=\"1\"></iBlueprintLibrary-cBlueprintSetID><iBlueprintLibrary-cBlueprintSetID d:id=\"2\"></iBlueprintLibrary-cBlueprintSetID></RBlueprintSetPreLoad></cRouteProperties>",
            bp("RSC", "HH", "TemplateRoutes\\Line &amp; Co.xml"),
            bp("RSC", "HH", "TimeOfDay\\Spring.xml"),
            bp("RSC", "HH", "TimeOfDay\\Summer.xml"),
            bp("RSC", "HH", "Weather\\Clear.xml"),
            bp("RSC", "HH", "Environment\\Terrain\\T.xml"),
        )
    }

    #[test]
    fn reads_the_summary() {
        let s = parse_summary(&xml());
        let t = s.template.unwrap();
        assert_eq!((t.provider.as_str(), t.id.as_str()), ("RSC", "TemplateRoutes\\Line & Co.xml"));
        assert_eq!(s.skies[0].as_ref().unwrap().id, "TimeOfDay\\Spring.xml");
        assert_eq!(s.skies[1].as_ref().unwrap().id, "TimeOfDay\\Summer.xml");
        assert!(s.skies[2].is_none() && s.skies[3].is_none());
        assert_eq!(s.weather.unwrap().id, "Weather\\Clear.xml");
        assert_eq!(s.terrain.unwrap().id, "Environment\\Terrain\\T.xml");
        assert!(s.map.is_none());
        assert_eq!(s.lat_long, Some((52.97, 10.5)));
        assert_eq!(s.utm_zone.as_deref(), Some("32U"));
        assert_eq!(s.preloads, 2);
        assert_eq!(parse_summary("<x/>"), RouteSummary::default());
    }

    #[test]
    fn formats_skies_tiles_and_blueprints() {
        let b = |p: &str, id: &str| Some(BpRef { provider: p.into(), product: "Q".into(), id: id.into() });
        assert_eq!(describe_bp(&b("P", "x.xml").unwrap()), "P\\Q\\x.xml");
        let same = [b("P", "a"), b("P", "b"), b("P", "c"), b("P", "d")];
        let (set, lines) = sky_lines(&same);
        assert_eq!(set.as_deref(), Some("P\\Q"));
        assert_eq!(lines, vec![(0, "a".to_string()), (1, "b".into()), (2, "c".into()), (3, "d".into())]);
        let mixed = [b("P", "a"), b("X", "b"), None, b("P", "d")];
        let (set, lines) = sky_lines(&mixed);
        assert!(set.is_none());
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], (1, "X\\Q\\b".to_string()));
        assert_eq!(sky_lines(&Default::default()), (None, Vec::new()));
        assert_eq!(tiles_text(&[(1, 2), (3, -4), (5, 6)], 2), "(1, 2), (3, -4) +1");
        assert_eq!(tiles_text(&[], 2), "");
    }

    #[test]
    fn finds_broken_files_only() {
        assert!(route_problems(Ok(xml())).is_empty());
        assert!(matches!(route_problems(Err(io::Error::other("weg")))[..], [RouteProblem::Unreadable(_)]));
        assert_eq!(route_problems(Ok("<a><ID/></a>".into())), vec![RouteProblem::NotRouteProperties]);
        assert!(matches!(route_problems(Ok("<cRouteProperties><ID></cRouteProperties>".into()))[..], [RouteProblem::NotWellFormed(_)]));
        assert_eq!(route_problems(Ok("<cRouteProperties></cRouteProperties>".into())), vec![RouteProblem::NoId]);
        // no BrowseFiltering etc.: only a hint elsewhere, not a problem
        assert!(!xml().contains("BrowseFiltering"));
    }

    #[test]
    fn groups_used_assets_by_path() {
        let h = |p: &str, tile: Option<(i32, i32)>| ObjectHit {
            path: p.into(),
            position: tile.map(|(x, z)| Position { tile_x: x, tile_z: z, x: 1.0, z: 2.0 }),
            file: "t.bin".into(),
            kind: ItemKind::Scenery,
        };
        let hits = vec![h("B\\b.xml", Some((1, 2))), h("A\\a.xml", None), h("B\\b.xml", Some((1, 2))), h("b\\B.xml", Some((0, 5)))];
        let u = used_assets(&hits);
        assert_eq!(u.len(), 2);
        assert_eq!((u[0].path.as_str(), u[0].count, u[0].tiles.len()), ("A\\a.xml", 1, 0));
        assert_eq!((u[1].count, u[1].tiles.clone()), (3, vec![(0, 5), (1, 2)]));
        let rows = used_csv_rows(&hits);
        assert_eq!(rows[0], "B\\b.xml,Scenery Item,1,2,1.0,2.0,t.bin");
        assert_eq!(rows[1], "A\\a.xml,Scenery Item,,,,,t.bin");
    }

    /// Opt-in: every installed route is healthy and most have the template, four skies, weather and terrain.
    #[test]
    fn real_routes_are_healthy() {
        let Some(rw) = crate::testenv::railworks() else { return };
        let routes = crate::routes::list_routes(&rw);
        assert!(!routes.is_empty());
        let (mut full, mut bad) = (0, Vec::new());
        for r in &routes {
            let xml = crate::routes::read_route_xml(&r.route_file);
            let p = route_problems(xml.as_ref().map(|s| s.clone()).map_err(|e| io::Error::new(e.kind(), e.to_string())));
            if !p.is_empty() {
                bad.push((r.folder.clone(), p));
            }
            if let Ok(x) = xml {
                let s = parse_summary(&x);
                if s.template.is_some() && s.skies.iter().all(Option::is_some) && s.weather.is_some() && s.terrain.is_some() {
                    full += 1;
                }
            }
        }
        eprintln!("routes: {}, with full summary: {full}, flagged: {bad:?}", routes.len());
        assert!(bad.is_empty(), "{bad:?}");
        assert!(full * 2 > routes.len());
    }
}
