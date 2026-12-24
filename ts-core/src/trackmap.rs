//! The track of a route as a map: the ribbons of the track tiles (`Networks\Track Tiles`) and the
//! vehicles of a scenario on them. Read only; the tiles are converted into the work folder.
//!
//! A ribbon is a chain of curve parts (`cCurveStraight`, `cCurveArc`, `cCurveEasement`). Every part
//! starts at `StartPos` (world metres: tile index * 1024 + offset in the tile) with the unit tangent
//! `StartTangent`. Vehicles name a ribbon by its `DevString` and a distance (`Position`) from its start.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::content::{extract_archive_compiled, key_file_name, loose_compiled};
use crate::editor::convert_to_xml;
use crate::error::Result;
use crate::scenario_consists::{element, parse_scenario_consists};

/// Edge length of one route tile in metres.
const TILE: f64 = 1024.0;

/// Integration step of an easement (metres).
const EASEMENT_STEP: f64 = 2.0;

/// Platform markers of one station name this close (metres) belong to the same station.
const STATION_SPAN: f64 = 1500.0;

/// Curvatures below this are treated as straights.
const STRAIGHT_K: f64 = 1e-9;

/// Overshoot (metres) that a distance may have past the end of a ribbon and still count as its end.
const END_TOLERANCE: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Straight,
    Arc,
    Easement,
}

/// One curve part of a ribbon.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub kind: Kind,
    /// World position of the start (metres).
    pub start: (f64, f64),
    /// Unit tangent at the start.
    pub tangent: (f64, f64),
    /// Length along the track (metres).
    pub length: f64,
    /// Arc curvature `k` (1/m); 0 for straights and easements.
    pub curvature: f64,
    /// Arc direction `s` (+1 or -1).
    pub sign: f64,
    /// Easement only: `(Sharpness, L0, TraversalSign)` of the clothoid.
    pub clothoid: (f64, f64, f64),
}

impl Segment {
    /// The point `d` metres (0..=length) along this part.
    fn point(&self, d: f64) -> (f64, f64) {
        let ((sx, sz), (tx, tz)) = (self.start, self.tangent);
        match self.kind {
            Kind::Arc if self.curvature.abs() >= STRAIGHT_K => {
                // The arc turns towards the side that `sign` names; `n` is the normal on that side.
                let (k, s) = (self.curvature, self.sign);
                let a = k * d;
                let u = a.sin() / k;
                let v = (1.0 - a.cos()) / k;
                let (nx, nz) = (tz * s, -tx * s);
                (sx + tx * u + nx * v, sz + tz * u + nz * v)
            }
            // A clothoid: the heading turns by `sharpness * (L0*d + traversal*d*d/2)`, integrated in short steps.
            Kind::Easement => {
                let (sharp, l0, dir) = self.clothoid;
                let n = (d.abs() / EASEMENT_STEP).ceil().max(1.0) as usize;
                let h = d / n as f64;
                let (mut x, mut z) = (sx, sz);
                for i in 0..n {
                    let u = (i as f64 + 0.5) * h;
                    let (sin, cos) = (sharp * (l0 * u + dir * u * u / 2.0)).sin_cos();
                    x += h * (tx * cos + tz * self.sign * sin);
                    z += h * (tz * cos - tx * self.sign * sin);
                }
                (x, z)
            }
            _ => (sx + tx * d, sz + tz * d),
        }
    }
}

/// A chain of curve parts with the id (`DevString` of its GUID) that vehicles refer to.
#[derive(Debug, Clone, PartialEq)]
pub struct Ribbon {
    pub id: String,
    pub segments: Vec<Segment>,
}

impl Ribbon {
    /// Total length in metres.
    pub fn length(&self) -> f64 {
        self.segments.iter().map(|s| s.length).sum()
    }

    /// The point `d` metres from the start, or `None` when `d` lies outside the ribbon.
    pub fn point_at(&self, d: f64) -> Option<(f64, f64)> {
        if d < 0.0 || d > self.length() + END_TOLERANCE {
            return None;
        }
        let mut offset = 0.0;
        for seg in &self.segments {
            if d <= offset + seg.length {
                return Some(seg.point((d - offset).clamp(0.0, seg.length)));
            }
            offset += seg.length;
        }
        // only reached through the tolerance: the very end of the last part
        self.segments.last().map(|s| s.point(s.length))
    }

