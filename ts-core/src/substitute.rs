//! Replace or remove scenery objects of a route's scenery tiles ("Substitute for a missing Asset" and the same for
//! objects that exist: "replace blueprint A by B in all tiles", "remove all masts").
//!
//! Structure of a converted tile (checked on real tiles): `<cRecordSet><Record>` holds ONE element per placed
//! object (`<cDynamicEntity>`), each with `<Component>` (position, and for asset blocks the nested blueprints
//! `AssetBP`/`AssetBP2`), then the object's own `<BlueprintID>` (an `iBlueprintLibrary-cAbsoluteBlueprintID`),
//! `<ReskinBlueprintID>`, `<Name>`, `<EntityID>`. An empty tile is `<Record/>`.
//!
//! * Replace: every reference to the blueprint inside the object is replaced (Provider, Product and BlueprintID
//!   together), also the nested ones of an asset block. The object count is the number of objects touched.
//! * Remove: the whole object element is deleted, but only when the blueprint is the object's OWN one. An asset
//!   block that merely lists the blueprint (e.g. as a tree) is kept and counted as `kept_nested`.
//!
//! Tiles inside `.ap` archives are never changed. Writing: numbered `.bak` (`.bak`, `.bak1` .. `.bak50`) per tile,
//! compile check and read-back by [`crate::editor::save_document`], then a second read of the written tile that
//! must show the change. Scenery tiles have no `.MD5` file.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rayon::prelude::*;

use crate::consists::{element_range, to_serz_text};
use crate::error::Result;
use crate::route::{fix_serz_text, serz_value, BlueprintRef};

/// What to do with the item.
#[derive(Debug, Clone)]
pub enum Substitution {
    /// Point the item at another blueprint.
    Replace(BlueprintRef),
    /// Delete the item from the tile.
    Remove,
}

const ABS: &str = "iBlueprintLibrary-cAbsoluteBlueprintID";

fn norm(s: &str) -> String {
    s.trim().replace('/', "\\").to_lowercase()
}

/// Whether the `iBlueprintLibrary-cAbsoluteBlueprintID` body names `from`.
fn matches(body: &str, from: &BlueprintRef) -> bool {
    let field = |tag: &str| {
        element_range(body, tag, 0)
            .map(|(a, b, _)| norm(&serz_value(&body[a..b])))
            .unwrap_or_default()
    };
    field("Provider") == norm(&from.provider) && field("Product") == norm(&from.product) && field("BlueprintID") == norm(&from.id)
}

fn set_field(body: &mut String, tag: &str, value: &str) {
    if let Some((a, b, _)) = element_range(body, tag, 0) {
        body.replace_range(a..b, &to_serz_text(value));
    }
}

/// The direct child elements of `body` (the inside of an element): `(start, end, name)`, byte offsets in `body`.
pub(crate) fn child_elements(body: &str) -> Vec<(usize, usize, String)> {
    let b = body.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut depth, mut start, mut name) = (0usize, 0usize, 0usize, String::new());
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if body[i..].starts_with("<!--") {
            i = body[i..].find("-->").map_or(b.len(), |p| i + p + 3);
            continue;
        }
        let Some(gt) = body[i..].find('>').map(|p| i + p) else { break };
        if b.get(i + 1) == Some(&b'?') || b.get(i + 1) == Some(&b'!') {
            i = gt + 1;
            continue;
        }
        if b.get(i + 1) == Some(&b'/') {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                out.push((start, gt + 1, std::mem::take(&mut name)));
            }
        } else {
            let self_closing = b[gt - 1] == b'/';
            if depth == 0 {
                start = i;
                name = body[i + 1..gt].split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_string();
                if self_closing {
                    out.push((start, gt + 1, std::mem::take(&mut name)));
                }
            }
            if !self_closing {
                depth += 1;
            }
        }
        i = gt + 1;
    }
    out
}

/// Whether the object's own `<BlueprintID>` (a direct child of the object element) names `from`.
fn own_blueprint_is(entity: &str, from: &BlueprintRef) -> bool {
    let Some(gt) = entity.find('>') else { return false };
    let Some(end) = entity.rfind("</") else { return false };
    if end <= gt {
        return false;
    }
    let inner = &entity[gt + 1..end];
    child_elements(inner)
        .into_iter()
        .filter(|(_, _, n)| n == "BlueprintID")
        .any(|(a, b, _)| element_range(&inner[a..b], ABS, 0).is_some_and(|(x, y, _)| matches(&inner[a..b][x..y], from)))
}

