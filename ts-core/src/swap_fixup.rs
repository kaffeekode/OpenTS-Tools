//! What has to change besides the blueprint id when a rail vehicle of a scenario is swapped.
//!
//! In `Scenario.bin` (converted XML) a vehicle is a `cOwnedEntity` whose parts follow its blueprint:
//! * the component element is `cEngine`, `cWagon` or `cTender`; an engine carries the fields `DisabledEngine`,
//!   `AWSTimer`, `AWSExpired`, `TPWSDistance` and has a `cEngineSimContainer` next to the component, a tender carries
//!   `CoalLevel` and `WaterLevel`;
//! * `ReskinBlueprintID` names the reskin blueprint, or is empty for a plain vehicle;
//! * `cCargoComponent/InitialLevel` holds one level per cargo definition of the blueprint;
//! * `cEntityContainer/StaticChildrenMatrix` holds one 4x4 matrix per child entity of the blueprint.
//!
//! In `ScenarioProperties.xml` the player's train has an entry in `FrontEndDriverList` (service key, loco name,
//! loco blueprint, author, file path) and every product the scenario needs is listed in `RBlueprintSetPreLoad`.
//!
//! The functions here change exactly these parts; everything else stays byte for byte.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::route::BlueprintRef;
use crate::scenario_consists::VehicleKind;
use crate::scenario_fields::{escape, lang_text, set_lang, unescape};

/// What a swap needs to know about the new vehicle's blueprint.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlueprintInfo {
    /// Engine, wagon or tender; `None` when the file is no rail vehicle (or a reskin whose base could not be read).
    pub kind: Option<VehicleKind>,
    /// Display name per language (`crate::LANGUAGES` names); empty languages are left out.
    pub display: BTreeMap<String, String>,
    /// First `<Mass>` of the blueprint.
    pub mass: Option<f32>,
    /// Capacity of each cargo definition: (text, `alt_encoding`).
    pub cargo: Vec<(String, String)>,
    /// Number of child entities.
    pub children: usize,
    /// Set when the blueprint is a reskin: the vehicle it reskins.
    pub reskin_of: Option<BlueprintRef>,
    /// `NumberingList/cCSVContainer/CsvFile`: the numbering list (path below `Assets`, without `.dcsv`), if any.
    pub numbering_csv: Option<String>,
    /// The numbers of that list (`cCSVItem/Name`, in file order, empty names left out); filled by
    /// [`read_blueprint_info`], empty when there is no list or it could not be read.
    pub numbers: Vec<String>,
}

impl BlueprintInfo {
    /// English display name, else the first non-empty one.
    pub fn name(&self) -> Option<String> {
        self.display.get("English").or_else(|| self.display.values().next()).cloned()
    }
}

/// Body of the first `<tag ...>body</tag>` (exact tag name); `""` for `<tag/>`.
fn body<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let (_, _, inner) = element_range(xml, tag, 0)?;
    Some(inner.map(|(s, e)| &xml[s..e]).unwrap_or(""))
}

/// `(start, end, inner)` of the first element `tag` at or after `from`: `start..end` covers the whole element,
/// `inner` the range between its tags (`None` when it is written `<tag .../>`).
fn element_range(xml: &str, tag: &str, from: usize) -> Option<(usize, usize, Option<(usize, usize)>)> {
    let mut at = from;
    loop {
        let open = xml[at..].find(&format!("<{tag}"))? + at;
        let after = open + tag.len() + 1;
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>' | b'/' | b'\t' | b'\r' | b'\n')) {
            at = after;
            continue;
        }
        let gt = xml[open..].find('>')? + open;
        if xml.as_bytes()[gt - 1] == b'/' {
            return Some((open, gt + 1, None));
        }
        let close = format!("</{tag}>");
        let end = xml[gt..].find(&close)? + gt;
        return Some((open, end + close.len(), Some((gt + 1, end))));
    }
}

/// Text of the first `<tag>` in `xml`, unescaped and trimmed.
fn text_of(xml: &str, tag: &str) -> Option<String> {
    body(xml, tag).map(|t| unescape(t.trim()))
}

/// The first absolute blueprint id inside `xml` (provider, product, id may be empty).
fn abs_blueprint(xml: &str) -> Option<BlueprintRef> {
    let b = body(xml, "iBlueprintLibrary-cAbsoluteBlueprintID")?;
    Some(BlueprintRef { provider: text_of(b, "Provider")?, product: text_of(b, "Product")?, id: text_of(b, "BlueprintID")? })
}

/// Reads [`BlueprintInfo`] from the converted XML of a vehicle blueprint.
pub fn parse_blueprint_info(xml: &str) -> BlueprintInfo {
    let kind = if xml.contains("<cReskinBlueprint") { None } else { VehicleKind::of_blueprint_head(xml.as_bytes()) };
    let reskin_of = if xml.contains("<cReskinBlueprint") { body(xml, "ReskinAssetBpId").and_then(abs_blueprint).filter(|b| !b.id.is_empty()) } else { None };
    let mut display = BTreeMap::new();
    if let Some(block) = body(xml, "DisplayName") {
        for lang in crate::LANGUAGES {
            if let Some((s, e, false)) = lang_text(block, lang) {
                let t = unescape(block[s..e].trim());
                if !t.is_empty() {
                    display.insert(lang.to_string(), t);
                }
            }
        }
    }
    let mass = body(xml, "Mass").and_then(|t| t.trim().parse::<f32>().ok());
    let mut cargo = Vec::new();
    if let Some(defs) = body(xml, "CargoDef") {
        let mut at = 0;
        while let Some((s, e, inner)) = element_range(defs, "Capacity", at) {
            let head = &defs[s..inner.map(|i| i.0).unwrap_or(e)];
            let alt = head.split("alt_encoding=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("0000000000000000").to_string();
            let value = inner.map(|(a, b)| defs[a..b].trim().to_string()).unwrap_or_else(|| "0".into());
            cargo.push((value, alt));
            at = e;
        }
    }
    let children = xml.matches("<cEntityContainerBlueprint-sChild").count();
    let numbering_csv = body(xml, "NumberingList").and_then(|b| text_of(b, "CsvFile")).filter(|t| !t.is_empty());
    BlueprintInfo { kind, display, mass, cargo, children, reskin_of, numbering_csv, numbers: Vec::new() }
}

/// Bytes of entry `entry` (normalised name) of the `.ap` archive `ap`.
fn ap_entry(ap: &Path, entry: &str) -> Option<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(ap).ok()?).ok()?;
    for i in 0..zip.len() {
        let Ok(mut e) = zip.by_index(i) else { continue };
        if e.name().is_ok_and(|n| crate::assets::normalize(&n) == entry) {
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut e, &mut buf).ok()?;
            return (!buf.is_empty()).then_some(buf);
        }
    }
    None
}

