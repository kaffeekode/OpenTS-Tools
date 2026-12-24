//! "Swap track type": replaces one track blueprint of a route by another in `Networks\Tracks.bin`.
//!
//! In the converted `Tracks.bin` the track types of the sections are `iBlueprintLibrary-cAbsoluteBlueprintID`
//! entries below `BlueprintID` / `SecondaryBlueprintID` (the track) or `ElectrificationBlueprintID` (the overhead
//! line), with ids like `RailNetwork\Track\vT_DBTrack1.xml`. Provider, Product and BlueprintID are replaced together,
//! only inside such entries whose id lies under `RailNetwork\Track\` (signals, track rules, markers and audio are not
//! touched). `Networks\Track Tiles` holds only track rules (checked on a real route), so nothing else needs to change.
//!
//! Writing: numbered `.bak`, compile check and read-back by [`crate::editor::save_document`], a second read of the
//! written file that must show the change, then the `.MD5` next to the file is deleted.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::consists::{element_range, to_serz_text};
use crate::error::{Error, Result};
use crate::route::{fix_serz_text, BlueprintRef};

const ABS: &str = "iBlueprintLibrary-cAbsoluteBlueprintID";
/// Folder (inside the blueprint id, lower case) of the track blueprints.
const TRACK_DIR: &str = "railnetwork\\track\\";

/// A track blueprint of the route and how often the track network uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackType {
    pub blueprint: BlueprintRef,
    pub count: usize,
}

fn field(body: &str, tag: &str) -> String {
    element_range(body, tag, 0).map(|(a, b, _)| fix_serz_text(&body[a..b])).unwrap_or_default()
}

fn is_track(id: &str) -> bool {
    id.replace('/', "\\").to_lowercase().starts_with(TRACK_DIR)
}

fn key(b: &BlueprintRef) -> (String, String, String) {
    (b.provider.to_lowercase(), b.product.to_lowercase(), b.id.replace('/', "\\").to_lowercase())
}

/// The distinct track blueprints of the converted `Tracks.bin` with their counts (sorted by path).
pub fn track_types(xml: &str) -> Vec<TrackType> {
    let mut map: BTreeMap<(String, String, String), TrackType> = BTreeMap::new();
    let mut at = 0;
    while let Some((a, b, n)) = element_range(xml, ABS, at) {
        let body = &xml[a..b];
        let id = field(body, "BlueprintID");
        if is_track(&id) {
            let r = BlueprintRef { provider: field(body, "Provider"), product: field(body, "Product"), id };
            map.entry(key(&r)).or_insert_with(|| TrackType { blueprint: r, count: 0 }).count += 1;
        }
        at = n;
    }
    map.into_values().collect()
}

/// Replaces every track entry naming `from` by `to` (Provider, Product and BlueprintID together). Returns the new XML
/// and the number of entries replaced.
pub fn swap_xml(xml: &str, from: &BlueprintRef, to: &BlueprintRef) -> (String, usize) {
    let want = key(from);
    let mut out = String::with_capacity(xml.len());
    let (mut at, mut last, mut n) = (0, 0, 0);
    while let Some((a, b, next)) = element_range(xml, ABS, at) {
        let body = &xml[a..b];
        let id = field(body, "BlueprintID");
        let hit = is_track(&id) && (field(body, "Provider").to_lowercase(), field(body, "Product").to_lowercase(), id.replace('/', "\\").to_lowercase()) == want;
        if hit {
            out.push_str(&xml[last..a]);
            let mut inner = body.to_string();
            for (tag, value) in [("Provider", &to.provider), ("Product", &to.product), ("BlueprintID", &to.id)] {
                if let Some((x, y, _)) = element_range(&inner, tag, 0) {
                    inner.replace_range(x..y, &to_serz_text(value));
                }
            }
            out.push_str(&inner);
            last = b;
            n += 1;
        }
        at = next;
    }
    out.push_str(&xml[last..]);
    (out, n)
}

/// `Networks\Tracks.bin` of a loose route.
pub fn tracks_file(route_dir: &Path) -> Result<PathBuf> {
    ["Tracks.bin", "tracks.bin"]
        .iter()
        .map(|n| route_dir.join("Networks").join(n))
        .find(|p| p.is_file())
        .ok_or_else(|| Error::Io(std::io::Error::other("Networks\\Tracks.bin liegt nicht lose in der Strecke")))
}