/// Replaces `from` by `to` in every reference of `entity`; returns the new text and whether anything changed.
fn replace_refs(entity: &str, from: &BlueprintRef, to: &BlueprintRef) -> (String, bool) {
    let mut out = String::with_capacity(entity.len());
    let (mut at, mut last, mut changed) = (0, 0, false);
    while let Some((a, b, n)) = element_range(entity, ABS, at) {
        out.push_str(&entity[last..a]);
        let mut inner = entity[a..b].to_string();
        if matches(&inner, from) {
            set_field(&mut inner, "Provider", &to.provider);
            set_field(&mut inner, "Product", &to.product);
            set_field(&mut inner, "BlueprintID", &to.id);
            changed = true;
        }
        out.push_str(&inner);
        last = b;
        at = n;
    }
    out.push_str(&entity[last..]);
    (out, changed)
}

fn mentions(entity: &str, from: &BlueprintRef) -> bool {
    let mut at = 0;
    while let Some((a, b, n)) = element_range(entity, ABS, at) {
        if matches(&entity[a..b], from) {
            return true;
        }
        at = n;
    }
    false
}

/// Result of [`substitute_xml_ex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlChange {
    pub xml: String,
    /// Objects replaced or removed.
    pub changed: usize,
    /// Remove only: objects that list the blueprint inside (asset block) but are not that blueprint; kept.
    pub kept_nested: usize,
}

/// Applies `action` to every object that uses `from` in the converted XML of a scenery tile.
pub fn substitute_xml_ex(xml: &str, from: &BlueprintRef, action: &Substitution) -> XmlChange {
    let mut out = String::with_capacity(xml.len());
    let (mut pos, mut changed, mut kept_nested) = (0, 0, 0);
    while let Some((rs, re, after)) = element_range(xml, "Record", pos) {
        let open_start = xml[pos..rs].rfind("<Record").map(|i| pos + i).unwrap_or(rs);
        out.push_str(&xml[pos..open_start]);
        let record_open = &xml[open_start..rs];
        let body = &xml[rs..re];
        let units = child_elements(body);
        let mut new_body = String::with_capacity(body.len());
        let (mut cursor, mut remaining, mut touched) = (0, 0, false);
        for (s, e, _) in &units {
            let entity = &body[*s..*e];
            match action {
                Substitution::Remove if own_blueprint_is(entity, from) => {
                    // the gap in front goes with it, so the neighbours keep their own indentation
                    changed += 1;
                    touched = true;
                    cursor = *e;
                    continue;
                }
                Substitution::Remove => {
                    if mentions(entity, from) {
                        kept_nested += 1;
                    }
                    new_body.push_str(&body[cursor..*e]);
                }
                Substitution::Replace(to) => {
                    new_body.push_str(&body[cursor..*s]);
                    if mentions(entity, from) {
                        let (text, hit) = replace_refs(entity, from, to);
                        changed += hit as usize;
                        new_body.push_str(&text);
                    } else {
                        new_body.push_str(entity);
                    }
                }
            }
            remaining += 1;
            cursor = *e;
        }
        if !touched {
            if matches!(action, Substitution::Remove) {
                // nothing removed: keep the record byte for byte
                out.push_str(&xml[open_start..after]);
            } else {
                new_body.push_str(&body[cursor..]);
                out.push_str(record_open);
                out.push_str(&new_body);
                out.push_str(&xml[re..after]);
            }
        } else if remaining == 0 {
            // last object gone: the empty form of the real files
            out.push_str(&record_open[..record_open.len() - 1]);
            out.push_str("/>");
        } else {
            new_body.push_str(&body[cursor..]);
            out.push_str(record_open);
            out.push_str(&new_body);
            out.push_str(&xml[re..after]);
        }
        pos = after;
    }
    out.push_str(&xml[pos..]);
    XmlChange { xml: out, changed, kept_nested }
}

/// [`substitute_xml_ex`] without the nested count: the new XML and the number of objects changed.
pub fn substitute_xml(xml: &str, from: &BlueprintRef, action: &Substitution) -> (String, usize) {
    let c = substitute_xml_ex(xml, from, action);
    (c.xml, c.changed)
}

/// Number of objects (direct children of the records) in a converted tile.
pub fn count_objects(xml: &str) -> usize {
    let mut pos = 0;
    let mut n = 0;
    while let Some((rs, re, after)) = element_range(xml, "Record", pos) {
        n += child_elements(&xml[rs..re]).len();
        pos = after;
    }
    n
}

/// One tile of a [`SubstitutePlan`].
#[derive(Debug, Clone)]
pub struct TilePlan {
    pub path: PathBuf,
    /// Objects that change (replaced or removed).
    pub items: usize,
    /// Remove only: objects kept because they merely list the blueprint (asset blocks).
    pub kept_nested: usize,
    len: u64,
    modified: Option<SystemTime>,
}