/// The numbers of numbering list `csv` (path below `Assets` as a blueprint names it, `.dcsv` added): the loose file,
/// else the entry of an `.ap` found through `index` (copied into `work`). Empty when it cannot be read.
fn numbering_list(index: Option<&crate::AssetIndex>, assets: &Path, csv: &str, serz: &Path, work: &Path) -> Vec<String> {
    let rel = if csv.to_ascii_lowercase().ends_with(".dcsv") { csv.to_string() } else { format!("{csv}.dcsv") };
    let loose = assets.join(rel.replace('\\', "/"));
    let file = if loose.is_file() {
        loose
    } else {
        let Some((ap, entry)) = index.and_then(|i| match i.locate(&rel) {
            Some(crate::assets::Location::Archive { ap, entry }) => Some((ap, entry)),
            _ => None,
        }) else {
            return Vec::new();
        };
        let Some(buf) = ap_entry(&ap, &entry) else { return Vec::new() };
        if std::fs::create_dir_all(work).is_err() {
            return Vec::new();
        }
        let f = work.join("archived_numbers.dcsv");
        if std::fs::write(&f, buf).is_err() {
            return Vec::new();
        }
        f
    };
    let rows = crate::dcsv::read_dcsv_file(&file, serz, work).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for r in rows {
        let n = r.name.trim().to_string();
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// The converted XML of blueprint `bp`: the loose file under `assets` (`.bin` preferred, then the `.xml`), else the
/// entry of an `.ap` archive found through `index` (copied into `work` first).
fn blueprint_xml(index: Option<&crate::AssetIndex>, assets: &Path, bp: &BlueprintRef, serz: &Path, work: &Path) -> Option<String> {
    let base = assets.join(&bp.provider).join(&bp.product).join(bp.id.replace('\\', "/"));
    if let Some(file) = [base.with_extension("bin"), base.clone()].into_iter().find(|p| p.is_file()) {
        return crate::editor::open_document(&file, serz, work).ok();
    }
    let index = index?;
    let (ap, entry) = crate::compiled_alternatives(&bp.path()).into_iter().rev().find_map(|p| match index.locate(&p) {
        Some(crate::assets::Location::Archive { ap, entry }) => Some((ap, entry)),
        _ => None,
    })?;
    let buf = ap_entry(&ap, &entry)?;
    std::fs::create_dir_all(work).ok()?;
    let file = work.join(if entry.ends_with(".bin") { "archived_blueprint.bin" } else { "archived_blueprint.xml" });
    std::fs::write(&file, buf).ok()?;
    crate::editor::open_document(&file, serz, work).ok()
}

/// Reads the [`BlueprintInfo`] of an installed blueprint (loose or, with `index`, from an `.ap`). For a reskin, kind,
/// mass, cargo and children come from the vehicle it reskins; the display name stays the reskin's own, and so does
/// the numbering list if the reskin has one. The numbers of the numbering list are read too.
pub fn read_blueprint_info(index: Option<&crate::AssetIndex>, assets: &Path, bp: &BlueprintRef, serz: &Path, work: &Path) -> Option<BlueprintInfo> {
    let mut info = parse_blueprint_info(&blueprint_xml(index, assets, bp, serz, work)?);
    if let Some(base) = info.reskin_of.clone() {
        if let Some(b) = blueprint_xml(index, assets, &base, serz, work).map(|x| parse_blueprint_info(&x)) {
            info.kind = b.kind;
            info.mass = info.mass.or(b.mass);
            info.cargo = b.cargo;
            info.children = b.children;
            if info.display.is_empty() {
                info.display = b.display;
            }
            if info.numbering_csv.is_none() {
                info.numbering_csv = b.numbering_csv;
            }
        }
    }
    if let Some(csv) = info.numbering_csv.clone() {
        info.numbers = numbering_list(index, assets, &csv, serz, work);
    }
    Some(info)
}

/// Removes every element `tag` (with the whitespace before it on its line) from `xml`.
fn remove_all(xml: &str, tag: &str) -> String {
    let mut out = xml.to_string();
    while let Some((s, e, _)) = element_range(&out, tag, 0) {
        // with the line break and indentation before it, if the element starts its line
        let from = match out[..s].rfind('\n') {
            Some(nl) if out[nl + 1..s].trim().is_empty() => nl,
            _ => s,
        };
        out.replace_range(from..e, "");
    }
    out
}

/// Indentation of the line that holds position `at`.
fn indent_at(xml: &str, at: usize) -> String {
    let line = xml[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
    xml[line..at].chars().take_while(|c| c.is_whitespace()).collect()
}

/// Inserts `items` (one element per entry) before position `close` (the start of a closing tag), each on its own
/// line indented one level deeper than the closing tag.
fn insert_lines(xml: &mut String, close: usize, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let ind = indent_at(xml, close);
    let multiline = xml[..close].ends_with(&ind) && xml[..close - ind.len()].ends_with('\n');
    let text: String = if multiline {
        items.iter().map(|i| format!("\t{i}\n{ind}")).collect()
    } else {
        items.concat()
    };
    xml.insert_str(close, &text);
}

fn float_tag(tag: &str, value: &str, alt: &str) -> String {
    format!("<{tag} d:type=\"sFloat32\" d:alt_encoding=\"{alt}\" d:precision=\"string\">{value}</{tag}>")
}

const ZERO: &str = "0000000000000000";
const IDENTITY: &str = "1.0000000 0.0000000 0.0000000 0.0000000 0.0000000 1.0000000 0.0000000 0.0000000 0.0000000 0.0000000 1.0000000 0.0000000 0.0000000 0.0000000 0.0000000 1.0000000";
const ENGINE_FIELDS: [&str; 4] = ["DisabledEngine", "AWSTimer", "AWSExpired", "TPWSDistance"];
const TENDER_FIELDS: [&str; 2] = ["CoalLevel", "WaterLevel"];

/// Every `d:id` number used in `xml`.
pub fn used_ids(xml: &str) -> BTreeSet<u64> {
    xml.match_indices("d:id=\"").filter_map(|(i, _)| xml[i + 6..].split('"').next()?.parse().ok()).collect()
}

/// A nine-digit `d:id` not in `used` (and marks it as used).
fn fresh_id(used: &mut BTreeSet<u64>) -> u64 {
    let mut id = 500_000_000 + (used.len() as u64 * 7_919) % 400_000_000;
    while used.contains(&id) {
        id = if id >= 999_999_999 { 100_000_000 } else { id + 1 };
    }
    used.insert(id);
    id
}

/// Sets the reskin id of an entity: the given blueprint, or empty. An entity whose reskin id is already empty and
/// that gets none stays as it is.
fn set_reskin(ent: &str, reskin: Option<&BlueprintRef>) -> String {
    let Some((s, e, inner)) = element_range(ent, "ReskinBlueprintID", 0) else { return ent.to_string() };
    let current = inner.and_then(|(a, b)| abs_blueprint(&ent[a..b])).filter(|b| !b.id.is_empty() || !b.provider.is_empty());
    if current.is_none() && reskin.is_none() {
        return ent.to_string();
    }
    let empty = BlueprintRef { provider: String::new(), product: String::new(), id: String::new() };
    let r = reskin.unwrap_or(&empty);
    let mut block = ent[s..e].to_string();
    let filled = ["Provider", "Product", "BlueprintID"].iter().all(|t| element_range(&block, t, 0).is_some_and(|(_, _, i)| i.is_some()));
    if filled {
        for (tag, val) in [("BlueprintID", &r.id), ("Product", &r.product), ("Provider", &r.provider)] {
            if let Some((_, _, Some((a, b)))) = element_range(&block, tag, 0) {
                block.replace_range(a..b, &escape(val));
            }
        }
    } else {
        let str_tag = |t: &str, v: &str| format!("<{t} d:type=\"cDeltaString\">{}</{t}>", escape(v));
        block = format!(
            "<ReskinBlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID>{}{}</iBlueprintLibrary-cBlueprintSetID></BlueprintSetID>{}</iBlueprintLibrary-cAbsoluteBlueprintID></ReskinBlueprintID>",
            str_tag("Provider", &r.provider),
            str_tag("Product", &r.product),
            str_tag("BlueprintID", &r.id)
        );
    }
    format!("{}{}{}", &ent[..s], block, &ent[e..])
}

/// Turns the component of an entity into `kind` (engine, wagon or tender), with the kind's own fields.
fn set_kind(ent: &str, kind: VehicleKind, ids: &mut BTreeSet<u64>) -> String {
    let old = [("cEngine", VehicleKind::Engine), ("cTender", VehicleKind::Tender), ("cWagon", VehicleKind::Wagon)]
        .into_iter()
        .find(|(t, _)| element_range(ent, t, 0).is_some());
    let (Some((old_tag, old_kind)), new_tag) = (old, match kind {
        VehicleKind::Engine => "cEngine",
        VehicleKind::Tender => "cTender",
        VehicleKind::Wagon => "cWagon",
        VehicleKind::Unknown => return ent.to_string(),
    }) else {
        return ent.to_string();
    };
    if old_kind == kind {
        return ent.to_string();
    }
    let mut out = ent.to_string();
    let Some((s, e, Some(_))) = element_range(&out, old_tag, 0) else { return out };
    let mut comp = out[s..e].to_string();
    let drop: &[&str] = match old_kind {
        VehicleKind::Engine => &ENGINE_FIELDS,
        VehicleKind::Tender => &TENDER_FIELDS,
        _ => &[],
    };
    for f in drop {
        comp = remove_all(&comp, f);
    }
    comp = format!("<{new_tag}{}", &comp[1 + old_tag.len()..comp.len() - old_tag.len() - 3]) + &format!("</{new_tag}>");
    let add: Vec<String> = match kind {
        VehicleKind::Engine => vec![
            "<DisabledEngine d:type=\"bool\">0</DisabledEngine>".into(),
            float_tag("AWSTimer", "0", ZERO),
            "<AWSExpired d:type=\"bool\">0</AWSExpired>".into(),
            float_tag("TPWSDistance", "0", ZERO),
        ],
        VehicleKind::Tender => vec![float_tag("CoalLevel", "0", ZERO), float_tag("WaterLevel", "0", ZERO)],
        _ => Vec::new(),
    };
    let close = comp.len() - new_tag.len() - 3;
    insert_lines(&mut comp, close, &add);
    out.replace_range(s..e, &comp);
    if old_kind == VehicleKind::Engine {
        out = remove_all(&out, "cEngineSimContainer");
    }
    if kind == VehicleKind::Engine && element_range(&out, "cEngineSimContainer", 0).is_none() {
        let sim = format!("<cEngineSimContainer d:id=\"{}\"/>", fresh_id(ids));
        // next to the position part of the entity's components, else at the end of the components
        let at = out.find("</cPosOri>").map(|p| p + "</cPosOri>".len());
        match at {
            Some(p) => {
                let ind = indent_at(&out, p);
                let multiline = out[p..].starts_with('\n');
                out.insert_str(p, &if multiline { format!("\n{ind}{sim}") } else { sim });
            }
            None => {
                if let Some(c) = out.find("</Component>") {
                    insert_lines(&mut out, c, &[sim]);
                }
            }
        }
    }
    out
}

/// Brings the number of `<e>` items of the list element `list` (inside `parent`) to `want`, adding `make(i)` for
/// missing ones and dropping the last ones. An entity without `parent` stays as it is.
fn fit_list(ent: &str, parent: &str, list: &str, want: usize, make: impl Fn(usize) -> String) -> String {
    let Some((ps, pe, Some(_))) = element_range(ent, parent, 0) else { return ent.to_string() };
    let mut p = ent[ps..pe].to_string();
    let Some((ls, le, inner)) = element_range(&p, list, 0) else { return ent.to_string() };
    let mut l = p[ls..le].to_string();
    if inner.is_none() {
        if want == 0 {
            return ent.to_string();
        }
        l = format!("<{list}></{list}>");
    }
    let items: Vec<(usize, usize)> = {
        let mut v = Vec::new();
        let mut at = 0;
        while let Some((s, e, _)) = element_range(&l, "e", at) {
            v.push((s, e));
            at = e;
        }
        v
    };
    if items.len() == want {
        return ent.to_string();
    }
    if items.len() > want {
        let cut = items[want].0;
        let cut = l[..cut].rfind('>').map(|i| i + 1).unwrap_or(cut);
        let end = items[items.len() - 1].1;
        l.replace_range(cut..end, "");
    } else {
        // an empty list is stored with a type of its own (`d:type="cDeltaString"`); with items in it serz64 gives up
        // on the whole file, so the open tag loses it
        let open = l.find('>').map_or(0, |i| i + 1);
        if let Some(at) = l[..open].find(" d:type=\"") {
            let from = at + " d:type=\"".len();
            if let Some(end) = l[from..open].find('"') {
                l.replace_range(at..from + end + 1, "");
            }
        }
        let close = l.len() - list.len() - 3;
        let add: Vec<String> = (items.len()..want).map(&make).collect();
        insert_lines(&mut l, close, &add);
    }
    p.replace_range(ls..le, &l);
    format!("{}{}{}", &ent[..ps], p, &ent[pe..])
}

/// Applies everything besides the blueprint id that follows the new vehicle to one entity text (`cOwnedEntity`):
/// the reskin id always (`reskin` or emptied); with `info`, also the component kind, cargo levels and child matrices.
/// `ids` holds the `d:id`s used in the document (a new engine part gets a fresh one).
pub fn fix_entity(ent: &str, info: Option<&BlueprintInfo>, reskin: Option<&BlueprintRef>, ids: &mut BTreeSet<u64>) -> String {
    let mut out = set_reskin(ent, reskin);
    let Some(info) = info else { return out };
    if let Some(k) = info.kind {
        out = set_kind(&out, k, ids);
    }
    if info.kind.is_some() {
        out = fit_list(&out, "cCargoComponent", "InitialLevel", info.cargo.len(), |i| float_tag("e", &info.cargo[i].0, &info.cargo[i].1));
        out = fit_list(&out, "cEntityContainer", "StaticChildrenMatrix", info.children, |_| {
            format!("<e d:numElements=\"16\" d:elementType=\"sFloat32\" d:precision=\"string\">{IDENTITY}</e>")
        });
    }
    out
}

/// A change of the player's loco to carry into `ScenarioProperties.xml`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerChange {
    /// `Key` of the service name of the player's consist.
    pub key: String,
    /// Blueprint the vehicle had before.
    pub old: BlueprintRef,
    /// Blueprint it has now (the vehicle itself, not a reskin).
    pub new: BlueprintRef,
    /// Display names of the new vehicle (see [`BlueprintInfo::display`]).
    pub display: BTreeMap<String, String>,
}

fn same_bp(a: &BlueprintRef, b: &BlueprintRef) -> bool {
    crate::assets::normalize(&a.path()) == crate::assets::normalize(&b.path())
}

/// Updates the entry of `FrontEndDriverList` whose service key is `c.key`, if its loco is `c.old`: loco blueprint,
/// loco name (languages present in the entry; missing names emptied), author (= provider) and file path
/// (`Provider\Product\` and the folder of the id). The loco class stays. Returns `None` when nothing fits.
fn update_front_end(props: &str, c: &PlayerChange) -> Option<String> {
    let (_, _, Some((li, lj))) = element_range(props, "FrontEndDriverList", 0)? else { return None };
    let list = &props[li..lj];
    let mut at = 0;
    while let Some((s, e, Some(_))) = element_range(list, "sDriverFrontEndDetails", at) {
        at = e;
        let entry = &list[s..e];
        let key = body(entry, "ServiceName").and_then(|b| text_of(b, "Key"));
        if key.as_deref() != Some(c.key.as_str()) {
            continue;
        }
        let (bs, be, Some(_)) = element_range(entry, "LocoBP", 0)? else { return None };
        if !abs_blueprint(&entry[bs..be]).is_some_and(|b| same_bp(&b, &c.old)) {
            return None;
        }
        let mut ent = entry.to_string();
        // the blueprint
        let (bs, be, _) = element_range(&ent, "LocoBP", 0)?;
        let mut bp = ent[bs..be].to_string();
        for (tag, val) in [("BlueprintID", &c.new.id), ("Product", &c.new.product), ("Provider", &c.new.provider)] {
            let (_, _, Some((a, b))) = element_range(&bp, tag, 0)? else { return None };
            bp.replace_range(a..b, &escape(val));
        }
        ent.replace_range(bs..be, &bp);
        // the name
        if let Some((ns, ne, Some(_))) = element_range(&ent, "LocoName", 0) {
            let mut name = ent[ns..ne].to_string();
            for lang in crate::LANGUAGES {
                if lang_text(&name, lang).is_some() {
                    name = set_lang(&name, lang, &escape(c.display.get(lang).map(String::as_str).unwrap_or("")));
                }
            }
            ent.replace_range(ns..ne, &name);
        }
        let folder = c.new.id.replace('/', "\\");
        let folder = folder.rsplit_once('\\').map(|(f, _)| f).unwrap_or("");
        let path = [c.new.provider.as_str(), c.new.product.as_str(), folder].iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("\\");
        for (tag, val) in [("LocoAuthor", c.new.provider.as_str()), ("FilePath", path.as_str())] {
            if let Some((_, _, Some((a, b)))) = element_range(&ent, tag, 0) {
                ent.replace_range(a..b, &escape(val));
            }
        }
        return Some(format!("{}{}{}", &props[..li + s], ent, &props[li + e..]));
    }
    None
}

/// The entries of `FrontEndDriverList`: service key, byte range in `props`, the loco they name.
fn front_end_entries(props: &str) -> Vec<(String, usize, usize, BlueprintRef)> {
    let mut out = Vec::new();
    let Some((_, _, Some((li, lj)))) = element_range(props, "FrontEndDriverList", 0) else { return out };
    let list = &props[li..lj];
    let mut at = 0;
    while let Some((s, e, Some(_))) = element_range(list, "sDriverFrontEndDetails", at) {
        at = e;
        let entry = &list[s..e];
        let key = body(entry, "ServiceName").and_then(|b| text_of(b, "Key")).filter(|k| !k.is_empty());
        let loco = body(entry, "LocoBP").and_then(abs_blueprint);
        if let (Some(key), Some(loco)) = (key, loco) {
            out.push((key, li + s, li + e, loco));
        }
    }
    out
}

/// A train as far as the scenario menu is concerned: its vehicles (blueprint, reskin), and the driven one.
struct MenuTrain {
    index: usize,
    vehicles: Vec<(BlueprintRef, Option<BlueprintRef>)>,
    /// The driven locomotive (else the first one): its place in `vehicles` and its own name.
    driven: Option<(usize, String)>,
}

/// The one train of `xml` with service key `key`.
fn menu_train(xml: &str, key: &str) -> Option<MenuTrain> {
    let list = crate::scenario_consists::parse_scenario_consists(xml);
    let mut found = list.iter().filter(|c| crate::scenario_consists::service_key(xml, c.index).as_deref() == Some(key));
    let c = found.next().filter(|_| found.next().is_none())?;
    let extras = crate::scenario_details::parse_extras(xml);
    let details = |pos: usize| extras.vehicles.get(&(c.index, pos));
    let vehicles = c.vehicles.iter().map(|v| (v.blueprint.clone(), details(v.pos).and_then(|d| d.reskin.clone()).filter(|r| !r.id.is_empty()))).collect();
    let driven = c.driven.or_else(|| c.vehicles.iter().find(|v| v.kind == VehicleKind::Engine).map(|v| v.pos));
    let driven = driven.and_then(|p| Some((c.vehicles.iter().position(|v| v.pos == p)?, details(p).map(|d| d.name.clone()).unwrap_or_default())));
    Some(MenuTrain { index: c.index, vehicles, driven })
}

/// Brings the scenario menu (`FrontEndDriverList`) in line with the trains as written, going by the locomotive that is
/// driven before and after: swaps, inserted and deleted vehicles together decide that, not any single swap. `original`
/// is the `ScenarioProperties.xml` text before, `current` the one with the changes of the single swaps (see
/// [`update_props`]); `before` and `after` are the texts of `Scenario.bin`, `new` the vehicles that came in (for their
/// names). Returns the text and the number of entries that differ from `original`.
pub(crate) fn follow_player(original: &str, current: &str, before: &str, after: &str, new: &[&crate::vehicle_swap::NewVehicle]) -> (String, usize) {
    let mut out = current.to_string();
    for (key, s, e, loco) in front_end_entries(original) {
        let (Some(a), Some(b)) = (menu_train(before, &key), menu_train(after, &key)) else { continue };
        let same = |x: &(BlueprintRef, Option<BlueprintRef>), y: &(BlueprintRef, Option<BlueprintRef>)| same_bp(&x.0, &y.0) && x.1.as_ref().map(|r| crate::assets::normalize(&r.path())) == y.1.as_ref().map(|r| crate::assets::normalize(&r.path()));
        if a.index == b.index && a.vehicles.len() == b.vehicles.len() && a.vehicles.iter().zip(&b.vehicles).all(|(x, y)| same(x, y)) {
            continue;
        }
        let Some((at, name)) = &b.driven else { continue };
        let now = &b.vehicles[*at];
        let was = a.driven.as_ref().map(|d| &a.vehicles[d.0]);
        let holds = |t: &MenuTrain| t.vehicles.iter().any(|v| same_bp(&v.0, &loco));
        let named_driven = was.is_some_and(|w| same_bp(&w.0, &loco));
        let follows = (named_driven && !was.is_some_and(|w| same(w, now))) || (!named_driven && !holds(&b) && holds(&a));
        if !follows && !holds(&b) {
            // the entry named no vehicle of the train before: left to the single swaps
            continue;
        }
        let Some(entry) = front_end_entries(&out).into_iter().find(|x| x.0 == key) else { continue };
        out.replace_range(entry.1..entry.2, &original[s..e]);
        if follows {
            let read = new.iter().find(|n| same_bp(n.base(), &now.0) && n.reskin().map(|r| crate::assets::normalize(&r.path())) == now.1.as_ref().map(|r| crate::assets::normalize(&r.path())));
            let display = read.and_then(|n| n.info.as_ref()).map(|i| i.display.clone()).filter(|d| !d.is_empty());
            // a locomotive that was there already, or one without names: what the vehicle itself is called
            let display = display.unwrap_or_else(|| crate::LANGUAGES.iter().filter(|_| !name.is_empty()).map(|l| (l.to_string(), name.clone())).collect());
            let change = PlayerChange { key: key.clone(), old: loco.clone(), new: now.0.clone(), display };
            if let Some(x) = update_front_end(&out, &change) {
                out = x;
            }
        }
    }
    let old: Vec<&str> = front_end_entries(original).iter().map(|x| &original[x.1..x.2]).collect();
    let n = front_end_entries(&out).iter().zip(&old).filter(|(x, o)| &out[x.1..x.2] != **o).count();
    (out, n)
}

/// What [`update_props`] changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PropsChange {
    /// Entries added to `RBlueprintSetPreLoad`.
    pub preloads: usize,
    /// Front-end entries of the player's loco updated.
    pub player: usize,
}

/// Updates a `ScenarioProperties.xml` text after a swap: adds the `(provider, product)` pairs of `sets` missing in
/// `RBlueprintSetPreLoad`, and carries each player change into `FrontEndDriverList`.
pub fn update_props(props: &str, sets: &[(String, String)], player: &[PlayerChange]) -> (String, PropsChange) {
    let (mut out, preloads) = crate::providers_edit::tick(props, sets);
    let mut n = 0;
    for c in player {
        if let Some(x) = update_front_end(&out, c) {
            out = x;
            n += 1;
        }
    }
    (out, PropsChange { preloads, player: n })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    fn abs(p: &str, q: &str, id: &str) -> String {
        format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">{p}</Provider><Product d:type=\"cDeltaString\">{q}</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>")
    }

    /// A blueprint text with the parts the reader looks at.
    fn blueprint(root: &str, children: usize, capacities: &[&str]) -> String {
        let defs: String = capacities.iter().map(|c| format!("<cBulkCargoDef d:id=\"7\"><Capacity d:type=\"sFloat32\" d:alt_encoding=\"00000000000089AB\" d:precision=\"string\">{c}</Capacity></cBulkCargoDef>")).collect();
        let kids: String = (0..children).map(|i| format!("<cEntityContainerBlueprint-sChild d:id=\"{i}\"><ChildName>c</ChildName></cEntityContainerBlueprint-sChild>")).collect();
        format!("<cBlueprintLoader><Blueprint><{root}><Name>n</Name><DisplayName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">Box &amp; Co</English><German d:type=\"cDeltaString\">Kasten</German><Dutch d:type=\"cDeltaString\"></Dutch><Other/><Key d:type=\"cDeltaString\"></Key></Localisation-cUserLocalisedString></DisplayName><Mass d:type=\"sFloat32\">21.5</Mass><CargoDef>{defs}</CargoDef><ContainerComponent>{kids}</ContainerComponent></{root}></Blueprint></cBlueprintLoader>")
    }

    #[test]
    fn reads_the_blueprint_parts_a_swap_needs() {
        let i = parse_blueprint_info(&blueprint("cWagonBlueprint", 3, &["800", "12.5"]));
        assert_eq!(i.kind, Some(VehicleKind::Wagon));
        assert_eq!(i.children, 3);
        assert_eq!(i.cargo, vec![("800".into(), "00000000000089AB".into()), ("12.5".into(), "00000000000089AB".into())]);
        assert_eq!(i.mass, Some(21.5));
        assert_eq!(i.name().as_deref(), Some("Box & Co"));
        assert_eq!(i.display.get("German").map(String::as_str), Some("Kasten"));
        assert!(!i.display.contains_key("Dutch"), "empty languages are left out");
        let r = parse_blueprint_info(&format!("<cReskinBlueprint><ReskinAssetBpId>{}</ReskinAssetBpId></cReskinBlueprint>", abs("B", "C", "RV\\base.xml")));
        assert_eq!((r.kind, r.reskin_of), (None, Some(bp("B", "C", "RV\\base.xml"))));
        assert_eq!(parse_blueprint_info("<cEngineBlueprint></cEngineBlueprint>").cargo.len(), 0);
    }

    #[test]
    fn a_filled_list_loses_the_type_of_the_empty_one() {
        let ent = "<cOwnedEntity><cCargoComponent d:id=\"1\">\n\t<InitialLevel d:type=\"cDeltaString\">\n\t</InitialLevel>\n</cCargoComponent></cOwnedEntity>";
        let out = fit_list(ent, "cCargoComponent", "InitialLevel", 1, |_| "<e d:type=\"sFloat32\">1000</e>".into());
        assert!(out.contains("<InitialLevel>") && out.contains(">1000</e>"), "{out}");
    }

    /// An entity in the layout of a converted `Scenario.bin`, with line breaks and tabs.
    fn entity(comp: &str, extra: &str, reskin: &str, levels: usize, matrices: usize) -> String {
        let e = |v: &str| format!("\n\t\t\t\t<e d:type=\"sFloat32\" d:alt_encoding=\"0000000000000000\" d:precision=\"string\">{v}</e>");
        let m = format!("\n\t\t\t\t<e d:numElements=\"16\" d:elementType=\"sFloat32\" d:precision=\"string\">{IDENTITY}</e>");
        format!(
            "<cOwnedEntity d:id=\"11\">\n\t<Component>\n\t\t<{comp} d:id=\"12\">\n\t\t\t<Flipped d:type=\"bool\">0</Flipped>\n\t\t\t<UniqueNumber d:type=\"cDeltaString\">42</UniqueNumber>{extra}\n\t\t</{comp}>\n\t\t<cPosOri d:id=\"13\">\n\t\t\t<Scale/>\n\t\t</cPosOri>{sim}\n\t\t<cEntityContainer d:id=\"14\">\n\t\t\t<StaticChildrenMatrix>{mats}\n\t\t\t</StaticChildrenMatrix>\n\t\t</cEntityContainer>\n\t\t<cCargoComponent d:id=\"15\">\n\t\t\t<IsPreLoaded d:type=\"cDeltaString\">eFalse</IsPreLoaded>\n\t\t\t<InitialLevel>{lv}\n\t\t\t</InitialLevel>\n\t\t</cCargoComponent>\n\t</Component>\n\t<BlueprintID>{bp}</BlueprintID>\n\t<ReskinBlueprintID>{reskin}</ReskinBlueprintID>\n\t<Name d:type=\"cDeltaString\">x</Name>\n",
            sim = if comp == "cEngine" { "\n\t\t<cEngineSimContainer d:id=\"16\"/>" } else { "" },
            mats = m.repeat(matrices),
            lv = (0..levels).map(|_| e("0")).collect::<String>(),
            bp = abs("P", "Q", "RV\\old.xml"),
        )
    }

    const ENGINE_EXTRA: &str = "\n\t\t\t<DisabledEngine d:type=\"bool\">0</DisabledEngine>\n\t\t\t<AWSTimer d:type=\"sFloat32\" d:alt_encoding=\"0000000000000000\" d:precision=\"string\">0</AWSTimer>\n\t\t\t<AWSExpired d:type=\"bool\">0</AWSExpired>\n\t\t\t<TPWSDistance d:type=\"sFloat32\" d:alt_encoding=\"0000000000000000\" d:precision=\"string\">0</TPWSDistance>";

    fn info(kind: VehicleKind, cargo: usize, children: usize) -> BlueprintInfo {
        BlueprintInfo { kind: Some(kind), cargo: (0..cargo).map(|i| (format!("{}", 10 * (i + 1)), "00000000000024C0".into())).collect(), children, ..Default::default() }
    }

    #[test]
    fn engine_becomes_wagon_and_back() {
        let eng = entity("cEngine", ENGINE_EXTRA, &abs("", "", ""), 2, 3);
        let mut ids = used_ids(&eng);
        let wagon = fix_entity(&eng, Some(&info(VehicleKind::Wagon, 2, 3)), None, &mut ids);
        assert!(wagon.contains("<cWagon d:id=\"12\">") && wagon.contains("</cWagon>"));
        for gone in ["cEngine", "DisabledEngine", "AWSTimer", "AWSExpired", "TPWSDistance", "cEngineSimContainer"] {
            assert!(!wagon.contains(gone), "{gone} removed");
        }
        assert!(wagon.contains("<UniqueNumber d:type=\"cDeltaString\">42</UniqueNumber>\n\t\t</cWagon>"), "layout kept");
        assert_eq!(wagon, fix_entity(&wagon, Some(&info(VehicleKind::Wagon, 2, 3)), None, &mut ids), "nothing to do twice");

        let back = fix_entity(&wagon, Some(&info(VehicleKind::Engine, 2, 3)), None, &mut ids);
        assert!(back.contains("<cEngine d:id=\"12\">"));
        for f in ENGINE_FIELDS {
            assert_eq!(back.matches(&format!("<{f} ")).count(), 1, "{f} added once");
        }
        let sim = back.find("<cEngineSimContainer d:id=\"").expect("engine part added");
        assert!(sim > back.find("</cPosOri>").unwrap() && sim < back.find("<cEntityContainer").unwrap());
        let id: u64 = back[sim + 27..].split('"').next().unwrap().parse().unwrap();
        assert!(!used_ids(&eng).contains(&id) && (100_000_000..1_000_000_000).contains(&id));
        // the scenario reader classifies the result like the new blueprint
        let wrap = |e: &str| format!("<cConsist><RailVehicles>{e}</cOwnedEntity></RailVehicles></cConsist>");
        assert_eq!(crate::scenario_consists::parse_scenario_consists(&wrap(&back))[0].vehicles[0].kind, VehicleKind::Engine);
        assert_eq!(crate::scenario_consists::parse_scenario_consists(&wrap(&wagon))[0].vehicles[0].kind, VehicleKind::Wagon);
    }

    #[test]
    fn tender_fields_follow_the_kind() {
        let w = entity("cWagon", "", &abs("", "", ""), 0, 0);
        let mut ids = used_ids(&w);
        let t = fix_entity(&w, Some(&info(VehicleKind::Tender, 0, 0)), None, &mut ids);
        assert!(t.contains("<cTender d:id=\"12\">") && t.contains("<CoalLevel ") && t.contains("<WaterLevel "));
        let w2 = fix_entity(&t, Some(&info(VehicleKind::Wagon, 0, 0)), None, &mut ids);
        assert!(!w2.contains("CoalLevel") && !w2.contains("WaterLevel") && w2.contains("<cWagon d:id=\"12\">"));
    }

    #[test]
    fn cargo_levels_and_child_matrices_follow_the_blueprint() {
        let w = entity("cWagon", "", &abs("", "", ""), 2, 3);
        let mut ids = used_ids(&w);
        let more = fix_entity(&w, Some(&info(VehicleKind::Wagon, 3, 5)), None, &mut ids);
        let lv = body(&more, "InitialLevel").unwrap();
        assert_eq!(lv.matches("<e ").count(), 3);
        assert!(lv.contains("d:alt_encoding=\"00000000000024C0\" d:precision=\"string\">30</e>"), "new level = capacity");
        assert_eq!(body(&more, "StaticChildrenMatrix").unwrap().matches(IDENTITY).count(), 5);
        let less = fix_entity(&more, Some(&info(VehicleKind::Wagon, 0, 1)), None, &mut ids);
        assert_eq!(body(&less, "InitialLevel").unwrap().matches("<e ").count(), 0);
        assert_eq!(body(&less, "StaticChildrenMatrix").unwrap().matches("<e ").count(), 1);
        assert!(less.contains("<InitialLevel>\n\t\t\t</InitialLevel>"), "tidy when emptied: {less}");
        // without blueprint info nothing but the reskin id is touched
        assert_eq!(fix_entity(&w, None, None, &mut ids), w);
        // an unknown kind (manual entry, unreadable blueprint) leaves the parts alone
        assert_eq!(fix_entity(&w, Some(&BlueprintInfo { cargo: vec![("1".into(), ZERO.into())], ..Default::default() }), None, &mut ids), w);
    }

    #[test]
    fn reskin_id_is_set_or_emptied() {
        let w = entity("cWagon", "", &abs("R", "S", "RV\\skin.xml"), 0, 0);
        let mut ids = used_ids(&w);
        let cleared = fix_entity(&w, None, None, &mut ids);
        let (_, _, Some((a, b))) = element_range(&cleared, "ReskinBlueprintID", 0).unwrap() else { panic!() };
        assert_eq!(abs_blueprint(&cleared[a..b]), Some(bp("", "", "")));
        assert_eq!(abs_blueprint(&cleared), Some(bp("P", "Q", "RV\\old.xml")), "own blueprint (the first id) untouched");
        let set = fix_entity(&cleared, None, Some(&bp("N", "M", "RV\\new_skin.xml")), &mut ids);
        assert_eq!(abs_blueprint(body(&set, "ReskinBlueprintID").unwrap()), Some(bp("N", "M", "RV\\new_skin.xml")));
        // the short form is expanded when a reskin is needed and left alone otherwise
        let short = w.replace(&format!("<ReskinBlueprintID>{}</ReskinBlueprintID>", abs("R", "S", "RV\\skin.xml")), "<ReskinBlueprintID/>");
        assert_eq!(fix_entity(&short, None, None, &mut ids), short);
        let grown = fix_entity(&short, None, Some(&bp("N", "M", "RV\\s.xml")), &mut ids);
        assert_eq!(abs_blueprint(body(&grown, "ReskinBlueprintID").unwrap()), Some(bp("N", "M", "RV\\s.xml")));
    }

    fn props(loco: &str) -> String {
        format!(
            "<cScenarioProperties>\n\t<FrontEndDriverList>\n\t\t<sDriverFrontEndDetails d:id=\"1\">\n\t\t\t<ServiceName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">Player</English><Key d:type=\"cDeltaString\">k-1</Key></Localisation-cUserLocalisedString></ServiceName>\n\t\t\t<LocoName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">Old</English><German d:type=\"cDeltaString\">Alt</German><Dutch d:type=\"cDeltaString\">Oud</Dutch><Other/><Key d:type=\"cDeltaString\">n-1</Key></Localisation-cUserLocalisedString></LocoName>\n\t\t\t<LocoBP>{loco}</LocoBP>\n\t\t\t<LocoClass d:type=\"cDeltaString\">LOCO_CLASS_DIESEL</LocoClass>\n\t\t\t<LocoAuthor d:type=\"cDeltaString\">P</LocoAuthor>\n\t\t\t<FilePath d:type=\"cDeltaString\">P\\Q\\RV</FilePath>\n\t\t</sDriverFrontEndDetails>\n\t</FrontEndDriverList>\n\t<RBlueprintSetPreLoad>\n\t\t<iBlueprintLibrary-cBlueprintSetID d:id=\"9\">\n\t\t\t<Provider d:type=\"cDeltaString\">P</Provider>\n\t\t\t<Product d:type=\"cDeltaString\">Q</Product>\n\t\t</iBlueprintLibrary-cBlueprintSetID>\n\t</RBlueprintSetPreLoad>\n</cScenarioProperties>",
        )
    }

    #[test]
    fn props_follow_the_players_loco_and_preload_the_new_product() {
        let x = props(&abs("P", "Q", "RV\\old.xml"));
        let mut display = BTreeMap::new();
        display.insert("English".to_string(), "New & shiny".to_string());
        display.insert("German".to_string(), "Neu".to_string());
        let change = PlayerChange { key: "k-1".into(), old: bp("p", "q", "rv/OLD.xml"), new: bp("N", "M", "RV\\Loco\\new.xml"), display };
        let sets = vec![("N".to_string(), "M".to_string()), ("p".to_string(), "Q".to_string())];
        let (out, c) = update_props(&x, &sets, std::slice::from_ref(&change));
        assert_eq!(c, PropsChange { preloads: 1, player: 1 });
        assert_eq!(abs_blueprint(body(&out, "LocoBP").unwrap()), Some(bp("N", "M", "RV\\Loco\\new.xml")));
        let name = body(&out, "LocoName").unwrap();
        assert!(name.contains(">New &amp; shiny</English>") && name.contains(">Neu</German>") && name.contains("<Dutch d:type=\"cDeltaString\"></Dutch>"));
        assert!(name.contains(">n-1</Key>"), "the name's key stays");
        assert_eq!(text_of(&out, "LocoAuthor").as_deref(), Some("N"));
        assert_eq!(text_of(&out, "FilePath").as_deref(), Some("N\\M\\RV\\Loco"));
        assert_eq!(text_of(&out, "LocoClass").as_deref(), Some("LOCO_CLASS_DIESEL"), "class stays");
        assert_eq!(out.matches("<iBlueprintLibrary-cBlueprintSetID d:id=").count(), 2, "N\\M added once, P\\Q not twice");
        // another loco in the entry (a wagon of the player's train was swapped): only the preload list changes
        let other = PlayerChange { old: bp("P", "Q", "RV\\wagon.xml"), ..change.clone() };
        let (out2, c2) = update_props(&x, &[], &[other]);
        assert_eq!((out2, c2), (x.clone(), PropsChange::default()));
        // a key that is not in the list changes nothing
        let (_, c3) = update_props(&x, &[], &[PlayerChange { key: "nope".into(), ..change }]);
        assert_eq!(c3.player, 0);
    }

    /// The numbering list of a blueprint, loose and from an `.ap` (no serz64 needed: plain XML files).
    #[test]
    fn numbering_list_is_read_loose_and_from_an_archive() {
        use std::io::Write;
        let numbering = "<NumberingList><cCSVContainer><CsvFile d:type=\"cDeltaString\">P\\Q\\RV\\numbers</CsvFile></cCSVContainer></NumberingList><NumberingFormat d:type=\"cDeltaString\"></NumberingFormat>";
        let xml = blueprint("cWagonBlueprint", 0, &[]).replace("<Name>n</Name>", &format!("<Name>n</Name>{numbering}"));
        assert_eq!(parse_blueprint_info(&xml).numbering_csv.as_deref(), Some("P\\Q\\RV\\numbers"));
        assert_eq!(parse_blueprint_info(&blueprint("cWagonBlueprint", 0, &[])).numbering_csv, None);
        let row = |n: &str| crate::dcsv::Row { x: 0.0, y: 0.0, name: n.into() };
        let dcsv = crate::dcsv::rows_to_dcsv(&[row("049275"), row(""), row("049276"), row("049275")]);
        let base = std::env::temp_dir().join(format!("ts-numbers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (assets, work, serz) = (base.join("Assets"), base.join("work"), base.join("no-serz64.exe"));
        let rv = assets.join("P").join("Q").join("RV");
        std::fs::create_dir_all(&rv).unwrap();
        std::fs::write(rv.join("w.xml"), &xml).unwrap();
        std::fs::write(rv.join("numbers.dcsv"), &dcsv).unwrap();
        let info = read_blueprint_info(None, &assets, &bp("P", "Q", "RV\\w.xml"), &serz, &work).unwrap();
        assert_eq!(info.numbers, vec!["049275", "049276"], "empty and repeated names left out");
        // the list only in an archive of the product
        std::fs::remove_file(rv.join("numbers.dcsv")).unwrap();
        assert!(read_blueprint_info(None, &assets, &bp("P", "Q", "RV\\w.xml"), &serz, &work).unwrap().numbers.is_empty());
        let mut z = zip::ZipWriter::new(std::fs::File::create(assets.join("P").join("Q").join("Q.ap")).unwrap());
        z.start_file::<_, ()>("RV/numbers.dcsv", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(dcsv.as_bytes()).unwrap();
        z.finish().unwrap();
        let index = crate::AssetIndex::scan(&assets).unwrap();
        let info = read_blueprint_info(Some(&index), &assets, &bp("P", "Q", "RV\\w.xml"), &serz, &work).unwrap();
        assert_eq!(info.numbers, vec!["049275", "049276"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