    /// The ribbon as points: arcs and easements at most `step` metres apart, straights by their ends.
    pub fn polyline(&self, step: f64) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        for (i, seg) in self.segments.iter().enumerate() {
            if i == 0 {
                out.push(seg.point(0.0));
            }
            let parts = match seg.kind {
                Kind::Arc | Kind::Easement => ((seg.length / step.max(0.1)).ceil() as usize).max(1),
                _ => 1,
            };
            for k in 1..=parts {
                out.push(seg.point(seg.length * k as f64 / parts as f64));
            }
        }
        out
    }

    /// Bounding box `[min x, min z, max x, max z]` in metres (arcs sampled every 2 m, so it holds the bulge).
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let mut bb: Option<[f64; 4]> = None;
        for (x, z) in self.polyline(2.0) {
            bb = Some(match bb {
                None => [x, z, x, z],
                Some([a, b, c, d]) => [a.min(x), b.min(z), c.max(x), d.max(z)],
            });
        }
        bb
    }
}

/// A vehicle's place on the track: the ribbon id and the metres from its start.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackPos {
    pub ribbon: String,
    pub meters: f64,
}

/// A consist of a scenario with the places of its vehicles.
#[derive(Debug, Clone, PartialEq)]
pub struct Train {
    /// Position of the consist in the file, starting at 1.
    pub index: usize,
    /// Start of the service (seconds after midnight) and where it goes; `None` for parked consists.
    pub start_secs: Option<f32>,
    pub destination: String,
    /// The service name of the driver (empty for parked consists).
    pub name: String,
    /// The driver is the player's.
    pub player: bool,
    /// Number of vehicles (`cOwnedEntity`), with or without a place.
    pub vehicles: usize,
    /// One place per vehicle that has a track follower.
    pub positions: Vec<TrackPos>,
}

/// All ribbons of a route. A ribbon id can occur in more than one tile, so ids map to a list.
#[derive(Debug, Default)]
pub struct TrackMap {
    pub ribbons: Vec<Ribbon>,
    pub by_id: HashMap<String, Vec<usize>>,
    /// Tiles that could not be converted and were left out.
    pub failed_tiles: usize,
    /// Named places of `Networks\Tracks.bin`: platforms, sidings and destinations.
    pub markers: Vec<Marker>,
}

impl TrackMap {
    pub fn new(ribbons: Vec<Ribbon>, failed_tiles: usize) -> TrackMap {
        let mut by_id: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, r) in ribbons.iter().enumerate() {
            // the all-zero GUID is what unset ribbons carry: several unrelated ones share it, so it never identifies one
            if r.id.chars().all(|c| c == '0' || c == '-') {
                continue;
            }
            by_id.entry(r.id.clone()).or_default().push(i);
        }
        TrackMap { ribbons, by_id, failed_tiles, markers: Vec::new() }
    }

    /// The world point of a vehicle place. With several ribbons of that id, the first that reaches the distance.
    pub fn point_of(&self, pos: &TrackPos) -> Option<(f64, f64)> {
        self.by_id.get(&pos.ribbon)?.iter().find_map(|&i| self.ribbons[i].point_at(pos.meters))
    }

    /// Bounding box of all ribbons `[min x, min z, max x, max z]`.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        self.ribbons.iter().filter_map(Ribbon::bounds).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    Platform,
    Siding,
    Destination,
}

/// A named place on the track (world metres).
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub name: String,
    pub kind: MarkerKind,
    pub at: (f64, f64),
}