/// Reads the track types of the route (nothing is written).
pub fn scan_route(route_dir: &Path, serz: &Path, work: &Path) -> Result<Vec<TrackType>> {
    let file = tracks_file(route_dir)?;
    let text = crate::editor::open_document(&file, serz, work)?;
    let _ = fs::remove_dir_all(work);
    Ok(track_types(&text))
}

/// Result of [`swap_route`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapDone {
    pub replaced: usize,
    pub backup: PathBuf,
}

fn backup_numbered(path: &Path) -> Result<PathBuf> {
    for n in 0..=50 {
        let mut s = path.as_os_str().to_owned();
        s.push(if n == 0 { ".bak".to_string() } else { format!(".bak{n}") });
        let target = PathBuf::from(s);
        if !target.exists() {
            fs::copy(path, &target)?;
            return Ok(target);
        }
    }
    Err(Error::Io(std::io::Error::other("Alle Sicherungen .bak..bak50 sind belegt")))
}

/// Swaps `from` by `to` in the route's `Tracks.bin`. `expected` is the count of the preview; the file must still hold
/// exactly that many entries. After writing the file is read once more: no `from` entry may be left and the `to`
/// entries must have grown by the same number; otherwise the original bytes are put back.
pub fn swap_route(route_dir: &Path, serz: &Path, work: &Path, from: &BlueprintRef, to: &BlueprintRef, expected: usize) -> Result<SwapDone> {
    let io = |s: String| Error::Io(std::io::Error::other(s));
    if key(from) == key(to) {
        return Err(io("Quelle und Ersatz sind gleich".into()));
    }
    if !is_track(&to.id) {
        return Err(io("Der Ersatz liegt nicht unter RailNetwork\\Track".into()));
    }
    let file = tracks_file(route_dir)?;
    let orig = fs::read(&file)?;
    let text = crate::editor::open_document(&file, serz, &work.join("open"))?;
    let count = |xml: &str, b: &BlueprintRef| track_types(xml).into_iter().find(|t| key(&t.blueprint) == key(b)).map_or(0, |t| t.count);
    let (before_from, before_to) = (count(&text, from), count(&text, to));
    if before_from != expected {
        return Err(io(format!("Die Datei hat sich geändert: {before_from} statt {expected} Einträge")));
    }
    let (new, n) = swap_xml(&text, from, to);
    if n == 0 {
        return Err(io("Kein Eintrag gefunden".into()));
    }
    let backup = backup_numbered(&file)?;
    let put_back = |why: String| -> Error {
        let ok = crate::editor::write_atomic(&file, &orig).is_ok() && fs::read(&file).ok().as_deref() == Some(orig.as_slice());
        io(if ok { why } else { format!("{why}; Wiederherstellen fehlgeschlagen, Sicherung: {}", backup.display()) })
    };
    if let Err(e) = crate::editor::save_document(&file, &new, serz, &work.join("save")) {
        return Err(put_back(e.to_string()));
    }
    let after = match crate::editor::open_document(&file, serz, &work.join("check")) {
        Ok(a) => a,
        Err(e) => return Err(put_back(format!("Rücklesen: {e}"))),
    };
    if count(&after, from) != 0 || count(&after, to) != before_to + n {
        return Err(put_back("Die geschriebene Datei zeigt die Änderung nicht".into()));
    }
    let mut md5 = file.as_os_str().to_owned();
    md5.push(".MD5");
    let _ = fs::remove_file(PathBuf::from(md5));
    let _ = fs::remove_dir_all(work);
    Ok(SwapDone { replaced: n, backup })
}

fn real_case(dir: &Path, name: &str) -> String {
    fs::read_dir(dir)
        .ok()
        .and_then(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.eq_ignore_ascii_case(name)))
        .unwrap_or_else(|| name.to_string())
}