/// What [`apply_plan`] would write: the loose scenery tiles that use the blueprint.
#[derive(Debug, Clone, Default)]
pub struct SubstitutePlan {
    pub tiles: Vec<TilePlan>,
    /// Loose tiles that could not be read, with the reason: they were not looked at.
    pub unreadable: Vec<(PathBuf, String)>,
    /// Scenery tiles that exist only inside an `.ap` of the route: not looked at, they cannot be changed.
    pub packed_tiles: usize,
}

impl SubstitutePlan {
    pub fn total_items(&self) -> usize {
        self.tiles.iter().map(|t| t.items).sum()
    }
    pub fn total_kept_nested(&self) -> usize {
        self.tiles.iter().map(|t| t.kept_nested).sum()
    }
}

fn stamp(path: &Path) -> (u64, Option<SystemTime>) {
    fs::metadata(path).map(|m| (m.len(), m.modified().ok())).unwrap_or((0, None))
}

/// Counts what would change in the loose scenery tiles of the route (nothing is written). `cache` is the shared
/// conversion cache. Tiles that only exist inside an `.ap` are not looked at: they cannot be changed.
pub fn plan_route(route_dir: &Path, serz: &Path, cache: &Path, from: &BlueprintRef, action: &Substitution) -> Result<SubstitutePlan> {
    // serz64 crashes on forward slashes (a typed RailWorks folder may have them)
    let back = |p: &Path| PathBuf::from(p.to_string_lossy().replace('/', "\\"));
    let (route_dir, serz, cache) = (back(route_dir), back(serz), back(cache));
    fs::create_dir_all(&cache)?;
    let tiles = crate::content::loose_compiled(&route_dir, &["Scenery"]);
    let needle = from.id.replace('/', "\\");
    let file_name = needle.rsplit('\\').next().unwrap_or("").to_lowercase();
    // a cheap look first; a name with XML characters may be written in more than one way, so every tile is parsed then
    let plain = !file_name.contains(['&', '<', '>', '"', '\'']);
    let looked: Vec<std::result::Result<Option<TilePlan>, (PathBuf, String)>> = tiles
        .par_iter()
        .map(|(src, key)| {
            // serz64 makes an empty document of a file that is no SERZ file, and says nothing
            let mut magic = [0u8; 4];
            fs::File::open(src).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut magic)).map_err(|e| (src.clone(), e.to_string()))?;
            if &magic != b"SERZ" {
                return Err((src.clone(), "no SERZ header".to_string()));
            }
            let text = crate::content::convert(&serz, src, key, &cache)
                .and_then(|xml| Ok(fs::read_to_string(xml)?))
                .map_err(|e| (src.clone(), e.to_string()))?;
            if plain && !fix_serz_text(&text).to_lowercase().contains(&file_name) {
                return Ok(None);
            }
            let c = substitute_xml_ex(&text, from, action);
            Ok((c.changed > 0 || c.kept_nested > 0).then(|| {
                let (len, modified) = stamp(src);
                TilePlan { path: src.clone(), items: c.changed, kept_nested: c.kept_nested, len, modified }
            }))
        })
        .collect();
    let mut out = SubstitutePlan { packed_tiles: crate::content::packed_only(&route_dir, "Scenery"), ..Default::default() };
    for r in looked {
        match r {
            Ok(Some(t)) => out.tiles.push(t),
            Ok(None) => {}
            Err(e) => out.unreadable.push(e),
        }
    }
    out.tiles.sort_by(|a, b| a.path.cmp(&b.path));
    out.unreadable.sort();
    Ok(out)
}

/// Result for one tile of [`apply_plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileOutcome {
    Done { items: usize, backup: PathBuf },
    /// Not written (the tile changed since the preview, or it has no hit any more).
    Skipped(String),
    /// Writing or the read-back failed; the original bytes are back unless the text says otherwise.
    Failed(String),
}

/// Copies `path` to `<path>.bak`, or to the first free `.bak1` .. `.bak50`. Returns the backup.
fn backup_numbered(path: &Path) -> std::result::Result<PathBuf, String> {
    for n in 0..=50 {
        let mut s = path.as_os_str().to_owned();
        s.push(if n == 0 { ".bak".to_string() } else { format!(".bak{n}") });
        let target = PathBuf::from(s);
        if !target.exists() {
            fs::copy(path, &target).map_err(|e| e.to_string())?;
            return Ok(target);
        }
    }
    Err("all backups .bak .. .bak50 are taken".into())
}