/// The named markers of a converted `Tracks.bin`, each name once per place.
pub fn parse_markers(tracks_xml: &str) -> Vec<Marker> {
    let mut seen: HashSet<(String, i64, i64)> = HashSet::new();
    let mut out = Vec::new();
    for property in elements(tracks_xml, "Network-cTrackMarkerProperty") {
        for entity in elements(property, "cOwnedEntity") {
            let kind = if entity.contains("Platform marker.xml") {
                MarkerKind::Platform
            } else if entity.contains("Siding marker.xml") {
                MarkerKind::Siding
            } else if entity.contains("Destination marker.xml") {
                MarkerKind::Destination
            } else {
                continue;
            };
            let Some((name, _)) = element(entity, "DisplayName", 0) else { continue };
            let name = name.trim().replace("&amp;", "&").replace("&apos;", "'").replace("&quot;", "\"");
            let Some((pos, _)) = element(entity, "RFarPosition", 0) else { continue };
            let (Some((x, _)), Some((z, _))) = (element(pos, "X", 0), element(pos, "Z", 0)) else { continue };
            let (Some(x), Some(z)) = (far_coordinate(x), far_coordinate(z)) else { continue };
            if !name.is_empty() && seen.insert((name.clone(), (x / 10.0).round() as i64, (z / 10.0).round() as i64)) {
                out.push(Marker { name, kind, at: (x, z) });
            }
        }
    }
    out
}

/// The station of a platform name: "Ingelheim Platform 2" gives "Ingelheim".
fn station_of(platform: &str) -> String {
    let mut words: Vec<&str> = platform.split_whitespace().collect();
    while words.len() > 1 {
        let w = words[words.len() - 1].trim_matches(['(', ')', '-', '.', ',', '#']).to_ascii_lowercase();
        let number = w.is_empty() || (w.len() <= 4 && w.chars().next().is_some_and(|c| c.is_ascii_digit())) || (w.len() == 1);
        let word = ["platform", "plat", "pl", "gleis", "gl", "track", "bahnsteig", "voie", "spoor", "perron", "peron", "binario"].contains(&w.as_str());
        if !number && !word {
            break;
        }
        words.pop();
    }
    words.join(" ")
}

/// One label per station, in the middle of its platforms; most platforms first.
pub fn stations(markers: &[Marker]) -> Vec<(String, (f64, f64))> {
    // (name, sum of x, sum of z, count)
    let mut groups: Vec<(String, f64, f64, f64)> = Vec::new();
    for m in markers.iter().filter(|m| m.kind == MarkerKind::Platform) {
        let name = station_of(&m.name);
        let (x, z) = m.at;
        match groups.iter_mut().find(|g| g.0 == name && (g.1 / g.3 - x).hypot(g.2 / g.3 - z) < STATION_SPAN) {
            Some(g) => {
                g.1 += x;
                g.2 += z;
                g.3 += 1.0;
            }
            None => groups.push((name, x, z, 1.0)),
        }
    }
    groups.sort_by(|a, b| b.3.total_cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
    groups.into_iter().map(|g| (g.0, (g.1 / g.3, g.2 / g.3))).collect()
}

/// Every `<tag>` body in `xml`, in document order.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some((body, next)) = element(xml, tag, pos) {
        out.push(body);
        pos = next;
    }
    out
}

fn number(xml: &str, tag: &str) -> Option<f64> {
    element(xml, tag, 0)?.0.trim().parse().ok()
}

/// A `cFarCoordinate` (`X` or `Z` of `StartPos`) in world metres: tile * 1024 + offset in the tile.
fn far_coordinate(body: &str) -> Option<f64> {
    let (route, _) = element(body, "RouteCoordinate", 0)?;
    let (tile, _) = element(body, "TileCoordinate", 0)?;
    let tile_index = number(route, "Distance")?;
    let offset = number(tile, "Distance")?;
    Some(tile_index * TILE + offset)
}

fn start_pos(body: &str) -> Option<(f64, f64)> {
    let (sp, _) = element(body, "StartPos", 0)?;
    let (x, _) = element(sp, "X", 0)?;
    let (z, _) = element(sp, "Z", 0)?;
    Some((far_coordinate(x)?, far_coordinate(z)?))
}

fn tangent(body: &str) -> Option<(f64, f64)> {
    let (t, _) = element(body, "StartTangent", 0)?;
    let mut it = t.split_whitespace().map(|v| v.parse::<f64>().ok());
    let (tx, tz) = (it.next()??, it.next()??);
    Some((tx, tz))
}