/// The blueprint reference of an index key (`provider\product\path.bin`, lower case): `.bin` becomes `.xml`, provider
/// and product get the spelling of their folders under `assets`. `None` for a key without provider and product.
pub fn blueprint_from_key(assets: &Path, key: &str) -> Option<BlueprintRef> {
    let mut parts = key.splitn(3, '\\');
    let (p, q, rest) = (parts.next()?, parts.next()?, parts.next()?);
    let id = match (rest.strip_suffix(".bin"), rest.strip_suffix(".proxybin")) {
        (Some(s), _) => format!("{s}.xml"),
        (_, Some(s)) => format!("{s}.proxyxml"),
        _ => rest.to_string(),
    };
    let rp = real_case(assets, p);
    let rq = real_case(&assets.join(&rp), q);
    Some(BlueprintRef { provider: rp, product: rq, id })
}

/// Track blueprints of the asset index (`RailNetwork\Track\*`) as references, sorted by path. The index keys are lower
/// case; provider and product get their real spelling from the folder names under `assets`.
pub fn candidates(index: &crate::assets::AssetIndex, assets: &Path) -> Vec<BlueprintRef> {
    let mut spelled: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    let mut out = Vec::new();
    for k in index.keys_under("") {
        let mut parts = k.splitn(3, '\\');
        let (Some(p), Some(q), Some(rest)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if !rest.starts_with(TRACK_DIR) || !(rest.ends_with(".bin") || rest.ends_with(".xml")) {
            continue;
        }
        let (rp, rq) = spelled
            .entry((p.to_string(), q.to_string()))
            .or_insert_with(|| {
                let rp = real_case(assets, p);
                let rq = real_case(&assets.join(&rp), q);
                (rp, rq)
            })
            .clone();
        let id = rest.strip_suffix(".bin").map_or_else(|| rest.to_string(), |s| format!("{s}.xml"));
        out.push(BlueprintRef { provider: rp, product: rq, id });
    }
    out.sort_by_key(|b| b.path().to_lowercase());
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(p: &str, q: &str, i: &str) -> String {
        format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">{p}</Provider><Product d:type=\"cDeltaString\">{q}</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">{i}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>")
    }

    fn net() -> String {
        format!(
            "<n><BlueprintID>{}</BlueprintID><SecondaryBlueprintID>{}</SecondaryBlueprintID><ElectrificationBlueprintID>{}</ElectrificationBlueprintID><BlueprintID>{}</BlueprintID><BlueprintID>{}</BlueprintID><BlueprintID>{}</BlueprintID></n>",
            abs("RSC", "HH", "RailNetwork\\Track\\T1.xml"),
            abs("rsc", "hh", "railnetwork\\track\\t1.xml"),
            abs("RSC", "HH", "RailNetwork\\Track\\Cat.xml"),
            abs("RSC", "HH", "RailNetwork\\TrackRules\\Rule.xml"),
            abs("RSC", "HH", "RailNetwork\\Signals\\T1.xml"),
            abs("", "", ""),
        )
    }

    fn bp(p: &str, q: &str, i: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: i.into() }
    }

    #[test]
    fn lists_only_track_blueprints_with_counts() {
        let t = track_types(&net());
        let names: Vec<(String, usize)> = t.iter().map(|t| (t.blueprint.id.clone(), t.count)).collect();
        assert_eq!(names, vec![("RailNetwork\\Track\\Cat.xml".to_string(), 1), ("RailNetwork\\Track\\T1.xml".to_string(), 2)]);
    }

    #[test]
    fn swaps_the_triple_case_insensitively_and_only_tracks() {
        let (out, n) = swap_xml(&net(), &bp("RSC", "HH", "RailNetwork\\Track\\T1.xml"), &bp("DTG", "Ä", "RailNetwork\\Track\\New & Co.xml"));
        assert_eq!(n, 2);
        let t = track_types(&out);
        assert_eq!(t.iter().find(|t| t.blueprint.id.contains("New")).map(|t| t.count), Some(2));
        assert!(out.contains("RailNetwork\\TrackRules\\Rule.xml") && out.contains("RailNetwork\\Signals\\T1.xml"));
        assert!(out.contains("&amp;"));
        assert_eq!(swap_xml(&out, &bp("RSC", "HH", "RailNetwork\\Track\\T1.xml"), &bp("a", "b", "RailNetwork\\Track\\c.xml")).1, 0);
        // a signal with the same file name is not a track entry
        assert_eq!(swap_xml(&net(), &bp("RSC", "HH", "RailNetwork\\Signals\\T1.xml"), &bp("a", "b", "RailNetwork\\Track\\c.xml")).1, 0);
    }
}