fn apply_tile(t: &TilePlan, from: &BlueprintRef, action: &Substitution, serz: &Path, work: &Path) -> TileOutcome {
    if stamp(&t.path) != (t.len, t.modified) {
        return TileOutcome::Skipped("changed since the preview".into());
    }
    let orig = match fs::read(&t.path) {
        Ok(b) => b,
        Err(e) => return TileOutcome::Failed(e.to_string()),
    };
    let text = match crate::editor::open_document(&t.path, serz, &work.join("open")) {
        Ok(t) => t,
        Err(e) => return TileOutcome::Failed(e.to_string()),
    };
    let c = substitute_xml_ex(&text, from, action);
    if c.changed != t.items {
        return TileOutcome::Skipped("hit count differs from the preview".into());
    }
    let before_objects = count_objects(&text);
    let backup = match backup_numbered(&t.path) {
        Ok(b) => b,
        Err(e) => return TileOutcome::Failed(format!("backup: {e}")),
    };
    let restore = |why: String| {
        let ok = crate::editor::restore_bytes(&t.path, &orig);
        TileOutcome::Failed(if ok { why } else { format!("{why}; restoring failed, restore from {}", backup.display()) })
    };
    if let Err(e) = crate::editor::save_document(&t.path, &c.xml, serz, &work.join("save")) {
        return restore(e.to_string());
    }
    // second read of the written tile: the change must be in it
    let after = match crate::editor::open_document(&t.path, serz, &work.join("check")) {
        Ok(a) => a,
        Err(e) => return restore(format!("read-back: {e}")),
    };
    let again = substitute_xml_ex(&after, from, action);
    let objects_ok = match action {
        Substitution::Remove => count_objects(&after) + t.items == before_objects,
        Substitution::Replace(_) => count_objects(&after) == before_objects,
    };
    if again.changed != 0 || !objects_ok {
        return restore("the written tile does not show the change".into());
    }
    let mut md5 = t.path.as_os_str().to_owned();
    md5.push(".MD5");
    let _ = fs::remove_file(PathBuf::from(md5));
    TileOutcome::Done { items: t.items, backup }
}

/// Writes the plan tile by tile (numbered backup, compile check, read-back). A tile that changed since the preview is
/// skipped. `work` is a scratch folder.
pub fn apply_plan(plan: &SubstitutePlan, from: &BlueprintRef, action: &Substitution, serz: &Path, work: &Path) -> Vec<(PathBuf, TileOutcome)> {
    let out = plan
        .tiles
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let w = work.join(format!("t{i}"));
            let r = if t.items == 0 { TileOutcome::Skipped("nothing to change".into()) } else { apply_tile(t, from, action, serz, &w) };
            let _ = fs::remove_dir_all(&w);
            (t.path.clone(), r)
        })
        .collect();
    let _ = fs::remove_dir_all(work);
    out
}

/// Result of [`substitute_in_route`].
#[derive(Debug, Default)]
pub struct SubstituteReport {
    pub tiles_changed: usize,
    pub items_changed: usize,
    /// Tiles that failed or were skipped, with the reason.
    pub problems: Vec<(PathBuf, String)>,
}