/// Every ribbon (`Network-cNetworkRibbonUnstreamed-cCurveContainerUnstreamed`) of a converted track tile.
pub fn parse_ribbons(xml: &str) -> Vec<Ribbon> {
    elements(xml, "Network-cNetworkRibbonUnstreamed-cCurveContainerUnstreamed").into_iter().filter_map(parse_ribbon).collect()
}

fn parse_ribbon(body: &str) -> Option<Ribbon> {
    // The outer RibbonID comes first; its DevString is the id (the NetworkTypeID has one too, further down).
    let (rid, _) = element(body, "RibbonID", 0)?;
    let id = element(rid, "DevString", 0)?.0.trim().to_string();
    let (curve, _) = element(body, "Curve", 0)?;

    let mut segments: Vec<Segment> = Vec::new();
    let mut at = 0;
    loop {
        // the parts in document order, whatever their kind
        let next = [("cCurveStraight", Kind::Straight), ("cCurveArc", Kind::Arc), ("cCurveEasement", Kind::Easement)]
            .iter()
            .filter_map(|&(tag, kind)| curve[at..].find(&format!("<{tag}")).map(|i| (at + i, tag, kind)))
            .min_by_key(|x| x.0);
        let Some((i, tag, kind)) = next else { break };
        let Some((part, end)) = element(&curve[i..], tag, 0) else { break };
        at = i + end;
        let (Some(length), Some(start), Some(tan)) = (number(part, "Length"), start_pos(part), tangent(part)) else { continue };
        let curvature = if kind == Kind::Arc { number(part, "Curvature").unwrap_or(0.0) } else { 0.0 };
        let sign = number(part, "CurveSign").unwrap_or(1.0);
        let clothoid = match kind {
            Kind::Easement => (number(part, "Sharpness").unwrap_or(0.0), number(part, "L0").unwrap_or(0.0), number(part, "TraversalSign").unwrap_or(1.0)),
            _ => (0.0, 0.0, 1.0),
        };
        segments.push(Segment { kind, start, tangent: tan, length, curvature, sign, clothoid });
    }

    Some(Ribbon { id, segments })
}

/// Consists of a converted `Scenario.bin` with the places of their vehicles. Names and the player flag come from
/// [`parse_scenario_consists`]; both walk the consists in the same order.
pub fn parse_vehicle_positions(scenario_xml: &str) -> Vec<Train> {
    let consists = parse_scenario_consists(scenario_xml);
    elements(scenario_xml, "cConsist")
        .into_iter()
        .zip(consists)
        .map(|(consist, c)| {
            let mut positions = Vec::new();
            let mut vehicles = 0;
            for entity in elements(consist, "cOwnedEntity") {
                vehicles += 1;
                // Front first: a vehicle has a `FrontTrigger` follower and others; the first one is used otherwise.
                let followers = elements(entity, "Network-cTrackFollower");
                let front = followers.iter().find(|f| element(f, "_type", 0).is_some_and(|(t, _)| t.trim() == "FrontTrigger")).or(followers.first());
                let Some(f) = front else { continue };
                let (Some((rid, _)), Some(meters)) = (element(f, "RibbonID", 0), number(f, "Position")) else { continue };
                let Some((dev, _)) = element(rid, "DevString", 0) else { continue };
                positions.push(TrackPos { ribbon: dev.trim().to_string(), meters });
            }
            let start_secs = c.service.as_ref().map(|s| s.start_secs);
            let (name, destination) = c.service.map(|s| (s.name, s.destination)).unwrap_or_default();
            Train { index: c.index, start_secs, destination, name, player: c.is_player, vehicles, positions }
        })
        .collect()
}

/// Picks the tile files to convert: loose files win over archived ones with the same name (the game does the same).
/// Each entry is `(file, cache key)`, as [`loose_compiled`] and [`extract_archive_compiled`] return them.
pub(crate) fn pick_tiles(loose: Vec<(PathBuf, String)>, archived: Vec<(PathBuf, String)>) -> Vec<(PathBuf, String)> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (path, key) in loose.into_iter().chain(archived) {
        let name = key_file_name(&key).to_ascii_lowercase();
        if seen.insert(name) {
            out.push((path, key));
        }
    }
    out
}

/// Whether a content entry is a track tile (`Networks\Track Tiles\*.bin`).
fn is_track_tile(key: &str) -> bool {
    key.to_ascii_lowercase().replace('/', "\\").contains("\\track tiles\\")
}

/// Loads the track of a route: the loose tiles and the tiles in its `.ap` archives. Tiles are converted into
/// `work` (never into the route). A tile that cannot be converted is counted in `failed_tiles`.
pub fn load_track_map(route_dir: &Path, serz: &Path, work: &Path) -> Result<TrackMap> {
    let in_dir = work.join("in");
    fs::create_dir_all(&in_dir)?;
    let loose: Vec<(PathBuf, String)> = loose_compiled(route_dir, &["Networks"]).into_iter().filter(|(_, k)| is_track_tile(k)).collect();
    let archived: Vec<(PathBuf, String)> = extract_archive_compiled(route_dir, &in_dir, &["Networks"])?.into_iter().filter(|(_, k)| is_track_tile(k)).collect();
    let tiles = pick_tiles(loose, archived);

    let xml_dir = work.join("xml");
    fs::create_dir_all(&xml_dir)?;
    let parsed: Vec<Option<Vec<Ribbon>>> = tiles
        .par_iter()
        .enumerate()
        .map(|(n, (src, _))| {
            let dest = xml_dir.join(format!("tile{n:05}.xml"));
            convert_to_xml(serz, src, &dest).ok()?;
            let text = fs::read(&dest).ok()?;
            Some(parse_ribbons(&String::from_utf8_lossy(&text)))
        })
        .collect();
    let failed = parsed.iter().filter(|p| p.is_none()).count();
    let ribbons: Vec<Ribbon> = parsed.into_iter().flatten().flatten().collect();
    let mut map = TrackMap::new(ribbons, failed);
    map.markers = load_markers(route_dir, serz, &in_dir, &xml_dir)?;
    Ok(map)
}