/// Replaces or removes `from` in all loose scenery tiles of the route in one go (plan, then write). `cache` is the
/// shared conversion cache, `work` a scratch folder.
pub fn substitute_in_route(
    route_dir: &Path,
    serz: &Path,
    work: &Path,
    cache: &Path,
    from: &BlueprintRef,
    action: &Substitution,
) -> Result<SubstituteReport> {
    let plan = plan_route(route_dir, serz, cache, from, action)?;
    let mut report = SubstituteReport { problems: plan.unreadable.clone(), ..Default::default() };
    for (path, r) in apply_plan(&plan, from, action, serz, work) {
        match r {
            TileOutcome::Done { items, .. } => {
                report.tiles_changed += 1;
                report.items_changed += items;
            }
            TileOutcome::Skipped(why) | TileOutcome::Failed(why) => report.problems.push((path, why)),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    fn abs(p: &str, q: &str, i: &str) -> String {
        format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">{p}</Provider><Product d:type=\"cDeltaString\">{q}</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">{i}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>")
    }

    /// One object as in the real tiles: Component, own BlueprintID, ReskinBlueprintID, Name.
    fn ent(p: &str, q: &str, i: &str) -> String {
        format!("\t\t<cDynamicEntity d:id=\"1\">\n\t\t\t<Component><cPosOri/></Component>\n\t\t\t<BlueprintID>{}</BlueprintID>\n\t\t\t<ReskinBlueprintID>{}</ReskinBlueprintID>\n\t\t\t<Name d:type=\"cDeltaString\">x</Name>\n\t\t</cDynamicEntity>", abs(p, q, i), abs("", "", ""))
    }

    /// An asset block that lists a blueprint as AssetBP (nested), its own blueprint is the block.
    fn block(p: &str, q: &str, i: &str) -> String {
        format!("\t\t<cDynamicEntity d:id=\"2\">\n\t\t\t<Component><cAssetBlockComponent><AssetBP>{}</AssetBP></cAssetBlockComponent></Component>\n\t\t\t<BlueprintID>{}</BlueprintID>\n\t\t\t<Name d:type=\"cDeltaString\">Asset Block</Name>\n\t\t</cDynamicEntity>", abs(p, q, i), abs("Kuju", "RailSimulatorCore", "Editor\\Asset block.xml"))
    }

    /// A tile like the real ones: ONE record with all objects.
    fn tile() -> String {
        let parts = [ent("A", "B", "Old\\a.xml"), ent("a", "b", "old\\A.xml"), ent("A", "B", "Keep.xml"), block("A", "B", "Old\\a.xml"), ent("A", "B", "Keep2.xml")];
        format!("<cRecordSet>\n\t<Record>\n{}\n\t</Record>\n</cRecordSet>", parts.join("\n"))
    }

    #[test]
    fn replaces_everywhere_including_nested_and_keeps_others() {
        let from = bp("A", "B", "Old\\a.xml");
        let c = substitute_xml_ex(&tile(), &from, &Substitution::Replace(bp("N", "M", "New\\ä.xml")));
        assert_eq!(c.changed, 3); // two objects plus the asset block that lists it
        assert_eq!(count_objects(&c.xml), 5);
        let refs = crate::route::extract_blueprints(&c.xml).unwrap();
        let paths: Vec<String> = refs.iter().map(|b| b.path()).collect();
        assert!(paths.contains(&"N\\M\\New\\ä.xml".to_string()));
        assert!(paths.contains(&"A\\B\\Keep.xml".to_string()));
        assert!(!paths.iter().any(|p| p.to_lowercase().contains("old")));
    }

    #[test]
    fn removes_only_the_matching_objects_not_the_whole_record() {
        let from = bp("A", "B", "Old\\a.xml");
        let c = substitute_xml_ex(&tile(), &from, &Substitution::Remove);
        assert_eq!(c.changed, 2);
        assert_eq!(c.kept_nested, 1); // the asset block that lists it stays
        assert_eq!(count_objects(&c.xml), 3);
        assert!(c.xml.contains("Keep.xml") && c.xml.contains("Keep2.xml") && c.xml.contains("Asset block"));
        assert!(c.xml.contains("<Record>") && c.xml.contains("</Record>"));
        // the neighbours keep their indentation
        assert!(c.xml.contains("</cDynamicEntity>\n\t\t<cDynamicEntity"));
        let (same, none) = substitute_xml(&tile(), &bp("X", "Y", "z.xml"), &Substitution::Remove);
        assert_eq!((none, same), (0, tile()));
        // a second run finds nothing more to remove
        assert_eq!(substitute_xml_ex(&c.xml, &from, &Substitution::Remove).changed, 0);
    }

    #[test]
    fn removing_the_last_object_leaves_an_empty_record() {
        let xml = format!("<cRecordSet>\n\t<Record>\n{}\n\t</Record>\n</cRecordSet>", ent("A", "B", "Only.xml"));
        let (out, n) = substitute_xml(&xml, &bp("A", "B", "Only.xml"), &Substitution::Remove);
        assert_eq!(n, 1);
        assert_eq!(out, "<cRecordSet>\n\t<Record/>\n</cRecordSet>");
        assert_eq!(count_objects(&out), 0);
    }

    #[test]
    fn child_elements_follow_depth_and_self_closing() {
        let body = "\n<a x=\"1\"><b/><c>t</c></a>\n<d/>\n<e><e>n</e></e>";
        let kids: Vec<String> = child_elements(body).into_iter().map(|(a, b, n)| format!("{n}:{}", &body[a..b])).collect();
        assert_eq!(kids, vec!["a:<a x=\"1\"><b/><c>t</c></a>", "d:<d/>", "e:<e><e>n</e></e>"]);
    }

    #[test]
    fn empty_record_has_no_objects() {
        assert_eq!(count_objects("<cRecordSet><Record/></cRecordSet>"), 0);
        let (same, n) = substitute_xml("<cRecordSet><Record/></cRecordSet>", &bp("A", "B", "c.xml"), &Substitution::Remove);
        assert_eq!((n, same.as_str()), (0, "<cRecordSet><Record/></cRecordSet>"));
    }
}