/// The markers of `Networks\Tracks.bin`, loose or archived. A route without one (or one that cannot be converted)
/// simply has no names on the map.
fn load_markers(route_dir: &Path, serz: &Path, in_dir: &Path, xml_dir: &Path) -> Result<Vec<Marker>> {
    let is_tracks = |k: &str| key_file_name(k).eq_ignore_ascii_case("tracks.bin");
    let loose: Vec<(PathBuf, String)> = loose_compiled(route_dir, &["Networks"]).into_iter().filter(|(_, k)| is_tracks(k)).collect();
    let archived: Vec<(PathBuf, String)> = extract_archive_compiled(route_dir, in_dir, &["Networks"])?.into_iter().filter(|(_, k)| is_tracks(k)).collect();
    let Some((src, _)) = pick_tiles(loose, archived).into_iter().next() else { return Ok(Vec::new()) };
    let dest = xml_dir.join("tracks.xml");
    if convert_to_xml(serz, &src, &dest).is_err() {
        return Ok(Vec::new());
    }
    Ok(parse_markers(&String::from_utf8_lossy(&fs::read(&dest)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_become_stations() {
        let marker = |name: &str, blueprint: &str, x: f64| {
            format!(
                "<Network-cTrackMarkerProperty d:id=\"1\"><cOwnedEntity d:id=\"2\"><DisplayName d:type=\"cDeltaString\">{name}</DisplayName>\
                 <RFarPosition><cFarVector2><X>{}</X><Z>{}</Z></cFarVector2></RFarPosition><BlueprintID>{blueprint}</BlueprintID></cOwnedEntity></Network-cTrackMarkerProperty>",
                far(0, x),
                far(0, 0.0)
            )
        };
        let xml = [marker("Ingelheim Platform 1", "Platform marker.xml", 10.0), marker("Ingelheim Platform 2", "Platform marker.xml", 30.0), marker("Yard 4", "Siding marker.xml", 90.0)].concat();
        let markers = parse_markers(&xml);
        assert_eq!(markers.len(), 3);
        assert_eq!(stations(&markers), vec![("Ingelheim".to_string(), (20.0, 0.0))]);
        assert_eq!(station_of("Köln Hbf Gleis 10a"), "Köln Hbf");
    }

    /// One curve part as the converter writes it (the parts of a ribbon are wrapped in `<Curve>`).
    fn far(route: i32, tile: f64) -> String {
        format!(
            "<cFarCoordinate><RouteCoordinate><cRouteCoordinate><Distance d:type=\"sInt32\">{route}</Distance></cRouteCoordinate></RouteCoordinate>\
             <TileCoordinate><cTileCoordinate><Distance d:type=\"sFloat32\">{tile}</Distance></cTileCoordinate></TileCoordinate></cFarCoordinate>"
        )
    }

    fn part(tag: &str, length: f64, x: (i32, f64), z: (i32, f64), tan: (f64, f64), extra: &str) -> String {
        format!(
            "<{tag}><Length d:type=\"sFloat32\">{length}</Length><StartPos><cFarVector2><X>{}</X><Z>{}</Z></cFarVector2></StartPos>\
             <StartTangent d:numElements=\"2\">{} {}</StartTangent>{extra}</{tag}>",
            far(x.0, x.1),
            far(z.0, z.1),
            tan.0,
            tan.1
        )
    }

    fn ribbon(id: &str, parts: &[String]) -> String {
        format!(
            "<Network-cNetworkRibbonUnstreamed-cCurveContainerUnstreamed d:id=\"1\"><RibbonID><Network-cNetworkRibbon-cCurveContainer-cID><RibbonID>\
             <cGUID><UUID><e d:type=\"sUInt64\">1</e></UUID><DevString d:type=\"cDeltaString\">{id}</DevString></cGUID></RibbonID>\
             <NetworkTypeID><cGUID><DevString d:type=\"cDeltaString\">type</DevString></cGUID></NetworkTypeID></Network-cNetworkRibbon-cCurveContainer-cID></RibbonID>\
             <Curve>{}</Curve></Network-cNetworkRibbonUnstreamed-cCurveContainerUnstreamed>",
            parts.concat()
        )
    }

    fn arc(length: f64, x: (i32, f64), z: (i32, f64), tan: (f64, f64), k: f64, s: f64) -> String {
        part(
            "cCurveArc",
            length,
            x,
            z,
            tan,
            &format!("<Curvature d:type=\"sFloat32\">{k}</Curvature><CurveSign d:type=\"sFloat32\">{s}</CurveSign>"),
        )
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn straight_runs_along_its_tangent() {
        let xml = ribbon("r1", &[part("cCurveStraight", 10.0, (0, 100.0), (1, 50.0), (0.0, 1.0), "")]);
        let r = &parse_ribbons(&xml)[0];
        assert_eq!(r.id, "r1");
        assert_eq!(r.segments[0].start, (100.0, 1024.0 + 50.0));
        assert!(close(r.point_at(0.0).unwrap(), (100.0, 1074.0)));
        assert!(close(r.point_at(10.0).unwrap(), (100.0, 1084.0)));
        assert!(close(r.point_at(4.0).unwrap(), (100.0, 1078.0)));
        assert_eq!(r.point_at(-0.5), None);
        assert_eq!(r.point_at(12.0), None);
    }

    #[test]
    fn quarter_arc_turns_to_the_side_of_its_sign() {
        // radius 10 m, quarter circle, heading +z: sign +1 turns to +x, sign -1 to -x
        let quarter = 10.0 * std::f64::consts::FRAC_PI_2;
        let left = Ribbon { id: "a".into(), segments: parse_ribbons(&ribbon("a", &[arc(quarter, (0, 0.0), (0, 0.0), (0.0, 1.0), 0.1, 1.0)]))[0].segments.clone() };
        let right = Ribbon { id: "b".into(), segments: parse_ribbons(&ribbon("b", &[arc(quarter, (0, 0.0), (0, 0.0), (0.0, 1.0), 0.1, -1.0)]))[0].segments.clone() };
        assert!(close(left.point_at(quarter).unwrap(), (10.0, 10.0)));
        assert!(close(right.point_at(quarter).unwrap(), (-10.0, 10.0)));
        // the mid point of the arc is 45 degrees along
        let mid = left.point_at(quarter / 2.0).unwrap();
        assert!((mid.0 - 10.0 * (1.0 - (std::f64::consts::FRAC_PI_4).cos())).abs() < 1e-6);
    }

    #[test]
    fn tiny_curvature_is_a_straight() {
        let xml = ribbon("s", &[arc(10.0, (0, 0.0), (0, 0.0), (1.0, 0.0), 0.0, -1.0)]);
        let r = &parse_ribbons(&xml)[0];
        assert!(close(r.point_at(10.0).unwrap(), (10.0, 0.0)));
    }

    #[test]
    fn point_continues_across_part_boundaries() {
        let quarter = 10.0 * std::f64::consts::FRAC_PI_2;
        let xml = ribbon(
            "c",
            &[
                part("cCurveStraight", 5.0, (0, 0.0), (0, 0.0), (0.0, 1.0), ""),
                arc(quarter, (0, 0.0), (0, 5.0), (0.0, 1.0), 0.1, 1.0),
            ],
        );
        let r = &parse_ribbons(&xml)[0];
        assert!(close(r.point_at(5.0).unwrap(), (0.0, 5.0)));
        assert!(close(r.point_at(5.0 + quarter).unwrap(), (10.0, 15.0)));
        assert!(close(r.point_at(2.0).unwrap(), (0.0, 2.0)));
        assert!((r.length() - (5.0 + quarter)).abs() < 1e-9);
    }

    #[test]
    fn easement_turns_more_the_further_it_goes() {
        let extra = "<Sharpness>0.001</Sharpness><L0>0</L0><CurveSign>1</CurveSign><TraversalSign>1</TraversalSign>";
        let xml = ribbon("e", &[part("cCurveEasement", 30.0, (0, 0.0), (0, 0.0), (0.0, 1.0), extra)]);
        let r = &parse_ribbons(&xml)[0];
        let (x, z) = r.point_at(30.0).unwrap();
        // a clothoid: sideways about k * L^3 / 6 (4.5 m), along the tangent a little less than its length
        assert!((x - 4.4).abs() < 0.2, "{x}");
        assert!(z > 29.0 && z < 30.0, "{z}");
    }

    #[test]
    fn polyline_keeps_the_part_ends() {
        let quarter = 10.0 * std::f64::consts::FRAC_PI_2;
        let xml = ribbon("p", &[part("cCurveStraight", 5.0, (0, 0.0), (0, 0.0), (0.0, 1.0), ""), arc(quarter, (0, 0.0), (0, 5.0), (0.0, 1.0), 0.1, 1.0)]);
        let pts = parse_ribbons(&xml)[0].polyline(1.0);
        assert!(close(pts[0], (0.0, 0.0)));
        assert!(close(*pts.last().unwrap(), (10.0, 15.0)));
        assert!(pts.iter().any(|&p| close(p, (0.0, 5.0))));
    }

    #[test]
    fn vehicles_get_their_front_place_and_driver_name() {
        let scenario = r#"<cRecordSet><Record><cConsist d:id="1">
            <RailVehicles>
              <cOwnedEntity d:id="2"><Component><cEngine><Flipped d:type="bool">0</Flipped>
                <iBlueprintLibrary-cAbsoluteBlueprintID><Provider d:type="cDeltaString">P</Provider><Product d:type="cDeltaString">Q</Product><BlueprintID d:type="cDeltaString">Lok</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>
                <UniqueNumber d:type="cDeltaString">B1</UniqueNumber>
                <Followers>
                  <Network-cTrackFollower d:id="3"><_type d:type="cDeltaString">NoTrigger</_type><Position d:type="sFloat32">20</Position>
                    <RibbonID><cGUID><DevString d:type="cDeltaString">rib-a</DevString></cGUID></RibbonID></Network-cTrackFollower>
                  <Network-cTrackFollower d:id="4"><_type d:type="cDeltaString">FrontTrigger</_type><Position d:type="sFloat32">25.5</Position>
                    <RibbonID><cGUID><DevString d:type="cDeltaString">rib-a</DevString></cGUID></RibbonID></Network-cTrackFollower>
                </Followers></cEngine></Component></cOwnedEntity>
              <cOwnedEntity d:id="5"><Component><cCoach><Followers></Followers></cCoach></Component></cOwnedEntity>
            </RailVehicles>
            <Driver><cDriver d:id="6"><PlayerDriver d:type="bool">1</PlayerDriver>
              <FinalDestination><d:nil/></FinalDestination>
              <ServiceName><Localisation-cUserLocalisedString><German d:type="cDeltaString">RE 4711</German></Localisation-cUserLocalisedString></ServiceName>
            </cDriver></Driver>
          </cConsist></Record></cRecordSet>"#;
        let trains = parse_vehicle_positions(scenario);
        assert_eq!(trains.len(), 1);
        let t = &trains[0];
        assert_eq!(t.name, "RE 4711");
        assert!(t.player);
        assert_eq!(t.vehicles, 2);
        assert_eq!(t.positions, vec![TrackPos { ribbon: "rib-a".into(), meters: 25.5 }]);
    }

    #[test]
    fn parked_consist_has_no_name_and_no_player() {
        let scenario = r#"<cConsist d:id="1"><RailVehicles><cOwnedEntity d:id="2"><Component><cCoach><Followers></Followers></cCoach></Component></cOwnedEntity></RailVehicles><Driver><d:nil/></Driver></cConsist>"#;
        let t = &parse_vehicle_positions(scenario)[0];
        assert_eq!(t.name, "");
        assert!(!t.player);
        assert_eq!(t.vehicles, 1);
        assert!(t.positions.is_empty());
    }

    #[test]
    fn map_finds_a_ribbon_point_by_id_across_tiles() {
        let a = parse_ribbons(&ribbon("same", &[part("cCurveStraight", 10.0, (0, 0.0), (0, 0.0), (0.0, 1.0), "")]));
        let b = parse_ribbons(&ribbon("same", &[part("cCurveStraight", 30.0, (0, 0.0), (1, 0.0), (1.0, 0.0), "")]));
        let map = TrackMap::new(a.into_iter().chain(b).collect(), 0);
        assert_eq!(map.by_id["same"].len(), 2);
        // 20 m is beyond the first ribbon, so the second one answers
        assert!(close(map.point_of(&TrackPos { ribbon: "same".into(), meters: 20.0 }).unwrap(), (20.0, 1024.0)));
        assert_eq!(map.point_of(&TrackPos { ribbon: "none".into(), meters: 1.0 }), None);
        // the all-zero GUID of unset ribbons names no ribbon
        let unset = parse_ribbons(&ribbon("00000000-0000-0000-0000-000000000000", &[part("cCurveStraight", 10.0, (0, 0.0), (0, 0.0), (0.0, 1.0), "")]));
        let unset_map = TrackMap::new(unset, 0);
        assert!(!unset_map.by_id.contains_key("00000000-0000-0000-0000-000000000000"));
        let bb = map.bounds().unwrap();
        assert_eq!(bb, [0.0, 0.0, 30.0, 1024.0]);
    }

    #[test]
    fn loose_tiles_win_over_archived_ones() {
        let loose = vec![(PathBuf::from("a/+000001+000001.bin"), "loose|a/+000001+000001.bin|1|1".to_string())];
        let archived = vec![
            (PathBuf::from("x/+1+1.bin"), "ap|x.ap|1|Networks/Track Tiles/+000001+000001.bin".to_string()),
            (PathBuf::from("x/+000002+000001.bin"),"ap|x.ap|1|Networks/Track Tiles/+000002+000001.bin".to_string()),
        ];
        let picked = pick_tiles(loose, archived);
        let paths: Vec<_> = picked.iter().map(|(p, _)| p.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(paths, vec!["a/+000001+000001.bin", "x/+000002+000001.bin"]);
    }

    #[test]
    fn only_track_tiles_are_picked() {
        assert!(is_track_tile("loose|C:\\r\\Networks\\Track Tiles\\+000001+000001.bin|1|1"));
        assert!(is_track_tile("ap|x.ap|1|Networks/Track Tiles/+000001+000001.bin"));
        assert!(!is_track_tile("ap|x.ap|1|Networks/Loft Tiles/+000001+000001.bin"));
    }
}
